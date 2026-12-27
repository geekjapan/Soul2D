import {clamp} from './motion.js'
import {rms,selectedMicrophone} from './audio.js'
import {limbSignals,wide} from './hands.js'

export function signals(data) {
    const {matrix:m,blend:b={}}=data
    const out=limbSignals(data)
    if (m?.length===16) {
        const angle = 180/(Math.PI*30)
        Object.assign(out,{
            yaw:wide(Math.asin(clamp(-m[2]))*angle),
            pitch:wide(-Math.atan2(m[6],m[10])*angle),
            roll:wide(-Math.atan2(m[1],m[0])*angle),
            eyeL:clamp(1-1.25*b.eyeBlinkLeft,0,1), eyeR:clamp(1-1.25*b.eyeBlinkRight,0,1),
            gazeX:wide(b.eyeLookOutLeft+b.eyeLookInRight-b.eyeLookInLeft-b.eyeLookOutRight),
            gazeY:wide(b.eyeLookUpLeft+b.eyeLookUpRight-b.eyeLookDownLeft-b.eyeLookDownRight),
            mouth:clamp(1.6*b.jawOpen,0,1),
            smile:clamp(b.mouthSmileLeft+b.mouthSmileRight-b.mouthFrownLeft-b.mouthFrownRight-b.mouthPucker),
            browL:clamp(b.browOuterUpLeft+b.browInnerUp-b.browDownLeft),
            browR:clamp(b.browOuterUpRight+b.browInnerUp-b.browDownRight),
        })
    }
    return Object.fromEntries(Object.entries(out).filter(([,v])=>Number.isFinite(v)))
}

const maxAge=450
const refusals={NotAllowedError:'browser_permission',SecurityError:'browser_permission',
    NotSupportedError:'browser_permission',NotFoundError:'not_ready',NotReadableError:'not_ready',
    OverconstrainedError:'not_ready'}
const stallMs=2000

function pictureNumber(video) {
    // A detached element can count every camera picture as dropped. Use the total.
    try { return video.getVideoPlaybackQuality?.()?.totalVideoFrames || 0 }
    catch { return 0 }
}

// When a face turns far away, the detector finds wrong faces in single pictures. After a loss or a jump a face
// counts only once this many pictures in a row agree. Measured heads turn at up to 300 degrees per second.
const steady=4,fastest=600
function turned(a,b) {
    let dot=0
    for (const i of [0,1,2,4,5,6,8,9,10]) dot+=a[i]*b[i]
    return Math.acos(clamp((dot-1)/2))*180/Math.PI
}

class Detector {
    constructor(group) {
        this.group=group
        this.frames=this.dropped=0
        this.retried=false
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
        this.lastPicture=0
        this.stamp=-Infinity
        this.sample={}
        this.seen=null
        this.agreed=steady
    }
    trusts({matrix,t}) {
        if (this.group!=='face') return true
        const {seen}=this
        this.seen=matrix?.length===16 ? {matrix,t} : null
        if (!this.seen) this.agreed=0
        else if (seen && turned(seen.matrix,matrix)>fastest*(t-seen.t)/1000) this.agreed=1
        else this.agreed++
        return !this.seen || this.agreed>=steady
    }
    start(changed,failed) {
        this.restart=()=>{
            this.stop()
            this.start(changed,failed)
        }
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
                    this.retried=false
                    this.warning=''
                    if (this.trusts(data)) {
                        this.sample=signals(data)
                        this.stamp=data.t
                    }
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
    // Re-read the counter at copy time for a picture queued behind a busy detector.
    async submit(video,t,picture=pictureNumber(video)) {
        if (!this.ready) return
        if (this.pending!==null && t-this.pending<stallMs) {
            this.latest={video,t}
            return
        }
        if (video.readyState<2 || performance.now()-t>=maxAge) {
            this.dropped++
            return
        }
        if (picture>0 && picture===this.lastPicture) return
        if (this.pending!==null) {
            // A missing bitmap or worker reply must not block every later picture.
            // Replace only this detector, once until it answers with a fresh result.
            if (this.retried) {
                this.warning='Tracker stalled. Restart capture.'
                return
            }
            this.retried=true
            this.dropped++
            this.restart()
            return
        }
        this.lastPicture=picture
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
    constructor(changed,mixer,devicesChanged) {
        this.changed=message=>{this.text=message;changed(message)}
        this.mixer=mixer
        this.devicesChanged=devicesChanged
        this.version=0
        this.stop()
    }
    stop() {
        this.version++
        clearTimeout(this.faceExpiry)
        clearTimeout(this.callbackWatch)
        this.faceExpiry=null
        this.callbackWatch=null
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
        this.stream=this.video=null
        this.phase='off'
        this.stopAudio()
        this.changed('Off')
    }
    stopAudio() {
        this.selected?.close()
        this.selected=null
        this.source?.disconnect()
        this.analyser?.disconnect()
        this.wave?.samples.fill(0)
        if (this.context) {
            if (this.mixer) this.mixer.release(this.analyser)
            else this.context.close()
        }
        this.context=this.source=this.analyser=this.wave=null
    }
    async start(video,audio,body,{cameraId,microphoneId}={}) {
        this.stop()
        const id=this.version
        const fail=(e,phase='failed')=>{
            if (id===this.version) {
                this.stop()
                this.phase=phase
                this.changed(String(e))
            }
        }
        this.phase='starting'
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
            let lostMic=false
            for (const track of stream.getTracks()) track.onended=()=>{
                if (id!==this.version) return
                this.devicesChanged?.()
                if (track.kind!=='audio' || !video) return fail('Device disconnected','lost')
                track.onended=null
                track.stop()
                lostMic=true
                this.stopAudio()
                this.changed('Mic disconnected')
            }
            if (audio) {
                let mic=stream.getTracks().find(t=>t.kind==='audio')
                if (!mic) throw Error('Microphone unavailable')
                if (microphoneId) {
                    this.selected=selectedMicrophone(mic,microphoneId,mic.onended)
                    mic=this.selected.track
                }
                this.context=this.mixer?.acquire()??new AudioContext()
                this.analyser=this.context.createAnalyser()
                this.analyser.fftSize=2048
                this.wave={samples:new Float32Array(this.analyser.fftSize),sampleRate:this.context.sampleRate}
                this.source=this.context.createMediaStreamSource(this.selected?new MediaStream([mic]):stream)
                this.source.connect(this.analyser)
                await this.context.resume()
                if (id!==this.version) return
                if (!lostMic) this.mixer?.attach(this.analyser,mic)
            }
            if (!video) { this.phase='open'; this.changed('Mic live'); return }
            this.video=document.createElement('video')
            this.video.muted=true
            this.video.playsInline=true
            this.video.srcObject=stream
            await this.video.play()
            if (id!==this.version) return
            let last=-1,acquired=-Infinity,status='',stalled=false,attempted=false
            const report=()=>{
                if (id!==this.version) return
                const now=performance.now()
                const live=Number.isFinite(this.face.read(now).yaw)
                // A stalled camera may never deliver another frame callback.
                if (live && this.faceExpiry==null) {
                    this.faceExpiry=setTimeout(()=>{
                        if (id!==this.version) return
                        this.faceExpiry=null
                        report()
                    },Math.ceil(maxAge-(now-this.face.stamp)))
                }
                const label=this.face.warning || (!this.face.ready?'Loading local tracker':live?'Face live':'Face lost')
                const warning=this.body.warning?' · Body unavailable. '+this.body.warning:''
                const camera=stalled?' · Camera stalled. Check the camera or restart capture.':''
                const message=(lostMic?'Mic disconnected · ':audio?'Mic · ':'')+label+camera+warning
                if (message!==status) this.changed(status=message)
            }
            report()
            this.phase='open'
            this.face.start(report,fail)
            if (id!==this.version) return
            if (body) this.body.start(report,report)
            let current,lastFrame=performance.now(),lastPicture=0
            const schedule=()=>{
                this.frameId=this.video.requestVideoFrameCallback?.(current)??requestAnimationFrame(current)
            }
            const arm=()=>{
                const callback=(_,metadata)=>{
                    if (id!==this.version || current!==callback) return
                    tick(metadata)
                }
                current=callback
                schedule()
            }
            const tick=metadata=>{
                schedule()
                if (this.video.readyState<2 || (!metadata && this.video.currentTime===last)) return
                last=this.video.currentTime
                const now=performance.now()
                const stamp=metadata?.captureTime??metadata?.presentationTime
                const t=Number.isFinite(stamp)?Math.min(now,stamp):now
                // MediaPipe requires increasing timestamps even after a result expires.
                if (t<=acquired) return
                acquired=t
                const picture=pictureNumber(this.video)
                if (now-t<maxAge && (!picture || picture!==lastPicture)) {
                    lastFrame=now
                    lastPicture=picture
                    stalled=attempted=false
                }
                this.face.submit(this.video,t,picture)
                if (body) this.body.submit(this.video,t,picture)
                report()
            }
            arm()
            const watch=()=>{
                if (id!==this.version) return
                const remaining=stallMs-(performance.now()-lastFrame)
                if (remaining<=0) {
                    stalled=true
                    // Re-arm a lost callback. Never use the watchdog as an image source.
                    if (this.video.requestVideoFrameCallback && this.video.cancelVideoFrameCallback) {
                        this.video.cancelVideoFrameCallback(this.frameId)
                        arm()
                    }
                    // A paused element can leave the original camera and microphone running.
                    // Try playback once per interruption without requesting either device again.
                    const track=stream.getVideoTracks?.()[0]
                    if (!attempted && this.video.paused && track?.readyState==='live' && !track.muted && track.enabled) {
                        attempted=true
                        this.video.play().catch(()=>{}) // Keep the warning until pictures actually resume.
                    }
                    report()
                }
                if (id===this.version) this.callbackWatch=setTimeout(watch,remaining>0?Math.ceil(remaining):stallMs)
            }
            this.callbackWatch=setTimeout(watch,stallMs)
        } catch(e) {
            if (id!==this.version) return
            const blocked=e.name==='NotAllowedError' && !this.stream && 'Access to the '
                +[video&&'camera',audio&&'microphone'].filter(Boolean).join(' and ')
                +" is blocked. Allow it in the browser's settings for this page and in the system's privacy settings."
                +' Then start the devices again.'
            fail(blocked||e)
            throw Object.assign(Error(blocked||e.message||String(e)),{code:refusals[e.name]??'operation_failed'})
        }
    }
    summary() {
        const {video,phase}=this
        const state=phase!=='open'?phase:video && !this.face.ready?'starting':'live'
        return {state,camera:!!video,microphone:!!this.analyser,faceHz:video?this.stats().face.hz:null}
    }
    inputs() {
        const {state,camera,microphone,faceHz}=this.summary()
        const label=kind=>this.stream?.getTracks().find(t=>t.kind===kind)?.label||null
        return {state,camera:{on:camera,label:camera?label('video'):null,faceHz,bodyHz:camera?this.stats().body.hz:null},
            microphone:{on:microphone,label:microphone?label('audio'):null},text:this.text}
    }
    read() {
        const now=performance.now()
        return {...this.face.read(now),...this.body.read(now)}
    }
    gestureTime(t) {
        return t*1000-this.body.stamp<maxAge ? this.body.stamp/1000 : t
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
