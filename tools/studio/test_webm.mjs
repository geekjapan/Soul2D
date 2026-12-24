import assert from 'node:assert/strict'
import test from 'node:test'
import {cluster,webmHeader,ProgramEncoder,AudioClock,waitForVideo,probeVp9} from './webm.js'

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
    const mute=Buffer.concat(webmHeader({width:1920,height:1080,codec:'vp8'},0))
    assert.equal(mute.readUInt32BE(),0x1a45dfa3)
    assert.ok(mute.includes('V_VP8'))
    assert.ok(!mute.includes('A_OPUS'))
    assert.ok(!mute.includes(Buffer.from([0x63,0xa2])))
    assert.ok(Buffer.concat(webmHeader({width:960,height:540,codec:'vp8'},2)).includes('OpusHead'))
    // Full range, BT.709 matrix and primaries, sRGB transfer; names without a code are left out.
    const colour={matrix:'bt709',fullRange:true,transfer:'iec61966-2-1',primaries:'bt709'}
    const coloured=space=>Buffer.concat(webmHeader({width:960,height:540,codec:'vp8'},0,space)).toString('hex')
    assert.ok(coloured(colour).includes('55b090'+'55b18101'+'55b98102'+'55ba810d'+'55bb8101'))
    assert.ok(coloured({...colour,matrix:'new',fullRange:null}).includes('55b088'+'55ba810d'+'55bb8101'))
    assert.ok(!mute.toString('hex').includes('55b0'))
    const header={track:1,ms:3600000,key:true,data:new Uint8Array(127)}
    const bytes=Buffer.from(cluster([header,{...header,track:2,ms:3600123}]))
    assert.equal(bytes.readUInt32BE(),0x1f43b675)
    assert.ok(bytes.includes(Buffer.from('e78336ee80','hex')))
    assert.ok(bytes.includes(Buffer.from([130,0,123,128])))
    assert.throws(()=>cluster([header,{...header,ms:0}]),/timestamps/)
})

function installCodecs() {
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
        configure(config) {this.state='configured';this.config=config}
        encode(frame,{keyFrame}) {frame.keyFrame=keyFrame;this.frames.push(frame)}
        async flush() {
            for (const f of this.frames) this.output(chunk(f.timestamp))
        }
        close() {this.state='closed'}
    }
    return snapshots
}

function fixture() {
    const snapshots=installCodecs()
    const stage={width:960,height:540}
    return {...start(stage),stage,snapshots}
}

function start(stage,bitrate=3500) {
    const recorder=new ProgramEncoder(stage,null,bitrate)
    const pieces=[],errors=[]
    recorder.ondataavailable=e=>pieces.push(e.data)
    recorder.onstop=()=>pieces.push('done')
    recorder.onerror=e=>errors.push(e.error.message)
    recorder.start(500)
    return {recorder,pieces,errors}
}

const chunk=timestamp=>({timestamp,type:'key',byteLength:8,copyTo:dest=>dest.fill(99)})

test('VP9 requires a positive support check for the exact stage and bitrate',async()=>{
    installCodecs()
    const hd={width:1920,height:1080},small={width:960,height:540}
    function codec(stage,bitrate) {
        const {recorder}=start(stage,bitrate)
        recorder.close()
        return recorder.video.config.codec
    }
    for (const check of [undefined,async()=>({supported:false}),async()=>{throw Error('Unavailable')}]) {
        VideoEncoder.isConfigSupported=check
        await probeVp9(8000)
        await probeVp9(3500,960,540)
        assert.equal(codec(hd,8000),'vp8')
        assert.equal(codec(small,3500),'vp8')
    }
    VideoEncoder.isConfigSupported=async()=>({supported:true})
    await probeVp9(8000)
    assert.equal(codec(small,3500),'vp8')
    assert.equal(codec({...hd,height:540},8000),'vp8')
    assert.equal(codec({...hd,width:1440},8000),'vp8')
    assert.equal(codec(hd,3500),'vp8')
    assert.equal(codec(hd,8000),'vp09.00.41.08')
    await probeVp9(3500,960,540)
    assert.equal(codec(small,3500),'vp09.00.41.08')
    assert.equal(codec(hd,8000),'vp09.00.41.08')
})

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

test('a pending render reserves the last queue slot until dequeue',async t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,stage}=fixture()
    const {video}=recorder
    recorder.present(1)
    video.encodeQueueSize=1
    assert.equal(waitForVideo(stage,0),undefined)
    const busy=waitForVideo(stage,1)
    assert.ok(busy instanceof Promise)
    let resumed=false
    busy.then(()=>resumed=true)
    video.encodeQueueSize=0
    video.ondequeue()
    await Promise.resolve()
    assert.ok(resumed)
    video.encodeQueueSize=1
    const next=waitForVideo(stage,1)
    now+=40
    recorder.present(2)
    resumed=false
    next.then(()=>resumed=true)
    video.encodeQueueSize=0
    video.ondequeue()
    await Promise.resolve()
    assert.ok(resumed)
    recorder.close()
})

test('an older output cannot displace a visible change while the queue is full',async t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,stage}=fixture()
    const {video}=recorder
    for (let seq=1;seq<=3;seq++) {
        recorder.present(seq)
        now+=40
    }
    video.encodeQueueSize=2
    recorder.present(4)
    const next=waitForVideo(stage,0).then(()=>recorder.present(5))
    now+=168
    video.output(chunk(video.frames[0].timestamp))
    await Promise.resolve()
    video.encodeQueueSize=1
    video.ondequeue()
    video.output(chunk(video.frames[1].timestamp))
    await next
    assert.deepEqual(video.frames.slice(3).map(frame=>frame.timestamp),[4120000,4288000])
    recorder.close()
})

test('a visible change keeps its timestamp when the codec dequeues but delays output',async t=>{
    t.mock.timers.enable({apis:['Date','setTimeout'],now:4000})
    t.mock.method(performance,'now',()=>Date.now())
    const {recorder,stage}=fixture()
    const {video}=recorder
    for (let seq=1;seq<=3;seq++) {
        recorder.present(seq)
        t.mock.timers.tick(40)
    }
    recorder.present(4)
    const next=waitForVideo(stage,0).then(()=>recorder.present(5))
    t.mock.timers.tick(117)
    await Promise.resolve()
    t.mock.timers.tick(54)
    video.output(chunk(video.frames[0].timestamp))
    await Promise.resolve()
    assert.deepEqual(video.frames.slice(3).map(f=>f.timestamp),[4120000])
    t.mock.timers.tick(30)
    video.output(chunk(video.frames[1].timestamp))
    await next
    assert.equal(video.frames[4].timestamp,4321000)
    recorder.close()
})

test('a skipped render frees one reservation even when two sessions share the stage',async t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,stage}=fixture()
    const live=start(stage)
    recorder.present(1)
    now+=40
    recorder.present(2)
    let resumed=false
    waitForVideo(stage,2).then(()=>resumed=true)
    now+=5
    recorder.present(3)
    live.recorder.present(3)
    await Promise.resolve()
    assert.equal(resumed,false)
    now+=5
    recorder.present(4)
    await Promise.resolve()
    assert.equal(resumed,true)
    assert.equal(recorder.video.frames.length,2)
    live.recorder.close()
    recorder.close()
})

test('renders that fill the codec during a wait keep the first visible change',async t=>{
    t.mock.timers.enable({apis:['Date','setTimeout'],now:4000})
    t.mock.method(performance,'now',()=>Date.now())
    const {recorder,stage}=fixture()
    const {video}=recorder
    recorder.present(1)
    // A render started at 100 ms would arrive before the first output at 220 ms.
    const next=waitForVideo(stage,3).then(()=>setTimeout(()=>recorder.present(5),90))
    t.mock.timers.tick(40)
    recorder.present(2)
    t.mock.timers.tick(40)
    recorder.present(3)
    t.mock.timers.tick(20)
    await Promise.resolve()
    t.mock.timers.tick(20)
    recorder.present(4)
    t.mock.timers.tick(70)
    t.mock.timers.tick(30)
    video.output(chunk(video.frames[0].timestamp))
    assert.equal(video.frames[3].timestamp,4120000)
    t.mock.timers.tick(30)
    await next
    t.mock.timers.tick(90)
    video.output(chunk(video.frames[1].timestamp))
    assert.equal(video.frames[4].timestamp,4340000)
    recorder.close()
})

test('a visible redraw survives a long gap after an early frame, once for both outputs',t=>{
    t.mock.timers.enable({apis:['Date','setTimeout'],now:4000})
    t.mock.method(performance,'now',()=>Date.now())
    const {recorder,stage,snapshots}=fixture()
    const live=start(stage)
    const draw=seq=>{recorder.present(seq);live.recorder.present(seq)}
    draw(1)
    t.mock.timers.tick(12)
    draw(2)
    t.mock.timers.tick(9)
    draw(3)
    t.mock.timers.tick(12)
    assert.equal(snapshots.length,1)
    t.mock.timers.tick(1)
    assert.deepEqual(recorder.video.frames.map(f=>f.timestamp),[4000000,4034000])
    assert.equal(recorder.source.lastSeq,3)
    t.mock.timers.tick(105)
    draw(3)
    assert.equal(snapshots.length,2)
    assert.ok(snapshots.every(f=>f.closed))
    live.recorder.close()
    recorder.close()
})

test('a newer due render supersedes an early redraw without queuing a duplicate',t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,snapshots}=fixture()
    recorder.present(1)
    now=4010
    recorder.present(2)
    now=4035
    recorder.present(3)
    now=4100
    t.mock.timers.tick(100)
    assert.equal(snapshots.length,2)
    assert.equal(recorder.source.lastSeq,3)
    recorder.close()
})

test('a redraw that a busy page runs late keeps the time at which it was due',t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,stage}=fixture()
    const sent=()=>{
        const {timestamp,keyFrame}=recorder.video.frames.at(-1)
        recorder.video.output(chunk(timestamp))
        return [timestamp,keyFrame]
    }
    const late=(drawn,run)=>{
        now=drawn
        recorder.present(drawn)
        now=run
        t.mock.timers.tick(40)
        return sent()[0]
    }
    recorder.present(1)
    assert.equal(late(4010,4120),4034000)
    // The next picture is due at once, and keeps its own time.
    now=4121
    recorder.present(2)
    assert.equal(sent()[0],4121000)
    // A page that stood still for seconds must not look like a lost clock.
    assert.equal(late(4125,9000),8000000)
    // An output that joins before the late redraw still receives the picture.
    now=9001
    recorder.present(3)
    now=9005
    recorder.present(4)
    now=9090
    const live=start(stage)
    t.mock.timers.tick(40)
    assert.deepEqual(sent(),[9090000,true])
    live.recorder.close()
    recorder.close()
})

test('a deferred redraw respects the codec queue and stops with the last session',t=>{
    t.mock.timers.enable({apis:['Date','setTimeout'],now:4000})
    t.mock.method(performance,'now',()=>Date.now())
    const {recorder,stage,snapshots}=fixture()
    const live=start(stage)
    recorder.present(1)
    t.mock.timers.tick(12)
    live.recorder.present(2)
    live.recorder.close()
    recorder.video.encodeQueueSize=2
    t.mock.timers.tick(22)
    assert.equal(recorder.video.frames.length,1)
    assert.equal(snapshots.length,2)
    assert.equal(snapshots[1].closed,undefined)
    t.mock.timers.tick(5)
    recorder.present(3)
    recorder.close()
    t.mock.timers.tick(100)
    assert.equal(snapshots.length,2)
    assert.ok(snapshots.every(f=>f.closed))
})

test('a join during an early redraw shares the visible stage as a fresh keyframe',t=>{
    t.mock.timers.enable({apis:['Date','setTimeout'],now:4000})
    t.mock.method(performance,'now',()=>Date.now())
    const {recorder,stage}=fixture()
    recorder.present(1)
    t.mock.timers.tick(10)
    recorder.present(2)
    t.mock.timers.tick(5)
    const live=start(stage)
    t.mock.timers.tick(19)
    const {video}=recorder
    assert.deepEqual(video.frames.map(f=>[f.timestamp,f.keyFrame]),[[4000000,true],[4034000,true]])
    for (const frame of video.frames) video.output(chunk(frame.timestamp))
    assert.deepEqual(live.recorder.pending.map(p=>p.ms),[19])
    live.recorder.close()
    recorder.close()
})

test('a deferred capture failure reaches both sessions and leaves no retry timer',t=>{
    t.mock.timers.enable({apis:['Date','setTimeout'],now:4000})
    t.mock.method(performance,'now',()=>Date.now())
    const {recorder,stage,errors}=fixture()
    const live=start(stage)
    recorder.present(1)
    t.mock.timers.tick(10)
    recorder.present(2)
    t.mock.method(recorder.video,'encode',()=>{throw Error('capture failed')})
    t.mock.timers.tick(24)
    t.mock.timers.tick(500)
    assert.deepEqual(errors,['capture failed'])
    assert.deepEqual(live.errors,errors)
    live.recorder.close()
    recorder.close()
})

test('a session joining on a skipped render can encode that picture as its first keyframe',t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,stage}=fixture()
    recorder.present(1)
    now+=5
    recorder.present(2)
    const live=start(stage)
    live.recorder.present(2)
    assert.equal(recorder.video.frames.length,2)
    const frame=recorder.video.frames[1]
    assert.equal(frame.timestamp,4005000)
    assert.ok(frame.keyFrame)
    recorder.video.output(chunk(frame.timestamp))
    assert.equal(live.recorder.latest[1],0)
    live.recorder.close()
    recorder.close()
})

test('a free slot before the dequeue event saves the pending frame across a late join',t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,stage}=fixture()
    const {video}=recorder
    const encode=video.encode.bind(video)
    video.encode=(...args)=>{video.encodeQueueSize++;encode(...args)}
    video.encodeQueueSize=2
    recorder.present(1)
    now+=168
    const live=start(stage)
    video.encodeQueueSize=1
    recorder.present(2)
    live.recorder.present(2)
    assert.equal(video.frames.length,1)
    video.encodeQueueSize=1
    video.ondequeue()
    assert.deepEqual(video.frames.map(f=>[f.timestamp,f.keyFrame]),[[4000000,true],[4168000,true]])
    for (const frame of video.frames) video.output(chunk(frame.timestamp))
    assert.deepEqual(live.recorder.pending.map(p=>p.ms),[0])
    live.recorder.close()
    recorder.close()
})

test('a codec that dequeues without output gets one recovery frame, then the latest picture',t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,snapshots}=fixture()
    const {video}=recorder
    for (let seq=1;seq<=12;seq++) {
        recorder.present(seq)
        now+=100
    }
    assert.deepEqual(video.frames.map(f=>f.timestamp),[4000000,4100000,4200000])
    assert.equal(snapshots.filter(f=>!f.closed).length,1)
    recorder.present(13)
    now+=100
    recorder.present(14)
    assert.equal(video.frames.length,4)
    assert.equal(video.frames[3].timestamp,5200000)
    video.output(chunk(video.frames[3].timestamp))
    assert.equal(video.frames[4].timestamp,5300000)
    assert.ok(snapshots.every(f=>f.closed))
    recorder.close()
})

test('a full codec queue releases the desk after a quarter second even with renders pending',async t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    const {recorder,stage}=fixture()
    recorder.video.encodeQueueSize=2
    let resumed=false
    const wait=waitForVideo(stage,1).then(()=>resumed=true)
    t.mock.timers.tick(249)
    await Promise.resolve()
    assert.equal(resumed,false)
    t.mock.timers.tick(1)
    await wait
    recorder.close()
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
