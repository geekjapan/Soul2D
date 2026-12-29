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
    surprise: {eyeL: 1, eyeR: 1, smile: -.6, mouth: .92, mouthRound: .8, browL: .8, browR: .8},
    sad: {smile: -1, browL: .5, browR: .5, pitch: -.35},
    wink: {eyeL: 0, eyeR: 1, smile: 1, roll: .42, cheek:.8, mouthLeft:.68},
}
export const refused = (code, message) => Object.assign(Error(message), {code})
export const clamp = (x, lo=-1, hi=1) => Math.min(hi, Math.max(lo, x))
export const absolute = new Set(['eyeL','eyeR','mouth','breath','handL','handR','mouthRound','cheek',
    'vowelA','vowelI','vowelU','vowelE','vowelO',...limbAbsolute])
export const lips = Object.keys(channels).filter(key=>/^(mouth|vowel)/.test(key))
const follows = {bodyX:'yaw',bodyZ:'roll'} // The torso follows the head unless something drives it.
export const shows = /^hand[LR]Visible$/
const showTime = .08 // Seconds in which an agent's hand appears. A half transparent one looks like a ghost.
export const signedSpeed = 8 // Largest speed the agent may give a signed channel, in units per second.
const axes = ['yaw','pitch','roll','gazeX','gazeY','bodyX','bodyY','bodyZ']
const targets = {yaw:['Face::Turn X','Face::Yaw-Pitch'],pitch:['Face::Yaw-Pitch'],roll:['Face::Roll'],
    bodyX:['Body::Yaw-Pitch'],bodyY:['Body::Yaw-Pitch'],bodyZ:['Body::Roll'],
    browL:['ParamBrowLY'],browR:['ParamBrowRY'],
    hair1:['Hair::Sway','ParamHairFront','ParamHairSwayX'],hair2:['ParamHairSwayZ']}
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
        this.settling = 0
        this.led = new Set()
        this.blink = 1
        this.mouth = 0
    }
    // Another source takes over: keep the pose and ease to the new one.
    handover() {
        this.previous = {}
        this.last = undefined
        for (const strand of Object.values(this.strands)) strand.v = 0
        this.settling = .4
    }
    calibrate(values) {
        this.origin = Object.fromEntries(axes.map(k=>[k,values[k]??0]))
        this.reset()
    }
    sample(t, raw, settings) {
        const dt = clamp(t-(this.last??t-.016), .001, .1)
        this.last = t
        this.settling = Math.max(0,this.settling-dt)
        const {values,weights={},life,blink:lids} = settings.agent??{}
        const target = {...raw}
        const phase = t%4.1
        const blink = settings.blink ? lids??clamp(Math.abs(phase-2.6)*11,0,1) : 1
        // An agent value is in rig units. Neutral and sensitivity belong to the source.
        const merge = key => {
            const w = weights[key]
            if (w) target[key] = (Number.isFinite(target[key])?clamp(target[key]):0)*(1-w)+values[key]*w
            if (life?.[key]) target[key] += life[key]*(1-(w||0))
        }
        target.eyeL = raw.eyeL??1
        target.eyeR = raw.eyeR??1
        target.breath ??= .5-.5*Math.cos(t*2.35)
        for (const k of axes) target[k] = Number.isFinite(raw[k]) ? (raw[k]-(this.origin[k]||0))*settings.gain : 0
        for (const key of Object.keys(channels)) if (key!=='bodyX' && key!=='bodyZ') merge(key)
        const most = Math.max(1,settings.gain) // The head stops at 1. The torso may not go on alone.
        target.bodyX = Number.isFinite(raw.bodyX) ? target.bodyX : .42*clamp(target.yaw,-most,most)
        target.bodyZ = Number.isFinite(raw.bodyZ) ? target.bodyZ : .55*clamp(target.roll,-most,most)
        merge('bodyX')
        merge('bodyZ')
        target.eyeL = Math.min(blink,target.eyeL)
        target.eyeR = Math.min(blink,target.eyeR)
        if (Number.isFinite(settings.audio)) target.mouth = settings.audio
        if (settings.voice) {
            const {mouth,width,roundness,weights:vowels,smile}=settings.voice
            Object.assign(target,{mouth,mouthWidth:width,mouthRound:roundness,smile:clamp((target.smile||0)+smile)})
            for (const [letter,value] of Object.entries(vowels)) target['vowel'+letter]=value
        }
        this.blink += (blink-this.blink)*(1-Math.exp(-dt/.018))
        // Expressions leave the lips to speech, and to a pose that no microphone overrides.
        const owned = settings.mouthOwner==='say' ? 1 : settings.voice || Number.isFinite(settings.audio) ? 0
            : Math.max(...lips.map(key=>weights[key]||0))
        this.mouth += clamp(owned-this.mouth,-dt/.1,dt/.1)
        for (const key of Object.keys(channels)) {
            if (settings.spring && Object.hasOwn(springDefaults,key) && !Number.isFinite(raw[key])) continue
            const now = Number.isFinite(target[key]) ? clamp(target[key]) : 0
            let w = settings.voice && key==='mouthWidth' ? 0 : weights[key]
            if (!w && follows[key] && !Number.isFinite(raw[key])) w = weights[follows[key]]
            const tau = key==='eyeL' || key==='eyeR' || key.startsWith('mouth') || key.startsWith('vowel')
                ? .018 : this.settling ? Math.max(.15,settings.smoothing) : settings.smoothing
            const lead = axes.includes(key) && !w
                ? clamp((now-(this.previous[key]??now))/dt*settings.prediction,-.18,.18) : 0
            this.previous[key] = now
            const old = this.state[key]??0
            if (shows.test(key) && (w || this.led.has(key))) {
                const to = now<.5?0:1
                this.state[key] = old+clamp(to-old,-dt/showTime,dt/showTime)
                if (w || this.state[key]!==to) this.led.add(key)
                else this.led.delete(key)
                continue
            }
            const next = clamp(old+(now+lead-old)*(1-Math.exp(-dt/Math.max(.001,tau))))
            this.state[key] = this.approach(key,old,next,w,dt)
        }
        if (settings.spring) this.secondary(dt,raw,settings.strands??springDefaults,values,weights)
        else {this.strands={};this.prev={}}
        return {...this.state}
    }
    // Limits a signed channel while the agent moves it and until it has caught up afterwards.
    approach(key,from,to,w,dt) {
        if (absolute.has(key) || !w && !this.led.has(key)) return to
        const next = from+clamp(to-from,-signedSpeed*dt,signedSpeed*dt)
        if (w || next!==to) this.led.add(key)
        else this.led.delete(key)
        return next
    }
    secondary(dt,raw,strands,values,weights) {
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
            if (Number.isFinite(raw[key])) continue
            const share=weights[key]
            const next=clamp(share?strand.x*(1-share)+values[key]*share:strand.x)
            this.state[key]=this.approach(key,this.state[key]??0,next,share,dt)
        }
        this.prev=drive
    }
}
