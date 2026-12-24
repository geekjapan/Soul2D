import assert from 'node:assert/strict'
import test from 'node:test'
import {ProgramEncoder} from './webm.js'

globalThis.MediaStream=class {
    constructor(tracks) {this.tracks=tracks}
    getAudioTracks() {return this.tracks}
}
globalThis.MediaStreamTrackProcessor=class {
    constructor({track}) {
        this.readable=new ReadableStream({
            start:controller=>track.input=controller,
            cancel:()=>track.cancel?.()
        })
    }
}
globalThis.AudioData=class {
    constructor(data) {Object.assign(this,data)}
    close() {this.closed=true}
}
globalThis.AudioEncoder=class {
    sent=[]
    encodeQueueSize=0
    ondequeue=null
    peak=0
    configure() {this.state='configured'}
    encode(block) {
        this.sent.push(block)
        this.peak=Math.max(this.peak,++this.encodeQueueSize)
    }
    dequeue(count=this.encodeQueueSize) {
        this.encodeQueueSize-=count
        this.ondequeue?.()
    }
    async flush() {this.flushed=true}
    close() {this.state='closed'}
}
globalThis.VideoFrame=class {
    constructor(stage,{timestamp}) {this.timestamp=timestamp}
    close() {}
}
globalThis.VideoEncoder=class {
    constructor({output}) {this.output=output}
    configure() {}
    encode({timestamp}) {this.output({timestamp,type:'key',byteLength:1,copyTo:data=>data.fill(1)})}
    async flush() {}
    close() {this.state='closed'}
}

const tick=()=>new Promise(resolve=>setImmediate(resolve))

function session(stage={width:1920,height:1080}) {
    const track={getSettings:()=>({channelCount:2})}
    const recorder=new ProgramEncoder(stage,{clone:()=>track},8000)
    const errors=[],pieces=[],blocks=[]
    recorder.onerror=({error})=>errors.push(error.message)
    recorder.onstop=()=>pieces.push('done')
    recorder.ondataavailable=({data})=>pieces.push(data)
    let frames=0
    function send(count,gap=0) {
        frames+=gap
        for (let i=0;i<count;i++) {
            const timestamp=recorder.origin+Math.round(frames*1e6/48000)
            const block=new AudioData({timestamp,numberOfFrames:128,numberOfChannels:2,sampleRate:48000})
            track.input.enqueue(block)
            blocks.push(block)
            frames+=128
        }
    }
    return {recorder,track,send,blocks,errors,pieces}
}

test('a burst of mic blocks resumes after dequeue without losing audio or stalling another output',async t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    const take=session()
    const live=session(take.recorder.stage)
    take.recorder.start(500)
    live.recorder.start(300)
    const {audio}=take.recorder
    // Four batches of 80 ms each fit the processor buffer as the encoder falls behind.
    for (let i=0;i<4;i++) {
        take.send(30)
        live.send(30)
        await tick()
        live.recorder.audio.dequeue()
    }
    assert.deepEqual(take.errors,[])
    assert.ok(audio.peak<=100)
    assert.ok(audio.sent.length<take.blocks.length)
    assert.deepEqual(live.recorder.audio.sent,live.blocks)
    t.mock.timers.tick(500)
    audio.dequeue()
    await tick()
    assert.deepEqual(audio.sent,take.blocks)
    assert.ok(take.blocks.every(block=>block.closed))
    t.mock.timers.tick(1000)
    assert.deepEqual(take.errors,[])
    assert.deepEqual(live.errors,[])
    await take.recorder.stop(true)
    await live.recorder.stop(true)
})

test('a partial dequeue leaves room for the clock to fill gaps without shifting the mic',async()=>{
    const {recorder,send,blocks,errors}=session()
    recorder.start(500)
    const {audio,origin}=recorder
    send(49)
    await tick()
    send(49)
    await tick()
    send(1,1920)
    send(1,1920)
    await tick()
    audio.dequeue(1)
    await tick()
    assert.ok(audio.peak<=100)
    audio.dequeue()
    await tick()
    assert.deepEqual(errors,[])
    assert.deepEqual(audio.sent.slice(-4).map(b=>[b.timestamp-origin,b.numberOfFrames]),[
        [261333,1920],[301333,128],[304000,1920],[344000,128]
    ])
    assert.ok(blocks.every(block=>block.closed))
    send(1,48001)
    await tick()
    assert.deepEqual(errors,['Microphone timing interrupted'])
    await recorder.stop(true)
})

test('a stuck audio queue still fails when an empty dequeue notification makes no progress',async t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    const {recorder,send,errors}=session()
    recorder.start(500)
    send(50)
    await tick()
    send(50)
    await tick()
    t.mock.timers.tick(800)
    recorder.audio.dequeue(0)
    await tick()
    assert.deepEqual(errors,[])
    t.mock.timers.tick(200)
    await tick()
    assert.deepEqual(errors,['Audio encoder stalled'])
    await recorder.stop(true)
})

for (const discard of [false,true]) {
    test((discard?'discard':'save')+' cancels a full audio queue and stops only once',async t=>{
        t.mock.timers.enable({apis:['setTimeout']})
        const {recorder,track,send,errors,pieces}=session()
        let cancellations=0
        track.cancel=()=>{cancellations++}
        recorder.start(500)
        recorder.present(1)
        send(50)
        await tick()
        send(50)
        await tick()
        await Promise.all([recorder.stop(discard),recorder.stop()])
        assert.equal(recorder.audio.ondequeue,null)
        recorder.audio.dequeue()
        t.mock.timers.tick(9000)
        await tick()
        assert.equal(cancellations,1)
        assert.equal(recorder.audio.state,'closed')
        assert.equal(!!recorder.audio.flushed,!discard)
        assert.deepEqual(errors,[])
        assert.deepEqual(pieces.map(p=>p.type??p),discard?['done']:['video/webm','done'])
    })
}

test('save encodes a mic block already read before flushing, while discard only closes it',async()=>{
    const take=session()
    take.recorder.start(500)
    const flushed=[]
    take.recorder.audio.flush=async()=>flushed.push(...take.recorder.audio.sent)
    take.send(1)
    await take.recorder.stop()
    assert.deepEqual(flushed,take.blocks)
    assert.ok(take.blocks[0].closed)
    assert.deepEqual(take.errors,[])
    const first=session()
    first.recorder.start(500)
    first.send(1)
    await first.recorder.stop(true)
    assert.ok(first.blocks[0].closed)
    assert.deepEqual(first.recorder.audio.sent,[])
})

for (const [name,arrives] of [['reads on to the last picture',150],['keeps what arrived when the mic ends',60]]) {
    test('save behind a busy page '+name,async t=>{
        t.mock.timers.enable({apis:['setTimeout']})
        let now=4000
        t.mock.method(performance,'now',()=>now)
        const {recorder,track,send,blocks,errors,pieces}=session()
        recorder.start(500)
        recorder.present(1)
        send(30)
        await tick()
        now+=250
        recorder.present(2)
        const saved=recorder.stop()
        await tick()
        send(arrives-30)
        await tick()
        if (arrives<150) track.input.close()
        await saved
        // The last picture is at 250 ms. The mic goes on after it, so the sound must not.
        const {sent}=recorder.audio
        assert.deepEqual(sent,blocks.slice(0,sent.length))
        assert.equal(sent.length,arrives<150?arrives:Math.ceil(.25*48000/128))
        assert.deepEqual(errors,[])
        assert.equal(pieces.at(-1),'done')
    })
}

test('save waits at most a second for a silent mic',async t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,errors,pieces}=session()
    recorder.start(500)
    recorder.present(1)
    now+=250
    const saved=recorder.stop()
    await tick()
    assert.deepEqual(pieces,[])
    t.mock.timers.tick(1000)
    await saved
    assert.deepEqual(errors,[])
    assert.equal(pieces.at(-1),'done')
})

test('a mic read error reaches the active output and is ignored after close',async()=>{
    const active=session()
    active.recorder.start(500)
    active.track.input.error(Error('Track ended'))
    await tick()
    assert.deepEqual(active.errors,['Track ended'])
    active.recorder.close()
    const next=session()
    next.recorder.start(500)
    next.track.input.error(Error('Track ended'))
    next.recorder.close()
    await tick()
    assert.deepEqual(next.errors,[])
})

test('a rejected reader cancellation preserves the original startup failure',async t=>{
    t.mock.method(VideoEncoder.prototype,'configure',()=>{throw Error('No VP8')})
    const {recorder,track,errors}=session()
    track.cancel=async()=>{throw Error('Cancel failed')}
    assert.throws(()=>recorder.start(500),/No VP8/)
    recorder.close()
    await tick()
    assert.equal(recorder.audio.state,'closed')
    assert.deepEqual(errors,[])
})

test('a slow reader cancellation cannot flush the other output after a save timeout',async t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    const take=session()
    const live=session(take.recorder.stage)
    const cancelled=Promise.withResolvers()
    take.track.cancel=()=>cancelled.promise
    take.recorder.start(500)
    live.recorder.start(300)
    const flush=t.mock.method(live.recorder.video,'flush')
    const saving=take.recorder.stop()
    t.mock.timers.tick(8000)
    await saving
    cancelled.resolve()
    await tick()
    assert.deepEqual(take.errors,['Media encoder failed to finish'])
    assert.equal(flush.mock.callCount(),0)
    assert.deepEqual(live.errors,[])
    await live.recorder.stop(true)
})
