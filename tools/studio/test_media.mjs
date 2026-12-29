import assert from 'node:assert/strict'
import test from 'node:test'

const stage={height:540,width:960,getContext:()=>({})}
globalThis.location={hash:'#desk=test'}
globalThis.document={getElementById:()=>stage,createElement:()=>stage}
globalThis.MediaStream=class {
    constructor(tracks) {this.tracks=tracks}
    getTracks() {return this.tracks}
    getAudioTracks() {return this.tracks}
}
globalThis.MediaStreamTrackProcessor=class {
    readable=new ReadableStream()
}
globalThis.AudioEncoder=class {
    constructor(callbacks) {Object.assign(this,callbacks)}
    configure() {this.state='configured'}
    async flush() {}
    close() {this.state='closed'}
}
const support=Promise.withResolvers(),probes=[]
globalThis.VideoEncoder=class {
    static isConfigSupported(config) {probes.push(config);return support.promise}
    encodeQueueSize=0
    constructor({error,output}) {
        Object.assign(this,{error,output})
        videos.push(this)
    }
    configure(config) {this.state='configured';this.config=config}
    encode(frame,{keyFrame}) {
        submissions.push([frame.timestamp,keyFrame])
        this.output({timestamp:frame.timestamp,type:keyFrame?'key':'delta',byteLength:2,copyTo:a=>a.fill(33)})
    }
    async flush() {}
    close() {this.state='closed'}
}
const videos=[],submissions=[]
let fail=false
globalThis.VideoFrame=class {
    constructor(stage,{timestamp}) {
        if (fail) throw Error('Lost canvas')
        this.timestamp=timestamp
    }
    close() {}
}
const {Recorder}=await import('./media.js')
const {Broadcast}=await import('./live.js')

function fixture(mixer={inputs:0},response=()=>({})) {
    videos.length=submissions.length=0
    const requests=[],states=[]
    globalThis.fetch=async (path,{body,signal})=>{
        const req=JSON.parse(body instanceof Blob?(await body.text()).split('\n')[0]:body)
        requests.push([path,req,body])
        const result=await response(path,signal)
        return {ok:true,json:async()=>({after:2,id:requests.length,frames:1,directory:'folder',bytes:42,...result})}
    }
    return {requests,states,recorder:new Recorder(mixer,s=>states.push(s))}
}

const tick=()=>new Promise(resolve=>setImmediate(resolve))

test('exporting an Iki copy blocks a second click and leaves INX and WebM available afterwards',async ()=>{
    const {recorder,requests,states}=fixture(undefined,()=>({files:['take.iki'],count:1}))
    const copy=recorder.export({iki:true})
    await recorder.export()
    await copy
    assert.deepEqual(recorder.result.files,['take.iki'])
    assert.deepEqual(states,['exporting','saved'])
    assert.equal(recorder.state,'idle')
    await recorder.export()
    await recorder.export({minutes:5})
    assert.deepEqual(requests.map(([url,body])=>[url,body]),[
        ['/record/iki',{}],['/record/export',{}],['/record/clips',{minutes:5}],
    ])
})

test('starting a recording on air uses one high quality encode and keeps the live stream running',async t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder,requests}=fixture()
    const live=new Broadcast({inputs:0},()=>{})
    live.start({server:'rtmps://studio.invalid/live',key:'test',bitrate:800})
    await tick()
    live.frame(3)
    now+=40
    await recorder.start()
    recorder.frame(4)
    live.frame(4)
    const take=recorder.recorder
    const first=take.pending.map(p=>[p.key,p.ms])
    now+=40
    recorder.frame(5)
    now+=40
    live.frame(5)
    const work=submissions.map(([,key])=>key)
    await recorder.stop()
    const connected=videos[0].state
    now+=40
    live.frame(6)
    await live.stop()
    assert.equal(videos.length,1)
    assert.equal(videos[0].config.bitrate,3500000)
    assert.deepEqual(work,[true,true,false])
    assert.deepEqual(first,[[true,0]])
    assert.equal(connected,'configured')
    assert.equal(live.session,null)
    assert.equal(videos[0].state,'closed')
    assert.equal(requests[0][1].bitrate,800)
    assert.deepEqual(requests.find(([path])=>path==='/record/chunk')[1].frames,[[0,4],[40,5]])
    assert.equal(requests.at(-2)[0],'/record/finish')
})

test('a late VP9 check preserves the recording clock and codec across live joins and retries',async t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    t.mock.timers.enable({apis:['setTimeout']})
    Object.assign(stage,{width:1920,height:1080})
    t.after(()=>Object.assign(stage,{width:960,height:540}))
    const mixer={inputs:0}
    let liveChunks=0
    const {recorder,requests,states}=fixture(mixer,path=>{
        if (path==='/live/chunk') return {state:++liveChunks===1?'lost':'live'}
    })
    await recorder.start()
    recorder.frame(3)
    assert.equal(videos[0].config.codec,'vp8')
    support.resolve({supported:true})
    const live=new Broadcast(mixer,()=>{})
    now+=40
    live.start({server:'rtmps://studio.invalid/live',key:'test',bitrate:3200})
    await tick()
    const old=live.encoder
    recorder.frame(4)
    now+=310
    recorder.frame(5)
    await tick()
    assert.equal(old.state,'inactive')
    assert.equal(videos[0].state,'configured')
    now+=1000
    t.mock.timers.tick(1000)
    await tick()
    old.onerror()
    recorder.frame(6)
    assert.deepEqual(live.encoder.pending.map(p=>[p.ms,p.key]),[[0,true]])
    assert.ok(requests.some(([path])=>path==='/live/retry'))
    now+=310
    recorder.frame(7)
    await tick()
    await live.stop()
    assert.equal(videos[0].state,'configured')
    await recorder.stop()
    assert.equal(states.at(-1),'saved')
    assert.equal(videos.length,1)
    assert.equal(videos[0].state,'closed')
    assert.deepEqual(requests.filter(([p])=>p==='/record/chunk').flatMap(([,r])=>r.frames),
        [[0,3],[40,4],[350,5],[1350,6],[1660,7]])

    const firstChunks=requests.filter(([path,req])=>path.endsWith('/chunk') && req.index===0)
    assert.deepEqual(firstChunks.map(([path])=>path).sort(),['/live/chunk','/live/chunk','/record/chunk'])
    for (const [,,body] of firstChunks) {
        const bytes=Buffer.from(await body.arrayBuffer())
        assert.ok(bytes.includes('V_VP8'))
        assert.ok(!bytes.includes('V_VP9'))
    }

    await recorder.start()
    recorder.frame(8)
    await recorder.stop()
    const vp9={codec:'vp09.00.41.08',framerate:30,latencyMode:'realtime',alpha:'discard'}
    assert.deepEqual(probes,[{...vp9,width:1920,height:1080,bitrate:8000000},
        {...vp9,width:960,height:540,bitrate:3500000}])
    assert.deepEqual(videos[1].config,probes[0])
    const [,,body]=requests.findLast(([path])=>path==='/record/chunk')
    const bytes=Buffer.from(await body.arrayBuffer())
    assert.ok(bytes.includes('V_VP9'))
    assert.ok(bytes.includes(Buffer.from([0x63,0xa2,0x89,1,1,0,2,1,41,3,1,8])))
    assert.ok(!bytes.includes('V_VP8'))
})

test('a recording microphone failure releases its own clone while live audio and video continue',async t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const tracks=[]
    const mixer={inputs:1,track:()=>({clone(){
        const track={getSettings:()=>({channelCount:2}),stop(){this.stopped=true}}
        tracks.push(track)
        return track
    }})}
    const {recorder,states}=fixture(mixer)
    const live=new Broadcast(mixer,()=>{})
    live.start({server:'rtmps://studio.invalid/live',key:'test',bitrate:3200})
    await tick()
    live.frame(3)
    now+=80
    await recorder.start()
    recorder.frame(4)
    const take=recorder.recorder
    const audio={timestamp:now*1000,type:'key',byteLength:2,copyTo:a=>a.fill(99)}
    take.audio.output(audio)
    live.encoder.audio.output(audio)
    assert.equal(take.latest[2],0)
    assert.equal(live.encoder.latest[2],80)
    let flushes=0
    videos[0].flush=async()=>{flushes++}
    take.audio.error(Error('Audio failure'))
    await recorder.finished
    assert.equal(states.at(-1),'failed')
    assert.equal(take.audio.state,'closed')
    assert.equal(live.encoder.audio.state,'configured')
    assert.deepEqual(tracks.map(track=>!!track.stopped),[false,true])
    now+=40
    live.frame(5)
    assert.equal(live.encoder.latest[1],120)
    await live.stop()
    assert.equal(videos[0].state,'closed')
    assert.ok(tracks.every(track=>track.stopped))
    assert.equal(flushes,0)
})

test('failed mic setup does not displace the next live frame or request a key',async t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    t.mock.method(AudioEncoder.prototype,'configure',()=>{throw Error('No Opus')})
    const mixer={inputs:1,track:()=>({clone:()=>({getSettings:()=>({}),stop(){}})})}
    const {recorder,states}=fixture(mixer)
    const live=new Broadcast({inputs:0},()=>{})
    live.start({server:'rtmps://studio.invalid/live',key:'test',bitrate:3200})
    await tick()
    live.frame(3)
    now+=10
    await recorder.start()
    recorder.frame(4)
    await recorder.finished
    live.frame(4)
    now+=24
    live.frame(5)
    await live.stop()
    assert.equal(states.at(-1),'failed')
    assert.deepEqual(submissions,[[4000000,true],[4034000,false]])
})

test('saving retains queued capture times and covers a long pause without displacing live frames',async t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const {recorder}=fixture()
    await recorder.start()
    const live=new Broadcast({inputs:0},()=>{})
    live.start({server:'rtmps://studio.invalid/live',key:'test',bitrate:3200})
    await tick()
    recorder.frame(3)
    live.frame(3)
    const video=videos[0]
    video.encodeQueueSize=2
    now+=40
    recorder.frame(4)
    live.frame(4)
    now+=320
    const take=recorder.recorder
    await recorder.stop()
    video.encodeQueueSize=0
    now+=34
    live.frame(5)
    await live.stop()
    assert.equal(take.latest[1],360)
    assert.deepEqual(submissions.map(([us])=>us),[4000000,4040000,4360000,4394000])
})

test('a delayed first upload preserves every encoded byte and pose through Stop with only six requests',async t=>{
    let now=4000
    t.mock.method(performance,'now',()=>now)
    const gate=Promise.withResolvers()
    const {recorder,requests,states}=fixture(undefined,path=>path==='/record/chunk'?gate.promise:undefined)
    await recorder.start()
    const packets=[]
    const encoded=recorder.recorder.ondataavailable
    recorder.recorder.ondataavailable=e=>{packets.push(e.data); encoded(e)}
    const poses=[]
    for (let seq=3;seq<=12;seq++) {
        recorder.frame(seq)
        poses.push([now-4000,seq])
        now+=500
        await tick()
    }
    const saving=recorder.stop()
    await tick()
    assert.ok(packets.length>6)
    assert.equal(recorder.pending,6)
    assert.equal(requests.filter(([path])=>path==='/record/chunk').length,1)
    assert.equal(states.at(-1),'stopping')
    const queued=recorder.queued
    gate.resolve()
    await saving
    const chunks=requests.filter(([path])=>path==='/record/chunk')
    assert.equal(states.at(-1),'saved')
    assert.deepEqual(chunks.map(([,r])=>r.index),[0,1,2,3,4,5])
    assert.deepEqual(chunks.flatMap(([,r])=>r.frames),poses)
    assert.equal(chunks.reduce((sum,[,,body])=>sum+body.size,0),queued)
    const payloads=await Promise.all(chunks.map(async ([,,body])=>{
        const bytes=Buffer.from(await body.arrayBuffer())
        return bytes.subarray(bytes.indexOf(10)+1)
    }))
    assert.deepEqual(Buffer.concat(payloads),Buffer.from(await new Blob(packets).arrayBuffer()))
    assert.equal(requests.at(-1)[1].chunks,6)
    assert.equal(recorder.queued,0)
    assert.equal(recorder.pending,0)
})

test('a persistent backlog cannot bypass the byte, pose or packet bounds, or poison a new take',async()=>{
    for (const limit of ['bytes','poses','packets']) {
        const gate=Promise.withResolvers()
        const {recorder,requests,states}=fixture(undefined,path=>path==='/record/chunk'?gate.promise:undefined)
        await recorder.start()
        recorder.frame(3)
        for (let i=0;i<6;i++) recorder.upload(new Blob(['x']))
        await tick()
        assert.equal(recorder.pending,6)
        if (limit==='poses') recorder.frames=Array.from({length:240},(_,i)=>[i+1,i+4])
        if (limit==='packets') for (let i=0;i<5;i++) recorder.upload(new Blob(['y']))
        assert.equal(recorder.failure,null)
        recorder.upload(new Blob([limit==='bytes'?new Uint8Array(16*1024*1024):'z']))
        assert.match(recorder.failure.message,/storage is too slow/)
        assert.ok(recorder.queued<=16*1024*1024)
        gate.resolve()
        await recorder.finished
        assert.equal(states.at(-1),'failed')
        assert.deepEqual(requests.map(([path])=>path),['/record/start','/record/chunk','/record/abort'])
        assert.deepEqual([recorder.pending,recorder.queued,recorder.queuedFrames],[0,0,0])
        await recorder.start()
        recorder.frame(4)
        await recorder.stop()
        assert.equal(states.at(-1),'saved')
        assert.deepEqual(requests.at(-2)[1].frames,[[0,4]])
    }
})

test('a lost recording response retries the identical upload once, never an explicit storage error',async()=>{
    for (const reason of ['timeout','disconnect','repeated timeout','rejected']) {
        let attempts=0
        const {recorder,requests,states}=fixture(undefined,path=>{
            if (path!=='/record/chunk') return
            attempts++
            if (reason==='rejected') throw Error('Recording write failed')
            if (attempts===1 && reason==='disconnect') throw TypeError('Failed to fetch')
            if (attempts===1 || reason==='repeated timeout') throw new DOMException('Lost response','TimeoutError')
        })
        await recorder.start()
        recorder.frame(3)
        await recorder.stop()
        assert.equal(attempts,reason==='rejected'?1:2)
        if (attempts===2) assert.equal(requests[1][2],requests[2][2])
        const saved=reason==='timeout' || reason==='disconnect'
        assert.equal(states.at(-1),saved?'saved':'failed')
        assert.equal(requests.at(-1)[0],saved?'/record/finish':'/record/abort')
        if (saved) assert.equal(requests.at(-1)[1].chunks,1)
    }
})

test('only the final save waits beyond the usual request timeout for slow storage',async t=>{
    t.mock.timers.enable({apis:['setTimeout']})
    const timeout=t.mock.method(AbortSignal,'timeout',ms=>{
        const controller=new AbortController()
        setTimeout(()=>controller.abort(),ms)
        return controller.signal
    })
    const {recorder,states,requests}=fixture(undefined,(path,signal)=>{
        if (path==='/record/finish') return new Promise((resolve,reject)=>{
            signal.addEventListener('abort',()=>reject(signal.reason))
            setTimeout(resolve,22500)
        })
    })
    await recorder.start()
    recorder.frame(3)
    const saving=recorder.stop()
    await tick()
    t.mock.timers.tick(20000)
    await tick()
    assert.equal(states.at(-1),'stopping')
    t.mock.timers.tick(2500)
    await saving
    assert.equal(states.at(-1),'saved')
    assert.deepEqual(requests.map(([path])=>path),['/record/start','/record/chunk','/record/finish'])
    assert.deepEqual(timeout.mock.calls.map(call=>call.arguments[0]),[20000,2000,60000])
})

test('a storage error fails the take immediately without retrying the final write',async()=>{
    const {recorder,states,requests}=fixture(undefined,path=>{
        if (path==='/record/finish') throw Error('Cannot finalize recording')
    })
    await recorder.start()
    recorder.frame(3)
    await recorder.stop()
    assert.equal(states.at(-1),'failed')
    assert.deepEqual(requests.map(([path])=>path),['/record/start','/record/chunk','/record/finish','/record/abort'])
    assert.equal(requests.at(-1)[1].id,requests.at(-2)[1].id)
})

test('failed first frame closes encoders and late callbacks cannot abort the next take',async()=>{
    const {recorder,requests,states}=fixture()
    await recorder.start()
    const old=recorder.recorder
    fail=true
    recorder.frame(3)
    await recorder.finished
    assert.equal(old.video.state,'closed')
    assert.equal(states.at(-1),'failed')
    fail=false
    await recorder.start()
    recorder.frame(2)
    assert.equal(recorder.state,'starting')
    recorder.frame(4)
    assert.equal(recorder.state,'recording')
    old.video.error(Error('Late error'))
    old.onstop()
    assert.equal(recorder.state,'recording')
    await recorder.stop()
    assert.equal(states.at(-1),'saved')
    assert.deepEqual(requests.map(([p])=>p),['/record/start','/record/abort','/record/start','/record/chunk','/record/finish'])
    assert.deepEqual(requests[3][1].frames,[[0,4]])
})

test('a configure failure closes the partial encoder and a fresh take can still start',async t=>{
    const {recorder,states}=fixture()
    t.mock.method(VideoEncoder.prototype,'configure',()=>{throw Error('No codec')},{times:1})
    await recorder.start()
    recorder.frame(3)
    await recorder.finished
    assert.equal(states.at(-1),'failed')
    assert.equal(videos[0].state,'closed')
    await recorder.start()
    recorder.frame(4)
    videos[0].error(Error('Late failure'))
    await recorder.stop()
    assert.equal(states.at(-1),'saved')
    assert.equal(videos[1].state,'closed')
})

test('closing while waiting for a frame cancels exactly once',async()=>{
    const {recorder,requests}=fixture()
    const opening=recorder.start()
    await Promise.all([opening,recorder.stop(),recorder.stop()])
    recorder.frame(4)
    assert.deepEqual(requests.map(([p])=>p),['/record/start','/record/abort'])
    assert.equal(recorder.state,'idle')
})

test('a silent standby mixer cannot add a microphone after broadcast starts',async()=>{
    const {requests}=fixture()
    const states=[]
    const mixer={inputs:0,track:()=>({clone(){throw Error('Microphone not enabled')}})}
    const live=new Broadcast(mixer,state=>states.push(state))
    live.start({server:'rtmps://studio.invalid/live',key:'test',bitrate:2000})
    mixer.inputs=1
    await tick()
    assert.equal(requests[0][1].audio,false)
    assert.equal(requests[0][1].rateControl,'capped')
    assert.equal(live.encoder.pending.length,0)
    live.frame()
    assert.equal(live.encoder.pending.length,1)
    live.encoder.video.flush=()=>{throw Error('Live stop must not wait for queued frames')}
    await live.stop()
    assert.deepEqual(states,['connecting','stopping','idle'])
    assert.deepEqual(requests.map(([p])=>p),['/live/start','/live/stop'])
})

test('cancelling a new live connection still closes its server session',async()=>{
    const {requests}=fixture()
    const live=new Broadcast({inputs:0},()=>{})
    live.start({server:'rtmps://studio.invalid/live',key:'test',bitrate:2000,rateControl:'average'})
    await live.stop()
    assert.equal(live.session,null)
    assert.equal(requests[0][1].rateControl,'average')
    assert.equal(requests[0][1].bitrate,2000)
    assert.deepEqual(requests.map(([p])=>p),['/live/start','/live/stop'])
})

async function broadcast(t) {
    let now=4000,reply
    t.mock.method(performance,'now',()=>now)
    t.mock.timers.enable({apis:['setTimeout']})
    const mixer={inputs:0},updates=[]
    const {requests}=fixture(mixer,path=>path==='/live/chunk'?reply:{})
    const live=new Broadcast(mixer,(state,message)=>updates.push({state,message}))
    live.start({server:'rtmps://studio.invalid/live',key:'private-test-key',bitrate:3200})
    t.after(()=>live.stop())
    await tick()
    async function chunk(result) {
        reply=result
        now+=310
        live.frame(now)
        await tick()
        return updates.at(-1)
    }
    return {live,chunk,updates,requests}
}

test('broadcast backlog advice preserves the current status and clears on recovery',async t=>{
    const {chunk,updates}=await broadcast(t)
    for (const [state,normal] of [
        ['connecting',updates[0].message],
        ['live','Live · Video only · 3200 kb/s · 1.0 MiB'],
        ['stalled','No sender progress · 0 kb/s'],
    ]) {
        const result={state,kbps:3200,bytes:1048576}
        const warning=await chunk({...result,backlog:true})
        assert.equal(warning.state,state)
        assert.ok(warning.message.includes(normal))
        assert.match(warning.message,/behind.*model size.*connection/i)
        assert.deepEqual(await chunk(result),{state,message:normal})
    }
    assert.doesNotMatch(JSON.stringify(updates),/private-test-key|studio\.invalid/)
})

test('a sender backlog limits excess renders until a quiet interval, stop or a new session',async t=>{
    const {live,chunk}=await broadcast(t)
    const ok={state:'live',kbps:3200,bytes:2048}
    const delayed={...ok,backlog:true}
    const rates=()=>[15,30,60].map(fps=>live.renderRate(fps))
    assert.deepEqual(rates(),[15,30,60])
    await chunk(delayed)
    assert.deepEqual(rates(),[15,30,30])
    for (let i=0;i<10;i++) await chunk(ok)
    await chunk(delayed)
    for (let i=0;i<22;i++) await chunk(ok)
    assert.deepEqual(rates(),[15,30,30])
    await chunk(ok)
    assert.deepEqual(rates(),[15,30,60])
    await chunk(delayed)
    assert.equal(live.renderRate(60),30)
    const stopped=live.stop()
    assert.equal(live.renderRate(60),60)
    await stopped
    live.start({server:'rtmps://studio.invalid/live',key:'test',bitrate:3200})
    await tick()
    assert.equal(live.renderRate(60),60)
})

test('a deeper sender queue slows a 30 fps desk and recovers in steps',async t=>{
    const {live,chunk}=await broadcast(t)
    const ok={state:'live',kbps:3200,bytes:2048}
    const warn={...ok,backlog:true,pending:5}
    const deep={...warn,pending:6}
    const rates=()=>[15,30,60].map(fps=>live.renderRate(fps))
    await chunk(warn)
    assert.deepEqual(rates(),[15,30,30])
    await chunk(deep)
    assert.deepEqual(rates(),[15,15,15])
    for (let i=0;i<9;i++) await chunk(ok)
    await chunk(deep)
    for (let i=0;i<9;i++) await chunk(warn)
    assert.deepEqual(rates(),[15,15,15])
    await chunk(ok)
    assert.deepEqual(rates(),[15,30,30])
    for (let i=0;i<22;i++) await chunk(ok)
    assert.deepEqual(rates(),[15,30,60])
    await chunk(deep)
    const stopped=live.stop()
    assert.deepEqual(rates(),[15,30,60])
    await stopped
})

for (const backlog of [true,false]) {
    test('broadcast retries and final error explain '+(backlog?'a full queue':'a lost connection'),async t=>{
        const {chunk,requests}=await broadcast(t)
        await chunk({state:'live',backlog:true,kbps:3200})
        const lost=backlog?{state:'lost',backlog:true}:{state:'lost'}
        for (const [index,seconds] of [1,2,4,8,8].entries()) {
            const update=await chunk(lost)
            assert.equal(update.state,'retrying')
            assert.ok(update.message.includes('retry '+(index+1)+'/5 in '+seconds+' s'))
            if (backlog) assert.match(update.message,/behind.*model size.*connection/i)
            else assert.match(update.message,/^Signal lost/)
            t.mock.timers.tick(seconds*1000)
            await tick()
        }
        const end=await chunk(lost)
        assert.equal(end.state,'failed')
        if (backlog) assert.match(end.message,/behind.*model size.*connection/i)
        else assert.equal(end.message,'Could not reconnect. Check the destination and stream key.')
        assert.equal(requests.filter(([path])=>path==='/live/retry').length,5)
        assert.equal(requests.at(-1)[0],'/live/stop')
    })
}

test('delayed live writes retain ordered packets and retry only the interrupted request',async t=>{
    const {live,chunk,requests,updates}=await broadcast(t)
    const gate=Promise.withResolvers(), packets=[]
    const encoded=live.encoder.ondataavailable
    live.encoder.ondataavailable=e=>{packets.push(e.data);encoded(e)}
    const online={state:'live',bytes:700,kbps:2000}
    const delayed=gate.promise
    for (let i=0;i<8;i++) await chunk(i===0?delayed:online)
    assert.ok(packets.length>5)
    assert.equal(requests.filter(([p])=>p==='/live/chunk').length,1)
    gate.reject(new DOMException('Interrupted acknowledgement','TimeoutError'))
    for (let i=0;i<8;i++) await tick()
    const posts=requests.filter(([p])=>p==='/live/chunk')
    assert.deepEqual(posts.map(([,r])=>r.index),[0,0,1,2,3,4])
    assert.equal(posts[0][2],posts[1][2])
    const received=await Promise.all(posts.slice(1).map(async ([,,blob])=>{
        const data=Buffer.from(await blob.arrayBuffer())
        return data.subarray(data.indexOf(10)+1)
    }))
    assert.deepEqual(Buffer.concat(received),Buffer.from(await new Blob(packets).arrayBuffer()))
    assert.equal(updates.at(-1).state,'live')
    await chunk(online)
    assert.equal(requests.at(-1)[1].index,5)
    await live.stop()
    assert.equal(updates.at(-1).state,'idle')
})

test('Stop prevents a lost live acknowledgement from resending discarded output',async t=>{
    const {live,chunk,requests,updates}=await broadcast(t)
    const gate=Promise.withResolvers()
    await chunk(gate.promise)
    await live.stop()
    gate.reject(TypeError('Disconnected'))
    await tick()
    assert.equal(updates.at(-1).state,'idle')
    assert.deepEqual(requests.map(([path])=>path),['/live/start','/live/chunk','/live/stop'])
})

for (const limit of ['packets','single upload','all uploads']) {
    test('live congestion fails safely at the limit for '+limit,async t=>{
        const {live,chunk,requests,updates}=await broadcast(t)
        const gate=Promise.withResolvers()
        await chunk(gate.promise)
        const encode=bytes=>live.encoder.ondataavailable({data:new Blob([new Uint8Array(bytes)])})
        const mib=1024*1024
        if (limit==='packets') {
            for (let i=0;i<7;i++) encode(1)
        } else if (limit==='single upload') {
            for (let i=0;i<3;i++) encode(1)
            encode(4*mib)
        } else {
            encode(4*mib)
            encode(4*mib)
        }
        await tick()
        assert.equal(live.encoder.state,'recording')
        encode(limit==='all uploads'?4*mib:1)
        await tick()
        gate.resolve({state:'live'})
        await tick()
        assert.equal(updates.at(-1).state,'failed')
        assert.deepEqual(requests.map(([path])=>path),['/live/start','/live/chunk','/live/stop'])
    })
}

test('stopping a delayed broadcast drops queued uploads immediately',async t=>{
    const {live,chunk,requests,updates}=await broadcast(t)
    await chunk({state:'live',backlog:true,kbps:3200})
    const queued=chunk({state:'lost',backlog:true})
    await live.stop()
    await queued
    assert.equal(updates.at(-1).state,'idle')
    assert.deepEqual(requests.map(([path])=>path),['/live/start','/live/chunk','/live/stop'])
})

test('a recording without sound opens no track, and abandoning it finishes no take',async()=>{
    const {recorder,requests}=fixture({inputs:1,acquire:()=>assert.fail('Sound was requested'),release(){}})
    support.resolve({supported:true})
    await recorder.start({audio:false})
    recorder.frame(3)
    assert.equal(recorder.audio,false)
    assert.deepEqual(recorder.summary(),{state:'recording',error:null})
    await recorder.abort()
    assert.ok(!requests.some(([path])=>path==='/record/finish'))
    assert.equal(recorder.summary().state,'failed')
    assert.equal(recorder.result,null)
    assert.equal(recorder.state,'idle')
})
