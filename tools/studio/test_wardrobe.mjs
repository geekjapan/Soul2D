import assert from 'node:assert/strict'
import test from 'node:test'
import {Motion} from './motion.js'
import {PerformanceMix,profile,ranges} from './performance.js'
import {Wardrobe,choices,triggers,keys,cues,saveProfile,loadProfile,picture,upload} from './wardrobe.js'

function actor() {
    const model={profile:'Fenn',parts:{1:'Coat',2:'Badge'},params:[],clips:{}}
    const options=Object.fromEntries(Object.entries(ranges).map(([k,v])=>[k,v[3]]))
    return {index:1,model,options:{...options,blink:true,spring:true},motion:new Motion(),
        map:{},performance:new PerformanceMix(model),wardrobe:new Wardrobe()}
}
const coat={name:'上着',visibility:{1:true,2:false}}
const badge={slot:3,name:'Star',node:1,active:true,x:.3,y:-.2,size:.05,angle:90,opacity:.4,behind:false}
const file=data=>new Blob([JSON.stringify(data)])
const noop=()=>assert.fail('Unexpected network access')

test('each actor has independent wardrobe, ordered props and a fixed set of local actions',()=>{
    const slot=actor(),right=actor(),w=slot.wardrobe
    w.outfits.push(coat)
    w.outfit=coat.name
    w.props.push({...badge},{...badge,slot:2,name:'Pin',node:null},{...badge,active:false,slot:1,name:'Hat'})
    w.version='latest'
    const frame=w.project()
    assert.deepEqual(frame.visibility,{'1':true,'2':false})
    assert.equal(frame.propVersion,'latest')
    assert.deepEqual(frame.props.map(x=>x.slot),[3,2])
    assert.equal(frame.props[1].node,null)
    assert.equal(frame.props[0].angle,90)
    assert.ok(!JSON.stringify(frame).includes('Star'))
    assert.equal(choices(slot).get('outfit/上着'),'Wear · 上着')
    assert.equal(choices(slot).get('prop/Star'),'Toggle · Star')
    assert.equal(choices(slot).has('broadcast'),false)
    assert.equal(new Set(keys).size,16)
    assert.equal(cues[15],'cue16')
    assert.equal(new Set(triggers).size,26)
    assert.deepEqual(right.wardrobe.project(),{})
    assert.equal(choices(right).has('prop/Star'),false)
    w.clear()
    assert.deepEqual(w.project(),{propVersion:'latest'})
    assert.equal(w.props.length,3)
})

test('a profile restores the selected outfit and links without starting a device, legacy profiles clear props',async()=>{
    const src=actor(),dest=actor()
    Object.assign(src.wardrobe,{outfits:[coat],outfit:coat.name,links:{cue2:'outfit/上着',openL:'expression/smile'}})
    src.inputs={mic:true,cameraId:'camera1'}
    src.source='device'
    dest.source='idle'
    const encoded=saveProfile(src)
    assert.ok(!encoded.includes('camera1'))
    await loadProfile(dest,new Blob([encoded]),noop)
    assert.equal(dest.source,'idle')
    assert.deepEqual(dest.wardrobe.project(),{visibility:coat.visibility})
    assert.deepEqual(dest.wardrobe.links,src.wardrobe.links)
    for (const version of [1,2]) {
        dest.wardrobe.images.set(0,{})
        let uploaded
        await loadProfile(dest,file({...JSON.parse(profile(src)),version}),async(path,body)=>{
            uploaded=[path,JSON.parse(await body.text())]
            return {json:()=>({version:'empty'})}
        })
        assert.deepEqual(uploaded,['props',version===1?{actor:1,images:[]}:{actor:1,images:[],previous:'empty'}])
        assert.deepEqual(dest.wardrobe.project(),{propVersion:'empty'})
    }
})

test('a profile follows a copied model, rejects different files and permits edits in place',async()=>{
    const src=actor(),dest=actor()
    src.model.modelId='same-file'
    dest.model={...dest.model,profile:'new-path',modelId:'same-file'}
    src.options.zoom=3
    const saved=new Blob([saveProfile(src)])
    await loadProfile(dest,saved,noop)
    assert.equal(dest.options.zoom,3)
    dest.model.modelId='different'
    await assert.rejects(loadProfile(dest,saved,noop),{code:'different_model'})
    dest.model.profile=src.model.profile
    await loadProfile(dest,saved,noop)
    await assert.rejects(loadProfile(dest,file({...JSON.parse(profile(src)),profile:'other-path',modelId:'different'}),noop),
        {code:'different_model'})
})

test('invalid profiles cannot replace any live setting or request an external image',async()=>{
    const slot=actor(),w=slot.wardrobe
    const data=JSON.parse(saveProfile(slot))
    slot.options.zoom=3
    for (const corruption of [
        {outfits:[coat,coat]}, {outfits:[{name:'Coat',visibility:{'3':true}}]},
        {outfits:[{name:'Coat',visibility:{1:1}}]}, {outfit:'Missing'},
        {links:{cue1:'prop/Missing'}},{links:{fistL:'start'}},{links:{cue17:'away'}},
        {props:[badge,badge]}, {props:[{...badge,node:3}]},{props:[{...badge,slot:-1}]},
        {props:[{...badge,opacity:2}]}, {props:[{...badge,angle:'90'}]}, {props:[{...badge,size:0}]},
        {props:[{...badge,behind:1}]},{props:[{...badge,name:'../file'}]},{props:[badge]},
    ]) {
        await assert.rejects(loadProfile(slot,file({...data,wardrobe:{...data.wardrobe,...corruption}}),noop),
            {code:'file_refused',message:/Invalid wardrobe/})
        assert.equal(slot.wardrobe,w)
        assert.equal(slot.options.zoom,3)
    }
    data.wardrobe.props=[badge]
    data.pictures=[{slot:3,url:'https://example.invalid/picture.png'}]
    await assert.rejects(loadProfile(slot,file(data),noop),{code:'file_refused',message:/Invalid wardrobe/})
    data.pictures[0].url='data:image/png;base64,AAAA'
    await assert.rejects(loadProfile(slot,file(data),noop),{code:'file_refused',message:/Invalid picture/})
    for (const text of ['secret','null','{}','{"profile":"Fenn","version":2}'])
        await assert.rejects(loadProfile(slot,new Blob([text]),noop),
            e=>e.code==='file_refused' && !e.message.includes('secret'))
    data.wardrobe.props=data.pictures=[]
    slot.wardrobe.images.set(0,{})
    await assert.rejects(loadProfile(slot,file(data),async()=>{throw Error('Connection lost')}),
        {code:'internal_error',message:'Connection lost'})
    assert.equal(slot.options.zoom,3)
    assert.equal(slot.wardrobe,w)
})

test('settings that do not fit a profile are refused before a download',()=>{
    const slot=actor()
    slot.wardrobe.outfits.push({name:'Coat',visibility:Object.fromEntries(Array.from({length:7000},(_,i)=>[i,false]))})
    assert.throws(()=>saveProfile(slot),{code:'limit_reached'})
})

test('prop batches contain only raw straight RGBA and exact dimensions; dimensions checked before decode',async()=>{
    const images=new Map([[3,{width:1,height:1,pixels:new Uint8Array([1,2,3,4])}],
        [2,{width:2,height:1,pixels:new Uint8Array([5,6,7,8,9,10,11,12])}]])
    const version=await upload(async(path,body)=>{
        assert.equal(path,'props')
        const bytes=new Uint8Array(await body.arrayBuffer()),end=bytes.indexOf(10)
        assert.deepEqual(JSON.parse(new TextDecoder().decode(bytes.subarray(0,end))),{
            actor:0,images:[{slot:3,width:1,height:1},{slot:2,width:2,height:1}],
        })
        assert.deepEqual([...bytes.subarray(end+1)],[1,2,3,4,5,6,7,8,9,10,11,12])
        return {json:()=>({version:'new'})}
    },0,images)
    assert.equal(version,'new')
    await assert.rejects(picture(new Blob(['123'])),{code:'file_refused',message:/Select a PNG/})
    const header=new DataView(new ArrayBuffer(24))
    for (const [i,x] of [0x89504e47,0x0d0a1a0a,13,0x49484452,1025,1].entries()) header.setUint32(i*4,x)
    await assert.rejects(picture(new Blob([header])),{code:'file_refused',message:/1024/})
    await assert.rejects(picture(new Blob([new Uint8Array(6*1024*1024+1)])),{code:'file_refused',message:/6 MiB/})
    await assert.rejects(loadProfile(actor(),{size:48*1024*1024+1},noop),{code:'file_refused',message:/48 MiB/})
    header.setUint32(16,1024)
    for (const decode of [()=>Promise.reject(new DOMException('Decode','InvalidStateError')),
        async()=>({width:1024,height:2,close() {}})]) {
        globalThis.createImageBitmap=decode
        await assert.rejects(picture(new Blob([header])),{code:'file_refused',message:/damaged/})
    }
})
