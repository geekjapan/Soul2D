//! Iki v1 interchange. The input is a self-contained JSON file, never a set of paths to resolve.
//! Coordinates in Iki are centred and Y-up. INX is centred and Y-down, with rotations in radians.

use crate::model_import::{self, ImportedModel, Texture};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

mod animation;
mod controls;
pub(crate) mod grid;
mod hierarchy;
pub(crate) mod occlusion;
mod output;
pub(crate) mod physics;
pub(crate) use animation::sample_motion;
use controls::{Controls, Joint, Warp};
pub use output::Export;

pub const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ELEMENTS: usize = 16_384;
const MAX_VERTICES: usize = 1_000_000;
const MAX_PIXELS: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    version: u32,
    name: String,
    #[serde(default, deserialize_with = "present")]
    generator: Option<Generator>,
    canvas: Canvas,
    parameters: Vec<Parameter>,
    #[serde(default)]
    textures: Vec<Source>,
    parts: Vec<Part>,
    #[serde(default)]
    deformers: Vec<hierarchy::Deformer>,
    #[serde(default)]
    physics: Vec<physics::Spring<String>>,
    #[serde(default)]
    physics_chains: Vec<physics::Chain<String>>,
    #[serde(default)]
    expressions: Vec<animation::Expression>,
    #[serde(default)]
    motions: animation::Groups,
    #[serde(default)]
    loops: animation::Groups,
}

// An omitted generator or label is valid, but an explicit null is not an Iki label.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize, Serialize)]
struct Generator {
    tool: String,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    rigger: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    plugin: Option<String>,
}

impl Generator {
    fn labels(&self) -> Result<Value, String> {
        for s in [Some(&self.tool), self.rigger.as_ref(), self.plugin.as_ref()].into_iter().flatten() {
            // The reference format measures label length in UTF-16 code units.
            if s.encode_utf16().count() > 128
                || s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').is_empty()
                || s.chars().any(|c| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            {
                return Err("invalid Iki generator label".into());
            }
        }
        Ok(json!(self))
    }
}

#[derive(Deserialize)]
struct Canvas {
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
struct Parameter {
    id: String,
    name: Option<String>,
    min: f64,
    max: f64,
    default: f64,
}

#[derive(Deserialize)]
struct Source {
    source: String,
}

#[derive(Deserialize)]
struct Part {
    id: String,
    width: f64,
    height: f64,
    order: f64,
    color: [f64; 4],
    transform: Transform,
    texture: Option<Region>,
    mesh: Option<Mesh>,
    clip: Option<Clip>,
    #[serde(default)]
    bindings: Vec<Binding>,
    deformer: Option<String>,
    #[serde(default)]
    warps: Vec<Warp>,
    warp2d: Option<Joint>,
    #[serde(default)]
    warps2d: Vec<Joint>,
    occlusion: Option<occlusion::Occlusion>,
}

#[derive(Deserialize)]
struct Clip {
    masks: Vec<String>,
}

#[derive(Deserialize)]
struct Region {
    index: usize,
    uv: Rect,
}

#[derive(Deserialize)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
struct Mesh {
    vertices: Vec<f64>,
    uvs: Vec<f64>,
    indices: Vec<u32>,
}

fn one() -> f64 {
    1.0
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Transform {
    x: f64,
    y: f64,
    #[serde(default)]
    rotation: f64,
    #[serde(default = "one")]
    scale_x: f64,
    #[serde(default = "one")]
    scale_y: f64,
    opacity: Option<f64>,
}

#[derive(Deserialize)]
struct Binding {
    parameter: String,
    channel: String,
    from: f64,
    to: f64,
}

fn textures(model: &Model) -> Result<Vec<Texture>, String> {
    let mut textures = Vec::new();
    let mut pixels = 0;
    for (i, source) in model.textures.iter().enumerate() {
        let name = format!("Iki texture {i}");
        let (header, data) = source.source.split_once(',').ok_or_else(|| format!("{name} needs a data URI"))?;
        let png = match header {
            "data:image/png;base64" => true,
            "data:image/jpeg;base64" => false,
            _ => return Err(format!("{name} needs an embedded base64 PNG or JPEG")),
        };
        let bytes = STANDARD.decode(data).map_err(|e| format!("{name}: {e}"))?;
        let rgba = if png {
            model_import::decode_complete_png(&name, &bytes)?
        } else {
            model_import::decode_rgba(&name, None, &bytes)?
        };
        pixels += u64::from(rgba.width()) * u64::from(rgba.height());
        if pixels > MAX_PIXELS {
            return Err("Iki textures exceed the total pixel limit".into());
        }
        textures.push(model_import::image_from_rgba(name, i.to_string(), rgba)?.texture);
    }
    if model.parts.iter().any(|p| p.texture.is_none()) {
        let white = image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]));
        textures.push(model_import::image_from_rgba("white".into(), "white".into(), white)?.texture);
    }
    Ok(textures)
}

fn mesh(part: &Part) -> Result<Value, String> {
    let (w, h) = (part.width, part.height);
    if let Some(mesh) = &part.mesh {
        let count = mesh.vertices.len() / 2;
        if !(3..=crate::mesh_edit::MAX_VERTICES).contains(&count)
            || mesh.vertices.len() != 2 * count
            || mesh.uvs.len() != 2 * count
            || !mesh.uvs.iter().all(|v| (0.0..=1.0).contains(v))
            || mesh.indices.is_empty()
            || mesh.indices.len() % 3 != 0
            || mesh.indices.iter().any(|&i| i as usize >= count)
        {
            return Err(format!("invalid mesh for Iki part {:?}", part.id));
        }
        // The engine samples the mesh's absolute atlas UVs, independent of the texture rectangle.
        let verts: Vec<_> = mesh.vertices.chunks_exact(2).flat_map(|v| [v[0] * w, -v[1] * h]).collect();
        return Ok(json!({"verts":verts, "uvs":mesh.uvs, "indices":mesh.indices, "origin":[0,0]}));
    }
    let (u, v, right, bottom) = match &part.texture {
        Some(Region { uv, .. }) => (uv.x, uv.y, uv.x + uv.width, uv.y + uv.height),
        None => (0.0, 0.0, 1.0, 1.0),
    };
    let (x, y) = (w / 2.0, h / 2.0);
    Ok(json!({
        "verts":[-x,y, x,y, -x,-y, x,-y], "uvs":[u,bottom, right,bottom, u,v, right,v],
        "indices":[0,1,2, 2,1,3], "origin":[0,0]
    }))
}

fn transform(
    node: &mut Map<String, Value>,
    t: &Transform,
    bindings: &[Binding],
    controls: &mut Controls<'_>,
) -> Result<(), String> {
    let mut scale = [t.scale_x, t.scale_y];
    let shared = ["scaleX", "scaleY"].map(|name| bindings.iter().filter(|b| b.channel == name).nth(1).is_some());
    for b in bindings {
        let mut values = [b.from, b.to];
        let mut add_scale = false;
        let channel = match b.channel.as_str() {
            "translateX" => "transform.t.x",
            "translateY" => {
                values = values.map(|v| -v);
                "transform.t.y"
            }
            "rotate" => {
                values = values.map(|v| -v.to_radians());
                "transform.r.z"
            }
            "scaleX" | "scaleY" => {
                let axis = usize::from(b.channel == "scaleY");
                if shared[axis] {
                    // INX edits use 1 as the neutral scale key. Sum the deviations from 1
                    // to preserve independent Iki contributions, including when the base is zero.
                    values = values.map(|v| 1.0 + v);
                    add_scale = true;
                } else {
                    // A single driver fits an ordinary multiplicative binding at unit scale.
                    values = values.map(|v| scale[axis] + v);
                    scale[axis] = 1.0;
                }
                ["transform.s.x", "transform.s.y"][axis]
            }
            "opacity" => "opacity",
            other => return Err(format!("unknown Iki transform channel {other:?}")),
        };
        let binding = controls.linear(&b.parameter, node["uuid"].as_u64().unwrap() as usize, channel, values)?;
        if add_scale {
            binding["ikiAddScale"] = json!(true);
        }
    }
    node["transform"]["rot"][2] = json!(-t.rotation.to_radians());
    node["transform"]["scale"] = json!(scale);
    Ok(())
}

fn masks(part: &Part, parts: &[Part], index: &HashMap<&str, usize>) -> Result<Vec<u32>, String> {
    let Some(clip) = &part.clip else { return Ok(vec![]) };
    if clip.masks.is_empty() {
        return Err(format!("empty Iki clip on {:?}", part.id));
    }
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for mask in &clip.masks {
        let i = *index.get(mask.as_str()).ok_or_else(|| format!("unknown Iki mask {mask:?}"))?;
        if parts[i].clip.is_some() || parts[i].occlusion.is_some() || parts[i].mesh.is_none() || !seen.insert(i) {
            return Err(format!("invalid or duplicate Iki mask {mask:?} on {:?}", part.id));
        }
        ids.push(i as u32 + 2);
    }
    Ok(ids)
}

// Converted nodes and binding grids have no nullable fields. serde_json turns an
// overflow in coordinate arithmetic into null, and the renderer needs finite f32s.
fn representable(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.as_f64().is_some_and(|n| (n as f32).is_finite()),
        Value::Array(items) => items.iter().all(representable),
        Value::Object(fields) => fields.values().all(representable),
        Value::Null => false,
        _ => true,
    }
}

/// Convert an embedded Iki v1 model into editable INX nodes, parameter bindings and premultiplied textures.
pub fn import_iki(bytes: &[u8]) -> Result<ImportedModel, String> {
    if bytes.len() > MAX_BYTES {
        return Err("Iki model exceeds 64 MiB".into());
    }
    let model: Model = serde_json::from_slice(bytes).map_err(|e| format!("invalid Iki model: {e}"))?;
    if model.version != 1 {
        return Err(format!("unsupported Iki version {}, expected 1", model.version));
    }
    if model.name.is_empty() {
        return Err("Iki model name must not be empty".into());
    }
    if [model.canvas.width, model.canvas.height].into_iter().any(|v| v <= 0.0 || !(v as f32).is_finite()) {
        return Err("Iki canvas dimensions must be positive and fit the renderer".into());
    }
    if model.parts.len() + model.deformers.len() + model.parameters.len() + model.textures.len() > MAX_ELEMENTS
        || model.parts.iter().map(|p| p.mesh.as_ref().map_or(4, |m| m.vertices.len() / 2)).sum::<usize>() > MAX_VERTICES
        || model.parts.iter().map(|p| p.mesh.as_ref().map_or(6, |m| m.indices.len())).sum::<usize>() > 6 * MAX_VERTICES
        || model.parts.iter().map(|p| p.bindings.len()).sum::<usize>() > MAX_ELEMENTS
        || model.deformers.iter().map(|d| d.bindings.len()).sum::<usize>() > MAX_ELEMENTS
        || model.parts.iter().filter_map(|p| p.clip.as_ref()).map(|c| c.masks.len()).sum::<usize>()
            + model.parts.iter().filter_map(|p| p.occlusion.as_ref()).map(|o| o.by.len()).sum::<usize>()
            > crate::render::MAX_PACKET_MASK_REFERENCES
    {
        return Err("Iki model exceeds import limits".into());
    }
    let mut index = HashMap::new();
    for (i, p) in model.parts.iter().enumerate() {
        if p.id.is_empty() || index.insert(p.id.as_str(), i).is_some() {
            return Err(format!("empty or duplicate Iki part id {:?}", p.id));
        }
    }
    let warps = model.parts.iter().flat_map(|p| &p.warps).chain(model.deformers.iter().flat_map(|d| &d.warps));
    let mut controls = Controls::new(&model, warps)?;
    let mut tree = hierarchy::Hierarchy::new(&model, &index, &mut controls)?;
    let mut report = Map::new();
    let mut physics = json!({});
    let outputs = physics::import(&model, &controls, &tree, &mut physics, &mut report)?;
    // Iki sorts globally and stably. Grouping parts by deformer would otherwise change equal-order ties.
    let mut order: Vec<_> = (0..model.parts.len()).collect();
    order.sort_by(|&i, &j| model.parts[i].order.partial_cmp(&model.parts[j].order).unwrap());
    let mut ranks = vec![0.0; order.len()];
    for (rank, i) in order.into_iter().enumerate() {
        ranks[i] = -((rank + 1) as f32);
    }
    for (i, p) in model.parts.iter().enumerate() {
        if p.width <= 0.0 || p.height <= 0.0 || !p.color.iter().all(|v| (0.0..=1.0).contains(v)) {
            return Err(format!("invalid dimensions or color on Iki part {:?}", p.id));
        }
        let slot = match &p.texture {
            None => model.textures.len(),
            Some(r) if r.index < model.textures.len() => {
                let uv = &r.uv;
                if ![uv.x, uv.y, uv.width, uv.height].iter().all(|v| (0.0..=1.0).contains(v))
                    || uv.x + uv.width > 1.0 + 1e-9
                    || uv.y + uv.height > 1.0 + 1e-9
                {
                    return Err(format!("invalid Iki atlas region on {:?}", p.id));
                }
                r.index
            }
            _ => return Err(format!("unknown texture on Iki part {:?}", p.id)),
        };
        let t = &p.transform;
        let (parent, base) = tree.parent(p)?;
        let mut node =
            model_import::node_json(i as u32 + 2, &p.id, "Part", true, ranks[i], [t.x - base[0], base[1] - t.y, 0.0]);
        transform(&mut node, t, &p.bindings, &mut controls)?;
        model_import::insert_masks(&mut node, &masks(p, &model.parts, &index)?);
        node.insert("ikiPart".into(), json!(true));
        if let Some(rule) = &p.occlusion {
            rule.import(&mut node, p, &model, &index, &controls, &outputs)?;
        }
        node.insert("mesh".into(), mesh(p)?);
        if !p.warps.is_empty() || p.warp2d.is_some() || !p.warps2d.is_empty() {
            let components = p.mesh.as_ref().ok_or("Iki warps require a mesh")?.vertices.len();
            for w in &p.warps {
                controls.warp(i + 2, w, components, [p.width, p.height])?;
            }
            for w in p.warp2d.iter().chain(&p.warps2d) {
                controls.joint(i + 2, w, components, [p.width, p.height])?;
            }
        }
        node.insert("textures".into(), json!([slot]));
        node.insert("blend_mode".into(), json!("Normal"));
        node.insert("tint".into(), json!(p.color[..3]));
        node.insert("screenTint".into(), json!([0.0, 0.0, 0.0]));
        node.insert("emissionStrength".into(), json!(1.0));
        node.insert("opacity".into(), json!(p.color[3] * t.opacity.unwrap_or(1.0)));
        node.insert("mask_threshold".into(), json!(0.5));
        tree.push(parent, Value::Object(node));
    }
    let textures = textures(&model)?;
    let mut result = json!({
        "meta":{"name":model.name,"version":"1.0-alpha","ikiCanvas":{"width":model.canvas.width,"height":model.canvas.height}},
        "physics":physics,"automation":[],"animations":{}
    });
    if model.parts.iter().any(|p| p.occlusion.is_some()) {
        result["meta"]["ikiOcclusion"] = json!(true);
    }
    if let Some(generator) = &model.generator {
        result["meta"]["ikiGenerator"] = generator.labels()?;
    }
    result["nodes"] = tree.finish();
    result["animations"] = animation::import(&model, &controls, &mut report)?;
    result["param"] = Value::Array(controls.params);
    if !representable(&result["nodes"]) || !representable(&result["param"]) {
        return Err("Iki geometry or parameter data exceeds the renderer's numeric range".into());
    }
    crate::validate_model(&result)?;
    Ok(ImportedModel { model: result, textures, report })
}

#[cfg(test)]
mod tests;
