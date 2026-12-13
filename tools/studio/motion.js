// Channel units are fractions of the available travel from the calibrated rest pose.
export const channels = {
    yaw: 'ParamAngleX', pitch: 'ParamAngleY', roll: 'ParamAngleZ',
    gazeX: 'ParamEyeBallX', gazeY: 'ParamEyeBallY', eyeL: 'ParamEyeLOpen', eyeR: 'ParamEyeROpen',
    browL: 'ParamBrowLForm', browR: 'ParamBrowRForm', mouth: 'ParamMouthOpenY', smile: 'ParamMouthForm',
    bodyX: 'ParamBodyAngleX', bodyY: 'ParamBodyAngleY', bodyZ: 'ParamBodyAngleZ',
    breath: 'ParamBreath', hair1: 'Hair1', hair2: 'Hair2',
    handL: 'ParamHandLOpen', handR: 'ParamHandROpen', handLX: 'ParamHandLX', handLY: 'ParamHandLY',
    handRX: 'ParamHandRX', handRY: 'ParamHandRY',
}
export const presets = {
    neutral: {}, smile: {smile: 1, browL: .5, browR: .5},
    surprise: {eyeL: 1, eyeR: 1, smile: -.6, mouth: .92, browL: -1, browR: -1},
    sad: {smile: -1, browL: -.9, browR: -.9, pitch: -.35},
    wink: {eyeL: 0, eyeR: 1, smile: 1, roll: .42},
}
export const clamp = (x, lo=-1, hi=1) => Math.min(hi, Math.max(lo, x))
const absolute = new Set(['eyeL','eyeR','mouth','breath','handL','handR'])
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
export function mapPose(pose, mapping, params) {
    const values = {}
    for (const name of Object.keys(channels)) {
        if (!mapping[name] || !Number.isFinite(pose[name])) continue
        const [id, axis] = mapping[name].split(':').map(Number)
        const p = params.find(p=>p.uuid===id)
        if (!p || (axis!==0 && !(p.is_vec2 && axis===1))) continue
        const x = clamp(pose[name]), lo = p.min[axis], hi = p.max[axis], mid = p.defaults[axis]
        const raw = absolute.has(name) ? lo+Math.max(0,x)*(hi-lo) : mid+x*(x<0 ? mid-lo : hi-mid)
        values[id] ??= p.defaults.slice()
        values[id][axis] = clamp(raw,lo,hi)
    }
    return values
}
export function demo(t) {
    const s = Math.sin
    return {yaw:.83*s(2*t), pitch:.48*s(3.7*t), roll:.58*s(2.3*t), gazeX:.7*s(3*t),
        gazeY:.45*s(4*t), eyeL:t%6>4.9 && t%6<5.4 ? 0:1, eyeR:1,
        smile:.75*s(1.4*t), mouth:.8*Math.max(0,s(14*t)), browL:.7*s(t), browR:.7*s(t),
        bodyX:.55*s(1.9*t), bodyY:.32*s(3.7*t), bodyZ:.55*s(2.3*t),
        handL:.5+.5*s(t),handR:.5-.5*s(t)}
}

export class Motion {
    constructor() {
        this.origin = {}
        this.reset()
    }
    reset() {
        this.state = {eyeL:1,eyeR:1}
        this.spring = [0,0]
        this.velocity = [0,0]
        this.prev = 0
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
        Object.assign(target,presets[settings.preset]||{})
        for (const key of Object.keys(channels)) {
            const now = clamp(target[key]??0)
            const tau = ['eyeL','eyeR','mouth'].includes(key) ? .018 : settings.smoothing
            const lead = axes.includes(key) ? clamp((now-(this.previous[key]??now))/dt*settings.prediction,-.18,.18) : 0
            this.previous[key] = now
            const old = this.state[key]??0
            this.state[key] = clamp(old+(now+lead-old)*(1-Math.exp(-dt/Math.max(.001,tau))))
        }
        // Two damped strands follow angular motion with different time constants.
        const drive = this.state.roll+.35*this.state.yaw
        let force = clamp((this.prev-drive)/dt*.26)
        this.prev = drive
        for (let i=0;i<2;i++) {
            const freq = i===0 ? 14 : 10
            const n = Math.ceil(dt*120)
            for (let j=0;j<n;j++) {
                this.velocity[i] += (freq*freq*(force-this.spring[i])-1.35*freq*this.velocity[i])*dt/n
                this.spring[i] += this.velocity[i]*dt/n
            }
            force = clamp(this.spring[i])
            const key = 'hair'+(i+1)
            if (settings.spring && !Number.isFinite(raw[key])) this.state[key]=force
        }
        return {...this.state}
    }
}
