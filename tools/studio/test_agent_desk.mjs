import assert from 'node:assert/strict'
import test from 'node:test'
import {AgentLayer} from './agent_motion.js'
import {createAgent,repeat} from './agent_desk.js'
import {Motion,bindings} from './motion.js'
import {PerformanceMix,ranges} from './performance.js'
import {Wardrobe,saveProfile} from './wardrobe.js'

globalThis.document={hidden:false}
const tick=()=>new Promise(resolve=>setImmediate(resolve))
const param=(uuid,name)=>({uuid,name,is_vec2:false,min:[-30,0],max:[30,0],defaults:[0,0]})
const model={name:'hero.inx',profile:'hero',parts:{1:'Coat'},params:[param(100,'ParamAngleX'),param(101,'ParamAngleY')],
    clips:{Wave:{dt:.1,length:20,targets:['100:0'],nodes:{}}}}
const wave=name=>({name,clip:'Wave',weight:1,loop:false,fade:.2,mode:'replace',targets:['100:0'],nodes:[]})

// Slots are real. The machines around them are the smallest that keep the promises of their modules.
function studio({performers=1,kind='headless'}={}) {
    let t=10,seq=100,seen=0
    const calls=[],files=new Map()
    const machine=(first,more)=>({now:{error:null,...first},summary() {return {...this.now}},...more})
    const slots=Array.from({length:performers},(_,index)=>{
        const performance=new PerformanceMix(model)
        performance.mixes.push(...['Wave','W2','W3','W4','W5'].map(wave))
        const map=Object.fromEntries(Object.keys(bindings(model.params)).map(key=>[key,'']))
        return {index,model,map:{...map,yaw:'100:0',pitch:'101:0'},source:'idle',away:false,awayBy:null,turn:0,raw:{},
            clip:'Wave',performance,wardrobe:new Wardrobe(),motion:new Motion(),agent:new AgentLayer(index),
            options:{...Object.fromEntries(Object.entries(ranges).map(([k,v])=>[k,v[3]])),
                blink:true,spring:true,life:'auto'},
            device:machine({state:'off',camera:false,microphone:false,faceHz:null},{version:0,text:'Off',
                inputs() {return {state:this.now.state}},read:()=>({}),waveform:()=>undefined,
                stop() {this.version++;this.now.state='off'}})}
    })
    const show={program:{background:'alpha',height:540,size:384,fps:30},audio:{volume:1,muted:false,monitor:false}}
    const voice={state:'ready',takes:[],open:async()=>{},
        async say(slot,{id,startAt},report) {
            const start=Math.max(t,startAt??0),take={start,end:start+1,report}
            for (const old of this.takes.splice(0)) {
                if (old.end>start) old.report('replaced',id)
                else this.takes.push(old)
            }
            this.takes.push(take)
            return {durationMs:1000,audible:true,mouth:'cues',startAt:start,endAt:take.end}
        },
        reading() {
            for (const take of this.takes.splice(0)) {
                if (t>=take.start && !take.begun) {take.begun=true;take.report('settled')}
                if (t<take.end) this.takes.push(take)
                else take.report('ended')
            }
        },
        stop() {for (const take of this.takes.splice(0)) take.report('cancelled')}}
    const recorder=machine({state:'idle'},{state:'idle',result:null,
        async start({audio}) {
            Object.assign(this,{state:'recording',audio,session:{directory:'take'}})
            this.now.state='recording'
        },
        async stop() {
            Object.assign(this,{state:'idle',result:{directory:'take',frames:3,bytes:9,seconds:.1}})
            this.now.state='saved'
        },
        async abort() {this.state='idle';this.now.state='failed';this.now.error='Recording abandoned'}})
    const broadcast=machine({state:'idle',destination:null,renderLimit:null},{session:null,
        start({destination,audio}) {
            this.session={config:{audio}}
            Object.assign(this.now,{state:'connecting',destination})
        },
        async stop() {this.session=null;Object.assign(this.now,{state:'idle',destination:null})}})
    const guest=machine({state:'idle',role:null,quality:null,sharing:false},{
        invite:async()=>'code',join:async()=>'reply',accept:async()=>{},share() {calls.push('share')},
        pause() {calls.push('pause')},close() {calls.push('close')},abandon() {calls.push('abandon')}})
    const desk={id:'d',kind,slots,info:{},mixer:{level:()=>0,microphones:0,mutedBy:null},voice,recorder,broadcast,guest,
        supportsMedia:true,now:()=>t,notice:text=>calls.push(text),wake() {},invalidate() {},refresh() {},ready:true,
        async post(path,body) {
            if (path==='control/blob') {
                const [header]=(await body.text()).split('\n')
                calls.push(JSON.parse(header))
                return Response.json({accepted:desk.accepts?.shift()??true})
            }
            calls.push([path,JSON.parse(body)])
            return new Response(files.get(JSON.parse(body).blob))
        },
        setSource(slot,source) {
            if (source==='clip') {
                if (slot.source!=='clip') slot.returnTo=slot.source
                slot.performance.reset()
            }
            Object.assign(slot,{source,paused:null,turn:slot.turn+1})
        },
        action(slot,key,by='operator') {
            if (key==='away') Object.assign(slot,{away:!slot.away,awayBy:slot.away?null:by})
            else if (key==='heart' || key==='confetti') Object.assign(slot,{effect:key,until:t+2.4})
            else slot.performance.select(key,t,slot.map)
        },
        fire(slot,destination) {
            const [kind,name]=destination.split('/'),w=slot.wardrobe
            if (kind==='mix') slot.performance.play(name,t)
            else if (kind==='expression') desk.action(slot,name)
            else if (kind==='outfit') w.outfit=name
            else if (kind==='reset') w.outfit=''
            else if (kind==='prop') w.props.find(x=>x.name===name).active^=true
        },
        stop:(slot,name)=>slot.performance.stop(name,t),
        hold(slot) {slot.paused=slot.paused==null?0:null},
        async capture(slot) {
            if (desk.denied) throw Object.assign(Error('Permission denied'),{code:'browser_permission'})
            slot.device.version++
            slot.device.now.state='starting'
        },
        snapshot:(width,format)=>({width,height:width*9/16,mimeType:'image/'+format,
            blob:Promise.resolve(new Blob(['x']))}),
        settings:()=>structuredClone(show),
        set({program,audio}) {Object.assign(show.program,program);Object.assign(show.audio,audio)},
        locked:()=>recorder.state!=='idle' || !!broadcast.session,
        frame:()=>seq,shown:()=>seq,fps:()=>30,programReady:()=>desk.ready,closing() {calls.push('closing')}}
    const agent=createAgent(desk)
    const state={state:'connected',paused:false,grants:[],wanted:[],destinations:[],log:[]}
    const log=new Map(),told=[]
    let count=0
    const s={desk,slots,agent,calls,files,voice,recorder,broadcast,show,told,
        // Gives commands and returns their sequence numbers.
        give(...list) {
            const commands=list.map(([tool,args,more])=>({seq:++count,id:'c'+count,tool:'studio_'+tool,args,...more}))
            agent.take({commands,agent:state})
            return commands.map(x=>x.seq)
        },
        frame(seconds=1/30) {
            t+=seconds
            agent.tick(t)
            for (const slot of slots) {
                slot.motion.sample(t,{},{...slot.options,agent:slot.pose})
                slot.performance.layers(t)
            }
            agent.painted(++seq,slots.map(slot=>slot.away))
        },
        // One exchange with a host that merges reports like the ledger.
        exchange(paused=false) {
            const body=JSON.parse(JSON.stringify(agent.body()))
            for (const {seq,...more} of body.results) {
                const old=log.get(seq)
                log.set(seq,{...old,...more,data:{...old?.data,...more.data},history:[...old?.history??[],more.state]})
            }
            told.push(...body.events)
            agent.take({commands:[],agent:{...state,paused}})
            return body
        },
        async run(seconds=1/30) {
            for (let left=seconds;left>1e-9;left-=1/30) {
                await tick()
                s.frame()
            }
            await tick()
            s.exchange()
            return s
        },
        of:seq=>log.get(seq),
        async outcome(tool,args,more) {
            const [n]=s.give([tool,args,more])
            await s.run(.1)
            return s.of(n)
        }}
    return s
}
const refusal=async(s,tool,args,code)=>{
    const {state,code:found}=await s.outcome(tool,args)
    assert.deepEqual([tool,args,state,found],[tool,args,'refused',code])
}

test('each tool is applied once with a frame and refused once with its reason',async()=>{
    const s=studio({performers:2})
    const applied=async(tool,args,state,data,more)=>{
        const found=await s.outcome(tool,args,more)
        assert.equal(found?.state,state,tool+' '+JSON.stringify(args)+' '+JSON.stringify(found))
        assert.ok(found.frame>100)
        assert.deepEqual(found.data,data)
    }
    await applied('pose',{actor:1,values:{yaw:.5},easeMs:30},'applied',{channels:['yaw'],endsInMs:3400})
    await refusal(s,'pose',{actor:1,values:{roll:.5}},'unmapped_channels')
    await applied('motion',{actor:1,gesture:'nod'},'applied',{channels:['pitch'],durationMs:760,endsInMs:1160})
    await refusal(s,'motion',{actor:1,gesture:'wave'},'unsupported_gesture')
    await applied('say',{actor:1,cues:[{t:0,vowel:'A'}]},'settled',{durationMs:1000,audible:true,mouth:'cues'})
    await applied('play',{actor:1,action:'expression',name:'smile'},'applied',{name:'smile'})
    await refusal(s,'play',{actor:1,action:'expression',name:'Blush'},'unknown_name')
    await applied('stop',{actor:1,fadeMs:0},'ended',{cancelled:['c1','c3','c5'],clips:[]})
    await applied('set',{program:{background:'green'}},'ended',{})
    await refusal(s,'set',{actor:1,source:'device'},'not_ready')
    await applied('library',{actor:1,kind:'expression',operation:'save',name:'Blush',item:{values:{'100:0':3}}},'ended',
        {name:'Blush',created:true})
    await refusal(s,'library',{actor:1,kind:'expression',operation:'delete',name:'Nobody'},'unknown_name')
    s.files.set('b1',saveProfile(s.slots[0]))
    await applied('profile',{actor:2,operation:'load'},'ended',
        {expressions:1,mixes:5,outfits:0,props:0,triggers:0,modelChanged:false},{blob:'b1'})
    s.files.set('b2','{}')
    assert.equal((await s.outcome('profile',{actor:2,operation:'load'},{blob:'b2'})).code,'file_refused')
    await applied('record',{operation:'start'},'ended',{directory:'take',audio:true})
    await refusal(s,'record',{operation:'start'},'already_active')
    await refusal(s,'set',{program:{height:1080}},'program_locked')
    await applied('record',{operation:'stop'},'ended',{directory:'take',frames:3,bytes:9,seconds:.1})
    await refusal(s,'record',{operation:'stop'},'not_active')
    await applied('broadcast',{operation:'start',destination:'env'},'applied',{destination:'env',audio:true})
    await refusal(s,'broadcast',{operation:'start',destination:'env'},'already_active')
    await applied('broadcast',{operation:'stop'},'ended',{})
    await applied('devices',{operation:'start',actor:1,microphone:true},'applied',
        {camera:false,body:false,microphone:true})
    await refusal(s,'guest',{operation:'share'},'person_only')
    await applied('devices',{operation:'stop'},'ended',{stopped:[1]})
    s.desk.denied=true
    const locked=await s.outcome('devices',{operation:'start',actor:1,microphone:true})
    assert.deepEqual([locked.state,locked.code],['refused','browser_permission'])
    assert.match(locked.message,/--agent-allow devices/)
    assert.equal(s.slots[0].source,'idle')
    for (const source of ['external','pad','device']) {
        s.slots[0].source=source
        await refusal(s,'guest',{operation:'share'},'person_only')
    }
    s.slots[0].source='idle'
    await applied('guest',{operation:'share'},'ended',{})
    await applied('guest',{operation:'invite'},'ended',{code:'code'})
    await applied('quit',{},'ended',{recording:null,broadcast:false})
    assert.equal(s.calls.at(-1),'closing')
})

test('a setting that is wrong leaves every other setting of the call alone',async()=>{
    const s=studio(),[slot]=s.slots
    const before=JSON.stringify([slot.options,slot.map,slot.performance.settings(),s.show])
    for (const [args,code] of [
        [{mapping:[{channel:'roll',axis:'9:0'}]},'unknown_name'],
        [{strands:{hair1:{source:'cloth'}}},'invalid_argument'],
        [{speech:{calibrate:'silence'}},'not_ready'],[{neutral:'set'},'not_ready'],[{source:'external'},'not_ready'],
    ]) await refusal(s,'set',{actor:1,framing:{zoom:2},presetFade:1,program:{background:'blue'},...args},code)
    assert.equal(JSON.stringify([slot.options,slot.map,slot.performance.settings(),s.show]),before)
    const {data}=await s.outcome('set',{actor:1,mapping:[{channel:'roll',axis:'100:0'}]})
    assert.deepEqual(data,{moved:{roll:'yaw'}})
    assert.equal(slot.map.yaw,'')
})

test('commands are taken once, and reports go out again until the host has them',async()=>{
    const s=studio()
    s.give(['play',{actor:1,action:'heart'}])
    s.frame()
    const first=s.agent.body(),again=s.agent.body()
    assert.deepEqual(first.results,again.results)
    assert.deepEqual([again.results[0].seq,again.results[0].state,again.after],[1,'settled',1])
    const until=s.slots[0].until
    s.agent.take({commands:[{seq:1,id:'c1',tool:'studio_play',args:{actor:1,action:'heart'}}],agent:{paused:false}})
    assert.equal(s.slots[0].until,until)
    assert.deepEqual(s.agent.body().results,[])
})

test('a report made while a request was under way is not lost with its reply',async()=>{
    const s=studio()
    s.agent.body()
    s.agent.event('notice','notice','late')
    s.agent.take({commands:[],agent:{paused:false}})
    assert.equal(s.agent.body().events[0].text,'late')
})

test('sections travel only when they changed',async()=>{
    const s=studio()
    assert.deepEqual(Object.keys(s.exchange().sections),['settings','library','channels','devices'])
    await s.run(.6)
    s.give(['set',{actor:1,framing:{zoom:2}}])
    await s.run()
    s.agent.take({commands:[],agent:{paused:false}})
    s.give(['set',{actor:1,framing:{zoom:3}}])
    s.frame()
    assert.deepEqual(Object.keys(s.agent.body().sections),['settings'])
})

test('a pose is settled once a frame shows it, not when only its ease is over',async()=>{
    const s=studio(),{motion}=s.slots[0]
    const [pose]=s.give(['pose',{actor:1,values:{yaw:.8},easeMs:0,holdMs:2000}])
    for (let i=0;i<20 && s.of(pose)?.state!=='settled';i++) {
        if (i>1) assert.equal(s.of(pose).state,'applied')
        await s.run()
    }
    assert.ok(Math.abs(motion.state.yaw-.8)<.02,String(motion.state.yaw))
    // Something else holds the channel. The command must not wait for it to the end of the pose.
    s.slots[0].map.eyeL='100:0'
    const [lids]=s.give(['pose',{actor:1,values:{eyeL:1},easeMs:0,holdMs:5000}])
    s.slots[0].agent.drift.sample=()=>({values:{},blink:0})
    await s.run(.8)
    assert.equal(s.of(lids).state,'applied')
    await s.run(.4)
    assert.equal(s.of(lids).state,'settled')
})

test('a movement that is over before its first frame arrives ends, also when frames are slow',async()=>{
    const s=studio()
    const [pose]=s.give(['pose',{actor:1,values:{yaw:.1},easeMs:50,holdMs:50,releaseMs:0}])
    for (let i=1;i<6;i++) s.agent.tick(s.desk.now()+i/30)
    // This frame was on its way before the command came.
    s.agent.painted(100,[false])
    assert.deepEqual(s.agent.body().results,[])
    let woken=0
    s.desk.wake=()=>{woken++}
    s.agent.painted(101,[false])
    assert.equal(woken,1)
    s.exchange()
    assert.equal(s.of(pose).state,'ended')
})

test('a start follows the end or the start of another command, and falls with it',async()=>{
    const s=studio()
    const [first,then,beside,late]=s.give(['motion',{actor:1,gesture:'nod',releaseMs:0}],
        ['play',{actor:1,action:'heart',start:{after:'c1'}}],
        ['play',{actor:1,action:'expression',name:'smile',start:{after:'c1',at:'start',delayMs:200}}],
        ['play',{actor:1,action:'confetti',start:{delayMs:3000}}])
    await s.run(.1)
    assert.deepEqual([then,beside,late].map(s.of),[undefined,undefined,undefined])
    await s.run(.2)
    assert.ok(s.of(beside) && !s.of(then))
    await s.run(.6)
    assert.equal(s.of(first).state,'ended')
    assert.equal(s.of(then).state,'settled')
    await s.run(2.4)
    assert.equal(s.of(late).state,'settled')
    const [,refused,,cancelled]=s.give(['pose',{actor:1,values:{roll:1}}],
        ['play',{actor:1,action:'heart',start:{after:'c5'}}],
        ['pose',{actor:1,values:{yaw:1},holdMs:9000}],['play',{actor:1,action:'heart',start:{after:'c7'}}])
    await s.run()
    s.give(['stop',{scope:'pose'}])
    await s.run(.1)
    assert.equal(s.of(refused).code,'dependency_failed')
    assert.equal(s.of(cancelled).state,'cancelled')
})

test('speech after speech is handed over at once, but stays queued until its turn',async()=>{
    const s=studio()
    const [a,b]=s.give(['say',{actor:1,cues:[]}],['say',{actor:1,cues:[],start:{after:'c1'}}])
    await s.run(.2)
    assert.equal(s.voice.takes[1].start,s.voice.takes[0].end)
    assert.equal(s.of(a).state,'settled')
    assert.equal(s.of(b),undefined)
    await s.run(1.1)
    assert.ok(s.of(b).frame>s.of(a).frame+25)
    await s.run(1)
    assert.deepEqual([a,b].map(x=>s.of(x).state),['ended','ended'])
})

test('a slow edit holds back later edits of that performer only, and never live movement',async()=>{
    const s=studio({performers:2}),gate=Promise.withResolvers(),{post}=s.desk
    s.files.set('b',saveProfile(s.slots[0]))
    s.desk.post=async(...x)=>{await gate.promise;return post(...x)}
    const [load,after,live,other]=s.give(['profile',{actor:1,operation:'load'},{blob:'b'}],
        ['set',{actor:1,framing:{zoom:2}}],['pose',{actor:1,values:{yaw:1}}],['set',{actor:2,framing:{zoom:2}}])
    await s.run(.1)
    assert.deepEqual([load,after].map(s.of),[undefined,undefined])
    assert.ok(s.of(live) && s.of(other))
    gate.resolve()
    await s.run(.1)
    assert.equal(s.of(after).state,'ended')
    assert.equal(s.slots[0].options.zoom,2)
})

test('a command that follows a saved profile starts once the profile is with the host',async()=>{
    const s=studio()
    const [,heart]=s.give(['profile',{actor:1,operation:'save'}],
        ['play',{actor:1,action:'heart',start:{after:'c1'}}])
    await s.run(.2)
    assert.ok(s.calls.some(x=>x.kind==='profile'))
    assert.equal(s.of(heart).state,'settled')
})

test('a stop reaches what still waits for a file or a permission',async()=>{
    const s=studio(),[slot]=s.slots,gate=Promise.withResolvers(),{post,capture}=s.desk
    s.desk.post=async(...x)=>{await gate.promise;return post(...x)}
    s.desk.capture=async slot=>{await capture(slot);await gate.promise}
    const list=s.give(['say',{actor:1},{blob:'b'}],['devices',{operation:'start',actor:1,microphone:true}])
    await s.run(.1)
    s.give(['stop',{scope:'say'}],['devices',{operation:'stop'}])
    await s.run(.1)
    gate.resolve()
    await s.run(.1)
    assert.deepEqual(list.map(x=>s.of(x).state),['cancelled','cancelled'])
    assert.deepEqual([s.voice.takes.length,slot.source],[0,'idle'])
})

test('a broadcast that waits for sound does not go live after a pause, not even once the agent may act again',async()=>{
    const s=studio(),gate=Promise.withResolvers()
    s.voice.open=()=>gate.promise
    const [live]=s.give(['broadcast',{operation:'start',destination:'env'}])
    await s.run(.1)
    s.agent.pause()
    s.exchange(false)
    gate.resolve()
    await s.run(.1)
    assert.equal(s.of(live).state,'cancelled')
    assert.equal(s.broadcast.session,null)
})

test('what is still opening when a person pauses never goes live, and what is live stays',async()=>{
    // Before the browser has opened it, and after, while the picture or the server is still missing.
    for (const early of [true,false]) {
        const s=studio(),[slot]=s.slots,gate=Promise.withResolvers(),{capture}=s.desk
        s.desk.capture=async x=>{await capture(x);if (early) await gate.promise}
        const [n]=s.give(['devices',{operation:'start',actor:1,camera:false,microphone:true}])
        await s.run(.1)
        assert.equal(s.of(n)?.state,early?undefined:'applied')
        s.agent.pause()
        assert.equal(slot.device.now.state,'off')
        gate.resolve()
        await s.run(.1)
        assert.equal(s.of(n).state,'cancelled')
        assert.notEqual(slot.source,early?'device':undefined)
        assert.ok(s.calls.includes('abandon'),'A guest link stays open')
    }
    // The device got ready in the same moment.
    const late=studio(),gate=Promise.withResolvers(),{capture}=late.desk
    late.desk.capture=async slot=>{await capture(slot);await gate.promise}
    const [n]=late.give(['devices',{operation:'start',actor:1,microphone:true}])
    await late.run(.1)
    late.slots[0].device.now.state='live'
    late.agent.pause()
    gate.resolve()
    await late.run(.1)
    assert.deepEqual([late.of(n).state,late.slots[0].device.now.state],['cancelled','off'])

    const s=studio()
    s.recorder.start=async function() {this.state=this.now.state='starting';await new Promise(()=>{})}
    const [record,live]=s.give(['record',{operation:'start'}],['broadcast',{operation:'start',destination:'env'}])
    await s.run(.1)
    s.agent.pause()
    await s.run(.1)
    assert.deepEqual([s.recorder.state,s.broadcast.session,s.of(live).state],['idle',null,'ended'])

    const on=studio(),[x]=on.slots
    on.give(['devices',{operation:'start',actor:1,microphone:true}],['broadcast',{operation:'start',destination:'env'}])
    await on.run(.1)
    x.device.now.state=on.broadcast.now.state='live'
    on.agent.pause()
    await on.run(.1)
    assert.ok(x.device.now.state==='live' && on.broadcast.session)
})

test('a command that something else replaced tells which one, or that it was a person',async()=>{
    const s=studio(),[slot]=s.slots
    const by=async(first,second)=>{
        const [n]=s.give(first)
        await s.run(.1)
        const next=typeof second==='function'?second():s.give(second)
        await s.run(.1)
        assert.equal(s.of(n).state,'replaced',JSON.stringify(first))
        assert.equal(s.of(n).data.replacedBy,next?'c'+next[0]:null,JSON.stringify(first))
    }
    const play=(action,name)=>['play',{actor:1,action,name}],pose=['pose',{actor:1,values:{yaw:1}}]
    await by(pose,['motion',{actor:1,gesture:'shake'}])
    await by(['say',{actor:1,cues:[]}],['say',{actor:1,cues:[]}])
    await by(play('heart'),play('confetti'))
    await by(play('heart'),()=>s.desk.action(slot,'heart'))
    await by(play('expression','smile'),play('expression','sad'))
    await by(play('expression','smile'),()=>s.desk.action(slot,'sad'))
    await by(play('mix','Wave'),play('mix','Wave'))
    await by(pose,play('clip','Wave'))
    await by(play('clip','Wave'),play('clip','Wave'))
    await by(play('clip','Wave'),()=>s.desk.setSource(slot,'clip'))
    s.desk.setSource(slot,'idle')
    await by(pose,()=>s.desk.setSource(slot,'clip'))
})

test('an unknown name lists what there is, ten names at most and their number',async()=>{
    const s=studio(),[slot]=s.slots
    const message=async args=>(await s.outcome('play',{actor:1,...args})).message
    assert.equal(await message({action:'expression',name:'happy'}),'This performer has no expression "happy". '+
        'It has 5: neutral, smile, surprise, sad, wink.')
    assert.match(await message({action:'clip',name:'x'}),/It has 1: Wave\.$/)
    assert.match(await message({action:'mix',name:'x'}),/It has 5: Wave, W2, W3, W4, W5\.$/)
    assert.match(await message({action:'cue1'}),/no trigger "cue1"\. It has none\.$/)
    slot.performance.mixes=Array.from({length:14},(_,i)=>wave('m'+i+'x'.repeat(44)))
    const text=await message({action:'mix',name:'x'})
    assert.match(text,/It has 14: m0x+, .*m9x+, …$/)
    assert.doesNotMatch(text,/m10/)
    assert.match((await s.outcome('motion',{actor:1,gesture:'wave'})).message,/for wave\. It has \d+: nod, shake/)
})

test('an agent does not claim what a person started while its command waited',async()=>{
    for (const [tool,args] of [['record',{}],['broadcast',{destination:'env'}]]) {
        const s=studio(),gate=Promise.withResolvers()
        s.voice.open=()=>gate.promise
        const [n]=s.give([tool,{operation:'start',...args}])
        await s.run(.1)
        const machine=tool==='record'?s.recorder:s.broadcast
        machine.start({audio:true})
        machine.start=()=>assert.fail('Started twice')
        gate.resolve()
        await s.run(.1)
        assert.deepEqual([s.of(n).state,s.of(n).code],['refused','already_active'])
    }
})

test('a person who pauses stops movement, speech and what waits, and only calming commands still run',async()=>{
    const s=studio(),[slot]=s.slots
    const list=s.give(['pose',{actor:1,values:{yaw:1},holdMs:9000}],['say',{actor:1,cues:[]}],
        ['play',{actor:1,action:'heart',start:{delayMs:500}}])
    await s.run(.1)
    s.agent.pause()
    // The reply to a request from before the click must not undo it.
    s.agent.take({commands:[],agent:{paused:false}},true)
    assert.ok(s.agent.paused)
    s.agent.take({commands:[{seq:9,id:'x',tool:'studio_play',args:{actor:1,action:'heart'}},
        {seq:10,id:'y',tool:'studio_play',args:{actor:1,action:'away'}},
        {seq:11,id:'z',tool:'studio_set',args:{audio:{volume:.5}}},
        {seq:12,id:'q',tool:'studio_set',args:{audio:{volume:.9}}}],agent:{paused:true}})
    for (let i=0;i<20;i++) s.frame()
    await tick()
    s.frame()
    s.exchange(true)
    assert.deepEqual(list.map(x=>s.of(x).state),['cancelled','cancelled','cancelled'])
    assert.deepEqual([9,10,11,12].map(x=>s.of(x).state),['cancelled','ended','ended','cancelled'])
    assert.ok(slot.away && !slot.agent.live(s.desk.now()))
    s.exchange(false)
    assert.ok(!s.agent.paused)
})

test('what a person hid or muted stays so, whatever reaches the desk',async()=>{
    const s=studio(),[slot]=s.slots
    s.desk.action(slot,'away')
    slot.wardrobe.links.cue1='away'
    await refusal(s,'play',{actor:1,action:'return'},'held_by_operator')
    await refusal(s,'play',{actor:1,action:'cue1'},'held_by_operator')
    assert.equal((await s.outcome('play',{actor:1,action:'away'})).state,'ended')
    assert.ok(slot.away)
    s.show.audio.muted=true
    s.desk.mixer.mutedBy='operator'
    await refusal(s,'set',{audio:{muted:false}},'held_by_operator')
    s.show.audio.volume=.8
    await refusal(s,'set',{audio:{volume:.9}},'held_by_operator')
    assert.equal((await s.outcome('set',{audio:{volume:.5}})).state,'ended')
    assert.ok(s.show.audio.muted)
})

test('layered clips report their fade, their end and what ended them, and a fifth is refused',async()=>{
    const s=studio(),play=name=>['play',{actor:1,action:'mix',name}]
    const list=s.give(play('Wave'),play('W2'),play('W3'),play('W4'),play('W5'))
    await s.run(.1)
    assert.deepEqual(list.map(x=>s.of(x).state),['applied','applied','applied','applied','refused'])
    assert.equal(s.of(list[4]).code,'too_many_clips')
    const [again]=s.give(play('W2'))
    await s.run(.3)
    assert.deepEqual([list[0],list[1],again].map(x=>s.of(x).state),['settled','replaced','settled'])
    const [stop]=s.give(['stop',{scope:'clips',name:'W3'}])
    await s.run(1.8)
    assert.deepEqual([s.of(stop).data,s.of(stop).state],[{cancelled:['c3'],clips:['W3']},'ended'])
    assert.deepEqual([list[0],list[2]].map(x=>s.of(x).state),['ended','cancelled'])
})

test('a full clip replaces the movement of an agent and gives the source back',async()=>{
    const s=studio(),[slot]=s.slots
    slot.source='demo'
    const [pose,clip]=s.give(['pose',{actor:1,values:{yaw:1},holdMs:9000}],['play',{actor:1,action:'clip',name:'Wave'}])
    await s.run(.1)
    assert.equal(s.of(pose).state,'replaced')
    assert.ok(!slot.agent.live(s.desk.now()))
    assert.equal(s.of(clip).state,'settled')
    await refusal(s,'pose',{actor:1,values:{yaw:1}},'clip_controls_pose')
    assert.equal((await s.outcome('stop',{actor:1,fadeMs:0})).data.clips[0],'Wave')
    assert.equal(s.of(clip).state,'cancelled')
    assert.equal(slot.source,'demo')
    // A camera that was stopped meanwhile is no source to go back to.
    slot.source='device'
    slot.device.now.state='live'
    await s.outcome('play',{actor:1,action:'clip',name:'Wave'})
    await s.outcome('devices',{operation:'stop'})
    await s.outcome('stop',{actor:1})
    assert.equal(slot.source,'idle')
})

test('a stop cancels an effect that a trigger fired',async()=>{
    const s=studio()
    s.slots[0].wardrobe.links.cue1='heart'
    const [cue]=s.give(['play',{actor:1,action:'cue1'}])
    await s.run(.1)
    assert.equal(s.of(cue).data.destination,'heart')
    await s.outcome('stop',{})
    assert.equal(s.of(cue).state,'cancelled')
})

test('a device that nobody answers for is given up after 20 s, and the next command gets its turn',async t=>{
    const s=studio(),[slot]=s.slots
    s.desk.capture=async slot=>{slot.device.now.state='starting';await new Promise(()=>{})}
    t.mock.timers.enable({apis:['setTimeout']})
    const start={operation:'start',actor:1,microphone:true}
    const [first,next]=s.give(['devices',start],['devices',{...start,camera:true}])
    await tick()
    t.mock.timers.tick(20000)
    await s.run(.1)
    assert.deepEqual([s.of(first).state,s.of(first).code],['failed','timeout'])
    assert.equal(slot.device.now.state,'off')
    assert.equal(s.of(next).code,'not_ready')
})

test('a picture waits for a current frame after the one asked for, and is taken again if the host asks',async()=>{
    const s=studio({performers:2})
    s.desk.action(s.slots[1],'away')
    s.desk.accepts=[false,true]
    s.give(['picture',{width:640,format:'jpeg',afterFrame:109}])
    s.desk.ready=false
    const taken=()=>s.calls.filter(x=>x.kind==='picture')
    await s.run(.2)
    assert.equal(taken().length,0)
    s.desk.ready=true
    await s.run(.2)
    assert.equal(taken().length,2)
    assert.ok(taken()[1].frame>taken()[0].frame && taken()[0].frame===110)
    assert.deepEqual(taken()[0].actors,[{actor:1,away:false,expression:'neutral',playing:[]},
        {actor:2,away:true,expression:null,playing:null}])
})

test('without any picture an outcome is still told, with no frame',async()=>{
    const s=studio()
    const [n]=s.give(['set',{program:{background:'blue'}}])
    s.agent.tick(s.desk.now()+1)
    s.exchange()
    assert.equal(s.of(n),undefined)
    s.agent.tick(s.desk.now()+2.1)
    s.exchange()
    assert.deepEqual([s.of(n).state,s.of(n).frame],['ended',undefined])
})

test('a look the core cannot draw fails its command',async()=>{
    const s=studio()
    const [mix,pose]=s.give(['play',{actor:1,action:'mix',name:'Wave'}],['pose',{actor:1,values:{yaw:1}}])
    s.agent.rejected(s.slots[0],'clip')
    await s.run()
    assert.deepEqual([s.of(mix).state,s.of(mix).code,s.of(pose).state],['failed','render_refused','applied'])
})

test('the desk tells what its machines did and which command caused it',async()=>{
    const s=studio()
    await s.run()
    s.give(['record',{operation:'start',audio:false}])
    await s.run(.1)
    s.slots[0].device.now.state='starting'
    await s.run()
    s.slots[0].device.now={state:'live',camera:true,microphone:false}
    await s.run()
    s.give(['broadcast',{operation:'start',destination:'env'}])
    await s.run()
    s.broadcast.now.state='live'
    await s.run()
    assert.equal(s.of(2).state,'settled')
    await s.broadcast.stop()
    await s.run()
    assert.equal(s.of(2).state,'ended')
    assert.deepEqual(s.told.map(x=>[x.kind,x.code,x.text,x.actor,x.id]),[['record','started','take',null,'c1'],
        ['device','started','camera',1,null],['broadcast','connecting','env',null,'c2'],
        ['broadcast','live','env',null,'c2'],['broadcast','ended','env',null,null]])
})

test('another page goes on from the checkpoint, without the camera, and Away is kept at once',async()=>{
    const s=studio(),[slot]=s.slots
    const kept=()=>s.calls.filter(([path])=>path==='checkpoint').map(([,body])=>body)
    await s.run(.7)
    const before=kept().length
    s.desk.action(slot,'away')
    await s.run()
    assert.equal(kept().length,before+1)
    assert.deepEqual([kept().at(-1).actors[0].away,kept().at(-1).actors[0].awayBy],[true,'operator'])
    slot.options.zoom=2
    slot.source='device'
    s.desk.action(slot,'smile')
    Object.assign(s.show.audio,{muted:true})
    s.desk.mixer.mutedBy='operator'
    await s.run(.4)
    assert.equal(kept().length,before+1)
    await s.run(1.4)
    const next=studio()
    await next.agent.restore(kept().at(-1))
    const [{source,options,away,awayBy,performance}]=next.slots
    assert.deepEqual([source,options.zoom,away,awayBy,performance.current],['idle',2,true,'operator','smile'])
    assert.deepEqual([next.show.audio.muted,next.desk.mixer.mutedBy],[true,'operator'])
})

test('a look that a command changed is with the host at once, and a flood of commands is not a flood of checkpoints',async()=>{
    const s=studio(),[slot]=s.slots
    const kept=()=>s.calls.filter(([path])=>path==='checkpoint').map(([,body])=>body)
    await s.run(2)
    s.give(['set',{actor:1,framing:{zoom:2}}])
    await s.run(.1)
    assert.equal(JSON.parse(kept().at(-1).actors[0].profile).options.zoom,2)
    const before=kept().length
    for (let i=0;i<30;i++) {
        s.give(['set',{actor:1,framing:{zoom:1+i/30}}])
        await s.run(1/30)
    }
    assert.ok(kept().length-before<=4,kept().length-before+' checkpoints in a second')
    await s.run(.3)
    assert.equal(JSON.parse(kept().at(-1).actors[0].profile).options.zoom,slot.options.zoom)
})

test('quit saves a running take and ends the broadcast, or abandons the take if asked',async()=>{
    for (const [args,recording] of [[{},{directory:'take',frames:3,bytes:9,seconds:.1}],[{finish:false},null]]) {
        const s=studio()
        s.give(['record',{operation:'start'}],['broadcast',{operation:'start',destination:'env'}])
        await s.run(.1)
        const {state,data}=await s.outcome('quit',args)
        assert.deepEqual([state,data],['ended',{recording,broadcast:true}])
        assert.equal(s.recorder.summary().state,recording?'saved':'failed')
    }
})

test('a poll that fails is tried again less and less often, and ends only with the page or the show',async t=>{
    const waits=[],outcomes=['ok','x','x','x','x','x','ok','x','lost']
    t.mock.method(globalThis,'setTimeout',(resolve,ms)=>{waits.push(ms);setImmediate(resolve)})
    let left=0,rests=0
    await repeat(async()=>{
        const outcome=outcomes.shift()
        if (outcome!=='ok') throw Object.assign(Error('down'),{code:outcome==='lost'?'not_owner':undefined})
    },async()=>{rests++},()=>true,()=>{left++})
    assert.deepEqual(waits,[125,250,500,1000,1000,125])
    assert.deepEqual([left,rests,outcomes.length],[1,2,0])
    await repeat(()=>assert.fail('The page has stopped'),null,()=>false)
})
