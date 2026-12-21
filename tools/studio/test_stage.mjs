import assert from 'node:assert/strict'
import test from 'node:test'

test('the viewer removes only Away layers until a fresh frame or a full reset',async ()=>{
    let picture=[],pixel
    const ctx={
        clearRect(){picture=[]}, save(){}, scale(){}, restore(){}, fillRect(){},
        drawImage(){picture.push(pixel)}, fillText(text){picture.push(text)}
    }
    const layer={putImageData(image){pixel=image.data[0]},clearRect(){pixel=0}}
    globalThis.document={
        getElementById:()=>({dataset:{},getContext:()=>ctx}),
        createElement:()=>({getContext:()=>layer})
    }
    globalThis.ImageData=class {constructor(data){this.data=data}}
    globalThis.location={hash:'#view=test'}
    const {view}=await import('./stage.js')

    function frame(seq,left,right) {
        const header=JSON.stringify({seq,size:1,width:960,height:540,background:'alpha',effects:['','']})
        return new Response(new Blob([header+'\n',Uint8Array.of(left,0,0,255,right,0,0,255)]))
    }
    const away=mask=>new Response(null,{status:205,headers:{'X-Studio-Away':mask}})
    const replies=[frame(1,11,12),away(2),new Response(null,{status:204}),away(3),
        frame(2,21,22),away(1),new Response(null,{status:205}),frame(3,31,32),new Response(null,{status:403})]
    const seen=[]
    await new Promise(done=>{
        globalThis.fetch=async (path,{body})=>{
            seen.push([body,picture])
            if (replies.length) return replies.shift()
            done()
            return new Promise(()=>{})
        }
        view()
    })
    const card='Be right back'
    assert.deepEqual(seen,[
        ['',[]],['1',[11,12]],['1',[11,card]],['1',[11,card]],['1',[card,card]],
        ['2',[21,22]],['2',[card,22]],['',[]],['3',[31,32]],['',[]]
    ])
})

function cameraStage() {
    const reads=[]
    const stage={width:1,height:1,dataset:{},getContext(type,options) {
        assert.equal(type,'2d')
        assert.deepEqual(options,{willReadFrequently:true})
        return {getImageData(x,y,width,height) {
            const seq=Number(stage.dataset.sequence)
            reads.push(seq)
            return {data:Uint8ClampedArray.of(seq,60,77,255),width,height}
        }}
    }}
    globalThis.document={getElementById:()=>stage,createElement:()=>({getContext:()=>({})})}
    globalThis.location={hash:'#desk=test'}
    return {stage,reads}
}

test('camera packets preserve both edges, holes, color and full-width rows at both resolutions',async ()=>{
    cameraStage()
    const {cameraPacket}=await import('./stage.js?pixels')
    const badge=new Uint8ClampedArray(4*6)
    badge.set([9,8,7,255])
    const small=await cameraPacket(1,{data:badge,width:3,height:2}).arrayBuffer()
    assert.deepEqual([...new Uint8Array(small,8)],[0,0,0,1,0,0,1,0,3,0,0,0,9,8,7])
    for (const height of [540,1080]) {
        const width=height*16/9
        const data=new Uint8ClampedArray(width*height*4)
        const words=new Uint32Array(data.buffer)
        const margin=[1,4,9,255]
        data.set(margin)
        words.fill(words[0])
        data.set([5,6,7,111],4)
        data.set([9,8,7,0],12)
        data.set([7,6,5,255],4*width)
        data.set([19,18,17,255],8*width-4)
        data.set([3,2,1,128],data.length-4)
        const seq=Number.MAX_SAFE_INTEGER
        const packet=await cameraPacket(seq,{data,width,height}).arrayBuffer()
        const header=new DataView(packet)
        assert.equal(header.getBigUint64(0,true),BigInt(seq))
        assert.deepEqual([...new Uint8Array(packet,8,4)],[1,4,9,1])
        const row=y=>[header.getUint16(12+4*y,true),header.getUint16(14+4*y,true)]
        assert.deepEqual(row(0),[1,3])
        assert.deepEqual(row(1),[0,width])
        assert.deepEqual(row(2),[width,0])
        assert.deepEqual(row(height-1),[width-1,1])
        const rgb=new Uint8Array(packet,12+4*height)
        assert.equal(rgb.length,(width+4)*3)
        assert.deepEqual([...rgb.slice(0,12)],[5,6,7,1,4,9,9,8,7,7,6,5])
        assert.deepEqual([...rgb.slice(-6)],[19,18,17,3,2,1])
    }
})

test('camera uploads read only the latest pending paint and retire stale or stopped work',async t=>{
    const {stage,reads}=cameraStage()
    const {cameraOutput}=await import('./stage.js?camera')
    let clock=0,active=true,finish
    t.mock.method(performance,'now',()=>clock)
    const sent=[]
    globalThis.fetch=(path,{body,headers})=>{
        assert.equal(path,'/camera/rows')
        assert.equal(headers.Authorization,'Bearer test')
        sent.push(body)
        return new Promise(resolve=>{finish=()=>resolve(new Response(null,{status:204}))})
    }
    const send=cameraOutput(()=>active)
    const paint=seq=>{stage.dataset.sequence=String(seq);return send()}
    const first=paint(1)
    await paint(2)
    await paint(3)
    assert.deepEqual(reads,[1])
    finish()
    await new Promise(resolve=>setImmediate(resolve))
    assert.deepEqual(reads,[1,3])
    assert.equal(new DataView(await sent[1].arrayBuffer()).getBigUint64(0,true),3n)
    await paint(4)
    clock+=500
    finish()
    await first
    const last=paint(5)
    await paint(6)
    active=false
    finish()
    await last
    assert.deepEqual(reads,[1,3,5])
    active=true
    globalThis.fetch=async ()=>{throw Error('camera disconnected')}
    await assert.rejects(paint(7),/disconnected/)
    globalThis.fetch=async ()=>new Response(null,{status:204})
    await paint(8)
    assert.deepEqual(reads,[1,3,5,7,8])
})
