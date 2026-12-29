import {isView,post,stage} from './stage.js'
import {canEncode,probeVp9,ProgramEncoder} from './webm.js'

export const supportsMedia=canEncode || !!(window.MediaRecorder && stage.captureStream && MediaRecorder.isTypeSupported('video/webm'))

const smallKbps=3500,fullHdKbps=8000
if (!isView && canEncode) {
    probeVp9(fullHdKbps)
    probeVp9(smallKbps,960,540)
}

export function programTrack(mixer) {
    return mixer.inputs?mixer.track():null
}

export function encoder(mixer,track=programTrack(mixer),liveBitrate) {
    // FFmpeg sets the destination bitrate. The shared source must also suit a later recording.
    const quality=stage.height===1080?fullHdKbps:smallKbps
    if (canEncode) return new ProgramEncoder(stage,track,quality,mixer)
    const bitrate=liveBitrate??quality
    const canvas=document.createElement('canvas')
    canvas.width=stage.width
    canvas.height=stage.height
    const context=canvas.getContext('2d',{alpha:false})
    context.globalCompositeOperation='copy'
    const stream=canvas.captureStream(30)
    try {
        if (track) stream.addTrack(track.clone())
        const preferred=track?'video/webm;codecs=vp8,opus':'video/webm;codecs=vp8'
        const mimeType=MediaRecorder.isTypeSupported(preferred)?preferred:'video/webm'
        const recorder=new MediaRecorder(stream,{mimeType,videoBitsPerSecond:bitrate*1000,audioBitsPerSecond:128000})
        recorder.present=()=>context.drawImage(stage,0,0)
        return recorder
    } catch (error) {
        release(stream)
        throw error
    }
}
export function release(stream) {
    stream?.getTracks().forEach(t=>t.stop())
}

const control=async (path,params={},timeout)=>(
    await post('record/'+path,JSON.stringify(params),timeout)
).json()

// Only media chunks are idempotent. A host error is final, and a stopped
// broadcast must not resend an old packet into a new connection.
export async function sendMedia(path,chunk,timeout,active,retryTimeout) {
    const send=async limit=>(await post(path,chunk,limit)).json()
    try {
        return await send(timeout)
    } catch (error) {
        if (!active() || !['TimeoutError','AbortError','TypeError'].includes(error.name)) throw error
        return send(retryTimeout)
    }
}

export class Recorder {
    constructor(mixer,changed) {
        this.mixer=mixer
        this.changed=changed
        this.state='idle'
        this.last={state:'idle',error:null}
    }
    status(state,message,error=null) {
        this.state=state
        this.last={state,error}
        this.changed(state,message)
    }
    // The machine is idle again right after saved or failed. This keeps the outcome.
    summary() {
        return {...this.last}
    }
    async start({audio:sound=true}={}) {
        if (this.state!=='idle') return
        this.status('starting','Opening recording folder…')
        this.finished=new Promise(resolve=>{this.resolve=resolve})
        this.stopRequested=false
        this.bytes=this.queued=this.queuedFrames=this.index=this.pending=0
        this.tail=null
        this.frames=[]
        this.failure=this.session=this.result=null
        this.queue=Promise.resolve()
        try {
            const recorder=this.recorder=encoder(this.mixer,sound?programTrack(this.mixer):null)
            const audio=recorder.stream.getAudioTracks().length>0
            this.session=await control('start',{height:stage.height,audio})
            this.audio=audio
            this.source=audio?'Mic mix':'Video only'
            recorder.onerror=e=>{
                if (this.recorder===recorder) this.fail(e.error||Error('Media encoder failed'))
            }
            recorder.ondataavailable=e=>{
                if (this.recorder===recorder) this.upload(e.data)
            }
            recorder.onstop=()=>{
                if (this.recorder===recorder) this.finalize()
            }
            this.wait=setTimeout(()=>this.cancelStart('No program frames arrived'),5000)
            if (this.stopRequested) this.stop()
        } catch (error) {
            this.failure=error
            await this.finalize()
        }
    }
    cancelStart(reason) {
        clearTimeout(this.wait)
        this.failure=Error(reason)
        this.status('stopping',reason)
        this.finalize()
    }
    ms() {
        return Math.round(performance.now()-this.started)
    }
    frame(seq) {
        if (!this.session || seq<=this.session.after) return
        if (this.state==='starting') {
            clearTimeout(this.wait)
            const started=performance.now()
            try {
                this.recorder.start(500)
                this.started=canEncode?this.recorder.origin/1000:started
            } catch (error) {
                return this.cancelStart(error.message)
            }
            this.status('recording',this.source+' · Recording')
        }
        if (this.state!=='recording') return
        if (this.frames.length>=240) return this.fail(Error('Encoder stalled'))
        try {
            this.frames.push([this.frames.length||this.index?this.ms():0,seq])
            this.recorder.present(seq)
        } catch (error) {
            this.fail(error)
        }
    }
    upload(data) {
        if (this.failure || (!data.size && !this.frames.length)) return
        // A brief stall can fill all six slots with small packets. Only extend a waiting
        // request, never the one already on the wire. Preserve both WebM and pose order.
        const merge=this.pending>=6
        const job=merge?this.tail:{index:this.index,parts:[],frames:[],payload:0,size:0}
        if (!job || job.parts.length>=6 || this.queuedFrames+this.frames.length>240)
            return this.fail(Error('Recording storage is too slow'))
        const frames=job.frames.concat(this.frames)
        const header=JSON.stringify({id:this.session.id,index:job.index,frames})+'\n'
        // The session token is URL-safe ASCII and all pose entries are numeric.
        const size=header.length+job.payload+data.size
        const queued=this.queued-job.size+size
        if (header.length>16384 || queued>16*1024*1024)
            return this.fail(Error('Recording storage is too slow'))
        this.queued=queued
        this.queuedFrames+=this.frames.length
        job.frames=frames
        job.header=header
        job.size=size
        job.payload+=data.size
        job.parts.push(data)
        this.frames=[]
        if (merge) return
        this.tail=job
        this.index++
        this.pending++
        this.queue=this.queue.then(async()=>{
            if (this.tail===job) this.tail=null
            if (this.failure) return
            const chunk=new Blob([job.header,...job.parts])
            // Resolve an interrupted local request before the host evicts its poses.
            const result=await sendMedia('record/chunk',chunk,2000,()=>!this.failure)
            this.bytes=result.bytes
            if (this.state==='recording')
                this.status('recording',this.source+' · '+Math.floor(this.ms()/1000)+' s · '+(this.bytes/1048576).toFixed(1)+' MiB')
        }).catch(error=>this.fail(error)).finally(()=>{
            this.pending--
            this.queued-=job.size
            this.queuedFrames-=job.frames.length
        })
    }
    fail(error) {
        this.failure??=error
        if (this.state==='recording') this.stop()
    }
    stop() {
        if (this.state==='starting') {
            this.stopRequested=true
            if (this.session) this.cancelStart('Recording cancelled')
        }
        if (this.state==='recording') {
            this.duration=Math.max(1,this.ms())
            this.status('stopping','Saving final frames…')
            if (this.recorder.state!=='inactive') this.recorder.stop(!!this.failure)
        }
        return this.finished
    }
    // End without a finished file. The host keeps what it wrote so far.
    abort() {
        if (this.state==='starting' || this.state==='recording') this.failure??=Error('Recording abandoned')
        return this.stop()
    }
    async finalize() {
        release(this.recorder?.stream)
        this.recorder=null
        if (this.state==='recording') {
            this.duration=Math.max(1,this.ms())
            this.status('stopping','Saving final frames…')
        }
        if (this.frames.length) this.upload(new Blob())
        await this.queue
        try {
            if (this.failure) throw this.failure
            // The host syncs both the video and the pose journal to disk before replying.
            const saved=await control('finish',{id:this.session.id,durationMs:this.duration,chunks:this.index},60000)
            this.result={directory:saved.directory,frames:saved.frames,bytes:saved.bytes,seconds:this.duration/1000}
            this.status('saved',saved.frames+' frames · '+saved.directory)
        } catch (error) {
            if (this.session) await control('abort',{id:this.session.id}).catch(()=>{})
            const where=this.session?' · Check partial files in '+this.session.directory:''
            this.status('failed',error.message+where,error.message)
        } finally {
            this.state='idle'
            this.resolve()
        }
    }
    async export({minutes,iki=false}={}) {
        if (this.state!=='idle') return
        const action=minutes?'clips':iki?'iki':'export'
        const progress=minutes?'Saving WebM clips…':iki?'Writing INX and Iki copies…':'Writing new INX projects and audio…'
        this.status('exporting',progress)
        try {
            const result=await control(action,{minutes},3600000)
            this.result=result
            const output=minutes?result.count+' WebM clip(s)':result.files.length+
                (iki?' Iki model(s) with INX and .iki.report.json':' INX project(s)')
            this.status('saved',output+' · '+result.directory)
        } catch (error) {
            this.status('saved','Could not export. '+error.message,error.message)
        } finally {
            this.state='idle'
        }
    }
    async download() {
        const result=await control('download')
        const link=document.createElement('a')
        link.href='/download/'+result.download
        link.download='Soul2D.webm'
        link.click()
    }
}
