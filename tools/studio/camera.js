import {clamp} from './motion.js'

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

export class Capture {
    constructor(changed) {
        this.changed=changed
        this.version=0
        this.stop()
    }
    stop() {
        this.version++
        cancelAnimationFrame(this.raf)
        this.worker?.terminate()
        this.stream?.getTracks().forEach(t=>t.stop())
        if (this.video) this.video.srcObject=null
        this.context?.close()
        this.stream=this.video=this.context=this.worker=this.analyser=null
        this.sample={}
        this.stamp=-Infinity
        this.changed('Off')
    }
    async start(video,audio,body) {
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
                video:video?{width:{ideal:640},height:{ideal:480},facingMode:'user'}:false,
                audio:audio?{echoCancellation:true,noiseSuppression:true}:false,
            })
            if (id!==this.version) {
                stream.getTracks().forEach(t=>t.stop())
                return
            }
            this.stream=stream
            stream.getTracks().forEach(track=>track.onended=()=>fail('Device disconnected'))
            if (audio) {
                this.context=new AudioContext()
                this.analyser=this.context.createAnalyser()
                this.analyser.fftSize=1024
                this.samples=new Float32Array(this.analyser.fftSize)
                this.context.createMediaStreamSource(stream).connect(this.analyser)
                await this.context.resume()
                if (id!==this.version) return
            }
            if (!video) { this.changed('Mic live'); return }
            this.video=document.createElement('video')
            this.video.muted=true
            this.video.playsInline=true
            this.video.srcObject=stream
            await this.video.play()
            if (id!==this.version) return
            this.changed('Loading local tracker')
            const worker=this.worker=new Worker('/vision.js')
            worker.onerror=e=>fail(e.message)
            let last=-1
            const tick=async()=>{
                if (this.version!==id) return
                if (this.video.currentTime===last || this.video.readyState<2) {
                    this.raf=requestAnimationFrame(tick)
                    return
                }
                last=this.video.currentTime
                try {
                    const image=await createImageBitmap(this.video)
                    if (this.version!==id) { image.close(); return }
                    worker.postMessage({image,t:performance.now()},[image])
                } catch(e) { fail(e) }
            }
            worker.onmessage=({data})=>{
                if (id!==this.version) return
                if (data.error) { fail(data.error); return }
                if (!data.ready) {
                    this.sample=signals(data)
                    this.stamp=performance.now()
                    this.changed((audio?'Mic · ':'')+(data.matrix?'Face live':'Face lost'))
                }
                this.raf=requestAnimationFrame(tick)
            }
            worker.postMessage({init:true,body})
        } catch(e) { fail(e) }
    }
    read() {
        return performance.now()-this.stamp<450 ? this.sample : {}
    }
    level(gain) {
        if (!this.analyser || this.context.state!=='running') return undefined
        this.analyser.getFloatTimeDomainData(this.samples)
        const rms=Math.sqrt(this.samples.reduce((sum,x)=>sum+x*x,0)/this.samples.length)
        return clamp((rms-.009)*gain,0,1)
    }
}
