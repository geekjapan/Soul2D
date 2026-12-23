import {limbChannels} from './hands.js'
import {link,removeItem,removeProp,saveOutfit,saveProp} from './library.js'
import {validName} from './performance.js'
import {choices,cues,keys,placement,triggers} from './wardrobe.js'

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

export function wardrobePanel(active,action,play,stop,invalidate,post) {
    const current=()=>active().wardrobe
    let last,shown,edited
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
        $('addProp').disabled=w.props.length>=8 || active().loading
        $('deleteProp').disabled=!!active().loading
    }
    function outfits(name) {
        const list=current().outfits
        edited=list.find(x=>x.name===name)
        select('outfit',[['','New outfit'],...list.map(x=>[x.name,x.name])],name)
    }
    function editOutfit(name='') {
        const w=current()
        const item=w.outfits.find(x=>x.name===name)
        outfits(name)
        $('outfitName').value=name
        $('deleteOutfit').disabled=!item
        $('outfitStatus').textContent=''
        for (const el of $('parts').children)
            el.lastChild.value=String(item?.visibility[el.lastChild.name]??'')
    }
    function store(remove) {
        const old=$('outfit').value,name=$('outfitName').value.trim()
        try {
            if (remove) removeItem(active(),'outfit',old)
            else {
                if (!old && current().outfits.some(x=>x.name===name))
                    throw Error('This name is in use. Select it under Edit to change it.')
                const visibility={}
                for (const el of $('parts').querySelectorAll('select'))
                    if (el.value) visibility[el.name]=el.value==='true'
                saveOutfit(active(),old||name,{visibility},old?name:undefined)
                current().outfit=name
            }
        } catch (e) { return $('outfitStatus').textContent=e.message }
        editOutfit(remove?'':name)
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
    function place(patch) {
        saveProp(active(),selected().name,patch).catch(e=>$('propStatus').textContent=e.message)
    }
    $('anchor').onchange=()=>{
        place({node:$('anchor').value===''?null:Number($('anchor').value)})
        invalidate()
    }
    $('visible').onchange=()=>fire(active(),'prop/'+selected().name)
    $('behind').onchange=()=>{place({behind:$('behind').checked});invalidate()}
    for (const [key,[title,min,max,step]] of Object.entries(placement)) {
        const label=document.createElement('label')
        const input=Object.assign(document.createElement('input'),{id:'prop-'+key,type:'range',min,max,step})
        const output=Object.assign(document.createElement('output'),{id:input.id+'-value'})
        input.oninput=()=>{output.textContent=input.value;place({[key]:input.valueAsNumber})}
        input.onchange=invalidate
        label.append(title,input,output)
        $('placement').append(label)
    }
    for (const [id,delta] of [['backward',-1],['forward',1]]) $(id).onclick=()=>{
        const item=selected()
        place({position:current().props.indexOf(item)+delta})
        editProp(item.slot)
        invalidate()
    }
    async function changeImage(file) {
        const slot=active(),w=slot.wardrobe
        let name=selected()?.name,next=selected()?.slot
        $('addProp').disabled=$('deleteProp').disabled=true
        $('propStatus').textContent='Updating props…'
        try {
            if (file) {
                const base=file.name.replace(/\.png$/i,'').trim().slice(0,42)
                const root=name=validName(base)?base:'Prop'
                for (let i=2;w.props.some(x=>x.name===name);i++) name=root+' '+i
                await saveProp(slot,name,{},file,undefined,post)
            } else await removeProp(slot,name,post)
            next=w.props.find(x=>x.name===name)?.slot
            invalidate()
            if (slot===active()) $('propStatus').textContent=file?'PNG added.':'Prop removed.'
        } catch (e) {
            if (slot===active()) $('propStatus').textContent=e.message
        } finally {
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
    const versions=()=>[current().outfits,current().props,current().links,active().performance.expressions,
        active().performance.mixes]
    function links() {
        const w=current(),key=$('trigger').value
        const options=choices(active())
        shown=versions()
        select('destination',[['','Unassigned'],...options],w.links[key]||'')
        $('tryTrigger').disabled=!w.links[key]
        $('linked').replaceChildren(...Object.entries(w.links).map(([k,v])=>
            button(triggerLabel(k)+' → '+options.get(v),()=>{$('trigger').value=k;links()},k===key)))
    }
    $('trigger').onchange=links
    $('destination').onchange=()=>{
        link(active(),$('trigger').value,$('destination').value||null)
        $('triggerStatus').textContent=''
        links()
    }
    $('tryTrigger').onclick=()=>trigger(active(),$('trigger').value)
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
        } else if (versions().some((x,i)=>x!==shown[i])) {
            // Keep what is being typed unless the outfit under edit is the one that changed.
            const name=$('outfit').value,item=w.outfits.find(x=>x.name===name)
            if (item===edited) outfits(name)
            else editOutfit(item?.name)
            editProp(selected()?.slot)
            links()
        }
        const absent=Object.keys(limbChannels).filter(key=>!active().map[key])
        $('limbs').textContent=absent.length?'Unmapped body controls · '+absent.join(', '):'All body controls mapped.'
        looks()
    }
    return {refresh,fire,trigger,libraryChanged:links}
}
