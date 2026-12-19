import assert from 'node:assert/strict'
import test from 'node:test'
import {Capture} from './camera.js'

const faceData={matrix:[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1],blend:{jawOpen:.5}}
const bodyData={pose:[{x:.25,y:.6,visibility:1},{x:.5,y:.6,visibility:1}]}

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
    return {capture,workers,track,stream,options:()=>options,status:()=>status,scheduled:()=>!!callback,
        async frame(at,captured=at) {
            now=at
            video.currentTime=captured/1000
            callback(at,raf?undefined:{captureTime:captured})
            await Promise.resolve()
        }}
}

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
    assert.deepEqual(body.frames,[50,200])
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
    await capture.start(true,false,false)
    assert.match(status(),/permission denied/)
})
