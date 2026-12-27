import {channels,bindings,presets,clamp,lips,mapPose,refused,springDefaults,springSources} from './motion.js'
import {Visemes,validProfile} from './visemes.js'
import {widest} from './hands.js'

export const ranges={
    zoom:['Zoom',.75,5,1],offset:['Vertical',-1,1,0],gain:['Sensitivity',.25,3,1],
    smoothing:['Filter (s)',0,.35,.06],prediction:['Lead (s)',0,.08,.015],micGain:['Lip sensitivity',1,50,12],
}

export const validName=name=>typeof name==='string' && name.trim()===name && name.length>0 && [...name].length<=48
    && !/[\p{C}\p{Z}\/\\]/u.test(name.replaceAll(' ',''))
export const parameterLabel=(p,j)=>p.name+(p.is_vec2?(j?' Y':' X'):'')
export function axes(params) {
    const choices=new Map()
    for (const p of params)
        for (let j=0;j<(p.is_vec2?2:1);j++) choices.set(p.uuid+':'+j,parameterLabel(p,j))
    return choices
}

const check=(ok,text='Invalid performance setting.',code='invalid_argument')=>{if (!ok) throw refused(code,text)}
const bounded=(x,a,b)=>Number.isFinite(x) && a<=x && x<=b
const plain=x=>x!=null && Object.getPrototypeOf(x)===Object.prototype
const smooth=x=>x*x*(3-2*x)
export const reserved=[...Object.keys(presets),'heart','confetti','away','return','stop']

function parameter(model,key) {
    const [id,axis]=String(key).split(':').map(Number)
    const p=model.params.find(p=>p.uuid===id)
    check(p && (axis===0 || axis===1 && p.is_vec2) && key===id+':'+axis,
        'This performer lacks a saved axis.','unknown_name')
    return [p,axis]
}
function entry(item) {
    check(plain(item),'A saved look is not an object.')
    check(validName(item.name) && !reserved.includes(item.name),'A saved look has an invalid or built-in name.')
    check(bounded(item.fade,0,3) && ['replace','add'].includes(item.mode),'"'+item.name+'" has an invalid fade or mode.')
    return {name:item.name,fade:item.fade,mode:item.mode}
}
export function expression(model,item) {
    const base=entry(item)
    check(plain(item.values),'"'+item.name+'" has no values.')
    const values=Object.entries(item.values)
    check(values.length>0 && values.length<=64,'"'+item.name+'" needs 1 to 64 values.')
    for (const [key,x] of values) {
        const [p,j]=parameter(model,key)
        check(bounded(x,p.min[j],p.max[j]),'"'+item.name+'" leaves the range of '+parameterLabel(p,j)+'.')
    }
    return {...base,values:Object.fromEntries(values)}
}
export function mix(model,item) {
    const base=entry(item)
    const {clip,weight,loop,targets,nodes}=item
    check(typeof clip==='string' && Object.hasOwn(model.clips,clip),
        '"'+item.name+'" uses a clip this performer lacks.','unknown_name')
    check(bounded(weight,.01,1) && typeof loop==='boolean','"'+item.name+'" has an invalid weight or loop.')
    const source=model.clips[clip]
    check(Array.isArray(targets) && Array.isArray(nodes) && targets.length+nodes.length>0
        && targets.length+nodes.length<=256,'"'+item.name+'" needs 1 to 256 lanes.')
    check(targets.every(k=>source.targets.includes(k))
        && nodes.every(n=>Number.isInteger(n) && Object.hasOwn(source.nodes,n)),
        '"'+item.name+'" uses a lane its clip lacks.','unknown_name')
    return {...base,clip,weight,loop,targets:[...new Set(targets)],nodes:[...new Set(nodes)]}
}

function library(items,build) {
    check(Array.isArray(items),'Saved looks must be lists.')
    check(items.length<=16,'A performer holds 16 looks of one kind.','limit_reached')
    const result=items.map(build)
    check(new Set(result.map(x=>x.name)).size===items.length,'Two saved looks have the same name.')
    return result
}

export class PerformanceMix {
    constructor(model) {
        this.model=model
        this.speech='level'
        this.voice=new Visemes()
        this.strands=structuredClone(springDefaults)
        this.fade=.18
        this.expressions=[]
        this.mixes=[]
        this.reset()
    }
    reset() {
        this.current='neutral'
        this.fading=[]
        this.playing=[]
        this.reading=undefined
    }
    names() {
        return [...Object.keys(presets),...this.expressions.map(x=>x.name)]
    }
    select(name,t,mapping) {
        let item=this.expressions.find(x=>x.name===name)
        if (Object.hasOwn(presets,name)) {
            const values={}
            const mapped=mapPose(presets[name],mapping,this.model.params)
            for (const key of Object.keys(presets[name])) {
                if (!mapping[key]) continue
                const [id,j]=mapping[key].split(':')
                if (mapped[id]) values[mapping[key]]=mapped[id][j]
            }
            item={name,fade:this.fade,mode:'replace',values}
        }
        if (!item) return false
        const fade=name==='neutral' ? this.fading.at(-1)?.item.fade??item.fade : item.fade
        const previous=this.weights(t)
        // Saving over a live expression creates new targets, even if its name did not change.
        const old=previous.find(x=>Object.hasOwn(presets,name)?x.item.name===name:x.item===item)
        this.fading=previous.filter(x=>x!==old && x.weight>0).map(x=>({item:x.item,from:x.weight,to:0}))
        this.fading.push({item,from:old?.weight??0,to:1})
        this.changed=t
        this.duration=fade
        this.current=name
        return true
    }
    weights(t) {
        const f=this.duration?smooth(clamp((t-this.changed)/this.duration,0,1)):1
        for (const x of this.fading) x.weight=x.from*(1-f)+x.to*f
        if (f===1 && this.fading.length>1) this.fading=this.fading.slice(-1)
        return this.fading
    }
    // map and motion are the performer's own. Without them, as for a guest, nothing holds an expression back.
    apply(values,t,map,motion) {
        const deltas=new Map()
        const at=keys=>map?keys.map(key=>map[key]):[]
        const lids=at(['eyeL','eyeR']),mouth=at(lips)
        for (const {item,weight} of this.weights(t)) {
            for (const [key,target] of Object.entries(item.values)) {
                const [p,j]=parameter(this.model,key)
                const pair=values[p.uuid]??=p.defaults.slice()
                const base=item.mode==='add'?p.defaults[j]:pair[j]
                const seen=lids.includes(key)?p.min[j]+(target-p.min[j])*motion.blink:target
                const held=item.mode==='replace' && mouth.includes(key)?1-motion.mouth:1
                deltas.set(key,(deltas.get(key)||0)+weight*held*(seen-base))
            }
        }
        for (const [key,delta] of deltas) {
            const [p,j]=parameter(this.model,key)
            const pair=values[p.uuid]
            pair[j]=clamp(pair[j]+delta,p.min[j],p.max[j])
        }
        return values
    }
    play(name,t) {
        const item=this.mixes.find(x=>x.name===name)
        if (!item) return false
        this.layers(t)
        const active=this.playing.filter(x=>x.item.name!==name)
        if (active.length>=4) return false
        const {length,dt}=this.model.clips[item.clip]
        active.push({item,start:t,duration:length*dt})
        this.playing=active
        return true
    }
    stop(name,t) {
        for (const x of this.playing) if (!name || name===x.item.name) x.stop??=t
    }
    layers(t) {
        const layers=[]
        if (!this.playing.length) return layers
        this.playing=this.playing.filter(({item,start,stop,duration})=>{
            const {clip,mode,targets,nodes,loop}=item
            const age=Math.max(0,t-start),fade=Math.min(item.fade,duration/2)
            const left=loop?Infinity:duration-age
            const release=stop==null?Infinity:stop+fade-t
            if (left<=0 || release<=0) return false
            const peak=Math.min((stop??t)-start,left)
            const weight=item.weight*(fade?smooth(clamp(peak/fade,0,1))*smooth(clamp(release/fade,0,1)):1)
            const frame=(age%duration)/this.model.clips[clip].dt
            layers.push({clip,frame,mode,weight,targets,nodes})
            return true
        })
        return layers
    }
    microphone(device,gain) {
        this.reading=undefined
        if (!device || this.speech==='face') return {}
        if (this.speech==='level') return {audio:device.level(gain)}
        this.reading=this.voice.sample(device.waveform(),gain)
        return {voice:this.reading}
    }
    settings() {
        const {speech,voice,strands,expressions,fade,mixes}=this
        return {speech,voice:voice.profile(),strands,expressions,fade,mixes}
    }
    // Takes every setting or none. settings() with some members replaced is a valid argument.
    load(p) {
        check(plain(p),'Performance settings are missing.')
        const {speech,fade,voice}=p
        check(['face','level','vowels'].includes(speech),'Invalid mouth driver.')
        check(bounded(fade,0,3),'Invalid preset fade.')
        check(validProfile(voice),'Invalid voice profile.')
        check(plain(p.strands),'Strand settings are missing.')
        const strands={}
        for (const key of Object.keys(springDefaults)) {
            check(plain(p.strands[key]),'Settings of '+key+' are missing.')
            const {source,frequency,damping,strength}=p.strands[key]
            check(springSources(key).includes(source) && bounded(frequency,.5,4)
                && bounded(damping,.2,1.5) && bounded(strength,-2,2),'Invalid settings of '+key+'.')
            strands[key]={source,frequency,damping,strength}
        }
        const expressions=library(p.expressions,x=>expression(this.model,x))
        const mixes=library(p.mixes,x=>mix(this.model,x))
        Object.assign(this,{speech,fade,voice:new Visemes(voice),strands,expressions,mixes})
    }
}

export function profile({model,map,options,motion,performance}) {
    const data={version:2,profile:model.profile,map,options,origin:motion.origin,performance:performance.settings()}
    const text=JSON.stringify(data)
    if (new TextEncoder().encode(text).length>65536)
        throw refused('limit_reached','Profile exceeds 64 KiB. Remove a mix or expression.')
    return text
}
function unpack(model,p) {
    check(plain(p) && [1,2].includes(p.version),'Unknown profile version.')
    check(p.profile===model.profile,'This profile belongs to a different model.','different_model')
    check(plain(p.options) && plain(p.origin) && plain(p.map),'The profile is incomplete.')
    const options={}
    for (const [key,[title,min,max]] of Object.entries(ranges)) {
        check(bounded(p.options[key],min,max),title+' ranges from '+min+' to '+max+'.')
        options[key]=p.options[key]
    }
    for (const key of ['blink','spring']) {
        check(typeof p.options[key]==='boolean','Setting '+key+' must be on or off.')
        options[key]=p.options[key]
    }
    // Profiles saved before idle life existed do not have it.
    options.life=p.options.life??'auto'
    check(['auto','on','off'].includes(options.life),'Setting life must be auto, on or off.')
    const map=bindings(model.params)
    const occupied=new Set(Object.keys(channels).map(key=>p.map[key]).filter(Boolean))
    for (const key of Object.keys(channels)) {
        if (!Object.hasOwn(p.map,key)) {
            if (occupied.has(map[key])) map[key]=''
            continue
        }
        const value=p.map[key]
        if (value!=='') parameter(model,value)
        map[key]=value
    }
    check(Object.values(p.origin).every(x=>bounded(x,-widest,widest)),'Invalid neutral pose.')
    const performance=new PerformanceMix(model)
    if (p.version===2) performance.load(p.performance)
    return {options,map,performance}
}
export function restore(slot,p) {
    let next
    try { next=unpack(slot.model,p) } catch (e) {
        throw e.code==='different_model'?e:refused('file_refused',e.message)
    }
    Object.assign(slot,next)
    slot.motion.calibrate(p.origin)
}
