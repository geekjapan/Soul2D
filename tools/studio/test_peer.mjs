import assert from 'node:assert/strict'
import test from 'node:test'
import {guestPanel} from './guest.js'
import {Peer} from './peer.js'
import {channelCount} from './remote_motion.js'

const sdp=['v=0','o=- 1 2 IN IP4 127.0.0.1','s=-','t=0 0',
    'm=application 9 UDP/DTLS/SCTP webrtc-datachannel','c=IN IP4 0.0.0.0',
    'a=ice-ufrag:abcd','a=ice-pwd:temporary-pairing-data',
    'a=fingerprint:sha-256 '+Array(32).fill('AA').join(':'),'a=sctp-port:5000',
    'a=candidate:1 1 udp 123 localhost.local 5001 typ host',''].join('\r\n')

function browser(t) {
    t.mock.timers.enable({apis:['Date','setTimeout'],now:1700000000000})
    t.mock.method(performance,'now',()=>Date.now())
    const connections=[]
    const previous=globalThis.RTCPeerConnection
    t.after(()=>{globalThis.RTCPeerConnection=previous})
    globalThis.RTCPeerConnection=class {
        connectionState='new'
        iceGatheringState='complete'
        constructor(config) {
            this.config=config
            connections.push(this)
        }
        createDataChannel(label,settings) {
            return this.channel={label,settings,readyState:'connecting',bufferedAmount:0,sent:[],
                send(data) {this.sent.push(data);this.forward?.(data)},
                close() {this.readyState='closed'}}
        }
        async createOffer() {return {type:'offer',sdp}}
        async createAnswer() {return {type:'answer',sdp}}
        async setLocalDescription(description) {this.localDescription=description}
        async setRemoteDescription(description) {this.remoteDescription=description}
        connection(state) {
            this.connectionState=state
            this.onconnectionstatechange()
        }
        open() {
            this.connection('connected')
            this.channel.readyState='open'
            this.channel.onopen()
        }
        close() {this.connectionState='closed'}
    }
    return connections
}

async function pair(t,forwardTicks=true) {
    const connections=browser(t)
    const host=new Peer(()=>{}),guest=new Peer(()=>{})
    await host.invite()
    await guest.join(host.code)
    await host.accept(guest.code)
    const [receiver,sender]=connections
    if (forwardTicks) receiver.channel.forward=data=>sender.channel.onmessage({data})
    for (const pc of connections) pc.open()
    return {host,guest,receiver,sender,deliver:data=>receiver.channel.onmessage({data})}
}

test('a single negotiated data channel connects only after private offer and answer exchange',async t=>{
    const connections=browser(t)
    const states=[]
    const host=new Peer(()=>states.push(host.state)),guest=new Peer(()=>{})
    assert.equal(host.state,'idle')
    assert.equal(host.role,null)
    assert.equal(connections.length,0)
    const settings={iceServers:[{urls:'turn:example.invalid',username:'my-name',credential:'my-password'}],
        iceTransportPolicy:'relay'}
    await host.invite(settings)
    assert.equal(host.role,'host')
    assert.equal(host.state,'inviting')
    assert.deepEqual(connections[0].config,settings)
    assert.doesNotMatch(host.code,/example.invalid|my-name|my-password/)
    const offer=JSON.parse(host.code)
    assert.match(offer.id,/^[0-9a-f]{32}$/)
    assert.equal(offer.expires,Date.now()+300000)
    await guest.join(host.code)
    assert.equal(guest.state,'replying')
    assert.equal(guest.role,'guest')
    assert.deepEqual(connections[1].config,{})
    const reply=guest.code
    const accepting=host.accept(reply)
    await assert.rejects(host.accept(reply))
    await accepting
    assert.equal(host.state,'connecting')
    for (const pc of connections) {
        assert.equal(pc.channel.label,'soul2d-motion-v1')
        assert.deepEqual(pc.channel.settings,{ordered:false,maxRetransmits:0,negotiated:true,id:0})
        assert.equal(pc.channel.binaryType,'arraybuffer')
        pc.channel.readyState='open'
        pc.channel.onopen()
        assert.equal(pc.channel.sent.length,0)
        pc.connection('connected')
        pc.channel.onopen()
    }
    for (const peer of [host,guest]) {
        assert.equal(peer.state,'connected')
        assert.equal(peer.code,'')
        assert.equal(peer.sharing,false)
    }
    assert.ok(states.includes('creating') && states.includes('inviting') && states.includes('connected'))
    assert.equal(connections[0].channel.sent.length,1)
    t.mock.timers.tick(100)
    assert.equal(connections[0].channel.sent.length,2)
    assert.equal(connections[1].channel.sent.length,0)
    t.mock.timers.tick(300000)
    assert.equal(host.state,'connected')
    assert.equal(guest.state,'connected')
    await assert.rejects(host.accept(reply))
})

test('a future invitation explains the clock mismatch without joining or extending the window',async t=>{
    const connections=browser(t)
    const guest=new Peer(()=>{})
    const start=Date.now()+135000
    const offer={v:1,id:'ab'.repeat(16),type:'offer',expires:start+300000,sdp}
    const code=JSON.stringify(offer)
    await assert.rejects(guest.join(code),/not valid yet.*clocks/i)
    assert.ok(!guest.message.includes(offer.id) && !guest.message.includes('ice-pwd'))
    assert.equal(guest.role,null)
    assert.equal(guest.code,'')
    for (const change of [{id:'X'},{sdp:sdp+'m=video 9 RTP/AVP 0\r\n'},{expires:String(offer.expires)}])
        await assert.rejects(guest.join(JSON.stringify({...offer,...change})),/invalid invitation/i)
    t.mock.timers.tick(134999)
    await assert.rejects(guest.join(code),/not valid yet/i)
    t.mock.timers.tick(1)
    assert.equal(connections.length,0)
    await guest.join(code)
    assert.equal(connections.length,1)
    assert.equal(JSON.parse(guest.code).expires,offer.expires)
    assert.equal(guest.sharing,false)
    t.mock.timers.tick(300000)
    assert.equal(guest.code,'')
    assert.equal(connections[0].connectionState,'closed')
    await assert.rejects(guest.join(code),/invitation expired/i)
    assert.equal(connections.length,1)
})

test('invalid, expired and media codes never reach WebRTC and a wrong reply leaves the invite open',async t=>{
    const connections=browser(t)
    const host=new Peer(()=>{}),guest=new Peer(()=>{})
    await host.invite()
    const code=host.code,offer=JSON.parse(code)
    for (const invalid of ['{',null,'null','[]',code+' '.repeat(32768),
        ...[{v:2},{type:'answer'},{id:'X'.repeat(32)},{id:'ab'},{extra:'field'},
            {expires:Date.now()},{expires:offer.expires+1},{expires:String(offer.expires)},
            {sdp:null},{sdp:'v=0'},{sdp:sdp+'m=audio 9 RTP/AVP 0\r\n'},
            {sdp:sdp+'m=video 9 RTP/AVP 0\r\n'},{sdp:sdp+sdp},{sdp:sdp+'\rm=video 9 RTP/AVP 0'}]
            .map(change=>JSON.stringify({...offer,...change}))]) {
        await assert.rejects(guest.join(invalid))
    }
    assert.equal(connections.length,1)
    await guest.join(code)
    const reply=JSON.parse(guest.code)
    for (const change of [{id:'0'.repeat(32)},{expires:offer.expires-1},{type:'offer'},
        {sdp:sdp+'m=audio 9 RTP/AVP 0\r\n'}]) {
        await assert.rejects(host.accept(JSON.stringify({...reply,...change})))
        assert.equal(host.state,'inviting')
        assert.equal(host.code,code)
        assert.equal(connections[0].remoteDescription,undefined)
    }
    await host.accept(guest.code)
    assert.equal(host.state,'connecting')
})

test('only explicit guest consent sends signed channels, and pause or silence releases motion',async t=>{
    const {guest,host,sender,receiver,deliver}=await pair(t)
    const pose=new Int16Array(channelCount)
    pose.set([-32767,32767,0,-42])
    pose[channelCount-1]=1984
    const {sent}=sender.channel
    assert.equal(host.quality,'waiting')
    guest.send(pose)
    host.share(true)
    host.send(pose)
    assert.equal(sent.length,0)
    assert.equal(receiver.channel.sent.length,1)
    assert.deepEqual([...new Uint8Array(receiver.channel.sent[0])],[1,2,0,0,0,1])
    guest.share(true)
    guest.send(pose)
    assert.equal(sent.length,1)
    assert.equal(sent[0].byteLength,10+2*channelCount)
    assert.deepEqual([...new Uint8Array(sent[0],0,14)],[1,0,0,0,0,1,0,0,0,1,128,1,127,255])
    deliver(sent[0])
    assert.equal(host.quality,'live')
    assert.deepEqual(host.read(),pose)
    host.read().fill(11)
    assert.deepEqual(host.read(),pose)
    t.mock.timers.tick(449)
    assert.deepEqual(host.read(),pose)
    deliver(sent[0])
    t.mock.timers.tick(1)
    assert.equal(host.quality,'stale')
    assert.equal(host.read(),null)
    guest.send(null)
    const tick=new DataView(receiver.channel.sent.at(-1)).getUint32(2)
    assert.ok(tick>1)
    assert.deepEqual([...new Uint8Array(sent[1])],[1,1,0,0,0,2,0,0,0,tick])
    deliver(sent[1])
    deliver(sent[0])
    assert.equal(host.quality,'paused')
    assert.equal(host.read(),null)
    t.mock.timers.tick(40)
    guest.send(pose)
    deliver(sent[2])
    deliver(sent[1])
    assert.deepEqual(host.read(),pose)
    guest.share(false)
    deliver(sent[3])
    assert.equal(host.read(),null)
    t.mock.timers.tick(100)
    guest.send(pose)
    assert.equal(sent.length,4)
})

test('render bursts and a blocked browser queue cannot build a backlog',async t=>{
    const {guest,sender}=await pair(t)
    const pose=new Int16Array(channelCount)
    const {channel}=sender
    guest.share(true)
    for (let i=0;i<1000;i++) {
        guest.send(pose)
        t.mock.timers.tick(1)
    }
    assert.equal(channel.sent.length,30)
    channel.bufferedAmount=channel.sent[0].byteLength*2
    guest.send(pose)
    assert.equal(channel.sent.length,30)
    channel.bufferedAmount=0
    for (let i=0;i<60;i++) {
        guest.send(pose)
        t.mock.timers.tick(i%3===0?34:33)
    }
    assert.ok(channel.sent.length>=87 && channel.sent.length<=90)
})

test('small variations around a 30 Hz render cadence do not drop alternate frames',async t=>{
    const {guest,sender}=await pair(t)
    const pose=new Int16Array(channelCount)
    guest.share(true)
    for (let i=0;i<60;i++) {
        const time=Math.round(i*1000/30)+(i%2===0?1:-1)
        t.mock.timers.tick(1700000000000+time-Date.now())
        guest.send(pose)
    }
    assert.ok(sender.channel.sent.length>=58 && sender.channel.sent.length<=60)
})

test('stopping at the send limit releases consent immediately and sends only a pause when capacity returns',async t=>{
    const {guest,host,sender,deliver}=await pair(t)
    const pose=new Int16Array(channelCount)
    for (const close of [false,true]) {
        guest.share(true)
        const {sent}=sender.channel
        const start=sent.length
        for (let i=0;i<990;i++) {
            guest.send(pose)
            t.mock.timers.tick(1)
        }
        assert.equal(sent.length,start+30)
        deliver(sent.at(-1))
        assert.equal(host.quality,'live')
        guest.share(false)
        assert.equal(guest.sharing,false)
        if (close) guest.close()
        guest.send(pose)
        t.mock.timers.tick(9)
        assert.equal(sent.length,start+30)
        t.mock.timers.tick(40)
        if (close) assert.equal(sent.length,start+30)
        else {
            assert.equal(sent.length,start+31)
            deliver(sent.at(-1))
            assert.equal(host.quality,'paused')
        }
        t.mock.timers.tick(1000)
    }
})

test('closing during gathering releases the pending call, and late callbacks cannot replace a new invite',async t=>{
    const connections=browser(t)
    const host=new Peer(()=>{})
    const pending=host.invite()
    const [old]=connections
    old.iceGatheringState='gathering'
    await new Promise(setImmediate)
    assert.equal(host.code,'')
    assert.equal(host.state,'creating')
    const late=old.onicegatheringstatechange
    host.close()
    host.close()
    assert.equal(host.state,'closed')
    assert.equal(host.role,null)
    assert.equal(old.connectionState,'closed')
    assert.equal(old.channel.readyState,'closed')
    await pending
    const fresh=host.invite()
    const current=connections[1]
    current.iceGatheringState='gathering'
    await new Promise(setImmediate)
    current.localDescription.sdp+='a=end-of-candidates\r\n'
    current.iceGatheringState='complete'
    current.onicegatheringstatechange()
    await fresh
    const code=host.code
    assert.match(JSON.parse(code).sdp,/end-of-candidates/)
    old.iceGatheringState='complete'
    late()
    old.open()
    old.channel.onmessage({data:'wrong'})
    old.channel.onclose()
    old.ontrack()
    assert.equal(host.code,code)
    assert.equal(host.state,'inviting')
})

test('invitation deadline covers gathering, waiting for a guest, and waiting for a connection',async t=>{
    const connections=browser(t)
    const gathering=new Peer(()=>{}),waiting=new Peer(()=>{}),host=new Peer(()=>{}),guest=new Peer(()=>{})
    const pending=gathering.invite()
    connections[0].iceGatheringState='gathering'
    await waiting.invite()
    await host.invite()
    const invite=host.code
    t.mock.timers.tick(299999)
    await guest.join(invite)
    guest.share(true)
    assert.equal(guest.sharing,false)
    await host.accept(guest.code)
    assert.equal(host.code,'')
    t.mock.timers.tick(1)
    await pending
    for (const peer of [gathering,waiting,host,guest]) {
        assert.equal(peer.state,'failed')
        assert.equal(peer.code,'')
        assert.equal(peer.role,null)
        assert.equal(peer.read(),null)
    }
    assert.ok(connections.every(pc=>pc.connectionState==='closed'))
    await assert.rejects(guest.join(invite))
})

test('a connection that never starts names what to check, and a working or lost one does not',async t=>{
    const connections=browser(t),check=/Local Network access and the connection settings/
    const codes=async()=>{
        connections.length=0
        const host=new Peer(()=>{}),guest=new Peer(()=>{})
        await host.invite()
        await guest.join(host.code)
        await host.accept(guest.code)
        return {host,guest}
    }
    let {host,guest}=await codes()
    t.mock.timers.tick(9999)
    assert.equal(host.message,'Connecting…')
    t.mock.timers.tick(1)
    assert.equal(host.state,'connecting')
    assert.match(host.message,/^Still connecting\. /)
    assert.match(host.message,check)
    connections[0].open()
    assert.equal(host.message,'Connected.')

    ;({host,guest}=await codes())
    t.mock.timers.tick(300000)
    assert.match(host.message,/^Could not connect\. /)
    assert.match(host.message,check)
    assert.equal(guest.message,'Invitation expired.')

    ;({host,guest}=await codes())
    for (const pc of connections) pc.connection('failed')
    for (const peer of [host,guest]) assert.match(peer.message,/^Could not connect\. /)

    ;({host,guest}=await codes())
    for (const pc of connections) pc.open()
    t.mock.timers.tick(10000)
    assert.equal(host.message,'Connected.')
    for (const pc of connections) pc.connection('failed')
    for (const peer of [host,guest]) assert.equal(peer.message,'Connection lost. Exchange new codes.')
})

test('a wall clock adjustment cannot extend a pending local deadline',async t=>{
    browser(t)
    const host=new Peer(()=>{})
    await host.invite()
    const now=Date.now()
    t.mock.method(Date,'now',()=>now)
    t.mock.timers.tick(300000)
    assert.equal(host.state,'failed')
    assert.equal(host.code,'')
})

test('a delayed reply cannot resurrect a revoked invite or disturb the replacement',async t=>{
    const connections=browser(t)
    const host=new Peer(()=>{}),guest=new Peer(()=>{})
    await host.invite()
    const first=host.code
    await guest.join(first)
    const deferred=Promise.withResolvers()
    connections[0].setRemoteDescription=()=>deferred.promise
    const pending=host.accept(guest.code)
    await host.invite()
    const second=host.code
    assert.notEqual(JSON.parse(first).id,JSON.parse(second).id)
    deferred.reject(Error('private network information'))
    await pending
    await assert.rejects(host.accept(guest.code))
    assert.equal(host.state,'inviting')
    assert.equal(host.code,second)
})

test('a short interruption clears the pose, honors stop sharing, and a long loss requires new consent',async t=>{
    const {guest,host,sender,receiver,deliver}=await pair(t)
    const pose=new Int16Array(channelCount).fill(42)
    guest.share(true)
    guest.send(pose)
    deliver(sender.channel.sent[0])
    assert.deepEqual(host.read(),pose)
    for (const pc of [receiver,sender]) pc.connection('disconnected')
    assert.equal(host.quality,'stale')
    assert.equal(host.read(),null)
    assert.equal(guest.state,'interrupted')
    guest.share(false)
    guest.share(true)
    t.mock.timers.tick(14999)
    for (const pc of [receiver,sender]) pc.connection('connected')
    assert.equal(host.state,'connected')
    assert.equal(guest.sharing,false)
    assert.equal(host.read(),null)
    guest.send(pose)
    assert.equal(sender.channel.sent.length,1)
    guest.share(true)
    t.mock.timers.tick(100)
    guest.send(pose)
    deliver(sender.channel.sent[1])
    t.mock.timers.tick(1)
    assert.deepEqual(host.read(),pose)
    for (const pc of [receiver,sender]) pc.connection('disconnected')
    t.mock.timers.tick(10000)
    sender.connection('disconnected')
    t.mock.timers.tick(5000)
    assert.equal(host.state,'failed')
    assert.equal(guest.state,'failed')
    assert.equal(guest.sharing,false)
    assert.equal(host.read(),null)
    await host.invite()
    await guest.join(host.code)
    assert.equal(guest.sharing,false)
})

test('a delayed first delivery has only the lifetime left on its host tick',async t=>{
    const {guest,host,sender,deliver}=await pair(t)
    const pose=new Int16Array(channelCount).fill(19)
    guest.share(true)
    guest.send(pose)
    t.mock.timers.tick(449)
    deliver(sender.channel.sent[0])
    assert.deepEqual(host.read(),pose)
    t.mock.timers.tick(1)
    assert.equal(host.quality,'stale')
    assert.equal(host.read(),null)
})

test('the guest waits for a tick and ignores reordered or duplicated ticks without refreshing their lifetime',async t=>{
    const {guest,host,sender,receiver,deliver}=await pair(t,false)
    const pose=new Int16Array(channelCount).fill(32)
    const sendTick=data=>sender.channel.onmessage({data})
    guest.share(true)
    guest.send(pose)
    guest.share(false)
    assert.equal(sender.channel.sent.length,0)
    t.mock.timers.tick(100)
    const [first,second]=receiver.channel.sent
    sendTick(second)
    sendTick(first)
    assert.equal(sender.channel.sent.length,0)
    guest.share(true)
    guest.send(pose)
    const frame=sender.channel.sent[0]
    assert.equal(new DataView(frame).getUint32(6),2)
    t.mock.timers.tick(449)
    sendTick(second)
    t.mock.timers.tick(1)
    guest.send(pose)
    assert.equal(sender.channel.sent.length,1)
    deliver(frame)
    assert.equal(host.read(),null)
    sendTick(receiver.channel.sent.at(-1))
    guest.send(pose)
    deliver(sender.channel.sent.at(-1))
    assert.deepEqual(host.read(),pose)
})

test('a blocked tick queue cannot extend pose freshness and closing stops further ticks',async t=>{
    const {guest,host,sender,receiver,deliver}=await pair(t)
    const pose=new Int16Array(channelCount).fill(21)
    guest.share(true)
    guest.send(pose)
    receiver.channel.bufferedAmount=12
    t.mock.timers.tick(4000)
    assert.equal(receiver.channel.sent.length,1)
    deliver(sender.channel.sent[0])
    assert.equal(host.read(),null)
    receiver.channel.bufferedAmount=0
    t.mock.timers.tick(100)
    guest.send(pose)
    deliver(sender.channel.sent.at(-1))
    assert.deepEqual(host.read(),pose)
    const count=receiver.channel.sent.length
    host.close()
    t.mock.timers.tick(500)
    assert.equal(receiver.channel.sent.length,count)
    assert.equal(host.read(),null)
})

test('an unseen movement cannot cross an interruption even if the guest pauses while disconnected',async t=>{
    const {guest,host,sender,receiver,deliver}=await pair(t)
    const pose=new Int16Array(channelCount).fill(31)
    for (const outage of [4000,50]) {
        guest.share(true)
        guest.send(pose)
        const delayed=sender.channel.sent.at(-1)
        const count=receiver.channel.sent.length
        for (const pc of [receiver,sender]) pc.connection('disconnected')
        guest.share(false)
        t.mock.timers.tick(outage)
        assert.equal(receiver.channel.sent.length,count)
        for (const pc of [sender,receiver]) pc.connection('connected')
        assert.equal(receiver.channel.sent.length,count+1)
        assert.equal(new DataView(receiver.channel.sent.at(-1)).getUint32(2),count+1)
        deliver(delayed)
        assert.equal(host.read(),null)
        guest.share(true)
        pose[0]++
        guest.send(pose)
        deliver(sender.channel.sent.at(-1))
        assert.deepEqual(host.read(),pose)
        t.mock.timers.tick(50)
    }
})

test('native connection errors do not expose credentials or invalidate an otherwise usable invite',async t=>{
    const connections=browser(t)
    const host=new Peer(()=>{}),guest=new Peer(()=>{})
    const settings={iceServers:[{urls:'turn:example.invalid',credential:'secret'}]}
    const fail=()=>{throw Error('secret at turn:example.invalid')}
    const safe=error=>!/secret|example\.invalid/.test(error.message)
    await host.invite()
    const invite=host.code
    await guest.join(invite)
    const [pc]=connections
    pc.setRemoteDescription=fail
    await assert.rejects(host.accept(guest.code),safe)
    assert.ok(safe(host))
    assert.equal(host.code,invite)
    assert.equal(host.state,'inviting')
    delete pc.setRemoteDescription
    await host.accept(guest.code)
    globalThis.RTCPeerConnection=class {constructor(){fail()}}
    await assert.rejects(host.invite(settings),safe)
    assert.ok(safe(host))
    assert.equal(host.state,'failed')
    assert.equal(host.code,'')
})

test('malformed samples cannot leave the guest',async t=>{
    const {guest,sender}=await pair(t)
    guest.share(true)
    for (const invalid of [[],new Int16Array(2),new Int16Array(channelCount).fill(-32768)])
        assert.throws(()=>guest.send(invalid),TypeError)
    assert.equal(sender.channel.sent.length,0)
})

test('unexpected channels, media, wrong-way traffic and malformed messages close the connection',async t=>{
    const connections=browser(t)
    const host=new Peer(()=>{}),guest=new Peer(()=>{})
    const valid=new ArrayBuffer(10+2*channelCount)
    new Uint8Array(valid).set([1,0,0,0,0,1,0,0,0,1])
    function malformed(offset,value) {
        const data=valid.slice()
        new Uint8Array(data)[offset]=value
        return data
    }
    for (const input of ['text',null,valid.slice(1),valid.slice(0,6),new ArrayBuffer(32768),
        malformed(0,2),malformed(1,2),malformed(1,1),malformed(5,0),malformed(9,0),malformed(10,128),
        'track','channel','reverse']) {
        await host.invite()
        await guest.join(host.code)
        await host.accept(guest.code)
        const [receiver,sender]=connections.slice(-2)
        receiver.open()
        sender.open()
        if (input==='track') receiver.ontrack()
        else if (input==='channel') receiver.ondatachannel()
        else if (input==='reverse') sender.channel.onmessage({data:valid})
        else receiver.channel.onmessage({data:input})
        const peer=input==='reverse'?guest:host
        assert.equal(peer.state,'failed')
        assert.equal(peer.role,null)
        assert.equal(peer.read(),null)
    }
})

test('even repeated old messages count toward the rolling receive limit',async t=>{
    const {guest,host,sender,deliver}=await pair(t)
    guest.share(true)
    guest.send(null)
    for (let i=0;i<90;i++) deliver(sender.channel.sent[0])
    assert.equal(host.state,'connected')
    t.mock.timers.tick(999)
    deliver(sender.channel.sent[0])
    assert.equal(host.state,'failed')
})

test('only six-byte host ticks are accepted, with limits even before sharing',async t=>{
    const connections=browser(t)
    const host=new Peer(()=>{}),guest=new Peer(()=>{})
    for (const input of [[1,2,0,0,0,0],[1,2,0,0,0,1,0],[2,2,0,0,0,1],[1,3,0,0,0,1],'reverse','flood']) {
        await host.invite()
        await guest.join(host.code)
        await host.accept(guest.code)
        const [receiver,sender]=connections.slice(-2)
        sender.open()
        receiver.open()
        const tick=receiver.channel.sent[0]
        if (input==='reverse') receiver.channel.onmessage({data:tick})
        else if (input==='flood') {
            for (let i=0;i<90;i++) sender.channel.onmessage({data:tick})
            assert.equal(guest.state,'connected')
            sender.channel.onmessage({data:tick})
        } else sender.channel.onmessage({data:new Uint8Array(input).buffer})
        assert.equal((input==='reverse'?host:guest).state,'failed')
        assert.equal(sender.channel.sent.length,0)
    }
})

function panel(t,performers,preset) {
    const elements=new Map()
    globalThis.document={getElementById(id) {
        if (!elements.has(id)) elements.set(id,{value:'',textContent:'',dataset:{},classList:{toggle() {}}})
        return elements.get(id)
    }}
    t.after(()=>{delete globalThis.document})
    const slots=Array.from({length:performers},()=>({source:'idle',capture:'off',
        device:{summary:()=>({state:slots[0].capture}),stop() {}}}))
    const guest=guestPanel(slots,(slot,source)=>{slot.source=source},preset)
    return {guest,slots,element:id=>elements.get(id)}
}

test('an agent lends its own avatar only, while a person may share a camera by hand',async t=>{
    const connections=browser(t),host=new Peer(()=>{}),{guest,slots:[slot],element}=panel(t,1)
    assert.throws(()=>guest.share(),{code:'not_ready'})
    await assert.rejects(guest.invite(),{code:'not_ready'})
    await host.invite()
    await host.accept(await guest.join(host.code))
    await assert.rejects(guest.join(host.code),{code:'already_active'})
    for (const pc of connections) pc.open()
    guest.share()
    guest.send(slot,null)
    assert.ok(guest.summary().sharing)
    slot.capture='starting'
    guest.send(slot,null)
    assert.ok(!guest.summary().sharing)
    slot.capture='off'
    for (const source of ['external','pad','device']) {
        slot.source='idle'
        guest.share()
        slot.source=source
        guest.send(slot,null)
        assert.ok(!guest.summary().sharing,'The '+source+' of a person is shared')
    }
    element('share').onclick()
    guest.send(slot,null)
    assert.ok(guest.summary().sharing)
})

test('a Studio with one performer has nobody to accept, and does not join instead',async t=>{
    browser(t)
    const host=new Peer(()=>{}),{guest}=panel(t,1)
    await host.invite()
    await assert.rejects(guest.accept(host.code),{code:'not_ready',message:/two performers/})
    assert.deepEqual([guest.summary().state,guest.summary().role],['idle',null])
})

test('a link an agent began is given up until it is connected, and never one that a person began',async t=>{
    const connections=browser(t),{guest,element}=panel(t,2),other=new Peer(()=>{})
    await guest.invite()
    guest.abandon()
    assert.equal(guest.summary().role,null)
    const opening=guest.invite()
    guest.abandon()
    await assert.rejects(opening,{code:'cancelled'})
    element('invite').onclick()
    for (let i=0;i<20;i++) await Promise.resolve()
    guest.abandon()
    assert.equal(guest.summary().state,'inviting')
    guest.close()
    connections.length=0
    await other.join(await guest.invite())
    const accepted=guest.accept(other.code)
    for (let i=0;i<20;i++) await Promise.resolve()
    connections[0].open()
    await accepted
    guest.abandon()
    assert.equal(guest.summary().state,'connected')
})

test('accepting a reply waits for the connection, and fails if a person closes it first',async t=>{
    const connections=browser(t),{guest,slots}=panel(t,2)
    for (const close of [false,true]) {
        connections.length=0
        const other=new Peer(()=>{})
        await other.join(await guest.invite())
        let state='waiting'
        const accepted=guest.accept(other.code).then(()=>state='done',error=>state=error.code)
        for (let i=0;i<20;i++) await Promise.resolve()
        assert.equal(state,'waiting')
        if (close) guest.close()
        else connections[0].open()
        await accepted
        assert.deepEqual([state,slots[1].source],close?['cancelled','idle']:['done','remote'])
        guest.close()
    }
})

test('the relay from the launch is used until a person enters another one',async t=>{
    const preset={url:'turn:relay.invalid:3478',user:'u',password:'p',relay:true}
    const connections=browser(t),{guest,element}=panel(t,2,preset)
    await guest.invite()
    assert.deepEqual(connections[0].config,{iceServers:[{urls:preset.url,username:'u',credential:'p'}],
        iceTransportPolicy:'relay'})
    guest.close()
    element('iceServer').value='stun:mine.invalid:3478'
    await guest.invite()
    assert.deepEqual(connections[1].config,{iceServers:[{urls:'stun:mine.invalid:3478'}],
        iceTransportPolicy:'all'})
})
