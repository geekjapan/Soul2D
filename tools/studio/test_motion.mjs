import assert from 'node:assert/strict'
import test from 'node:test'
import {Motion,bindings,channels,demo,mapPose,springDefaults} from './motion.js'
import {AgentLayer} from './agent_motion.js'

const base={gain:1,smoothing:.06,prediction:.015,blink:true,spring:true}

test('Iki auto-rig channels use the brow and hair controls when the standard names are absent',()=>{
    const params=['ParamBrowLY','ParamBrowRY','ParamHairSwayX','ParamHairSwayZ'].map((name,i)=>({
        uuid:i+1,name,min:[-2,0],max:[2,0],defaults:[0,0],
    }))
    const map=bindings(params)
    assert.deepEqual(mapPose({browL:1,browR:-1,hair1:.5,hair2:-.25},map,params),
        {1:[2,0],2:[-2,0],3:[1,0],4:[-.5,0]})
    assert.equal(bindings([...params,{name:'ParamBrowLForm',uuid:99}]).browL,'99:0')
})
const speech=t=>({mouth:.5+.4*Math.sin(9*t),width:Math.sin(5*t),roundness:.5+.5*Math.cos(6*t),smile:.6*Math.sin(5*t),
    weights:{A:.5+.5*Math.sin(3*t),O:.5-.5*Math.sin(3*t)}})
const everything=t=>Object.fromEntries(Object.keys(channels).map((key,i)=>[key,1.2*Math.sin(t*(1+i%7)+i)]))
// What each run feeds: the source values and the settings at time t.
const runs={
    demo:[t=>demo(t),()=>base],
    microphone:[t=>({yaw:Math.sin(3*t),roll:NaN}),()=>({...base,audio:.7,gain:2.5,smoothing:.2,prediction:.08})],
    vowels:[t=>({smile:.4,eyeL:.6,bodyX:Math.sin(t)}),t=>({...base,voice:speech(t),blink:false})],
    tracked:[everything,()=>({...base,strands:{...springDefaults,cloth:{source:'yaw',frequency:3,damping:.3,strength:-2}}})],
    plain:[everything,()=>({...base,spring:false})],
}
// For every channel, the sum of its values over 400 frames of uneven length, each times a varying factor.
function fingerprint([source,settings]) {
    const motion=new Motion(),sums={}
    motion.calibrate({yaw:.1,pitch:-.2,bodyX:.05})
    let t=3
    for (let i=0;i<400;i++) {
        t+=i%50===49?.2:i%3?.016:.034
        const pose=motion.sample(t,source(t),settings(t))
        for (const [key,x] of Object.entries(pose)) sums[key]=(sums[key]??0)+x*Math.sin(i*i)
    }
    return sums
}
// Recorded with motion.js of a11e5d1, before the agent layer existed. Channels that are not listed stay at 0.
const recorded={
    demo:{
        eyeL:-0.9829091, eyeR:3.5976595, yaw:-9.4464545, pitch:-1.3389873, roll:-1.2752276, gazeX:11.3786215,
        gazeY:-1.1220893, browL:-3.3078648, browR:-3.3078648, mouth:0.8744558, smile:-4.5836836, bodyX:-2.7168597,
        bodyY:-1.4449045, bodyZ:-1.2092675, breath:6.843048, hair1:5.3445542, hair2:4.7173895, hairLeft:3.8007167,
        hairRight:2.7239057, cloth:5.036847, handL:-0.2918371, handR:4.4336841, shoulderL:0.3753619, armL:1.0843789,
        elbowL:0.6117009, wristL:5.8815092, thumbL:0.2130081, indexL:-0.358335, middleL:-1.3839016, ringL:-5.1025877,
        littleL:-4.2312825, handLVisible:1.3902293,
    },
    microphone:{
        eyeL:3.5976595, eyeR:3.5976595, yaw:18.2988425, mouth:2.8772451, bodyX:14.7840444, breath:6.9064905,
        hair1:-2.4353591, hair2:-3.5399226, hairLeft:-2.6158032, hairRight:-3.1676195, cloth:-2.7656915,
    },
    vowels:{
        eyeL:2.5583619, eyeR:4.202502, mouth:1.2125966, smile:10.9433323, mouthWidth:18.3412001,
        mouthRound:-3.6707639, vowelA:10.1745482, vowelO:-6.0641981, bodyX:-4.5463229, breath:6.843048,
        cloth:-1.0029966,
    },
    tracked:{
        eyeL:14.8235571, eyeR:-2.6695479, yaw:-3.9537261, pitch:-13.2317458, roll:-9.6825114, gazeX:4.4972826,
        gazeY:-21.6139253, browL:5.4132912, browR:-5.1718116, mouth:-17.1617585, smile:-4.4497495,
        mouthWidth:-11.5254989, mouthRound:17.1551759, cheek:-7.8206045, mouthLeft:12.6385114, mouthRight:4.5365058,
        vowelA:-16.5153743, vowelI:-14.6166148, vowelU:5.0888967, vowelE:12.531761, vowelO:-10.4897272,
        bodyX:15.9105264, bodyY:11.2980177, bodyZ:-7.5253893, breath:-15.1976455, hair1:15.9598941, hair2:2.4817951,
        hairLeft:-9.5969777, hairRight:7.5157888, cloth:14.7202893, handL:3.4335419, handR:-8.6692217,
        handLX:20.696245, handLY:-9.4188558, handRX:-4.0557558, handRY:-1.4604053, leanX:9.0593235, leanY:14.8985545,
        hipX:0.5325769, hipZ:19.1339898, shoulderL:-15.5236778, armL:4.7631545, elbowL:-9.3641748, wristL:-1.3586437,
        thumbL:17.9243035, indexL:10.2418483, middleL:5.4459364, ringL:-16.3842187, littleL:10.071736,
        pinchL:-16.4282143, handLVisible:-8.1858672, shoulderR:12.3160582, armR:15.8562957, elbowR:-10.9655009,
        wristR:-7.4373721, thumbR:9.9873752, indexR:-11.1564521, middleR:-14.4155179, ringR:1.6104319,
        littleR:11.62074, pinchR:-19.8117594, handRVisible:5.0884912,
    },
    plain:{
        eyeL:14.8235571, eyeR:-2.6695479, yaw:-3.9537261, pitch:-13.2317458, roll:-9.6825114, gazeX:4.4972826,
        gazeY:-21.6139253, browL:5.4132912, browR:-5.1718116, mouth:-17.1617585, smile:-4.4497495,
        mouthWidth:-11.5254989, mouthRound:17.1551759, cheek:-7.8206045, mouthLeft:12.6385114, mouthRight:4.5365058,
        vowelA:-16.5153743, vowelI:-14.6166148, vowelU:5.0888967, vowelE:12.531761, vowelO:-10.4897272,
        bodyX:15.9105264, bodyY:11.2980177, bodyZ:-7.5253893, breath:-15.1976455, hair1:15.9598941, hair2:2.4817951,
        hairLeft:-9.5969777, hairRight:7.5157888, cloth:14.7202893, handL:3.4335419, handR:-8.6692217,
        handLX:20.696245, handLY:-9.4188558, handRX:-4.0557558, handRY:-1.4604053, leanX:9.0593235, leanY:14.8985545,
        hipX:0.5325769, hipZ:19.1339898, shoulderL:-15.5236778, armL:4.7631545, elbowL:-9.3641748, wristL:-1.3586437,
        thumbL:17.9243035, indexL:10.2418483, middleL:5.4459364, ringL:-16.3842187, littleL:10.071736,
        pinchL:-16.4282143, handLVisible:-8.1858672, shoulderR:12.3160582, armR:15.8562957, elbowR:-10.9655009,
        wristR:-7.4373721, thumbR:9.9873752, indexR:-11.1564521, middleR:-14.4155179, ringR:1.6104319,
        littleR:11.62074, pinchR:-19.8117594, handRVisible:5.0884912,
    },
}

test('without an agent, and with one that does nothing, every channel moves as it did before',()=>{
    const idle=([source,settings])=>{
        const agent=new AgentLayer(0)
        return [source,t=>({...settings(t),agent:agent.sample(t,false)})]
    }
    for (const [name,run] of Object.entries(runs)) for (const sums of [fingerprint(run),fingerprint(idle(run))]) {
        assert.deepEqual(Object.keys(sums).sort(),Object.keys(channels).sort())
        for (const [key,x] of Object.entries(sums))
            assert.ok(Math.abs(x-(recorded[name][key]??0))<1e-6,name+' '+key+': '+x+' != '+recorded[name][key])
    }
})

test('another source takes over from the present pose without a jump',()=>{
    for (const fps of [30,60]) {
        const motion=new Motion()
        let t=0,before
        const step=raw=>motion.sample(t+=1/fps,raw,base)
        for (let i=0;i<2*fps;i++) before=step({yaw:.9,roll:Math.sin(t*6),mouth:.8})
        motion.handover()
        let largest=0
        for (let i=0;i<fps;i++) {
            const pose=step({})
            for (const key of ['yaw','roll','bodyX','hair1','hair2','cloth'])
                largest=Math.max(largest,Math.abs(pose[key]-before[key])*fps)
            before=pose
        }
        assert.ok(largest<7,fps+' fps: '+largest+' units per second')
        assert.ok(Math.abs(before.yaw)<.01)
        assert.ok(before.mouth<.001)
        motion.reset()
        assert.equal(step({}).yaw,0)
    }
})
