import assert from 'node:assert/strict'
import test from 'node:test'
import {Motion,mapPose,bindings,springDefaults} from './motion.js'
import {PerformanceMix,ranges,expression,mix,profile,restore} from './performance.js'

function actor() {
    const params=['ParamEyeLOpen','ParamMouthOpenY','ParamCheek','ParamMouthForm','Arm','ParamMouthWidth',
        'ParamMouthRound','Hair2','ParamMouthA','ParamCloth'].map((name,i)=>({
        uuid:i+1,name,min:[-1,-1],max:[1,1],defaults:[0,0],is_vec2:i===4,
    }))
    for (const i of [0,1,2,6,8]) params[i].min[0]=0
    const clips={Wave:{length:40,dt:.025,targets:['5:0','5:1','2:0'],nodes:{15:'Badge'}}}
    const model={profile:'x',params,clips}
    const options={...Object.fromEntries(Object.entries(ranges).map(([k,v])=>[k,v[3]])),
        spring:true,blink:true,life:'auto'}
    return {model,performance:new PerformanceMix(model),motion:new Motion(),map:bindings(params),options}
}
const near=(x,y)=>assert.ok(Math.abs(x-y)<.00001,x+' != '+y)
const blush={name:'ほほ',mode:'replace',values:{'3:0':.8,'5:1':.25},fade:.2}
const wave={name:'Wave left',clip:'Wave',weight:.8,mode:'add',fade:.2,targets:['5:0'],nodes:[15],loop:false}

test('an interrupted crossfade remains continuous, leaves speech alone and releases to live tracking',()=>{
    const {performance:p,model,map}=actor()
    p.expressions=[expression(model,blush),expression(model,{name:'lift',mode:'add',fade:.2,values:{'3:0':.4}})]
    const sample=(t,cheek=.2)=>p.apply({2:[.92,0],3:[cheek,0],5:[-.9,-.1]},t)
    p.select('ほほ',0,map)
    near(sample(.1)[3][0],.5)
    near(sample(.2)[5][0],-.9)
    near(sample(.2)[5][1],.25)
    p.select('lift',.2,map)
    near(sample(.3)[3][0],.7)
    const before=sample(.33)
    p.select('neutral',.33,map)
    assert.deepEqual(sample(.33),before)
    assert.deepEqual(sample(1),{2:[.92,0],3:[.2,0],5:[-.9,-.1]})
    p.select('wink',2,map)
    assert.equal(sample(3)[1][0],0)
    assert.equal(sample(3)[2][0],.92)
    p.select('lift',4,map)
    near(sample(5,.8)[3][0],1)
})

test('editing the active expression fades between definitions even when the name stays the same',()=>{
    const {performance:p,model,map}=actor()
    const item=value=>expression(model,{...blush,fade:1,values:{'3:0':value}})
    const sample=t=>p.apply({3:[.2,0]},t)[3][0]
    p.expressions=[item(.92)]
    p.select(blush.name,0,map)
    near(sample(1),.92)
    p.expressions[0]=item(.08)
    p.select(blush.name,1,map)
    near(sample(1.001),.92)
    near(sample(1.5),.5)
    p.select(blush.name,1.5,map)
    near(sample(1.5),.5)
    near(sample(2.5),.08)
    assert.equal(p.fading.length,1)
})

test('cue masks, eased first and last frames, loops and the four-clip limit are per actor',()=>{
    const {performance:p,model}=actor()
    p.mixes=[mix(model,wave),...Array.from({length:5},(_,i)=>mix(model,{...wave,name:'Loop '+i,loop:true}))]
    assert.ok(p.play(wave.name,2))
    assert.equal(p.layers(2)[0].weight,0)
    const layer=p.layers(2.1)[0]
    assert.deepEqual(layer.targets,['5:0'])
    assert.deepEqual(layer.nodes,[15])
    near(layer.weight,.4)
    near(layer.frame,4)
    near(p.layers(2.9)[0].weight,.4)
    assert.deepEqual(p.layers(3),[])
    for (let i=0;i<4;i++) assert.ok(p.play('Loop '+i,3))
    assert.ok(!p.play('Loop 4',4))
    near(p.layers(5.125)[0].frame,5)
    p.stop('Loop 0',6)
    near(p.layers(6.1)[0].weight,.4)
    assert.equal(p.layers(6.3).length,3)
    assert.equal(actor().performance.layers(6.3).length,0)
    assert.throws(()=>mix(model,{...wave,targets:['1:0']}))
    assert.throws(()=>mix(model,{...wave,nodes:[55]}))
})

test('canceling a gesture during fade-in never increases its strength and a replay restarts',()=>{
    const {performance:p,model}=actor()
    p.mixes=[mix(model,{...wave,loop:true,fade:1.4})]
    p.play(wave.name,0)
    const early=p.layers(.06)[0].weight
    p.stop(wave.name,.06)
    assert.ok(p.layers(.25)[0].weight<early)
    assert.ok(p.play(wave.name,.26))
    assert.equal(p.layers(.26)[0].weight,0)
    near(p.layers(.76)[0].weight,.8)
})

test('a voice maps to signed and absolute controls and gives the face back on signal loss',()=>{
    const {motion:m,options,map,model,performance:p}=actor()
    const voice={mouth:.8,width:-.6,roundness:.95,smile:-.4,weights:{A:.9}}
    const device={waveform:()=>new Float32Array(2048)}
    p.speech='vowels'
    p.voice.sample=()=>voice
    const settings={...options,...p.microphone(device,12)}
    assert.equal(p.reading,voice)
    let pose
    for (let i=0;i<30;i++) pose=m.sample(i/30,{mouth:.15,smile:.2},settings)
    const values=mapPose(pose,map,model.params)
    for (const [key,val] of [[2,.8],[4,-.2],[6,-.6],[7,.95],[9,.9]]) near(values[key][0],val)
    for (let i=30;i<60;i++) pose=m.sample(i/30,{mouth:.15},{...options,...p.microphone(null,12)})
    assert.equal(p.reading,undefined)
    near(pose.mouth,.15)
    near(pose.mouthRound,0)
})

test('chained springs converge at variable cadence and respect live overrides',()=>{
    const {motion:m,options,performance:p}=actor()
    p.strands.hairLeft.strength=-1.5
    const settings={...options,strands:p.strands}
    m.sample(0,{},settings)
    let t=.1
    const pose=m.sample(t,{yaw:1,roll:.95,bodyX:.85},settings)
    assert.ok(pose.hair1<0 && pose.hairLeft>0 && pose.cloth<0)
    assert.notEqual(pose.hairRight,pose.hairLeft)
    for (let i=0;i<300;i++) {
        t+=i%2?.011:.09
        const state=m.sample(t,{},settings)
        assert.ok(Object.values(state).every(x=>Math.abs(x)<=1))
    }
    for (const key of Object.keys(springDefaults)) near(m.state[key],0)
    m.sample(t+.05,{hair2:.9},settings)
    assert.ok(m.state.hair2>.1)
    m.reset()
    near(m.sample(0,{},settings).hair2,0)
})

test('a versioned profile restores a whole performance or nothing and upgrades earlier maps',()=>{
    const a=actor(),b=actor()
    a.performance.expressions.push(expression(a.model,blush))
    a.performance.mixes.push(mix(a.model,wave))
    a.performance.strands.cloth.damping=.88
    a.performance.speech='vowels'
    a.motion.calibrate({yaw:.125,pitch:1.5})
    const saved=JSON.parse(profile(a))
    restore(b,saved)
    assert.deepEqual(JSON.parse(profile(b)),saved)
    const before=profile(b)
    for (const corrupt of [
        x=>x.options.life='always',x=>delete x.performance.strands.cloth,x=>x.performance.expressions[0]=null,
        x=>delete x.performance,x=>x.map.yaw=5,
        x=>x.performance.strands.hair1.source='hairLeft',
        x=>x.performance.expressions[0].values['1:1']=1,
        x=>x.performance.voice.gate=0,
        x=>x.performance.mixes[0].clip='Unknown',
        x=>x.performance.mixes.push(wave),
        x=>x.performance.fade=Infinity,
        x=>x.origin.pitch=3.1,x=>x.options.gain=null,x=>x.map.hair2='9:1',x=>x.profile='z',
    ]) {
        const copy=structuredClone(saved)
        corrupt(copy)
        assert.throws(()=>restore(b,copy),{code:copy.profile==='z'?'different_model':'file_refused'})
        assert.equal(profile(b),before)
    }
    assert.throws(()=>restore(b,null),{code:'file_refused'})
    // Profiles from before idle life get its default.
    b.options.life='off'
    const older=structuredClone(saved)
    delete older.options.life
    restore(b,older)
    assert.equal(b.options.life,'auto')
    saved.version=1
    delete saved.performance
    delete saved.map.mouthWidth
    saved.map.mouth=''
    restore(b,saved)
    assert.equal(b.map.mouthWidth,'6:0')
    assert.equal(b.map.mouth,'')
    near(b.motion.origin.yaw,.125)
    assert.equal(b.performance.speech,'level')
    saved.map.mouth='6:0'
    restore(b,saved)
    assert.equal(b.map.mouth,'6:0')
    assert.ok(!b.map.mouthWidth)
    const pose=mapPose({mouth:.9,mouthWidth:0},b.map,b.model.params)
    near(pose[6][0],.8)
    b.map.mouth='2:0'
    const migrated=JSON.parse(profile(b))
    restore(b,migrated)
    assert.equal(b.map.mouthWidth,'')
})

test('live settings are replaced as a whole or not at all, and each fault has a code and a reason',()=>{
    const {performance:p,model}=actor()
    p.expressions=[expression(model,blush)]
    p.mixes=[mix(model,wave)]
    const before=JSON.stringify(p.settings()),full=()=>structuredClone(p.settings())
    for (const [code,text,patch] of [
        ['invalid_argument',/cloth/,{strands:{...full().strands,cloth:{...springDefaults.cloth,damping:9}}}],
        ['invalid_argument',/ParamCheek/,{expressions:[{...blush,values:{'3:0':2}}]}],
        ['unknown_name',/axis/,{expressions:[{...blush,values:{'33:0':0}}]}],
        ['unknown_name',/clip/,{mixes:[{...wave,clip:'Gone'}]}],
        ['limit_reached',/16/,{mixes:Array.from({length:17},(_,i)=>({...wave,name:'w'+i}))}],
        ['invalid_argument',/same name/,{mixes:[wave,wave]}],
        ['invalid_argument',/voice/,{voice:{version:1}}],
        ['invalid_argument',/driver/,{speech:'loud'}],
    ]) {
        // The rest of the patch is valid and new, and must not get in either.
        const strands={...springDefaults,hair1:{...springDefaults.hair1,strength:-1}}
        assert.throws(()=>p.load({...full(),fade:2,strands,...patch}),{code,message:text})
        assert.equal(JSON.stringify(p.settings()),before)
    }
    p.load({...full(),speech:'vowels',fade:1})
    assert.equal(p.speech,'vowels')
    assert.deepEqual(p.expressions,[{...blush}])
})

test('speech and a pose of the lips take them from a replacing expression, and set eyes still blink',()=>{
    const {motion,performance:p,options,model,map}=actor()
    p.expressions=[expression(model,{name:'add',mode:'add',fade:0,values:{'2:0':.5}})]
    let t=0,last
    const frame=settings=>{
        t+=1/60
        const pose=motion.sample(t,{},{...options,blink:false,...settings})
        const values=p.apply(mapPose(pose,map,model.params),t,map,motion)
        const now={eye:values[1][0],mouth:values[2][0],smile:values[4][0]}
        const step=last?Math.abs(now.mouth-last.mouth)*60:0
        last=now
        return {...now,step}
    }
    const settle=(settings,n=90)=>{
        let out,step=0
        for (let i=0;i<n;i++) {
            out=frame(settings)
            step=Math.max(step,out.step)
        }
        return {...out,step}
    }
    p.select('surprise',0,map)
    near(settle({}).mouth,.92)
    const closed={mouth:0,width:0,roundness:0,smile:0,weights:{}}
    const said=settle({voice:closed,mouthOwner:'say'})
    near(said.mouth,0)
    near(said.smile,-.6)
    assert.ok(said.step<12,'the mouth snapped at '+said.step)
    near(settle({}).mouth,.92)
    // A microphone leaves the expression as it is today.
    near(settle({voice:closed}).mouth,.92)
    const pose=w=>({agent:{values:{mouth:.3},weights:{mouth:w},life:{}}})
    near(settle(pose(1)).mouth,.3)
    near(settle(pose(.5)).mouth,.15+.5*(.92-.15))
    near(settle({audio:.2,...pose(1)}).mouth,.92)
    p.select('add',t,map)
    near(settle(pose(1)).mouth,.8)

    p.select('surprise',t,map)
    settle({})
    const lowest=n=>Math.min(...Array.from({length:n},()=>frame({blink:true}).eye))
    const least=lowest(60*4.2)
    assert.ok(least<.2,'set eyes stay open: '+least)
    near(settle({}).eye,1)
    p.select('wink',t,map)
    near(settle({}).eye,0)
})
