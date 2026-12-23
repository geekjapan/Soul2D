import {channels,absolute,refused,springDefaults,springSources} from './motion.js'
import {axes} from './performance.js'
import {Visemes} from './visemes.js'
import {supported} from './agent_motion.js'
import {calibrate} from './performance_ui.js'
import {loadProfile,saveProfile} from './wardrobe.js'
import {describe,link,removeItem,removeProp,saveExpression,saveMix,saveOutfit,saveProp,unknown} from './library.js'
import {personal} from './guest.js'

const steps=['queued','applied','settled'] // Every other state is an end.
const ended=rec=>!steps.includes(rec.state)
const broken=['operation_failed','internal_error','timeout','render_refused']
const saves={expression:saveExpression,mix:saveMix,outfit:saveOutfit}
const clean=error=>typeof error.code==='string'?error:
    refused(error instanceof TypeError?'internal_error':'operation_failed',error.message)
const ignored=names=>names.length?[{code:'ignored_channels',text:names.join(', ')}]:[]
function known(names,name,what) {
    if (!names.includes(name)) throw unknown('This performer has no '+what,name,names)
}

// What a command moves, for studio_stop and pause.
function kindOf({tool,args}) {
    if (tool==='studio_pose' || tool==='studio_motion' || tool==='studio_say') return tool.slice(7)
    if (tool!=='studio_play') return null
    return {mix:'clips',clip:'clips',heart:'effects',confetti:'effects'}[args.action]??null
}

// A poll that fails now and then must not stop the show. Try again, less and less often.
export async function repeat(step,rest,alive,left) {
    let delay=125
    while (alive()) {
        try {
            await step()
            delay=125
            await rest()
        } catch (error) {
            if (error.code==='not_owner') return left()
            await new Promise(resolve=>setTimeout(resolve,delay))
            delay=Math.min(1000,delay*2)
        }
    }
}

// Carries out the commands of an agent and reports what became of them. The buttons of the desk call the same
// functions. take() reads a /control reply, body() writes the next request, tick() runs before each frame and
// painted() after it.
export function createAgent(desk) {
    const {slots,voice,recorder,broadcast,guest}=desk
    const ids=new Map(),open=new Set(),waiting=new Set(),painting=new Map(),watchers=new Map(),lanes=new Map()
    const arriving=new Map()
    const acknowledged={},seen={}
    let results=[],events=[],pictures=[],frames=[]
    let after=0,counted=0,paused=false,sections=[],gatheredAt=-Infinity
    let sent={results:0,events:0,sections:[]},aim=''
    let kept,keptAt=Infinity,hiddenKept,nextLook=0,keeping=false,hasty=false,sentAt=-Infinity
    const profiles=[],doers=new Map()
    let doing
    // Notes the command that sets something, and returns what to report once something else has set it. The buttons of
    // a person do not come by here, so if nobody else is noted, it was a person.
    function own(key) {
        const rec=doing
        doers.set(key,rec)
        return ()=>{
            const by=doers.get(key)
            return {state:'replaced',data:{replacedBy:by===rec?null:by?.id??null}}
        }
    }

    function report(rec,state,more={}) {
        if (ended(rec) || steps.indexOf(state)>=0 && steps.indexOf(state)<=steps.indexOf(rec.state)) return
        rec.state=state
        results.push({seq:rec.seq,state,...more})
        if (ended(rec)) {
            rec.over??=desk.now()
            for (const set of [open,waiting,painting,watchers,arriving]) set.delete(rec)
        }
        desk.wake()
    }
    // A state that shows on the screen is reported with the first frame that contains it.
    function progress(rec,state,data) {
        const item=painting.get(rec)
        if (item && [...steps,'ended'].includes(state)) {
            if (item.state!=='ended') item.state=state
            Object.assign(item.data,data)
        } else report(rec,state,{notes:item?.notes,data:item || data?{...item?.data,...data}:undefined})
    }
    function fail(rec,error,started=false) {
        const {code,message}=clean(error)
        if (code==='cancelled') return report(rec,'cancelled')
        report(rec,started || broken.includes(code)?'failed':'refused',{code,message:message.slice(0,900)})
    }
    function complete(rec,{state='ended',data={},notes=[],watch}) {
        if (ended(rec)) return
        const t=desk.now()
        rec.began??=t
        if (/_(play|set|library|profile)$/.test(rec.tool)) hasty=true
        // Speech is handed over before its turn. It counts from the first frame after its start.
        painting.set(rec,{state,data,notes,first:rec.began>t?Infinity:desk.frame()+1,at:Math.max(t,rec.began)})
        if (watch) watchers.set(rec,watch)
    }

    // What a person may still see done while the agent is paused.
    function calms({tool,args:{action,operation,audio,...rest}}) {
        if (tool==='studio_set') return !!audio && Object.keys(rest).every(key=>key==='actor') && !louder(audio)
        return tool==='studio_stop' || tool==='studio_picture' || ['away','stop'].includes(action) ||
            ['stop','pause','disconnect'].includes(operation)
    }
    function louder(patch) {
        const now=desk.settings().audio
        return patch.volume>now.volume || patch.muted===false && now.muted || patch.monitor===true && !now.monitor
    }
    // A stop or a pause can come while a command waits for a file, for sound or for a frame.
    function proceed(rec) {
        if (ended(rec) || rec.barred || paused && !calms(rec)) throw refused('cancelled')
    }
    function execute(rec) {
        try {
            proceed(rec)
            doing=rec
            const outcome=run[rec.tool](rec)
            if (outcome instanceof Promise) return outcome.then(done=>complete(rec,done),error=>fail(rec,error))
            complete(rec,outcome)
        } catch (error) { fail(rec,error) }
    }
    // Live commands act at once. The others wait for the one before them in their lane.
    function laneOf(rec) {
        const {tool,args}=rec
        if (['studio_pose','studio_motion','studio_stop'].includes(tool) || calms(rec)) return null
        if (tool==='studio_play') return ['return','heart','confetti'].includes(args.action)?null:'edit'+rec.actor
        if (tool==='studio_set' || tool==='studio_library' || tool==='studio_profile') return 'edit'+rec.actor
        return tool+rec.actor
    }
    function dispatch(rec) {
        const key=laneOf(rec)
        if (!key) return void execute(rec)
        if (!lanes.has(key)) lanes.set(key,[])
        const lane=lanes.get(key)
        if (lane.push(rec)===1) drain(lane)
    }
    async function drain(lane) {
        while (lane.length) {
            const rec=lane[0]
            if (!ended(rec)) {
                let timer
                // Saving a recording has its own limit.
                const limit=rec.tool==='studio_quit'?120000:20000
                await Promise.race([execute(rec),new Promise(resolve=>timer=setTimeout(resolve,limit))])
                clearTimeout(timer)
                if (rec.state==='queued' && !painting.has(rec)) {
                    rec.abandon?.()
                    fail(rec,refused('timeout','The desk did not finish this command within '+limit/1000+' s.'))
                }
            }
            lane.shift()
        }
    }

    // When a scheduled command starts, in seconds, and whether the voice takes it ahead of time, so that the audio
    // clock joins two sentences. No time: not known yet.
    function due(rec) {
        const {delayMs=0,after:id,at='end'}=rec.args.start,before=ids.get(id)
        if (!before) return [rec.taken+delayMs/1000]
        if (['refused','expired','failed'].includes(before.state))
            throw refused('dependency_failed','The command in start.after did not succeed.')
        if (before.state==='cancelled') throw refused('cancelled')
        const joins=rec.tool==='studio_say' && before.slot===rec.slot && before.endAt!==undefined
        const moment=at==='start'?before.began:before.over??(joins?before.endAt:undefined)
        return [moment===undefined?undefined:moment+delayMs/1000,joins]
    }
    function start(t) {
        for (const rec of waiting) {
            try {
                const [at,early]=due(rec)
                if (at===undefined || at>t && !early) continue
                rec.startAt=at
                waiting.delete(rec)
                dispatch(rec)
            } catch (error) { fail(rec,error) }
        }
    }
    function accept(command) {
        const {args}=command,actor=args.actor??null
        const rec={...command,actor,slot:slots[actor-1],state:'queued',taken:desk.now()}
        open.add(rec)
        if (rec.id) ids.set(rec.id,rec)
        if (ids.size>256) ids.delete(ids.keys().next().value)
        if (rec.tool==='studio_picture') return pictures.push(rec)
        if (rec.blob) {
            // The host keeps a file for a minute only, so do not wait for the start.
            rec.file=desk.post('control/blob/get',JSON.stringify({desk:desk.id,blob:rec.blob}))
                .then(res=>res.arrayBuffer())
            rec.file.catch(()=>{})
        }
        if (args.start) waiting.add(rec)
        else dispatch(rec)
    }
    async function received(rec) {
        const bytes=await rec.file
        proceed(rec)
        return bytes
    }
    // The host itself completes a command that ends with a file.
    function delivered(rec) {
        rec.state='ended'
        rec.over=desk.now()
        open.delete(rec)
    }
    async function send(header,file) {
        const res=await desk.post('control/blob',new Blob([JSON.stringify({desk:desk.id,...header})+'\n',file]))
        return (await res.json()).accepted
    }

    function movable(slot) {
        if (slot.source==='clip')
            throw refused('clip_controls_pose','A full clip moves this performer. Layer it with mix, or stop it.')
        if (slot.source==='remote') throw refused('guest_controls_pose','A guest moves this performer.')
    }
    function move(kind,{slot,seq,id,args}) {
        movable(slot)
        const {agent,map}=slot,{releaseMs=400}=args,t=desk.now()
        const {accepted,ignored:names}=agent[kind]({...args,seq,id},t,map)
        const endsInMs=Math.round((Array.from(agent.commands).at(-1).end-t)*1000)
        return {state:'applied',notes:ignored(names),
            data:{channels:accepted,...(kind==='motion' && {durationMs:endsInMs-releaseMs}),endsInMs}}
    }

    // Whether the last frame showed what a pose asks for. Smoothing and the speed limit come after its ease.
    function reached({id,slot},t) {
        return Object.entries(slot.agent.owners(t)).every(([key,owner])=>
            owner.id!==id || Math.abs(slot.motion.state[key]-slot.pose.values[key])<.02)
    }

    // One frame that is current, or not_ready.
    async function ready() {
        const limit=desk.now()+3
        while (!desk.programReady()) {
            if (desk.now()>limit) throw refused('not_ready','The program shows no frame yet.')
            await new Promise(resolve=>{frames.push(resolve);setTimeout(resolve,250)})
        }
    }
    function silentOutput() {
        const text=recorder.state==='recording' && !recorder.audio?'The recording started without sound.':
            broadcast.session && !broadcast.session.config.audio?'The broadcast started without sound.':null
        return text?[{code:'output_has_no_audio',text}]:[]
    }

    function setAway(slot,on) {
        if (!on && slot.awayBy==='operator')
            throw refused('held_by_operator','A person hid this performer. Only a person brings it back.')
        if (slot.away!==on) desk.action(slot,'away','agent')
        return {}
    }
    function effect(slot,key) {
        desk.action(slot,key)
        const {until}=slot,replaced=own('effect'+slot.index)
        return {state:'settled',watch:t=>slot.until!==until?slot.until?replaced():{state:'cancelled'}:
            t>=until?{state:'ended'}:undefined}
    }
    function mix(slot,name) {
        const {performance:live}=slot
        const playing=live.playing.filter(x=>x.item.name!==name)
        if (playing.length>=4) throw refused('too_many_clips','Four layered clips play already. Stop one first.')
        desk.fire(slot,'mix/'+name)
        const run=slot.performance.playing.find(x=>x.item.name===name),replaced=own('mix'+slot.index+name)
        return {state:'applied',watch:t=>{
            const now=slot.performance.playing
            if (!now.includes(run)) return now.some(x=>x.item.name===name)?replaced():
                {state:run.stop==null && !run.item.loop && t>=run.start+run.duration?'ended':'cancelled'}
            if (run.stop==null && t-run.start>=run.item.fade) return {state:'settled'}
        }}
    }
    function clip(slot,name) {
        if (slot.source==='remote')
            throw refused('guest_controls_pose','A guest moves this performer.')
        slot.clip=name
        desk.setSource(slot,'clip')
        const {turn}=slot,replaced=own('clip'+slot.index)
        doing.turn=turn
        return {state:'settled',watch:()=>
            slot.turn!==turn?slot.source==='clip'?replaced():{state:'cancelled'}:undefined}
    }
    // One destination of a trigger, in the words of wardrobe.links.
    function act(slot,destination,key) {
        const [kind,name]=destination.split('/')
        if (kind==='mix') return mix(slot,name)
        if (kind==='heart' || kind==='confetti') return effect(slot,kind)
        if (kind==='away') return setAway(slot,!slot.away)
        desk.fire(slot,destination,key)
        if (kind!=='expression') return {}
        const {performance:live}=slot,{changed,duration}=live,replaced=own('expression'+slot.index)
        return {state:'applied',watch:t=>
            live.changed!==changed?replaced():t>=changed+duration?{state:'ended'}:undefined}
    }
    // Ends what plays on these performers, and the commands behind it.
    function stop(rec,only,scope='all',name,fadeMs=250) {
        const t=desk.now(),all=scope==='all',fade=fadeMs/1000
        const list=Array.from(open).filter(x=>x!==rec && only.includes(x.slot) && (!name || x.args.name===name) &&
            (all && waiting.has(x) || (all?kindOf(x):kindOf(x)===scope)))
        const clips=[]
        let end=t
        for (const slot of only) {
            const {performance:live}=slot
            if (all || scope==='pose' || scope==='motion') slot.agent.release(all?null:list.map(x=>x.id),t,fade)
            if (all || scope==='say') voice.stop(slot,fade)
            if (all || scope==='clips') {
                for (const {item,stop} of live.playing) if (stop==null && (!name || item.name===name)) {
                    clips.push(item.name)
                    end=Math.max(end,t+item.fade)
                    desk.stop(slot,item.name)
                }
                if (slot.source==='clip' && !name) {
                    clips.push(slot.clip)
                    desk.setSource(slot,slot.returnTo??'idle')
                }
            }
            if ((all || scope==='effects') && slot.until>t) {
                slot.until=0
                desk.invalidate()
            }
            if (all && live.current!=='neutral') desk.fire(slot,'expression/neutral')
        }
        for (const x of list) progress(x,'cancelled')
        end=Math.max(end,t+fade)
        return {state:'applied',data:{cancelled:list.map(x=>x.id),clips},watch:t=>t>=end?{state:'ended'}:undefined}
    }

    function checkProgram({height}={}) {
        const now=desk.settings().program.height
        if (height!==undefined && height!==now && desk.locked())
            throw refused('program_locked','The height is locked by a recording, a broadcast or the virtual camera.')
    }
    function checkAudio(patch={}) {
        const {volume,muted}=desk.settings().audio
        if (desk.mixer.mutedBy==='operator' && (patch.volume>volume || muted && patch.muted===false))
            throw refused('held_by_operator','A person muted the sound. Only a person makes it louder.')
    }
    function remap(slot,rows) {
        const map={...slot.map},choices=axes(slot.model.params),from={}
        for (const {channel,axis} of rows) {
            if (axis) known(Array.from(choices.keys()),axis,'axis')
            const owner=axis && Object.keys(map).find(key=>key!==channel && map[key]===axis)
            if (owner) {
                map[owner]=''
                from[channel]=owner
            }
            map[channel]=axis
        }
        return {map,moved:from}
    }
    // Everything is checked before anything changes. A measurement of the microphone comes last, because it can fail.
    function setPerformer(slot,{source,neutral,framing={},motion={},speech={},presetFade,strands={},mapping}) {
        const {performance:live,device}=slot,data={}
        const options={...slot.options,...framing,...motion,...(speech.gain!==undefined && {micGain:speech.gain})}
        const springs={...live.strands}
        for (const [key,patch] of Object.entries(strands)) {
            springs[key]=patch?{...springs[key],...patch}:{...springDefaults[key]}
            if (!springSources(key).includes(springs[key].source))
                throw refused('invalid_argument',key+' cannot follow '+springs[key].source+'.')
        }
        const change=mapping && remap(slot,mapping)
        if (source && slot.source==='remote') throw refused('guest_controls_pose','A guest moves this performer.')
        if (source==='device' && device.summary().state!=='live')
            throw refused('not_ready','Start a camera or microphone with studio_devices first.')
        if (source==='external' && !desk.info.external)
            throw refused('not_ready','The Studio was started without a tracker port.')
        let origin
        if (neutral==='set') {
            origin=(source??slot.source)==='device'?device.read():slot.raw
            if (!Number.isFinite(origin.yaw)) throw refused('not_ready','No tracked face to take as neutral.')
        }
        let profile
        if (speech.voice!==undefined) {
            try { profile=new Visemes(speech.voice??undefined) }
            catch { throw refused('invalid_argument','speech.voice is not a voice profile.') }
        }
        if (speech.calibrate) {
            if (!calibrate(slot,speech.calibrate))
                throw refused('not_ready','The microphone hears no clear sound for this.')
            const {gate,voice}=live.voice.profile()
            data.voice={gate,voice}
        }
        slot.options=options
        live.strands=springs
        if (profile) live.voice=profile
        if (speech.driver) Object.assign(live,{speech:speech.driver,reading:undefined})
        if (presetFade!==undefined) live.fade=presetFade
        if (change) {
            slot.map=change.map
            live.select(live.current,desk.now(),slot.map)
            if (Object.keys(change.moved).length) data.moved=change.moved
        }
        if (neutral==='clear') slot.motion.origin={}
        if (origin) slot.motion.calibrate(origin)
        if (source && source!==slot.source) desk.setSource(slot,source)
        desk.invalidate()
        desk.refresh(slot)
        return data
    }

    const result=(media,ok,data)=>{
        const {state,error}=media.summary()
        if (state==='failed') throw refused('operation_failed',error)
        return ok.includes(state)?{state:'ended',data:data?.()}:undefined
    }
    const record={
        async start(rec) {
            const {audio=true}=rec.args
            const free=()=>{
                if (recorder.state!=='idle') throw refused('already_active','A recording or an export runs already.')
            }
            free()
            if (!desk.supportsMedia) throw refused('not_ready','This browser cannot record WebM.')
            if (audio) await voice.open()
            await ready()
            proceed(rec)
            free()
            Object.assign(rec,{opening:()=>recorder.state==='starting',abandon:()=>recorder.abort()})
            await recorder.start({audio})
            if (recorder.state==='idle') {
                proceed(rec)
                result(recorder,[])
            }
            return {state:'applied',data:{directory:recorder.session?.directory??null,audio:recorder.audio},
                watch:()=>result(recorder,['recording','stopping','saved'])}
        },
        stop() {
            if (!['starting','recording','stopping'].includes(recorder.state))
                throw refused('not_active','Nothing is being recorded.')
            recorder.stop()
            return {state:'applied',
                watch:()=>recorder.state==='idle'?result(recorder,['saved'],()=>recorder.result):undefined}
        },
    }
    const stream={
        async start(rec) {
            const {destination,bitrateKbps=3200,rateControl='capped',audio=true}=rec.args
            const free=()=>{
                if (broadcast.session) throw refused('already_active','A broadcast runs already.')
            }
            free()
            if (!desk.supportsMedia) throw refused('not_ready','This browser cannot encode the program.')
            if (audio) await voice.open()
            await ready()
            proceed(rec)
            free()
            broadcast.start({destination,bitrate:bitrateKbps,rateControl,audio})
            const {session}=broadcast
            Object.assign(rec,{abandon:()=>broadcast.stop(),
                opening:()=>broadcast.session===session && broadcast.summary().state==='connecting'})
            return {state:'applied',data:{destination,audio:session.config.audio},watch:()=>{
                if (broadcast.session!==session) return result(broadcast,['idle','connecting','live'])
                if (broadcast.summary().state==='live') return {state:'settled'}
            }}
        },
        stop() {
            if (!broadcast.session) throw refused('not_active','No broadcast runs.')
            broadcast.stop()
            return {state:'applied',watch:()=>broadcast.session?undefined:result(broadcast,['idle'])}
        },
    }
    const devices={
        async list() {
            const list=await navigator.mediaDevices.enumerateDevices()
            const alias=['','default','communications']
            const of=kind=>list.filter(x=>x.kind===kind && !alias.includes(x.deviceId))
                .map(x=>({id:x.deviceId,label:x.label}))
            return {data:{cameras:of('videoinput'),microphones:of('audioinput')}}
        },
        async start(rec) {
            const {slot,args:{camera=false,body=false,microphone=false,cameraId='',microphoneId=''}}=rec
            if (slot.source==='remote') throw refused('guest_controls_pose','A guest moves this performer.')
            if (camera && !desk.info.vision)
                throw refused('not_ready','The Studio was started without the local tracking files.')
            slot.inputs={webcam:camera,body,mic:microphone,cameraId,microphoneId}
            rec.abandon=()=>slot.device.stop()
            rec.opening=()=>slot.device.summary().state==='starting'
            const {device}=slot,opening=desk.capture(slot),{version}=device
            try { await opening }
            catch (error) {
                if (error.code!=='browser_permission' || desk.kind!=='headless') throw error
                throw refused(error.code,'The browser without a window opens no device here. '+
                    'Start the Studio with --agent-allow devices, or let a person open the desk'+
                    (desk.info.opener?' with '+desk.info.opener:'')+'.')
            }
            const watch=()=>{
                const {state}=device.summary()
                if (state==='failed' || state==='lost') throw refused('operation_failed',device.text)
                if (device.version!==version || state==='off') return {state:rec.state==='settled'?'ended':'cancelled'}
                if (state==='live') return {state:'settled'}
            }
            if (watch()?.state==='cancelled') throw refused('cancelled')
            try { proceed(rec) }
            catch (error) {
                device.stop()
                throw error
            }
            desk.setSource(slot,'device')
            return {state:'applied',data:{camera,body,microphone},watch}
        },
        stop({slot}) {
            const stopped=[]
            for (const x of slot?[slot]:slots) {
                if (x.device.summary().state!=='off') {
                    x.device.stop()
                    stopped.push(x.index+1)
                }
                if (x.source==='device') desk.setSource(x,'idle')
                if (x.returnTo==='device') x.returnTo='idle'
            }
            return {data:{stopped}}
        },
    }
    const links={
        invite:async()=>({data:{code:await guest.invite()}}),
        join:async({args})=>({data:{code:await guest.join(args.code)}}),
        accept:async({args})=>{await guest.accept(args.code);return {}},
        share() {
            if (personal(slots[0])) throw refused('person_only',
                'Performer 1 follows a camera, a microphone, a tracker or a gamepad. Only a person shares that.')
            guest.share()
            return {}
        },
        pause() {guest.pause();return {}},
        disconnect() {guest.close();return {}},
    }

    const run={
        studio_pose:rec=>move('pose',rec),
        studio_motion:rec=>move('motion',rec),
        async studio_say(rec) {
            const {slot,args:{cues,gain}}=rec
            movable(slot)
            const bytes=rec.file && await received(rec)
            const spoken=await voice.say(slot,{id:rec.id,bytes,cues,gain,startAt:rec.startAt},(state,by=null)=>{
                if (state==='settled') rec.began=desk.now()
                progress(rec,state,state==='replaced'?{replacedBy:by}:undefined)
            })
            if (!spoken) throw refused('cancelled')
            const {durationMs,audible,mouth,startAt,endAt}=spoken
            Object.assign(rec,{began:startAt,endAt})
            return {state:'applied',data:{durationMs,audible,mouth},notes:bytes?silentOutput():[]}
        },
        studio_stop:rec=>stop(rec,rec.slot?[rec.slot]:slots,rec.args.scope,rec.args.name,rec.args.fadeMs),
        studio_play(rec) {
            const {slot,args:{action,name,shown}}=rec,{performance:live,wardrobe}=slot
            const played=done=>({...done,data:{name,...done.data}})
            switch (action) {
            case 'expression':
                known(live.names(),name,'expression')
                return played(act(slot,'expression/'+name))
            case 'mix':
                known(live.mixes.map(x=>x.name),name,'layered clip')
                return played(mix(slot,name))
            case 'clip':
                known(Object.keys(slot.model.clips),name,'clip')
                return played(clip(slot,name))
            case 'outfit':
                known(['Original',...wardrobe.outfits.map(x=>x.name)],name,'outfit')
                if (name!=='Original') desk.fire(slot,'outfit/'+name)
                else if (wardrobe.outfit) desk.fire(slot,'reset')
                return {data:{name}}
            case 'prop':
                known(wardrobe.props.map(x=>x.name),name,'prop')
                if (wardrobe.props.find(x=>x.name===name).active!==shown) desk.fire(slot,'prop/'+name)
                return {data:{name,shown}}
            case 'heart':
            case 'confetti': return effect(slot,action)
            case 'away': return setAway(slot,true)
            case 'return': return setAway(slot,false)
            case 'stop': return stop(rec,[slot])
            case 'pause':
            case 'resume':
                if (slot.source!=='clip') throw refused('not_active','No full clip plays on this performer.')
                if ((slot.paused!=null)!==(action==='pause')) desk.hold(slot)
                return {}
            default: {
                const destination=wardrobe.links[action]
                if (!destination) throw unknown('This performer has no trigger',action,Object.keys(wardrobe.links))
                const done=act(slot,destination,action)
                event('trigger','fired',action+' '+destination,rec.actor,rec.id)
                return {...done,data:{destination}}
            }}
        },
        studio_set({slot,args:{actor,program,audio,...patch}}) {
            checkProgram(program)
            checkAudio(audio)
            const data=slot && Object.keys(patch).length?setPerformer(slot,patch):{}
            desk.set({program,audio})
            return {data}
        },
        async studio_library(rec) {
            const {slot,args:{kind,operation,name,rename,item}}=rec
            const png=rec.file && new Blob([await received(rec)],{type:'image/png'})
            let data
            if (kind==='trigger') data=link(slot,name,operation==='save'?item.destination:null)
            else if (operation==='delete')
                data=kind==='prop'?await removeProp(slot,name,desk.post):removeItem(slot,kind,name)
            else data=kind==='prop'?await saveProp(slot,name,item,png,rename,desk.post):
                saves[kind](slot,name,item,rename)
            desk.invalidate()
            desk.refresh(slot)
            return {data}
        },
        async studio_profile(rec) {
            const {slot,args}=rec
            if (slot.loading) throw refused('busy','Wait for the current upload.')
            if (args.operation==='save') {
                await send({seq:rec.seq,kind:'profile',frame:desk.shown()},saveProfile(slot))
                delivered(rec)
                return {}
            }
            slot.loading=true
            let modelChanged
            try { modelChanged=await loadProfile(slot,new Blob([await received(rec)]),desk.post) }
            finally { slot.loading=false }
            desk.invalidate()
            desk.refresh(slot)
            const {performance:live,wardrobe}=slot
            return {data:{expressions:live.expressions.length,mixes:live.mixes.length,outfits:wardrobe.outfits.length,
                props:wardrobe.props.length,triggers:Object.keys(wardrobe.links).length,modelChanged}}
        },
        studio_record:rec=>record[rec.args.operation](rec),
        studio_broadcast:rec=>stream[rec.args.operation](rec),
        studio_devices:rec=>devices[rec.args.operation](rec),
        studio_guest:rec=>links[rec.args.operation](rec),
        async studio_quit({args:{finish=true}}) {
            const running=['starting','recording','stopping'].includes(recorder.state),live=!!broadcast.session
            await Promise.all([running && (finish?recorder.stop():recorder.abort()),broadcast.stop()])
            const {state,error}=recorder.summary()
            if (running && finish && state==='failed') throw refused('operation_failed',error)
            desk.closing()
            return {data:{recording:running && finish?recorder.result:null,broadcast:live}}
        },
    }

    function event(kind,code,text='',actor=null,id=null) {
        events.push({n:++counted,kind,actor,id,code,text:String(text).slice(0,500)})
        if (events.length>256) events.shift()
    }
    // The command that is being carried out by this tool, so that an event can name its cause.
    const cause=(tool,slot)=>Array.from(open).findLast(x=>x.tool===tool && (!slot || !x.slot || x.slot===slot) &&
        x.state!=='settled')?.id??null
    // The value before a change, or undefined without one.
    function changed(key,value) {
        const old=Object.hasOwn(seen,key)?seen[key]:value
        seen[key]=value
        return old===value?undefined:old
    }
    // Machines of the desk change for many reasons. Compare them instead of following every caller.
    function observe() {
        const {state,error}=recorder.summary(),id=cause('studio_record')
        const was=changed('record',state),directory=recorder.result?.directory??''
        if (was && state==='recording') event('record','started',recorder.session.directory,null,id)
        if (was && state==='saved')
            event('record',error?'failed':was==='exporting'?'exported':'saved',error??directory,null,id)
        if (was && state==='failed') event('record','failed',error,null,id)
        const live=broadcast.summary(),air=changed('broadcast',live.state)
        if (air && live.state!=='stopping') {
            const quiet=['stalled','retrying'].includes(live.state)
            aim=live.destination??(live.state==='connecting'?'':aim)
            event('broadcast',live.state==='idle'?'ended':live.state,live.error??(quiet?broadcast.message:aim),
                null,quiet?null:cause('studio_broadcast'))
        }
        const {state:link,role}=guest.summary()
        if (changed('guest',link) && ['inviting','connected','interrupted','closed','failed'].includes(link))
            event('guest',link,link==='connected'?role:link==='failed'?guest.message:'',null,cause('studio_guest'))
        for (const slot of slots) {
            const {device,index}=slot,{state,camera,microphone}=device.summary()
            const before=changed('device'+index,state),heard=changed('microphone'+index,microphone)
            const tell=(code,text='')=>event('device',code,text,index+1,cause('studio_devices',slot))
            if (before && state==='live')
                tell('started',[camera && 'camera',microphone && 'microphone'].filter(Boolean).join(' '))
            else if (before && state==='off') tell('stopped')
            else if (before && (state==='lost' || state==='failed')) tell(state,device.text)
            else if (heard===true && state==='live') tell('lost',device.text)
        }
    }

    function status() {
        const t=desk.now(),{program,audio}=desk.settings(),mixer=desk.mixer
        return {
            desk:{kind:desk.kind,hidden:document.hidden},
            program:{...program,actualFps:desk.fps(),frame:desk.shown(),ready:desk.programReady()},
            actors:slots.map(slot=>{
                const {performance:live,wardrobe,agent}=slot
                const speech=Array.from(open).find(x=>x.slot===slot && x.endAt && x.began<=t)
                return {actor:slot.index+1,name:slot.model.name,source:slot.source,away:slot.away,awayBy:slot.awayBy,
                    expression:live.current,clip:slot.source==='clip'?slot.clip:null,
                    playing:live.playing.map(x=>({name:x.item.name,fading:x.stop!=null})),
                    outfit:wardrobe.outfit||'Original',props:wardrobe.props.map(x=>({name:x.name,shown:x.active})),
                    effect:t<slot.until?slot.effect:null,
                    agent:slot.away?null:agent.owners(t),
                    speaking:speech?{id:speech.id,remainingMs:Math.max(0,Math.round((speech.endAt-t)*1000))}:null,
                    capture:slot.device.summary(),loading:!!slot.loading,
                    names:{expressions:live.names(),mixes:live.mixes.map(x=>x.name),clips:Object.keys(slot.model.clips),
                        outfits:['Original',...wardrobe.outfits.map(x=>x.name)],gestures:supported(slot.map),
                        triggers:wardrobe.links}}
            }),
            audio:{...audio,mutedBy:mixer.mutedBy??null,level:mixer.level(),microphones:mixer.microphones,
                voice:voice.state},
            record:recorder.summary(),
            broadcast:broadcast.summary(),
            guest:guest.summary(),
        }
    }
    function gather() {
        const {program,audio}=desk.settings()
        const per=make=>({actors:slots.map(slot=>({actor:slot.index+1,...make(slot)}))})
        return {
            settings:{program,audio,...per(({options:o,performance:live,map})=>({
                framing:{zoom:o.zoom,offset:o.offset},
                motion:{gain:o.gain,smoothing:o.smoothing,prediction:o.prediction,blink:o.blink,spring:o.spring,
                    life:o.life},
                speech:{driver:live.speech,gain:o.micGain,voice:live.voice.profile()},
                presetFade:live.fade,strands:live.strands,
                mapping:Object.keys(channels).filter(key=>map[key]).map(channel=>({channel,axis:map[channel]})),
            }))},
            library:per(describe),
            channels:per(({map})=>({channels:Object.fromEntries(Object.keys(channels).map(key=>
                [key,{min:absolute.has(key)?0:-1,max:1,axis:map[key]||null}]))})),
            devices:{tracking:!!desk.info.vision,external:!!desk.info.external,...per(slot=>slot.device.inputs())},
        }
    }

    // What another page needs to go on with this show. It goes out at once after a command and for Away, and a second
    // after the last change by hand, which can be a slider that still moves.
    function keep(t) {
        const hidden=slots.map(slot=>slot.away).join(),soon=hasty && t>sentAt+.25
        if (keeping || t<nextLook && !soon && hidden===hiddenKept) return
        nextLook=t+.5
        if (soon) hasty=false
        const {program,audio}=desk.settings()
        const show={program,audio:{...audio,mutedBy:desk.mixer.mutedBy??null},
            actors:slots.map(({source,clip,performance:live,away,awayBy})=>
                ({source,clip:source==='clip'?clip:null,expression:live.current,away,awayBy}))}
        const look=JSON.stringify([show,slots.map(({map,options,motion,performance:live,wardrobe:w})=>
            [map,options,motion.origin,live.settings(),w.outfits,w.outfit,w.props,w.links,w.version])])
        if (look!==kept) {
            kept=look
            keptAt=soon?t:t+1
        }
        if (t<keptAt && hidden===hiddenKept) return
        keeping=true
        sentAt=t
        hiddenKept=hidden
        keptAt=Infinity
        for (const [i,slot] of slots.entries()) {
            // A look that is too large to save must not cost the rest.
            try { profiles[i]=saveProfile(slot) } catch {}
            show.actors[i].profile=profiles[i]??null
        }
        desk.post('checkpoint',JSON.stringify({desk:desk.id,...show}))
            .catch(()=>{keptAt=t+5}).finally(()=>{keeping=false})
    }
    // Before the first frame. A camera, a microphone and a guest belong to the page that opened them.
    async function restore({actors,program,audio}) {
        for (const [i,{profile,source,clip,expression,away,awayBy}] of actors.entries()) {
            const slot=slots[i]
            if (profile) {
                try { await loadProfile(slot,new Blob([profile]),desk.post) }
                catch (error) { desk.notice('Performer '+(i+1)+' starts with the standard look. '+error.message) }
            }
            if (clip!=null && Object.hasOwn(slot.model.clips,clip)) slot.clip=clip
            const lost=['device','remote'].includes(source) || source==='clip' && slot.clip!==clip
            desk.setSource(slot,lost?'idle':source)
            if (source!=='clip') slot.performance.select(expression,desk.now(),slot.map)
            Object.assign(slot,{away,awayBy})
            desk.refresh(slot)
        }
        if (audio) desk.mixer.mutedBy=audio.mutedBy
        desk.set({program,audio})
    }

    function pause() {
        paused=true
        for (const rec of [...open]) {
            const idle=waiting.has(rec) || Array.from(lanes.values()).some(lane=>lane.indexOf(rec)>0)
            if (calms(rec)) continue
            rec.barred=true
            // Nothing of the agent goes live after this moment. What is live already stays, where the person sees it.
            if (rec.state!=='settled' && rec.opening?.()) rec.abandon()
            if (idle || ['pose','motion','say'].includes(kindOf(rec))) progress(rec,'cancelled')
        }
        guest.abandon()
        for (const slot of slots) {
            slot.agent.release(null,desk.now(),.4)
            voice.stop(slot,.4)
        }
    }
    return {
        event,pause,restore,
        get paused() {return paused},
        get after() {return after},
        get reports() {return results.length>0},
        // unsure: the person paused on this page and the reply can be older than that.
        take({commands,agent},unsure=false) {
            results=results.slice(sent.results)
            events=events.filter(x=>x.n>sent.events)
            for (const [name,,text] of sent.sections) acknowledged[name]=text
            sent={results:0,events:0,sections:[]}
            if (agent.paused && !paused) pause()
            else if (!agent.paused && !unsure) paused=false
            for (const command of commands) if (command.seq>after) {
                after=command.seq
                accept(command)
            }
        },
        body() {
            const t=desk.now()
            // A look that was just saved must be in the library before its command is reported.
            if (results.length || t-gatheredAt>.5) {
                gatheredAt=t
                sections=Object.entries(gather()).map(([name,value])=>[name,value,JSON.stringify(value)])
            }
            const news=sections.filter(([name,,text])=>text!==acknowledged[name])
            sent={results:results.length,events:events.at(-1)?.n??0,sections:news}
            return {desk:desk.id,claim:false,after,status:status(),
                sections:Object.fromEntries(news),results:results.slice(),events:events.slice()}
        },
        tick(t) {
            start(t)
            for (const [rec,limit] of arriving) {
                if (t<limit && !reached(rec,t)) continue
                arriving.delete(rec)
                if (painting.has(rec)) progress(rec,'settled')
                else painting.set(rec,{state:'settled',data:{},notes:[],first:desk.frame(),at:t})
            }
            for (const slot of slots) {
                slot.speech=voice.reading(slot,t)
                slot.pose=slot.agent.sample(t,slot.agent.alive(slot.options.life,slot.source,desk.kind==='headless'))
                for (const {seq,state,t:at,by=null} of slot.agent.events()) {
                    const rec=Array.from(open).find(x=>x.seq===seq)
                    if (!rec) continue
                    if (state==='settled') {
                        // A blink, speech or an expression can keep a channel from its target.
                        arriving.set(rec,t+1)
                        continue
                    }
                    rec.over=at
                    progress(rec,state,state==='replaced'?{replacedBy:by}:undefined)
                }
                if (['clip','remote'].includes(slot.source) && slot.agent.live(t)) {
                    const taker=slot.source==='clip' && doers.get('clip'+slot.index)
                    const by=taker && taker.turn===slot.turn?taker.id:null
                    for (const rec of open)
                        if (rec.slot===slot && ['pose','motion'].includes(kindOf(rec)) && !waiting.has(rec))
                            progress(rec,'replaced',{replacedBy:by})
                    slot.agent.release(null,t,0)
                }
            }
            observe()
            keep(t)
            for (const [rec,watch] of watchers) {
                try {
                    const step=watch(t)
                    if (step) progress(rec,step.state,step.data)
                } catch (error) { fail(rec,error,true) }
            }
            // Without a picture the outcome still counts.
            for (const [rec,item] of painting) {
                const {state,data,notes,at}=item
                if (item.first===Infinity && t>=at) item.first=desk.frame()+1
                if (t-at<=2) continue
                painting.delete(rec)
                report(rec,state,{data,notes})
            }
        },
        // hidden: whether each performer was away in this frame.
        painted(seq,hidden=[]) {
            for (const [rec,{state,data,notes,first}] of painting) if (seq>=first) {
                painting.delete(rec)
                report(rec,state,{frame:seq,data,notes})
            }
            if (!desk.programReady()) return
            for (const resume of frames.splice(0)) resume()
            for (const rec of pictures) {
                if (rec.taking || seq<=(rec.args.afterFrame??-1)) continue
                rec.taking=true
                picture(rec,seq,hidden)
            }
        },
        // The core refused to draw something and the desk took it back.
        rejected(slot,reason) {
            const refusal=refused('render_refused','The model could not draw this. It was taken back.')
            for (const rec of open) {
                if (rec.slot!==slot || waiting.has(rec)) continue
                const look=painting.has(rec) && ['outfit','prop'].includes(rec.args.action)
                if (reason!=='wardrobe' && kindOf(rec)==='clips' || reason!=='clip' && look) fail(rec,refusal,true)
            }
        },
    }

    async function picture(rec,frame,hidden) {
        try {
            const {width,height,mimeType,blob}=desk.snapshot(rec.args.width,rec.args.format)
            const actors=slots.map(({performance:live},i)=>({actor:i+1,away:!!hidden[i],
                expression:hidden[i]?null:live.current,playing:hidden[i]?null:live.playing.map(x=>x.item.name)}))
            if (await send({seq:rec.seq,kind:'picture',frame,width,height,mimeType,actors},await blob)) {
                delivered(rec)
                pictures=pictures.filter(x=>x!==rec)
            }
        } catch (error) {
            pictures=pictures.filter(x=>x!==rec)
            fail(rec,error,true)
        } finally { rec.taking=false }
    }
}