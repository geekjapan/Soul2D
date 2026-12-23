import assert from 'node:assert/strict'
import test from 'node:test'
import {Mixer} from './audio.js'
import {Capture} from './camera.js'

class Signal {
    inputs=new Set()
    connect(to) {to.inputs.add(this);this.to=to;return to}
    disconnect() {this.to?.inputs.delete(this)}
    value() {
        return Array.from(this.inputs).reduce((sum,input)=>sum+input.value(),0)*(this.gain?.value??1)
    }
}

const track=()=>({kind:'audio',readyState:'live',stop(){this.readyState='ended'}})

function devices() {
    const contexts=[],streams=[]
    let fail=false
    navigator.mediaDevices={getUserMedia:async()=>{
        const mic=track()
        const stream={mic,volume:.25,getTracks:()=>[mic]}
        streams.push(stream)
        return stream
    }}
    globalThis.AudioContext=class {
        sampleRate=48000
        state='suspended'
        constructor() {contexts.push(this)}
        get destination() {throw Error('Microphones must not connect to speakers')}
        createMediaStreamSource(stream) {
            if (fail) {
                fail=false
                throw Error('Cannot open input')
            }
            return Object.assign(new Signal(),{value:()=>stream.mic.readyState==='live'?stream.volume:0})
        }
        createAnalyser() {
            return Object.assign(new Signal(),{getFloatTimeDomainData(samples){
                const x=this.value()
                for (let i=0;i<samples.length;i++) samples[i]=i%2?x:-x
            }})
        }
        createGain() {return Object.assign(new Signal(),{gain:{value:1}})}
        createConstantSource() {
            return Object.assign(new Signal(),{offset:{value:1},value(){return this.offset.value},start(){},stop(){}})
        }
        createMediaStreamDestination() {
            const out=new Signal()
            const program=Object.assign(track(),{value:()=>out.value()})
            out.stream={getAudioTracks:()=>[program]}
            return out
        }
        async resume() {this.state='running'}
        close() {this.state='closed'}
    }
    return {contexts,streams,failNext:()=>{fail=true}}
}

test('program gain and mute leave the raw waveform and mouth level independent',async()=>{
    const {contexts}=devices()
    const mixer=new Mixer(), mic=new Capture(()=>{},mixer)
    mixer.set(.5,false)
    assert.equal(mixer.track(),null)
    assert.equal(mixer.level(),0)
    assert.equal(contexts.length,0)
    await mic.start(false,true,false)
    const program=mixer.track()
    assert.equal(program.value(),.125)
    assert.equal(mixer.level(),.125)
    mixer.set(2,true)
    assert.equal(program.value(),0)
    assert.equal(mixer.level(),0)
    assert.equal(mic.level(1),.241)
    const wave=mic.waveform()
    assert.equal(wave.sampleRate,48000)
    assert.equal(wave.samples[1],.25)
    mixer.set(2,false)
    assert.equal(program.value(),.5)
    assert.equal(mixer.level(),.5)
    mic.stop()
    assert.equal(mic.waveform(),undefined)
    assert.ok(wave.samples.every(v=>v===0))
    assert.equal(mic.level(1),undefined)
    mixer.close()
})

test('two performers can stop, disconnect and rejoin without replacing the recording track',async()=>{
    const {contexts,streams,failNext}=devices()
    const mixer=new Mixer(), first=new Capture(()=>{},mixer)
    let status
    const second=new Capture(s=>status=s,mixer)
    await Promise.all([first.start(false,true,false),second.start(false,true,false)])
    assert.equal(contexts.length,1)
    const program=mixer.track()
    assert.equal(program.value(),.5)
    first.stop()
    first.stop()
    assert.equal(streams[0].mic.readyState,'ended')
    assert.equal(program.value(),.25)
    streams[1].mic.onended()
    assert.match(status,/disconnected/)
    assert.equal(streams[1].mic.readyState,'ended')
    assert.equal(program.value(),0)
    assert.equal(mixer.track(),program)
    mixer.set(.5,true)
    await first.start(false,true,false)
    assert.equal(mixer.track(),program)
    assert.equal(program.value(),0)
    mixer.set(.5,false)
    failNext()
    await second.start(false,true,false).catch(()=>{})
    assert.match(status,/Cannot open input/)
    assert.equal(streams.at(-1).mic.readyState,'ended')
    assert.equal(program.value(),.125)
    first.stop()
    mixer.close()
    mixer.close()
    assert.equal(mixer.track(),null)
    assert.equal(program.readyState,'ended')
    assert.equal(contexts[0].state,'closed')
})

test('late permission and failed audio startup release inputs without a stray program track',async()=>{
    const {contexts,streams,failNext}=devices()
    const mixer=new Mixer(), mic=new Capture(()=>{},mixer)
    const permission=mic.start(false,true,false)
    mic.stop()
    await permission
    assert.equal(streams[0].mic.readyState,'ended')
    assert.equal(contexts.length,0)
    failNext()
    await mic.start(false,true,false).catch(()=>{})
    assert.equal(contexts[0].state,'closed')
    assert.equal(mixer.track(),null)
    const resume=Promise.withResolvers()
    AudioContext.prototype.resume=()=>resume.promise
    const opening=mic.start(false,true,false)
    await Promise.resolve()
    mic.stop()
    resume.resolve()
    await opening
    assert.equal(contexts[1].state,'closed')
    assert.equal(streams.at(-1).mic.readyState,'ended')
    assert.equal(mixer.track(),null)
    mixer.close()
})

test('standalone capture releases its own analyser and audio context',async()=>{
    const {contexts,streams}=devices()
    const mic=new Capture(()=>{})
    await mic.start(false,true,false)
    assert.equal(mic.level(12),1)
    mic.stop()
    assert.equal(streams[0].mic.readyState,'ended')
    assert.equal(contexts[0].state,'closed')
})
