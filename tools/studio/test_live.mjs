import assert from 'node:assert/strict'
import test from 'node:test'

const canvas={height:540,width:960,getContext:()=>({})}
globalThis.location={hash:'#desk=test'}
globalThis.document={getElementById:()=>canvas,createElement:()=>canvas}
for (const name of ['VideoFrame','AudioEncoder','MediaStreamTrackProcessor']) globalThis[name]=class {}
globalThis.MediaStream=class {
    getTracks() {return []}
    getAudioTracks() {return []}
}
globalThis.VideoEncoder=class {
    static isConfigSupported() {return Promise.resolve({supported:true})}
    encodeQueueSize=0
    configure() {this.state='configured'}
    encode() {}
    async flush() {}
    close() {this.state='closed'}
}
const {Broadcast}=await import('./live.js')

function open(reply) {
    const sent=[]
    globalThis.fetch=async(path,{body})=>{
        if (path==='/live/start') sent.push(body)
        return reply?.(path)??{ok:true,json:async()=>({id:1,after:0})}
    }
    const broadcast=new Broadcast({inputs:0},()=>{})
    return {sent,broadcast}
}
const until=async ok=>{
    for (let i=0;i<200 && !ok();i++) await new Promise(resolve=>setTimeout(resolve,5))
    assert.ok(ok())
}

test('an armed destination goes out by name only, and the summary names it until the stream ends',async()=>{
    const {sent,broadcast}=open()
    assert.deepEqual(broadcast.summary(),{state:'idle',error:null,destination:null,renderLimit:null})
    broadcast.start({destination:'env',bitrate:3200,rateControl:'average',audio:false})
    await until(()=>sent.length)
    const body=JSON.parse(sent[0])
    assert.deepEqual(body,{destination:'env',bitrate:3200,rateControl:'average',height:540,audio:false})
    assert.equal(broadcast.summary().destination,'env')
    await broadcast.stop()
    assert.deepEqual(broadcast.summary(),{state:'idle',error:null,destination:null,renderLimit:null})
})

test('a typed key is sent once and leaves the page, and a refusal stays in the summary',async()=>{
    const {sent,broadcast}=open(path=>path==='/live/start' &&
        {ok:false,status:400,json:async()=>({error:'Check the server.'})})
    broadcast.start({server:'rtmps://host/live',key:'typed',bitrate:3200})
    const {config}=broadcast.session
    await until(()=>broadcast.summary().state==='failed')
    assert.equal(JSON.parse(sent[0]).key,'typed')
    assert.equal(config.key+config.server,'')
    assert.match(broadcast.summary().error,/Check the server/)
})
