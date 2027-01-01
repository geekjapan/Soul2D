import {isView,headless,paint,createRenderer,createRenderClock,stage,post,view,cameraOutput,snapshot} from './stage.js'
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
import {AgentLayer} from './agent_motion.js'
import {Voice} from './voice.js'
import {createAgent,repeat} from './agent_desk.js'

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

const kind=headless?'headless':'window'
const desk=Array.from(crypto.getRandomValues(new Uint8Array(16)),x=>x.toString(16).padStart(2,'0')).join('')
const getInfo=async()=>(await post('info')).json()
const tell=(path,data)=>post(path,JSON.stringify(data)).then(res=>res.json())

const outcomes={queued:'Waiting',applied:'Started',settled:'In place',ended:'Done',replaced:'Replaced',
    cancelled:'Stopped',refused:'Refused',expired:'Not taken',failed:'Failed'}
const reasons={grant_required:'Needs your permission',paused_by_operator:'Refused while paused',
    held_by_operator:'Refused, you hold this',person_only:'Refused, only you may',audio_locked:'Needs a click here'}
const rights={record:'record',devices:'use the camera and microphone',guest:'connect a guest',broadcast:'go live'}
const listed=items=>items.length<2?items.join():items.slice(0,-1).join(', ')+' and '+items.at(-1)

// Who is in control, for the page that performs and for one that watches. pausing runs before the host knows.
function agentPanel(pausing=()=>{}) {
    let agent={paused:false,grants:[]},drawn={},seen=[],silent=false
    const boxes=Array.from($('agentGrants').querySelectorAll('input'))
    // Write only what changed, so that focus stays and a screen reader hears each thing once.
    function draw(name,value,write) {
        const text=JSON.stringify(value)
        if (drawn[name]===text) return
        drawn[name]=text
        write(value)
    }
    async function change(patch) {
        try { show(await tell('agent',patch)) }
        catch (error) {
            drawn={}
            notice('The agent setting did not reach Studio. '+error.message)
        }
    }
    const pause=async()=>{
        pausing(true)
        await change({paused:true})
        pausing(false)
    }
    const allow=(name,on)=>change({grants:Object.keys(rights).filter(x=>x===name?on:agent.grants.includes(x))})
    $('agentPause').onclick=()=>agent.paused?change({paused:false}):pause()
    for (const box of boxes) box.onchange=()=>allow(box.value,box.checked)
    document.addEventListener('keydown',e=>{
        if (e.key.toLowerCase()!=='p' || e.repeat || e.ctrlKey || e.metaKey || e.altKey || agent.paused) return
        if (!e.target.matches('select,textarea,input:not([type=checkbox],[type=range])')) pause()
    })
    function describe({state,grants}) {
        if (state==='paused')
            return 'You paused the agent. Only you control the desk. The agent can still stop things '+
                'and take pictures. A clip, recording or broadcast goes on until you stop it.'
        if (state==='off') return 'No agent is connected. Only you control the desk.'
        const granted=Object.keys(rights).filter(x=>grants.includes(x)).map(x=>rights[x])
        return 'You share the desk with an agent. It can '+
            listed(['move performers','change looks',...granted])+'. Pause stops it at once.'
    }
    function show(next,actors=seen,locked=silent) {
        agent=next
        seen=actors
        silent=locked
        const {state,paused,grants,wanted,destinations,log}=agent
        draw('state',state,()=>{
            $('agentBadge').textContent=state[0].toUpperCase()+state.slice(1)
            $('agentBadge').dataset.state=state
            $('agentPause').textContent=paused?'Resume agent':'Pause agent'
        })
        const held=actors.filter(x=>x.agent && Object.keys(x.agent).length || x.speaking)
        draw('text',describe(agent),text=>$('agentText').textContent=text)
        draw('holds',held.map(({actor,agent:channels,speaking})=>'Agent moves performer '+actor+': '+
            [...Object.keys(channels??{}),...(speaking?['voice']:[])].join(', ')),lines=>{
            $('agentHolds').hidden=!lines.length
            $('agentHolds').textContent=lines.join(' · ')
        })
        draw('locked',locked,()=>$('agentSound').hidden=!locked)
        draw('grants',grants,()=>{for (const box of boxes) box.checked=grants.includes(box.value)})
        draw('wanted',wanted,()=>$('agentWanted').replaceChildren(...wanted.map(name=>{
            const row=document.createElement('div'),button=document.createElement('button')
            button.textContent='Allow'
            button.setAttribute('aria-label','Allow the agent to '+rights[name])
            button.onclick=()=>allow(name,true)
            row.append('The agent asks to '+rights[name]+'.',button)
            return row
        })))
        draw('destinations',[destinations,grants.includes('broadcast')],()=>{
            const names=destinations.map(({name,secure})=>
                'the server '+(name==='desk'?'you entered':'from the launch')+(secure?'':' (not encrypted)'))
            $('armStatus').textContent=names.length?'The agent can use '+listed(names)+
                (grants.includes('broadcast')?'.':', once you allow it to go live under Agent permissions.'):''
        })
        draw('log',log,()=>$('agentLog').replaceChildren(...log.toReversed().map(({tool,actor,state,code})=>{
            const [row,what,end]=['li','span','span'].map(x=>document.createElement(x))
            what.textContent=tool.replace('studio_','')+(actor?' · performer '+actor:'')
            end.textContent=reasons[code]??outcomes[state]+(code?': '+code.replaceAll('_',' '):'')
            if (code) row.dataset.bad=''
            row.append(what,end)
            return row
        })))
    }
    return show
}

// Another page performs. Show its program and wait for a click, or go on by itself if that page is gone.
async function watch(info) {
    const show=agentPanel()
    const owners={headless:'The agent performs in a browser without a window.',
        window:'Another page performs the show.'}
    document.body.className='desk console'
    $('consolePanel').hidden=false
    $('rate').textContent='Watching'
    let watching=true,claim=false,wake
    $('perform').onclick=()=>{
        claim=true
        wake?.()
    }
    view(info.output,()=>watching)
    const began=now()
    while (!claim) {
        try { await tell('control',{desk,watch:true,kind}) }
        catch ({code,info:reply}) {
            if (code==='not_owner') {
                const {owner,agent,status}=reply
                // A window that was closed must not come back as a performer. A reload must.
                if (!owner && (headless || now()-began<4)) break
                show(agent,status?.actors)
                $('consoleText').textContent=owner?owners[owner.kind]+' You can still pause the agent here.':
                    'No page performs the show. Press Perform here to go on with it.'
            } else $('consoleText').textContent='Studio does not answer.'
        }
        if (!claim) await new Promise(resolve=>{
            wake=resolve
            setTimeout(resolve,250)
        })
    }
    watching=false
    $('rate').textContent='Starting'
    $('consolePanel').hidden=true
    document.body.className='desk'
    return claim
}

async function run() {
    if (isView) return view()
    document.body.className='desk'
    $('desk').hidden=false
    $('screen').append(stage)
    const first=await getInfo()
    const program=location.origin+'/#view='+first.output
    $('output').onclick=()=>window.open(program,'_blank','noopener')
    $('copy').onclick=()=>navigator.clipboard.writeText(program).then(()=>{
        notice('Copied. Set the OBS Browser Source to '+stage.width+' × '+stage.height+'.')
    }).catch(()=>notice(program))
    $('quit').onclick=async()=>{await post('quit');location.replace('about:blank')}
    // A reload of the page that performs goes on at once. It does not wait for its own silence to be noticed.
    const [{type}]=performance.getEntriesByType('navigation')
    let claim=type==='reload' && sessionStorage.getItem('performing')!==null
    sessionStorage.removeItem('performing')
    if (!claim) {
        try { await tell('control',{desk,watch:true,kind}) }
        catch ({info}) { if (info?.owner) claim=await watch(first) }
    }
    return perform(await getInfo(),claim)
}

async function perform(info,claim) {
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
    const mixer=new Mixer(),voice=new Voice(mixer)
    $('webcam').disabled=$('body').disabled=!info.vision
    $('availability').textContent=(info.vision?'Local tracking available.':'Camera needs local tracking assets.')+
        (info.external?' · Local OSC / JSON enabled.':'')+(info.camera?' · Virtual camera on.':'')
    const slots=info.actors.map((model,i)=>{
        $('actor').add(new Option(info.actors.length>1?(i+1)+' · '+model.name:model.name,i))
        return {model,index:i,source:i || headless?'idle':'demo',motion:new Motion(),map:bindings(model.params),
            gesture:new Gesture(),wardrobe:new Wardrobe(),agent:new AgentLayer(i),turn:0,
            options:{...Object.fromEntries(Object.entries(ranges).map(([k,v])=>[k,v[3]])),
                blink:true,spring:true,life:'auto'},
            clip:Object.keys(model.clips)[0],start:now(),away:false,awayBy:null,external:{},raw:{},
            performance:new PerformanceMix(model)}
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
    // silencing: a person pressed Mute or chose volume 0. An agent must not undo that.
    function adjustMix(by,silencing=false) {
        const volume=Number($('volume').value),muted=$('mute').checked
        const silent=muted || !volume,before=mixer.mutedBy
        $('volumeValue').textContent=Math.round(volume*100)+'%'
        mixer.set(volume,muted)
        mixer.mutedBy=!silent?null:silencing?'operator':before??by
        if (by==='operator' && silent!==Boolean(before)) agent.event('operator',silent?'muted':'unmuted')
    }
    $('mute').onchange=()=>adjustMix('operator',$('mute').checked)
    $('volume').oninput=()=>adjustMix('operator',!Number($('volume').value))
    $('monitor').onchange=()=>voice.monitor($('monitor').checked)
    // Keeps the looks. A full clip shows none of them, so there they end.
    function setSource(slot,source) {
        invalidate()
        if (source==='clip') {
            if (slot.source!=='clip') slot.returnTo=slot.source
            slot.performance.reset()
        }
        slot.source=source
        slot.turn++
        slot.start=now()
        slot.paused=null
        slot.motion.handover()
        slot.gesture=new Gesture()
        slot.raw={}
        if (slot===active()) refresh()
    }
    const leaveClip=slot=>{if (slot.source==='clip') setSource(slot,slot.returnTo??'idle')}
    function pickSource(slot,source) {
        setSource(slot,source)
        agent.event('operator','source',source,slot.index+1)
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
        leaveClip(slot)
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
        $('life').value=slot.options.life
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
    function action(slot,key,by='operator') {
        invalidate()
        if (key==='away') {
            slot.away=!slot.away
            slot.awayBy=slot.away?by:null
            if (by==='operator') agent.event('operator',slot.away?'away':'return','',slot.index+1)
        } else if (key==='heart'||key==='confetti') {slot.effect=key;slot.until=now()+2.4}
        else if (slot.performance.names().includes(key)) {
            leaveClip(slot)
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
        else if (keys.includes(e.key.toLowerCase())) trigger(active(),cues[keys.indexOf(e.key.toLowerCase())])
    }
    function trigger(slot,key) {
        const destination=slot.wardrobe.links[key]
        if (!destination) return
        wardrobe.trigger(slot,key)
        agent.event('trigger','fired',key+' '+destination,slot.index+1)
    }
    $('actor').onchange=refresh
    $('source').onchange=()=>pickSource(active(),$('source').value)
    $('clip').onchange=()=>{active().clip=$('clip').value;setSource(active(),'clip')}
    $('pause').onclick=()=>hold(active())
    function hold(slot) {
        if (slot.paused==null) slot.paused=now()-slot.start
        else {slot.start=now()-slot.paused;slot.paused=null}
        if (slot===active()) refresh()
    }
    for (const key of ['blink','spring']) $(key).onchange=()=>active().options[key]=$(key).checked
    $('life').onchange=()=>active().options.life=$('life').value
    $('calibrate').onclick=()=>{
        const current=active().source==='device'?active().device.read():active().raw
        if (!Number.isFinite(current.yaw)) return notice('Wait for a tracked face before setting neutral.')
        active().motion.calibrate(current)
        notice('Neutral pose set.')
    }
    $('reset').onclick=()=>{
        const slot=active()
        slot.motion.origin={}
        slot.effect=''
        slot.agent.release(null,now(),0)
        slot.performance.reset()
        setSource(slot,slot.source==='remote'?'remote':'idle')
        slot.motion.reset()
        if (slot.away) action(slot,'away')
    }
    const capture=({device,inputs})=>device.start(inputs.webcam,inputs.mic,inputs.body,inputs).then(listDevices)
    $('start').onclick=()=>{
        if (!$('webcam').checked&&!$('mic').checked) return notice('Select camera or microphone first.')
        pickSource(active(),'device')
        capture(active()).catch(()=>{}) // The status line has the reason.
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
            const changed=await loadProfile(slot,file,post)
            invalidate()
            if (slot===active()) {
                slot.loading=false
                refresh()
                profileNotice(changed?'Profile loaded. The model has changed since it was saved.':'Profile loaded.')
            }
        } catch(e) {
            if (slot===active()) profileNotice(e.message)
        } finally { slot.loading=false }
    }
    let running=true,recordBusy=false,liveBusy=false,recordState='idle',taken=false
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
        for (const id of ['server','streamKey','bitrate','rateControl','arm']) $(id).disabled=liveBusy
        lockOutput()
        if (state==='failed') $('liveStatus').scrollIntoView({block:'nearest'})
    }
    const broadcast=new Broadcast(mixer,showBroadcast)
    lockOutput()
    $('broadcast').onclick=()=>{
        if (liveBusy) return broadcast.stop()
        if (!programReady()) return showBroadcast('failed','Wait for the program frame.')
        const target=destination()
        if (!target) return showBroadcast('failed','Enter your stream server and key.')
        $('streamKey').value=$('server').value=''
        broadcast.start({...target,bitrate:Number($('bitrate').value),rateControl:$('rateControl').value})
    }
    function destination() {
        const server=$('server').value.trim(),key=$('streamKey').value
        if (server && key) return {server,key}
        $(server?'streamKey':'server').focus()
    }
    $('arm').onclick=async()=>{
        const target=destination()
        if (!target) return $('armStatus').textContent='Enter your stream server and key.'
        $('arm').disabled=true
        try {
            await tell('live/destination',target)
            $('streamKey').value=$('server').value=''
        } catch (e) { $('armStatus').textContent=e.message }
        $('arm').disabled=liveBusy
    }
    const recorder=new Recorder(mixer,(state,message)=>{
        recordState=state
        recordBusy=['starting','recording','stopping'].includes(state)
        if (state==='saved') taken=true
        $('recordStatus').textContent=message
        $('capture').textContent=state==='recording'?'Stop recording':'Record WebM'
        $('capture').classList.toggle('live',state==='recording')
        // The host keeps the last finished take, whatever became of the next one.
        for (const id of ['download','editable','ikiExport','split']) {
            $(id).disabled=!taken || recordBusy || state==='exporting'
        }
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
    $('ikiExport').onclick=()=>recorder.export({iki:true})
    $('split').onclick=()=>recorder.export({minutes:Number($('clipLength').value)})
    const guest=guestPanel(slots,setSource,info.ice)
    let woken=false,poke=()=>{},halted
    const wake=()=>{
        woken=true
        poke()
    }
    const settings=()=>({
        program:{background:$('background').value,height:Number($('height').value),size:Number($('size').value),
            fps:Number($('fps').value)},
        audio:{volume:Number($('volume').value),muted:$('mute').checked,monitor:$('monitor').checked},
    })
    function set({program,audio}) {
        for (const [key,value] of Object.entries(program??{})) $(key).value=value
        if (program) invalidate()
        if (!audio) return
        const {volume,muted,monitor}=audio
        if (volume!==undefined) $('volume').value=volume
        if (muted!==undefined) $('mute').checked=muted
        if (monitor!==undefined) {
            $('monitor').checked=monitor
            voice.monitor(monitor)
        }
        adjustMix('agent')
    }
    let closing=false,fps=0
    const agent=createAgent({id:desk,kind,slots,info,mixer,voice,recorder,broadcast,guest,now,post,notice,wake,
        supportsMedia,snapshot,setSource,action,play,stop,hold,capture,invalidate,settings,set,programReady,
        refresh:slot=>{if (slot===active()) refresh()},
        fire:(slot,destination,key)=>wardrobe.fire(slot,destination,key),
        locked:()=>info.camera || recordBusy || liveBusy,
        frame:()=>seq,shown:()=>shown,fps:()=>fps,closing:()=>{closing=true}})
    for (const [id,code] of [['notice','notice'],['mixStatus','mix'],['propStatus','prop'],['profileStatus','profile']])
        new MutationObserver(()=>{
            const text=$(id).textContent
            if (text) agent.event('notice',code,text,code==='notice'?null:active().index+1)
        }).observe($(id),{childList:true})
    // Sound may start only from a click, and any click will do.
    document.addEventListener('click',()=>{if (voice.state==='locked') voice.open().catch(()=>{})})
    let pausing=false,pauses=0
    const show=agentPanel(on=>{
        pausing=on
        if (!on) return
        pauses++
        agent.pause()
    })
    const halt=()=>halted??=end()
    async function end() {
        running=false
        poke()
        guest.shutdown()
        $('start').disabled=$('capture').disabled=$('broadcast').disabled=true
        $('streamKey').value=''
        const saved=Promise.all([recorder.stop(),broadcast.stop()])
        for (const s of slots) s.device.stop()
        await saved
        mixer.close()
    }
    window.addEventListener('pagehide',()=>{
        if (!halted) sessionStorage.setItem('performing','')
        halt()
    })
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
            if (edge) trigger(slot,edge)
        }
        const mix=slot.performance
        const heard=mix.microphone(slot.source==='device'?device:null,slot.options.micGain)
        const lip=slot.speech?{...slot.speech,mouthOwner:'say'}:heard
        let values=guest.receive(slot)
        if (values) mix.apply(values,t)
        else {
            const pose=slot.motion.sample(t,slot.raw,{...slot.options,...lip,strands:mix.strands,agent:slot.pose})
            values=mix.apply(mapPose(pose,slot.map,slot.model.params),t,slot.map,slot.motion)
        }
        guest.send(slot,values)
        const layers=mix.layers(t)
        return {zoom,offset,effect:effect(),...slot.wardrobe.project(),values,layers:layers.length?layers:undefined,
            ikiPhysics:slot.model.ikiPhysics && slot.options.spring}
    }
    refresh()
    let frames=0,last=now()
    const pending=new Set()
    const render=createRenderer(newest=>{if (newest>agent.after) wake()})
    const renderDeadline=createRenderClock()
    let next=now(),failure,waited=false
    async function display(frame) {
        if (!running || !frame || frame.seq<=shown || frame.seq<=epoch) return
        const first=!programReady()
        shown=frame.seq
        paint(frame)
        for (const [index,reason] of frame.skipped) {
            const slot=slots[index]
            const warnings=[]
            agent.rejected(slot,reason)
            if (reason==='wardrobe' || reason==='both') {
                slot.wardrobe.clear()
                warnings.push('Outfit and props reset. Reload your profile.')
                if (slot===active()) $('propStatus').textContent=warnings.at(-1)
            }
            if (reason==='clip' || reason==='both') {
                slot.performance.playing=[]
                leaveClip(slot)
                warnings.push('Clip playback stopped. Check the animation keys and masks.')
                if (slot===active()) $('mixStatus').textContent=warnings.at(-1)
            }
            invalidate()
            notice('Performer '+(Number(index)+1)+' · '+warnings.join(' '))
            if (slot===active()) refresh()
        }
        if (first) lockOutput()
        agent.painted(frame.seq,frame.layers.map(x=>x.effect==='away'))
        recorder.frame(frame.seq)
        broadcast.frame(frame.seq)
        panel.tick()
        guest.tick()
        $('level').value=mixer.level()
        $('mixState').textContent=$('mute').checked?'Muted':
            mixer.microphones?mixer.microphones+' mic(s) live':'No live mic'
        if (sendCamera) sendCamera().catch(e=>notice('Virtual camera · '+e.message))
        frames++
        if (now()-last>=1) {
            const cap=$('rate').dataset.limited
            const limit=cap?' · Stream catch-up ('+cap+' fps limit)':''
            fps=Number((frames/(now()-last)).toFixed(1))
            $('rate').textContent=fps.toFixed(1)+' fps'+limit
            const {face,body}=active().device.stats()
            $('cadence').textContent=face.frames?'Face '+face.hz+' Hz'+(body.frames?' · Body '+body.hz+' Hz':''):''
            last=now()
            frames=0
        }
    }
    async function readSignals() {
        const packet=await (await post('signals')).json()
        slots.forEach((slot,i)=>{
            slot.external=packet[i].values
            const key=packet[i].action
            if (cues.includes(key)) trigger(slot,key)
            else if (key) action(slot,key)
        })
    }
    let complaint
    async function exchange() {
        woken=false
        const body={...agent.body(),claim},before=pausing?-1:pauses
        try {
            const reply=await (await post('control',JSON.stringify(body),5000)).json()
            claim=false
            // The host may have written this reply before it knew of the pause.
            const unsure=before!==pauses
            agent.take(reply,unsure)
            show(unsure?{...reply.agent,paused:true,state:'paused'}:reply.agent,
                body.status.actors,voice.state==='locked')
        } catch (error) {
            if (error.status===400 && error.message!==complaint) notice(complaint=error.message)
            throw error
        }
    }
    const pause=()=>new Promise(resolve=>{
        poke=resolve
        if (woken) resolve()
        else setTimeout(resolve,125)
    })
    // Another page took the show. Give everything back and watch it.
    async function leave() {
        if (halted) return
        notice('Another page performs now.')
        await halt()
        location.reload()
    }
    try {
        const saved=await post('checkpoint/get',JSON.stringify({desk}))
        if (saved.status===200) await agent.restore(await saved.json())
    } catch (e) { notice('The last look could not be restored. '+e.message) }
    try { await exchange() }
    catch (error) { if (error.code==='not_owner') return leave() }
    repeat(exchange,pause,()=>running,leave)
    if (info.external) repeat(readSignals,()=>wait(16),()=>running,leave)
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
            agent.tick(t)
            const body={desk,actors:slots.map(s=>command(s,t)),
                size:Number($('size').value),background:$('background').value,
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
            next=renderDeadline(start,next,interval,{
                target,epoch,limit:broadcast.limit,timer:waited && !busy
            })
            if (pending.size>=info.workers) await Promise.race(pending)
        } catch (e) {
            if (e.code==='not_owner') return leave()
            if (e instanceof TypeError || e.name==='TimeoutError') {
                const over=halt()
                // Without a window nobody closes this page, and on Windows its browser outlives a killed host.
                if (headless) Promise.race([over,wait(2000)]).then(()=>window.close())
                notice(closing?'Studio closed.':'Studio disconnected. Devices stopped. Reopen Studio to reconnect.')
                break
            }
            notice(e.message)
            await wait(500)
        }
        const delay=1000*(next-now())
        waited=delay>0
        if (delay>0) await wait(delay)
    }
}
run().catch(e=>{document.body.className='desk';$('desk').hidden=false;notice(e.message)})
