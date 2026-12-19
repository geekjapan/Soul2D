import assert from 'node:assert/strict'
import test from 'node:test'
import {cluster,webmHeader,ProgramEncoder,AudioClock} from './webm.js'

test('the microphone follows the stage clock after a missing buffer and slow clock drift',()=>{
    const origin=2000000
    const clock=new AudioClock(origin)
    const encoder={count:0,encode(x) {this.count+=x.numberOfFrames}}
    globalThis.AudioData=class {
        constructor(data) {Object.assign(this,data)}
        close() {}
    }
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
    globalThis.MediaStream=class {
        getAudioTracks() {return []}
    }
    globalThis.VideoFrame=class {
        constructor(stage,options) {Object.assign(this,options)}
        close() {this.closed=true}
    }
    globalThis.VideoEncoder=class {
        constructor({output}) {this.output=output}
        frames=[]
        configure() {this.state='configured'}
        encode(frame) {this.frames.push(frame)}
        async flush() {
            for (const f of this.frames) this.output(chunk(f.timestamp))
        }
        close() {this.state='closed'}
    }
    const recorder=new ProgramEncoder({width:960,height:540},null,3500)
    const pieces=[],errors=[]
    recorder.ondataavailable=e=>pieces.push(e.data)
    recorder.onstop=()=>pieces.push('done')
    recorder.onerror=e=>errors.push(e.error.message)
    recorder.start(500)
    return {recorder,pieces,errors}
}

const chunk=timestamp=>({timestamp,type:'key',byteLength:8,copyTo:dest=>dest.fill(99)})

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

test('slow tracks hold the next cluster, and an invalid clock fails the program',()=>{
    const {recorder,pieces,errors}=fixture()
    recorder.latest[2]=-1
    recorder.receive(1,chunk(0))
    recorder.receive(1,chunk(510000))
    assert.equal(pieces.length,0)
    recorder.receive(2,chunk(recorder.origin+550000))
    assert.equal(pieces.length,1)
    assert.deepEqual(recorder.pending.map(p=>p.ms),[550])
    recorder.receive(2,chunk(recorder.origin+540000))
    assert.deepEqual(errors,['Media encoder lost synchronization'])
})
