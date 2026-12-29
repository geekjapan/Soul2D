// The editor pipes one JSON line followed by full-canvas straight RGBA planes.
import { readFileSync } from "node:fs";
import { createLayerSetMeasurer } from "./packages/editor/src/layer-measure";
import { parseLayerRoles, roleOfPart } from "./packages/editor/src/auto-rig/roles";
import { generateIkiFromLayerSet } from "./packages/editor/src/auto-rig/generate";
import { columnMesh } from "./packages/editor/src/auto-rig/layout";
import { landParts } from "./packages/engine/src/land";
import { evaluateTransform } from "./packages/engine/src/deform";
import { ParameterStore } from "./packages/engine/src/parameter-store";

// A portrait has no separate face plate. Measure a head in the same canvas
// coordinates as the features, without counting shoulders or background as jaw.
function portraitFrame(features, rgba, width, height) {
    const centre = role => {
        const {x, y, w, h} = features.get(role).bbox;
        return [x + w / 2, y + h / 2];
    };
    const [lx, ly] = centre("eye_L"), [rx, ry] = centre("eye_R");
    const [mx, my] = centre("mouth");
    const x = (lx + rx) / 2, y = (ly + ry) / 2, gap = lx - rx;
    if (gap < 4 || Math.abs(ly - ry) > gap * .25 || Math.abs(mx - x) > gap * .3 ||
        my - y < gap * .35 || my - y > gap)
        throw Error("Cannot locate both eyes and mouth on one upright face. Try named layers.");
    const chin = my + .4 * gap;
    // Only the meter reads this copy. Rust retains the full inpainted texture.
    rgba.fill(0);
    for (let j = Math.max(0, Math.ceil(y - gap * 1.55)); j < Math.min(height, chin); j++) {
        const half = 1.08 * gap * Math.sqrt(1 - ((j - y) / (j < y ? 1.55 * gap : chin - y)) ** 2);
        const l = Math.max(0, Math.round(x - half)), r = Math.min(width, Math.round(x + half));
        rgba.fill(255, (j * width + l) * 4, (j * width + r) * 4);
    }
    return {x, y, gap, chin};
}

// Extend Iki's head movement onto a continuous sheet. Grid spacing follows
// the eyes even on a full-length picture. The outer rows anchor the torso.
function portraitMesh({x, y, gap, chin}, width, height, rest) {
    const ticks = (center, size) => [0, ...Array.from({length: 33}, (_, i) => center + (i - 16) * gap / 8)
        .filter(t => t > 0 && t < size), size];
    const xs = ticks(x, width), ys = ticks(y, height);
    const {indices} = columnMesh({x0: 0, x1: width}, {xs, ys});
    const verts = [], uvs = [], weights = [];
    const plate = rest.get("face");
    for (const py of ys) for (const px of xs) {
        const vx = px - width / 2, vy = py - height / 2;
        verts.push(vx, vy);
        uvs.push(px / width, py / height);
        const u = (px - x) / gap, v = (py - y) / gap;
        const edge = Math.min(px, width - px, py, height - py);
        const fade = Math.max(0, Math.min(1, (chin + .35 * gap - py) / (.55 * gap),
            2 - Math.abs(u), 2 + v, edge / gap));
        const near = [];
        for (let i = 0; i < plate.length; i += 2) {
            const d = (plate[i] - vx) ** 2 + (plate[i+1] + vy) ** 2;
            if (near.length === 4 && d >= near[3].d) continue;
            near.push({i, d});
            near.sort((a,b) => a.d - b.d);
            if (near.length > 4) near.pop();
        }
        const sum = near.reduce((s,p) => s + 1 / (1 + p.d), 0);
        const samples = near.map(({i,d}) => [i, 1 / ((1 + d) * sum)]);
        // The painted brow rides its eye, and the nose follows the midline.
        const brow = Math.exp(-(((Math.abs(u) - .5) / .36) ** 2 + ((v + .35) / .21) ** 2));
        const nose = Math.exp(-((u / .27) ** 2 + ((v - .34) / .18) ** 2));
        weights.push({samples, fade, feature: v < 0 ? (u < 0 ? "eye_R" : "eye_L") : "mouth",
            pull: v < 0 ? brow : nose});
    }
    return {
        mesh: {verts, uvs, indices, origin: [0, 0]},
        move(positions, name) {
            const posed = positions.get("face");
            const shift = {};
            for (const id of ["eye_L", "eye_R", "mouth"]) {
                const vs = positions.get(id), base = rest.get(id);
                let dx = 0, dy = 0;
                for (let i = 0; i < vs.length; i += 2) {
                    dx += vs[i] - base[i];
                    dy += base[i+1] - vs[i+1];
                }
                shift[id] = [dx * 2 / vs.length, dy * 2 / vs.length];
            }
            return weights.map(({samples, fade, feature, pull}) => {
                let dx = 0, dy = 0;
                for (const [i,w] of samples) {
                    dx += w * (posed[i] - plate[i]);
                    dy += w * (plate[i+1] - posed[i+1]);
                }
                if (name === "ParamAngleX" || name === "ParamAngleY") {
                    dx += pull * (shift[feature][0] - dx);
                    dy += pull * (shift[feature][1] - dy);
                }
                return [dx * fade, dy * fade];
            });
        },
    };
}

function rig(bytes) {
    const start = bytes.indexOf(10) + 1;
    const {width, height, names, portrait} = JSON.parse(bytes.toString("utf8", 0, start));
    const canvas = {width, height};
    const stride = width * height * 4;
    if (bytes.length !== start + stride * names.length) throw Error("Invalid Iki input length");
    const meter = createLayerSetMeasurer(canvas);
    const roles = parseLayerRoles(names);
    const features = new Map();
    let frame;
    for (const [i, layer] of roles.entries()) {
        const offset = start + stride * i;
        const rgba = bytes.subarray(offset, offset + stride);
        if (portrait && layer.role === "face") frame = portraitFrame(features, rgba, width, height);
        const measured = meter.add({...layer, rgba});
        if (!measured) throw Error("Empty layer: " + layer.fileName);
        features.set(layer.role, measured);
    }
    const {layers, turnOptions} = meter.finish();
    const model = generateIkiFromLayerSet(layers, canvas, turnOptions);
    // image_folder_model gives later children a lower zsort, so they draw on top.
    const order = model.parts.slice().sort((a, b) => a.order - b.order);
    const ids = order.map(p => p.id);
    const rest = landParts(model, {}, ids);
    const sheet = frame && portraitMesh(frame, width, height, rest);
    const axes = ["ParamEyeLOpen", "ParamEyeROpen", "ParamMouthOpenY", "ParamAngleX", "ParamAngleY", "ParamAngleZ"];
    const defaults = new ParameterStore(model.parameters);
    const parts = order.map(p => {
        const source = roles.findIndex(l => l.role === roleOfPart(p.id));
        const {x, y, w, h} = layers[source].bbox;
        if (!p.mesh) throw Error("Unsupported Iki mesh: " + p.id);
        const {uvs, indices} = p.mesh;
        const masks = (p.clip?.masks ?? []).map(id => ({source: ids.indexOf(id) + 2, mode: "Mask"}));
        const verts = Array.from(rest.get(p.id), (v, i) => i % 2 ? -v : v);
        // INX multiplies the node opacity by each animated factor.
        const fixed = p.bindings?.filter(b => !axes.includes(b.parameter));
        const opacity = evaluateTransform(p.transform, fixed, defaults).opacity;
        if (sheet && p.id === "face")
            return {name: p.id, source, opacity, crop: [0, 0, width, height], mesh: sheet.mesh, masks};
        return {name: p.id, source, opacity, crop: [x, y, w, h], mesh: {verts, uvs, indices, origin: [0, 0]}, masks};
    });

    // Sample each axis with the other axes at their declared defaults.
    const param = [];
    for (const name of axes) {
        const axis = model.parameters.find(p => p.id === name);
        if (!axis) throw Error("Missing Iki parameter: " + name);
        const points = [0, 0.25, 0.5, 0.75, 1];
        const poses = points.map(t => {
            const value = axis.min + (axis.max - axis.min) * t;
            const store = new ParameterStore(model.parameters);
            store.set(name, value);
            return {store, positions: landParts(model, {[name]: value}, ids)};
        });
        const bindings = [];
        for (const [i, p] of order.entries()) {
            const bind = (param_name, values) => bindings.push({
                node: i + 2, param_name, interpolate_mode: "Linear",
                isSet: points.map(() => [true]), values: values.map(v => [v]),
            });
            const base = rest.get(p.id);
            const deltas = poses.map(({positions}) => {
                const vs = positions.get(p.id);
                if (sheet && p.id === "face") return sheet.move(positions, name);
                const delta = [];
                for (let j = 0; j < vs.length; j += 2) {
                    let dy = base[j + 1] - vs[j + 1];
                    if (frame && p.id === "mouth" && name === "ParamMouthOpenY")
                        dy = Math.min(dy, Math.max(0, frame.chin - .17 * frame.gap - (height/2 - base[j+1])));
                    delta.push([vs[j] - base[j], dy]);
                }
                return delta;
            });
            if (deltas.some(key => key.some(([x,y]) => x || y))) bind("deform", deltas);
            const animated = p.bindings?.filter(b => b.channel === "opacity" && b.parameter === name);
            if (animated?.length)
                bind("opacity", poses.map(({store}) => evaluateTransform(undefined, animated, store).opacity));
            // A single-image eye has no closed-lid artwork. A collapsed mesh can still rasterize isolated dots.
            else if (portrait && ((p.id === "eye_L" && name === "ParamEyeLOpen") ||
                                  (p.id === "eye_R" && name === "ParamEyeROpen")))
                bind("opacity", points.map(t => t === 0 ? 0 : 1));
        }
        if (!bindings.length) throw Error("No movement for " + name);
        param.push({uuid: 100 + param.length, name, defaults: [axis.default, 0], min: [axis.min, 0],
            max: [axis.max, 1], is_vec2: false, merge_mode: "Additive", axis_points: [points, [0]], bindings});
    }
    return {parts, param};
}

try {
    if (Number(process.versions.node.split(".")[0]) < 26 || !process.permission || process.permission.has("net"))
        throw Error("Iki requires Node 26+ with --permission and no network access");
    process.stdout.write(JSON.stringify(rig(readFileSync(0))));
} catch (error) {
    console.error(error.message);
    process.exitCode = 1;
}
