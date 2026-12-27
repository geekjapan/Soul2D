import assert from 'node:assert/strict'
import test from 'node:test'
import {Capture,signals} from './camera.js'
import {Motion} from './motion.js'

const faceData={matrix:[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1],blend:{jawOpen:.5}}
const bodyData={pose:[{x:.5,y:.6,visibility:1},{x:.75,y:.6,visibility:1}]}

// The detector's matrix is column-major and right-handed: x picture right, y up, z out of the picture.
test('the head turns, nods and tilts the way the person in the unmirrored picture does',()=>{
    const s=Math.sin(Math.PI/12),c=Math.cos(Math.PI/12) // 15 of the 30 degrees of travel
    const head=(...m)=>signals({matrix:[...m.slice(0,3),0,...m.slice(3,6),0,...m.slice(6),0,0,0,-50,1]})
    const near=(value,expected)=>assert.ok(Math.abs(value-expected)<1e-6,`${value} is not ${expected}`)
    near(head(c,0,-s, 0,1,0, s,0,c).yaw,.5) // The face points picture right.
    near(head(1,0,0, 0,c,s, 0,-s,c).pitch,-.5) // The face points down.
    near(head(c,-s,0, s,c,0, 0,0,1).roll,.5) // The top of the head leans picture right.
})

test('a neutral pose beyond the travel still leaves all of it for the head and the torso',()=>{
    const picture=(degrees,y)=>{ // Degrees that the face points up, and the height of the shoulders.
        const a=degrees*Math.PI/180,s=Math.sin(a),c=Math.cos(a)
        return signals({matrix:[1,0,0,0, 0,c,-s,0, 0,s,c,0, 0,0,-50,1],
            pose:[{x:.4,y,visibility:1},{x:.6,y,visibility:1}]})
    }
    const settings={gain:1,smoothing:0,prediction:0,blink:false,spring:false}
    const settle=(motion,raw)=>{let pose;for (let i=0;i<60;i++) pose=motion.sample(i/60,raw,settings);return pose}
    const near=(value,expected)=>assert.ok(Math.abs(value-expected)<1e-6,`${value} is not ${expected}`)
    const motion=new Motion()
    motion.calibrate(picture(45,.95)) // A camera above the head of a person who sits low in the picture.
    near(settle(motion,picture(45,.95)).pitch,0)
    const lower=settle(motion,picture(30,.99))
    near(lower.pitch,-.5)
    near(lower.bodyY,-.16)
    near(settle(motion,picture(60,.85)).pitch,.5)
    near(settle(motion,picture(60,.85)).bodyY,.4)
    assert.equal(settle(new Motion(),picture(45,.5)).pitch,1) // The avatar keeps its limits.
})

test('the torso follows a tracked head only as far as the head of the avatar turns',()=>{
    const settings={gain:1,smoothing:0,prediction:0,blink:false,spring:false},motion=new Motion()
    const a=Math.PI/3,raw=signals({matrix:[Math.cos(a),0,-Math.sin(a),0, 0,1,0,0, Math.sin(a),0,Math.cos(a),0, 0,0,-50,1]})
    let pose
    for (let i=0;i<60;i++) pose=motion.sample(i/60,raw,settings)
    assert.equal(pose.yaw,1)
    assert.ok(Math.abs(pose.bodyX-.42)<1e-6)
})

function setup({raf=false}={}) {
    let now=0,callback=null,status='',options
    const track={stop(){this.ended=true}}
    const stream={getTracks:()=>[track]}
    const schedule=fn=>{callback=fn;return 0}
    const cancel=()=>{callback=null}
    const video={readyState:2,currentTime:0,play:async()=>{}}
    if (!raf) Object.assign(video,{requestVideoFrameCallback:schedule,cancelVideoFrameCallback:cancel})
    const workers={}
    class Worker {
        frames=[]
        postMessage(data) {
            if (data.init) {
                workers[data.group]=this
                this.reply({ready:true})
            } else this.frames.push(data.t)
        }
        reply(data) {this.onmessage({data:{t:this.frames.at(-1),...data}})}
        terminate() {this.closed=true}
    }
    navigator.mediaDevices={getUserMedia:async constraints=>{options=constraints;return stream}}
    Object.assign(globalThis,{Worker,performance:{now:()=>now},document:{createElement:()=>video},
        requestAnimationFrame:schedule,cancelAnimationFrame:cancel,createImageBitmap:async()=>({close(){}})})
    const capture=new Capture(s=>status=s)
    return {capture,workers,track,stream,options:()=>options,status:()=>status,scheduled:()=>callback,
        async frame(at,captured=at) {
            now=at
            video.currentTime=captured/1000
            callback(at,raf?undefined:{captureTime:captured})
            await Promise.resolve()
        }}
}

test('a busy detector samples only the latest fresh frame as soon as it finishes',async()=>{
    const {capture,workers,frame}=setup()
    await capture.start(true,false,false)
    let copies=0
    globalThis.createImageBitmap=async()=>{copies++;return {close(){}}}
    await frame(10)
    await frame(50)
    await frame(90)
    assert.equal(copies,1)
    workers.face.reply(faceData)
    await Promise.resolve()
    assert.deepEqual(workers.face.frames,[10,90])
    workers.face.reply(faceData)
    await frame(100,90)
    assert.equal(copies,2)
    await frame(130)
    await frame(170)
    await frame(620,170)
    workers.face.reply(faceData)
    await Promise.resolve()
    assert.equal(copies,3)
    assert.deepEqual(capture.read(),{})
    capture.stop()
})

test('a slow body detector cannot stall face tracking or extend the life of a pose',async()=>{
    const {capture,workers,options,status,frame}=setup()
    await capture.start(true,false,true,{cameraId:'second'})
    assert.equal(options().video.deviceId.exact,'second')
    const {face,body}=workers
    await frame(100,50)
    face.reply(faceData)
    body.reply(bodyData)
    assert.equal(capture.read().bodyX,.5)
    await frame(200)
    face.reply(faceData)
    await frame(500)
    face.reply(faceData)
    assert.equal(capture.read().mouth,.8)
    assert.equal(capture.read().bodyX,undefined)
    assert.deepEqual(body.frames,[50,200])
    assert.equal(capture.stats().face.hz,3)
    assert.equal(capture.stats().body.hz,1)
    await frame(660)
    body.reply(bodyData)
    assert.equal(capture.read().bodyX,undefined)
    assert.equal(capture.stats().body.dropped,1)
    face.reply({...faceData,t:100,blend:{jawOpen:0}})
    assert.equal(capture.read().mouth,.8)
    face.reply(faceData)
    await frame(670,600)
    assert.deepEqual(face.frames,[50,200,500,660])
    assert.deepEqual(body.frames,[50,200,660])
    await frame(700)
    body.reply(bodyData)
    assert.equal(capture.read().bodyX,.5)
    body.reply({error:'pose unavailable'})
    face.reply(faceData)
    assert.equal(capture.read().bodyX,undefined)
    assert.match(status(),/Face live.*Body unavailable/)
    assert.ok(body.closed && !face.closed)
    capture.stop()
})

test('after a loss or a jump a face counts only once four pictures in a row agree',async()=>{
    const {capture,workers,frame,status}=setup()
    await capture.start(true,false,false)
    let at=0
    const see=async degrees=>{ // Degrees that the face points to picture right, or nothing for no face.
        await frame(at+=33)
        const a=degrees*Math.PI/180,s=Math.sin(a),c=Math.cos(a)
        workers.face.reply(degrees===undefined?{blend:{}}:{matrix:[c,0,-s,0, 0,1,0,0, s,0,c,0, 0,0,-50,1],blend:{}})
        const {yaw}=capture.read()
        return yaw===undefined?undefined:Math.round(yaw*30)
    }
    assert.equal(await see(0),0) // The first face counts at once.
    assert.equal(await see(15),15) // A quick turn, 450 degrees per second.
    assert.equal(await see(-60),15) // One wrong picture keeps the last pose.
    for (const x of [14,13,12]) assert.equal(await see(x),15)
    assert.equal(await see(11),11)
    assert.equal(await see(),undefined)
    for (const x of [29,undefined,-20,30,-10,undefined,66]) assert.equal(await see(x),undefined) // Recorded near a loss.
    assert.equal(status(),'Face lost')
    await see()
    for (const x of [35,28,23]) assert.equal(await see(x),undefined)
    assert.equal(await see(17),17)
    assert.equal(status(),'Face live')
    capture.stop()
})

test('a stalled camera loses the live label at the newest capture deadline without another callback',async t=>{
    const {capture,workers,frame,status}=setup()
    t.mock.timers.enable({apis:['Date','setTimeout'],now:100})
    t.mock.method(performance,'now',()=>Date.now())
    await capture.start(true,false,true)
    await frame(100,50)
    workers.face.reply(faceData)
    workers.body.reply({error:'pose unavailable'})
    const warning=' · Body unavailable. pose unavailable'
    assert.equal(status(),'Face live'+warning)
    t.mock.timers.tick(300)
    await frame(400,370)
    workers.face.reply(faceData)
    t.mock.timers.tick(100)
    assert.equal(status(),'Face live'+warning)
    t.mock.timers.tick(319)
    assert.equal(status(),'Face live'+warning)
    t.mock.timers.tick(1)
    assert.equal(status(),'Face lost'+warning)
    await frame(820)
    workers.face.reply(faceData)
    assert.equal(status(),'Face live'+warning)
    capture.stop()
    await capture.start(true,false,false)
    t.mock.timers.tick(500)
    assert.equal(status(),'Loading local tracker')
    await frame(1320)
    workers.face.reply(faceData)
    t.mock.timers.tick(450)
    assert.equal(status(),'Face lost')
    capture.stop()
})

test('bitmap creation is bounded and Stop releases pending media and ignores late replies',async()=>{
    const {capture,frame,workers,scheduled,status,track}=setup()
    await capture.start(true,false,true)
    const bitmaps=[]
    let closed=0
    globalThis.createImageBitmap=()=>new Promise(resolve=>bitmaps.push(resolve))
    await frame(10)
    await frame(20)
    assert.equal(bitmaps.length,2)
    capture.stop()
    assert.ok(!scheduled() && track.ended && workers.face.closed && workers.body.closed)
    for (const resolve of bitmaps) resolve({close(){closed++}})
    await Promise.resolve()
    assert.equal(closed,2)
    workers.face.reply({error:'old camera'})
    assert.equal(status(),'Off')
    assert.deepEqual(capture.read(),{})
})

test('an expired bitmap is closed before copying the newest video frame',async()=>{
    const {capture,frame,workers}=setup()
    await capture.start(true,false,false)
    const copies=[]
    let closed=false
    globalThis.createImageBitmap=()=>{
        if (copies.length) assert.ok(closed)
        return new Promise(resolve=>copies.push(resolve))
    }
    await frame(10)
    await frame(500)
    assert.equal(copies.length,1)
    copies[0]({close(){closed=true}})
    await Promise.resolve()
    assert.ok(closed)
    assert.equal(copies.length,2)
    copies[1]({close(){}})
    await Promise.resolve()
    assert.deepEqual(workers.face.frames,[500])
    capture.stop()
})

test('a lost face reply restarts only that detector on fresh input and rejects the late reply',async()=>{
    const {capture,workers,frame,track,status}=setup()
    await capture.start(true,false,true)
    const {face,body}=workers
    const count={totalVideoFrames:1}
    capture.video.getVideoPlaybackQuality=()=>count
    await frame(10)
    body.reply(bodyData)
    await frame(2300)
    assert.equal(workers.face,face)
    count.totalVideoFrames++
    await frame(2400,1700)
    assert.equal(workers.face,face)
    await frame(2500)
    assert.ok(face.closed && workers.face!==face)
    assert.ok(!track.ended && !body.closed && workers.body===body)
    body.reply(bodyData)
    count.totalVideoFrames++
    await frame(2550)
    face.reply({...faceData,t:2550})
    assert.equal(capture.read().mouth,undefined)
    workers.face.reply(faceData)
    assert.equal(status(),'Face live')
    assert.equal(capture.read().mouth,.8)
    assert.equal(capture.stats().face.dropped,1)
    capture.stop()
})

test('a stuck bitmap can recover once, closes late and cannot spawn unbounded workers',async()=>{
    const {capture,workers,frame,status,track}=setup()
    await capture.start(true,false,false)
    const copies=[]
    globalThis.createImageBitmap=()=>new Promise(done=>copies.push(done))
    await frame(10)
    const first=workers.face
    await frame(2050)
    const second=workers.face
    assert.ok(first.closed && first!==second)
    await frame(2100)
    await frame(4200)
    await frame(8300)
    assert.equal(workers.face,second)
    assert.equal(copies.length,2)
    assert.match(status(),/Restart capture/)
    assert.ok(!track.ended)
    let closed=0
    for (const resolve of copies) resolve({close(){closed++}})
    await Promise.resolve()
    assert.equal(closed,2)
    assert.deepEqual(second.frames,[])
    await frame(8400)
    copies.at(-1)({close(){}})
    await Promise.resolve()
    second.reply(faceData)
    assert.equal(status(),'Face live')
    assert.deepEqual(second.frames,[8400])
    capture.stop()
})

test('each recovered body reply permits a later independent restart without interrupting face',async()=>{
    const {capture,workers,frame,track}=setup({raf:true})
    await capture.start(true,false,true)
    const face=workers.face
    for (const time of [30,2300]) {
        const old=workers.body
        await frame(time)
        face.reply(faceData)
        await frame(time+1999)
        face.reply(faceData)
        assert.equal(old,workers.body)
        await frame(time+2000)
        assert.ok(old.closed && workers.body!==old)
        assert.ok(face===workers.face && !face.closed && !track.ended)
        face.reply(faceData)
        await frame(time+2100)
        face.reply(faceData)
        workers.body.reply(bodyData)
        assert.equal(capture.read().bodyX,.5)
        assert.equal(capture.read().mouth,.8)
    }
    capture.stop()
})

test('a missing camera callback is rearmed without inventing a picture or restarting after Stop',async t=>{
    const {capture,workers,frame,scheduled,status}=setup()
    t.mock.timers.enable({apis:['Date','setTimeout'],now:0})
    t.mock.method(performance,'now',()=>Date.now())
    await capture.start(true,false,false)
    const count={totalVideoFrames:1}
    capture.video.getVideoPlaybackQuality=()=>count
    t.mock.timers.tick(10)
    await frame(10)
    workers.face.reply(faceData)
    const lost=scheduled()
    t.mock.timers.tick(2000)
    assert.match(status(),/^Face lost · Camera stalled/)
    assert.deepEqual(workers.face.frames,[10])
    const replacement=scheduled()
    assert.ok(replacement && replacement!==lost)
    lost(2010,{captureTime:2010})
    assert.equal(scheduled(),replacement)
    await frame(2010)
    assert.deepEqual(workers.face.frames,[10])
    assert.match(status(),/^Face lost · Camera stalled/)
    count.totalVideoFrames++
    t.mock.timers.tick(40)
    await frame(2050)
    workers.face.reply(faceData)
    assert.equal(status(),'Face live')
    capture.stop()
    t.mock.timers.tick(5000)
    assert.equal(scheduled(),null)
    assert.equal(status(),'Off')
})

test('a paused consumer retries playback once per interruption on the same live stream',async t=>{
    const {capture,workers,track,stream,frame,status}=setup()
    t.mock.timers.enable({apis:['Date','setTimeout'],now:0})
    t.mock.method(performance,'now',()=>Date.now())
    Object.assign(track,{readyState:'live',enabled:true,muted:false})
    stream.getVideoTracks=()=>[track]
    const open=t.mock.method(navigator.mediaDevices,'getUserMedia')
    await capture.start(true,false,false)
    const video=capture.video
    let calls=0
    video.play=async()=>{calls++;throw Error('interrupted')}
    await frame(0)
    workers.face.reply(faceData)
    video.paused=true
    t.mock.timers.tick(1999)
    assert.equal(calls,0)
    assert.equal(status(),'Face lost')
    t.mock.timers.tick(1)
    assert.equal(calls,1)
    t.mock.timers.tick(4000)
    assert.equal(calls,1)
    assert.match(status(),/^Face lost · Camera stalled/)
    assert.deepEqual(capture.read(),{})
    assert.deepEqual(workers.face.frames,[0])
    video.paused=false
    await frame(6000)
    workers.face.reply(faceData)
    assert.equal(status(),'Face live')
    video.paused=true
    t.mock.timers.tick(2000)
    assert.equal(calls,2)
    assert.equal(open.mock.callCount(),1)
    assert.equal(video.srcObject,stream)
    assert.ok(!track.ended && !workers.face.closed)
    capture.stop()
    t.mock.timers.tick(5000)
    assert.equal(calls,2)
    assert.equal(status(),'Off')
})

test('the camera watchdog respects unavailable, muted and disabled tracks',async t=>{
    const {capture,track,stream,status}=setup()
    t.mock.timers.enable({apis:['Date','setTimeout'],now:0})
    t.mock.method(performance,'now',()=>Date.now())
    stream.getVideoTracks=()=>[track]
    await capture.start(true,false,false)
    capture.video.paused=true
    const play=t.mock.method(capture.video,'play')
    for (const [readyState,muted,enabled] of [['ended',false,true],['live',true,true],['live',false,false]]) {
        Object.assign(track,{readyState,muted,enabled})
        t.mock.timers.tick(2000)
        assert.match(status(),/Camera stalled/)
        assert.equal(play.mock.callCount(),0)
    }
    capture.stop()
})

test('the animation clock cannot clear a camera warning until another image arrives',async t=>{
    const {capture,workers,frame,status}=setup({raf:true})
    t.mock.timers.enable({apis:['Date','setTimeout'],now:0})
    t.mock.method(performance,'now',()=>Date.now())
    await capture.start(true,false,false)
    let count=1
    capture.video.getVideoPlaybackQuality=()=>({totalVideoFrames:count})
    await frame(0)
    workers.face.reply(faceData)
    for (let i=1;i<=6;i++) {
        t.mock.timers.tick(500)
        await frame(500*i)
    }
    assert.match(status(),/^Face lost · Camera stalled/)
    assert.deepEqual(workers.face.frames,[0])
    count++
    t.mock.timers.tick(10)
    await frame(3010)
    workers.face.reply(faceData)
    assert.equal(status(),'Face live')
    capture.stop()
})

test('animation frame fallback skips duplicates and a failed face worker releases the device',async()=>{
    const {capture,frame,workers,scheduled,status,track}=setup({raf:true})
    await capture.start(true,false,false)
    await frame(100)
    workers.face.reply(faceData)
    await frame(120,100)
    assert.deepEqual(workers.face.frames,[100])
    assert.equal(workers.body,undefined)
    workers.face.reply({error:'camera failed'})
    assert.ok(!scheduled() && track.ended && workers.face.closed)
    assert.equal(status(),'camera failed')
})

test('an advancing playback clock cannot refresh a stalled camera image',async()=>{
    const {capture,workers,frame,status,track,scheduled}=setup({raf:true})
    await capture.start(true,false,false)
    const quality={totalVideoFrames:6,droppedVideoFrames:5}
    capture.video.getVideoPlaybackQuality=()=>quality
    let copies=0
    globalThis.createImageBitmap=async()=>{copies++;return {close(){}}}
    await frame(10)
    workers.face.reply(faceData)
    await frame(30)
    await frame(470)
    assert.equal(copies,1)
    assert.deepEqual(capture.read(),{})
    assert.equal(status(),'Face lost')
    quality.totalVideoFrames++
    quality.droppedVideoFrames++
    await frame(500)
    workers.face.reply(faceData)
    assert.deepEqual(workers.face.frames,[10,500])
    assert.equal(capture.read().mouth,.8)
    capture.stop()
    assert.ok(!scheduled() && track.ended && workers.face.closed)
    await capture.start(true,false,false)
    await frame(550)
    assert.deepEqual(workers.face.frames,[550])
    capture.stop()
})

test('a busy detector checks the live image when copying its queued sample',async()=>{
    const {capture,workers,frame}=setup()
    await capture.start(true,false,true)
    let count=1
    capture.video.getVideoPlaybackQuality=()=>({totalVideoFrames:count})
    const {face,body}=workers
    await frame(10)
    face.reply(faceData)
    count++
    await frame(20)
    face.reply(faceData)
    count++
    body.reply(bodyData)
    await Promise.resolve()
    body.reply(bodyData)
    await frame(30)
    assert.deepEqual(face.frames,[10,20,30])
    assert.deepEqual(body.frames,[10,20])
    count++
    await frame(40)
    assert.deepEqual(body.frames,[10,20,40])
    capture.stop()
})

test('zero or unavailable frame counts leave the animation frame fallback usable',async()=>{
    const {capture,workers,frame}=setup({raf:true})
    await capture.start(true,false,false)
    capture.video.getVideoPlaybackQuality=()=>({totalVideoFrames:0,droppedVideoFrames:0})
    await frame(10)
    workers.face.reply(faceData)
    await frame(30)
    workers.face.reply(faceData)
    capture.video.getVideoPlaybackQuality=()=>{throw Error('unavailable')}
    await frame(50)
    assert.deepEqual(workers.face.frames,[10,30,50])
    capture.stop()
})

test('losing the microphone keeps the camera and tracking live and releases the mixer once',async()=>{
    const {capture,workers,track,stream,frame,status,scheduled}=setup()
    const mic={kind:'audio',stop(){}}
    stream.getTracks=()=>[track,mic]
    const context={state:'running',resume:async()=>{},sampleRate:48000,
        createAnalyser:()=>({disconnect(){},getFloatTimeDomainData:a=>a.fill(.5)}),
        createMediaStreamSource:()=>({connect(){},disconnect(){}})}
    let releases=0
    capture.mixer={acquire:()=>context,attach(){},release(){releases++}}
    await capture.start(true,true,false)
    await frame(30)
    workers.face.reply(faceData)
    assert.ok(capture.waveform())
    const ended=mic.onended
    ended()
    assert.equal(capture.waveform(),undefined)
    assert.equal(capture.read().mouth,.8)
    assert.ok(scheduled() && !track.ended)
    await frame(90)
    workers.face.reply({...faceData,blend:{jawOpen:.25}})
    assert.equal(capture.read().mouth,.4)
    assert.match(status(),/Mic disconnected.*Face live/)
    assert.equal(releases,1)
    capture.stop()
    assert.equal(releases,1)
    await capture.start(true,false,false)
    ended()
    assert.ok(scheduled())
    capture.stop()
})

test('permission granted after Stop is released and denial is reported',async()=>{
    const {capture,track,status,stream}=setup()
    let grant
    navigator.mediaDevices.getUserMedia=()=>new Promise(resolve=>grant=resolve)
    const starting=capture.start(true,false,false)
    capture.stop()
    grant(stream)
    await starting
    assert.ok(track.ended)
    assert.equal(status(),'Off')
    navigator.mediaDevices.getUserMedia=async()=>{throw Error('permission denied')}
    await assert.rejects(capture.start(true,false,false),{code:'operation_failed'})
    assert.match(status(),/permission denied/)
    for (const [name,code] of [['NotAllowedError','browser_permission'],['NotSupportedError','browser_permission'],
        ['NotFoundError','not_ready']]) {
        navigator.mediaDevices.getUserMedia=async()=>{throw Object.assign(Error('x'),{name})}
        await assert.rejects(capture.start(true,false,false),{code})
        assert.equal(capture.summary().state,'failed')
    }
    for (const [video,audio,devices] of [[true,false,'camera'],[false,true,'microphone'],[true,true,'camera and microphone']]) {
        navigator.mediaDevices.getUserMedia=async()=>{throw Object.assign(Error('Permission denied'),{name:'NotAllowedError'})}
        const advice=`Access to the ${devices} is blocked. Allow it in the browser's settings for this page `
            +"and in the system's privacy settings. Then start the devices again."
        await assert.rejects(capture.start(video,audio,false),{code:'browser_permission',message:advice})
        assert.equal(status(),advice)
    }
    capture.stop()
    assert.equal(capture.summary().state,'off')
})

test('the summary is starting until the face tracker is loaded, live after it and lost with the camera',async()=>{
    const {capture,track}=setup()
    let loaded
    globalThis.Worker=class extends Worker {
        reply(data) {loaded=()=>super.reply(data)}
    }
    assert.deepEqual(capture.summary(),{state:'off',camera:false,microphone:false,faceHz:null})
    await capture.start(true,false,false)
    assert.equal(capture.summary().state,'starting')
    loaded()
    const {state,camera,microphone}=capture.summary()
    assert.deepEqual([state,camera,microphone],['live',true,false])
    track.onended()
    assert.equal(capture.summary().state,'lost')
    assert.match(capture.inputs().text,/disconnected/)
})
