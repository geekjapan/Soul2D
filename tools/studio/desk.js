import {isView,paint,createRenderer,stage,post,view,cameraOutput} from './stage.js'
import {Motion,channels,bindings,mapPose,presets,demo} from './motion.js'
import {PerformanceMix,axes,ranges} from './performance.js'
import {Gesture} from './hands.js'
import {Wardrobe,cues,keys,saveProfile,loadProfile} from './wardrobe.js'
import {wardrobePanel} from './wardrobe_ui.js'
import {guestPanel} from './guest.js'
import {performancePanel} from './performance_ui.js'
import {Capture} from './camera.js'
import {Mixer} from './audio.js'
import {Recorder,supportsMedia} from './media.js'
import {waitForVideo} from './webm.js'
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
        return {model,index:i,source:i?'idle':'demo',motion:new Motion(),map:bindings(model.params),
            gesture:new Gesture(),wardrobe:new Wardrobe(),
            options:{...Object.fromEntries(Object.entries(ranges).map(([k,v])=>[k,v[3]])),blink:true,spring:true},
            clip:Object.keys(model.clips)[0],start:now(),away:false,external:{},raw:{},performance:new PerformanceMix(model)}
    })
    const active=()=>slots[Number($('actor').value)]
    for (const slot of slots) {
        slot.inputs={webcam:false,mic:false,body:false,cameraId:'',microphoneId:''}
        slot.device=new Capture(message=>{
            slot.status=message
            if (slot===active()) $('status').textContent=message
        },mixer,listDevices)
    }
    for (const id of ['webcam','body','mic']) $(id).onchange=()=>active().inputs[id]=$(id).checked
    const deviceKinds=[['cameraId','videoinput','camera'],['microphoneId','audioinput','microphone']]
    let devices=[]
    for (const [id] of deviceKinds) $(id).onchange=()=>{
        active().inputs[id]=$(id).value
        showDevices()
    }
    function showDevices() {
        for (const [id,kind,name] of deviceKinds) {
            const select=$(id),chosen=active().inputs[id]
            // Chromium on Windows exposes a second OS alias for the communications default.
            const choices=devices.filter(i=>i.kind===kind && i.deviceId && !['default','communications'].includes(i.deviceId))
            select.replaceChildren(new Option('Default '+name,''))
            for (const item of choices)
                select.add(new Option(item.label||name+' '+select.length,item.deviceId))
            if (chosen && !choices.some(i=>i.deviceId===chosen)) select.add(new Option('Disconnected '+name,chosen))
            select.value=chosen
        }
    }
    async function listDevices() {
        try {
            devices=await navigator.mediaDevices.enumerateDevices()
            showDevices()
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
        slot.performance.reset()
        slot.gesture=new Gesture()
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
        select.onchange=()=>{
            const slot=active()
            for (const [other,value] of Object.entries(slot.map)) {
                if (other!==key && value && value===select.value) {
                    slot.map[other]=''
                    mappings[other].value=''
                    $('mappingStatus').textContent='Moved '+select.selectedOptions[0].text+' from '+other+' to '+key+'.'
                }
            }
            slot.map[key]=select.value
            slot.performance.select(slot.performance.current,now(),slot.map)
            refresh()
        }
        mappings[key]=select
        label.append(key,select)
        $('bindings').append(label)
    }
    function play(slot,name) {
        if (slot.source==='clip') setSource(slot,'idle')
        if (!slot.performance.play(name,now())) return notice('Select a saved clip. Up to four can play at once.')
        invalidate()
        if (slot===active()) panel.refresh()
    }
    function stop(slot,name) {
        slot.performance.stop(name,now())
        if (slot===active()) panel.refresh()
    }
    const wardrobe=wardrobePanel(active,action,play,stop,invalidate,post)
    const panel=performancePanel(active,action,play,stop,now,wardrobe.libraryChanged)
    let mapped
    function refresh() {
        const slot=active()
        $('source').value=slot.source
        const remote=slot.source==='remote'
        $('source').disabled=$('calibrate').disabled=remote
        $('start').disabled=remote || !running
        for (const id of ['webcam','body','mic']) $(id).checked=slot.inputs[id]
        showDevices()
        $('status').textContent=slot.status
        $('source').querySelector('[value=external]').disabled=!info.external
        $('source').querySelector('[value=clip]').disabled=!slot.clip
        $('transport').hidden=slot.source!=='clip'
        $('clip').replaceChildren(...Object.keys(slot.model.clips).map(k=>new Option(k,k)))
        if (slot.clip) $('clip').value=slot.clip
        $('pause').textContent=slot.paused==null?'Pause':'Play'
        $('away').classList.toggle('active',slot.away)
        panel.refresh()
        wardrobe.refresh()
        for (const key of Object.keys(ranges)) {
            $(key).value=slot.options[key]
            $(key+'Value').textContent=slot.options[key]
        }
        for (const key of ['blink','spring']) $(key).checked=slot.options[key]
        if (mapped!==slot.map) {
            mapped=slot.map
            $('profileStatus').textContent=$('mappingStatus').textContent=''
            const choices=axes(slot.model.params)
            for (const [key,select] of Object.entries(mappings)) {
                select.replaceChildren(new Option('Unmapped',''))
                for (const [id,name] of choices) select.add(new Option(name,id))
                select.value=slot.map[key]||''
            }
        }
        $('gauges').textContent=Object.values(slot.map).filter(Boolean).length+' / '+Object.keys(channels).length+' channels mapped'
    }
    function action(slot,key) {
        invalidate()
        if (key==='away') slot.away=!slot.away
        else if (key==='heart'||key==='confetti') {slot.effect=key;slot.until=now()+2.4}
        else if (slot.performance.names().includes(key)) {
            if (slot.source==='clip') setSource(slot,'idle')
            slot.performance.select(key,now(),slot.map)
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
        if (e.repeat||e.ctrlKey||e.metaKey||e.altKey||e.target.matches('select,input,textarea')) return
        const key=shortcuts[Number(e.key)-1]
        if (key) action(active(),key)
        else if (keys.includes(e.key.toLowerCase())) wardrobe.trigger(active(),cues[keys.indexOf(e.key.toLowerCase())])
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
    function resetPose(slot) {
        slot.effect=''
        setSource(slot,slot.source==='remote'?'remote':'idle')
    }
    $('reset').onclick=()=>{
        active().motion.origin={}
        resetPose(active())
        active().away=false
        refresh()
    }
    $('start').onclick=()=>{
        if (!$('webcam').checked&&!$('mic').checked) return notice('Select camera or microphone first.')
        setSource(active(),'device')
        const {device,inputs}=active()
        device.start(inputs.webcam,inputs.mic,inputs.body,inputs).then(listDevices)
    }
    $('stop').onclick=()=>active().device.stop()
    function profileNotice(message) {
        $('profileStatus').textContent=message
        notice(message)
    }
    $('save').onclick=()=>{
        try {
            if (active().loading) return profileNotice('Wait for the current upload.')
            save(new Blob([saveProfile(active())],{type:'application/json'}),'Soul2D-profile.json')
            $('profileStatus').textContent='Profile prepared for download.'
        } catch(e) { profileNotice(e.message) }
    }
    $('load').onclick=()=>$('file').click()
    $('file').onchange=async e=>{
        const slot=active()
        const file=e.target.files[0]
        e.target.value=''
        if (!file) return
        if (slot.loading) return profileNotice('Wait for the current upload.')
        slot.loading=true
        try {
            await loadProfile(slot,file,post)
            invalidate()
            if (slot===active()) {
                slot.loading=false
                refresh()
                profileNotice('Profile loaded.')
            }
        } catch {
            if (slot===active()) profileNotice('Invalid profile or different model.')
        } finally { slot.loading=false }
    }
    let running=true,recordBusy=false,liveBusy=false,recordState='idle'
    const programReady=()=>shown>epoch && stage.height===Number($('height').value)
    const sendCamera=info.camera?cameraOutput(()=>running && programReady()):null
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
        for (const id of ['server','streamKey','bitrate','rateControl']) $(id).disabled=liveBusy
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
        broadcast.start(server,key,Number($('bitrate').value),$('rateControl').value)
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
    const guest=guestPanel(slots,setSource)
    async function halt() {
        running=false
        guest.shutdown()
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
        const effect=()=>slot.away?'away':(t<slot.until?slot.effect:'')
        if (slot.source==='clip') {
            guest.send(slot,null)
            const clip=slot.model.clips[slot.clip]
            return {zoom,offset,effect:effect(),...slot.wardrobe.project(),clip:slot.clip,
                frame:((slot.paused??(t-slot.start))/clip.dt)%clip.length}
        }
        slot.raw=slot.source==='demo'?demo(t-slot.start):slot.source==='device'?device.read():
            slot.source==='external'?slot.external:slot.source==='pad'?gamepad():{}
        if (slot.source==='device') {
            const edge=slot.gesture.sample(device.gestureTime(t),slot.raw,slot.wardrobe.links)
            if (edge) wardrobe.trigger(slot,edge)
        }
        const mix=slot.performance
        const lip=mix.microphone(slot.source==='device'?device:null,slot.options.micGain)
        let values=guest.receive(slot)
        if (!values) {
            const pose=slot.motion.sample(t,slot.raw,{...slot.options,...lip,strands:mix.strands})
            values=mapPose(pose,slot.map,slot.model.params)
        }
        mix.apply(values,t)
        guest.send(slot,values)
        const layers=mix.layers(t)
        return {zoom,offset,effect:effect(),...slot.wardrobe.project(),values,layers:layers.length?layers:undefined}
    }
    refresh()
    let frames=0,last=now()
    const pending=new Set()
    const render=createRenderer()
    let next=now(),failure
    async function display(frame) {
        if (!running || !frame || frame.seq<=shown || frame.seq<=epoch) return
        const first=!programReady()
        shown=frame.seq
        paint(frame)
        for (const [index,reason] of frame.skipped) {
            const slot=slots[index]
            const warnings=[]
            if (reason==='wardrobe' || reason==='both') {
                slot.wardrobe.clear()
                warnings.push('Outfit and props reset. Reload your profile.')
                if (slot===active()) $('propStatus').textContent=warnings.at(-1)
            }
            if (reason==='clip' || reason==='both') {
                slot.performance.playing=[]
                if (slot.source==='clip') setSource(slot,'idle')
                warnings.push('Clip playback stopped. Check the animation keys and masks.')
                if (slot===active()) $('mixStatus').textContent=warnings.at(-1)
            }
            invalidate()
            notice('Performer '+(Number(index)+1)+' · '+warnings.join(' '))
            if (slot===active()) refresh()
        }
        if (first) lockOutput()
        recorder.frame(frame.seq)
        broadcast.frame(frame.seq)
        panel.tick()
        guest.tick()
        $('level').value=mixer.level()
        $('mixState').textContent=$('mute').checked?'Muted':mixer.inputs?mixer.inputs+' mic(s) live':'No live mic'
        if (sendCamera) sendCamera().catch(e=>notice('Virtual camera · '+e.message))
        frames++
        if (now()-last>=1) {
            const cap=$('rate').dataset.limited
            const limit=cap?' · Stream catch-up ('+cap+' fps limit)':''
            $('rate').textContent=(frames/(now()-last)).toFixed(1)+' fps'+limit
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
                const key=packet[i].action
                if (cues.includes(key)) wardrobe.trigger(slot,key)
                else if (key) action(slot,key)
            })
            await wait(16)
        }
    }
    if (info.external) pollSignals().catch(e=>{failure=e})
    function control({actor,action:key,name}) {
        const slot=slots[actor-1]
        if (key==='clip' && slot.source!=='remote' && Object.hasOwn(slot.model.clips,name)) {
            slot.clip=name
            setSource(slot,'clip')
        } else if (cues.includes(key)) wardrobe.trigger(slot,key)
        else if (key==='mix') play(slot,name)
        else if (key==='expression') action(slot,name)
        else if (key==='stop') resetPose(slot)
        else if (key==='away' || key==='return') {
            if (slot.away!==(key==='away')) action(slot,'away')
        } else if (key==='heart' || key==='confetti') action(slot,key)
    }
    async function pollControl() {
        while (running) {
            const actors=slots.map(({source,away,model,performance:p})=>({
                source,away,expression:p.current,expressions:p.names(),mixes:p.mixes.map(x=>x.name),
                clips:source==='remote'?[]:Object.keys(model.clips)
                    .filter(x=>/^[^\p{C}\p{Z}\/\\]{1,96}$/u.test(x.replaceAll(' ','_'))).slice(0,64),
                playing:p.playing.map(x=>x.item.name),
            }))
            const state={actors,height:stage.height,record:recordBusy,broadcast:liveBusy}
            const result=await post('control',JSON.stringify(state))
            for (const command of await result.json()) control(command)
            await wait(125)
        }
    }
    if (info.mcp) pollControl().catch(e=>{failure=e})
    while (running) {
        const busy=waitForVideo(stage,pending.size)
        if (busy) await busy
        if (!running) break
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
            const task=render(body).then(display)
                .catch(error=>{failure=error}).finally(()=>pending.delete(task))
            pending.add(task)
            const target=Number($('fps').value)
            const rate=broadcast.renderRate(target)
            const stats=$('rate').dataset
            if (rate<target) {
                if (Number(stats.limited)!==rate) stats.limited=rate
            } else if (stats.limited) delete stats.limited
            const interval=1/rate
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
