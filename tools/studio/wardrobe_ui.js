import {limbChannels} from './hands.js'
import {validName} from './performance.js'
import {choices,cues,keys,outfit,picture,placement,triggers,upload} from './wardrobe.js'

const $=id=>document.getElementById(id)
const triggerLabel=key=>{
    const i=cues.indexOf(key)
    if (i>=0) return keys[i].toUpperCase()+' · '+key
    return (key.endsWith('L')?'Left':'Right')+' · '+key.slice(0,-1)
}
function button(text,onclick,on=false) {
    return Object.assign(document.createElement('button'),{textContent:text,onclick,className:on?'active':''})
}
function select(id,options,value) {
    const el=$(id)
    el.replaceChildren(...Array.from(options,([key,name])=>new Option(name,key)))
    if (value!==undefined) el.value=value
}
function relink(wardrobe,old,next) {
    for (const [key,value] of Object.entries(wardrobe.links)) {
        if (value===old) {
            if (next) wardrobe.links[key]=next
            else delete wardrobe.links[key]
        }
    }
}

export function wardrobePanel(active,action,play,stop,invalidate,post) {
    const current=()=>active().wardrobe
    let last
    function fire(slot,destination,trigger) {
        const w=slot.wardrobe
        const label=choices(slot).get(destination)
        if (!label) return
        const [kind,name]=destination.split('/')
        if (kind==='prop') {
            const item=w.props.find(x=>x.name===name)
            item.active=!item.active
        } else if (kind==='outfit' || kind==='reset') w.outfit=name||''
        else if (kind==='mix') play(slot,name)
        else if (kind==='stop') stop(slot)
        else action(slot,name||kind)
        invalidate()
        if (slot===active()) {
            looks()
            if (trigger) $('triggerStatus').textContent=triggerLabel(trigger)+' → '+label
        }
    }
    function trigger(slot,key) {
        const destination=slot.wardrobe.links[key]
        if (destination) fire(slot,destination,key)
    }
    function looks() {
        const w=current()
        const items=[]
        if (w.outfits.length) {
            items.push(button('Original',()=>fire(active(),'reset'),!w.outfit))
            for (const {name} of w.outfits) items.push(button(name,()=>fire(active(),'outfit/'+name),name===w.outfit))
        }
        for (const {name,active:on} of w.props) items.push(button('◇ '+name,()=>fire(active(),'prop/'+name),on))
        $('looks').replaceChildren(...items)
        $('looks').hidden=!items.length
        if (selected()) $('visible').checked=selected().active
    }
    function editOutfit(name='') {
        const w=current()
        const item=w.outfits.find(x=>x.name===name)
        select('outfit',[['','New outfit'],...w.outfits.map(x=>[x.name,x.name])],name)
        $('outfitName').value=name
        $('deleteOutfit').disabled=!item
        $('outfitStatus').textContent=''
        for (const el of $('parts').children)
            el.lastChild.value=String(item?.visibility[el.lastChild.name]??'')
    }
    function store(remove) {
        const w=current()
        const old=$('outfit').value
        const name=remove?'':$('outfitName').value.trim()
        const fail=s=>$('outfitStatus').textContent=s
        const index=w.outfits.findIndex(x=>x.name===old)
        if (index<0 && w.outfits.length>=16) return fail('Edit one of the 16 outfits first.')
        if (!remove) {
            if (!validName(name) || name==='Original' || (old!==name && w.outfits.some(x=>x.name===name)))
                return fail('Use a unique name without slashes.')
            const visibility={}
            for (const el of $('parts').querySelectorAll('select')) if (el.value) visibility[el.name]=el.value==='true'
            let item
            try { item=outfit(active().model,name,visibility) }
            catch { return fail('Set Show or Hide for 1 to 256 parts.') }
            if (index<0) w.outfits.push(item)
            else w.outfits[index]=item
            w.outfit=name
        } else {
            if (index<0) return
            w.outfits.splice(index,1)
            if (w.outfit===old) w.outfit=''
        }
        if (old) relink(w,'outfit/'+old,name && 'outfit/'+name)
        editOutfit(name)
        invalidate()
        looks()
        links()
    }
    $('outfit').onchange=()=>editOutfit($('outfit').value)
    $('storeOutfit').onclick=()=>store(false)
    $('deleteOutfit').onclick=()=>store(true)

    const selected=()=>current().props.find(x=>String(x.slot)===$('prop').value)
    function editProp(id) {
        const w=current()
        select('prop',w.props.map(x=>[x.slot,x.name]),id)
        const item=selected()
        $('propEdit').hidden=$('prop').hidden=!item
        $('addProp').disabled=w.props.length>=8 || active().loading
        $('deleteProp').disabled=!!active().loading
        if (!item) return
        $('anchor').value=item.node??''
        for (const key of Object.keys(placement)) {
            $('prop-'+key).value=item[key]
            $('prop-'+key+'-value').textContent=item[key]
        }
        $('visible').checked=item.active
        $('behind').checked=item.behind
        $('backward').disabled=w.props.indexOf(item)===0
        $('forward').disabled=w.props.indexOf(item)===w.props.length-1
    }
    $('prop').onchange=()=>editProp($('prop').value)
    $('anchor').onchange=()=>{
        selected().node=$('anchor').value===''?null:Number($('anchor').value)
        invalidate()
    }
    $('visible').onchange=()=>fire(active(),'prop/'+selected().name)
    $('behind').onchange=()=>{selected().behind=$('behind').checked;invalidate()}
    for (const [key,[title,min,max,step]] of Object.entries(placement)) {
        const label=document.createElement('label')
        const input=Object.assign(document.createElement('input'),{id:'prop-'+key,type:'range',min,max,step})
        const output=Object.assign(document.createElement('output'),{id:input.id+'-value'})
        input.oninput=()=>{output.textContent=input.value;selected()[key]=input.valueAsNumber}
        input.onchange=invalidate
        label.append(title,input,output)
        $('placement').append(label)
    }
    for (const [id,delta] of [['backward',-1],['forward',1]]) $(id).onclick=()=>{
        const item=selected(),props=current().props
        const i=props.indexOf(item)
        props.splice(i,1)
        props.splice(i+delta,0,item)
        editProp(item.slot)
        invalidate()
    }
    async function changeImage(file) {
        const slot=active(),w=slot.wardrobe
        if (slot.loading || (file && w.props.length>=8)) return
        const previous=selected()
        slot.loading=true
        $('addProp').disabled=$('deleteProp').disabled=true
        $('propStatus').textContent='Updating props…'
        let next=previous?.slot
        try {
            const images=new Map(w.images)
            let item
            if (file) {
                let id=0
                while (images.has(id)) id++
                const data=await picture(file)
                images.set(id,data)
                const base=file.name.replace(/\.png$/i,'').trim().slice(0,42)
                let name=validName(base)?base:'Prop'
                const root=name
                for (let i=2;w.props.some(x=>x.name===name);i++) name=root+' '+i
                item={name,slot:id,node:null,active:true,x:0,y:0,size:.22,opacity:1,angle:0,behind:false}
            } else images.delete(previous.slot)
            w.version=await upload(post,slot.index,images,w.version)
            w.images=images
            if (item) w.props.push(item)
            else {
                w.props.splice(w.props.indexOf(previous),1)
                relink(w,'prop/'+previous.name)
            }
            next=item?.slot
            invalidate()
            if (slot===active()) $('propStatus').textContent=item?'PNG added.':'Prop removed.'
        } catch (e) {
            if (slot===active()) $('propStatus').textContent=e.message
        } finally {
            slot.loading=false
            if (slot===active()) {editProp(next);looks();links()}
        }
    }
    $('addProp').onclick=()=>$('propFile').click()
    $('propFile').onchange=e=>{
        const file=e.target.files[0]
        e.target.value=''
        if (file) changeImage(file)
    }
    $('deleteProp').onclick=()=>changeImage()

    select('trigger',triggers.map(k=>[k,triggerLabel(k)]))
    function links() {
        const w=current(),key=$('trigger').value
        const options=choices(active())
        for (const [k,v] of Object.entries(w.links)) if (!options.has(v)) delete w.links[k]
        select('destination',[['','Unassigned'],...options],w.links[key]||'')
        $('tryTrigger').disabled=!w.links[key]
        $('linked').replaceChildren(...Object.entries(w.links).map(([k,v])=>
            button(triggerLabel(k)+' → '+options.get(v),()=>{$('trigger').value=k;links()},k===key)))
    }
    $('trigger').onchange=links
    $('destination').onchange=()=>{
        const key=$('trigger').value,value=$('destination').value
        if (value) current().links[key]=value
        else delete current().links[key]
        $('triggerStatus').textContent=''
        links()
    }
    $('tryTrigger').onclick=()=>trigger(active(),$('trigger').value)
    function libraryChanged(kind,old,name) {
        if (old) relink(current(),kind+'/'+old,name && kind+'/'+name)
        links()
    }
    function refresh() {
        const w=current()
        if (w!==last) {
            last=w
            const parts=Object.entries(active().model.parts)
            $('parts').replaceChildren(...parts.map(([id,name])=>{
                const label=document.createElement('label')
                const choice=Object.assign(document.createElement('select'),{name:id})
                for (const [k,text] of [['','Default'],['true','Show'],['false','Hide']]) choice.add(new Option(text,k))
                label.append(name,choice)
                return label
            }))
            select('anchor',[['','Model frame'],...parts])
            $('triggerStatus').textContent=$('propStatus').textContent=''
            editOutfit(w.outfit)
            editProp()
            links()
        }
        const absent=Object.keys(limbChannels).filter(key=>!active().map[key])
        $('limbs').textContent=absent.length?'Unmapped body controls · '+absent.join(', '):'All body controls mapped.'
        looks()
    }
    return {refresh,trigger,libraryChanged}
}
