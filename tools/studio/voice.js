import {clamp,refused} from './motion.js'
import {Visemes,articulate} from './visemes.js'

const now=()=>performance.now()/1000
// The lips lag by the analysis window or the cross-fade of cues, by their filter and by the rendering.
// The sound waits as long, so that both meet.
const lag=.06
const blend=.04 // Cross-fade between two cues, in seconds.
const cut=.05   // Fade of speech that another speech replaces.

// How far a fade lets a take through at time t. A fade that is still to come changes nothing yet.
const loudness=({silent:s},t)=>s?s.from*clamp(1-(t-s.t)/Math.max(s.seconds,.001),0,1):1

// Lip controls s seconds into a list of cues {t in ms, vowel, level}, times a scale.
export function cueShape(cues,s,scale=1) {
    const next=cues.findIndex(c=>c.t/1000>s),i=(next<0?cues.length:next)-1
    const weights={A:0,I:0,U:0,E:0,O:0}
    const add=(cue,share)=>{
        const {vowel='N',level=1}=cue??{}
        if (vowel!=='N') weights[vowel]+=share*level*scale
    }
    if (i>=0) {
        const at=cues[i].t/1000
        const f=clamp((s-at)/Math.min(blend,next<0?blend:cues[next].t/1000-at),0,1)
        add(cues[i],f)
        add(cues[i-1],1-f)
    }
    return articulate(weights)
}

// Speech of the agent. One bus carries every performer into the program mix.
export class Voice {
    constructor(mixer) {
        this.mixer=mixer
        this.lines=new Map()
        this.visemes=new Visemes()
        this.speakers=false
    }
    get state() {
        return !this.context?'off':this.bus && this.context.state==='running'?'ready':'locked'
    }
    // A browser that has seen no click keeps the context suspended. The bus joins the mix only once it runs,
    // because it moves a microphone from its own clock to that of the context.
    async open() {
        this.context??=this.mixer.acquire()
        if (this.context.state!=='running') {
            let timer
            const late=new Promise(resolve=>timer=setTimeout(resolve,400))
            await Promise.race([this.context.resume(),late])
            clearTimeout(timer)
            if (this.context.state!=='running')
                throw refused('audio_locked','The browser keeps sound locked. A person must click once on the Studio page.')
        }
        if (this.bus) return
        this.bus=this.context.createGain()
        this.mixer.attach(this.bus,null)
        this.monitor(this.speakers)
    }
    monitor(on) {
        this.speakers=on
        if (this.bus) this.mixer.monitor(this.bus,on)
    }
    line(slot) {
        if (!this.lines.has(slot)) this.lines.set(slot,{takes:[]})
        return this.lines.get(slot)
    }
    // startAt and the times returned are seconds of performance.now(). Pass the startAt of a new speech as the endAt
    // of the one before and they join without a gap. report receives settled, ended, replaced or cancelled, and with
    // replaced the id of the later speech. Resolves with undefined if a stop or a later speech came first.
    async say(slot,{id,bytes,cues,gain=1,startAt},report) {
        const line=this.line(slot),take={id,cues,report,loading:true}
        line.takes.push(take)
        try {
            if (bytes) {
                await this.open()
                take.buffer=await this.context.decodeAudioData(bytes)
                    .catch(()=>{throw refused('file_refused','This WAV file cannot be decoded.')})
            }
        } catch (error) {
            this.drop(line,take)
            throw error
        }
        if (!line.takes.includes(take)) return
        const t=now(),at=Math.max(t,startAt??0),{buffer}=take
        // Only a sound that plays to its end can be joined, and only before that end.
        const before=line.takes.find(x=>x.source && !x.silent && x.end>=t && Math.abs(x.end-at)<.03)
        const duration=buffer?.duration??cues.at(-1).t/1000
        Object.assign(take,{loading:false,start:before && buffer?before.end:at,delay:buffer?lag:0})
        take.end=take.start+duration
        for (const old of line.takes.slice(0,line.takes.indexOf(take))) {
            old.by=id
            if (old.loading || old.start>=take.start) this.finish(line,old,'replaced')
            else if (old.end>take.start) {
                // A stopped speech must not come back to full volume to be cut later.
                if (old.silent?.t<=t) this.fade(old,t,cut,old.reason)
                else this.fade(old,take.start,cut,'replaced')
            }
        }
        if (buffer) this.play(line,take,before?before.until:this.context.currentTime+take.start-now(),gain)
        return {durationMs:Math.round(duration*1000),audible:Boolean(buffer && gain && this.mixer.volume),
            mouth:cues?'cues':'wav',startAt:take.start,endAt:take.end}
    }
    play(line,take,when,gain) {
        const {context}=this
        if (!line.analyser) {
            line.analyser=context.createAnalyser()
            line.analyser.fftSize=2048
            line.wave={samples:new Float32Array(2048),sampleRate:context.sampleRate}
            const delay=context.createDelay()
            delay.delayTime.value=lag
            line.analyser.connect(delay)
            delay.connect(this.bus)
        }
        take.source=context.createBufferSource()
        take.source.buffer=take.buffer
        take.volume=context.createGain()
        take.volume.gain.value=take.gain=gain
        take.source.connect(take.volume)
        take.volume.connect(line.analyser)
        take.source.onended=()=>take.volume.disconnect()
        when=Math.max(0,when) // A clock that has just started can be behind the time that passed since.
        take.until=when+take.buffer.duration
        take.source.start(when)
    }
    // Ends a take early: silent at time t plus the fade. A take that is fading goes on from where it is, never slower.
    fade(take,t,seconds,reason) {
        seconds=Math.min(seconds,take.end-t)
        const from=loudness(take,t)
        take.silent={t,seconds,from}
        take.end=t+seconds
        take.reason=reason
        if (!take.source) return
        const when=Math.max(0,this.context.currentTime+t-now())
        take.volume.gain.cancelScheduledValues(0)
        take.volume.gain.setValueAtTime(take.gain*from,when)
        take.volume.gain.linearRampToValueAtTime(0,when+seconds)
        take.source.stop(when+seconds)
    }
    drop(line,take) {
        line.takes=line.takes.filter(x=>x!==take)
    }
    finish(line,take,state) {
        this.drop(line,take)
        take.source?.stop()
        take.report(state,state==='replaced'?take.by:undefined)
    }
    stop(slot,fadeS) {
        const line=this.line(slot),t=now()
        for (const take of line.takes) {
            if (take.loading || take.start>t) this.finish(line,take,'cancelled')
            else if (take.end>t) this.fade(take,t,fadeS,'cancelled')
        }
    }
    busy(slot) {
        return this.line(slot).takes.length>0
    }
    // The lips of a performer at time t. Call it for every frame: it also reports starts and ends.
    reading(slot,t) {
        const line=this.line(slot)
        for (const take of line.takes) {
            if (take.loading) continue
            if (!take.begun && t>=take.start+take.delay) {
                take.begun=true
                take.report('settled')
            }
            if (t>=take.end+take.delay) this.finish(line,take,take.reason??'ended')
        }
        const take=line.takes.findLast(x=>!x.loading && x.start<=t)
        if (!take) return
        if (!take.cues) {
            line.analyser.getFloatTimeDomainData(line.wave.samples)
            return {voice:this.visemes.sample(line.wave)}
        }
        return {voice:cueShape(take.cues,t-take.start,loudness(take,t))}
    }
}
