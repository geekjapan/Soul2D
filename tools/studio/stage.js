export const stage=document.getElementById('stage')
const scratch=document.createElement('canvas')
const layer=scratch.getContext('2d')
const colors={green:'#00ff00',blue:'#0000ff',dark:'#0d1420'}
export function clear(ctx=stage.getContext('2d')) {
    ctx.clearRect(0,0,stage.width,stage.height)
    layer.clearRect(0,0,scratch.width,scratch.height)
}

function readFrame(res,buffer) {
    const data=new Uint8Array(buffer)
    const split=data.subarray(0,1024).indexOf(10)
    if (split<0) throw Error('Missing frame header')
    const header=JSON.parse(new TextDecoder().decode(data.subarray(0,split)))
    const stride=header.size**2*4
    let pos=split+1
    const layers=header.effects.map(effect=>{
        if (effect==='away') return {effect}
        const pixels=new Uint8ClampedArray(data.buffer,pos,stride)
        pos+=stride
        return {effect,pixels}
    })
    if (pos!==data.length) throw Error('Unexpected frame length')
    const skipped=res.headers.get('X-Studio-Skipped')
    return {...header,layers,skipped:skipped?skipped.split(',').map(s=>s.split('.')):[]}
}

// Every reply names the newest agent command, so a desk that is behind can fetch it at once.
export function createRenderer(announced=()=>{}) {
    let received=0,missed=0
    return async request=>{
        const body=JSON.stringify(request)
        let res,buffer
        try {
            res=await post('render',body)
            announced(Number(res.headers.get('X-Studio-Commands')))
            if (res.status===204) return null
            buffer=await res.arrayBuffer()
        } catch (error) {
            // A local connection can reset after the host published this pose. Never replay it.
            // A second loss without a newer frame still disconnects the desk and stops devices.
            if (!(error instanceof TypeError)) throw error
            if (request.seq<=received) return null
            if (missed>received) throw error
            missed=request.seq
            return null
        }
        const frame=readFrame(res,buffer)
        if (frame.seq!==request.seq) throw Error('Unexpected frame sequence')
        received=Math.max(received,frame.seq)
        return frame
    }
}

export function createRenderClock() {
    let lastTarget,lastEpoch,lastLimit
    return (start,next,interval,{target,epoch,limit,timer})=>{
        const steady=target===lastTarget && epoch===lastEpoch && limit===lastLimit
        lastTarget=target
        lastEpoch=epoch
        lastLimit=limit
        // Keep the phase after a small timer overrun. After a pause, settings
        // change or stream limit, use the normal deadline without catching up.
        const late=start-next
        const keepPhase=steady && limit===null && timer && late>0 && late<=interval/4
        return (keepPhase?next:Math.max(start,next))+interval
    }
}

const turned=[] // Per performer: whether it was away in the last picture, and since when.
export function paint({layers,background,phase,size,width,height,seq}) {
    if (stage.height!==height) { stage.width=width; stage.height=height }
    if (scratch.width!==size) { scratch.width=size; scratch.height=size }
    const w=960,h=540
    const scale=height/h
    const ctx=stage.getContext('2d')
    clear(ctx)
    ctx.save()
    ctx.scale(scale,scale)
    if (colors[background]) {
        ctx.fillStyle=colors[background]
        ctx.fillRect(0,0,w,h)
    }
    for (const [i,{effect,pixels}] of layers.entries()) {
        const x=(i+.5)*w/layers.length,away=effect==='away',now=performance.now()
        if (turned[i]?.away!==away) turned[i]={away,since:turned[i]?now:-Infinity}
        // The performer is gone at once: whoever goes away must not be seen a moment longer. The card eases in, and
        // the performer who comes back does.
        const part=Math.min(1,(now-turned[i].since)/300),eased=part*part*(3-2*part)
        if (pixels) {
            ctx.globalAlpha=eased
            layer.putImageData(new ImageData(pixels,size,size),0,0)
            ctx.drawImage(scratch,x-h/2,0,h,h)
            ctx.globalAlpha=1
        }
        if (away) {
            const y=h/2+24*(1-eased)
            ctx.globalAlpha=eased
            ctx.fillStyle='#0f213a'
            ctx.fillRect(x-146,y-48,292,96)
            ctx.fillStyle='white'
            ctx.font='bold 32px system-ui'
            ctx.textAlign='center'
            ctx.fillText('Be right back',x,y+10)
            ctx.globalAlpha=1
        } else if (effect) {
            const heart=effect==='heart'
            for (let j=0;j<24;j++) {
                const y=(phase*.18+j*179)%h
                ctx.fillStyle=['#fc79a7','#71ecca','#f6c568'][heart?0:j%3]
                ctx.font='bold 28px system-ui'
                ctx.fillText(heart?'♥':'◆',x+Math.sin(j*12.34+y/240)*210,heart?h-y:y)
            }
        }
    }
    ctx.restore()
    stage.dataset.sequence=seq
}

// Store one RGB span per row. Prefer the common corner color for both margins.
// This also works for a full-width picture and for disjoint performers or effects.
export function cameraPacket(seq,{data,width,height}) {
    const words=new Uint32Array(data.buffer,data.byteOffset,data.byteLength/4)
    const last=words.length-1
    const corner=words[width-1]===words[last] && words[words.length-width]===words[last]?last:0
    const fill=words[corner]
    const header=new DataView(new ArrayBuffer(12+4*height))
    header.setBigUint64(0,BigInt(seq),true)
    for (let c=0;c<3;c++) header.setUint8(8+c,data[4*corner+c])
    header.setUint8(11,1)
    let end=0
    for (let y=0;y<height;y++) {
        const row=y*width
        let left=row,right=row+width
        while (left<right && words[left]===fill) left++
        while (right>left && words[right-1]===fill) right--
        header.setUint16(12+y*4,left-row,true)
        header.setUint16(14+y*4,right-left,true)
        // Compact the private canvas snapshot in place, always behind the unread RGBA.
        for (let i=left*4;i<right*4;i+=4) {
            data[end++]=data[i]
            data[end++]=data[i+1]
            data[end++]=data[i+2]
        }
    }
    return new Blob([header,data.subarray(0,end)])
}

export function cameraOutput(active) {
    // Set the readback hint before the first paint, and only on the camera desk.
    const ctx=stage.getContext('2d',{willReadFrequently:true})
    let busy=false,requested=-Infinity
    return async ()=>{
        requested=performance.now()
        if (busy) return
        busy=true
        try {
            // Keep a single pending notification. Read the newest image once the upload finishes.
            while (active() && performance.now()-requested<450) {
                requested=-Infinity
                const image=ctx.getImageData(0,0,stage.width,stage.height)
                await post('camera/rows',cameraPacket(stage.dataset.sequence,image),3000)
            }
        } finally {
            busy=false
        }
    }
}

// Copy the painted frame before the caller yields. The next paint must not change the picture.
export function snapshot(width,format) {
    const canvas=document.createElement('canvas')
    canvas.width=width
    canvas.height=Math.round(width*stage.height/stage.width)
    const ctx=canvas.getContext('2d')
    if (format==='jpeg') {
        ctx.fillStyle='#000'
        ctx.fillRect(0,0,canvas.width,canvas.height)
    }
    ctx.drawImage(stage,0,0,canvas.width,canvas.height)
    const mimeType='image/'+format
    return {width:canvas.width,height:canvas.height,mimeType,
        blob:new Promise((resolve,reject)=>canvas.toBlob(blob=>
            blob?resolve(blob):reject(Error('The picture could not be encoded.')),mimeType,.8))}
}

const hash = new URLSearchParams(location.hash.slice(1))
export const isView=hash.has('view')
export const headless=hash.has('headless')
const token=hash.get(isView?'view':'desk')
export async function post(path,body='',timeout=20000,key=token) {
    const res=await fetch('/'+path,{method:'POST',headers:{Authorization:'Bearer '+key},body,
        signal:AbortSignal.timeout(timeout)})
    if (!res.ok) {
        const info=await res.json().catch(()=>({}))
        throw Object.assign(Error(info.error||'Studio access denied. Reopen the original URL.'),
            {status:res.status,code:info.code,info})
    }
    return res
}

function hideAway(frame,mask) {
    let changed=false
    for (const [i,{pixels}] of frame.layers.entries()) {
        if (!pixels || !(mask & (1<<i))) continue
        // Both layers can share one response buffer. Erase the hidden pixels before dropping the view.
        pixels.fill(0)
        frame.layers[i]={effect:'away'}
        changed=true
    }
    if (changed) paint(frame)
}

export async function view(key=token,active=()=>true) {
    let frame
    while (active()) {
        try {
            const res=await post('view',frame?String(frame.seq):'',20000,key)
            const data=res.status===200?await res.arrayBuffer():null
            if (!active()) return
            if (data) {
                frame=readFrame(res,data)
                paint(frame)
            }
            if (res.status!==205) continue
            const mask=Number(res.headers.get('X-Studio-Away'))
            if (frame && Number.isInteger(mask) && mask>0 && mask<2**frame.layers.length) {
                hideAway(frame,mask)
            } else {
                frame=null
                clear()
            }
        } catch {
            if (!active()) return
            frame=null
            clear()
            await new Promise(resolve=>setTimeout(resolve,500))
        }
        await new Promise(resolve=>setTimeout(resolve,16))
    }
}
