import {VOWELS,Visemes} from './visemes.js'
import {axes} from './performance.js'
import {removeItem,saveExpression,saveMix} from './library.js'
import {springDefaults,springSources} from './motion.js'

const $=id=>document.getElementById(id)

function button(text,click) {
    const b=document.createElement('button')
    b.textContent=text
    b.onclick=click
    return b
}
function select(id,entries,value) {
    const el=$(id)
    el.replaceChildren(...Array.from(entries,([key,title])=>new Option(title,key)))
    if (value!=null) el.value=value
}
function setNumber(id,apply) {
    $(id).onchange=e=>{
        const el=e.target
        const x=el.valueAsNumber
        if (!Number.isFinite(x) || x<Number(el.min) || x>Number(el.max)) {
            el.value=el.defaultValue
            return
        }
        el.defaultValue=el.value
        apply(x)
    }
}
function decimal(id,x) {
    const el=$(id)
    // An agent command can refresh the panel while a person is still typing here.
    if (el!==document.activeElement || el.value===el.defaultValue) el.defaultValue=el.value=x
}
const labels={hair1:'Front hair',hair2:'Back hair',hairLeft:'Left hair',hairRight:'Right hair',cloth:'Clothing',
    head:'Head rotation',body:'Torso rotation',yaw:'Yaw',pitch:'Pitch',roll:'Roll'}

export const calibrate=({performance,device},kind)=>performance.voice.calibrate(kind,device.waveform())

export function performancePanel(active,action,play,stop,now,libraryChanged) {
    const current=()=>active().performance
    let last,heard
    const shown={}
    function learned() {
        const data=current().voice.profile()
        heard=JSON.stringify(data)
        for (const b of $('vowels').children) b.classList.toggle('active',Object.hasOwn(data.vowels,b.textContent))
        $('voiceStatus').textContent='Gate '+data.gate.toFixed(3)+' · Voice '+data.voice.toFixed(3)+' RMS'
    }
    function measure(kind) {
        const ok=calibrate(active(),kind)
        learned()
        $('voiceStatus').textContent=ok?'Saved · '+$('voiceStatus').textContent:
            kind==='silence'?'Start the microphone and wait for a quiet moment.':'Start the microphone and hold a clear vowel.'
    }
    $('silence').onclick=()=>measure('silence')
    $('voice').onclick=()=>measure('voice')
    $('voiceReset').onclick=()=>{current().voice=new Visemes();learned()}
    for (const k of VOWELS) $('vowels').append(button(k,()=>measure(k)))
    $('speech').onchange=()=>{
        current().speech=$('speech').value
        current().reading=undefined
        $('learn').hidden=current().speech!=='vowels'
    }
    function strand() {
        const key=$('strand').value,settings=current().strands[key]
        select('drive',springSources(key).map(k=>[k,labels[k]]),settings.source)
        for (const k of ['frequency','damping','strength']) decimal(k,settings[k])
        const axis=active().map[key]
        $('strandStatus').textContent=axis?'Mapped to '+axes(active().model.params).get(axis)
            :'Unmapped. Assign '+key+' in Parameter mapping.'
    }
    select('strand',Object.keys(springDefaults).map(k=>[k,labels[k]]))
    $('strand').onchange=strand
    $('drive').onchange=()=>current().strands[$('strand').value].source=$('drive').value
    for (const id of ['frequency','damping','strength']) setNumber(id,x=>current().strands[$('strand').value][id]=x)
    $('resetStrand').onclick=()=>{
        const key=$('strand').value
        current().strands[key]={...springDefaults[key]}
        strand()
    }
    function addAxis(axis,x) {
        if (!axis || $('expressionValues').querySelector('[data-axis="'+axis+'"]')) return
        const [id,j]=axis.split(':').map(Number)
        const p=active().model.params.find(p=>p.uuid===id)
        const label=document.createElement('label'),title=document.createElement('span')
        title.textContent=axes(active().model.params).get(axis)
        const slider=document.createElement('input'),number=document.createElement('input')
        for (const input of [slider,number]) Object.assign(input,{type:input===slider?'range':'number',min:p.min[j],
            max:p.max[j],step:'any',value:x??p.defaults[j]})
        number.dataset.axis=axis
        slider.oninput=()=>number.value=Number(slider.valueAsNumber.toFixed(4))
        number.oninput=()=>slider.value=number.value
        const remove=button('×',()=>label.remove())
        remove.setAttribute('aria-label','Remove '+title.textContent)
        label.append(title,slider,number,remove)
        $('expressionValues').append(label)
    }
    $('addAxis').onclick=()=>addAxis($('expressionAxis').value)
    setNumber('fade',x=>current().fade=x)
    function mask(item) {
        const clip=active().model.clips[$('mixClip').value]
        $('mixMask').replaceChildren()
        const names=axes(active().model.params)
        const body=Object.entries(active().map).filter(([k])=>
            /^(hand|wrist|body|shoulder|arm|elbow|thumb|index|middle|ring|little|hip|lean|pinch)/.test(k)).map(([,v])=>v)
        function add(kind,id,name) {
            const label=document.createElement('label'),input=document.createElement('input')
            const limb=body.includes(id)||/arm|hand|body|torso|wrist|finger|shoulder|腕|手|肩|指|体/i.test(name)
            Object.assign(input,{type:'checkbox',value:id,name:kind,checked:item?item[kind].includes(id):limb})
            input.dataset.body=limb?'1':'0'
            label.append(input,kind==='nodes'?'Form · '+name:name)
            $('mixMask').append(label)
        }
        for (const id of clip.targets) if (names.has(id)) add('targets',id,names.get(id))
        for (const [id,name] of Object.entries(clip.nodes)) add('nodes',Number(id),name)
    }
    $('mixClip').onchange=()=>mask()
    for (const key of ['Body','All','None']) $('select'+key).onclick=()=>{
        for (const input of $('mixMask').querySelectorAll('input'))
            input.checked=key==='All' || key==='Body' && input.dataset.body==='1'
    }
    const list=kind=>kind==='mix'?current().mixes:current().expressions
    const entry=(kind,name)=>list(kind).find(x=>x.name===name)
    function options(kind,name='') {
        shown[kind]=[list(kind),entry(kind,name)]
        select(kind,[['','Create new'],...list(kind).map(x=>[x.name,x.name])],name)
    }
    function edit(kind,name) {
        const item=entry(kind,name)
        options(kind,item?.name)
        $(kind+'Status').textContent=''
        $(kind+'Name').value=item?.name||''
        $(kind+'Mode').value=item?.mode||'replace'
        decimal(kind+'Fade',item?.fade??current().fade)
        if (kind==='expression') {
            $('deleteExpression').disabled=!item
            $('expressionValues').replaceChildren()
            for (const [key,value] of Object.entries(item?.values||{})) addAxis(key,value)
        } else {
            $('deleteMix').disabled=!item
            decimal('mixWeight',item?.weight??1)
            $('mixLoop').checked=item?.loop||false
            if (item) $('mixClip').value=item.clip
            if ($('mixClip').value) mask(item)
        }
    }
    function store(kind,remove) {
        const isMix=kind==='mix',old=$(kind).value,name=$(kind+'Name').value.trim()
        try {
            if (remove) removeItem(active(),kind,old)
            else {
                if (!old && entry(kind,name)) throw Error('This name is in use. Select it under Edit to change it.')
                const base={fade:$(kind+'Fade').valueAsNumber,mode:$(kind+'Mode').value}
                const rename=old?name:undefined
                if (isMix) {
                    const checked=key=>Array.from($('mixMask').querySelectorAll('input:checked'))
                        .filter(el=>el.name===key).map(el=>el.value)
                    saveMix(active(),old||name,{...base,clip:$('mixClip').value,weight:$('mixWeight').valueAsNumber,
                        loop:$('mixLoop').checked,targets:checked('targets'),nodes:checked('nodes').map(Number)},rename)
                } else {
                    const values=Object.fromEntries(Array.from($('expressionValues').querySelectorAll('[data-axis]'),
                        el=>[el.dataset.axis,el.valueAsNumber]))
                    saveExpression(active(),old||name,{...base,values},rename)
                }
            }
        } catch (e) { return $(kind+'Status').textContent=e.message }
        libraryChanged()
        edit(kind,remove?'':name)
        buttons()
        if (remove) refresh()
        else if (isMix) play(active(),name)
        else action(active(),name)
    }
    for (const [kind,suffix] of [['expression','Expression'],['mix','Mix']]) {
        $(kind).onchange=()=>edit(kind,$(kind).value)
        $('store'+suffix).onclick=()=>store(kind,false)
        $('delete'+suffix).onclick=()=>store(kind,true)
    }

    function buttons() {
        const {expressions,mixes}=current()
        $('customPresets').hidden=!expressions.length
        $('cues').hidden=!mixes.length
        $('customPresets').replaceChildren(...expressions.map(({name})=>{
            const b=button(name,()=>action(active(),name))
            b.dataset.action=name
            return b
        }))
        $('cues').replaceChildren(...mixes.map(({name})=>{
            const b=button('▶ '+name,()=>{
                if (current().playing.some(x=>x.item.name===name && x.stop==null)) stop(active(),name)
                else play(active(),name)
            })
            b.dataset.mix=name
            return b
        }),button('Stop clips',()=>stop(active())))
    }
    let updated=0
    function meters() {
        const {reading,speech,playing}=current()
        const vowel=speech==='vowels'?(reading?.vowel??reading?.state??'No input'):''
        if ($('vowel').textContent!==vowel) $('vowel').textContent=vowel
        for (const b of $('cues').children) if (b.dataset.mix) {
            const on=playing.some(x=>x.item.name===b.dataset.mix && x.stop==null)
            if (on!==b.classList.contains('active')) {
                b.classList.toggle('active',on)
                b.textContent=(on?'■ ':'▶ ')+b.dataset.mix
            }
        }
    }
    function refresh() {
        if (last!==current()) {
            last=current()
            learned()
            select('expressionAxis',axes(active().model.params))
            const clips=Object.entries(active().model.clips).filter(([,x])=>x.targets.length||Object.keys(x.nodes).length)
            select('mixClip',clips.map(([name])=>[name,name]))
            $('mixEditor').hidden=!clips.length
            $('mixHelp').hidden=!!clips.length
            edit('expression')
            edit('mix')
            buttons()
        } else for (const kind of ['expression','mix']) {
            const [items,item]=shown[kind]
            if (items===list(kind)) continue
            // Keep what is being typed unless the entry under edit is the one that changed.
            const name=$(kind).value
            if (entry(kind,name)===item) options(kind,name)
            else edit(kind,name)
            buttons()
        }
        $('speech').value=last.speech
        $('learn').hidden=last.speech!=='vowels'
        // Leave the answer to the last measurement on screen until the voice profile changes.
        if (heard!==JSON.stringify(last.voice.profile())) learned()
        decimal('fade',last.fade)
        strand()
        for (const el of document.querySelectorAll('[data-action]'))
            el.classList.toggle('active',current().current===el.dataset.action)
        meters()
    }
    return {refresh,tick(){
        if (now()-updated>.075) {updated=now();meters()}
    }}
}
