import assert from 'node:assert/strict'
import test from 'node:test'
import {channelCount,packMotion,unpackMotion} from './remote_motion.js'
import {bindings,mapPose} from './motion.js'
import {PerformanceMix} from './performance.js'
import {iceSettings} from './guest.js'

const axis=(uuid,name,min,mid,max)=>({uuid,name,min:[min,0],defaults:[mid,0],max:[max,1]})
function actor(params) {
    return {model:{params,clips:{},profile:'private name'},map:bindings(params)}
}

test('a normalized signed motion sample crosses differently named and asymmetric rigs',()=>{
    const src=actor([axis(20,'ParamAngleX',-60,-10,30),axis(21,'ParamMouthOpenY',-3,0,1),
        axis(22,'ParamEyeROpen',0,1,2)])
    const dst=actor([axis(1,'Face::Turn X',-15,5,35),axis(2,'ParamMouthOpenY',2,2,8),
        axis(3,'ParamEyeROpen',0,1,1),axis(4,'ParamEyeLOpen',0,1,1),axis(5,'ParamIndexL',0,0,1)])
    const values={20:[10],21:[-2],22:[0],9999:[99],name:'Private file'}
    const packet=packMotion(src,values)
    assert.equal(channelCount,62)
    assert.equal(packet.byteLength,124)
    const mapped=unpackMotion(dst,packet)
    assert.ok(Math.abs(mapped[1][0]-20)<.001)
    assert.ok(Math.abs(mapped[2][0]-3.5)<.001)
    assert.equal(mapped[3][0],0)
    assert.equal(mapped[4][0],1)
    assert.equal(mapped[5][0],0)
    assert.equal(mapped[9999],undefined)
    values[20][0]=-35
    assert.ok(Math.abs(unpackMotion(dst,packMotion(src,values))[1][0]+5)<.001)
})

test('expressions travel with mapped controls, unbound axes are neutral and pinch applies once',()=>{
    const slot=actor([axis(6,'ParamMouthForm',-1,0,1),axis(7,'ParamPinchL',0,0,1),
        axis(8,'ParamIndexL',0,0,1),axis(9,'ParamAngleY',-30,0,30)])
    const mix=new PerformanceMix(slot.model)
    const pose=mapPose({indexL:.8,pinchL:.5,pitch:1,smile:-.8},slot.map,slot.model.params)
    mix.select('smile',0,slot.map)
    const values=mix.apply(pose,2)
    const host=actor(slot.model.params)
    slot.map.pitch=''
    const received=unpackMotion(host,packMotion(slot,values))
    assert.equal(received[6][0],1)
    assert.ok(Math.abs(received[7][0]-.5)<.001)
    assert.ok(Math.abs(received[8][0]-.4)<.001)
    assert.equal(received[9][0],0)
    assert.equal(values[9][0],30)
})

test('VEC2 bindings retain independent yaw and pitch without passing the source axes or values',()=>{
    const sender=actor([{name:'Face::Yaw-Pitch',is_vec2:true,uuid:17,min:[-1,-1],max:[1,1],defaults:[0,0]}])
    const receiver=actor([axis(51,'ParamAngleX',-30,0,30),axis(52,'ParamAngleY',-20,0,20)])
    const values=unpackMotion(receiver,packMotion(sender,{17:[.3,-.6]}))
    assert.ok(Math.abs(values[51][0]-9)<.001)
    assert.ok(Math.abs(values[52][0]+12)<.001)
    const bad=unpackMotion(receiver,packMotion(sender,{17:[NaN,Infinity]}))
    assert.deepEqual(bad,{51:[0,0],52:[0,0]})
})

test('network service is opt-in and relay-only requires explicit TURN credentials',()=>{
    assert.deepEqual(iceSettings('','','',false),{iceServers:[]})
    assert.deepEqual(iceSettings('stun:example.invalid:3478','','',false),
        {iceServers:[{urls:'stun:example.invalid:3478'}],iceTransportPolicy:'all'})
    const relay=iceSettings('turns:[::1]:5349?transport=tcp','guest','local proof',true)
    assert.deepEqual(relay,{iceServers:[{urls:'turns:[::1]:5349?transport=tcp',username:'guest',
        credential:'local proof'}],iceTransportPolicy:'relay'})
    for (const input of [['','','',true],['stun:host','','',true],['turn:host','','',false],
        ['turns:host','guest','',true],['rtmp://host/live','','',false],['stun:host:70000','','',false],
        ['turn:guest@host','guest','secret',false],['stun:host:0','','',false]]) {
        assert.throws(()=>iceSettings(...input))
    }
})
