import assert from 'node:assert/strict'
import test from 'node:test'
import {Mixer} from './audio.js'
import {Voice,cueShape} from './voice.js'

const near=(x,y,e=1e-6)=>assert.ok(Math.abs(x-y)<=e,x+' != '+y)

// Web Audio with a clock the test moves. The analyser hears a level, the graph keeps its connections.
function studio(t,{locked=false}={}) {
    const world={time:100,skew:0,locked,contexts:[],sources:[],heard:0}
    t.mock.method(performance,'now',()=>world.time*1000)
    class Node {
        outputs=new Set()
        connect(to) {this.outputs.add(to);return to}
        disconnect(to) {to?this.outputs.delete(to):this.outputs.clear()}
    }
    const param=value=>({value,events:[],
        setValueAtTime(x,at) {this.events.push([x,at])},
        linearRampToValueAtTime(x,at) {this.events.push([x,at])},
        cancelScheduledValues() {this.events=[]}})
    globalThis.AudioContext=class {
        sampleRate=48000
        state='suspended'
        destination=new Node()
        constructor() {world.contexts.push(this)}
        // The audio clock has its own zero.
        get currentTime() {return world.time-90+world.skew}
        createGain() {return Object.assign(new Node(),{gain:param(1)})}
        createDelay() {return Object.assign(new Node(),{delayTime:param(0)})}
        createAnalyser() {
            return Object.assign(new Node(),{getFloatTimeDomainData:samples=>{
                for (let i=0;i<samples.length;i++) samples[i]=world.heard*Math.sin(i*.12)
            }})
        }
        createConstantSource() {return Object.assign(new Node(),{offset:param(1),start(){},stop(){}})}
        createMediaStreamDestination() {
            return Object.assign(new Node(),{stream:{getAudioTracks:()=>[{readyState:'live',stop(){}}]}})
        }
        createBufferSource() {
            const source=Object.assign(new Node(),{
                start(at) {
                    if (at<0) throw RangeError('The start time provided is less than the minimum bound (0).')
                    this.from=at
                },
                stop(at=0) {this.to=at}})
            world.sources.push(source)
            return source
        }
        async decodeAudioData(bytes) {
            if (world.decoding) await world.decoding
            if (bytes.byteLength<8) throw Error('Unable to decode audio data')
            return {duration:bytes.byteLength/1000}
        }
        resume() {
            if (world.locked) return new Promise(()=>{})
            this.state='running'
            return Promise.resolve()
        }
        close() {}
    }
    const mixer=new Mixer(),voice=new Voice(mixer),slot={},log=[]
    const say=(name,args,at=slot)=>voice.say(at,{id:name,...args},
        (state,by)=>log.push([name,state,Math.round(world.time*1000)/1000,...by?[by]:[]]))
    const run=(seconds,at=slot)=>{
        let reading
        for (const end=world.time+seconds;world.time<end-1e-9;) {
            world.time+=.01
            reading=voice.reading(at,world.time)
        }
        return reading
    }
    return {world,mixer,voice,slot,log,say,run}
}
const wav=ms=>new ArrayBuffer(ms)

test('speech starts while the audio clock is still at zero',async t=>{
    const s=studio(t)
    s.world.skew=-10
    let reads=0
    t.mock.method(performance,'now',()=>s.world.time*1000+.1*reads++)
    await s.say('first',{bytes:wav(300)})
    assert.equal(s.world.sources[0].from,0)
})

test('cues blend over 40 ms, also when they follow each other faster, and close on N',()=>{
    const cues=[{t:100,vowel:'A'},{t:300,vowel:'O',level:.5},{t:320,vowel:'I'},{t:500},{t:600,vowel:'U'}]
    assert.equal(cueShape(cues,.05).mouth,0)
    near(cueShape(cues,.12).weights.A,.5)
    near(cueShape(cues,.2).mouth,1)
    near(cueShape(cues,.31).weights.A,.5)
    near(cueShape(cues,.31).weights.O,.25)
    near(cueShape(cues,.36).weights.I,1)
    assert.equal(cueShape(cues,.55).mouth,0)
    near(cueShape(cues,99).weights.U,1)
    near(cueShape(cues,.2).smile,.72*.14)
    let last=cueShape(cues,0)
    for (let s=0;s<.7;s+=.001) {
        const next=cueShape(cues,s)
        assert.ok(Math.abs(next.mouth-last.mouth)<.051 && Math.abs(next.width-last.width)<.1,'jump at '+s)
        last=next
    }
})

test('cues alone move the lips in silence, need no sound at all and end at the last one',async t=>{
    const {world,voice,slot,log,say,run}=studio(t,{locked:true})
    const cues=[{t:0,vowel:'A'},{t:420}]
    assert.deepEqual(await say('a',{cues}),{durationMs:420,audible:false,mouth:'cues',startAt:100,endAt:100.42})
    near(run(.2).voice.mouth,1)
    assert.deepEqual(log,[['a','settled',100.01]])
    assert.ok(voice.busy(slot))
    assert.equal(run(.3),undefined)
    assert.deepEqual(log[1],['a','ended',100.42])
    assert.ok(!voice.busy(slot))
    assert.equal(world.contexts.length,0)
    assert.equal(voice.state,'off')
})

test('a wav reaches the mix 60 ms after the lips hear it, on one bus that is no microphone',async t=>{
    const {world,mixer,voice,slot,log,say,run}=studio(t)
    const said=await say('a',{bytes:wav(1000),gain:.5})
    assert.deepEqual(said,{durationMs:1000,audible:true,mouth:'wav',startAt:100,endAt:101})
    const [source]=world.sources
    near(source.from,10)
    const [volume]=source.outputs,[analyser]=volume.outputs,[delay]=analyser.outputs,[bus]=delay.outputs
    assert.equal(volume.gain.value,.5)
    assert.equal(delay.delayTime.value,.06)
    assert.deepEqual([...bus.outputs],[mixer.gain])
    assert.equal(mixer.inputs,1)
    assert.equal(mixer.microphones,0)
    assert.equal(mixer.singleMic(),null)
    assert.ok(mixer.track())
    assert.equal(run(.05).voice.mouth,0)
    assert.deepEqual(log,[])
    world.heard=.2
    assert.ok(run(.05).voice.level>.9)
    assert.deepEqual(log,[['a','settled',100.06]])
    run(.9)
    assert.equal(log.length,1)
    run(.1)
    assert.deepEqual(log[1],['a','ended',101.06])
    assert.equal(voice.reading(slot,world.time),undefined)
    // A second performer speaks on the same bus. With the mix muted the lips go on.
    mixer.set(1,true)
    const other={}
    assert.equal((await say('b',{bytes:wav(500)},other)).audible,false)
    assert.ok(run(.1,other).voice.level>.9)
    assert.equal(mixer.inputs,1)
    assert.equal(voice.reading(slot,world.time),undefined)
})

test('with a wav the cues shape the lips, in time with the delayed sound',async t=>{
    const {world,say,run}=studio(t)
    world.heard=.2
    const {mouth,durationMs}=await say('a',{bytes:wav(900),cues:[{t:0},{t:200,vowel:'U'}]})
    assert.deepEqual([mouth,durationMs],['cues',900])
    near(run(.2).voice.mouth,0)
    near(run(.02).voice.weights.U,.5,.001)
    near(run(.3).voice.weights.U,1)
})

test('locked sound is refused within a second with a code, leaves the mix alone and opens later',async t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    const {world,mixer,voice,slot,say}=studio(t,{locked:true})
    const refused=assert.rejects(say('a',{bytes:wav(500)}),{code:'audio_locked'})
    t.mock.timers.tick(1000)
    await refused
    assert.equal(voice.state,'locked')
    assert.equal(mixer.inputs,0)
    assert.equal(mixer.track(),null)
    assert.ok(!voice.busy(slot))
    world.locked=false
    await voice.open()
    await voice.open()
    assert.equal(voice.state,'ready')
    assert.equal(mixer.inputs,1)
    assert.equal(world.contexts.length,1)
})

test('a new speech cuts the one that plays, a queued one joins without a gap, a bad file changes nothing',async t=>{
    const {world,log,say,run}=studio(t)
    const first=await say('one',{bytes:wav(1000)})
    run(.3)
    await assert.rejects(say('bad',{bytes:wav(3)}),{code:'file_refused'})
    // The audio clock ran a little fast, and the caller rounds. The sound still joins exactly.
    world.skew=.004
    const second=await say('two',{bytes:wav(500),startAt:first.endAt+.011})
    assert.equal(world.sources[1].from,world.sources[0].from+1)
    assert.equal(second.startAt,first.endAt)
    assert.equal(world.sources[0].to,undefined)
    run(.8)
    assert.deepEqual(log.map(x=>x.slice(0,2)),[['one','settled'],['one','ended'],['two','settled']])
    await say('later',{bytes:wav(500),startAt:world.time+5})
    const at=world.time
    await say('three',{bytes:wav(700)})
    assert.deepEqual(log.at(-1),['later','replaced',Math.round(at*1000)/1000,'three'])
    const {events}=[...world.sources[1].outputs][0].gain
    const cut=at-90+world.skew
    events.flat().forEach((x,i)=>near(x,[1,cut,0,cut+.05][i]))
    assert.equal(events.length,2)
    near(world.sources[1].to,cut+.05)
    run(.2)
    assert.deepEqual(log.slice(-2).map(x=>x.toSpliced(2,1)),[['three','settled'],['two','replaced','three']])
    run(1)
    assert.deepEqual(log.at(-1).slice(0,2),['three','ended'])
})

test('a stop fades sound and lips, cancels what waits, and wins over a file that is still decoding',async t=>{
    const {world,voice,slot,log,say,run}=studio(t)
    const cues=[{t:0,vowel:'A'},{t:2000}]
    await say('now',{bytes:wav(2000),cues})
    const next=await say('next',{cues,startAt:102})
    assert.equal(next.startAt,102)
    run(.5)
    voice.stop(slot,.2)
    assert.deepEqual(log.slice(1),[['next','cancelled',100.5]])
    near(world.sources[0].to,10.7)
    near(run(.1).voice.mouth,.5)
    run(.3)
    assert.deepEqual(log.at(-1),['now','cancelled',100.76])
    assert.ok(!voice.busy(slot))

    const gate=Promise.withResolvers()
    world.decoding=gate.promise
    const slow=say('slow',{bytes:wav(900)})
    await new Promise(setImmediate)
    voice.stop(slot,.2)
    const older=say('older',{bytes:wav(900)})
    await say('newer',{cues})
    gate.resolve()
    assert.equal(await slow,undefined)
    assert.equal(await older,undefined)
    assert.deepEqual(log.slice(-2).map(x=>x.slice(0,2)),[['slow','cancelled'],['older','replaced']])
    assert.equal(world.sources.length,1)
    // Something already due to be cut later stops at once all the same.
    await say('cutter',{cues,startAt:world.time+1})
    voice.stop(slot,0)
    run(.01)
    assert.ok(!voice.busy(slot))
})

test('a stop shortens a fade that is under way, and nothing makes stopped speech louder again',async t=>{
    const {world,voice,slot,log,say,run}=studio(t)
    const cues=[{t:0,vowel:'A'},{t:9000}]
    const ramp=i=>[...world.sources[i].outputs][0].gain.events.flat()
    await say('a',{bytes:wav(10000),cues})
    run(1)
    voice.stop(slot,2)
    near(run(1).voice.mouth,.5)
    // A later speech cuts it at once, from where the fade is.
    await say('b',{bytes:wav(500),startAt:world.time+.5})
    ramp(0).forEach((x,i)=>near(x,[.5,12,0,12.05][i]))
    near(world.sources[0].to,12.05)
    run(.2)
    assert.deepEqual(log.slice(1).map(x=>x.slice(0,2)),[['a','cancelled']])
    await say('c',{bytes:wav(10000),cues})
    run(1)
    voice.stop(slot,3)
    run(.3)
    voice.stop(slot,.1)
    ramp(2).forEach((x,i)=>near(x,[.9,13.5,0,13.6][i]))
    // A slower stop does not draw it out.
    near(run(.05).voice.mouth,.45)
    voice.stop(slot,3)
    near(world.sources[2].to,13.6)
    run(.2)
    assert.ok(!voice.busy(slot))
})

test('a speech joins only a sound that still plays to its end, and otherwise starts at its own time',async t=>{
    const {world,voice,slot,say,run}=studio(t)
    await say('a',{bytes:wav(10000)})
    run(1)
    voice.stop(slot,.25)
    run(.24)
    const b=await say('b',{bytes:wav(1000)})
    near(world.sources[1].from,11.24)
    near(b.startAt,world.time)
    // b ended 20 ms ago: what follows c must wait for the whole of c.
    run(1.02)
    const c=await say('c',{bytes:wav(1000)})
    near(world.sources[2].from,12.26)
    await say('d',{bytes:wav(1000),startAt:c.endAt})
    near(world.sources[3].from,13.26)
})

test('the monitor plays the voice, never a microphone, and obeys mute and volume',async t=>{
    const {world,mixer,voice}=studio(t)
    voice.monitor(true)
    assert.equal(world.contexts.length,0)
    const context=mixer.acquire(),mic=context.createAnalyser()
    mixer.attach(mic,{readyState:'live'})
    await voice.open()
    assert.equal(mixer.microphones,1)
    const speaker=[...voice.bus.outputs].find(x=>x!==mixer.gain)
    assert.deepEqual([...speaker.outputs],[context.destination])
    assert.deepEqual([...mic.outputs],[mixer.gain])
    assert.equal(speaker.gain.value,1)
    mixer.set(.4,false)
    assert.equal(speaker.gain.value,.4)
    mixer.set(1,true)
    assert.equal(speaker.gain.value,0)
    voice.monitor(true)
    assert.equal(voice.bus.outputs.size,2)
    voice.monitor(false)
    assert.deepEqual([...voice.bus.outputs],[mixer.gain])
    assert.equal(speaker.outputs.size,0)
})
