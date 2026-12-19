import assert from 'node:assert/strict'
import test from 'node:test'

const stage={height:540,width:960,getContext:()=>({})}
globalThis.location={hash:'#desk=test'}
globalThis.document={getElementById:()=>stage,createElement:()=>stage}
globalThis.MediaStream=class {
    getTracks() {return []}
    getAudioTracks() {return []}
}
globalThis.AudioEncoder=globalThis.MediaStreamTrackProcessor=class {}
globalThis.VideoEncoder=class {
    constructor({error,output}) {Object.assign(this,{error,output})}
    configure() {this.state='configured'}
    encode(frame) {
        this.output({timestamp:frame.timestamp,type:'key',byteLength:2,copyTo:a=>a.fill(33)})
    }
    async flush() {}
    close() {this.state='closed'}
}
let fail=false
globalThis.VideoFrame=class {
    constructor(stage,{timestamp}) {
        if (fail) throw Error('Lost canvas')
        this.timestamp=timestamp
    }
    close() {}
}
const {Recorder}=await import('./media.js')

function fixture() {
    const requests=[],states=[]
    globalThis.fetch=async (path,{body})=>{
        const req=JSON.parse(body instanceof Blob?(await body.text()).split('\n')[0]:body)
        requests.push([path,req])
        return {ok:true,json:async()=>({after:2,id:requests.length,frames:1,directory:'folder',bytes:42})}
    }
    return {requests,states,recorder:new Recorder({track:()=>null},s=>states.push(s))}
}

test('failed first frame closes encoders and late callbacks cannot abort the next take',async()=>{
    const {recorder,requests,states}=fixture()
    await recorder.start()
    const old=recorder.recorder
    fail=true
    recorder.frame(3)
    await recorder.finished
    assert.equal(old.video.state,'closed')
    assert.equal(states.at(-1),'failed')
    fail=false
    await recorder.start()
    recorder.frame(2)
    assert.equal(recorder.state,'starting')
    recorder.frame(4)
    assert.equal(recorder.state,'recording')
    old.video.error(Error('Late error'))
    old.onstop()
    assert.equal(recorder.state,'recording')
    await recorder.stop()
    assert.equal(states.at(-1),'saved')
    assert.deepEqual(requests.map(([p])=>p),['/record/start','/record/abort','/record/start','/record/chunk','/record/finish'])
    assert.deepEqual(requests[3][1].frames,[[0,4]])
})

test('closing while waiting for a frame cancels exactly once',async()=>{
    const {recorder,requests}=fixture()
    const opening=recorder.start()
    await Promise.all([opening,recorder.stop(),recorder.stop()])
    recorder.frame(4)
    assert.deepEqual(requests.map(([p])=>p),['/record/start','/record/abort'])
    assert.equal(recorder.state,'idle')
})
