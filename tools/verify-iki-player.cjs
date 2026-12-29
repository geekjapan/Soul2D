'use strict';
// Called by verify-iki.cjs with its version-checked packages and synthetic rig.
// Play both sides of a local Soul2D round trip in the official WebGL2 player.
const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const {pathToFileURL} = require('node:url');

function masks() {
    // A 2x2 RGBA PNG. Opaque red and green over half-transparent blue and transparent white.
    const png = 'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFUlEQVR4nGP4z8DwHwyBdMP///8ZAEZOCHmzokPeAAAAAElFTkSuQmCC';
    const mesh = {vertices:[-.5,.5, .5,.5, 0,-.5], uvs:[0,0,1,0,.5,1], indices:[0,1,2]};
    const common = {width:80,height:80,color:[1,1,1,1],transform:{x:0,y:0}};
    return {version:1, name:'Masks', canvas:{width:128,height:128},
        textures:[{source:'data:image/png;base64,'+png}],
        parameters:[{id:'Hide',min:0,max:1,default:0}],
        parts:[
            {...common,id:'Cover',order:0,mesh,color:[.2,.6,.3,1]},
            {...common,id:'Inside',order:1,clip:{masks:['Cover']},
                texture:{index:0,uv:{x:0,y:0,width:1,height:1}}},
            {...common,id:'Outside',order:2,transform:{x:-12,y:0},color:[1,.3,.6,.8],
                occlusion:{by:['Cover'],parameter:'Hide',stops:[{value:0,amount:0},{value:1,amount:1}]}},
        ]};
}

async function play(models) {
    const {loadIkiModel} = await import('@ikijs/format');
    const {IkiPlayer} = await import('@ikijs/engine');
    const canvas = document.querySelector('canvas');
    const player = new IkiPlayer(canvas);
    const gl = canvas.getContext('webgl2');
    if (!gl.getContextAttributes().stencil) throw Error('Clipping needs a stencil buffer');
    async function frames(source, poses) {
        const model = loadIkiModel(JSON.stringify(source));
        const load = await player.load(model);
        if (load.superseded || load.failedTextures.length) throw Error(JSON.stringify(load));
        return poses.map(pose => {
            for (const param of model.parameters) player.setParameter(param.id, pose[param.id] ?? param.default);
            player.renderFrame();
            if (canvas.width !== 256 || canvas.height !== 256) throw Error('Unexpected drawing buffer size');
            const pixels = new Uint8Array(canvas.width*canvas.height*4);
            gl.readPixels(0,0,canvas.width,canvas.height,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
            if (gl.getError() || !pixels.some(v => v)) throw Error('Empty or failed draw');
            return pixels;
        });
    }
    const results = [];
    for (const {input, exported, poses} of models) {
        const before = await frames(input, poses);
        const after = await frames(exported, poses);
        if (before.every(frame => frame.every((v,i) => v === before[0][i]))) throw Error('Static rig');
        for (const [index, frame] of before.entries()) {
            let changed = 0, maxDelta = 0, total = 0;
            for (let i=0;i<frame.length;i++) {
                const delta = Math.abs(frame[i]-after[index][i]);
                if (delta) changed++;
                maxDelta = Math.max(maxDelta,delta);
                total += delta;
            }
            results.push({name:input.name,index,changed,maxDelta,total});
        }
    }
    player.destroy();
    return results;
}

function moduleURL(name) {
    const file = path.join(path.dirname(require.resolve('@ikijs/'+name)),'index.mjs');
    return 'data:text/javascript;base64,' + fs.readFileSync(file,'base64');
}

module.exports = function checkPlayer(browser, dir, rig, run) {
    const colorRig = structuredClone(rig);
    colorRig.parts.forEach((part,i) => {part.color = [(i*17%23)/23,(i*31%19)/19,1-i/13,1];});
    const models = [
        {input:colorRig,poses:[{}, {ParamAngleX:22,ParamAngleZ:15,ParamEyeLOpen:.3,ParamEyeBallX:.6},
            {ParamAngleY:-22,ParamAngleX:-30,ParamMouthOpenY:.9,ParamBrowLY:.5}]},
        {input:masks(),poses:[{Hide:0},{Hide:.5},{Hide:1}]},
    ];
    for (const [i,m] of models.entries()) {
        const file = path.join(dir,'player-'+i+'.iki');
        const project = file+'.inx';
        const output = file+'.out.iki';
        fs.writeFileSync(file, JSON.stringify(m.input));
        run([{op:'import.iki',path:file}, {op:'save',path:project}]);
        run([{op:'open',path:project}, {op:'export.iki',path:output}]);
        m.exported = JSON.parse(fs.readFileSync(output,'utf8'));
    }
    const imports = {'@ikijs/format':moduleURL('format'),'@ikijs/engine':moduleURL('engine')};
    const page = path.join(dir,'player.html');
    const payload = JSON.stringify(models).replaceAll('<', '\\u003c');
    // Keep virtual time ticking while createImageBitmap decodes textures off the main thread.
    fs.writeFileSync(page,`<!doctype html><meta charset="utf-8"><canvas style="width:256px;height:256px"></canvas>
        <script type="importmap">${JSON.stringify({imports})}</script>
        <script type="module">
            const wait = setInterval(() => {}, 1);
            (${play.toString()})(${payload}).then(
                results => document.documentElement.textContent = JSON.stringify(results),
                error => document.documentElement.textContent = String(error)
            ).finally(() => clearInterval(wait));
        </script>`);
    const args = ['--headless','--user-data-dir='+path.join(dir,'chrome'),'--disable-background-networking',
        '--disable-sync','--disable-component-update','--disable-extensions','--no-first-run','--no-default-browser-check',
        '--host-resolver-rules=MAP * ~NOTFOUND','--no-proxy-server','--use-gl=angle','--use-angle=swiftshader',
        '--force-device-scale-factor=1','--virtual-time-budget=60000','--dump-dom',pathToFileURL(page).href];
    const proc = spawnSync(browser,args,{encoding:'utf8',timeout:60000,maxBuffer:5*1024*1024});
    if (proc.error) throw proc.error;
    assert.equal(proc.status,0,proc.stderr.slice(-450));
    const data = proc.stdout.match(/<html>([^<]+)<\/html>/)?.[1];
    assert.ok(data?.startsWith('['),data || proc.stderr.slice(-500));
    const results = JSON.parse(data);
    assert.equal(results.length,models.reduce((count,m)=>count+m.poses.length,0));
    for (const result of results) assert.equal(result.changed,0,JSON.stringify(result));
    console.log('IkiPlayer reproduced',results.length,'WebGL2 frames exactly at 256x256');
};
