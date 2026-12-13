export const stage=document.getElementById('stage')
const ctx=stage.getContext('2d')
const colors={green:'#00ff00',blue:'#0000ff',dark:'#0d1420'}
export const clear=()=>ctx.clearRect(0,0,stage.width,stage.height)

export async function paint({layers,background}) {
    const images=await Promise.all(layers.map(async layer=>{
        if (!layer.image) return null
        const image=new Image()
        image.src='data:image/png;base64,'+layer.image
        await image.decode()
        return image
    }))
    const w=stage.width,h=stage.height
    clear()
    if (colors[background]) {
        ctx.fillStyle=colors[background]
        ctx.fillRect(0,0,w,h)
    }
    for (const [i,layer] of layers.entries()) {
        const x=(i+.5)*w/layers.length
        if (images[i]) ctx.drawImage(images[i],x-h/2,0,h,h)
        if (layer.effect==='away') {
            ctx.fillStyle='#0f213a'
            ctx.fillRect(x-146,h/2-48,292,96)
            ctx.fillStyle='white'
            ctx.font='bold 32px system-ui'
            ctx.textAlign='center'
            ctx.fillText('Be right back',x,h/2+10)
        } else if (layer.effect) {
            const heart=layer.effect==='heart'
            for (let j=0;j<24;j++) {
                const y=(performance.now()*.18+j*179)%h
                ctx.fillStyle=['#fc79a7','#71ecca','#f6c568'][heart?0:j%3]
                ctx.font='bold 28px system-ui'
                ctx.fillText(heart?'♥':'◆',x+Math.sin(j*12.34+y/240)*210,heart?h-y:y)
            }
        }
    }
}

const hash = new URLSearchParams(location.hash.slice(1))
export const isView=hash.has('view')
const token=hash.get(isView?'view':'desk')
export async function post(path,body='') {
    const res=await fetch('/'+path,{method:'POST',headers:{Authorization:'Bearer '+token},body,
        signal:AbortSignal.timeout(20000)})
    if (!res.ok) {
        const info=await res.json().catch(()=>({}))
        throw Error(info.error||'Studio access denied. Reopen the original URL.')
    }
    return res
}

export async function view() {
    let seq=''
    while (true) {
        try {
            const res=await post('view',seq)
            if (res.status===205) {clear();seq=''}
            if (res.status===200) {
                const data=await res.text()
                const split=data.indexOf('\n')
                await paint(JSON.parse(data.slice(split+1)))
                seq=data.slice(0,split)
            }
            if (res.status!==205) continue
        } catch {
            clear()
            await new Promise(resolve=>setTimeout(resolve,500))
        }
        await new Promise(resolve=>setTimeout(resolve,16))
    }
}
