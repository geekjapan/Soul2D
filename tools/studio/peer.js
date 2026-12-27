import {channelCount} from './remote_motion.js'

const inviteLifetime=300000,reconnectLifetime=15000,slowConnection=10000,maxCode=32768
const tickSize=6,header=10,packetSize=header+2*channelCount,sendRate=30,interval=1000/sendRate
const tickInterval=100,freshness=450,maxTicks=Math.ceil(freshness/tickInterval)

function dataOnly(sdp) {
    if (typeof sdp!=='string' || !sdp.startsWith('v=0')) return false
    const lines=sdp.trimEnd().split(/\r?\n/)
    const media=lines.filter(line=>line.startsWith('m='))
    return lines[0]==='v=0' && lines.every(line=>/^[a-z]=[ -~]*$/.test(line)) && media.length===1
        && /^m=application [1-9]\d{0,4} UDP\/DTLS\/SCTP webrtc-datachannel$/.test(media[0])
        && lines.some(line=>line.startsWith('a=fingerprint:'))
        && lines.some(line=>line.startsWith('a=sctp-port:'))
}

function parseCode(text,type) {
    if (typeof text!=='string' || text.length>maxCode || new TextEncoder().encode(text).length>maxCode) return {}
    let code
    try {code=JSON.parse(text)} catch {return {}}
    if (code?.v!==1 || code.type!==type || Object.keys(code).length!==5
        || typeof code.id!=='string' || !/^[0-9a-f]{32}$/.test(code.id)
        || !Number.isSafeInteger(code.expires) || !dataOnly(code.sdp)) return {}
    // Only diagnose clock differences for a structurally valid data-only code.
    const now=Date.now()
    if (code.expires<=now) return {timing:'expired'}
    if (code.expires>now+inviteLifetime) return {timing:'early'}
    return {code}
}

// Network byte order. Only the host sends ticks. The guest echoes the latest ID without sending a clock.
function packet(size,kind,id) {
    const frame=new DataView(new ArrayBuffer(size))
    frame.setUint8(0,1)
    frame.setUint8(1,kind)
    frame.setUint32(2,id)
    return frame
}

function encode(sequence,tick,pose) {
    const frame=packet(pose===null?header:packetSize,pose===null?1:0,sequence)
    frame.setUint32(6,tick)
    if (pose) for (let i=0;i<channelCount;i++) frame.setInt16(header+i*2,pose[i])
    return frame.buffer
}

function decode(data,role) {
    if (!(data instanceof ArrayBuffer) || data.byteLength<tickSize) return null
    const frame=new DataView(data)
    const kind=frame.getUint8(1),sequence=frame.getUint32(2)
    if (frame.getUint8(0)!==1 || !sequence) return null
    if (role==='guest') return kind===2 && data.byteLength===tickSize?{tick:sequence}:null
    if (kind!==0 && kind!==1) return null
    if (data.byteLength!==(kind===1?header:packetSize)) return null
    const tick=frame.getUint32(6)
    if (!tick) return null
    if (kind===1) return {sequence,tick,pose:null}
    const pose=new Int16Array(channelCount)
    for (let i=0;i<channelCount;i++) {
        pose[i]=frame.getInt16(header+i*2)
        if (pose[i]===-32768) return null
    }
    return {sequence,tick,pose}
}

function allow(times,now,limit) {
    if (times.length===limit) {
        if (now-times[0]<1000) return false
        times.shift()
    }
    times.push(now)
    return true
}

// A page cannot tell why no route opens. Often the system keeps the browser off the local network.
const advice="On both computers, check the browser's Local Network access and the connection settings."
const unreachable=`Could not connect. ${advice} Then exchange new codes.`

const coded=(code,message)=>Object.assign(Error(message),{code})

export class Peer {
    #session=null
    state='idle'
    message=''
    code=''
    constructor(changed) {
        this.changed=changed
    }
    get role() {return this.#session?.role??null}
    get sharing() {return this.#session?.sharing??false}
    get quality() {
        const last=this.#session?.last
        if (this.state==='interrupted') return 'stale'
        if (last===undefined) return 'waiting'
        if (last===null) return 'paused'
        return performance.now()-last<freshness?'live':'stale'
    }
    #status(state,message,code='') {
        this.state=state
        this.message=message
        this.code=code
        this.changed()
    }
    #error(message,code='invalid_argument') {
        this.#status(this.state,message,this.code)
        return coded(code,message)
    }
    #finish(state,message) {
        const session=this.#session
        if (!session) return
        this.#session=null
        clearTimeout(session.timer)
        clearTimeout(session.slowTimer)
        clearTimeout(session.pauseTimer)
        clearTimeout(session.tickTimer)
        session.cancel()
        session.channel?.close()
        session.pc?.close()
        this.#status(state,message)
    }
    close() {
        this.#finish('closed','Connection closed.')
    }
    #active(session) {
        if (this.#session!==session) return false
        if (Date.now()<session.deadline) return true
        this.#expire()
        return false
    }
    #expire() {
        this.#finish('failed',this.state==='interrupted'?'Reconnect timed out.':
            this.state==='connecting'?unreachable:'Invitation expired.')
    }
    #deadline(session,deadline) {
        clearTimeout(session.timer)
        session.deadline=deadline
        if (deadline!==Infinity) session.timer=setTimeout(()=>{
            if (this.#session===session && session.deadline===deadline) this.#expire()
        },deadline-Date.now())
    }
    #connection(session) {
        if (!this.#active(session)) return
        const {pc,channel}=session
        if (pc.connectionState==='failed' || pc.connectionState==='closed') {
            this.#finish('failed',['connecting','replying'].includes(this.state)?unreachable:
                'Connection lost. Exchange new codes.')
        } else if (pc.connectionState==='disconnected' && this.state==='connected') {
            clearTimeout(session.tickTimer)
            clearTimeout(session.pauseTimer)
            session.issued?.clear()
            session.tickTime=-Infinity
            session.pose=null
            session.last=undefined
            this.#deadline(session,Date.now()+reconnectLifetime)
            this.#status('interrupted','Connection interrupted. Reconnecting for up to 15 seconds.')
        } else if (pc.connectionState==='connected' && channel.readyState==='open' &&
            ['connecting','replying','interrupted'].includes(this.state)) {
            this.#deadline(session,Infinity)
            this.#status('connected','Connected.')
            if (session.role==='host') this.#tick(session)
        }
    }
    #tick(session) {
        if (!this.#active(session) || this.state!=='connected') return
        session.tickTimer=setTimeout(()=>this.#tick(session),tickInterval)
        const {channel,issued}=session,now=performance.now()
        if (channel.readyState!=='open' || channel.bufferedAmount>tickSize || !allow(session.sent,now,sendRate)) return
        if (session.tick===0xffffffff) return this.#finish('failed','Connection expired. Exchange new codes.')
        if (issued.size===maxTicks) issued.delete(issued.keys().next().value)
        issued.set(++session.tick,now)
        try {
            channel.send(packet(tickSize,2,session.tick).buffer)
        } catch {
            this.#finish('failed','Could not send a connection check. Exchange new codes.')
        }
    }
    async invite(ice={}) {
        return this.#create(null,ice)
    }
    async join(text,ice={}) {
        const {code:offer,timing}=parseCode(text,'offer')
        if (timing==='early')
            throw this.#error('Invitation not valid yet. Check both computer clocks and ask for a new invitation.')
        if (timing==='expired')
            throw this.#error('Invitation expired. Check both computer clocks and ask for a new invitation.')
        if (!offer) throw this.#error('Invalid invitation. Paste the full invitation from the host.')
        return this.#create(offer,ice)
    }
    async #create(offer,ice) {
        this.close()
        const session=this.#session={role:offer?'guest':'host',expires:offer?.expires??Date.now()+inviteLifetime,
            sharing:false,sequence:0,tick:0,tickTime:-Infinity,sent:[],received:[]}
        if (!offer) session.issued=new Map()
        const cancelled=new Promise(resolve=>session.cancel=resolve)
        session.wait=promise=>Promise.race([promise,cancelled])
        this.#deadline(session,session.expires)
        this.#status('creating','Gathering connection details…')
        if (!this.#active(session)) return
        try {
            session.id=offer?.id??Array.from(crypto.getRandomValues(new Uint8Array(16)),
                byte=>byte.toString(16).padStart(2,'0')).join('')
            const pc=session.pc=new RTCPeerConnection(ice)
            const channel=session.channel=pc.createDataChannel('soul2d-motion-v1',
                {ordered:false,maxRetransmits:0,negotiated:true,id:0})
            channel.binaryType='arraybuffer'
            channel.onmessage=event=>this.#receive(session,event.data)
            pc.ontrack=pc.ondatachannel=()=>{
                if (this.#active(session)) this.#finish('failed','Unexpected media or channel.')
            }
            pc.onconnectionstatechange=channel.onopen=()=>this.#connection(session)
            channel.onclose=channel.onerror=()=>{
                if (this.#active(session)) this.#finish('failed','Motion channel closed. Exchange new codes.')
            }
            if (offer) {
                await session.wait(pc.setRemoteDescription({type:'offer',sdp:offer.sdp}))
                if (!this.#active(session)) return
            }
            const description=await session.wait(offer?pc.createAnswer():pc.createOffer())
            if (!this.#active(session)) return
            await session.wait(pc.setLocalDescription(description))
            if (!this.#active(session)) return
            if (pc.iceGatheringState!=='complete') {
                await session.wait(new Promise(resolve=>{
                    pc.onicegatheringstatechange=()=>{if (pc.iceGatheringState==='complete') resolve()}
                }))
                pc.onicegatheringstatechange=null
                if (!this.#active(session)) return
            }
            const {id,expires}=session,{type,sdp}=pc.localDescription
            const code=JSON.stringify({v:1,id,expires,type,sdp})
            if (!parseCode(code,offer?'answer':'offer').code) throw Error()
            if (offer) this.#status('replying','Send your reply privately to the host.',code)
            else this.#status('inviting','Send your invitation privately to the guest.',code)
        } catch {
            if (!this.#active(session)) return
            const message='Could not prepare the connection. Check WebRTC and network settings.'
            this.#finish('failed',message)
            throw coded('operation_failed',message)
        }
    }
    async accept(text) {
        const session=this.#session
        if (this.state!=='inviting' || !this.#active(session)) throw this.#error('Create an invitation first.','not_ready')
        const {code:reply}=parseCode(text,'answer')
        if (!reply || reply.id!==session.id || reply.expires!==session.expires)
            throw this.#error('Invalid or expired reply. Use the reply to this invitation.')
        const code=this.code
        this.#status('connecting','Connecting…')
        try {
            await session.wait(session.pc.setRemoteDescription({type:'answer',sdp:reply.sdp}))
        } catch {
            if (!this.#active(session)) return
            const message='Could not use this reply. Check it with the guest.'
            this.#status('inviting',message,code)
            throw coded('operation_failed',message)
        }
        if (!this.#active(session) || this.state!=='connecting') return
        session.slowTimer=setTimeout(()=>{
            if (this.#session===session && this.state==='connecting')
                this.#status('connecting',`Still connecting. ${advice}`)
        },slowConnection)
    }
    share(on) {
        const session=this.#session
        if (this.role!=='guest' || session.sharing===on) return
        if (on===true && this.state==='connected') {
            clearTimeout(session.pauseTimer)
            session.sharing=true
        } else if (on===false) {
            session.sharing=false
            session.last=null
            if (this.state==='connected') {
                const delay=session.sent.length===sendRate?Math.ceil(session.sent[0]+1000-performance.now()):0
                if (delay>0) session.pauseTimer=setTimeout(()=>{
                    if (this.#active(session) && !session.sharing && this.state==='connected') this.#write(session,null)
                },delay)
                else this.#write(session,null)
            }
        } else return
        this.changed()
    }
    send(pose) {
        const session=this.#session
        if (!session?.sharing || this.state!=='connected') return
        if (pose!==null && (!(pose instanceof Int16Array) || pose.length!==channelCount || pose.includes(-32768)))
            throw TypeError('Invalid motion sample.')
        this.#write(session,pose)
    }
    #write(session,pose) {
        const now=performance.now(),{channel}=session
        const pausing=pose===null && (!session.sharing || session.last!==null)
        if (now-session.tickTime>=freshness || channel.readyState!=='open' || channel.bufferedAmount>packetSize
            || now<session.next && !pausing || !allow(session.sent,now,sendRate)) return
        if (session.sequence===0xffffffff) return this.#finish('failed','Connection expired. Exchange new codes.')
        try {
            channel.send(encode(++session.sequence,session.tick,pose))
            session.next=Math.max(session.next??now,now-interval/2)+interval
            session.last=pose===null?null:now
        } catch {
            this.#finish('failed','Could not send motion. Exchange new codes.')
        }
    }
    #receive(session,data) {
        if (!this.#active(session)) return
        const now=performance.now()
        const frame=allow(session.received,now,90) && decode(data,session.role)
        if (!frame) return this.#finish('failed','Unexpected or excessive motion data.')
        if (session.role==='guest') {
            if (frame.tick<=session.tick) return
            session.tick=frame.tick
            if (this.state!=='interrupted') session.tickTime=now
            return
        }
        if (this.state!=='connected' || frame.sequence<=session.sequence) return
        const issued=session.issued.get(frame.tick)
        if (issued===undefined || now-issued>=freshness) return
        session.sequence=frame.sequence
        session.pose=frame.pose
        session.last=frame.pose?issued:null
    }
    read() {
        if (this.role!=='host' || this.quality!=='live') return null
        return this.#session.pose.slice()
    }
}
