import {isView,paint,readFrame,stage,post,view} from './stage.js'
import {Motion,channels,bindings,mapPose,presets,demo,clamp} from './motion.js'
import {Capture} from './camera.js'
import {Mixer} from './audio.js'
import {Recorder,supportsMedia} from './media.js'
import {Broadcast} from './live.js'

const $=id=>document.getElementById(id)
const notice=message=>$('notice').textContent=message
const now=()=>performance.now()/1000
const wait=ms=>new Promise(resolve=>setTimeout(resolve,ms))
const save=(blob,name)=>{
    const link=document.createElement('a')
    link.download=name
    link.href=URL.createObjectURL(blob)
    link.click()
    setTimeout(()=>URL.revokeObjectURL(link.href),2000)
}
const ranges={
    zoom:['Zoom',.75,5,1],offset:['Vertical',-1,1,0],gain:['Sensitivity',.25,3,1],
    smoothing:['Filter (s)',0,.35,.06],prediction:['Lead (s)',0,.08,.015],micGain:['Lip sensitivity',1,50,12],
}
function gamepad() {
    const pad=Array.from(navigator.getGamepads?.()||[]).find(Boolean)
    if (!pad) return {}
    const [yaw,pitch,roll,gazeY]=pad.axes
    return {yaw,pitch:-pitch,roll,gazeY:-gazeY,mouth:pad.buttons[7]?.value,
        eyeL:1-(pad.buttons[4]?.value||0),eyeR:1-(pad.buttons[5]?.value||0)}
}

async function run() {
    if (isView) return view()
    document.body.className='desk'
    $('desk').hidden=false
    $('screen').append(stage)
    const info=await (await post('info')).json()
    let seq=info.seq,epoch=seq,shown=seq
    function invalidate() {
        epoch=seq
        lockOutput()
    }
    for (const [h,w] of Object.entries(info.program)) $('height').add(new Option(w+' × '+h,h))
    for (const s of info.sizes) $('size').add(new Option(s,s))
    $('height').value=info.height
    $('height').disabled=info.camera
    $('size').value=384
    for (const id of ['height','size','background']) $(id).onchange=invalidate
    const program=location.origin+'/#view='+info.output
    $('output').onclick=()=>window.open(program,'_blank','noopener')
    $('copy').onclick=()=>navigator.clipboard.writeText(program).then(()=>{
        notice('Copied. Set the OBS Browser Source to '+stage.width+' × '+stage.height+'.')
    }).catch(()=>notice(program))
    const mixer=new Mixer()
    $('webcam').disabled=$('body').disabled=!info.vision
    $('availability').textContent=(info.vision?'Local tracking available.':'Camera needs local tracking assets.')+
        (info.external?' · Local OSC / JSON enabled.':'')+(info.camera?' · Virtual camera on.':'')
    const slots=info.actors.map((model,i)=>{
        $('actor').add(new Option(info.actors.length>1?(i+1)+' · '+model.name:model.name,i))
        return {model,source:i?'idle':'demo',motion:new Motion(),map:bindings(model.params),
            options:{...Object.fromEntries(Object.entries(ranges).map(([k,v])=>[k,v[3]])),blink:true,spring:true},
            clip:Object.keys(model.clips)[0],start:now(),preset:'neutral',away:false,external:{},raw:{}}
    })
    const active=()=>slots[Number($('actor').value)]
    for (const slot of slots) {
        slot.inputs={webcam:false,mic:false,body:false,cameraId:'',microphoneId:''}
        slot.device=new Capture(message=>{
            slot.status=message
            if (slot===active()) $('status').textContent=message
        },mixer)
    }
    for (const id of ['webcam','body','mic']) $(id).onchange=()=>active().inputs[id]=$(id).checked
    for (const id of ['cameraId','microphoneId']) $(id).onchange=()=>active().inputs[id]=$(id).value
    async function listDevices() {
        try {
            const list=await navigator.mediaDevices.enumerateDevices()
            for (const [id,kind,name] of [['cameraId','videoinput','camera'],['microphoneId','audioinput','microphone']]) {
                const select=$(id)
                select.replaceChildren(new Option('Default '+name,''))
                for (const item of list.filter(i=>i.kind===kind && i.deviceId && i.deviceId!=='default'))
                    select.add(new Option(item.label||name+' '+select.length,item.deviceId))
                const chosen=active().inputs[id]
                if (chosen && !list.some(i=>i.deviceId===chosen)) select.add(new Option('Disconnected '+name,chosen))
                select.value=chosen
            }
        } catch { notice('Device names may require browser permission.') }
    }
    $('devices').onclick=listDevices
    navigator.mediaDevices?.addEventListener('devicechange',listDevices)
    function adjustMix() {
        const volume=Number($('volume').value)
        $('volumeValue').textContent=Math.round(volume*100)+'%'
        mixer.set(volume,$('mute').checked)
    }
    $('mute').onchange=$('volume').oninput=adjustMix
    function setSource(slot,source) {
        invalidate()
        slot.source=source
        slot.start=now()
        slot.paused=null
        slot.motion.reset()
        slot.motion.origin={}
        slot.preset='neutral'
        slot.raw={}
        if (slot===active()) refresh()
    }
    for (const [key,[title,min,max]] of Object.entries(ranges)) {
        const label=document.createElement('label')
        const input=document.createElement('input')
        const value=document.createElement('output')
        Object.assign(input,{id:key,type:'range',min,max,step:.005})
        value.id=key+'Value'
        input.oninput=()=>{value.textContent=input.value;active().options[key]=Number(input.value)}
        if (key==='zoom' || key==='offset') input.onchange=invalidate
        label.append(title,input,value)
        $((key==='zoom'||key==='offset')?'framing':'tuning').append(label)
    }
    const mappings={}
    for (const key of Object.keys(channels)) {
        const label=document.createElement('label')
        const select=document.createElement('select')
        select.onchange=()=>active().map[key]=select.value
        mappings[key]=select
        label.append(key,select)
        $('bindings').append(label)
    }
    function refresh() {
        const slot=active()
        $('source').value=slot.source
        for (const id of ['webcam','body','mic']) $(id).checked=slot.inputs[id]
        for (const id of ['cameraId','microphoneId']) $(id).value=slot.inputs[id]
        $('status').textContent=slot.status
        $('source').querySelector('[value=external]').disabled=!info.external
        $('source').querySelector('[value=clip]').disabled=!slot.clip
        $('transport').hidden=slot.source!=='clip'
        $('clip').replaceChildren(...Object.keys(slot.model.clips).map(k=>new Option(k,k)))
        if (slot.clip) $('clip').value=slot.clip
        $('pause').textContent=slot.paused==null?'Pause':'Play'
        $('away').classList.toggle('active',slot.away)
        for (const el of $('presets').children) el.classList.toggle('active',slot.preset===el.dataset.action)
        for (const key of Object.keys(ranges)) {
            $(key).value=slot.options[key]
            $(key+'Value').textContent=slot.options[key]
        }
        for (const key of ['blink','spring']) $(key).checked=slot.options[key]
        for (const [key,select] of Object.entries(mappings)) {
            select.replaceChildren(new Option('Unmapped',''))
            for (const p of slot.model.params) {
                for (let j=0;j<(p.is_vec2?2:1);j++) {
                    select.add(new Option(p.name+(p.is_vec2?(j?' Y':' X'):''),p.uuid+':'+j))
                }
            }
            select.value=slot.map[key]||''
        }
        $('gauges').textContent=Object.values(slot.map).filter(Boolean).length+' / '+Object.keys(channels).length+' channels mapped'
    }
    function action(slot,key) {
        invalidate()
        if (key==='away') slot.away=!slot.away
        else if (key==='heart'||key==='confetti') {slot.effect=key;slot.until=now()+2.4}
        else if (Object.hasOwn(presets,key)) {
            if (slot.source==='clip') setSource(slot,'idle')
            slot.preset=key
            slot.away=false
        }
        if (slot===active()) refresh()
    }
    const shortcuts=[...Object.keys(presets),'heart','confetti','away']
    for (const [i,name] of Object.keys(presets).entries()) {
        const button=document.createElement('button')
        button.dataset.action=name
        button.textContent=(i+1)+' '+name
        button.onclick=()=>action(active(),name)
        $('presets').append(button)
    }
    for (const key of ['heart','confetti','away']) $(key).onclick=()=>action(active(),key)
    document.onkeydown=e=>{
        if (e.repeat||e.ctrlKey||e.metaKey||e.altKey||e.target.matches('select,input')) return
        const key=shortcuts[Number(e.key)-1]
        if (key) action(active(),key)
    }
    $('actor').onchange=refresh
    $('source').onchange=()=>setSource(active(),$('source').value)
    $('clip').onchange=()=>{active().clip=$('clip').value;setSource(active(),'clip')}
    $('pause').onclick=()=>{
        const slot=active()
        if (slot.paused==null) slot.paused=now()-slot.start
        else {slot.start=now()-slot.paused;slot.paused=null}
        refresh()
    }
    for (const key of ['blink','spring']) $(key).onchange=()=>active().options[key]=$(key).checked
    $('calibrate').onclick=()=>{
        const current=active().source==='device'?active().device.read():active().raw
        if (!Number.isFinite(current.yaw)) return notice('Wait for a tracked face before setting neutral.')
        active().motion.calibrate(current)
        notice('Neutral pose set.')
    }
    $('reset').onclick=()=>{setSource(active(),'idle');active().away=false;active().effect='';refresh()}
    $('start').onclick=()=>{
        if (!$('webcam').checked&&!$('mic').checked) return notice('Select camera or microphone first.')
        setSource(active(),'device')
        const {device,inputs}=active()
        device.start(inputs.webcam,inputs.mic,inputs.body,inputs).then(listDevices)
    }
    $('stop').onclick=()=>active().device.stop()
    $('save').onclick=()=>{
        const {model,map,options,motion}=active()
        save(new Blob([JSON.stringify({version:1,profile:model.profile,map,options,origin:motion.origin},null,2)],
            {type:'application/json'}),'Soul2D-profile.json')
    }
    $('load').onclick=()=>$('file').click()
    $('file').onchange=async e=>{
        const slot=active()
        try {
            const file=e.target.files[0]
            if (file.size>65536) throw Error()
            const p=JSON.parse(await file.text())
            if (p.version!==1 || p.profile!==slot.model.profile) throw Error()
            const options={}
            for (const [k,[,min,max]] of Object.entries(ranges)) {
                const x=p.options[k]
                if (!Number.isFinite(x)||x<min||x>max) throw Error()
                options[k]=x
            }
            for (const k of ['blink','spring']) options[k]=!!p.options[k]
            const map={}
            for (const key of Object.keys(channels)) {
                const value=p.map[key]||''
                if (value && !slot.model.params.some(a=>value===a.uuid+':0'||(a.is_vec2&&value===a.uuid+':1'))) throw Error()
                map[key]=value
            }
            if (!Object.values(p.origin).every(x=>Number.isFinite(x)&&Math.abs(x)<=1)) throw Error()
            Object.assign(slot,{options,map})
            slot.motion.calibrate(p.origin)
            invalidate()
            refresh()
            notice('Profile loaded.')
        } catch { notice('Invalid profile or different model.') }
        e.target.value=''
    }
    let running=true,recordBusy=false,liveBusy=false,recordState='idle'
    const programReady=()=>shown>epoch && stage.height===Number($('height').value)
    function lockOutput() {
        $('height').disabled=info.camera || recordBusy || liveBusy
        const startingBlocked=!supportsMedia || !programReady()
        $('capture').disabled=!running || recordState==='exporting' ||
            (recordBusy ? recordState!=='recording' : startingBlocked)
        $('broadcast').disabled=!running || (liveBusy ? $('liveStatus').dataset.state==='stopping' : startingBlocked)
    }
    function showBroadcast(state,message) {
        liveBusy=!['idle','failed'].includes(state)
        $('liveStatus').dataset.state=state
        $('liveStatus').textContent=message
        $('broadcast').classList.toggle('live',liveBusy)
        $('broadcast').textContent=liveBusy?'Stop broadcast':'Start broadcast'
        for (const id of ['server','streamKey','bitrate']) $(id).disabled=liveBusy
        lockOutput()
        if (state==='failed') $('liveStatus').scrollIntoView({block:'nearest'})
    }
    const broadcast=new Broadcast(mixer,showBroadcast)
    lockOutput()
    $('broadcast').onclick=()=>{
        if (liveBusy) return broadcast.stop()
        if (!programReady()) return showBroadcast('failed','Wait for the program frame.')
        const server=$('server').value.trim(),key=$('streamKey').value
        if (!server || !key) {
            $(server?'streamKey':'server').focus()
            return showBroadcast('failed','Enter your stream server and key.')
        }
        $('streamKey').value=$('server').value=''
        broadcast.start(server,key,Number($('bitrate').value))
    }
    const recorder=new Recorder(mixer,(state,message)=>{
        recordState=state
        recordBusy=['starting','recording','stopping'].includes(state)
        $('recordStatus').textContent=message
        $('capture').textContent=state==='recording'?'Stop recording':'Record WebM'
        $('capture').classList.toggle('live',state==='recording')
        $('download').disabled=$('editable').disabled=$('split').disabled=state!=='saved'
        $('quit').disabled=state==='exporting'
        lockOutput()
    })
    $('recordStatus').textContent=supportsMedia?'Saved under '+info.recordings:'This browser cannot record WebM.'
    $('capture').onclick=()=>{
        if (recorder.state==='recording') return recorder.stop()
        if (!programReady()) return notice('Wait for the program frame.')
        recorder.start()
    }
    $('download').onclick=()=>recorder.download().catch(e=>notice(e.message))
    $('editable').onclick=()=>recorder.export()
    $('split').onclick=()=>recorder.export(Number($('clipLength').value))
    async function halt() {
        running=false
        $('start').disabled=$('capture').disabled=$('broadcast').disabled=true
        $('streamKey').value=''
        const saved=Promise.all([recorder.stop(),broadcast.stop()])
        for (const s of slots) s.device.stop()
        await saved
        mixer.close()
    }
    window.addEventListener('pagehide',halt)
    $('quit').onclick=async()=>{await halt();await post('quit');location.replace('about:blank')}
    function command(slot,t) {
        const {device}=slot
        const {zoom,offset}=slot.options
        const effect=slot.away?'away':(t<slot.until?slot.effect:'')
        if (slot.source==='clip') {
            const clip=slot.model.clips[slot.clip]
            return {zoom,offset,effect,clip:slot.clip,frame:((slot.paused??(t-slot.start))/clip.dt)%clip.length}
        }
        slot.raw=slot.source==='demo'?demo(t-slot.start):slot.source==='device'?device.read():
            slot.source==='external'?slot.external:slot.source==='pad'?gamepad():{}
        const audio=slot.source==='device'?device.level(slot.options.micGain):undefined
        const pose=slot.motion.sample(t,slot.raw,{...slot.options,audio,preset:slot.preset})
        return {zoom,offset,effect,values:mapPose(pose,slot.map,slot.model.params)}
    }
    refresh()
    let frames=0,last=now()
    const pending=new Set()
    let next=now(),failure,sending=false
    async function display(frame) {
        if (!running || !frame || frame.seq<=shown || frame.seq<=epoch) return
        const first=!programReady()
        shown=frame.seq
        paint(frame)
        if (first) lockOutput()
        recorder.frame(frame.seq)
        broadcast.frame()
        $('level').value=mixer.level()
        $('mixState').textContent=$('mute').checked?'Muted':mixer.inputs?mixer.inputs+' mic(s) live':'No live mic'
        if (info.camera && !sending) {
            sending=true
            const pixels=stage.getContext('2d').getImageData(0,0,stage.width,stage.height).data
            post('camera',pixels).catch(e=>{failure=e}).finally(()=>{sending=false})
        }
        frames++
        if (now()-last>=1) {
            $('rate').textContent=(frames/(now()-last)).toFixed(1)+' fps'
            const {face,body}=active().device.stats()
            $('cadence').textContent=face.frames?'Face '+face.hz+' Hz'+(body.frames?' · Body '+body.hz+' Hz':''):''
            last=now()
            frames=0
        }
    }
    async function pollSignals() {
        while (running) {
            const packet=await (await post('signals')).json()
            slots.forEach((slot,i)=>{
                slot.external=packet[i].values
                if (packet[i].action) action(slot,packet[i].action)
            })
            await wait(16)
        }
    }
    if (info.external) pollSignals().catch(e=>{failure=e})
    while (running) {
        const start=now()
        try {
            if (failure) {
                const error=failure
                failure=null
                throw error
            }
            const t=now()
            const body={actors:slots.map(s=>command(s,t)),size:Number($('size').value),background:$('background').value,
                seq:++seq,epoch,height:Number($('height').value)}
            const task=post('render',JSON.stringify(body)).then(readFrame).then(display)
                .catch(error=>{failure=error}).finally(()=>pending.delete(task))
            pending.add(task)
            const interval=1/Number($('fps').value)
            next=Math.max(start,next)+interval
            if (pending.size>=info.workers) await Promise.race(pending)
        } catch (e) {
            if (e instanceof TypeError || e.name==='TimeoutError') {
                halt()
                notice('Studio disconnected. Devices stopped. Reopen Studio to reconnect.')
                break
            }
            notice(e.message)
            await wait(500)
        }
        const delay=1000*(next-now())
        if (delay>0) await wait(delay)
    }
}
run().catch(e=>{document.body.className='desk';$('desk').hidden=false;notice(e.message)})
