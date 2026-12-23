import {absolute,clamp,refused,shows,signedSpeed} from './motion.js'

const smooth=x=>x*x*(3-2*x)
const curves={smooth,linear:x=>x,hold:x=>x<1?0:1}
const headLag=.08 // The eyes lead the head by this many seconds.
const nods=[[0,0],[180,-.45],[360,.12],[540,-.3],[760,0]]
const held=(x,rest=0)=>[[0,rest],[300,x],[1700,x],[2100,rest]]
const raised=x=>[[0,0],[300,x],[1900,x],[2300,0]]
// A hand that is not always drawn goes down before it shows, and rises from there. It leaves the same way.
const dip=200,lifted=x=>[[0,0],[dip-30,-1],[dip,-1],[dip+320,x],[1940,x],[2300,-1]]
const waves=(from,to)=>[[0,0],...Array.from({length:9},(_,i)=>[from+(to-from)/9*i,i%2?-.5:.5]),[2300,0]]
const scale=(keys,k,later=0)=>keys.map(([t,x],i)=>[t+(i && i<keys.length-1?later:0),x*k])
const glance=[[0,0],[500,-.7],[1100,-.7],[1700,.7],[2300,.7],[2800,0]]
const bow=[[0,0],[450,-.85],[900,-.85],[1500,0]]
const chuckle=[0,1,2,3].flatMap(i=>[[240*i,0],[240*i+120,.2]]).concat([[960,0]])
const eyes=keys=>({eyeL:keys,eyeR:keys})
const either=(...names)=>has=>names.some(has)

// Times in ms at speed 1, values at strength 1. Up and picture right are positive.
export const gestures={
    nod:{needs:either('pitch'),lanes:{pitch:nods}},
    shake:{needs:either('yaw'),lanes:{yaw:[[0,0],[150,-.45],[380,.45],[600,-.3],[780,.15],[960,0]]}},
    tilt:{needs:either('roll'),lanes:{roll:[[0,0],[280,.45],[1100,.45],[1500,0]]}},
    bow:{needs:either('pitch'),lanes:{pitch:bow,bodyY:scale(bow,.7),...eyes([[0,1],[450,.3],[900,.3],[1500,1]])}},
    laugh:{needs:either('pitch'),lanes:{pitch:chuckle,bodyY:scale(chuckle,.6),
        smile:[[0,0],[120,1],[960,1],[1100,0]],...eyes([[0,1],[120,.12],[960,.12],[1100,1]])}},
    think:{needs:either('gazeX','roll'),lanes:{gazeX:held(.55),gazeY:held(.6),roll:held(.22),pitch:held(.12)}},
    look_around:{needs:either('yaw','gazeX'),lanes:{gazeX:glance,yaw:scale(glance,.6,1000*headLag)}},
    sway:{needs:either('bodyZ','roll'),lanes:{bodyZ:[[0,0],[600,.4],[1800,-.4],[2400,0]],
        roll:[[0,0],[600,.2],[1800,-.2],[2400,0]]}},
    bounce:{needs:either('bodyY'),lanes:{bodyY:[[0,0],[140,.5],[320,-.15],[480,.35],[700,0]]}},
    shrug:{needs:has=>has('shoulderL') && has('shoulderR'),lanes:{shoulderL:[[0,0],[220,.8],[700,.8],[1050,0]],
        shoulderR:[[0,0],[220,.8],[700,.8],[1050,0]],roll:[[0,0],[220,.12],[700,.12],[1050,0]]}},
    wave:{needs:either('armR','handR'),
        lanes:{armR:raised(.8),elbowR:raised(.5),handR:raised(1),wristR:waves(300,2100)},
        hidden:{handRVisible:[[0,0],[dip-1,0],[dip,1],[2299,1],[2300,0]],armR:lifted(.8),handRY:lifted(0),
            elbowR:[[0,0],[dip,0],[dip+320,.5],[1940,.5],[2300,0]],handR:raised(1),wristR:waves(dip+320,1940)}},
}
export const supported=map=>Object.keys(gestures).filter(name=>gestures[name].needs(key=>map[key]))

function sized(channel,x,strength) {
    if (shows.test(channel) || /^(arm|hand)R/.test(channel) && x<0) return x
    if (channel==='eyeL' || channel==='eyeR') return clamp(1-(1-x)*strength,0,1)
    return clamp(x*strength)
}
// shown: the hand is up already, so it need not come from below.
export function gestureKeys(name,strength,speed,map,shown=false) {
    const can=supported(map)
    if (!can.includes(name)) throw refused('unsupported_gesture','This performer lacks the channels for '+name+'. '+
        (can.length?'It has '+can.length+': '+can.join(', ')+'.':'It has no gestures.'))
    const times=new Map(),{lanes,hidden}=gestures[name],rises=hidden && map.handRVisible,up=rises && shown
    for (const [channel,keys] of Object.entries(rises?hidden:lanes)) {
        if (!map[channel]) continue
        for (const [t,x] of keys) {
            if (up && t<=dip) continue
            if (!times.has(t)) times.set(t,{t:t/speed,values:{}})
            times.get(t).values[channel]=sized(channel,x,strength)
        }
    }
    return Array.from(times.values()).sort((a,b)=>a.t-b.t)
}

// A repeatable number from 0 to 1 for each seed, lane and index.
function chance(seed,lane,n) {
    let h=Math.imul(seed+1,0x9e3779b1)^Math.imul(lane+1,0x85ebca77)^Math.imul(n+1,0xc2b2ae3d)
    h=Math.imul(h^h>>>15,0x2c1b3c6d)
    h=Math.imul(h^h>>>12,0x297a2d39)
    return ((h^h>>>15)>>>0)/2**32
}
const swings={yaw:[.05,.13],pitch:[.035,.17],roll:[.045,.21]} // Travel and swings per second

class Life {
    constructor(seed) {
        this.seed=seed
        this.level=0
    }
    between(lane,n,a,b) {
        return a+(b-a)*chance(this.seed,lane,n)
    }
    // Fades in and out over 0.6 s, so switching it never moves the head at once.
    sample(t,on) {
        const dt=Math.max(0,t-(this.last??t))
        this.last=t
        this.level=clamp(this.level+(on?dt:-dt)/.6,0,1)
        this.glance??={n:0,at:t,from:[0,0],to:[0,0],next:t+this.between(5,0,1.4,4.5)}
        this.lids??={n:0,at:t-1,next:t+this.between(6,0,2.2,6.8)}
        const {glance:g,lids:b}=this
        while (t>=g.next) {
            g.n++
            Object.assign(g,{at:g.next,from:g.to,to:[this.between(3,g.n,-.12,.12),this.between(4,g.n,-.06,.06)]})
            g.next+=this.between(5,g.n,1.4,4.5)
        }
        while (t>=b.next) {
            b.n++
            b.at=b.next
            b.twice=chance(this.seed,7,b.n)<.12
            b.next+=this.between(6,b.n,2.2,6.8)
        }
        const level=smooth(this.level),values={}
        for (const [i,[key,[size,rate]]] of Object.entries(swings).entries()) {
            // From side to side by a varying amount: free noise would stand still for seconds at a time.
            const x=2*t*rate,n=Math.floor(x)
            const turn=k=>this.between(i,k,.3,1)*(k%2?-size:size)
            values[key]=level*(turn(n)+(turn(n+1)-turn(n))*smooth(x-n))
        }
        const f=smooth(clamp((t-g.at)/.06,0,1))
        for (const [i,key] of ['gazeX','gazeY'].entries()) values[key]=level*(g.from[i]+(g.to[i]-g.from[i])*f)
        return {values,blink:on?Math.min(lid(t-b.at),b.twice?lid(t-b.at-.3):1):undefined}
    }
}
// 70 ms down, 40 ms closed, 120 ms up
const lid=s=>s<=0?1:clamp(Math.max(1-s/.07,(s-.11)/.12),0,1)

// The value of one channel s seconds into its keys. Keys that repeat also ease from the last one to the first.
function follow({keys,period,repeat},s) {
    const first=keys[0],last=keys.at(-1)
    const n=period?clamp(Math.floor(s/period),0,repeat-1):0,u=s-n*period
    const i=keys.findIndex(k=>k.t>u)
    const a=keys[(i<0?keys.length:i)-1]??(n?{...last,t:last.t-period}:first)
    const b=keys[i]??(n<repeat-1?{...first,t:first.t+period}:last)
    return b.t>a.t?a.x+(b.x-a.x)*curves[b.ease](clamp((u-a.t)/(b.t-a.t),0,1)):a.x
}

// What an agent makes one performer do. Each channel belongs to the newest command that named it.
export class AgentLayer {
    constructor(seed) {
        this.drift=new Life(seed)
        this.tracks=new Map()
        this.commands=new Set()
        this.queue=[]
        this.idle={gazeX:0,gazeY:0}
        this.performed=false
    }
    // cmd: {seq,id,values?,look?,holdMs?,easeMs?,releaseMs?}. map is the performer's channel mapping.
    pose(cmd,t,map) {
        const {values={},look,holdMs=3000,easeMs=250,releaseMs=400}=cmd
        const ease=easeMs/1000,until=t+holdMs/1000
        const lanes={}
        const lane=(key,x,start=t)=>lanes[key]={keys:[{t:0,x}],period:0,repeat:1,start,ease,curve:'smooth'}
        if (look) {
            const {x,y,head=.35}=look
            lane('gazeX',.9*x).wander=lane('gazeY',.9*y).wander=.25
            if (head) {
                lane('yaw',head*x,t+headLag)
                lane('pitch',head*y,t+headLag)
            }
        }
        for (const [key,x] of Object.entries(values)) lane(key,x)
        return this.take(cmd,lanes,t,map,until,releaseMs/1000)
    }
    // cmd: {seq,id,gesture?,strength?,speed?,keys?,repeat?,easeMs?,releaseMs?}
    motion(cmd,t,map) {
        const {gesture,strength=1,speed=1,repeat=1,easeMs=150,releaseMs=400}=cmd
        const hand=this.tracks.get('handRVisible'),up=hand && this.at('handRVisible',hand,t)
        const keys=gesture?gestureKeys(gesture,strength,speed,map,up && up[0]*up[1]>=.5):cmd.keys
        const period=keys.at(-1).t/1000,ease=easeMs/1000,lanes={}
        for (const {t:ms,values,ease:curve='smooth'} of keys) for (const [key,x] of Object.entries(values)) {
            // A channel first named later eases to that key from its present pose.
            lanes[key]??={keys:[],period,repeat,start:t,...ms?{ease:ms/1000,curve}:{ease,curve:'smooth'}}
            lanes[key].keys.push({t:ms/1000,x,ease:curve})
        }
        return this.take(cmd,lanes,t,map,t+Math.max(period*repeat,ease),releaseMs/1000)
    }
    take({seq,id},lanes,t,map,until,release) {
        this.advance(t)
        const names=Object.keys(lanes),accepted=names.filter(key=>map[key])
        if (!accepted.length)
            throw refused('unmapped_channels','This performer has none of these channels: '+names.join(', ')+'.')
        const settle=Math.min(until,Math.max(...accepted.map(key=>{
            const {period,start,ease}=lanes[key]
            return period?until:start+ease
        })))
        const command={seq,id,settle,end:until+release}
        for (const key of accepted) {
            const lane=lanes[key],old=this.tracks.get(key)
            // A renewed pose goes on easing. It does not start again from a standstill.
            if (old && !lane.period && !old.period && old.keys[0].x===lane.keys[0].x && t<old.until
                && old.start+old.ease<=lane.start+lane.ease) {
                this.tracks.set(key,{...old,command,until,release})
                continue
            }
            this.tracks.set(key,{...lane,...this.found(key,old,t),command,until,release})
        }
        this.commands.add(command)
        this.performed=true
        const left=new Set(Array.from(this.tracks.values(),x=>x.command)),replaced=[]
        for (const c of this.commands) if (!left.has(c)) {
            this.finish(c,'replaced',t,id)
            replaced.push(c.id)
        }
        return {accepted,ignored:names.filter(key=>!map[key]),replaced}
    }
    // Lets go of the commands with these ids, or of all, whatever they still hold.
    release(ids,t,fadeS) {
        this.advance(t)
        for (const [key,track] of this.tracks) {
            const {command,until,release}=track
            if (ids && !ids.includes(command.id)) continue
            this.tracks.set(key,{...track,...this.found(key,track,t),start:Infinity,until:t,
                release:Math.min(fadeS,until+release-t)})
            this.finish(command,'cancelled',t)
        }
    }
    finish(command,state,t,by) {
        if (this.commands.delete(command)) this.queue.push({seq:command.seq,id:command.id,state,t,by})
    }
    // [value, weight] of a channel: the pose the command found, cross-faded to its own keys.
    at(key,{from,base,taken,speed,keys,period,repeat,start,ease,curve,wander,until,release},t) {
        const s=Math.min(t,until)-start
        const f=ease>0?curves[curve](clamp(s/ease,0,1)):s<0?0:1
        const weight=base+(1-base)*f
        const own=follow({keys,period,repeat},s)+(wander?wander*this.idle[key]:0)
        // The movement that was under way runs out over 0.25 s. It does not stop dead.
        const u=clamp((t-taken)/.25,0,1),found=from+speed*.25*u*(1-u)**2
        const value=weight?(found*base*(1-f)+own*f)/weight:own
        const fall=t<until?1:release>0?1-smooth(clamp((t-until)/release,0,1)):0
        return [clamp(value,absolute.has(key)?0:-1,1),weight*fall]
    }
    // Where a channel is and how fast it moves, for the command or the release that takes it over.
    found(key,track,t) {
        if (!track) return {from:0,base:0,taken:t,speed:0}
        const [from,base]=this.at(key,track,t)
        const speed=t-track.taken>.01?(from-this.at(key,track,t-.01)[0])/.01:track.speed
        return {from,base,taken:t,speed:clamp(speed,-signedSpeed,signedSpeed)}
    }
    advance(t) {
        for (const c of this.commands) {
            if (!c.settled && t>=c.settle) {
                c.settled=true
                this.queue.push({seq:c.seq,id:c.id,state:'settled',t:c.settle})
            }
            if (t>=c.end) this.finish(c,'ended',c.end)
        }
        for (const [key,{until,release}] of this.tracks) if (t>=until+release) this.tracks.delete(key)
    }
    // life: whether small idle movement and irregular blinks are on, see alive().
    sample(t,life) {
        this.advance(t)
        const {values:idle,blink}=this.drift.sample(t,life)
        this.idle=idle
        const values={},weights={}
        for (const [key,track] of this.tracks) [values[key],weights[key]]=this.at(key,track,t)
        return {values,weights,life:idle,blink}
    }
    alive(option,source,headless) {
        return option==='on' || option==='auto' && source==='idle' && (headless || this.performed)
    }
    events() {
        return this.queue.splice(0)
    }
    owners(t) {
        const out={}
        for (const [key,{command,until}] of this.tracks)
            if (t<until) out[key]={id:command.id,remainingMs:Math.round((until-t)*1000)}
        return out
    }
    live(t) {
        return Array.from(this.tracks.values()).some(x=>t<x.until+x.release)
    }
}
