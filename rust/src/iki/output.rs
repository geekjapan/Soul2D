//! Rebuild a self-contained Iki model from the edited document, including the current texture slots.
//! No source file, project path, undo state or unused texture is needed by the result.

use crate::{deformers, document::TextureBlob, evaluation, finite_number, gltf_export, gltf_rig, render, Session};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

/// The file and the conversion report. Producing them does not save or modify the project.
pub struct Export {
    pub bytes: Vec<u8>,
    pub report: Value,
}

#[derive(Default)]
struct Output {
    parts: Vec<Value>,
    groups: Vec<Value>,
    textures: Vec<Value>,
    slots: HashMap<(usize, bool), (usize, [f64; 2])>,
    texture_bytes: usize,
    pixels: u64,
    ids: HashMap<u32, String>,
    names: HashSet<String>,
    targets: HashMap<u32, Target>,
    controls: HashMap<(u32, usize), String>,
    scale_modes: HashMap<(u32, usize), bool>,
    omitted: Map<String, Value>,
}

#[derive(Clone, Copy)]
enum Target {
    Part(usize),
    Group(usize),
}

fn id(node: &Value) -> Result<u32, String> {
    node["uuid"].as_u64().and_then(crate::valid_id).ok_or_else(|| "missing Iki export target UUID".into())
}

fn number(value: &Value, fallback: f64) -> Result<f64, String> {
    if value.is_null() {
        Ok(fallback)
    } else {
        finite_number(value, "Iki export value")
    }
}

fn component(value: &Value, index: usize, fallback: f64) -> Result<f64, String> {
    number(&value[index], fallback)
}

fn children(node: &Value) -> &[Value] {
    node["children"].as_array().map_or(&[], Vec::as_slice)
}

fn label(node: &Value, used: &mut HashSet<String>) -> Result<String, String> {
    let base = node["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Node");
    if used.insert(base.to_owned()) {
        return Ok(base.to_owned());
    }
    let mut unique = format!("{base} #{}", id(node)?);
    while !used.insert(unique.clone()) {
        unique.push('_');
    }
    Ok(unique)
}

impl Output {
    // Imported projects have an extra structural root. Omit it only while it has no effect.
    fn unwrap_root(&mut self) {
        let Some(root) = self.groups.first() else { return };
        if root["kind"] != "matrix"
            || root.get("bindings").is_some()
            || root["pivot"]["x"] != 0.0
            || root["pivot"]["y"] != 0.0
            || root["transform"]["rotation"] != 0.0
            || root["transform"]["scaleX"] != 1.0
            || root["transform"]["scaleY"] != 1.0
        {
            return;
        }
        let root = self.groups.remove(0);
        for item in self.parts.iter_mut().chain(&mut self.groups) {
            let key = if item.get("mesh").is_some() { "deformer" } else { "parent" };
            if item[key] == root["id"] {
                item.as_object_mut().unwrap().remove(key);
            }
        }
    }

    fn index(&mut self, node: &Value) -> Result<(), String> {
        // Give authored children priority over the removable INX root, also for older projects.
        for child in children(node) {
            self.index(child)?;
        }
        self.ids.insert(id(node)?, label(node, &mut self.names)?);
        Ok(())
    }

    fn texture(&mut self, node: &Value, textures: &[TextureBlob]) -> Result<(usize, [f64; 2]), String> {
        let slot = node["textures"][0]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("Iki requires a Part albedo texture")?;
        // INX samples transparent black beyond the texture. Iki clamps to the edge, so include
        // one transparent texel around native textures and shift the mesh UVs into the interior.
        let pad = node["ikiPart"] != true;
        if let Some(&at) = self.slots.get(&(slot, pad)) {
            return Ok(at);
        }
        let blob = textures.get(slot).ok_or("missing Iki albedo texture")?;
        let mut texture = render::decode_stored_texture(blob, slot)?;
        let border = u32::from(pad);
        let w = texture.width + 2 * border;
        let h = texture.height + 2 * border;
        self.pixels += u64::from(w) * u64::from(h);
        if self.pixels > super::MAX_PIXELS {
            return Err("Iki textures exceed the total pixel limit".into());
        }
        // The importer truncates straight * alpha / 255. Round up here so repeated edits
        // and exports keep even the least significant premultiplied color channel.
        for p in texture.rgba.chunks_exact_mut(4).filter(|p| p[3] != 255 && p[3] != 0) {
            let alpha = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = (u32::from(*c) * 255).div_ceil(alpha).min(255) as u8;
            }
        }
        let mut image = image::RgbaImage::from_raw(texture.width, texture.height, texture.rgba)
            .ok_or("invalid Iki albedo texture")?;
        if pad {
            let mut padded = image::RgbaImage::new(w, h);
            image::imageops::replace(&mut padded, &image, 1, 1);
            image = padded;
        }
        let mut encoded = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut encoded, image::ImageFormat::Png)
            .map_err(|e| format!("could not encode Iki texture: {e}"))?;
        let png = encoded.into_inner();
        self.texture_bytes += png.len().div_ceil(3) * 4;
        if self.texture_bytes > super::MAX_BYTES {
            return Err("Iki texture data exceeds 64 MiB".into());
        }
        let at = self.textures.len();
        self.textures.push(json!({"source":format!("data:image/png;base64,{}",STANDARD.encode(png))}));
        let tile = (at, [w, h].map(|n| f64::from(border) / f64::from(n)));
        self.slots.insert((slot, pad), tile);
        Ok(tile)
    }

    fn part(
        &mut self,
        node: &Value,
        textures: &[TextureBlob],
        mut out: Value,
        order: f64,
        enabled: bool,
    ) -> Result<(), String> {
        if !children(node).is_empty()
            || node["blend_mode"].as_str().is_some_and(|mode| mode != "Normal")
            || evaluation::rgb(node, "screenTint")? != [0.0; 3]
        {
            return Err(format!("Iki needs a leaf Part with Normal blending and no screen tint: {}", node["name"]));
        }
        let mesh = deformers::parse_part_mesh(node)?;
        let origin = mesh.origin;
        let [width, height] =
            [0, 1].map(|i| mesh.vertices.iter().map(|p| 2.0 * (p[i] - origin[i]).abs()).fold(1.0, f64::max));
        let vertices: Vec<_> =
            mesh.vertices.iter().flat_map(|p| [(p[0] - origin[0]) / width, (origin[1] - p[1]) / height]).collect();
        let (slot, inset) = self.texture(node, textures)?;
        let uvs: Vec<_> =
            mesh.uvs.into_iter().flat_map(|uv| [0, 1].map(|i| inset[i] + uv[i] * (1.0 - 2.0 * inset[i]))).collect();
        let [red, green, blue] = evaluation::rgb(node, "tint")?;
        let alpha = if enabled { number(&node["opacity"], 1.0)? } else { 0.0 };
        out["color"] = json!([red, green, blue, alpha]);
        out["order"] = json!(-order);
        out["width"] = json!(width);
        out["height"] = json!(height);
        out["texture"] = json!({"index":slot,"uv":{"x":0,"y":0,"width":1,"height":1}});
        out["mesh"] = json!({"vertices":vertices,"uvs":uvs,"indices":mesh.indices});
        let mut masks = Vec::new();
        let occlusion = node.get("ikiOcclusion");
        for mask in node["masks"].as_array().into_iter().flatten() {
            if mask["mode"] != if occlusion.is_some() { "DodgeMask" } else { "Mask" } {
                return Err(format!("unsupported Iki mask mode on {}", node["name"]));
            }
            let src = mask["source"].as_u64().and_then(crate::valid_id).ok_or("invalid mask source")?;
            masks.push(self.ids.get(&src).ok_or("missing Iki mask source")?);
        }
        if let Some(rule) = occlusion {
            out["occlusion"] = json!({"by":masks,"parameter":rule["parameter"],"stops":rule["stops"]});
        } else if !masks.is_empty() {
            out["clip"] = json!({"masks":masks});
        }
        self.targets.insert(id(node)?, Target::Part(self.parts.len()));
        self.parts.push(out);
        Ok(())
    }

    fn walk(
        &mut self,
        node: &Value,
        textures: &[TextureBlob],
        parent: Option<&str>,
        origin: [f64; 2],
        inherited_order: f64,
        visible: bool,
    ) -> Result<(), String> {
        let key = id(node)?;
        let name = self.ids[&key].clone();
        let kind = node["type"].as_str().unwrap_or("Node");
        let t = &node["transform"];
        let pos = [origin[0] + component(&t["trans"], 0, 0.0)?, origin[1] - component(&t["trans"], 1, 0.0)?];
        let sx = component(&t["scale"], 0, 1.0)?;
        let sy = component(&t["scale"], 1, 1.0)?;
        let angle = -component(&t["rot"], 2, 0.0)?.to_degrees();
        let order = inherited_order + number(&node["zsort"], 0.0)?;
        let enabled = visible && node["enabled"] != false;
        let mut out = json!({"id":name});
        if let Some(parent) = parent {
            out[if kind == "Part" { "deformer" } else { "parent" }] = json!(parent);
        }
        if kind == "Camera" && children(node).is_empty() {
            let n = self.omitted.get("cameras").and_then(Value::as_u64).unwrap_or(0);
            self.omitted.insert("cameras".into(), json!(n + 1));
            return Ok(());
        }
        if node["pinToMesh"] == true
            || (node["lockToRoot"] == true && parent.is_some())
            || component(&t["rot"], 0, 0.0)? != 0.0
            || component(&t["rot"], 1, 0.0)? != 0.0
            || component(&t["trans"], 2, 0.0)? != 0.0
        {
            return Err(format!("Iki cannot preserve the 3D or pinned transform of {name:?}"));
        }
        let transform = |pivot: [f64; 2]| {
            json!({"x":pos[0]-pivot[0],"y":pos[1]-pivot[1],
            "rotation":angle,"scaleX":sx,"scaleY":sy})
        };
        let base = match kind {
            "Part" => {
                out["transform"] = transform([0.0; 2]);
                return self.part(node, textures, out, order, enabled);
            }
            "Node" => {
                let pivot = if let Some(rigid) = node.get("ikiRigidPivot") {
                    [origin[0] + finite_number(&rigid[0], "pivot x")?, origin[1] - finite_number(&rigid[1], "pivot y")?]
                } else {
                    pos
                };
                out["kind"] = json!("matrix");
                out["pivot"] = json!({"x":pivot[0],"y":pivot[1]});
                out["transform"] = transform(pivot);
                pivot
            }
            "GridDeformer"
                if node["ikiGrid"] == true
                    && node["dynamic"] == true
                    && pos == origin
                    && angle == 0.0
                    && sx == 1.0
                    && sy == 1.0 =>
            {
                let x = node["grid_axis_x"].as_array().ok_or("missing Iki grid X axis")?;
                let y = node["grid_axis_y"].as_array().ok_or("missing Iki grid Y axis")?;
                if !(2..=256).contains(&x.len()) || !(2..=256).contains(&y.len()) {
                    return Err("invalid Iki grid dimensions".into());
                }
                let mut points = Vec::new();
                for row in y {
                    for col in x {
                        points.extend([
                            origin[0] + finite_number(col, "grid x")?,
                            origin[1] - finite_number(row, "grid y")?,
                        ]);
                    }
                }
                out["kind"] = json!("warp");
                out["grid"] = json!({"cols":x.len()-1,"rows":y.len()-1,"points":points});
                origin
            }
            _ => return Err(format!("Iki cannot preserve {kind} {name:?}")),
        };
        self.targets.insert(key, Target::Group(self.groups.len()));
        self.groups.push(out);
        for child in children(node) {
            self.walk(child, textures, Some(&name), base, order, enabled)?;
        }
        Ok(())
    }
}

fn canvas(model: &Value, textures: &[TextureBlob]) -> Result<Value, String> {
    if let Some(canvas) = model["meta"].get("ikiCanvas") {
        return Ok(json!({"width":finite_number(&canvas["width"],"canvas width")?,
            "height":finite_number(&canvas["height"],"canvas height")?}));
    }
    let mut size = [1_f64; 2];
    for draw in gltf_export::draws(model, textures, &Default::default())? {
        for vertex in draw["vertices"].as_array().into_iter().flatten() {
            for axis in 0..2 {
                size[axis] = size[axis].max(2.0 * finite_number(&vertex[axis], "vertex")?.abs());
            }
        }
    }
    Ok(json!({"width":size[0].ceil(),"height":size[1].ceil()}))
}

// Iki applies physics after authored curves. Keep the rig by default and make any
// overlap visible. Only an explicit request can remove a driver from the exported copy.
fn motion_priority(
    root: &mut Value,
    report: &mut Value,
    omitted: &mut Map<String, Value>,
    prefer_keys: bool,
) -> Result<(), String> {
    if root.get("physics").is_none() && root.get("physicsChains").is_none() {
        return Ok(());
    }
    let keyed: HashSet<_> = ["motions", "loops"]
        .iter()
        .flat_map(|field| root[*field].as_object().into_iter().flat_map(Map::values))
        .flat_map(|clips| clips.as_array().into_iter().flatten())
        .flat_map(|clip| clip["curves"].as_array().into_iter().flatten())
        .filter_map(|curve| curve["parameter"].as_str().map(str::to_owned))
        .collect();
    let mut overlap = BTreeSet::new();
    for field in ["physics", "physicsChains"] {
        let Some(rigs) = root.get_mut(field).and_then(Value::as_array_mut) else { continue };
        let count = rigs.len();
        for rig in std::mem::take(rigs) {
            let outputs = rig["segments"].as_array().map_or_else(|| std::slice::from_ref(&rig), Vec::as_slice);
            let mut hits = 0;
            for output in outputs {
                let id = output["output"]["parameter"].as_str().ok_or("missing Iki physics output")?;
                if keyed.contains(id) {
                    overlap.insert(id.to_owned());
                    hits += 1;
                }
            }
            if !prefer_keys || hits == 0 {
                rigs.push(rig);
            } else if hits != outputs.len() {
                return Err(format!("cannot remove Iki chain {} with unkeyed outputs", rig["id"]));
            }
        }
        if rigs.len() != count {
            omitted.insert(field.into(), json!(count - rigs.len()));
            report[field] = json!(rigs.len());
        }
    }
    if !overlap.is_empty() {
        if prefer_keys {
            report["preferredKeys"] = json!(overlap);
        } else {
            report["physicsOverrides"] = json!(overlap);
            report["warnings"] = json!(["Iki physics overrides keyed motion outputs. See physicsOverrides."]);
        }
    }
    Ok(())
}

impl Session {
    /// Encode an editable puppet as Iki v1. Refuse an unsupported rig before opening an output file.
    pub fn export_iki(&self) -> Result<Export, String> {
        self.export_iki_model(false)
    }

    pub(crate) fn export_iki_model(&self, prefer_keys: bool) -> Result<Export, String> {
        if !self.document.is_inx() {
            return Err("Iki export needs an INP/INX document".into());
        }
        let staged = self.staged_flush()?;
        let model = staged.as_ref().map_or(&self.document.model, |flush| &flush.model);
        render::packet_scene_limits(&model["nodes"])?;
        let textures = self.document.textures();
        let mut out = Output::default();
        let entries = self.document.extension_entries()?;
        if entries
            .iter()
            .any(|(key, _)| key == gltf_rig::VRM_META_KEY.as_bytes() || key == gltf_rig::GLTF_ASSET_KEY.as_bytes())
            || ["copyright", "licenseURL"].iter().any(|key| model["meta"][*key].as_str().is_some_and(|s| !s.is_empty()))
        {
            return Err("Iki cannot carry the project's rights metadata".into());
        }
        if !entries.is_empty() {
            out.omitted.insert("extensions".into(), json!(entries.len()));
        }
        out.index(&model["nodes"])?;
        out.walk(&model["nodes"], textures, None, [0.0; 2], 0.0, true)?;
        if out.parts.is_empty() {
            return Err("Iki export needs at least one Part".into());
        }
        let parameters = out.parameters(&model["param"])?;
        for part in &mut out.parts {
            if let Some(rule) = part.get_mut("occlusion") {
                let id = rule["parameter"].as_u64().and_then(crate::valid_id).ok_or("invalid occlusion parameter")?;
                rule["parameter"] = json!(out.controls.get(&(id, 0)).ok_or("missing occlusion parameter")?);
            }
        }
        out.unwrap_root();
        let name = model["meta"]["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Soul2D");
        let mut root = json!({"version":1,"name":name,"canvas":canvas(model,textures)?});
        if let Some(generator) = model["meta"].get("ikiGenerator") {
            // Edits retain the original generator. Only forward the three public Iki labels.
            root["generator"] = super::Generator::deserialize(generator)
                .map_err(|e| format!("invalid Iki generator: {e}"))?
                .labels()?;
        }
        let mut report = json!({"parts":out.parts.len(),"textures":out.textures.len(),
            "deformers":out.groups.len(),"parameters":parameters.len()});
        super::physics::export(model, &out.controls, &out.ids, &mut root, &mut report)?;
        // Linked audio is project-local. Keep the parameter motion without opening or embedding audio.
        let audio: usize = model["animations"]
            .as_object()
            .into_iter()
            .flat_map(|clips| clips.values())
            .filter_map(|clip| clip["audio"].as_array())
            .map(Vec::len)
            .sum();
        if audio > 0 {
            out.omitted.insert("audioTracks".into(), json!(audio));
        }
        let skipped = super::animation::export(&model["animations"], &out.controls, &mut root, &mut report)?;
        if skipped > 0 {
            out.omitted.insert("animations".into(), json!(skipped));
        }
        motion_priority(&mut root, &mut report, &mut out.omitted, prefer_keys)?;
        if !out.omitted.is_empty() {
            report["notConverted"] = Value::Object(out.omitted);
        }
        root["parts"] = Value::Array(out.parts);
        root["textures"] = Value::Array(out.textures);
        root["deformers"] = Value::Array(out.groups);
        root["parameters"] = Value::Array(parameters);
        let bytes = serde_json::to_vec(&root).map_err(|e| e.to_string())?;
        drop(root);
        // This also checks references and the texture, key and part budgets of the reader.
        super::import_iki(&bytes)?;
        Ok(Export { bytes, report })
    }
}

mod parameters;
