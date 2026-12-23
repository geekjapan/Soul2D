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

test('a performer who goes away is gone in the same picture, while the card and a return ease in',async t=>{
    let drawn=[],clock=1000
    const ctx={globalAlpha:1,clearRect() {drawn=[]},save() {},scale() {},restore() {},
        drawImage() {drawn.push(['performer',this.globalAlpha])},fillRect() {},
        fillText() {drawn.push(['card',this.globalAlpha])}}
    globalThis.document={getElementById:()=>({dataset:{},getContext:()=>ctx}),
        createElement:()=>({getContext:()=>({putImageData() {},clearRect() {}})})}
    globalThis.ImageData=class {}
    globalThis.location={hash:'#desk=test'}
    t.mock.method(performance,'now',()=>clock)
    const {paint}=await import('./stage.js?away')
    const draw=(away,ms)=>{
        clock+=ms
        paint({layers:[away?{effect:'away'}:{effect:'',pixels:[]}],background:'alpha',size:1,width:960,height:540,seq:1})
        const [[what,alpha],...rest]=drawn
        assert.equal(rest.length,0)
        assert.equal(ctx.globalAlpha,1)
        return [what,Math.round(alpha*100)/100]
    }
    assert.deepEqual(draw(false,0),['performer',1])
    assert.deepEqual([0,150,150,9000].map(ms=>draw(true,ms)),[['card',0],['card',.5],['card',1],['card',1]])
    assert.deepEqual([33,150,150,33].map(ms=>draw(false,ms)),
        [['performer',0],['performer',.5],['performer',1],['performer',1]])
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

function reply(seq) {
    return new Response(JSON.stringify({seq,size:1,effects:['away']})+'\n')
}

test('an interrupted render skips one picture and uses the next pose without resending the old one',async t=>{
    cameraStage()
    const {createRenderer}=await import('./stage.js?render')
    const sent=[]
    t.mock.method(globalThis,'fetch',async (path,{body})=>{
        assert.equal(path,'/render')
        const {seq}=JSON.parse(body)
        sent.push(seq)
        if (seq===2) throw TypeError('Failed to fetch')
        const res=reply(seq)
        if (seq===4) res.arrayBuffer=async ()=>{throw TypeError('Response interrupted')}
        return res
    })
    const render=createRenderer()
    assert.equal((await render({seq:1})).seq,1)
    assert.equal(await render({seq:2}),null)
    assert.equal((await render({seq:3})).seq,3)
    assert.equal(await render({seq:4}),null)
    assert.equal((await render({seq:5})).seq,5)
    assert.deepEqual(sent,[1,2,3,4,5])
})

test('only a newer complete picture clears a render interruption with concurrent workers',async t=>{
    cameraStage()
    const {createRenderer}=await import('./stage.js?render')
    const calls=[]
    t.mock.method(globalThis,'fetch',()=>new Promise((resolve,reject)=>calls.push({resolve,reject})))
    const render=createRenderer()
    const frames=[1,2,3,4,5,6].map(seq=>render({seq}))
    calls[1].resolve(reply(2))
    await frames[1]
    calls[0].reject(TypeError('Stale failure'))
    assert.equal(await frames[0],null)
    calls[3].reject(TypeError('First loss'))
    assert.equal(await frames[3],null)
    calls[2].resolve(reply(3))
    await frames[2]
    calls[4].resolve(new Response(null,{status:204}))
    assert.equal(await frames[4],null)
    calls[5].reject(TypeError('Offline'))
    await assert.rejects(frames[5],/Offline/)
})

test('render timeouts, rejected requests and broken frame headers still surface immediately',async t=>{
    cameraStage()
    const {createRenderer}=await import('./stage.js?render')
    const render=createRenderer()
    const responses=[()=>{throw new DOMException('Timeout','TimeoutError')},
        ()=>new Response(null,{status:403}),()=>new Response('{}\n'),()=>reply(99)]
    t.mock.method(globalThis,'fetch',async ()=>responses.shift()())
    await assert.rejects(render({seq:1}),{name:'TimeoutError'})
    await assert.rejects(render({seq:2}),/denied/)
    await assert.rejects(render({seq:3}),TypeError)
    await assert.rejects(render({seq:4}),/Unexpected frame sequence/)
})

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

test('every render reply announces the newest agent command, also without a frame',async()=>{
    const {createRenderer}=await import('./stage.js'),seen=[]
    globalThis.fetch=async()=>new Response(null,{status:204,headers:{'X-Studio-Commands':'41'}})
    assert.equal(await createRenderer(newest=>seen.push(newest))({seq:1}),null)
    assert.deepEqual(seen,[41])
})

test('a refused request keeps its status, code and body, so that a page can tell why it lost the show',async()=>{
    const {post}=await import('./stage.js')
    const body={error:'Another page performs the show.',code:'not_owner',owner:null}
    globalThis.fetch=async()=>Response.json(body,{status:409})
    await assert.rejects(post('control','{}'),error=>{
        assert.deepEqual([error.message,error.status,error.code,error.info],[body.error,409,'not_owner',body])
        return true
    })
})

test('a page that starts to perform paints no more frames of the page before it',async()=>{
    const {view}=await import('./stage.js')
    let active=true,asked=0
    globalThis.fetch=async()=>{
        asked++
        active=false
        return new Response('not a frame',{status:200})
    }
    await view('output',()=>active)
    assert.equal(asked,1)
})
