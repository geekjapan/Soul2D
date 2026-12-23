import {Motion,refused} from './motion.js'
import {gestureNames} from './hands.js'
import {profile,restore,validName} from './performance.js'

export const keys='qwertyasdfghzxcv'
export const cues=Array.from(keys,(_,i)=>'cue'+(i+1))
export const triggers=[...cues,...gestureNames]
export const placement={
    x:['Across',-1.5,1.5,.005],y:['Down',-1.5,1.5,.005],size:['Size',.01,1.5,.005],
    angle:['Rotation',-180,180,1],opacity:['Opacity',0,1,.01],
}
// A DOMException has a numeric code of its own.
const coded=(e,code,message=e.message)=>typeof e.code==='string'?e:refused(code,message)
const check=ok=>{if (!ok) throw Error('Invalid wardrobe setting.')}
const plain=x=>x && Object.getPrototypeOf(x)===Object.prototype
const byteLength=text=>new TextEncoder().encode(text).length
const maxProfile=48*1024*1024
const prefix='data:image/png;base64,'

export function choices({performance,wardrobe}) {
    const items=new Map()
    for (const name of performance.names()) items.set('expression/'+name,'Expression · '+name)
    for (const {name} of performance.mixes) items.set('mix/'+name,'Play · '+name)
    if (performance.mixes.length) items.set('stop','Stop layered clips')
    for (const {name} of wardrobe.outfits) items.set('outfit/'+name,'Wear · '+name)
    if (wardrobe.outfits.length) items.set('reset','Original outfit')
    for (const {name} of wardrobe.props) items.set('prop/'+name,'Toggle · '+name)
    for (const key of ['heart','confetti','away']) items.set(key,key==='away'?'Toggle away':'Effect · '+key)
    return items
}

export function outfit(model,name,visibility) {
    check(validName(name) && plain(visibility))
    const entries=Object.entries(visibility)
    check(entries.length>0 && entries.length<=256)
    check(entries.every(([key,on])=>Object.hasOwn(model.parts,key) && typeof on==='boolean'))
    return {name,visibility:Object.fromEntries(entries)}
}

export function prop(model,{slot,name,active,node,x,y,size,angle,opacity,behind}) {
    check(validName(name) && Number.isInteger(slot) && slot>=0 && slot<8)
    check(typeof active==='boolean' && typeof behind==='boolean')
    check(node===null || Number.isInteger(node) && Object.hasOwn(model.parts,node))
    const values={x,y,size,angle,opacity}
    for (const [k,v] of Object.entries(values)) {
        const [,min,max]=placement[k]
        check(Number.isFinite(v) && min<=v && v<=max)
    }
    return {slot,name,active,node,...values,behind}
}

export class Wardrobe {
    constructor() {
        this.outfits=[]
        this.outfit=''
        this.props=[]
        this.images=new Map()
        this.links={}
    }
    load(slot,data) {
        const {outfits,outfit:current,props,links}=data
        check(Array.isArray(outfits) && outfits.length<=16 && Array.isArray(props) && props.length<=8 && plain(links))
        this.outfits=outfits.map(item=>outfit(slot.model,item.name,item.visibility))
        this.props=props.map(item=>prop(slot.model,item))
        for (const list of [this.outfits,this.props]) check(new Set(list.map(x=>x.name)).size===list.length)
        check(new Set(this.props.map(x=>x.slot)).size===props.length)
        check(current==='' || this.outfits.some(x=>x.name===current))
        this.outfit=current
        const allowed=choices(slot)
        for (const [key,value] of Object.entries(links)) {
            check(triggers.includes(key) && allowed.has(value))
            this.links[key]=value
        }
    }
    project() {
        const command={}
        const selected=this.outfits.find(x=>x.name===this.outfit)
        if (selected) command.visibility=selected.visibility
        const props=this.props.filter(x=>x.active).map(({active,name,...draw})=>draw)
        if (this.version) command.propVersion=this.version
        if (props.length) command.props=props
        return command
    }
    clear() {
        this.outfit=''
        for (const item of this.props) item.active=false
    }
}

// What of the model a profile names: axes with their ranges, parts, and what its layered clips take from a clip.
function named({map,performance:{expressions,mixes}},{outfits,props}) {
    return {axes:new Set([...Object.values(map),...expressions.flatMap(x=>Object.keys(x.values)),
            ...mixes.flatMap(x=>x.targets)].filter(Boolean)),
        parts:new Set([...outfits.flatMap(x=>Object.keys(x.visibility)),...props.map(x=>x.node),
            ...mixes.flatMap(x=>x.nodes)].filter(id=>id!=null).map(String))}
}
function axisOf(model,axis) {
    const [id,j]=axis.split(':').map(Number),p=model.params.find(p=>p.uuid===id)
    return p && [p.name,p.min[j],p.max[j]]
}
// The model has changed since this profile was saved. Whatever the profile names must still be there and the same.
function lost(model,{model:was,map,performance},wardrobe) {
    const {axes,parts}=named({map,performance},wardrobe),missing=[]
    for (const axis of axes) {
        const old=was.axes[axis]
        if (!old || JSON.stringify(axisOf(model,axis))!==JSON.stringify(old)) missing.push('parameter '+(old?.[0]??axis))
    }
    for (const id of parts)
        if (!Object.hasOwn(model.parts,id) || model.parts[id]!==was.parts[id]) missing.push('part '+(was.parts[id]??id))
    for (const {clip,targets,nodes} of performance.mixes) {
        const now=Object.hasOwn(model.clips,clip)?model.clips[clip]:null
        if (!now || !targets.every(key=>now.targets.includes(key)) || !nodes.every(id=>Object.hasOwn(now.nodes,id)))
            missing.push('clip '+clip)
    }
    return [...new Set(missing)]
}

export function saveProfile(slot) {
    const {model}=slot,{outfits,outfit,props,links,images}=slot.wardrobe,{axes,parts}=named(slot,slot.wardrobe)
    const data={...JSON.parse(profile(slot)),version:3,modelId:model.modelId,
        wardrobe:{outfits,outfit,props,links}}
    if (byteLength(JSON.stringify(data))>65536)
        throw refused('limit_reached','Profile settings exceed 64 KiB. Remove unused entries.')
    data.model={axes:Object.fromEntries(Array.from(axes,axis=>[axis,axisOf(model,axis)])),
        parts:Object.fromEntries(Array.from(parts,id=>[id,model.parts[id]]))}
    data.pictures=Array.from(images,([slot,{url}])=>({slot,url}))
    const text=JSON.stringify(data)
    if (byteLength(text)>maxProfile) throw refused('limit_reached','Profile exceeds 48 MiB. Use smaller images.')
    return text
}

export async function picture(file) {
    const refuse=message=>{throw refused('file_refused',message)}
    if (file.size>6*1024*1024) refuse('Use a PNG up to 6 MiB.')
    const header=new DataView(await file.slice(0,24).arrayBuffer())
    if (header.byteLength!==24 || header.getUint32(0)!==0x89504e47 || header.getUint32(4)!==0x0d0a1a0a
        || header.getUint32(8)!==13 || header.getUint32(12)!==0x49484452) refuse('Select a PNG image.')
    const width=header.getUint32(16),height=header.getUint32(20)
    if (!width || !height || width>1024 || height>1024) refuse('Use a PNG up to 1024 × 1024.')
    const bitmap=await createImageBitmap(file).catch(()=>refuse('This PNG image is damaged.'))
    try {
        if (bitmap.width!==width || bitmap.height!==height) refuse('This PNG image is damaged.')
        const canvas=Object.assign(document.createElement('canvas'),{width,height})
        const ctx=canvas.getContext('2d')
        ctx.drawImage(bitmap,0,0)
        const pixels=ctx.getImageData(0,0,width,height).data
        return {width,height,pixels,url:canvas.toDataURL('image/png')}
    } finally { bitmap.close() }
}

export async function upload(post,actor,images,previous) {
    const header={actor,previous,images:Array.from(images,([slot,{width,height}])=>({slot,width,height}))}
    const body=new Blob([JSON.stringify(header)+'\n',...Array.from(images.values(),x=>x.pixels)])
    try {
        const {version}=await (await post('props',body)).json()
        return version
    } catch (e) { throw coded(e,'internal_error') }
}

async function readProfile(slot,file) {
    const {model}=slot
    const {pictures,wardrobe,...data}=JSON.parse(await file.text())
    const modern=data.version===3
    check(modern?byteLength(JSON.stringify({...data,wardrobe,model:undefined}))<=65536:file.size<=65536)
    check(typeof data.profile==='string')
    const same=data.profile===model.profile || modern && model.modelId && data.modelId===model.modelId
    if (!same) {
        // Older profiles do not say what they need of the model.
        const missing=modern && data.model?lost(model,data,wardrobe):null
        if (!missing || missing.length) throw refused('different_model','This profile belongs to a different model.'+
            (missing?' Missing or changed here: '+missing.length+': '+missing.slice(0,10).join(', ')+
                (missing.length>10?', …':'.'):''))
    }
    data.profile=model.profile
    const next={model,motion:new Motion(),wardrobe:new Wardrobe()}
    restore(next,modern?{...data,version:2}:data)
    if (modern) {
        const {images}=next.wardrobe
        next.wardrobe.load(next,wardrobe)
        check(Array.isArray(pictures) && pictures.length===next.wardrobe.props.length)
        for (const {slot:id,url} of pictures) {
            check(next.wardrobe.props.some(x=>x.slot===id) && !images.has(id))
            check(typeof url==='string' && url.startsWith(prefix) && url.length<=8*1024*1024+prefix.length)
            const bytes=Uint8Array.from(atob(url.slice(prefix.length)),s=>s.charCodeAt(0))
            images.set(id,await picture(new Blob([bytes],{type:'image/png'}))
                .catch(()=>{throw Error('Invalid picture in the profile.')}))
        }
    }
    return {next,changed:!same || !!data.modelId && data.modelId!==model.modelId}
}

// Returns whether the model has changed since the profile was saved.
export async function loadProfile(slot,file,post) {
    if (file.size>maxProfile) throw refused('file_refused','Use a profile up to 48 MiB.')
    const {next,changed}=await readProfile(slot,file).catch(e=>{
        // The text of a parser or type error can quote the file.
        throw coded(e,'file_refused',e.constructor===Error?e.message:'Invalid profile.')
    })
    const {wardrobe}=next
    if (wardrobe.images.size || slot.wardrobe.images.size)
        wardrobe.version=await upload(post,slot.index,wardrobe.images,slot.wardrobe.version)
    Object.assign(slot,next)
    return changed
}
