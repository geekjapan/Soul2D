// Offline interoperability check. Point NODE_PATH at a directory with the three pinned
// packages below, build soul2d-core, then run node tools/verify-iki.cjs [path-to-core].
'use strict';
const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

function official(name, version) {
    const id = '@ikijs/' + name;
    const manifest = path.resolve(path.dirname(require.resolve(id)), '..', 'package.json');
    const pkg = JSON.parse(fs.readFileSync(manifest, 'utf8'));
    assert.equal(pkg.name, id);
    assert.equal(pkg.version, version, 'expected ' + id + '@' + version);
    return require(id);
}

const {loadIkiModel} = official('format', '0.18.0');
const {generateIkiFromLayerSet} = official('editor', '0.61.0');
const {HairChainMotion, IkiMotion, landParts, PhysicsMotion} = official('engine', '0.17.2');
const core = process.argv[2] || path.resolve(__dirname, '../out/rust/debug/soul2d-core');

function rig() {
    // Synthetic layer rectangles. No sample art, files, browser or network required.
    const boxes = {
        body: [40, 120, 176, 136], face: [48, 30, 160, 140],
        eye_L: [72, 82, 40, 23], eye_R: [144, 82, 40, 23], iris_L: [88, 82, 13, 21], iris_R: [157, 82, 13, 21],
        brow_L: [74, 70, 38, 5], brow_R: [146, 70, 38, 5], mouth: [110, 135, 36, 10],
        hair_front: [40, 12, 176, 60], hair_back: [36, 12, 184, 164],
    };
    const layers = Object.entries(boxes).map(([role, [x,y,w,h]]) => ({
        role, fileName: role + '.png', canvasW: 256, canvasH: 256, bbox: {x,y,w,h}, cropW: w, cropH: h,
        rowHalfWidths: Array(h).fill(w/2), rowRuns: Array.from({length:h}, () => [x,x+w]),
    }));
    const model = generateIkiFromLayerSet(layers, {width:256, height:256});
    return {...model, generator:{tool:'verify-iki.cjs', rigger:'@ikijs/editor@0.61.0'}};
}

function run(requests) {
    const input = requests.map(req => JSON.stringify(req) + '\n').join('');
    const result = spawnSync(core, [], {input, encoding:'utf8', maxBuffer: 32*1024*1024});
    if (result.error) throw result.error;
    assert.equal(result.status, 0, result.stderr);
    const lines = result.stdout.trim().split('\n');
    assert.equal(lines.length, requests.length);
    return lines.map(line => {
        const reply = JSON.parse(line);
        assert.equal(reply.succeeded, true, reply.message);
        return reply.result;
    });
}

function compare(model, open, exported) {
    const [snapshot] = run([open]);
    const ids = new Map(snapshot.model.param.map(p => [p.name,p.uuid]));
    const names = model.parts.map(p => p.id);
    const order = [...model.parts].sort((a,b) => a.order-b.order).map(p => p.id);
    const parts = new Map();
    function visit(node) {
        if (node.type === 'Part') parts.set(node.uuid,node.name);
        node.children.forEach(visit);
    }
    visit(snapshot.model.nodes);
    const cases = [
        {},
        {ParamAngleX:20, ParamAngleY:-10, ParamAngleZ:15, ParamBreath:0.4, ParamEyeLOpen:0.7, ParamMouthOpenY:0.3},
        {ParamAngleX:-12.5, ParamAngleY:18, ParamEyeLOpen:0, ParamEyeROpen:0.15, ParamMouthOpenY:0.8,
            ParamMouthForm:-0.4, ParamBodyAngleZ:7.5, ParamBrowLY:0.8, ParamEyeBallY:0.6},
        ...Array.from({length:6}, (_,i) => Object.fromEntries(model.parameters.map(({id,min,max},j) =>
            [id, min + (max-min)*((j*31+i*7)%23)/22]))),
    ];
    const scenes = run([open, ...cases.map(pose => ({
        op:'scene.geometry',
        values: Object.fromEntries(Object.entries(pose).map(([k,v]) => [ids.get(k),[v,0]])),
    }))]).slice(1);
    let vertices = 0, maxError = 0;
    for (const [i,scene] of scenes.entries()) {
        const reference = landParts(model, cases[i], names);
        const returned = exported && landParts(exported, cases[i], names);
        assert.deepEqual(scene.parts.map(p => parts.get(p.id)), order, 'draw order at pose ' + i);
        for (const part of scene.parts) {
            const name = parts.get(part.id);
            const expected = reference.get(name);
            const actual = returned && returned.get(name);
            if (returned) assert.equal(actual?.length, expected.length, name);
            assert.equal(2*part.vertices.length, expected.length, name);
            for (const [j,[x,y]] of part.vertices.entries()) {
                const delta = Math.max(Math.abs(x-expected[j*2]), Math.abs(-y-expected[j*2+1]),
                    actual ? Math.abs(actual[j*2]-expected[j*2]) : 0,
                    actual ? Math.abs(actual[j*2+1]-expected[j*2+1]) : 0);
                assert.ok(delta <= 0.001, name + ' pose ' + i + ' vertex ' + j + ' error ' + delta);
                maxError = Math.max(maxError, delta);
                vertices++;
            }
        }
    }
    console.log({source:path.basename(open.path), poses:cases.length, vertices, maxError});
}

function comparePlayback(model, open) {
    const [snapshot] = run([open]);
    const ids = new Map(snapshot.model.param.map(p => [p.name, p.uuid]));
    // Isolate each authored clip from idle blinks, gaze, breathing and spring outputs. A loop
    // preview starts at full weight and an isolated one-shot fades against the rest pose.
    const label = id => 'Test_' + id;
    const parameters = model.parameters.map(p => ({...p, id:label(p.id)}));
    const tests = [];
    for (const kind of ['motions', 'loops']) {
        const loop = kind === 'loops';
        for (const [group, variants] of Object.entries(model[kind])) {
            for (const [index, source] of variants.entries()) {
                const name = (loop ? 'Loop / ' : '') + group + (index ? ' [' + (index+1) + ']' : '');
                const clip = snapshot.model.animations[name];
                assert.ok(clip, name);
                const curves = source.curves.map(c => ({...c, parameter:label(c.parameter)}));
                const playback = loop ? {loops:{Idle:[{...source, curves, fadeIn:0}]}}
                    : {motions:{Test:[{...source, curves}]}};
                const values = new Map(parameters.map(p => [p.id, p.default]));
                const engine = new IkiMotion({...model, physics:[], physicsChains:[], expressions:[],
                    loops:{}, motions:{}, ...playback, parameters}, id => values.get(id), (id,v) => values.set(id,v));
                if (!loop) assert.equal(engine.playMotion('Test', 0), true);
                let ms = 0;
                for (let i = 0; i < 19; i++) {
                    const end = source.duration * 1000 * i / 19;
                    while (ms + 10 < end) engine.update(ms += 10);
                    engine.update(ms = end);
                    const request = {op:'animation.seek', name, frame:end/1000/clip.timestep, compact:true};
                    const expected = source.curves.map(c => [ids.get(c.parameter), values.get(label(c.parameter))]);
                    tests.push({request, expected});
                }
            }
        }
    }
    const replies = run([open, ...tests.map(t => t.request)]).slice(1);
    let samples = 0, maxError = 0;
    for (const [i, {request,expected}] of tests.entries()) {
        for (const [id, reference] of expected) {
            const value = replies[i].values[id][0];
            const delta = Math.abs(value - reference);
            assert.ok(delta < 0.0001, JSON.stringify({request,id,value,reference}));
            maxError = Math.max(delta, maxError);
            samples++;
        }
    }
    assert.ok(samples > 0);
    console.log({clips:tests.length/19, samples, maxError});
}

function comparePhysics(model, open) {
    const [snapshot] = run([open]);
    const ids = new Map(snapshot.model.param.map(p => [p.name, p.uuid]));
    const inputs = new Set(model.physics.flatMap(r => (r.inputs || [r.input]).map(p => p.parameter)));
    const values = new Map(model.parameters.map(p => [p.id, p.default]));
    const read = id => values.get(id), write = (id,v) => values.set(id,v);
    const engine = new PhysicsMotion(model.physics, model.parameters, read, write);
    const chains = new HairChainMotion(model.physicsChains, model.parameters, model.deformers, read, write);
    const outputs = [...engine.drivenParameterIds,...chains.drivenParameterIds];
    for (const id of ['ParamAngleZ','ParamBodyAngleZ']) inputs.add(id);
    const requests = [open], tests = [];
    let ms = 0;
    for (const [i,dt] of [0,8,8,1,17,31,0,23,59,121,13,33,7,8,17,55,50,0,20].entries()) {
        for (const [j, p] of model.parameters.filter(p => inputs.has(p.id)).entries()) {
            const x = p.min + (p.max - p.min) * ((i*5+j*13)%17)/16;
            values.set(p.id, x);
            requests.push({op:'value.set',id:ids.get(p.id),value:[x,0]});
        }
        engine.update(ms += dt);
        chains.update(ms);
        tests.push({index:requests.length, values:outputs.map(name => [name,values.get(name)])});
        requests.push({op:'physics.step',dt:dt/1000});
    }
    const replies = run(requests);
    let samples = 0, maxError = 0;
    for (const test of tests) {
        for (const [name, reference] of test.values) {
            const value = replies[test.index].values[ids.get(name)][0];
            const delta = Math.abs(value-reference);
            assert.ok(delta <= 0.00001, JSON.stringify({index:test.index,name,value,reference}));
            maxError = Math.max(delta,maxError);
            samples++;
        }
    }
    assert.ok(samples > 0);
    console.log({springs:model.physics.length, segments:chains.drivenParameterIds.length, samples, maxError});
}

function checkSharedScale(dir) {
    const input = rig();
    const body = input.parts.find(p => p.id === 'body');
    const head = input.deformers.find(d => d.id === 'headDeformer');
    for (const [node,channel] of [[body,'scaleX'], [head,'scaleY']]) {
        (node.bindings ??= []).push({parameter:'ParamBreath',channel,from:-0.12,to:0.23},
            {parameter:'ParamAngleX',channel,from:-0.2,to:0.11});
    }
    const file = path.join(dir, 'scale.iki');
    const project = path.join(dir, 'scale.inx');
    const copy = path.join(dir, 'scale-copy.iki');
    const source = JSON.stringify(input);
    fs.writeFileSync(file, source);
    run([{op:'import.iki', path:file}, {op:'save', path:project}]);
    const reopen = {op:'open', path:project};
    run([reopen, {op:'export.iki', path:copy}]);
    compare(loadIkiModel(source), reopen, loadIkiModel(fs.readFileSync(copy, 'utf8')));
}

function checkKeyPriority(dir) {
    const input = JSON.parse(fs.readFileSync(path.resolve(__dirname, '../rust/tests/fixtures/eye.iki'), 'utf8'));
    input.parameters.push(...['Drive', 'Sway'].map(id => ({id,min:-1,max:1,default:0})));
    input.physics = [{id:'Swing', mass:1, stiffness:60, damping:4,
        input:{parameter:'Drive',weight:1}, output:{parameter:'Sway',scale:1}}];
    input.motions = {Take:[{description:'Recorded swing', duration:1, fadeIn:0, fadeOut:0,
        curves:[{parameter:'Sway', interpolation:'linear', keys:[[0,1],[1,1]]}]}]};
    const source = path.join(dir, 'recorded.iki');
    const rig = path.join(dir, 'rig.iki');
    const keyed = path.join(dir, 'keyed.iki');
    fs.writeFileSync(source, JSON.stringify(input));
    const [, normal, preferred] = run([{op:'import.iki', path:source}, {op:'export.iki', path:rig},
        {op:'export.iki', path:keyed, preferKeys:true}]);
    assert.deepEqual(normal.physicsOverrides, ['Sway']);
    assert.deepEqual(preferred.preferredKeys, ['Sway']);
    for (const [file, expected] of [[rig,0], [keyed,1]]) {
        const model = loadIkiModel(fs.readFileSync(file, 'utf8'));
        const values = new Map(model.parameters.map(p => [p.id, p.default]));
        const engine = new IkiMotion(model, id => values.get(id), (id,v) => values.set(id,v));
        assert.equal(engine.playMotion('Take', 0), true);
        engine.update(0);
        engine.update(20);
        assert.equal(values.get('Sway'), expected);
    }
    console.log('IkiMotion applied the spring by default and the recorded output with preferKeys');
}

function checkChain(dir) {
    const input = rig();
    const outputs = ['Lock', 'Tip'];
    input.parameters.push(...outputs.map(id => ({id,min:-90,max:90,default:0})));
    input.physicsChains = [{
        id:'Braid', anchorDeformer:'headDeformer', gravity:{angle:-20,strength:9.8},
        segments:outputs.map((parameter,i) => ({
            output:{parameter,scale:1-i/3}, mass:1-i/4, stiffness:i*14, damping:2+i, restAngle:i*15,
        })),
    }];
    const source = JSON.stringify(input);
    const model = loadIkiModel(source);
    const file = path.join(dir, 'chain.iki');
    const project = path.join(dir, 'chain.inx');
    const output = path.join(dir, 'braid.iki');
    fs.writeFileSync(file, source);
    run([{op:'import.iki',path:file}, {op:'save',path:project}]);
    const reopen = {op:'open',path:project};
    run([reopen, {op:'export.iki',path:output}]);
    assert.deepEqual(loadIkiModel(fs.readFileSync(output, 'utf8')).physicsChains, model.physicsChains);
    comparePhysics(model, reopen);
}

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'soul2d-iki-'));
try {
    const file = path.join(dir, 'auto.iki');
    const project = path.join(dir, 'edit.inx');
    const source = JSON.stringify(rig());
    const model = loadIkiModel(source);
    fs.writeFileSync(file, source);
    const open = {op:'import.iki', path:file};
    compare(model, open);
    run([open, {op:'save', path:project}]);
    const reopen = {op:'open', path:project};
    compare(model, reopen);
    const output = path.join(dir, 'export.iki');
    run([reopen, {op:'export.iki',path:output}]);
    const exported = loadIkiModel(fs.readFileSync(output, 'utf8'));
    assert.deepEqual(exported.generator, model.generator);
    assert.deepEqual(exported.parts.map(p => p.id).sort(), model.parts.map(p => p.id).sort());
    assert.deepEqual(exported.parameters.map(p => p.id).sort(), model.parameters.map(p => p.id).sort());
    for (const parameter of model.parameters) {
        assert.deepEqual(exported.parameters.find(p => p.id === parameter.id), parameter);
    }
    assert.deepEqual(exported.expressions, model.expressions);
    assert.deepEqual(exported.motions, model.motions);
    assert.deepEqual(exported.loops, model.loops);
    assert.deepEqual(exported.physics, model.physics);
    checkSharedScale(dir);
    checkKeyPriority(dir);
    checkChain(dir);
    comparePlayback(model, reopen);
    compare(model, {op:'import.iki', path:output}, exported);
    if (process.env.SOUL2D_IKI_BROWSER) {
        require('./verify-iki-player.cjs')(process.env.SOUL2D_IKI_BROWSER, dir, JSON.parse(source), run);
    }
    assert.equal(fs.readFileSync(file,'utf8'), source);
} finally {
    fs.rmSync(dir, {recursive:true, force:true});
}
