import {post,stage} from './stage.js'
import {encoder,programTrack,release,sendMedia} from './media.js'

const connecting='Connecting to the stream server…'
const reconnecting='Reconnecting…'
const backlogHelp='Lower the model size or video bitrate and check your connection.'

async function send(path,data) {
    const response=await post('live/'+path,JSON.stringify(data),6500)
    return response.json()
}

export class Broadcast {
    constructor(mixer,changed) {
        this.mixer=mixer
        this.last={state:'idle',error:null}
        this.changed=(state,message)=>{
            this.last={state,error:state==='failed'?message:null}
            this.message=message
            changed(state,message)
        }
    }
    // An armed destination has only a name. Its address and key stay in the host.
    start({destination,server,key,bitrate,rateControl='capped',audio=true}) {
        if (this.session) return
        const track=audio?programTrack(this.mixer):null
        const config={...(destination?{destination}:{server,key}),bitrate,rateControl,height:stage.height,audio:!!track}
        const session=this.session={cancelled:false,config,track,catchUpUntil:0,slowUntil:0}
        session.finished=this.run(session)
    }
    get limit() {
        const session=this.session,now=performance.now()
        if (!session || session.cancelled || now>=session.catchUpUntil) return null
        return now<session.slowUntil?15:30
    }
    renderRate(target) {
        return Math.min(this.limit??target,target)
    }
    summary() {
        return {...this.last,destination:this.session?.config.destination??null,renderLimit:this.limit}
    }
    async run(session) {
        let failure
        try {
            const {config}=session
            this.changed('connecting',connecting)
            try {
                session.handle=await send('start',config)
            } finally {
                if (config.key) config.key=config.server=''
            }
            let failures=0
            while (!session.cancelled) {
                const {stable,backlog}=await this.publish(session)
                if (stable) failures=0
                if (session.cancelled) break
                if (++failures>5) throw Error(backlog?'Broadcast stopped after falling behind. '+backlogHelp:
                    'Could not reconnect. Check the destination and stream key.')
                const seconds=Math.min(2**(failures-1),8)
                const retry=' · retry '+failures+'/5 in '+seconds+' s'
                this.changed('retrying',backlog?'Broadcast fell behind'+retry+' · '+backlogHelp:'Signal lost'+retry)
                await new Promise(resolve=>{
                    const timer=setTimeout(resolve,1000*seconds)
                    session.cancel=()=>{clearTimeout(timer);resolve()}
                })
                if (session.cancelled) break
                this.changed('connecting',reconnecting)
                session.handle=await send('retry',session.handle)
            }
        } catch (error) {
            failure=error
        } finally {
            if (session.handle) {
                try {
                    await send('stop',session.handle)
                } catch {
                    failure=Error('No host confirmation. Check the receiver. The sender times out without media.')
                }
            }
            this.session=null
            if (failure) this.changed('failed',failure.message)
            else this.changed('idle','Broadcast stopped.')
        }
    }
    async publish(session) {
        const {config,handle}=session
        const recording=encoder(this.mixer,session.track,Math.max(2000,config.bitrate))
        let close,reject
        const completed=new Promise((resolve,fail)=>{close=resolve;reject=fail})
        const input=config.audio?'Mic mix':'Video only'
        let index=0,uploads=0,pending=0,live=0,sent=0
        let queue=Promise.resolve()
        let deadline,tail
        const reset=()=>{
            clearTimeout(deadline)
            deadline=setTimeout(()=>reject(Error('Live encoder stalled. Reduce the program resolution.')),9000)
        }
        const active=()=>this.encoder===recording && !session.cancelled
        try {
            this.encoder=recording
            session.cancel=close
            session.fail=reject
            recording.onstop=()=>{if (active()) reject(Error('Live encoder stopped.'))}
            recording.onerror=()=>{if (active()) reject(Error('Live encoding failed. Check the browser codecs.'))}
            recording.ondataavailable=event=>{
                if (!active() || !event.data.size) return
                const merge=uploads>=5
                const header=merge?'':JSON.stringify({...handle,index})+'\n'
                const size=header.length+event.data.size
                const job=merge?tail:{header,parts:[],bytes:0}
                if (!job || job.parts.length>=4 || job.bytes+event.data.size>4*1024*1024 ||
                    pending+size>12*1024*1024)
                    return reject(Error('The live encoder cannot keep up. Reduce the program resolution.'))
                job.parts.push(event.data)
                job.bytes+=event.data.size
                pending+=size
                if (merge) return
                tail=job
                index++
                uploads++
                queue=queue.then(async()=>{
                    if (tail===job) tail=null
                    if (!active()) return
                    const chunk=new Blob([job.header,...job.parts])
                    const {state,kbps,bytes,backlog,pending:waiting}=await sendMedia('live/chunk',chunk,900,active,6500)
                    if (!active()) return
                    // Six waiting chunks are normally about two seconds of video. Give a
                    // 30 fps desk room to recover too, then restore motion in two steps.
                    if (backlog===true) {
                        const now=performance.now()
                        session.catchUpUntil=now+7000
                        if (waiting>=6) session.slowUntil=now+3000
                    }
                    if (state==='lost') return close(backlog===true)
                    reset()
                    const warning=backlog===true?' · Falling behind. '+backlogHelp:''
                    if (state==='connecting') this.changed(state,(handle.attempt?reconnecting:connecting)+warning)
                    if (state==='stalled') this.changed(state,'No sender progress · 0 kb/s'+warning)
                    if (state==='live') {
                        if (bytes>sent) live++
                        sent=bytes
                        const rate=kbps+' kb/s · '+(bytes/1048576).toFixed(1)+' MiB'
                        this.changed(state,'Live · '+input+' · '+rate+warning)
                    }
                }).catch(reject).finally(()=>{pending-=job.header.length+job.bytes;uploads--})
            }
            reset()
            recording.start(300)
            const backlog=await completed
            return {stable:live>=30,backlog}
        } finally {
            clearTimeout(deadline)
            this.encoder=null
            try {
                if (recording.close) recording.close()
                else if (recording.state!=='inactive') recording.stop()
            } finally {
                release(recording.stream)
            }
        }
    }
    frame(seq) {
        try {
            this.encoder?.present(seq)
        } catch {
            this.session.fail(Error('The program frame could not be encoded.'))
        }
    }
    stop() {
        if (!this.session) return
        const session=this.session
        this.changed('stopping','Stopping broadcast…')
        session.cancelled=true
        session.cancel?.()
        return session.finished
    }
}
