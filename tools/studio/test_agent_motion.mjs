import assert from 'node:assert/strict'
import test from 'node:test'
import {Motion,absolute,channels,demo,presets,shows,springDefaults} from './motion.js'
import {AgentLayer,gestures,gestureKeys,supported} from './agent_motion.js'

const map=Object.fromEntries(Object.keys(channels).map((key,i)=>[key,i+':0']))
const base={gain:1,smoothing:.06,prediction:.015,blink:false,spring:true}
const near=(x,y,e=1e-6)=>assert.ok(Math.abs(x-y)<=e,x+' != '+y)
const states=layer=>layer.events().map(({id,state,t})=>[id,state,Math.round(t*1000)/1000])

// Plays what act does to a layer through the real pipeline. Returns the frames and each channel's largest speed.
function perform({fps=60,seconds,act,source=()=>({}),settings={},life=false}) {
    const layer=new AgentLayer(0),motion=new Motion(),frames=[],fastest={}
    const run=t=>motion.sample(t,source(t),{...base,...settings,agent:layer.sample(t,life)})
    for (let i=-fps;i<0;i++) run(i/fps)
    let last=run(0)
    for (let i=1;i<=seconds*fps;i++) {
        const t=i/fps
        act(layer,t,i)
        const pose=run(t)
        for (const key of Object.keys(pose))
            fastest[key]=Math.max(fastest[key]??0,Math.abs(pose[key]-last[key])*fps)
        frames.push(last=pose)
    }
    return {layer,frames,fastest}
}
// 8 units per second is the limit of a signed channel. Lids may close as fast as in a blink. Hair and cloth swing
// freely after the head.
function smooth(fastest,label,limit=8) {
    for (const [key,speed] of Object.entries(fastest)) {
        // A hand appears and leaves in .08 s, or it would be seen half transparent.
        const most=key in springDefaults?12:!absolute.has(key)?limit:key.startsWith('eye')?18:shows.test(key)?12.5:9
        assert.ok(speed<most+1e-6,label+' '+key+': '+speed.toFixed(2)+' units per second')
    }
}

test('every gesture moves its channels smoothly at 30 and 60 fps, at every speed, and ends at rest',()=>{
    for (const name of Object.keys(gestures)) for (const [speed,strength] of [[.5,1.5],[1,1],[2,1.5],[2,.2]]) {
        const paths=[30,60].map(fps=>{
            const {layer,frames,fastest}=perform({fps,seconds:7,
                act:(l,t,i)=>i===fps && l.motion({seq:1,id:name,gesture:name,speed,strength},t,map)})
            smooth(fastest,name+' '+fps+' fps')
            for (const key of Object.keys(gestures[name].lanes)) {
                const rest=key.startsWith('eye')?1:0
                near(frames.at(-1)[key],rest,.001)
                const reach=Math.max(...frames.map(x=>Math.abs(x[key]-rest)))
                assert.ok(reach>(key==='pitch' || key==='bodyY'?.01:.02),name+' never moves '+key)
            }
            assert.deepEqual(layer.events().map(x=>x.state),['settled','ended'])
            assert.equal(layer.live(8),false)
            return frames.filter((_,i)=>fps===30 || i%2)
        })
        for (const key of ['yaw','pitch','roll']) paths[0].forEach((pose,i)=>near(pose[key],paths[1][i][key],.13))
    }
})

test('repeating, renewing and streaming poses never jumps and never stands still between commands',()=>{
    for (const fps of [30,60]) {
        const renew=perform({fps,seconds:4,act:(l,t,i)=>i%Math.round(fps/10)===1 &&
            l.pose({seq:i,id:'p'+i,values:{yaw:.6,armR:-.8},easeMs:1000,holdMs:500},t,map)})
        smooth(renew.fastest,'renewed',2)
        // Ten renewals during the ease leave it on its way: it arrives after one second.
        near(renew.frames[Math.round(1.4*fps)].yaw,.6,.02)
        assert.ok(renew.frames.slice(2*fps).every(x=>Math.abs(x.yaw-.6)<.002 && Math.abs(x.armR+.8)<.002))
        assert.equal(renew.layer.events().filter(x=>x.state==='ended').length,0)

        const wave=t=>.6*Math.sin(2*t)
        const stream=perform({fps,seconds:6,act:(l,t,i)=>i%(fps/5)===1 &&
            l.pose({seq:i,id:'s'+i,values:{yaw:wave(t)}},t,map)})
        smooth(stream.fastest,'streamed',1.6)
        // The speed itself changes gently. A restart from standstill at each command would exceed this.
        const v=stream.frames.slice(2*fps).map((x,i,all)=>i?(x.yaw-all[i-1].yaw)*fps:NaN).slice(1)
        assert.ok(Math.max(...v.slice(1).map((x,i)=>Math.abs(x-v[i])*fps))<8)

        const nod=perform({fps,seconds:5,act:(l,t,i)=>i===1 && l.motion({seq:1,id:'n',gesture:'shake',repeat:4},t,map)})
        smooth(nod.fastest,'repeated')
        assert.deepEqual(states(nod.layer).map(x=>x[1]),['settled','ended'])
    }
})

test('a command that takes over in the middle of another continues from the present pose',()=>{
    const names=Object.keys(gestures)
    const cases=[demo,()=>({})].flatMap(source=>[30,60].flatMap(fps=>[.1,.2,.35,.8].map(at=>[source,fps,at])))
    for (const [source,fps,at] of cases) for (const [i,first] of names.entries()) {
        const second=names[(i+1)%names.length]
        const take=1+Math.round(at*fps)
        const {fastest,layer}=perform({fps,seconds:5,source,act(l,t,n) {
            if (n===1) l.motion({seq:1,id:'one',gesture:first,speed:1.5},t,map)
            if (n===take) {
                // Without an ease the start is as abrupt as a command can ask for.
                l.pose({seq:2,id:'two',values:{yaw:-1,pitch:1,roll:1,armR:-1,wristR:-1,handRVisible:0},
                    easeMs:at===.2?0:250},t,map)
                l.motion({seq:3,id:'three',gesture:second,speed:1.5},t,map)
            }
        }})
        // The demo itself, and a start without an ease, move one-sided channels faster than an agent's gesture.
        if (source===demo || at===.2) for (const key of absolute) delete fastest[key]
        smooth(fastest,first+' then '+second)
        assert.equal(layer.live(5),false)
    }
})

test('a layer value starts where the last command left it, also half way out and in motion',()=>{
    const layer=new AgentLayer(0)
    layer.pose({seq:1,id:'a',values:{yaw:.8,armL:.4},easeMs:200,holdMs:1000,releaseMs:400},0,map)
    const middle=layer.sample(.1,false)
    near(middle.weights.yaw,.5)
    near(middle.values.yaw,.8)
    near(layer.sample(.9,false).weights.yaw,1)
    const fading=layer.sample(1.2,false)
    near(fading.weights.yaw,.5)
    layer.pose({seq:2,id:'b',values:{yaw:-.4},easeMs:200},1.2,map)
    const taken=layer.sample(1.2,false)
    near(taken.weights.yaw,.5)
    near(taken.values.yaw,.8)
    assert.deepEqual(states(layer),[['a','settled',.2]])
    near(layer.sample(1.4,false).values.yaw,-.4)
    near(layer.sample(1.4,false).weights.yaw,1)
    // The other channel of the first command went on fading, so that command ended in its own time.
    assert.equal(layer.sample(1.4,false).weights.armL,undefined)
    assert.deepEqual(states(layer),[['a','ended',1.4],['b','settled',1.4]])
    // A pose that is under way carries its speed into the next command.
    layer.motion({seq:3,id:'c',keys:[{t:0,values:{roll:-1}},{t:1000,values:{roll:1},ease:'linear'}]},5,map)
    const before=[5.4,5.5].map(t=>layer.sample(t,false).values.roll)
    layer.pose({seq:4,id:'d',values:{roll:0},easeMs:500},5.5,map)
    near(layer.sample(5.5,false).values.roll,before[1])
    near((layer.sample(5.501,false).values.roll-before[1])/.001,(before[1]-before[0])/.1,.05)
    // A jump of a hold key is no speed to carry on with.
    layer.motion({seq:5,id:'e',keys:[{t:0,values:{pitch:0}},{t:500,values:{pitch:.5},ease:'hold'},
        {t:900,values:{pitch:.5}}]},8,map)
    layer.pose({seq:6,id:'f',values:{pitch:.5},easeMs:500},8.501,map)
    assert.ok(layer.sample(8.58,false).values.pitch<.8)
})

test('ownership goes to the newest command per channel; the last loss replaces, and timing is as asked',()=>{
    const layer=new AgentLayer(0)
    assert.deepEqual(layer.pose({seq:1,id:'look',look:{x:1,y:-.5}},10,map),
        {accepted:['gazeX','gazeY','yaw','pitch'],ignored:[],replaced:[]})
    assert.deepEqual(layer.owners(10.2).yaw,{id:'look',remainingMs:2800})
    // The eyes lead the head by 80 ms.
    let now=layer.sample(10.08,false)
    assert.ok(now.weights.gazeX>.2)
    assert.equal(now.weights.yaw,0)
    now=layer.sample(10.4,false)
    near(now.values.gazeX,.9)
    near(now.values.gazeY,-.45)
    near(now.values.yaw,.35)
    near(now.values.pitch,-.175)
    layer.motion({seq:2,id:'nod',gesture:'nod'},11,map)
    assert.equal(layer.owners(11).pitch.id,'nod')
    assert.equal(layer.owners(11).yaw.id,'look')
    const next={seq:3,id:'next',look:{x:0,y:0,head:0},values:{yaw:.1,pitch:0}}
    assert.deepEqual(layer.pose(next,11.1,map).replaced,['look','nod'])
    assert.deepEqual(states(layer),[['look','settled',10.33],['look','replaced',11.1],['nod','replaced',11.1]])
    layer.sample(14.2,false)
    assert.deepEqual(layer.owners(14.2),{})
    assert.ok(layer.live(14.2))
    layer.sample(14.5,false)
    assert.ok(!layer.live(14.5))
    assert.deepEqual(states(layer),[['next','settled',11.35],['next','ended',14.5]])
    // values win over look, and an eyes-only look leaves the head alone.
    const eyes={seq:4,id:'eyes',look:{x:1,y:0,head:0},values:{gazeX:-.3}}
    assert.deepEqual(layer.pose(eyes,20,map).accepted,['gazeX','gazeY'])
    near(layer.sample(21,false).values.gazeX,-.3)
})

test('release fades from the present pose and cancels; a pose that lets go returns to the live source',()=>{
    const live={yaw:.5,mouth:.3}
    const {frames,fastest,layer}=perform({seconds:3,source:()=>live,act(l,t,i) {
        if (i===1) {
            l.pose({seq:1,id:'hold',values:{yaw:-.7,mouth:.9},holdMs:60000},t,map)
            l.pose({seq:2,id:'other',values:{armL:.5},holdMs:60000},t,map)
        }
        if (i===60) l.release(['hold'],t,.25)
    }})
    smooth(fastest,'released')
    near(frames[58].yaw,-.7,.01)
    near(frames[58].mouth,.9,.01)
    near(frames[100].yaw,.5,.02)
    near(frames[100].mouth,.3,.02)
    near(frames.at(-1).armL,.5,.01)
    assert.deepEqual(states(layer),[['hold','settled',.267],['other','settled',.267],['hold','cancelled',1]])
    layer.release(null,3,.25)
    assert.deepEqual(states(layer),[['other','cancelled',3]])
    layer.sample(3.3,false)
    assert.ok(!layer.live(3.3))
    // A slow release does not draw out a movement that lets go already.
    layer.pose({seq:3,id:'late',values:{yaw:1},holdMs:1000,releaseMs:400},5,map)
    layer.release(null,6.2,3)
    assert.ok(!layer.live(6.41))
    // Even a release without a fade is limited until the source is caught up with.
    const abrupt=perform({seconds:1,source:()=>({yaw:1}),act:(l,t,i)=>
        i===1 && l.pose({seq:1,id:'x',values:{yaw:-1},easeMs:0,holdMs:300,releaseMs:0},t,map)})
    smooth(abrupt.fastest,'abrupt')
    near(abrupt.frames.at(-1).yaw,1,.001)
})

test('own keys keep their curves, wrap when repeated, and channels named later join from the present pose',()=>{
    const layer=new AgentLayer(0)
    const keys=[{t:0,values:{yaw:0}},{t:400,values:{yaw:.8,roll:.4},ease:'linear'},{t:600,values:{pitch:-.5},ease:'hold'},
        {t:1000,values:{yaw:0}}]
    layer.motion({seq:1,id:'k',keys,repeat:2,easeMs:0},0,map)
    const at=t=>layer.sample(t,false)
    near(at(.1).values.yaw,.2)
    near(at(.2).weights.roll,.5)
    near(at(.2).values.roll,.4)
    assert.equal(at(.599).weights.pitch,0)
    assert.equal(at(.6).weights.pitch,1)
    near(at(.7).values.yaw,.4)
    near(at(1.1).values.yaw,.2)
    near(at(1.9).weights.yaw,1)
    assert.deepEqual(states(layer),[])
    at(2.4)
    assert.deepEqual(states(layer),[['k','settled',2],['k','ended',2.4]])
    // One key is a pose that is reached before it is released.
    layer.motion({seq:2,id:'one',keys:[{t:0,values:{yaw:.5}}],easeMs:300},5,map)
    near(at(5.3).weights.yaw,1)
    assert.deepEqual(states(layer),[['one','settled',5.3]])
})

test('missing channels are skipped, and a performer without any refuses with a code',()=>{
    const layer=new AgentLayer(0),some={yaw:'1:0',gazeX:'2:0',eyeL:''}
    assert.deepEqual(layer.pose({seq:1,id:'a',look:{x:1,y:1},values:{eyeL:0}},0,some),
        {accepted:['gazeX','yaw'],ignored:['gazeY','pitch','eyeL'],replaced:[]})
    assert.throws(()=>layer.pose({seq:2,id:'b',values:{eyeL:0}},1,some),{code:'unmapped_channels'})
    assert.throws(()=>layer.motion({seq:3,id:'c',gesture:'nod'},1,some),{code:'unsupported_gesture'})
    assert.equal(layer.owners(1).yaw.id,'a')
    assert.deepEqual(supported(some),['shake','think','look_around'])
    assert.deepEqual(supported({shoulderL:'1:0',armR:'2:0'}),['wave'])
    assert.deepEqual(supported(map),Object.keys(gestures))
    const keys=gestureKeys('shake',2,.5,some)
    assert.deepEqual(keys.map(k=>k.t),[0,300,760,1200,1560,1920])
    assert.equal(keys[1].values.yaw,-.9)
    // Strength scales how far the eyes close, not how open they are, and never fades the hand.
    const bow=gestureKeys('bow',.5,1,map)[1].values,wave=gestureKeys('wave',.2,1,map)
    near(bow.eyeL,.65)
    assert.equal(wave.find(k=>k.values.handRVisible).t,200)
    near(wave.find(k=>k.t===520).values.armR,.16)
    // A model whose hand is always drawn does not lower it first.
    near(gestureKeys('wave',.2,1,{...map,handRVisible:''}).find(k=>k.t===300).values.armR,.16)
})

test('a waving hand rises from below: it is never half transparent for long, and never seen on its way down',()=>{
    for (const fps of [30,60]) for (const speed of [.5,1,2]) {
        const {frames}=perform({fps,seconds:16,act:(l,t,i)=>i===fps && l.motion({seq:1,id:'a',gesture:'wave',speed,repeat:2},t,map)})
        const ghost=frames.map(x=>x.handRVisible>.01 && x.handRVisible<.99),at=frames.findIndex(x=>x.handRVisible>.01)
        for (let i=0;i<ghost.length;i++)
            assert.ok(ghost.slice(i,i+Math.ceil(.1*fps)).some(x=>!x),fps+' fps, speed '+speed+': half transparent')
        assert.ok(frames[at].armR<-.35,'It appears at '+frames[at].armR)
        const up=frames.slice(at).findIndex(x=>x.armR>.7),low=Math.min(...frames.slice(at,at+up).map(x=>x.armR))
        assert.ok(up>0 && low>frames[at].armR-.2,'It is seen on its way from '+frames[at].armR+' to '+low)
        const gone=frames.findLastIndex(x=>x.handRVisible>.01)
        assert.ok(frames[gone].armR<-.3,'It leaves at '+frames[gone].armR)
        near(frames.at(-1).armR,0,.001)
    }
    // A hand that is up already waves from where it is.
    const {frames}=perform({seconds:3,act:(l,t,i)=>{
        if (i===1) l.pose({seq:1,id:'up',values:{handRVisible:1,armR:.8},holdMs:9000},t,map)
        if (i===60) l.motion({seq:2,id:'wave',gesture:'wave'},t,map)
    }})
    assert.ok(frames.slice(60,110).every(x=>x.handRVisible>.99 && x.armR>.5))
})

test('the surprised and the sad look do not draw the brows down and together, which reads as anger',()=>{
    assert.ok(presets.surprise.browL>.5 && presets.surprise.browR>.5 && presets.surprise.mouthRound>.5)
    assert.ok(presets.sad.browL>0 && presets.sad.browR>0 && presets.sad.smile<0)
})

test('idle life is never still for a second, differs per performer, repeats per seed and stays small',()=>{
    const record=seed=>{
        const layer=new AgentLayer(seed),out=[]
        for (let i=0;i<120*30;i++) out.push(layer.sample(1000+i/30,true))
        return out
    }
    const [a,b,again]=[0,1,0].map(record)
    assert.deepEqual(a,again)
    assert.notDeepEqual(a.at(-1),b.at(-1))
    for (const run of [a,b]) {
        for (let i=30;i<run.length-30;i+=10) {
            const span=key=>{
                const x=run.slice(i,i+30).map(s=>s.life[key])
                return Math.max(...x)-Math.min(...x)
            }
            assert.ok(Math.max(...['yaw','pitch','roll'].map(span))>.004,'still at '+i)
        }
        for (const [key,limit] of [['yaw',.05],['pitch',.035],['roll',.045],['gazeX',.12],['gazeY',.06]]) {
            const most=Math.max(...run.map(s=>Math.abs(s.life[key])))
            assert.ok(most<=limit && most>.5*limit,key+' '+most)
        }
        const closed=[]
        run.forEach((s,i)=>{if (s.blink<.5 && !(run[i-1].blink<.5)) closed.push(i/30)})
        const gaps=closed.slice(1).map((t,i)=>t-closed[i])
        assert.ok(closed.length>20 && closed.length<60)
        assert.ok(gaps.every(gap=>gap<7))
        assert.ok(new Set(gaps.map(gap=>gap.toFixed(1))).size>10)
    }
    // Both close their eyes at their own times.
    assert.ok(a.filter((s,i)=>s.blink<.5 && b[i].blink<.5).length<a.filter(s=>s.blink<.5).length/3)
})

test('life fades in, leaves held channels alone, keeps the held gaze alive and blinks over agent eyes',()=>{
    const {frames,fastest}=perform({seconds:20,life:true,settings:{blink:true},act:(l,t,i)=>
        i===1 && l.pose({seq:1,id:'a',look:{x:.5,y:.2},values:{eyeL:1,eyeR:1,yaw:.3},holdMs:18000},t,map)})
    smooth(fastest,'life')
    const held=frames.slice(60,1050)
    assert.ok(held.every(x=>Math.abs(x.yaw-.3)<1e-3))
    const gaze=held.map(x=>x.gazeX)
    assert.ok(Math.max(...gaze)-Math.min(...gaze)>.01)
    assert.ok(gaze.every(x=>Math.abs(x-.45)<=.0301))
    assert.ok(Math.max(...held.map(x=>x.roll))-Math.min(...held.map(x=>x.roll))>.02)
    assert.ok(held.filter(x=>x.eyeL<.2).length>5)
    // The blinks are those of the layer, not the regular ones every 4.1 s.
    for (const t of [2.6,6.7,10.8]) assert.ok(frames.slice(t*60-10,t*60+10).every(x=>x.eyeL>.9))
    const still=perform({seconds:10,settings:{blink:false},life:true,act:()=>{}})
    assert.ok(still.frames.every(x=>x.eyeL===1))
    const layer=new AgentLayer(0)
    layer.sample(0,false)
    assert.ok(Object.values(layer.sample(.01,true).life).every(x=>Math.abs(x)<1e-4))
})

test('automatic life needs an idle source and either no person or an agent that performed',()=>{
    const layer=new AgentLayer(0)
    assert.equal(layer.alive('auto','idle',false),false)
    assert.equal(layer.alive('auto','idle',true),true)
    assert.equal(layer.alive('auto','device',true),false)
    assert.equal(layer.alive('on','device',false),true)
    assert.equal(layer.alive('off','idle',true),false)
    layer.pose({seq:1,id:'a',values:{yaw:0}},0,map)
    assert.equal(layer.alive('auto','idle',false),true)
})

test('the source is scaled and centred, the agent is not; the body follows the merged head',()=>{
    const motion=new Motion()
    motion.calibrate({yaw:.4})
    const agent=(values,w)=>({values,weights:Object.fromEntries(Object.keys(values).map(key=>[key,w])),life:{}})
    const hold=(settings,raw={yaw:.6})=>{
        let pose
        for (let i=0;i<90;i++) pose=motion.sample((this_t+=1/30),raw,{...base,gain:2,...settings})
        return pose
    }
    let this_t=0
    near(hold({agent:agent({yaw:-.5},1)}).yaw,-.5,.001)
    near(hold({agent:agent({yaw:-.5},1)}).bodyX,-.21,.001)
    near(hold({agent:agent({yaw:-.5},.5)}).yaw,-.05,.001)
    near(hold({agent:agent({bodyX:.8},1)}).bodyX,.8,.001)
    near(hold({agent:agent({hair1:.7},1)}).hair1,.7,.001)
    // The lead makes up for the delay of a camera. An agent has none.
    const [plain,led]=[0,.08].map(prediction=>{
        const m=new Motion()
        return Array.from({length:30},(_,i)=>m.sample(i/60,{},{...base,prediction,agent:agent({yaw:i/30},1)}).yaw)
    })
    assert.deepEqual(led,plain)
    near(hold({agent:agent({},1)}).hair1,0,.001)
    // Lips: speech over a pose over the source.
    const voice={mouth:.2,width:-.6,roundness:.3,smile:-.1,weights:{A:.4}}
    const lips=agent({mouth:.9,mouthWidth:.5,vowelA:.8,smile:.5},1)
    near(hold({agent:lips},{mouth:.1}).mouth,.9,.001)
    const said=hold({agent:lips,voice,mouthOwner:'say'},{mouth:.1})
    for (const [key,x] of [['mouth',.2],['mouthWidth',-.6],['vowelA',.4],['smile',.4]]) near(said[key],x,.001)
    near(hold({agent:lips,audio:.35},{mouth:.1}).mouth,.35,.001)
})
