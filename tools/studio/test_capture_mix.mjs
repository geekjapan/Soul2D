import assert from 'node:assert/strict'
import test from 'node:test'
import {Mixer} from './audio.js'
import {Capture} from './camera.js'
import {ProgramEncoder} from './webm.js'

const tick=()=>new Promise(resolve=>setImmediate(resolve))

class Track {
    kind='audio'
    readyState='live'
    sinks=new Set()
    clone() {return Object.assign(new Track(),{sinks:this.sinks})}
    stop() {this.readyState='ended'}
    getSettings() {return {channelCount:2,sampleRate:48000}}
    fail(message) {
        for (const sink of this.sinks) sink.error(Error(message))
        this.sinks.clear()
    }
    send(ms,levels,rate=48000) {
        for (const sink of this.sinks) {
            const data=Float32Array.from(levels.flatMap(x=>Array(480).fill(x)))
            sink.enqueue(new AudioData({timestamp:ms*1000,numberOfFrames:480,numberOfChannels:levels.length,
                sampleRate:rate,format:'f32-planar',data}))
        }
    }
}

globalThis.MediaStream=class {
    constructor(tracks) {this.tracks=tracks}
    getTracks() {return this.tracks}
    getAudioTracks() {return this.tracks}
}
globalThis.MediaStreamTrackProcessor=class {
    constructor({track}) {
        if (track.unreadable) throw Error('Unsupported track')
        let sink
        this.readable=new ReadableStream({
            start:controller=>track.sinks.add(sink=controller),
            cancel:()=>track.sinks.delete(sink)
        })
    }
}
globalThis.AudioContext=class {
    sampleRate=48000
    createMediaStreamSource() {return {connect(){},disconnect(){}}}
    createAnalyser() {return {connect(){},disconnect(){}}}
    createGain() {return {gain:{},connect(){}}}
    createConstantSource() {return {offset:{},connect(){},start(){},stop(){}}}
    createMediaStreamDestination() {return {stream:new MediaStream([new Track()])}}
    async resume() {}
    close() {}
}
globalThis.AudioData=class {
    constructor(data) {Object.assign(this,data)}
    copyTo(out,{planeIndex,frameOffset=0}) {
        const start=this.numberOfFrames*planeIndex
        out.set(this.data.subarray(start+frameOffset,start+this.numberOfFrames))
    }
    close() {this.closed=true}
}
globalThis.AudioEncoder=class {
    sent=[]
    samples=[]
    encodeQueueSize=0
    configure() {}
    encode(block) {
        assert.ok(!block.closed)
        this.sent.push([block.timestamp/1000,block.data[0],block.data[block.numberOfFrames]])
        this.samples.push(block.data)
    }
    close() {}
}
globalThis.VideoEncoder=class {
    configure() {}
    close() {}
}

async function fixture(t,inputs) {
    let now=1000
    t.mock.method(performance,'now',()=>now)
    navigator.mediaDevices={getUserMedia:async({audio})=>{
        const mic=Object.assign(new Track(),{requested:audio.deviceId?.exact})
        return new MediaStream([mic])
    }}
    const mixer=new Mixer(),stage={width:960,height:540}
    const first=new Capture(()=>{},mixer),second=new Capture(()=>{},mixer)
    await first.start(false,true,false,inputs)
    const mixed=mixer.track(),raw=first.stream.getAudioTracks()[0],errors=[]
    function start() {
        const output=new ProgramEncoder(stage,mixed,3500,mixer)
        output.onerror=({error})=>errors.push(error.message)
        output.onstop=()=>{}
        output.start(500)
        t.after(()=>output.close())
        return output
    }
    return {mixer,first,second,mixed,raw,start,errors,advance:ms=>now+=ms}
}

function selectableMic(t) {
    t.mock.timers.enable({apis:['setTimeout']})
    globalThis.MediaStreamTrackGenerator=class extends Track {
        writable=new WritableStream({write:block=>{
            for (const sink of this.sinks) sink.enqueue(new AudioData({...block}))
        }})
    }
    t.after(()=>delete globalThis.MediaStreamTrackGenerator)
    return {microphoneId:'stage'}
}

test('a sound server moving an open mic cannot send the replacement to either output',async t=>{
    const {first,raw,mixed,mixer,start,errors,advance}=await fixture(t,selectableMic(t))
    t.after(()=>first.stop())
    const mic={kind:'audioinput',deviceId:'stage'}
    assert.equal(raw.requested,'stage')
    navigator.mediaDevices.enumerateDevices=async()=>[mic]
    const take=start(),live=start()
    raw.send(1000,[.25])
    await tick()
    t.mock.timers.tick(100)
    await tick()
    for (const output of [take,live]) assert.deepEqual(output.audio.sent,[[1000,.25,.25]])
    advance(10)
    const check=Promise.withResolvers()
    navigator.mediaDevices.enumerateDevices=()=>check.promise
    raw.send(1010,[.875])
    await tick()
    t.mock.timers.tick(100)
    await tick()
    assert.equal(raw.readyState,'live')
    check.resolve([{kind:'videoinput',deviceId:'stage'},{kind:'audioinput',deviceId:'other'}])
    await tick()
    assert.equal(raw.readyState,'ended')
    assert.equal(mixer.inputs,0)
    mixed.send(1010,[.875,.875])
    await tick()
    for (const output of [take,live]) assert.deepEqual(output.audio.sent,[[1000,.25,.25],[1010,0,0]])
    assert.deepEqual(errors,[])
})

for (const reason of ['timeout','denied','reassigned']) {
    test('selected microphone closes without releasing queued samples on '+reason,async t=>{
        const {first,raw,mixer,start}=await fixture(t,selectableMic(t))
        t.after(()=>first.stop())
        const check=Promise.withResolvers()
        const available=[{kind:'audioinput',deviceId:'stage'}]
        navigator.mediaDevices.enumerateDevices=()=>check.promise
        const take=start()
        raw.send(1000,[.75])
        await tick()
        t.mock.timers.tick(100)
        if (reason==='timeout') t.mock.timers.tick(500)
        if (reason==='denied') check.reject(Error('Permission revoked'))
        if (reason==='reassigned') raw.getSettings=()=>({deviceId:'replacement'})
        check.resolve(available)
        await tick()
        assert.equal(raw.readyState,'ended')
        assert.equal(mixer.inputs,0)
        assert.equal(first.waveform(),undefined)
        assert.deepEqual(take.audio.sent,[])
    })
}

test('a device check covers only the samples already received and the mic that started it',async t=>{
    const {first,raw,mixer,start}=await fixture(t,selectableMic(t))
    t.after(()=>first.stop())
    const check=Promise.withResolvers()
    navigator.mediaDevices.enumerateDevices=()=>check.promise
    const take=start()
    t.mock.timers.tick(100)
    await tick()
    raw.send(1000,[.875])
    await tick()
    check.resolve([{kind:'audioinput',deviceId:'stage'}])
    await tick()
    assert.deepEqual(take.audio.sent,[])
    const late=Promise.withResolvers()
    navigator.mediaDevices.enumerateDevices=()=>late.promise
    t.mock.timers.tick(100)
    await tick()
    await first.start(false,true,false)
    late.resolve([])
    await tick()
    assert.equal(mixer.inputs,1)
    assert.equal(first.stream.getAudioTracks()[0].readyState,'live')
    assert.deepEqual(take.audio.sent,[])
})

test('a delayed Web Audio mix cannot shift a single mic or expose samples captured while muted',async t=>{
    const {mixer,raw,mixed,start,advance,errors}=await fixture(t)
    const {audio}=start()
    mixer.set(.5,false)
    raw.send(1000,[.5,-.25])
    mixed.send(1100,[.25,-.125])
    await tick()
    assert.deepEqual(audio.sent,[[1000,.25,-.125]])
    advance(10)
    mixer.set(1,true)
    raw.send(1010,[.5])
    await tick()
    advance(20)
    mixer.set(2,false)
    raw.send(1020,[.25])
    raw.send(1030,[.25])
    await tick()
    assert.deepEqual(audio.sent.slice(1),[[1010,0,0],[1020,0,0],[1030,.5,.5]])
    assert.deepEqual(errors,[])
})

test('a second mic, disconnection and rejoin switch both outputs without replaying the previous reader',async t=>{
    const {mixer,first,second,raw,mixed,start,advance,errors}=await fixture(t)
    const live=start(),take=start()
    raw.send(1000,[.25])
    await tick()
    advance(10)
    await second.start(false,true,false)
    await tick()
    mixer.set(.5,false)
    raw.send(1010,[.25])
    // The Web Audio track already includes the program gain.
    mixed.send(1010,[.75,.75])
    await tick()
    await take.stop(true)
    advance(10)
    mixer.set(1,false)
    mixed.send(1020,[.75,.75])
    second.stop()
    await tick()
    raw.send(1020,[.25])
    await tick()
    advance(10)
    raw.onended()
    await tick()
    mixed.send(1030,[.125,.125])
    await tick()
    advance(10)
    await first.start(false,true,false)
    await tick()
    const next=first.stream.getAudioTracks()[0]
    next.send(1040,[.125])
    await tick()
    assert.deepEqual(take.audio.sent,[[1000,.25,.25],[1010,.75,.75]])
    assert.deepEqual(live.audio.sent,[...take.audio.sent,[1020,.25,.25],[1030,0,0],[1040,.125,.125]])
    live.close()
    assert.equal(next.readyState,'live')
    assert.equal(next.sinks.size+mixed.sinks.size+raw.sinks.size,0)
    assert.deepEqual(errors,[])
})

test('buffered mic and mix blocks from before a duet switch cannot interrupt the program clocks',async t=>{
    const {first,second,raw,mixed,start,advance,errors}=await fixture(t)
    t.after(()=>{first.stop();second.stop()})
    await second.start(false,true,false)
    const take=start(),live=start()
    for (let ms=1000;ms<3400;ms+=10) {
        mixed.send(ms,[.25,.5])
        advance(10)
    }
    await tick()
    second.stop()
    await tick()
    raw.send(1080,[.875])
    raw.send(3400,[.125])
    await tick()
    advance(10)
    await second.start(false,true,false)
    await tick()
    mixed.send(1010,[.875,.875])
    mixed.send(3410,[.5,.25])
    await tick()
    assert.deepEqual(errors,[])
    for (const output of [take,live]) {
        assert.equal(output.audio.sent.length,242)
        assert.deepEqual(output.audio.sent.slice(-2),[[3400,.125,.125],[3410,.5,.25]])
    }
})

test('a standby track does not count as a live mic while a replacement input is opening',async t=>{
    const {mixer,first,mixed}=await fixture(t)
    first.stop()
    const resume=Promise.withResolvers()
    t.mock.method(AudioContext.prototype,'resume',()=>resume.promise)
    const opening=first.start(false,true,false)
    await Promise.resolve()
    assert.equal(mixer.track(),mixed)
    assert.equal(mixer.inputs,0)
    resume.resolve()
    await opening
    assert.equal(mixer.inputs,1)
})

test('closing one raw reader leaves the mic and the other reader live',async t=>{
    const {raw,start,errors}=await fixture(t)
    const live=start(),take=start()
    raw.send(1000,[.5,-.125])
    await tick()
    raw.send(1010,[.25,-.25])
    take.close()
    await tick()
    assert.equal(raw.readyState,'live')
    raw.send(1020,[.125,.25])
    await tick()
    assert.deepEqual(take.audio.sent,[[1000,.5,-.125]])
    assert.deepEqual(live.audio.sent,[[1000,.5,-.125],[1010,.25,-.25],[1020,.125,.25]])
    live.close()
    assert.equal(raw.readyState,'live')
    assert.equal(raw.sinks.size,0)
    assert.deepEqual(errors,[])
})

test('unmute keeps only the samples at and after the change in both planes',async t=>{
    const {mixer,raw,start,advance,errors}=await fixture(t)
    const {audio}=start()
    mixer.set(1,true)
    advance(5)
    mixer.set(.5,false)
    raw.send(1000,[.5,-.25])
    await tick()
    const [samples]=audio.samples
    assert.ok(samples.subarray(0,240).every(x=>x===0))
    assert.ok(samples.subarray(240,480).every(x=>x===.25))
    assert.ok(samples.subarray(480,720).every(x=>x===0))
    assert.ok(samples.subarray(720).every(x=>x===-.125))
    assert.deepEqual(errors,[])
})

test('an unsupported raw input falls back to the existing 48 kHz program track',async t=>{
    const {raw,mixed,start,errors}=await fixture(t)
    const first=start()
    raw.send(1000,[.25],44100)
    await tick()
    raw.unreadable=true
    const second=start()
    mixed.send(1000,[.25,-.125])
    await tick()
    for (const output of [first,second]) assert.deepEqual(output.audio.sent,[[1000,.25,-.125]])
    assert.deepEqual(errors,[])
})

test('a device read failure uses the mix and a subsequent mix failure reaches the output',async t=>{
    const {raw,mixed,start,errors}=await fixture(t)
    const {audio}=start()
    raw.send(1000,[.25,-.25])
    await tick()
    raw.fail('Device unavailable')
    await tick()
    mixed.send(1010,[.125,-.125])
    await tick()
    assert.deepEqual(audio.sent,[[1000,.25,-.25],[1010,.125,-.125]])
    mixed.fail('Mix unavailable')
    await tick()
    assert.deepEqual(errors,['Mix unavailable'])
})
