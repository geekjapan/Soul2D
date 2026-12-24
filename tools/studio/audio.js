export function rms(samples) {
    let energy=0
    for (let i=0;i<samples.length;i++) energy+=samples[i]*samples[i]
    return Math.sqrt(energy/samples.length)
}

// Blocks last 10 ms. A busy page can stand still for more than half a second, and a full buffer
// drops sound. Hold the one second that AudioClock can bridge.
const heldBlocks=100

export function trackReader(track) {
    return new MediaStreamTrackProcessor({track,maxBufferSize:heldBlocks}).readable.getReader()
}

// Some audio servers move a live track to another input on unplug. Check the named
// device after receiving samples, before the analyser, recording or broadcast hears them.
export function selectedMicrophone(input,deviceId,disconnected) {
    if (!globalThis.MediaStreamTrackProcessor || !globalThis.MediaStreamTrackGenerator)
        throw Error('Use a recent Chromium browser to select a specific microphone.')
    const track=new MediaStreamTrackGenerator({kind:'audio'})
    const writer=track.writable.getWriter()
    const pending=[]
    let reader,timer,closed=false
    function close() {
        if (closed) return
        closed=true
        clearTimeout(timer)
        reader?.cancel().catch(()=>{})
        writer.close().catch(()=>{})
        track.stop()
        for (const block of pending) block.close()
        pending.length=0
    }
    function lost() {
        if (!closed) disconnected()
    }
    async function collect() {
        while (!closed) {
            const {value,done}=await reader.read()
            if (done) return lost()
            if (closed || pending.length>=heldBlocks) value.close()
            else pending.push(value)
        }
    }
    async function confirm() {
        // Samples arriving during enumeration belong to the next check.
        const count=pending.length
        timer=setTimeout(lost,500)
        const devices=await navigator.mediaDevices.enumerateDevices()
        if (closed) return
        const current=input.getSettings().deviceId
        if ((current && current!==deviceId) ||
            !devices.some(d=>d.kind==='audioinput' && d.deviceId===deviceId)) return lost()
        for (let i=0;i<count && !closed;i++) {
            const block=pending.shift()
            try {await writer.write(block)}
            finally {block.close()}
        }
        if (!closed) schedule()
    }
    function schedule() {
        clearTimeout(timer)
        timer=setTimeout(()=>confirm().catch(lost),40)
    }
    try {
        reader=trackReader(input)
        collect().catch(lost)
        schedule()
        return {track,close}
    } catch (error) {
        close()
        throw error
    }
}

// A single mic already has capture timestamps. A second AudioContext clock can
// drift behind it, so reserve the Web Audio output for mixing and resampling.
class ProgramReader {
    constructor(mixer,track) {
        this.mixer=mixer
        this.track=track
        this.switchTo(mixer.singleMic())
        mixer.readers.add(this)
    }
    switchTo(source) {
        this.reader?.cancel().catch(()=>{})
        this.reader=null
        this.source=source
        this.since=Math.round(performance.now()*1000)
    }
    async read() {
        while (!this.closed) {
            let reader=this.reader
            try {
                if (!reader) this.reader=reader=trackReader(this.source??this.track)
                const {value,done}=await reader.read()
                // A new reader can deliver buffered audio from the previous input setup.
                // Discard whole expired blocks before they reach either output clock.
                if (reader!==this.reader || (!done &&
                    value.timestamp+value.numberOfFrames*1e6/value.sampleRate<=this.since)) {
                    value?.close()
                    continue
                }
                if (!done) return {value:this.programBlock(value)}
                if (!this.source || this.closed) return {done}
            } catch (error) {
                if (reader!==this.reader) continue
                if (!this.source) throw error
            }
            // The device ended or its native blocks cannot feed the Opus encoder.
            this.switchTo(null)
        }
        return {done:true}
    }
    programBlock(block) {
        const {numberOfFrames:frames,numberOfChannels:channels,timestamp,sampleRate}=block
        const {volume,inputs,audibleSince}=this.mixer
        const gain=inputs && volume ? (this.source?volume:1) : 0
        const skip=Math.max(0,Math.ceil((audibleSince-timestamp)*sampleRate/1e6))
        if (gain===1 && skip===0 && channels===2 && sampleRate===48000) return block
        try {
            if (sampleRate!==48000 || (channels!==1 && channels!==2)) throw Error('Unsupported microphone format')
            const data=new Float32Array(frames*2)
            if (gain && skip<frames) {
                for (let c=0;c<channels;c++) {
                    block.copyTo(data.subarray(c*frames+skip,(c+1)*frames),
                        {planeIndex:c,format:'f32-planar',frameOffset:skip})
                }
                if (channels===1) data.copyWithin(frames,0,frames)
                if (gain!==1) for (let i=0;i<data.length;i++) data[i]*=gain
            }
            return new AudioData({format:'f32-planar',timestamp,sampleRate,numberOfChannels:2,
                numberOfFrames:frames,data})
        } finally {
            block.close()
        }
    }
    async cancel() {
        if (this.closed) return
        this.closed=true
        this.mixer.readers.delete(this)
        await this.reader?.cancel()
    }
}

export class Mixer {
    constructor() {
        this.volume=1
        this.audibleSince=0
        this.contextUsers=0
        this.sources=new Map()
        this.readers=new Set()
    }
    get inputs() {
        return this.sources.size
    }
    // The voice of an agent has no track. It is a source, not a microphone.
    get microphones() {
        return Array.from(this.sources.values()).filter(Boolean).length
    }
    set(volume,muted) {
        const previous=this.volume
        this.volume=muted||!Number.isFinite(volume)?0:Math.min(2,Math.max(0,volume))
        if (!previous && this.volume) this.audibleSince=Math.round(performance.now()*1000)
        for (const node of [this.gain,this.speaker]) if (node) node.gain.value=this.volume
    }
    // Plays one source on the speakers, for desktop capture. It obeys volume and mute like the program.
    monitor(source,on) {
        if (on===Boolean(this.speaker)) return
        if (on) {
            this.speaker=this.context.createGain()
            this.speaker.gain.value=this.volume
            source.connect(this.speaker)
            this.speaker.connect(this.context.destination)
        } else {
            source.disconnect(this.speaker)
            this.speaker.disconnect()
            this.speaker=null
        }
    }
    acquire() {
        if (this.closed) throw Error('Audio mixer closed')
        this.context??=new AudioContext({sampleRate:48000})
        this.contextUsers++
        return this.context
    }
    attach(analyser,track) {
        if (this.closed) throw Error('Audio mixer closed')
        if (!this.output) {
            const ctx=this.context
            const gain=ctx.createGain()
            gain.gain.value=this.volume
            const meter=ctx.createAnalyser()
            meter.fftSize=1024
            gain.connect(meter)
            const silentClock=ctx.createConstantSource()
            silentClock.offset.value=0
            silentClock.connect(gain)
            const destination=ctx.createMediaStreamDestination()
            meter.connect(destination)
            silentClock.start()
            this.silentClock=silentClock
            this.gain=gain
            this.meter=meter
            this.samples=new Float32Array(meter.fftSize)
            this.output=destination.stream.getAudioTracks()[0]
        }
        analyser.connect(this.gain)
        this.sources.set(analyser,track)
        this.inputsChanged()
    }
    inputsChanged() {
        this.audibleSince=Math.round(performance.now()*1000)
        const source=this.singleMic()
        for (const reader of this.readers) reader.switchTo(source)
    }
    singleMic() {
        if (this.sources.size!==1) return null
        const [track]=this.sources.values()
        return track?.readyState==='live'?track:null
    }
    reader(track) {
        return new ProgramReader(this,track)
    }
    release(analyser) {
        if (this.sources.delete(analyser)) this.inputsChanged()
        this.contextUsers--
        if (!this.contextUsers && !this.output && this.context) {
            this.context.close()
            this.context=null
        }
    }
    level() {
        if (!this.inputs || !this.volume || !this.meter || this.context.state!=='running') return 0
        this.meter.getFloatTimeDomainData(this.samples)
        return Math.min(1,rms(this.samples))
    }
    track() {
        return this.output?.readyState==='live'?this.output:null
    }
    close() {
        this.closed=true
        for (const reader of this.readers) reader.cancel().catch(()=>{})
        this.sources.clear()
        this.silentClock?.stop()
        this.output?.stop()
        this.context?.close()
        this.silentClock=this.output=this.context=this.gain=this.speaker=this.meter=this.samples=null
    }
}
