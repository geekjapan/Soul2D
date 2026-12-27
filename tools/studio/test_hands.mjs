import assert from 'node:assert/strict'
import test from 'node:test'
import {Capture,signals} from './camera.js'
import {Gesture,gestureNames} from './hands.js'
import {bindings,mapPose,Motion} from './motion.js'

const point=(x,y,z=0)=>({x,y,z,visibility:1})
const digits=['thumb','index','middle','ring','little']

function hand(side,closed=[]) {
    const points=[point(.5,.75)]
    for (const [i,finger] of digits.entries()) {
        const x=i===0 ? .32 : .5+(i-2)*.055
        points.push(point(x,.55),point(x,.45))
        if (closed.includes(finger)) points.push(point(x,.45,-.07),point(x,.52,-.07))
        else points.push(point(x,.38),point(x,.31))
    }
    return {points,side}
}

function body() {
    const pose=Array(33)
    pose[11]=point(.65,.4)
    pose[12]=point(.35,.5)
    pose[13]=point(.8,.4)
    pose[14]=point(.35,.65)
    pose[15]=point(.95,.4)
    pose[16]=point(.2,.65)
    pose[23]=point(.65,.8)
    pose[24]=point(.45,.8)
    return pose
}

test('two shoulders and the palm give body and hand places in picture directions',()=>{
    const sample=hand('Right')
    assert.deepEqual(signals({pose:[point(.25,.5),point(.5,.75)]}),{bodyX:-.5,bodyY:0,bodyZ:-1})
    const raw=signals({hands:[sample]})
    assert.equal(raw.handR,1)
    assert.equal(raw.handRX,0)
    assert.ok(Math.abs(raw.handRY+.1)<1e-6)
    assert.equal(raw.handL,undefined)
})

test('unmirrored hands keep each finger independent, including joints bent in depth',()=>{
    for (const finger of digits) {
        const left=hand('Left',[finger])
        const right=hand('Right',digits.filter(d=>d!==finger))
        const raw=signals({hands:[left,right]})
        assert.equal(raw.handLVisible,1)
        assert.equal(raw.handRVisible,1)
        for (const digit of digits) {
            assert.ok(raw[digit+(digit===finger?'L':'R')]>.8,digit)
            assert.ok(raw[digit+(digit===finger?'R':'L')]<.2,digit)
        }
    }
})

test('world landmarks drive bend and fingertip contact, screen space drives wrist rotation',()=>{
    const left=hand('Left')
    left.world=hand('Left',['middle']).points
    left.world[4]=left.world[8]
    left.points[0]=point(.7,.55)
    const right=hand('Right')
    right.points[0]=point(.3,.55)
    const raw=signals({hands:[left,right]})
    assert.equal(raw.wristL,-1)
    assert.equal(raw.wristR,1)
    assert.ok(raw.middleL>.8)
    assert.equal(raw.pinchL,1)
    assert.ok(raw.pinchR<.8)
})

test('a half bend stays intermediate when the palm turns in depth',()=>{
    const h=hand('Left')
    h.world=hand('Left').points
    h.world[11]=point(.5,.4,-.05)
    h.world[12]=point(.5,.4,-.12)
    const bent=signals({hands:[h]}).middleL
    assert.ok(bent>.4 && bent<.5)
    h.world=h.world.map(({x,y,z})=>point(x,z,-y))
    assert.ok(Math.abs(signals({hands:[h]}).middleL-bent)<1e-6)
})

test('duplicate labels choose one reliable hand without borrowing missing fingertips',()=>{
    const strong={...hand('Right',digits),score:.94},weak={...hand('Right'),score:.73}
    for (const p of strong.points) p.visibility=0
    strong.points[8].x=1.1
    for (const hands of [[strong,weak],[weak,strong]]) {
        const raw=signals({hands})
        assert.ok(raw.middleR>.8)
        assert.equal(raw.indexR,undefined)
        assert.equal(raw.handLVisible,undefined)
    }
})

test('arm lift, elbow flexion, hip shift, tilt and lean follow visible joints',()=>{
    const pose=body()
    const raw=signals({pose})
    assert.equal(raw.armL,0)
    assert.equal(raw.armR,-1)
    assert.ok(raw.shoulderL>raw.shoulderR)
    assert.ok(raw.elbowL<.01)
    assert.ok(raw.elbowR>.4 && raw.elbowR<.8)
    assert.ok(raw.hipX>0 && raw.leanX<0)
    assert.equal(raw.hipZ,0)
    const poseWorld=body()
    poseWorld[13]=point(.65,.25)
    poseWorld[15]=point(.65,.25,.15)
    poseWorld[23]=point(.65,.7,.15)
    poseWorld[24].z=.15
    const moved=signals({pose,poseWorld})
    assert.equal(moved.armL,1)
    assert.ok(moved.elbowL>.4 && moved.elbowL<.8)
    assert.ok(moved.hipZ<0 && moved.leanY>0)
})

test('the body and the hands go the way the person in the unmirrored picture goes',()=>{
    const moved=(from,change)=>(pose=>{for (const i of from) change(pose[i]);return pose})(body())
    const still=signals({pose:body()})
    const right=signals({pose:moved([11,12,23,24],p=>{p.x+=.1})})
    assert.ok(right.bodyX>still.bodyX && right.hipX>still.hipX)
    const leaning=signals({pose:moved([11,12],p=>{p.x+=.1})})
    assert.ok(leaning.leanX>still.leanX)
    const taller=signals({pose:moved([11,12],p=>{p.y-=.1})})
    assert.ok(taller.bodyY>still.bodyY && taller.shoulderL>still.shoulderL)
    const place=change=>{const h=hand('Left');h.points.forEach(change);return signals({hands:[h]})}
    const middle=place(()=>{})
    assert.ok(place(p=>{p.x+=.1}).handLX>middle.handLX)
    assert.ok(place(p=>{p.y-=.1}).handLY>middle.handLY)
    assert.ok(place((p,i)=>{if (i) p.x+=.1}).wristL>middle.wristL) // The wrist stays, the fingers go right.
})

test('occlusion drops only affected joints and malformed input produces no phantom poses',()=>{
    const pose=body()
    pose[13].visibility=.25
    pose[24].x=NaN
    const left=hand('Left')
    left.points[8].visibility=.2
    const raw=signals({pose,hands:[left,hand('Right')]})
    for (const key of ['armL','elbowL','leanX','leanY','hipX','hipZ','indexL','pinchL','handL'])
        assert.equal(raw[key],undefined,key)
    for (const key of ['elbowR','bodyX','middleL','handLVisible','indexR','handR'])
        assert.ok(Number.isFinite(raw[key]),key)
    assert.deepEqual(signals({pose:[null,{}],hands:[null,{},hand('unknown'),
        {points:Array(21).fill(point(.5,.5)),side:'Right'},{...hand('Left'),score:.35}]}),{})
    assert.deepEqual(signals({pose:{},hands:{}}),{})
    assert.deepEqual(signals({}),{})
})

test('bindings use the full range for each finger and elbow and the default for a neutral wrist',()=>{
    const names=['ParamThumb','ParamIndex','ParamMiddle','ParamRing','ParamLittle']
        .flatMap(name=>[name+'L',name+'R'])
    names.push('ParamElbowL','ParamWristR','ParamHandLVisible','ParamPinchR')
    const params=names.map((name,i)=>({name,uuid:i+1,min:[-4],max:[6],defaults:[2]}))
    const raw=signals({hands:[hand('Left',digits),hand('Right')]})
    const values=mapPose({...raw,elbowL:.5},bindings(params),params)
    assert.deepEqual(params.map(p=>values[p.uuid]?.[0]),[6,-4,6,-4,6,-4,6,-4,6,-4,1,2,6,-4])
})

test('a rigged pinch takes over index and thumb travel without suppressing the other fingers',()=>{
    const names=['ParamThumbL','ParamIndexL','ParamHandLOpen','ParamPinchL','ParamMiddleL','ParamIndexR']
    const params=names.map((name,i)=>({name,uuid:i+1,min:[0],max:[1],defaults:[0]}))
    const raw={thumbL:1,indexL:.8,handL:.6,pinchL:1,middleL:.45,indexR:.7}
    const values=mapPose(raw,bindings(params),params)
    assert.deepEqual(params.map(p=>values[p.uuid][0]),[0,0,0,1,.45,.7])
    const unbound=mapPose(raw,{...bindings(params),pinchL:''},params)
    assert.deepEqual(params.map(p=>unbound[p.uuid]?.[0]),[1,.8,.6,undefined,.45,.7])
    assert.equal(signals({hands:[hand('Left',digits)]}).pinchL,0)
})

const poses={open:[],fist:digits,peace:['ring','little'],point:['middle','ring','little'],pinch:[]}
function sample(name,side='L') {
    const h=hand(side==='L'?'Left':'Right',poses[name])
    if (name==='pinch') h.points[4]=h.points[8]
    return signals({hands:[h]})
}

test('motion smooths a brief loss, then relaxes the hand and reacquires it',()=>{
    const motion=new Motion(),raw=sample('fist')
    const settings={gain:1,prediction:0,smoothing:.06}
    let pose
    for (let i=0;i<30;i++) pose=motion.sample(i/50,raw,settings)
    assert.ok(pose.handLVisible>.99 && pose.thumbL>.99)
    pose=motion.sample(.6,{},settings)
    assert.ok(pose.handLVisible>0 && pose.handLVisible<.99)
    for (let i=31;i<60;i++) pose=motion.sample(i/50,{},settings)
    assert.ok(pose.handLVisible<.01 && pose.thumbL<.01)
    for (let i=60;i<90;i++) pose=motion.sample(i/50,sample('open'),settings)
    assert.ok(pose.handLVisible>.99 && pose.thumbL<.01)
})

test('each gesture holds before firing and stays latched for either hand',()=>{
    for (const name of Object.keys(poses)) {
        for (const side of ['L','R']) {
            const gesture=new Gesture(),raw=sample(name,side)
            assert.ok(gestureNames.includes(name+side))
            const edges=[0,.08,.22,.5,.7,1,1.3].map(t=>gesture.sample(t,raw))
            assert.deepEqual(edges,[null,null,name+side,null,null,null,null])
        }
    }
})

test('gestures tolerate a short dropout but require a fresh hold after release or stale input',()=>{
    const gesture=new Gesture(),raw=sample('peace','R')
    assert.equal(gesture.sample(0,raw),null)
    assert.equal(gesture.sample(.6,raw),null)
    assert.equal(gesture.sample(.8,raw),'peaceR')
    assert.equal(gesture.sample(.9,{}),null)
    for (const t of [.95,1.2,1.5]) assert.equal(gesture.sample(t,raw),null)
    assert.equal(gesture.sample(1.6,{}),null)
    assert.equal(gesture.sample(1.9,{}),null)
    assert.equal(gesture.sample(2,raw),null)
    assert.equal(gesture.sample(2.2,raw),'peaceR')
})

test('only linked gestures can claim the cooldown and reloading links preserves the latch',()=>{
    const gesture=new Gesture(),both={...sample('open'),...sample('point','R')}
    const links={pointR:'away'}
    assert.equal(gesture.sample(0,both,links),null)
    assert.equal(gesture.sample(.2,both,links),'pointR')
    for (let t=.3;t<1.3;t+=.1) assert.equal(gesture.sample(t,both,{...links,openL:'away'}),null)
    assert.equal(gesture.sample(1.4,{},links),null)
    assert.equal(gesture.sample(1.65,{},links),null)
    assert.equal(gesture.sample(1.7,both,links),null)
    assert.equal(gesture.sample(1.9,both,links),'pointR')
})

test('each actor has its own cooldown and the second hand can change while the first holds',()=>{
    const a=new Gesture(),b=new Gesture()
    const left=sample('fist'),both={...left,...sample('point','R')}
    assert.equal(a.sample(0,left),null)
    assert.equal(a.sample(.2,left),'fistL')
    assert.equal(a.sample(.21,both),null)
    assert.equal(b.sample(.21,left),null)
    assert.equal(a.sample(.43,both),null)
    assert.equal(b.sample(.43,left),'fistL')
    assert.equal(a.sample(.78,both),'pointR')
    assert.equal(a.sample(1.1,both),null)
})

test('losing one hand releases only its cue',()=>{
    const gesture=new Gesture(),right=sample('point','R'),both={...right,...sample('open')}
    const edges=[]
    for (let i=0;i<22;i++) {
        const edge=gesture.sample(i/10,i>=10 && i<=14 ? right : both)
        if (edge) edges.push(edge)
    }
    assert.deepEqual(edges,['openL','pointR','openL'])
})

test('partial or uncertain poses and single-frame noise cannot fire a cue',()=>{
    const raw=sample('open')
    for (const missing of [{indexL:undefined},{ringL:NaN},{middleL:.45},{handLVisible:0}]) {
        const gesture=new Gesture()
        const bad={...raw,...missing}
        assert.equal(gesture.sample(0,bad),null)
        assert.equal(gesture.sample(.25,bad),null)
    }
    const gesture=new Gesture()
    assert.equal(gesture.sample(.35,raw),null)
    assert.equal(gesture.sample(.4,{}),null)
    assert.equal(gesture.sample(.65,{}),null)
})

test('redrawing a cached frame cannot turn one camera sample into a held gesture',()=>{
    const capture=new Capture(()=>{}),gesture=new Gesture(),raw=sample('point')
    capture.body.stamp=100
    for (const t of [.12,.22,.34,.42]) assert.equal(gesture.sample(capture.gestureTime(t),raw),null)
    capture.body.stamp=400
    assert.equal(gesture.sample(capture.gestureTime(.45),raw),'pointL')
    assert.equal(capture.gestureTime(.85),.85)
})
