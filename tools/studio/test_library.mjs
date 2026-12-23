import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import test from 'node:test'
import {Motion,bindings} from './motion.js'
import {PerformanceMix,ranges} from './performance.js'
import {Wardrobe,saveProfile,loadProfile} from './wardrobe.js'
import {saveExpression,saveMix,saveOutfit,saveProp,removeItem,removeProp,link,describe} from './library.js'

const wire=JSON.parse(readFileSync(new URL('./fixtures/control.json',import.meta.url)))
const seconds=()=>performance.now()/1000

function actor() {
    const params=['ParamEyeLOpen','ParamMouthOpenY','ParamCheek','ParamAngleX','Arm'].map((name,i)=>({
        uuid:i+1,name,min:[i<3?0:-1,-1],max:[1,1],defaults:[0,0],is_vec2:i===4,
    }))
    const clips={
        Wave:{length:40,dt:.025,targets:['1:0','2:0','4:0','5:1','99:0'],nodes:{15:'Badge',16:'Coat'}},
        Nod:{length:10,dt:.1,targets:['4:0'],nodes:{}},
    }
    const model={profile:'x',params,clips,parts:{15:'Badge',16:'Coat'}}
    const options=Object.fromEntries(Object.entries(ranges).map(([k,v])=>[k,v[3]]))
    return {index:0,model,options:{...options,spring:true,blink:true,life:'auto'},motion:new Motion(),
        map:bindings(params),performance:new PerformanceMix(model),wardrobe:new Wardrobe()}
}
const blush={values:{'3:0':.8,'5:1':-.25}}
// Everything a library call can reach, as one comparable value.
const state=({performance:p,wardrobe:w,loading})=>structuredClone({expressions:p.expressions,mixes:p.mixes,
    current:p.current,fading:p.fading,playing:p.playing,outfits:w.outfits,outfit:w.outfit,props:w.props,links:w.links,
    images:[...w.images.keys()],version:w.version,loading:!!loading})
async function refuses(slot,code,run,text=/./) {
    const before=state(slot)
    await assert.rejects(async()=>run(),e=>e.code===code && text.test(e.message))
    assert.deepEqual(state(slot),before)
}
// A PNG header and stand-ins for the two browser calls that decode it.
function png(width=2,height=1) {
    const header=new DataView(new ArrayBuffer(24))
    for (const [i,x] of [0x89504e47,0x0d0a1a0a,13,0x49484452,width,height].entries()) header.setUint32(i*4,x)
    return new Blob([header])
}
globalThis.createImageBitmap=async file=>{
    const header=new DataView(await file.arrayBuffer())
    return {width:header.getUint32(16),height:header.getUint32(20),close() {}}
}
globalThis.document={createElement:()=>({toDataURL:()=>'data:image/png;base64,AA==',
    getContext:()=>({drawImage() {},getImageData:(x,y,w,h)=>({data:new Uint8Array(4*w*h)})})})}
function host() {
    const uploads=[]
    return {uploads,post:async(path,body)=>{
        const text=new TextDecoder().decode(await body.arrayBuffer())
        uploads.push(JSON.parse(text.slice(0,text.indexOf('\n'))))
        return {json:()=>({version:'v'+uploads.length})}
    }}
}

test('save creates an entry with defaults and later changes only the fields it is given',()=>{
    const slot=actor(),{performance:p}=slot
    p.fade=.4
    assert.deepEqual(saveExpression(slot,'Blush',blush),{name:'Blush',created:true})
    const {expressions}=p
    assert.deepEqual(expressions,[{name:'Blush',fade:.4,mode:'replace',values:blush.values}])
    assert.deepEqual(saveExpression(slot,'Blush',{mode:'add'}),{name:'Blush',created:false})
    assert.deepEqual(p.expressions,[{name:'Blush',fade:.4,mode:'add',values:blush.values}])
    saveExpression(slot,'Blush',{values:{'3:0':1}})
    assert.deepEqual(p.expressions[0].values,{'3:0':1})
    assert.deepEqual(expressions[0].values,blush.values,'A panel compares lists by identity to see a change')
    assert.equal(p.current,'neutral')

    saveOutfit(slot,'Coat',{visibility:{16:true}})
    saveOutfit(slot,'Coat',{visibility:{15:false}})
    assert.deepEqual(slot.wardrobe.outfits,[{name:'Coat',visibility:{15:false}}])
    assert.equal(slot.wardrobe.outfit,'')
})

test('a mix without lanes leaves mapped eyes and mouth to the performer, one kind of lane empties the other',()=>{
    const slot=actor(),{performance:p}=slot
    saveMix(slot,'Wave',{clip:'Wave'})
    assert.deepEqual(p.mixes[0],{name:'Wave',clip:'Wave',fade:.18,mode:'replace',weight:1,loop:false,
        targets:['4:0','5:1'],nodes:[15,16]})
    saveMix(slot,'Arm',{clip:'Wave',targets:['5:1']})
    assert.deepEqual([p.mixes[1].targets,p.mixes[1].nodes],[['5:1'],[]])
    saveMix(slot,'Arm',{nodes:[16]})
    assert.deepEqual([p.mixes[1].targets,p.mixes[1].nodes],[['5:1'],[16]])
    saveMix(slot,'Arm',{clip:'Nod'})
    assert.deepEqual([p.mixes[1].targets,p.mixes[1].nodes],[['4:0'],[]])
    slot.map.eyeL=slot.map.mouth=''
    saveMix(slot,'All',{clip:'Wave'})
    assert.deepEqual(p.mixes[2].targets,['1:0','2:0','4:0','5:1'])
    for (const key of ['gazeX','mouthRound','vowelA','smile']) {
        slot.map={yaw:'4:0',[key]:'5:1'}
        saveMix(slot,'All',{clip:'Nod'})
        saveMix(slot,'All',{clip:'Wave'})
        assert.deepEqual(p.mixes[2].targets,['1:0','2:0','4:0'],key)
    }
    assert.deepEqual(p.playing,[])
})

test('rename keeps the place, the links, the selection and what plays',async()=>{
    const slot=actor(),{performance:p,wardrobe:w}=slot,{post}=host()
    for (const name of ['A','B']) {
        saveExpression(slot,name,blush)
        saveMix(slot,name,{clip:'Wave',loop:true})
        saveOutfit(slot,name,{visibility:{15:true}})
        await saveProp(slot,name,{},png(),undefined,post)
    }
    p.select('A',seconds(),slot.map)
    p.play('A',seconds())
    w.outfit='A'
    for (const [i,kind] of ['expression','mix','outfit','prop'].entries()) link(slot,'cue'+(i+1),kind+'/A')
    link(slot,'cue5','mix/B')
    assert.deepEqual(saveExpression(slot,'A',undefined,'Z'),{name:'Z',created:false})
    saveMix(slot,'A',undefined,'Z')
    saveOutfit(slot,'A',undefined,'Z')
    await saveProp(slot,'A',undefined,undefined,'Z',post)
    for (const list of [p.expressions,p.mixes,w.outfits,w.props]) assert.deepEqual(list.map(x=>x.name),['Z','B'])
    assert.deepEqual(w.links,{cue1:'expression/Z',cue2:'mix/Z',cue3:'outfit/Z',cue4:'prop/Z',cue5:'mix/B'})
    assert.equal(p.current,'Z')
    assert.equal(w.outfit,'Z')
    assert.deepEqual(p.playing.map(x=>[x.item.name,x.stop]),[['Z',undefined]])
})

test('a current expression moves to its new values and a playing mix fades out in its old form',()=>{
    const slot=actor(),{performance:p}=slot,cheek=t=>p.apply({3:[.2,0]},t)[3][0]
    saveExpression(slot,'Blush',{...blush,fade:1})
    p.select('Blush',seconds()-5,slot.map)
    assert.equal(cheek(seconds()),.8)
    saveExpression(slot,'Blush',{values:{'3:0':.1}})
    assert.ok(cheek(p.changed)>.79)
    assert.equal(cheek(p.changed+2),.1)

    saveMix(slot,'Wave',{clip:'Wave',loop:true,fade:.4,weight:1})
    p.play('Wave',seconds()-5)
    saveMix(slot,'Wave',{weight:.5})
    const {stop}=p.playing[0]
    assert.ok(p.layers(stop)[0].weight>.99)
    assert.ok(p.layers(stop+.2)[0].weight>.4)
    assert.deepEqual(p.layers(stop+1),[])
})

test('delete ends the use of an entry and names the triggers that lost their action',async()=>{
    const slot=actor(),{performance:p,wardrobe:w}=slot,{post,uploads}=host()
    saveExpression(slot,'Blush',blush)
    saveMix(slot,'Wave',{clip:'Wave',loop:true})
    saveOutfit(slot,'Coat',{visibility:{16:true}})
    await saveProp(slot,'Hat',{},png(),undefined,post)
    await saveProp(slot,'Pin',{},png(),undefined,post)
    p.select('Blush',seconds(),slot.map)
    p.play('Wave',seconds())
    w.outfit='Coat'
    for (const [key,value] of Object.entries({cue1:'mix/Wave',cue2:'stop',cue3:'outfit/Coat',cue4:'reset',
        cue5:'expression/Blush',cue6:'prop/Hat',fistL:'away'})) link(slot,key,value)
    assert.deepEqual(removeItem(slot,'mix','Wave'),{name:'Wave',deleted:true,unlinked:['cue1','cue2']})
    assert.ok(p.playing.every(x=>x.stop!=null))
    assert.deepEqual(removeItem(slot,'outfit','Coat').unlinked,['cue3','cue4'])
    assert.equal(w.outfit,'')
    assert.deepEqual(removeItem(slot,'expression','Blush').unlinked,['cue5'])
    assert.equal(p.current,'neutral')
    assert.deepEqual(await removeProp(slot,'Hat',post),{name:'Hat',deleted:true,unlinked:['cue6']})
    assert.deepEqual(uploads.at(-1),{actor:0,previous:'v2',images:[{slot:1,width:2,height:1}]})
    assert.deepEqual([w.props.map(x=>x.name),[...w.images.keys()],w.version],[['Pin'],[1],'v3'])
    assert.deepEqual(w.links,{fistL:'away'})
})

test('props get a free picture, keep fields left out and move in the drawing order',async()=>{
    const slot=actor(),{wardrobe:w}=slot,{post,uploads}=host()
    const {node,y,size}=wire.calls.studio_library.good[3].item
    slot.model.parts[node]='Head'
    assert.deepEqual(await saveProp(slot,'hat',{node,y,size},png(),undefined,post),{name:'hat',created:true})
    assert.deepEqual(w.props,[{slot:0,name:'hat',active:true,node,x:0,y,size,angle:0,opacity:1,behind:false}])
    await saveProp(slot,'pin',{shown:false,position:0},png(),undefined,post)
    assert.deepEqual(w.props.map(x=>[x.name,x.slot,x.active]),[['pin',1,false],['hat',0,true]])
    const change=saveProp(slot,'pin',{position:7,shown:true,node:null,angle:-12})
    assert.deepEqual(w.props.map(x=>x.name),['hat','pin'],'A change without a picture must not wait')
    await change
    assert.deepEqual([w.props[1].angle,w.props[1].active,w.props[1].size],[-12,true,.22])
    assert.equal(uploads.length,2)
    await saveProp(slot,'hat',{},png(3,3),undefined,post)
    assert.deepEqual(uploads[2],{actor:0,previous:'v2',images:[{slot:0,width:3,height:3},{slot:1,width:2,height:1}]})
    assert.equal(w.props[0].size,size)
})

test('a failed or overlapping upload changes no prop, and moves made during an upload survive it',async()=>{
    const slot=actor(),{wardrobe:w}=slot,{post}=host()
    await saveProp(slot,'hat',{},png(),undefined,post)
    await saveProp(slot,'cap',{},png(),undefined,post)
    const lost=async()=>{throw Error('Connection lost')}
    await refuses(slot,'internal_error',()=>saveProp(slot,'hat',{x:1},png(),undefined,lost),/Connection lost/)
    await refuses(slot,'internal_error',()=>removeProp(slot,'hat',async()=>{throw new DOMException('Slow','TimeoutError')}))
    const stale=async()=>{throw Object.assign(Error('Another desk performs.'),{code:'desk_offline'})}
    await refuses(slot,'desk_offline',()=>saveProp(slot,'pin',{},png(),undefined,stale))
    await refuses(slot,'file_refused',()=>saveProp(slot,'pin',{},new Blob(['GIF89a']),undefined,post))
    await refuses(slot,'file_refused',()=>saveProp(slot,'pin',{},png(2000,1),undefined,post))

    let release
    const upload=saveProp(slot,'hat',{y:.5},png(),undefined,async()=>{
        await new Promise(resolve=>{release=resolve})
        return {json:()=>({version:'late'})}
    })
    while (!release) await new Promise(resolve=>setTimeout(resolve,1))
    assert.equal(slot.loading,true)
    await refuses(slot,'busy',()=>saveProp(slot,'pin',{},png(),undefined,post))
    await refuses(slot,'busy',()=>saveProp(slot,'hat',undefined,undefined,'bow',post))
    await refuses(slot,'busy',()=>removeProp(slot,'hat',post))
    await saveProp(slot,'hat',{x:-.5,position:1})
    release()
    await upload
    assert.deepEqual(w.props.map(x=>[x.name,x.slot,x.x,x.y]),[['cap',1,0,0],['hat',0,-.5,.5]])
    assert.deepEqual([w.version,slot.loading],['late',false])
})

test('every refusal has its code and changes nothing',async()=>{
    const slot=actor(),{performance:p,wardrobe:w}=slot,{post}=host()
    saveExpression(slot,'Blush',blush)
    saveExpression(slot,'Calm',blush)
    saveMix(slot,'Wave',{clip:'Wave',loop:true})
    saveOutfit(slot,'Coat',{visibility:{16:true}})
    await saveProp(slot,'Hat',{},png(),undefined,post)
    p.select('Blush',seconds(),slot.map)
    p.play('Wave',seconds())
    w.outfit='Coat'
    for (const [code,run,text] of [
        ['invalid_argument',()=>saveExpression(slot,'New',{fade:1})],
        ['invalid_argument',()=>saveExpression(slot,'smile',blush)],
        ['invalid_argument',()=>saveExpression(slot,'a/b',blush)],
        ['invalid_argument',()=>saveExpression(slot,'Blush',undefined,'Calm')],
        ['invalid_argument',()=>saveExpression(slot,'Blush',undefined,'away')],
        ['invalid_argument',()=>saveExpression(slot,'Blush',{values:{'3:0':1.5}}),/ParamCheek ranges from 0 to 1/],
        ['invalid_argument',()=>saveExpression(slot,'Blush',{fade:4})],
        ['invalid_argument',()=>saveExpression(slot,'Blush',{values:{}})],
        ['unknown_name',()=>saveExpression(slot,'New',blush,'Newer'),/"New"/],
        ['unknown_name',()=>saveExpression(slot,'Blush',{values:{'3:1':0}})],
        ['unknown_name',()=>saveExpression(slot,'Blush',{values:{['9'.repeat(99)]:0}}),/"9{48}"/],
        ['invalid_argument',()=>saveMix(slot,'New',{loop:true})],
        ['invalid_argument',()=>saveMix(slot,'Wave',{targets:[],nodes:[]})],
        ['invalid_argument',()=>saveMix(slot,'Wave',{weight:NaN})],
        ['unknown_name',()=>saveMix(slot,'Wave',{clip:'toString'})],
        ['unknown_name',()=>saveMix(slot,'Wave',{targets:['5:0']})],
        ['unknown_name',()=>saveMix(slot,'Wave',{nodes:[17]})],
        ['invalid_argument',()=>saveOutfit(slot,'New')],
        ['invalid_argument',()=>saveOutfit(slot,'Original',{visibility:{15:true}})],
        ['invalid_argument',()=>saveOutfit(slot,'Coat',{visibility:{}})],
        ['unknown_name',()=>saveOutfit(slot,'Coat',{visibility:{17:true}})],
        ['invalid_argument',()=>saveProp(slot,'New',{x:0})],
        ['invalid_argument',()=>saveProp(slot,'Hat',{size:0})],
        ['unknown_name',()=>saveProp(slot,'Hat',{node:17},png(),undefined,post)],
        ['unknown_name',()=>removeProp(slot,'New',post)],
        ...['expression','mix','outfit'].map(kind=>['unknown_name',()=>removeItem(slot,kind,'New')]),
        ['invalid_argument',()=>link(slot,'cue17','away')],
        ['unknown_name',()=>link(slot,'cue1','mix/New'),/no layered clip "New"/],
        ['unknown_name',()=>link(slot,'cue1','broadcast')],
    ]) await refuses(slot,code,run,text)

    for (let i=2;i<16;i++) saveExpression(slot,'e'+i,blush)
    for (let i=1;i<16;i++) saveMix(slot,'m'+i,{clip:'Nod'})
    for (let i=1;i<16;i++) saveOutfit(slot,'o'+i,{visibility:{15:true}})
    for (let i=1;i<8;i++) await saveProp(slot,'p'+i,{},png(),undefined,post)
    await refuses(slot,'limit_reached',()=>saveExpression(slot,'New',blush),/16 expressions/)
    await refuses(slot,'limit_reached',()=>saveMix(slot,'New',{clip:'Nod'}))
    await refuses(slot,'limit_reached',()=>saveOutfit(slot,'New',{visibility:{15:true}}))
    await refuses(slot,'limit_reached',()=>saveProp(slot,'New',{},png(),undefined,post),/8 props/)
    saveExpression(slot,'e2',{fade:0},'New')
    assert.equal(p.expressions.length,16)
})

test('links are replaced and removed by trigger, and need something to stop or reset',async()=>{
    const slot=actor(),{links}=slot.wardrobe
    await refuses(slot,'unknown_name',()=>link(slot,'cue1','stop'),/layered clip/)
    await refuses(slot,'unknown_name',()=>link(slot,'cue1','reset'),/outfit/)
    assert.deepEqual(link(slot,'cue1','heart'),{name:'cue1',created:true})
    assert.deepEqual(link(slot,'cue1','expression/smile'),{name:'cue1',created:false})
    assert.deepEqual(slot.wardrobe.links,{cue1:'expression/smile'})
    assert.deepEqual(links,{},'A panel compares links by identity to see a change')
    assert.deepEqual(link(slot,'cue1',null),{name:'cue1',deleted:true,unlinked:[]})
    assert.deepEqual(link(slot,'cue1',null),{name:'cue1',deleted:false,unlinked:[]})
})

test('describe has the shape of the library section, and what is saved survives a profile',async()=>{
    const slot=actor(),{post}=host()
    saveExpression(slot,'Blush',blush)
    saveMix(slot,'Wave',{clip:'Wave'})
    saveOutfit(slot,'Coat',{visibility:{16:true}})
    await saveProp(slot,'Hat',{shown:false},png(),undefined,post)
    link(slot,'cue1','mix/Wave')
    const seen=describe(slot),sample=wire.status.library.actors[0]
    for (const key of ['expressions','mixes','outfits','props','clips','axes'])
        assert.deepEqual(Object.keys(seen[key][0]).sort(),Object.keys(sample[key][0]).sort(),key)
    assert.deepEqual(Object.keys(seen).sort(),Object.keys(sample).sort())
    assert.deepEqual([seen.actor,describe({...slot,index:1}).actor],[1,2])
    assert.deepEqual(seen.props[0],{name:'Hat',node:null,x:0,y:0,size:.22,angle:0,opacity:1,behind:false,
        shown:false,position:0})
    assert.deepEqual(seen.clips[0],{name:'Wave',seconds:1,targets:['1:0','2:0','4:0','5:1'],nodes:[15,16]})
    assert.deepEqual(seen.axes.at(-1),{key:'5:1',name:'Arm Y',min:-1,max:1,default:0,channel:null})
    assert.equal(seen.axes[0].channel,'eyeL')

    const copy=actor(),pictures=JSON.parse(saveProfile(slot))
    pictures.pictures[0].url='data:image/png;base64,'+Buffer.from(await png().arrayBuffer()).toString('base64')
    await loadProfile(copy,new Blob([JSON.stringify(pictures)]),post)
    assert.deepEqual(describe(copy),seen)
})
