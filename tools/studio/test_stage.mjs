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
