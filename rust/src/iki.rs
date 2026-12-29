//! Iki v1 interchange. The input is a self-contained JSON file, never a set of paths to resolve.
//! Coordinates in Iki are centred and Y-up. INX is centred and Y-down, with rotations in radians.

use crate::model_import::{self, ImportedModel, Texture};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ELEMENTS: usize = 16_384;
const MAX_VERTICES: usize = 1_000_000;
const MAX_PIXELS: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    version: u32,
    name: String,
    canvas: Canvas,
    parameters: Vec<Parameter>,
    #[serde(default)]
    textures: Vec<Source>,
    parts: Vec<Part>,
    #[serde(default)]
    deformers: Vec<Value>,
    #[serde(default)]
    physics: Vec<Value>,
    #[serde(default)]
    physics_chains: Vec<Value>,
    #[serde(default)]
    expressions: Vec<Value>,
    #[serde(default)]
    motions: Map<String, Value>,
    #[serde(default)]
    loops: Map<String, Value>,
}

#[derive(Deserialize)]
struct Canvas {
    width: f64,
    height: f64,
}

#[derive(Deserialize)]
struct Parameter {
    id: String,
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
    warps: Vec<Value>,
    warp2d: Option<Value>,
    #[serde(default)]
    warps2d: Vec<Value>,
    occlusion: Option<Value>,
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
    #[serde(default = "one")]
    opacity: f64,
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

fn parameters(model: &Model) -> Result<(HashMap<&str, usize>, Vec<Value>), String> {
    let mut indices = HashMap::new();
    let mut params = Vec::new();
    for (i, p) in model.parameters.iter().enumerate() {
        if p.id.is_empty() || indices.insert(p.id.as_str(), i).is_some() || p.min >= p.max {
            return Err(format!("invalid or duplicate Iki parameter {:?}", p.id));
        }
        let id = model.parts.len() + 2 + i;
        params.push(json!({"uuid":id,"name":p.id,"min":[p.min,0],"max":[p.max,1],
            "defaults":[p.default.clamp(p.min, p.max),0],"is_vec2":false,"merge_mode":"Additive",
            "axis_points":[[0,1],[0]],"bindings":[]}));
    }
    Ok((indices, params))
}

fn transform(
    node: &mut Map<String, Value>,
    t: &Transform,
    bindings: &[Binding],
    index: &HashMap<&str, usize>,
    params: &mut [Value],
) -> Result<(), String> {
    let mut scale = [t.scale_x, t.scale_y];
    let mut scaled = [false; 2];
    for b in bindings {
        let i = *index.get(b.parameter.as_str()).ok_or_else(|| format!("unknown Iki parameter {:?}", b.parameter))?;
        let mut values = [b.from, b.to];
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
                // Iki adds to the base scale. INX multiplies, so bind the complete factor at unit scale.
                let axis = usize::from(b.channel == "scaleY");
                if scaled[axis] {
                    return Err(format!("multiple additive Iki {} bindings on {}", b.channel, node["name"]));
                }
                values = values.map(|v| scale[axis] + v);
                scale[axis] = 1.0;
                scaled[axis] = true;
                ["transform.s.x", "transform.s.y"][axis]
            }
            "opacity" => "opacity",
            other => return Err(format!("unknown Iki transform channel {other:?}")),
        };
        params[i]["bindings"].as_array_mut().unwrap().push(json!({
            "node":node["uuid"],"param_name":channel,"interpolate_mode":"Linear",
            "isSet":[[true],[true]],"values":[[values[0]],[values[1]]]
        }));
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
        if parts[i].clip.is_some() || parts[i].mesh.is_none() || !seen.insert(i) {
            return Err(format!("invalid or duplicate Iki mask {mask:?} on {:?}", part.id));
        }
        ids.push(i as u32 + 2);
    }
    Ok(ids)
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
    if model.canvas.width <= 0.0 || model.canvas.height <= 0.0 {
        return Err("Iki canvas dimensions must be positive".into());
    }
    if model.parts.len() + model.parameters.len() + model.textures.len() > MAX_ELEMENTS
        || model.parts.iter().map(|p| p.mesh.as_ref().map_or(4, |m| m.vertices.len() / 2)).sum::<usize>() > MAX_VERTICES
        || model.parts.iter().map(|p| p.mesh.as_ref().map_or(6, |m| m.indices.len())).sum::<usize>() > 6 * MAX_VERTICES
        || model.parts.iter().map(|p| p.bindings.len()).sum::<usize>() > MAX_ELEMENTS
        || model.parts.iter().filter_map(|p| p.clip.as_ref()).map(|c| c.masks.len()).sum::<usize>()
            > crate::render::MAX_PACKET_MASK_REFERENCES
    {
        return Err("Iki model exceeds import limits".into());
    }
    if !model.deformers.is_empty() {
        return Err("Iki deformers are not supported".into());
    }
    let mut index = HashMap::new();
    for (i, p) in model.parts.iter().enumerate() {
        if p.id.is_empty() || index.insert(p.id.as_str(), i).is_some() {
            return Err(format!("empty or duplicate Iki part id {:?}", p.id));
        }
    }
    let (param_index, mut params) = parameters(&model)?;
    let mut root = model_import::node_json(1, "Root", "Node", true, 0.0, [0.0; 3]);
    let mut children = Vec::new();
    for (i, p) in model.parts.iter().enumerate() {
        if p.width <= 0.0 || p.height <= 0.0 || !p.color.iter().all(|v| (0.0..=1.0).contains(v)) {
            return Err(format!("invalid dimensions or color on Iki part {:?}", p.id));
        }
        if p.deformer.is_some()
            || !p.warps.is_empty()
            || p.warp2d.is_some()
            || !p.warps2d.is_empty()
            || p.occlusion.is_some()
        {
            return Err(format!("unsupported Iki deformation or occlusion on {:?}", p.id));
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
        let mut node = model_import::node_json(i as u32 + 2, &p.id, "Part", true, -p.order as f32, [t.x, -t.y, 0.0]);
        transform(&mut node, t, &p.bindings, &param_index, &mut params)?;
        model_import::insert_masks(&mut node, &masks(p, &model.parts, &index)?);
        node.insert("mesh".into(), mesh(p)?);
        node.insert("textures".into(), json!([slot]));
        node.insert("blend_mode".into(), json!("Normal"));
        node.insert("tint".into(), json!(p.color[..3]));
        node.insert("screenTint".into(), json!([0.0, 0.0, 0.0]));
        node.insert("emissionStrength".into(), json!(1.0));
        node.insert("opacity".into(), json!(p.color[3] * t.opacity));
        node.insert("mask_threshold".into(), json!(0.5));
        children.push(Value::Object(node));
    }
    root.insert("children".into(), Value::Array(children));
    let mut omitted = Map::new();
    for (key, count) in [
        ("physics", model.physics.len()),
        ("physicsChains", model.physics_chains.len()),
        ("expressions", model.expressions.len()),
        ("motions", model.motions.len()),
        ("loops", model.loops.len()),
    ] {
        if count != 0 {
            omitted.insert(key.into(), json!(count));
        }
    }
    let mut report = Map::new();
    if !omitted.is_empty() {
        report.insert("notConverted".into(), Value::Object(omitted));
    }
    let textures = textures(&model)?;
    let mut result = json!({
        "meta":{"name":model.name,"version":"1.0-alpha","ikiCanvas":{"width":model.canvas.width,"height":model.canvas.height}},
        "physics":{},"automation":[],"animations":{}
    });
    result["nodes"] = Value::Object(root);
    result["param"] = Value::Array(params);
    crate::validate_model(&result)?;
    Ok(ImportedModel { model: result, textures, report })
}

#[cfg(test)]
mod tests;
