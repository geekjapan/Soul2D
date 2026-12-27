const sides=['L','R']
const fingers=['thumb','index','middle','ring','little']
export const limbChannels={leanX:'ParamLeanX',leanY:'ParamLeanY',hipX:'ParamHipX',hipZ:'ParamHipZ'}
export const limbAbsolute=[]
for (const side of sides) {
    for (const name of ['shoulder','arm','elbow','wrist',...fingers,'pinch']) {
        limbChannels[name+side]='Param'+name[0].toUpperCase()+name.slice(1)+side
    }
    limbChannels['hand'+side+'Visible']='ParamHand'+side+'Visible'
    limbAbsolute.push('elbow'+side,...fingers.map(name=>name+side),'pinch'+side,'hand'+side+'Visible')
}

const clamp=(v,lo=-1)=>Math.max(lo,Math.min(1,v))
// Head, gaze and torso go beyond the travel of 1 until Motion has subtracted the neutral pose. For an angle, 3 is 90°.
export const widest=3
export const wide=v=>Math.max(-widest,Math.min(widest,v))
const finite=p=>Number.isFinite(p?.x) && Number.isFinite(p.y) && (p.z===undefined || Number.isFinite(p.z))
const reliable=score=>Number.isFinite(score) && score>.55 && score<=1
const distance=(a,b)=>Math.hypot(a.x-b.x,a.y-b.y,(a.z??0)-(b.z??0))

// HandLandmarker sets every visibility to zero when it has no per-joint confidence.
function landmarks(points,world,aspect,pose=false) {
    const scored=pose || points.some(p=>p?.visibility>0)
    return points.map((p,i)=>{
        if (!finite(p) || p.x<0 || p.x>1 || p.y<0 || p.y>1 || (scored && !reliable(p.visibility))) return
        if (world) return finite(world[i]) ? world[i] : undefined
        return {x:p.x,y:p.y/aspect,z:p.z}
    })
}

function bend(a,b,c) {
    const u=distance(a,b),v=distance(b,c)
    if (u<1e-6 || v<1e-6) return NaN
    const dot=(b.x-a.x)*(c.x-b.x)+(b.y-a.y)*(c.y-b.y)+((b.z??0)-(a.z??0))*((c.z??0)-(b.z??0))
    return Math.acos(clamp(dot/(u*v)))
}

// Detector: x picture right, y down, z away from the viewer. Channels: picture right, up, toward the viewer.
function bodySignals(out,pose,world,aspect) {
    const p=landmarks(pose,world,aspect,true)
    const shoulder=pose.length===2 ? 0 : 11
    if (p[shoulder] && p[shoulder+1]) {
        const left=pose[shoulder],right=pose[shoulder+1]
        out.bodyX=wide((left.x+right.x-1)*2)
        out.bodyY=wide((1.25-left.y-right.y)*2)
        out.bodyZ=wide((left.y-right.y)*4)
    }
    if (pose.length===2) return
    for (const [i,side] of sides.entries()) {
        const top=p[11+i],elbow=p[13+i],wrist=p[15+i]
        if (!top) continue
        out['shoulder'+side]=clamp(1-2*pose[11+i].y)
        if (!elbow) continue
        const arm=distance(top,elbow)
        if (arm<1e-6) continue
        out['arm'+side]=clamp((top.y-elbow.y)/arm)
        const angle=wrist && bend(top,elbow,wrist)
        if (Number.isFinite(angle)) out['elbow'+side]=clamp(angle/(Math.PI*5/6),0)
    }
    const a=p[23],b=p[24]
    if (!a || !b || distance(a,b)<1e-6) return
    out.hipX=clamp((pose[23].x+pose[24].x-1)*2)
    out.hipZ=clamp(2*(a.y-b.y)/distance(a,b))
    if (!p[11] || !p[12]) return
    const x=p[11].x+p[12].x-a.x-b.x,y=a.y+b.y-p[11].y-p[12].y
    const z=a.z+b.z-p[11].z-p[12].z
    const length=Math.hypot(x,y,Number.isFinite(z)?z:0)
    if (length<1e-6) return
    out.leanX=clamp(2*x/length)
    if (Number.isFinite(z)) out.leanY=clamp(2*z/length)
}

function handSignals(out,{points,world},side,aspect) {
    const p=landmarks(points,world,aspect)
    if (!p[0] || !p[9]) return
    const palm=distance(p[0],p[9])
    if (palm<1e-6) return
    const hand='hand'+side
    out[hand+'Visible']=1
    out[hand+'X']=clamp(2*points[9].x-1)
    out[hand+'Y']=clamp(1-2*points[9].y)
    const dx=points[9].x-points[0].x,dy=(points[0].y-points[9].y)/aspect
    if (Math.hypot(dx,dy)>.001) out['wrist'+side]=clamp(Math.atan2(dx,dy)*2/Math.PI)
    const dist=i=>Math.hypot(points[i].x-points[0].x,points[i].y-points[0].y)
    const tips=[8,12,16,20]
    if (tips.every(i=>p[i])) {
        const reach=tips.reduce((sum,i)=>sum+dist(i),0)
        out[hand]=clamp((reach/Math.max(.001,4*dist(9))-1.05)*1.25,0)
    }
    if (p[4] && p[8]) out['pinch'+side]=clamp((.55-distance(p[4],p[8])/palm)/.35,0)
    for (const [i,name] of fingers.entries()) {
        const j=1+4*i
        const a=p[j],b=p[j+1],c=p[j+2],d=p[j+3]
        if (!a || !b || !c || !d) continue
        const arc=bend(a,b,c)+bend(b,c,d)+(i===0?0:.5*bend(p[0],a,b))
        const degrees=arc*180/Math.PI
        if (Number.isFinite(degrees)) out[name+side]=clamp((degrees-20)/(i===0?90:160),0)
    }
    if (fingers.slice(1).every(key=>out[key+side]>=.6)) out['pinch'+side]=0
}

export function limbSignals({pose,poseWorld,hands,aspect=1}) {
    const out={}
    if (!Number.isFinite(aspect) || aspect<=0) aspect=1
    if (Array.isArray(pose)) bodySignals(out,pose,poseWorld,aspect)
    // The detector names the person's own hand in an unmirrored picture. A mirrored one would swap them.
    if (Array.isArray(hands)) {
        for (const h of [...hands].sort((a,b)=>(b?.score??1)-(a?.score??1))) {
            const side=h?.side==='Left'?'L':h?.side==='Right'?'R':null
            if (!side || out['hand'+side+'Visible'] || !Array.isArray(h.points) || h.points.length!==21) continue
            if (h.score!==undefined && !reliable(h.score)) continue
            handSignals(out,h,side,aspect)
        }
    }
    return out
}

const shapes={open:[0,0,0,0],fist:[1,1,1,1],peace:[0,0,1,1],point:[0,1,1,1]}
const names=Object.keys(shapes)
export const gestureNames=sides.flatMap(side=>[...names,'pinch'].map(name=>name+side))

function classify(raw,side) {
    if (raw['hand'+side+'Visible']===0) return null
    const curls=fingers.slice(1).map(key=>raw[key+side])
    if (!curls.every(Number.isFinite)) return null
    const shape=names.find(name=>shapes[name].every((bent,i)=>bent?curls[i]>=.6:curls[i]<=.35))
    if (shape!=='fist' && raw['pinch'+side]>=.75) return 'pinch'+side
    return shape ? shape+side : null
}

export class Gesture {
    constructor() {
        this.hands={}
        this.last=this.next=-Infinity
    }
    sample(t,raw,links) {
        if (!Number.isFinite(t) || t<=this.last) return null
        const stale=t-this.last>=.45
        this.last=t
        let edge=null
        for (const side of sides) {
            const name=classify(raw,side)
            const hand=this.hands[side]??={held:null}
            if (stale || hand.candidate!==name) {
                hand.candidate=name
                hand.since=t
                continue
            }
            if (name===hand.held || t-hand.since<.18) continue
            hand.held=null
            if (name && links && !links[name]) hand.held=name
            else if (name && t>=this.next) {
                edge=hand.held=name
                this.next=t+.5
            }
        }
        return edge
    }
}
