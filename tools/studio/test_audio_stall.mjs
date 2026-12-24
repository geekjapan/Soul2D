import assert from 'node:assert/strict'
import test from 'node:test'
import {selectedMicrophone,trackReader} from './audio.js'

// Chromium keeps the newest blocks when nobody reads, and drops the oldest.
globalThis.MediaStreamTrackProcessor=class {
    constructor({track,maxBufferSize}) {
        const blocks=[]
        let wake
        track.input=block=>{
            blocks.push(block)
            if (blocks.length>maxBufferSize) blocks.shift()
            wake?.()
        }
        this.readable=new ReadableStream({async pull(controller) {
            if (!blocks.length) await new Promise(resolve=>wake=resolve)
            controller.enqueue(blocks.shift())
        }},{highWaterMark:0})
    }
}
globalThis.MediaStreamTrackGenerator=class {
    written=[]
    constructor() {
        this.writable=new WritableStream({write:block=>{this.written.push(block.id)}})
    }
    stop() {}
}

const stalled=950/10 // Blocks of 10 ms while the page stands still.
const ids=Array.from({length:stalled},(_,id)=>id)
const settle=async()=>{for (let i=0;i<4*stalled;i++) await new Promise(resolve=>setImmediate(resolve))}
const send=track=>{for (const id of ids) track.input({id,close() {}})}

test('a page that stands still for most of a second loses no sound',async()=>{
    const track={}
    const reader=trackReader(track)
    send(track)
    const heard=[]
    for (const _ of ids) reader.read().then(({value})=>heard.push(value.id))
    await settle()
    assert.deepEqual(heard,ids)
})

test('a selected microphone keeps the sound of a stall while its device is checked',async t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    let answer
    Object.defineProperty(globalThis,'navigator',{configurable:true,value:{mediaDevices:{
        enumerateDevices:()=>new Promise(resolve=>answer=resolve)}}})
    const lost=[]
    const input={getSettings:()=>({deviceId:'desk'})}
    const {track,close}=selectedMicrophone(input,'desk',()=>lost.push('lost'))
    t.mock.timers.tick(40)
    send(input)
    await settle()
    for (let i=0;i<2;i++) {
        answer([{kind:'audioinput',deviceId:'desk'}])
        await settle()
        t.mock.timers.tick(40)
    }
    assert.deepEqual(track.written,ids)
    assert.deepEqual(lost,[])
    close()
})
