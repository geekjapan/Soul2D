import {trackReader} from './audio.js'

export const canEncode=!!(globalThis.VideoEncoder && globalThis.VideoFrame &&
    globalThis.AudioEncoder && globalThis.MediaStreamTrackProcessor)

const realtime={framerate:30,latencyMode:'realtime',alpha:'discard'}
const vp9Codec='vp09.00.41.08'
const supportedVp9=[]

export async function probeVp9(kbps,width=1920,height=1080) {
    const config={...realtime,codec:vp9Codec,width,height,bitrate:kbps*1000}
    try {
        if ((await VideoEncoder.isConfigSupported(config)).supported) supportedVp9.push(config)
    } catch {
        // Keep VP8 when the browser cannot check this configuration.
    }
}

function uint(n,min=1) {
    const bytes=[]
    do {
        bytes.unshift(n & 255)
        n=Math.floor(n/256)
    } while (n || bytes.length<min)
    return new Uint8Array(bytes)
}

function element(id,...payload) {
    const size=payload.reduce((n,b)=>n+b.length,0)
    let width=1
    while (size>=2**(7*width)-1) width++
    const tag=uint(id)
    const length=uint(2**(width*7)+size,width)
    const bytes=new Uint8Array(tag.length+width+size)
    let offset=0
    for (const block of [tag,length,...payload]) {
        bytes.set(block,offset)
        offset+=block.length
    }
    return bytes
}

const number=(id,n)=>element(id,uint(n))
const string=(id,s)=>element(id,new TextEncoder().encode(s))

// The codes of ITU-T H.273 for the names that WebCodecs uses.
const matrices={rgb:0,bt709:1,bt470bg:5,smpte170m:6,'bt2020-ncl':9}
const transfers={bt709:1,smpte170m:6,linear:8,'iec61966-2-1':13,pq:16,hlg:18}
const primaries={bt709:1,bt470bg:5,smpte170m:6,bt2020:9,smpte432:12}

// VP8 cannot say how its colours are coded. Players then assume the limited range, and dark parts turn black.
function colour(space) {
    if (!space) return []
    const codes=[[0x55b1,matrices[space.matrix]],[0x55b9,space.fullRange==null?undefined:space.fullRange?2:1],
        [0x55ba,transfers[space.transfer]],[0x55bb,primaries[space.primaries]]]
    return [element(0x55b0,...codes.filter(([,code])=>code!==undefined).map(([id,code])=>number(id,code)))]
}

export function webmHeader({width,height,codec},channels,colorSpace) {
    const header=element(0x1a45dfa3,number(0x4286,1),number(0x42f7,1),number(0x42f2,4),
        number(0x42f3,8),string(0x4282,'webm'),number(0x4287,4),number(0x4285,2))
    const segment=new Uint8Array([0x18,0x53,0x80,0x67,0x01,255,255,255,255,255,255,255])
    const info=element(0x1549a966,number(0x2ad7b1,1000000),string(0x4d80,'Soul2D'),string(0x5741,'Soul2D'))
    // VP9 CodecPrivate stores profile, level and bit depth as id/length/value triples.
    const video=codec===vp9Codec?
        [string(0x86,'V_VP9'),element(0x63a2,new Uint8Array([1,1,0,2,1,41,3,1,8]))]:[string(0x86,'V_VP8')]
    const tracks=[element(0xae,number(0xd7,1),number(0x73c5,1),number(0x83,1),...video,
        number(0x23e383,33333333),element(0xe0,number(0xb0,width),number(0xba,height),...colour(colorSpace)))]
    if (channels) {
        const sampleRate=new Uint8Array(4)
        new DataView(sampleRate.buffer).setFloat32(0,48000)
        const opusHead=new Uint8Array([79,112,117,115,72,101,97,100,1,channels,56,1,128,187,0,0,0,0,0])
        tracks.push(element(0xae,number(0xd7,2),number(0x73c5,2),number(0x83,2),string(0x86,'A_OPUS'),
            element(0x63a2,opusHead),number(0x56aa,6500000),number(0x56bb,80000000),
            element(0xe1,element(0xb5,sampleRate),number(0x9f,channels))))
    }
    return [header,segment,info,element(0x1654ae6b,...tracks)]
}

export function cluster(blocks) {
    const start=blocks[0].ms
    return element(0x1f43b675,number(0xe7,start),...blocks.map(({ms,track,key,data})=>{
        const delta=ms-start
        if (delta<0 || delta>32767) throw Error('Invalid media timestamps')
        return element(0xa3,new Uint8Array([128+track,delta>>8,delta&255,key?128:0]),data)
    }))
}

const rate=48000

export class AudioClock {
    constructor(origin) {
        this.origin=origin
        this.frames=0
    }
    encode(encoder,source) {
        const {numberOfFrames:count,numberOfChannels:channels}=source
        if (source.sampleRate!==rate) throw Error('The microphone mix must use 48 kHz')
        const expected=(source.timestamp-this.origin)*rate/1e6
        const delta=Math.round(expected)-this.frames
        if (Math.abs(delta)>rate) throw Error('Microphone timing interrupted')
        if (this.frames===0 && expected<0) {
            const frameOffset=Math.ceil(-expected)
            if (frameOffset>=count) return
            const length=count-frameOffset
            const data=new Float32Array(length*channels)
            for (let c=0;c<channels;c++) {
                source.copyTo(data.subarray(c*length,(c+1)*length),{planeIndex:c,format:'f32-planar',frameOffset})
            }
            return this.send(encoder,data,length,channels)
        }
        if (delta<=-rate*.03) return
        const fill=delta>rate*.03 || (this.frames===0 && delta>0)
        if (fill) this.send(encoder,new Float32Array(delta*channels),delta,channels)
        const adjust=!fill && Math.abs(delta)>rate*.005?Math.sign(delta):0
        if (!adjust) {
            encoder.encode(source)
            this.frames+=count
            return
        }
        const length=count+adjust
        const data=new Float32Array(length*channels)
        const input=new Float32Array(count)
        for (let c=0;c<channels;c++) {
            source.copyTo(input,{planeIndex:c,format:'f32-planar'})
            for (let i=0;i<length;i++) {
                const x=i*(count-1)/(length-1)
                const j=Math.floor(x)
                data[c*length+i]=input[j]+(input[Math.min(j+1,count-1)]-input[j])*(x-j)
            }
        }
        this.send(encoder,data,length,channels)
    }
    send(encoder,data,frames,channels) {
        const timestamp=this.origin+Math.round(this.frames*1e6/rate)
        const audio=new AudioData({format:'f32-planar',timestamp,sampleRate:rate,numberOfChannels:channels,
            numberOfFrames:frames,data})
        try {
            encoder.encode(audio)
            this.frames+=frames
        } finally {
            audio.close()
        }
    }
}

const videos=new WeakMap()
const videoWindow=3
const queueSlots=2
const nowUs=()=>Math.round(performance.now()*1000)

// Reserve queue slots for renders on the way. WebCodecs can dequeue frames long before
// emitting them, so also bound the number still awaiting output.
export function waitForVideo(stage,renders) {
    const video=videos.get(stage)
    if (!video) return
    const busy=pending=>{
        const queued=video.encoder.encodeQueueSize+(video.waiting?1:0)
        return (queued>0 && queued+pending>=queueSlots) ||
            (video.inFlight.length>0 && video.inFlight.length+pending>=videoWindow)
    }
    if (!busy(renders)) return
    return new Promise(resolve=>{
        const resume=()=>{
            clearTimeout(renderTimeout)
            clearTimeout(deadline)
            video.resume=null
            resolve()
        }
        // Renders already on the way can fill the codec before the short timeout expires.
        const renderTimeout=busy(0)?null:setTimeout(()=>{
            if (!busy(0)) resume()
        },100)
        const deadline=setTimeout(resume,250)
        let lastRender
        video.resume=seq=>{
            // Recording and live output can both report the same skipped render.
            if (seq!=null && seq!==lastRender && renders>0) {
                lastRender=seq
                renders--
            }
            if (!video.sessions.size || !busy(renders)) resume()
        }
    })
}

// Only the video stream belongs to the stage. Each WebM keeps its own clock and audio.
class StageVideo {
    constructor(stage,bitrate) {
        this.stage=stage
        this.sessions=new Set()
        this.inFlight=[]
        this.lastTimestamp=-1
        this.due=0
        const {width,height}=stage
        this.config=supportedVp9.find(c=>c.width===width && c.height===height && c.bitrate===bitrate)??
            {...realtime,codec:'vp8',width,height,bitrate}
        const error=error=>{
            for (const session of this.sessions) session.onerror({error})
        }
        this.redraw=()=>{
            this.redrawTimer=null
            // A busy page runs this late, but the stage has shown the picture since before it was due.
            // Keep that time, or the picture falls behind the sound. Stay near the clock after a long stop.
            const due=Math.max(this.due,nowUs()-1000000)
            try {this.capture(this.earlySeq,false,due)} catch (cause) {error(cause)}
        }
        const ready=()=>{
            try {this.submit()} catch (cause) {error(cause)}
            this.resume?.()
        }
        this.encoder=new VideoEncoder({error,output:(chunk,metadata)=>{
            this.colorSpace=metadata?.decoderConfig?.colorSpace??this.colorSpace
            while (this.inFlight[0]<=chunk.timestamp) this.inFlight.shift()
            for (const session of this.sessions) {
                if (chunk.timestamp<session.firstVideo || chunk.timestamp>session.lastVideo) continue
                if (session.latest[1]<0 && chunk.type!=='key') {
                    this.nextKey=0
                    continue
                }
                session.receive(1,chunk)
            }
            ready()
        }})
        try {
            this.encoder.configure(this.config)
        } catch (cause) {
            if (this.encoder.state!=='closed') this.encoder.close()
            throw cause
        }
        this.encoder.ondequeue=ready
        videos.set(stage,this)
    }
    join(session) {
        this.sessions.add(session)
        // A pending frame can predate the join even when the timer has not advanced.
        session.firstVideo=Math.max(session.origin,this.lastTimestamp+1)
        session.lastVideo=Infinity
        this.due=Math.max(this.due,session.firstVideo)
        this.nextFrame=session.origin
        this.nextKey=session.firstVideo
    }
    leave(session) {
        if (!this.sessions.delete(session) || this.sessions.size) return
        videos.delete(this.stage)
        this.cancelRedraw()
        this.resume?.()
        this.waiting?.frame.close()
        this.waiting=null
        this.encoder.ondequeue=null
        if (this.encoder.state!=='closed') this.encoder.close()
    }
    cancelRedraw() {
        if (this.redrawTimer!=null) clearTimeout(this.redrawTimer)
        this.redrawTimer=null
    }
    present(seq,last=false) {
        if (seq!=null && seq===this.lastSeq) return
        this.capture(seq,last)
        this.resume?.(seq)
    }
    capture(seq,last=false,due=Infinity) {
        const timestamp=Math.max(Math.min(nowUs(),due),this.lastTimestamp+1)
        // The next render may arrive long after the picture is due. Sample the stage
        // once at the deadline, without retaining a snapshot for every early render.
        if (!last && timestamp<this.nextFrame) {
            this.earlySeq=seq
            if (this.redrawTimer==null) {
                const wait=Math.ceil((this.nextFrame-timestamp)/1000)
                this.due=timestamp+wait*1000
                this.redrawTimer=setTimeout(this.redraw,wait)
            }
            return
        }
        this.cancelRedraw()
        // A slot can open before the dequeue notification reaches the desk.
        this.submit()
        const frame=new VideoFrame(this.stage,{timestamp,alpha:'discard'})
        // Keep the newest picture when the desk resumes before the codec.
        this.waiting?.frame.close()
        this.waiting={frame,keyFrame:timestamp>=this.nextKey}
        this.lastSeq=seq
        this.lastTimestamp=timestamp
        this.nextFrame=Math.max(timestamp+8000,this.nextFrame+1000000/30)
        this.submit(last)
    }
    submit(force=false) {
        if (!this.waiting) return
        const {frame,keyFrame}=this.waiting
        if (!force) {
            const queued=this.encoder.encodeQueueSize
            if (queued>=queueSlots) return
            // If the codec silently dropped the whole window, try one frame per second.
            if (this.inFlight.length>=videoWindow && (queued || frame.timestamp-this.inFlight.at(-1)<1000000)) return
        }
        this.waiting=null
        try {
            if (keyFrame && frame.timestamp>=this.nextKey) this.nextKey=frame.timestamp+2000000
            this.inFlight.push(frame.timestamp)
            if (this.inFlight.length>videoWindow) this.inFlight.shift()
            this.encoder.encode(frame,{keyFrame})
        } finally {
            frame.close()
        }
    }
    finish() {
        if (this.sessions.size===1) this.cancelRedraw()
        this.submit(true)
        // Cover a paused stage through the end of the take without stealing the next live frame.
        if (nowUs()>=this.nextFrame) this.present(undefined,true)
        return this.lastTimestamp
    }
}

export class ProgramEncoder {
    constructor(stage,track,bitrate,mixer) {
        this.mixer=mixer
        this.stage=stage
        this.stream=new MediaStream(track?[track.clone()]:[])
        this.bitrate=bitrate*1000
        this.state='inactive'
    }
    start(interval) {
        this.state='recording'
        this.origin=nowUs()
        const [mic]=this.stream.getAudioTracks()
        const channels=mic?.getSettings().channelCount||2
        this.pending=[]
        this.bytes=0
        this.interval=interval
        this.next=interval
        this.latest=[0,-1,mic?-1:Infinity]
        try {
            const error=error=>this.onerror({error})
            if (mic) {
                this.audio=new AudioEncoder({error,output:chunk=>this.receive(2,chunk)})
                this.audio.configure({codec:'opus',numberOfChannels:channels,sampleRate:48000,bitrate:128000})
                this.clock=new AudioClock(this.origin)
                this.reader=this.mixer?.reader?.(mic)??trackReader(mic)
            }
            this.source=videos.get(this.stage)??new StageVideo(this.stage,this.bitrate)
            this.source.join(this)
            // The encoder tells the colours with its first picture.
            this.header=()=>webmHeader(this.source.config,mic?channels:0,this.source.colorSpace)
            this.video=this.source.encoder
            const reader=this.reader
            if (reader) {
                this.reading=this.readAudio(reader)
                this.reading.catch(cause=>{if (reader===this.reader) error(cause)})
            }
        } catch (error) {
            this.close()
            throw error
        }
    }
    async readAudio(reader) {
        const {audio}=this
        // AudioClock may submit silence and the mic block together. Leave both slots
        // free before pulling another block from the bounded track processor.
        const full=()=>audio.encodeQueueSize+2>100
        while (reader===this.reader) {
            if (full()) {
                await new Promise(resolve=>{
                    const resume=()=>{
                        clearTimeout(timer)
                        audio.ondequeue=this.resumeAudio=null
                        resolve()
                    }
                    // AudioClock can bridge up to one second of missing input.
                    const timer=setTimeout(resume,1000)
                    this.resumeAudio=resume
                    audio.ondequeue=()=>{if (!full()) resume()}
                })
                if (reader!==this.reader) return
                if (full()) throw Error('Audio encoder stalled')
            }
            const {done,value}=await reader.read()
            if (done) {
                if (reader===this.reader && this.state==='recording') throw Error('Microphone mix stopped')
                return
            }
            try {
                // Save a block delivered just before cancellation, but never encode after discard.
                if (audio===this.audio && this.state!=='inactive') this.clock.encode(audio,value)
            } finally {
                value.close()
            }
            this.heard?.()
        }
    }
    present(seq) {
        if (this.state==='recording') this.source.present(seq)
    }
    receive(track,chunk) {
        try {
            const us=chunk.timestamp-this.origin
            const ms=Math.max(0,Math.round(us/1000))
            if (ms<this.latest[track] || Math.abs(ms-(performance.now()-this.origin/1000))>5000)
                throw Error('Media encoder lost synchronization')
            this.latest[track]=ms
            this.bytes+=chunk.byteLength
            if (this.pending.length>320 || this.bytes>16*1024*1024) throw Error('Media encoder stalled')
            const data=new Uint8Array(chunk.byteLength)
            chunk.copyTo(data)
            this.pending.push({track,ms,data,key:chunk.type==='key'})
            const through=Math.min(this.latest[1],this.latest[2])
            if (through>=this.next) {
                this.emit(through)
                this.next=through+this.interval
            }
        } catch (error) {
            this.onerror({error})
        }
    }
    emit(through) {
        const packets=this.pending.filter(p=>p.ms<=through).sort((a,b)=>a.ms-b.ms)
        if (!packets.length) return
        this.pending=this.pending.filter(p=>p.ms>through)
        this.bytes=this.pending.reduce((total,p)=>total+p.data.length,0)
        const data=new Blob([...this.header?.()??[],cluster(packets)],{type:'video/webm'})
        this.header=null
        this.ondataavailable({data})
    }
    async cancelAudio() {
        const reader=this.reader
        this.reader=null
        this.resumeAudio?.()
        await reader?.cancel()
    }
    close() {
        this.state='inactive'
        this.cancelAudio().catch(()=>{})
        this.source?.leave(this)
        if (this.audio && this.audio.state!=='closed') this.audio.close()
    }
    // The microphone lags behind the stage, above all on a busy page. Read on to the last picture.
    async catchUp() {
        if (!this.reader) return
        let timer
        const reached=new Promise(resolve=>{
            this.heard=()=>{
                if (this.origin+this.clock.frames*1e6/rate>=this.lastVideo) this.cancelAudio().then(resolve,resolve)
            }
            timer=setTimeout(resolve,1000)
            this.heard()
        })
        try {
            await Promise.race([reached,this.reading])
        } finally {
            clearTimeout(timer)
        }
    }
    async drain() {
        await this.catchUp()
        await Promise.all([this.cancelAudio(),this.reading])
        if (this.state!=='stopping') return
        await Promise.all([this.video.flush(),this.audio?.flush()])
    }
    async stop(discard=false) {
        if (this.state!=='recording') return
        let timeout
        try {
            this.state='stopping'
            if (discard) return
            this.lastVideo=this.source.finish()
            const stalled=new Promise((_,reject)=>{
                timeout=setTimeout(()=>reject(Error('Media encoder failed to finish')),8000)
            })
            await Promise.race([this.drain(),stalled])
            if (this.latest[1]<0) throw Error('No video keyframe was encoded')
            this.emit(Infinity)
        } catch (error) {
            this.onerror({error})
        } finally {
            clearTimeout(timeout)
            this.close()
            this.onstop()
        }
    }
}
