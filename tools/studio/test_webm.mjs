import assert from 'node:assert/strict'
import test from 'node:test'
import {cluster,webmHeader,ProgramEncoder,AudioClock,waitForVideo} from './webm.js'

globalThis.AudioData=class {
    constructor(data) {Object.assign(this,data)}
    close() {}
}

function microphoneBlock(timestamp) {
    const left=Float32Array.from({length:480},(_,i)=>(i+1)/512)
    const right=left.map(x=>-x)
    return {timestamp,numberOfChannels:2,numberOfFrames:480,sampleRate:48000,left,right,
        copyTo(samples,{planeIndex,frameOffset=0}) {
            samples.set([left,right][planeIndex].subarray(frameOffset))
        }}
}

test('the microphone keeps only stereo samples at or after the output origin',()=>{
    const origin=2000000
    const clock=new AudioClock(origin)
    const sent=[]
    const encoder={encode:block=>sent.push(block)}
    clock.encode(encoder,microphoneBlock(origin-15000))
    assert.equal(sent.length,0)
    const block=microphoneBlock(origin-5000)
    clock.encode(encoder,block)
    clock.encode(encoder,microphoneBlock(origin+5000))
    assert.deepEqual(sent.map(x=>[x.timestamp-origin,x.numberOfFrames]),[[0,240],[5000,480]])
    assert.equal(sent[0].numberOfChannels,2)
    assert.deepEqual(sent[0].data.subarray(0,240),block.left.subarray(240))
    assert.deepEqual(sent[0].data.subarray(240),block.right.subarray(240))
})

test('a late microphone starts with silence before normal clock correction resumes',()=>{
    const origin=2000000
    const clock=new AudioClock(origin)
    const sent=[]
    const encoder={encode:block=>sent.push(block)}
    assert.throws(()=>clock.encode(encoder,microphoneBlock(origin-1100000)),/timing/)
    assert.throws(()=>clock.encode(encoder,{...microphoneBlock(origin-5000),sampleRate:44100}),/48 kHz/)
    clock.encode(encoder,microphoneBlock(origin+6000))
    clock.encode(encoder,microphoneBlock(origin+22000))
    assert.deepEqual(sent.map(x=>[x.timestamp-origin,x.numberOfFrames]),[[0,288],[6000,480],[16000,481]])
    assert.deepEqual(sent[0].data,new Float32Array(288*2))
})

test('the microphone follows the stage clock after a missing buffer and slow clock drift',()=>{
    const origin=2000000
    const clock=new AudioClock(origin)
    const encoder={count:0,encode(x) {this.count+=x.numberOfFrames}}
    function process(i) {
        clock.encode(encoder,{timestamp:origin+i*10001,numberOfChannels:2,sampleRate:48000,
            numberOfFrames:480,copyTo:samples=>samples.fill(.2)})
    }
    process(0)
    process(8)
    assert.equal(encoder.count,9*480)
    for (let i=9;i<12000;i++) process(i)
    assert.ok(Math.abs(encoder.count/48-120012)<6)
    assert.throws(()=>process(13000),/timing/)
})

test('WebM tracks match the microphone opt-in and preserve millisecond times past one hour',()=>{
    const mute=Buffer.concat(webmHeader(1920,1080,0))
    assert.equal(mute.readUInt32BE(),0x1a45dfa3)
    assert.ok(mute.includes('V_VP8'))
    assert.ok(!mute.includes('A_OPUS'))
    assert.ok(Buffer.concat(webmHeader(960,540,2)).includes('OpusHead'))
    const header={track:1,ms:3600000,key:true,data:new Uint8Array(127)}
    const bytes=Buffer.from(cluster([header,{...header,track:2,ms:3600123}]))
    assert.equal(bytes.readUInt32BE(),0x1f43b675)
    assert.ok(bytes.includes(Buffer.from('e78336ee80','hex')))
    assert.ok(bytes.includes(Buffer.from([130,0,123,128])))
    assert.throws(()=>cluster([header,{...header,ms:0}]),/timestamps/)
})

function fixture() {
    const snapshots=[]
    globalThis.MediaStream=class {
        getAudioTracks() {return []}
    }
    globalThis.VideoFrame=class {
        constructor(stage,options) {Object.assign(this,options);snapshots.push(this)}
        close() {this.closed=true}
    }
    globalThis.VideoEncoder=class {
        constructor({output}) {this.output=output}
        frames=[]
        encodeQueueSize=0
        configure() {this.state='configured'}
        encode(frame,{keyFrame}) {frame.keyFrame=keyFrame;this.frames.push(frame)}
        async flush() {
            for (const f of this.frames) this.output(chunk(f.timestamp))
        }
        close() {this.state='closed'}
    }
    const stage={width:960,height:540}
    return {...start(stage),stage,snapshots}
}

function start(stage) {
    const recorder=new ProgramEncoder(stage,null,3500)
    const pieces=[],errors=[]
    recorder.ondataavailable=e=>pieces.push(e.data)
    recorder.onstop=()=>pieces.push('done')
    recorder.onerror=e=>errors.push(e.error.message)
    recorder.start(500)
    return {recorder,pieces,errors}
}

const chunk=timestamp=>({timestamp,type:'key',byteLength:8,copyTo:dest=>dest.fill(99)})

test('pacing counts submitted frames even after dequeue and releases skipped timestamps',async t=>{
    let now=800
    t.mock.method(performance,'now',()=>now)
    assert.equal(waitForVideo({},4),undefined)
    const {recorder,stage}=fixture()
    const {video}=recorder
    assert.equal(waitForVideo(stage,4),undefined)
    recorder.present(1)
    assert.equal(waitForVideo(stage,1),undefined)
    now+=40
    recorder.present(2)
    assert.equal(video.encodeQueueSize,0)
    assert.equal(waitForVideo(stage,0),undefined)
    let resumed=false
    const wait=waitForVideo(stage,1).then(()=>resumed=true)
    await Promise.resolve()
    assert.equal(resumed,false)
    video.output(chunk(video.frames[1].timestamp))
    await Promise.resolve()
    assert.equal(resumed,true)
    await wait
    assert.equal(waitForVideo(stage,4),undefined)
    await recorder.stop(true)
})

test('a stalled codec cannot permanently block the desk and the last close frees it',async t=>{
    const {recorder,stage}=fixture()
    recorder.present(1)
    const timer=t.mock.method(globalThis,'setTimeout',()=>0)
    const timeout=waitForVideo(stage,2)
    const [resume,ms]=timer.mock.calls[0].arguments
    assert.equal(ms,100)
    resume()
    await timeout
    const closing=waitForVideo(stage,2)
    assert.ok(closing instanceof Promise)
    await recorder.stop(true)
    await closing
    assert.equal(waitForVideo(stage,3),undefined)
})

test('late VP8 output stays inside each session even across a join on the same clock tick',async t=>{
    let now=12345
    t.mock.method(performance,'now',()=>now)
    const {recorder,stage,errors}=fixture()
    const {video}=recorder
    recorder.present(1)
    const live=start(stage)
    live.recorder.present(2)
    video.output(chunk(video.frames[0].timestamp))
    video.output({...chunk(video.frames[1].timestamp),type:'delta'})
    assert.equal(live.recorder.pending.length,0)
    now+=40
    recorder.present(3)
    assert.ok(video.frames[2].keyFrame)
    let finish
    video.flush=()=>new Promise(resolve=>{finish=resolve})
    const stopped=recorder.stop()
    await new Promise(resolve=>setImmediate(resolve))
    video.output(chunk(video.frames[2].timestamp))
    now+=40
    live.recorder.present(4)
    video.output({...chunk(video.frames[3].timestamp),type:'delta'})
    finish()
    await stopped
    assert.equal(recorder.latest[1],40)
    assert.equal(video.state,'configured')
    assert.deepEqual(live.recorder.pending.map(p=>[p.ms,p.key]),[[40,true],[80,false]])
    assert.deepEqual([...errors,...live.errors],[])
    live.recorder.close()
    assert.equal(video.state,'closed')
})

test('pressure retains one fresh snapshot with its original timestamp and closes it on release',t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,snapshots}=fixture()
    const {video}=recorder
    video.encodeQueueSize=2
    for (let seq=0;seq<5;seq++) {
        recorder.present(seq)
        now+=40
    }
    assert.equal(snapshots.filter(frame=>!frame.closed).length,1)
    assert.equal(video.frames.length,0)
    video.encodeQueueSize=1
    video.ondequeue()
    assert.deepEqual(video.frames.map(f=>[f.timestamp,f.keyFrame]),[[4160000,true]])
    video.encodeQueueSize=2
    recorder.present(6)
    recorder.close()
    assert.ok(snapshots.every(frame=>frame.closed))
    assert.equal(video.state,'closed')
})

test('a busy video encoder drops interim frames and drains the final frame before stop',async()=>{
    const {recorder,pieces,errors}=fixture()
    recorder.video.encodeQueueSize=3
    recorder.present()
    assert.equal(recorder.video.frames.length,0)
    await recorder.stop()
    await recorder.stop()
    assert.equal(recorder.video.frames.length,1)
    assert.ok(recorder.video.frames[0].closed)
    assert.equal(recorder.video.state,'closed')
    assert.deepEqual(errors,[])
    assert.equal(pieces.length,2)
    assert.equal(pieces[1],'done')
    assert.ok(Buffer.from(await pieces[0].arrayBuffer()).includes(Buffer.alloc(8,99)))
})

test('a flush without a decodable first frame fails the take and still closes the encoder',async()=>{
    const {recorder,pieces,errors}=fixture()
    const {video}=recorder
    video.flush=async()=>video.output({...chunk(video.frames[0].timestamp),type:'delta'})
    await recorder.stop()
    assert.equal(video.state,'closed')
    assert.equal(errors.length,1)
    assert.deepEqual(pieces,['done'])
})

test('slow tracks hold the next cluster, and an invalid clock fails the program',()=>{
    const {recorder,pieces,errors}=fixture()
    recorder.latest[2]=-1
    recorder.receive(1,chunk(recorder.origin))
    recorder.receive(1,chunk(recorder.origin+510000))
    assert.equal(pieces.length,0)
    recorder.receive(2,chunk(recorder.origin+550000))
    assert.equal(pieces.length,1)
    assert.deepEqual(recorder.pending.map(p=>p.ms),[550])
    recorder.receive(2,chunk(recorder.origin+540000))
    assert.deepEqual(errors,['Media encoder lost synchronization'])
})
