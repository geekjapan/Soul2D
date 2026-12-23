import {axes,expression,mix,reserved,validName} from './performance.js'
import {refused} from './motion.js'
import {choices,outfit,picture,prop,triggers,upload} from './wardrobe.js'

// Every function here changes all it names, or throws an Error with a code and leaves the slot as it was.
const kinds={
    expression:{label:'expression',owner:'performance',list:'expressions',limit:16,taken:reserved},
    mix:{label:'layered clip',owner:'performance',list:'mixes',limit:16,taken:reserved},
    outfit:{label:'outfit',owner:'wardrobe',list:'outfits',limit:16,taken:['Original']},
    prop:{label:'prop',owner:'wardrobe',list:'props',limit:8,taken:[]},
}
const face=/^(eye|gaze|mouth|vowel|smile)/
const now=()=>performance.now()/1000
const invalid=text=>refused('invalid_argument',text)
const cut=name=>Array.from(String(name)).slice(0,48).join('')
// Says what there is as well, so that the next call can be right.
export const unknown=(text,name,names)=>refused('unknown_name',text+' "'+cut(name)+'". '+(names.length?
    'It has '+names.length+': '+names.slice(0,10).map(cut).join(', ')+(names.length>10?', …':'.'):'It has none.'))
const labels=known=>Array.from(known,([key,name])=>key+' '+name)
function valid(make,text) {
    try { return make() } catch { throw invalid(text) }
}

function find(slot,kind,name) {
    const {label,owner,list}=kinds[kind]
    const index=slot[owner][list].findIndex(x=>x.name===name)
    if (index<0) throw unknown('This performer has no '+label,name,slot[owner][list].map(x=>x.name))
    return index
}
function reserve(slot,kind,name,rename) {
    const {label,owner,list,limit,taken}=kinds[kind],items=slot[owner][list]
    const index=rename==null?items.findIndex(x=>x.name===name):find(slot,kind,name)
    const next=rename??name
    if (!validName(next) || taken.includes(next) || items.some((x,i)=>i!==index && x.name===next))
        throw invalid('Use a unique name of up to 48 characters without slashes that is not a built-in one.')
    if (index<0 && items.length>=limit)
        throw refused('limit_reached','Remove one first. A performer holds up to '+limit+' '+label+'s.')
    return [next,index]
}
function commit(slot,kind,index,item,position) {
    const {owner,list}=kinds[kind],items=slot[owner][list].slice(),{wardrobe}=slot
    const old=items[index]
    if (old) items.splice(index,1)
    items.splice(position??(old?index:items.length),0,item)
    slot[owner][list]=items
    if (old) wardrobe.links=Object.fromEntries(Object.entries(wardrobe.links).map(([key,value])=>
        [key,value===kind+'/'+old.name?kind+'/'+item.name:value]))
    return {name:item.name,created:!old}
}
function drop(slot,kind,name) {
    const {owner,list}=kinds[kind],{wardrobe}=slot
    slot[owner][list]=slot[owner][list].filter(x=>x.name!==name)
    // Without its last entry a list also takes "stop" or "reset" away.
    const allowed=choices(slot),links=Object.entries(wardrobe.links)
    wardrobe.links=Object.fromEntries(links.filter(([,value])=>allowed.has(value)))
    return {name,deleted:true,unlinked:links.filter(([,value])=>!allowed.has(value)).map(([key])=>key)}
}

export function saveExpression(slot,name,patch,rename) {
    const {model,map,performance:live}=slot
    const [next,index]=reserve(slot,'expression',name,rename)
    const draft={fade:live.fade,mode:'replace',...live.expressions[index],...patch,name:next}
    if (!draft.values) throw invalid('A new expression needs values.')
    const known=axes(model.params)
    for (const [key,x] of Object.entries(draft.values)) {
        if (!known.has(key)) throw unknown('This performer has no axis',key,labels(known))
        const [id,j]=key.split(':').map(Number),{min,max}=model.params.find(p=>p.uuid===id)
        if (x<min[j] || x>max[j]) throw invalid(known.get(key)+' ranges from '+min[j]+' to '+max[j]+'.')
    }
    const item=valid(()=>expression(model,draft),
        'Select 1 to 64 controls and check the numbers. Fade ranges from 0 to 3 seconds.')
    const result=commit(slot,'expression',index,item)
    if (live.current===name) live.select(next,now(),map)
    return result
}

export function saveMix(slot,name,patch,rename) {
    const {model,map,performance:live}=slot
    const [next,index]=reserve(slot,'mix',name,rename)
    const old=live.mixes[index]
    const draft={fade:live.fade,mode:'replace',weight:1,loop:false,...old,...patch,name:next}
    if (draft.clip===undefined) throw invalid('A new layered clip needs a clip.')
    if (!Object.hasOwn(model.clips,draft.clip))
        throw unknown('This performer has no clip',draft.clip,Object.keys(model.clips))
    const clip=model.clips[draft.clip]
    if (draft.clip!==old?.clip) {
        const {targets,nodes}=patch,all=!targets && !nodes
        const known=axes(model.params),driven=Object.keys(map).filter(k=>face.test(k)).map(k=>map[k])
        draft.targets=targets??(all?clip.targets.filter(k=>known.has(k) && !driven.includes(k)):[])
        draft.nodes=nodes??(all?Object.keys(clip.nodes).map(Number):[])
    }
    for (const key of draft.targets) if (!clip.targets.includes(key)) throw unknown('This clip does not move axis',key,clip.targets)
    for (const id of draft.nodes) if (!Object.hasOwn(clip.nodes,id))
        throw unknown('This clip does not shape part',id,Object.keys(clip.nodes))
    const item=valid(()=>mix(model,draft),
        'Select 1 to 256 controls and check the numbers. Fade ranges from 0 to 3 seconds.')
    for (const x of live.playing) if (x.item.name===name) {
        if (patch) x.stop??=now()
        x.item={...x.item,name:next}
    }
    return commit(slot,'mix',index,item)
}

export function saveOutfit(slot,name,patch,rename) {
    const {model,wardrobe}=slot
    const [next,index]=reserve(slot,'outfit',name,rename)
    const visibility=patch?.visibility??wardrobe.outfits[index]?.visibility
    if (!visibility) throw invalid('A new outfit needs parts to show or hide.')
    for (const id of Object.keys(visibility))
        if (!Object.hasOwn(model.parts,id))
            throw unknown('This performer has no part',id,labels(Object.entries(model.parts)))
    const item=valid(()=>outfit(model,next,visibility),'Set Show or Hide for 1 to 256 parts.')
    if (wardrobe.outfit===name) wardrobe.outfit=next
    return commit(slot,'outfit',index,item)
}

export function removeItem(slot,kind,name) {
    const {map,performance:live,wardrobe}=slot
    find(slot,kind,name)
    if (kind==='mix') live.stop(name,now())
    else if (kind==='expression' && live.current===name) live.select('neutral',now(),map)
    else if (kind==='outfit' && wardrobe.outfit===name) wardrobe.outfit=''
    return drop(slot,kind,name)
}

const busy=()=>refused('busy','Wait for the current upload.')
async function exchange(slot,post,change,finish) {
    if (slot.loading) throw busy()
    const {wardrobe}=slot
    slot.loading=true
    try {
        const images=new Map(wardrobe.images)
        await change(images)
        const version=await upload(post,slot.index,images,wardrobe.version)
        // The pictures and the list must change in one step, or a frame could name a picture the host lacks.
        const result=finish()
        Object.assign(wardrobe,{images,version})
        return result
    } finally { slot.loading=false }
}

// Without a picture the change is made before this returns.
export async function saveProp(slot,name,patch,png,rename,post) {
    const {model,wardrobe}=slot
    if (slot.loading && rename!=null) throw busy()
    const [next,index]=reserve(slot,'prop',name,rename)
    if (index<0 && !png) throw invalid('A new prop needs a PNG.')
    const {shown,position,...values}=patch??{}
    if (values.node!=null && !Object.hasOwn(model.parts,values.node))
        throw unknown('This performer has no part',values.node,labels(Object.entries(model.parts)))
    let id=wardrobe.props[index]?.slot
    if (id===undefined) for (id=0;wardrobe.images.has(id);) id++
    const current=()=>wardrobe.props.findIndex(x=>x.slot===id)
    const build=()=>{
        const draft={node:null,active:true,x:0,y:0,size:.22,angle:0,opacity:1,behind:false,
            ...wardrobe.props[current()],...values,slot:id,name:next}
        return valid(()=>prop(model,{...draft,active:shown??draft.active}),'Check the numbers of this prop.')
    }
    const item=build()
    if (!png) return commit(slot,'prop',index,item,position)
    // A person can still move props during the upload, so read the entry again after it.
    return exchange(slot,post,async images=>images.set(id,await picture(png)),
        ()=>commit(slot,'prop',current(),build(),position))
}

export async function removeProp(slot,name,post) {
    const {slot:id}=slot.wardrobe.props[find(slot,'prop',name)]
    return exchange(slot,post,images=>images.delete(id),()=>drop(slot,'prop',name))
}

export function link({performance,wardrobe},trigger,destination) {
    if (!triggers.includes(trigger)) throw invalid('Use cue1 to cue16 or a hand trigger.')
    const {[trigger]:old,...links}=wardrobe.links
    if (destination==null) {
        wardrobe.links=links
        return {name:trigger,deleted:old!==undefined,unlinked:[]}
    }
    if (!choices({performance,wardrobe}).has(destination)) {
        if (destination==='stop') throw refused('unknown_name','Save a layered clip first.')
        if (destination==='reset') throw refused('unknown_name','Save an outfit first.')
        const [kind,name]=String(destination).split('/')
        throw unknown('This performer has no '+(kinds[kind]?.label??'action'),name??kind,
            Array.from(choices({performance,wardrobe}).keys()).filter(key=>!kinds[kind] || key.startsWith(kind+'/'))
                .map(key=>kinds[kind]?key.slice(kind.length+1):key))
    }
    wardrobe.links={...wardrobe.links,[trigger]:destination}
    return {name:trigger,created:old===undefined}
}

// One performer as in the library section of studio_status.
export function describe({index,model,map,performance:{expressions,mixes},wardrobe:{outfits,props,links}}) {
    const known=axes(model.params)
    const channel=Object.fromEntries(Object.entries(map).map(([key,axis])=>[axis,key]))
    return {actor:index+1,expressions,mixes,outfits,
        props:props.map(({slot,active,...item},position)=>({...item,shown:active,position})),
        triggers:links,
        clips:Object.entries(model.clips).map(([name,{length,dt,targets,nodes}])=>({name,seconds:length*dt,
            targets:targets.filter(k=>known.has(k)),nodes:Object.keys(nodes).map(Number)})),
        axes:Array.from(known,([key,name])=>{
            const [id,j]=key.split(':').map(Number),p=model.params.find(p=>p.uuid===id)
            return {key,name,min:p.min[j],max:p.max[j],default:p.defaults[j],channel:channel[key]??null}
        }),
        parts:model.parts}
}
