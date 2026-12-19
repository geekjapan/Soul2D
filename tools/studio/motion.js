import {limbChannels,limbAbsolute} from './hands.js'

// Channel units are fractions of the available travel from the calibrated rest pose.
export const channels = {
    yaw: 'ParamAngleX', pitch: 'ParamAngleY', roll: 'ParamAngleZ',
    gazeX: 'ParamEyeBallX', gazeY: 'ParamEyeBallY', eyeL: 'ParamEyeLOpen', eyeR: 'ParamEyeROpen',
    browL: 'ParamBrowLForm', browR: 'ParamBrowRForm', mouth: 'ParamMouthOpenY', smile: 'ParamMouthForm',
    mouthWidth:'ParamMouthWidth', mouthRound:'ParamMouthRound', cheek:'ParamCheek',
    mouthLeft:'ParamMouthLeft', mouthRight:'ParamMouthRight',
    vowelA:'ParamMouthA', vowelI:'ParamMouthI', vowelU:'ParamMouthU', vowelE:'ParamMouthE', vowelO:'ParamMouthO',
    bodyX: 'ParamBodyAngleX', bodyY: 'ParamBodyAngleY', bodyZ: 'ParamBodyAngleZ',
    breath: 'ParamBreath', hair1: 'Hair1', hair2: 'Hair2',
    hairLeft:'ParamHairSideL', hairRight:'ParamHairSideR', cloth:'ParamCloth',
    handL: 'ParamHandLOpen', handR: 'ParamHandROpen', handLX: 'ParamHandLX', handLY: 'ParamHandLY',
    handRX: 'ParamHandRX', handRY: 'ParamHandRY',
    ...limbChannels,
}
export const presets = {
    neutral: {}, smile: {smile: 1, browL: .5, browR: .5, cheek:.5},
    surprise: {eyeL: 1, eyeR: 1, smile: -.6, mouth: .92, browL: -1, browR: -1},
    sad: {smile: -1, browL: -.9, browR: -.9, pitch: -.35},
    wink: {eyeL: 0, eyeR: 1, smile: 1, roll: .42, cheek:.8, mouthLeft:.68},
}
export const clamp = (x, lo=-1, hi=1) => Math.min(hi, Math.max(lo, x))
export const absolute = new Set(['eyeL','eyeR','mouth','breath','handL','handR','mouthRound','cheek',
    'vowelA','vowelI','vowelU','vowelE','vowelO',...limbAbsolute])
const axes = ['yaw','pitch','roll','gazeX','gazeY','bodyX','bodyY','bodyZ']
const targets = {yaw:['Face::Turn X','Face::Yaw-Pitch'],pitch:['Face::Yaw-Pitch'],roll:['Face::Roll'],
    bodyX:['Body::Yaw-Pitch'],bodyY:['Body::Yaw-Pitch'],bodyZ:['Body::Roll'],hair1:['Hair::Sway','ParamHairFront']}
export function bindings(params) {
    const out = {}
    for (const [name, standard] of Object.entries(channels)) {
        const p = params.find(p=>p.name===standard) || params.find(p=>targets[name]?.includes(p.name))
        if (p) out[name] = p.uuid + ':' + (p.is_vec2 && ['pitch','bodyY'].includes(name) ? 1 : 0)
    }
    return out
}
export function mapPose(pose, mapping, params, applyPinch=true) {
    const values = {}
    for (const name of Object.keys(channels)) {
        if (!mapping[name] || !Number.isFinite(pose[name])) continue
        const [id, axis] = mapping[name].split(':').map(Number)
        const p = params.find(p=>p.uuid===id)
        if (!p || (axis!==0 && !(p.is_vec2 && axis===1))) continue
        const lo = p.min[axis], hi = p.max[axis], mid = p.defaults[axis]
        let x = clamp(pose[name])
        if (applyPinch && /^(thumb|index|hand)[LR]$/.test(name)) {
            const pinch='pinch'+name.at(-1)
            if (mapping[pinch] && Number.isFinite(pose[pinch])) x*=1-clamp(pose[pinch],0,1)
        }
        const raw = absolute.has(name) ? lo+Math.max(0,x)*(hi-lo) : mid+x*(x<0 ? mid-lo : hi-mid)
        values[id] ??= p.defaults.slice()
        values[id][axis] = clamp(raw,lo,hi)
    }
    return values
}
export function demo(t) {
    const s = Math.sin
    const lift=clamp(Math.min(t%8-1,5-t%8)*3,0,1)
    const curl=i=>clamp(.62+.63*s((t-i*.12)*4),0,1)
    return {yaw:.83*s(2*t), pitch:.48*s(3.7*t), roll:.58*s(2.3*t), gazeX:.7*s(3*t),
        gazeY:.45*s(4*t), eyeL:t%6>4.9 && t%6<5.4 ? 0:1, eyeR:1,
        smile:.75*s(1.4*t), mouth:.8*Math.max(0,s(14*t)), browL:.7*s(t), browR:.7*s(t),
        bodyX:.55*s(1.9*t), bodyY:.32*s(3.7*t), bodyZ:.55*s(2.3*t),
        handL:.5+.5*s(t),handR:.5-.5*s(t),handLVisible:lift,armL:.78*lift,elbowL:.44*lift,
        wristL:.38*s(5*t),shoulderL:.27*lift,thumbL:.32*curl(0),indexL:.27*curl(1),middleL:.35*curl(2),
        ringL:curl(3),littleL:curl(4)}
}

export const springDefaults={
    hair1:{source:'head',frequency:2.25,damping:.68,strength:1},
    hair2:{source:'hair1',frequency:1.6,damping:.68,strength:1},
    hairLeft:{source:'hair1',frequency:1.85,damping:.62,strength:.75},
    hairRight:{source:'hair2',frequency:1.4,damping:.7,strength:.8},
    cloth:{source:'body',frequency:1.2,damping:.75,strength:1},
}
export function springSources(key) {
    const keys=Object.keys(springDefaults)
    return ['head','body','yaw','pitch','roll',...keys.slice(0,keys.indexOf(key))]
}

export class Motion {
    constructor() {
        this.origin = {}
        this.reset()
    }
    reset() {
        this.state = {eyeL:1,eyeR:1}
        this.strands = {}
        this.prev = {}
        this.previous = {}
        this.last = undefined
    }
    calibrate(values) {
        this.origin = Object.fromEntries(axes.map(k=>[k,values[k]??0]))
        this.reset()
    }
    sample(t, raw, settings) {
        const dt = clamp(t-(this.last??t-.016), .001, .1)
        this.last = t
        const target = {...raw}
        const phase = t%4.1
        const blink = settings.blink ? clamp(Math.abs(phase-2.6)*11,0,1) : 1
        target.eyeL = Math.min(blink,raw.eyeL??1)
        target.eyeR = Math.min(blink,raw.eyeR??1)
        target.breath ??= .5-.5*Math.cos(t*2.35)
        for (const k of axes) target[k] = Number.isFinite(raw[k]) ? (raw[k]-(this.origin[k]||0))*settings.gain : 0
        target.bodyX = Number.isFinite(raw.bodyX) ? target.bodyX : .42*target.yaw
        target.bodyZ = Number.isFinite(raw.bodyZ) ? target.bodyZ : .55*target.roll
        if (Number.isFinite(settings.audio)) target.mouth = settings.audio
        if (settings.voice) {
            const {mouth,width,roundness,weights,smile}=settings.voice
            Object.assign(target,{mouth,mouthWidth:width,mouthRound:roundness,smile:clamp((raw.smile||0)+smile)})
            for (const [letter,value] of Object.entries(weights)) target['vowel'+letter]=value
        }
        for (const key of Object.keys(channels)) {
            const now = Number.isFinite(target[key]) ? clamp(target[key]) : 0
            const tau = key==='eyeL' || key==='eyeR' || key.startsWith('mouth') || key.startsWith('vowel')
                ? .018 : settings.smoothing
            const lead = axes.includes(key) ? clamp((now-(this.previous[key]??now))/dt*settings.prediction,-.18,.18) : 0
            this.previous[key] = now
            const old = this.state[key]??0
            this.state[key] = clamp(old+(now+lead-old)*(1-Math.exp(-dt/Math.max(.001,tau))))
        }
        if (settings.spring) this.secondary(dt,raw,settings.strands??springDefaults)
        else {this.strands={};this.prev={}}
        return {...this.state}
    }
    secondary(dt,raw,strands) {
        const {yaw,pitch,roll,bodyX,bodyZ}=this.state
        const drive={head:roll+.35*yaw,body:bodyZ+.45*bodyX,yaw,pitch,roll}
        const n=Math.ceil(dt*180),step=dt/n
        for (const key of Object.keys(springDefaults)) {
            const {source,frequency,damping,strength}=strands[key]
            const force=Object.hasOwn(drive,source)
                ? clamp(((this.prev[source]??drive[source])-drive[source])*.26/dt) : this.state[source]
            const strand=this.strands[key]??={x:0,v:0}
            const w=2*Math.PI*frequency
            for (let j=0;j<n;j++) {
                strand.v+=(w*w*(force*strength-strand.x)-2*damping*w*strand.v)*step
                strand.x+=strand.v*step
            }
            if (!Number.isFinite(raw[key])) this.state[key]=clamp(strand.x)
        }
        this.prev=drive
    }
}
