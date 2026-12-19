import {clamp} from './motion.js'
import {rms} from './audio.js'

export function signals({matrix:m,blend:b,pose,hands}) {
    const out = {}
    if (m?.length===16) {
        const angle = 180/(Math.PI*30)
        Object.assign(out,{
            yaw:clamp(Math.asin(clamp(-m[2]))*angle),
            pitch:clamp(Math.atan2(m[6],m[10])*angle),
            roll:clamp(Math.atan2(m[1],m[0])*angle),
            eyeL:clamp(1-1.25*b.eyeBlinkLeft,0,1), eyeR:clamp(1-1.25*b.eyeBlinkRight,0,1),
            gazeX:clamp(b.eyeLookOutLeft+b.eyeLookInRight-b.eyeLookInLeft-b.eyeLookOutRight),
            gazeY:clamp(b.eyeLookUpLeft+b.eyeLookUpRight-b.eyeLookDownLeft-b.eyeLookDownRight),
            mouth:clamp(1.6*b.jawOpen,0,1),
            smile:clamp(b.mouthSmileLeft+b.mouthSmileRight-b.mouthFrownLeft-b.mouthFrownRight-b.mouthPucker),
            browL:clamp(b.browOuterUpLeft+b.browInnerUp-b.browDownLeft),
            browR:clamp(b.browOuterUpRight+b.browInnerUp-b.browDownRight),
        })
    }
    if (pose?.length===2 && pose.every(p=>p.visibility>.55)) {
        const [left,right]=pose
        out.bodyX=clamp((1-left.x-right.x)*2)
        out.bodyY=clamp((left.y+right.y-1.25)*2)
        out.bodyZ=clamp((left.y-right.y)*4)
    }
    for (const {points:p,side} of hands||[]) {
        // The detector assumes a mirrored selfie. Video frames here are unmirrored.
        const hand=side==='Left'?'handR':'handL'
        const dist=(a,b)=>Math.hypot(p[a].x-p[b].x,p[a].y-p[b].y)
        out[hand]=clamp(([8,12,16,20].reduce((a,i)=>a+dist(i,0),0)/Math.max(.001,4*dist(9,0))-1.05)*1.25,0,1)
        out[hand+'X']=clamp(1-2*p[9].x)
        out[hand+'Y']=clamp(1-2*p[9].y)
    }
    return Object.fromEntries(Object.entries(out).filter(([,v])=>Number.isFinite(v)))
}

const maxAge=450

class Detector {
    constructor(group) {
        this.group=group
        this.frames=this.dropped=0
        this.times=[]
        this.warning=''
        this.stop()
    }
    stop() {
        this.worker?.terminate()
        this.worker=null
        this.ready=false
        this.pending=null
        this.latest=null
        this.stamp=-Infinity
        this.sample={}
    }
    start(changed,failed) {
        this.fail=error=>{
            this.stop()
            this.warning=String(error)
            failed(error)
        }
        try {
            const worker=this.worker=new Worker('/vision.js')
            worker.onerror=worker.onmessageerror=e=>{
                if (worker===this.worker) this.fail(e.message||'Tracker worker failed')
            }
            worker.onmessage=({data})=>{
                if (worker!==this.worker) return
                if (data.error) return this.fail(data.error)
                if (data.ready) {this.ready=true;return}
                if (data.t!==this.pending) return
                const now=performance.now()
                if (now-data.t>=maxAge) this.dropped++
                else {
                    this.sample=signals(data)
                    this.stamp=data.t
                    this.frames++
                    this.times=this.times.filter(t=>now-t<1000)
                    this.times.push(now)
                }
                this.finish()
                changed()
            }
            worker.postMessage({init:true,group:this.group})
        } catch(e) { this.fail(e) }
    }
    finish() {
        this.pending=null
        const next=this.latest
        this.latest=null
        if (next) this.submit(next.video,next.t)
    }
    async submit(video,t) {
        if (!this.ready) return
        if (this.pending!==null) {
            this.latest={video,t}
            return
        }
        if (video.readyState<2 || performance.now()-t>=maxAge) {
            this.dropped++
            return
        }
        this.pending=t
        const worker=this.worker
        let image
        try {
            image=await createImageBitmap(video)
            if (worker!==this.worker) {image.close();return}
            if (performance.now()-t>=maxAge) {
                image.close()
                this.dropped++
                this.finish()
                return
            }
            worker.postMessage({image,t},[image])
        } catch(e) {
            image?.close()
            if (worker===this.worker) this.fail(e)
        }
    }
    read(now) {
        return now-this.stamp<maxAge ? this.sample : {}
    }
    stats(now) {
        return {frames:this.frames,hz:this.times.filter(t=>now-t<1000).length,
            ageMs:Number.isFinite(this.stamp)?now-this.stamp:null,dropped:this.dropped,warning:this.warning}
    }
}

export class Capture {
    constructor(changed,mixer) {
        this.changed=changed
        this.mixer=mixer
        this.version=0
        this.stop()
    }
    stop() {
        this.version++
        if (this.frameId!=null) {
            if (this.video?.cancelVideoFrameCallback) this.video.cancelVideoFrameCallback(this.frameId)
            else cancelAnimationFrame(this.frameId)
            this.frameId=null
        }
        this.face?.stop()
        this.body?.stop()
        this.face=new Detector('face')
        this.body=new Detector('body')
        this.stream?.getTracks().forEach(t=>{t.onended=null;t.stop()})
        if (this.video) this.video.srcObject=null
        this.source?.disconnect()
        this.analyser?.disconnect()
        this.wave?.samples.fill(0)
        if (this.context) {
            if (this.mixer) this.mixer.release()
            else this.context.close()
        }
        this.stream=this.video=this.context=this.source=this.analyser=this.wave=null
        this.changed('Off')
    }
    async start(video,audio,body,{cameraId,microphoneId}={}) {
        this.stop()
        const id=this.version
        const fail=e=>{
            if (id===this.version) {
                this.stop()
                this.changed(String(e))
            }
        }
        this.changed('Waiting for permission')
        try {
            const stream=await navigator.mediaDevices.getUserMedia({
                video:video?{width:{ideal:640},height:{ideal:480},
                    ...(cameraId?{deviceId:{exact:cameraId}}:{facingMode:'user'})}:false,
                audio:audio?{echoCancellation:true,noiseSuppression:true,
                    ...(microphoneId?{deviceId:{exact:microphoneId}}:{})}:false,
            })
            if (id!==this.version) {
                stream.getTracks().forEach(t=>t.stop())
                return
            }
            this.stream=stream
            stream.getTracks().forEach(track=>track.onended=()=>fail('Device disconnected'))
            if (audio) {
                this.context=this.mixer?.acquire()??new AudioContext()
                this.analyser=this.context.createAnalyser()
                this.analyser.fftSize=2048
                this.wave={samples:new Float32Array(this.analyser.fftSize),sampleRate:this.context.sampleRate}
                this.source=this.context.createMediaStreamSource(stream)
                this.source.connect(this.analyser)
                await this.context.resume()
                if (id!==this.version) return
                this.mixer?.attach(this.analyser)
            }
            if (!video) { this.changed('Mic live'); return }
            this.video=document.createElement('video')
            this.video.muted=true
            this.video.playsInline=true
            this.video.srcObject=stream
            await this.video.play()
            if (id!==this.version) return
            let last=-1,acquired=-Infinity,status=''
            const report=()=>{
                if (id!==this.version) return
                const face=this.face.read(performance.now())
                const label=!this.face.ready?'Loading local tracker':Number.isFinite(face.yaw)?'Face live':'Face lost'
                const warning=this.body.warning?' · Body unavailable. '+this.body.warning:''
                const message=(audio?'Mic · ':'')+label+warning
                if (message!==status) this.changed(status=message)
            }
            report()
            this.face.start(report,fail)
            if (id!==this.version) return
            if (body) this.body.start(report,report)
            const schedule=()=>{
                this.frameId=this.video.requestVideoFrameCallback?.(tick)??requestAnimationFrame(tick)
            }
            const tick=(_,metadata)=>{
                if (id!==this.version) return
                schedule()
                if (this.video.readyState<2 || (!metadata && this.video.currentTime===last)) return
                last=this.video.currentTime
                const now=performance.now()
                const stamp=metadata?.captureTime??metadata?.presentationTime
                const t=Number.isFinite(stamp)?Math.min(now,stamp):now
                // MediaPipe requires increasing timestamps even after a result expires.
                if (t<=acquired) return
                acquired=t
                this.face.submit(this.video,t)
                if (body) this.body.submit(this.video,t)
                report()
            }
            schedule()
        } catch(e) { fail(e) }
    }
    read() {
        const now=performance.now()
        return {...this.face.read(now),...this.body.read(now)}
    }
    stats() {
        const now=performance.now()
        return {face:this.face.stats(now),body:this.body.stats(now)}
    }
    waveform() {
        if (!this.analyser || this.context.state!=='running') return undefined
        this.analyser.getFloatTimeDomainData(this.wave.samples)
        return this.wave
    }
    level(gain) {
        const wave=this.waveform()
        return wave?clamp((rms(wave.samples)-.009)*gain,0,1):undefined
    }
}
