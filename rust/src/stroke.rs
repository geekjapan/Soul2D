//! INX brush strokes are regular Parts with an editable center line and a derived rest mesh.
//! Pose the center line first so width and color interpolation stay independent of the curve's subdivision.
use crate::{document::TextureBlob, model_import, nodes, render, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const MAX_POINTS: usize = 512;
const MAX_KEYS: usize = 64;
const MAX_SAMPLES: usize = 32_768;
pub(crate) const FIELD: &str = "soul2dStroke";
const WHITE: [f64; 3] = [1.0; 3];

fn one() -> f64 {
    1.0
}
fn white() -> [f64; 3] {
    WHITE
}
fn scale() -> [f64; 2] {
    [1.0; 2]
}
fn solid() -> String {
    "Solid".into()
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    position: [f64; 2],
    width: f64,
    #[serde(default = "one")]
    opacity: f64,
    #[serde(default = "white")]
    color: [f64; 3],
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Brush {
    #[serde(default = "solid")]
    name: String,
    #[serde(default = "one")]
    width_scale: f64,
    #[serde(default = "scale")]
    image_scale: [f64; 2],
    #[serde(default)]
    smooth: bool,
    #[serde(default)]
    round_caps: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    value: f64,
    points: Vec<Point>,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
enum Interpolation {
    #[default]
    Linear,
    Smooth,
    Stepped,
    Nearest,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stroke {
    version: u8,
    brush: Brush,
    points: Vec<Point>,
    parameter: Option<u32>,
    #[serde(default)]
    keys: Vec<Key>,
    #[serde(default)]
    interpolation: Interpolation,
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn mix(a: Point, b: Point, t: f64) -> Point {
    Point {
        position: std::array::from_fn(|i| lerp(a.position[i], b.position[i], t)),
        width: lerp(a.width, b.width, t),
        opacity: lerp(a.opacity, b.opacity, t),
        color: std::array::from_fn(|i| lerp(a.color[i], b.color[i], t)),
    }
}

fn length(a: Point, b: Point) -> f64 {
    // Positions are bounded. Avoid platform-specific libm rounding when rebuilding stored meshes.
    let dx = b.position[0] - a.position[0];
    let dy = b.position[1] - a.position[1];
    (dx * dx + dy * dy).sqrt()
}

fn validate_points(points: &[Point]) -> Result<(), String> {
    if !(2..=MAX_POINTS).contains(&points.len()) {
        return Err("a stroke needs 2 to 512 control points".into());
    }
    for point in points {
        if point.position.iter().any(|value| !(-1e6..=1e6).contains(value))
            || !(0.001..=1e5).contains(&point.width)
            || point.color.iter().chain([&point.opacity]).any(|value| !(0.0..=1.0).contains(value))
        {
            return Err("stroke positions, widths or colors are outside the supported range".into());
        }
    }
    if points.windows(2).any(|p| length(p[0], p[1]) < 1e-6) {
        return Err("adjacent stroke control points must be distinct".into());
    }
    Ok(())
}

#[derive(Default)]
struct StrokeAxis {
    default: f64,
    repeat: Option<(u32, f64, f64)>,
}

impl StrokeAxis {
    fn sample(&self, value: f64) -> Result<f64, String> {
        match self.repeat {
            Some((id, low, high)) => crate::wrap_parameter_x(id, value, low, high),
            None => Ok(value),
        }
    }
}

impl Stroke {
    fn parse(value: &Value, model: &Value) -> Result<(Self, StrokeAxis), String> {
        let stroke: Self = serde_json::from_value(value.clone()).map_err(|e| format!("invalid stroke: {e}"))?;
        if stroke.version != 1 {
            return Err("unsupported INX stroke version".into());
        }
        let brush = &stroke.brush;
        if brush.name.trim().is_empty()
            || brush.name.len() > 256
            || !(0.001..=100.0).contains(&brush.width_scale)
            || brush.image_scale.iter().any(|v| !(0.001..=100.0).contains(v))
        {
            return Err("a stroke brush needs a name and positive scales from 0.001 to 100".into());
        }
        validate_points(&stroke.points)?;
        let Some(id) = stroke.parameter else {
            if !stroke.keys.is_empty() {
                return Err("stroke keys require a parameter".into());
            }
            return Ok((stroke, StrokeAxis::default()));
        };
        let param = crate::find_parameter(model, id)
            .filter(|p| p["uuid"] == id && p["is_vec2"] != true)
            .ok_or_else(|| format!("stroke requires one existing scalar parameter {id}"))?;
        let low = param["min"][0].as_f64().unwrap_or(0.0);
        let high = param["max"][0].as_f64().unwrap_or(1.0);
        let default = param["defaults"][0].as_f64().unwrap_or(0.0);
        if stroke.keys.len() > MAX_KEYS || !(low..=high).contains(&default) {
            return Err("invalid stroke parameter range or more than 64 keys".into());
        }
        let mut prior = None;
        for key in &stroke.keys {
            if !(low..=high).contains(&key.value) || key.value == default || prior.is_some_and(|v| v >= key.value) {
                return Err("stroke keys must increase within the range and omit the default pose".into());
            }
            if key.points.len() != stroke.points.len() {
                return Err("all stroke keys must use the same point count".into());
            }
            validate_points(&key.points)?;
            prior = Some(key.value);
        }
        let repeat = (crate::evaluation::parameter_repeats(param) && high > low).then_some((id, low, high));
        Ok((stroke, StrokeAxis { default, repeat }))
    }

    fn pose(&self, default: f64, value: f64) -> Vec<Point> {
        let mut lo = None;
        let mut hi = None;
        let base = std::iter::once((default, &self.points));
        for (v, points) in base.chain(self.keys.iter().map(|k| (k.value, &k.points))) {
            if v <= value && lo.is_none_or(|(prev, _)| v > prev) {
                lo = Some((v, points));
            }
            if v >= value && hi.is_none_or(|(prev, _)| v < prev) {
                hi = Some((v, points));
            }
        }
        let (left, a) = lo.unwrap_or_else(|| hi.unwrap());
        let (right, b) = hi.unwrap_or((left, a));
        if left == right {
            return a.clone();
        }
        let t = (value - left) / (right - left);
        let t = match self.interpolation {
            Interpolation::Linear => t,
            Interpolation::Smooth => t * t * (3.0 - 2.0 * t),
            Interpolation::Stepped => 0.0,
            Interpolation::Nearest => {
                if t < 0.5 {
                    0.0
                } else {
                    1.0
                }
            }
        };
        a.iter().zip(b).map(|(&a, &b)| mix(a, b, t)).collect()
    }
}

/// Catmull-Rom through authored centers. Keep widths and straight RGBA linear along each interval.
fn samples(points: &[Point], smooth: bool) -> Vec<Point> {
    if !smooth {
        return points.to_vec();
    }
    let mut result = Vec::with_capacity(points.len() * 6);
    for i in 0..points.len() - 1 {
        let [a, b, c, d] =
            [points[i.saturating_sub(1)], points[i], points[i + 1], points[(i + 2).min(points.len() - 1)]];
        for j in 0..6 {
            let t = f64::from(j) / 6.0;
            let mut p = mix(b, c, t);
            for axis in 0..2 {
                let [a, b, c, d] = [a, b, c, d].map(|p| p.position[axis]);
                p.position[axis] =
                    b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)));
            }
            result.push(p);
        }
    }
    result.push(points[points.len() - 1]);
    result
}

fn mesh(points: &[Point], brush: &Brush) -> Value {
    let line = samples(points, brush.smooth);
    let mut distance = vec![0.0];
    let mut normals = Vec::new();
    for pair in line.windows(2) {
        let len = length(pair[0], pair[1]);
        distance.push(distance[distance.len() - 1] + len);
        let [a, b] = [pair[0].position, pair[1].position];
        // A pair of centers can meet during interpolation. Keep the topology and a finite tangent.
        let normal = if len < 1e-9 {
            normals.last().copied().unwrap_or([0.0, 1.0])
        } else {
            [(a[1] - b[1]) / len, (b[0] - a[0]) / len]
        };
        normals.push(normal);
    }
    let total = distance[distance.len() - 1].max(1e-9);
    let mut verts = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    let mut colors = Vec::new();
    let mut push = |p: Point, offset: [f64; 2], u: f64, v: f64| {
        let radius = p.width * brush.width_scale * 0.5;
        verts.extend([p.position[0] + offset[0] * radius, p.position[1] + offset[1] * radius]);
        uvs.extend([0.5 + (u - 0.5) / brush.image_scale[0], 0.5 + (v - 0.5) / brush.image_scale[1]]);
        colors.push([p.color[0], p.color[1], p.color[2], p.opacity]);
    };
    let last = line.len() - 1;
    for (i, &p) in line.iter().enumerate() {
        let a = normals[i.saturating_sub(1)];
        let b = normals[i.min(last - 1)];
        let sum = [a[0] + b[0], a[1] + b[1]];
        let denom = sum[0] * b[0] + sum[1] * b[1];
        // Limit the miter to twice the radius for tight bends.
        let factor = denom.max(0.5);
        let n = if denom < 1e-9 { b } else { [sum[0] / factor, sum[1] / factor] };
        let u = distance[i] / total;
        push(p, [-n[0], -n[1]], u, 0.0);
        push(p, n, u, 1.0);
        if i != 0 {
            let j = (i - 1) * 2;
            indices.extend([j, j + 1, j + 2, j + 2, j + 1, j + 3]);
        }
    }
    if brush.round_caps {
        for (cap, i) in [0, last].into_iter().enumerate() {
            let p = line[i];
            let n = normals[i.min(last - 1)];
            let t = if i == 0 { [-n[1], n[0]] } else { [n[1], -n[0]] };
            let u = if i == 0 { 0.0 } else { 1.0 };
            let center = line.len() * 2 + cap * 8;
            push(p, [0.0; 2], u, 0.5);
            let mut from = i * 2;
            for j in 1..=8 {
                let to = if j == 8 {
                    i * 2 + 1
                } else {
                    // Exact same eight cap segments on every host, including the midpoint.
                    use std::f64::consts::FRAC_1_SQRT_2 as D;
                    const A: f64 = 0.3826834323650898;
                    const B: f64 = 0.9238795325112867;
                    const ARC: [(f64, f64); 7] = [(A, B), (D, D), (B, A), (1.0, 0.0), (B, -A), (D, -D), (A, -B)];
                    let (s, c) = ARC[j - 1];
                    push(p, [t[0] * s - n[0] * c, t[1] * s - n[1] * c], u, (1.0 - c) * 0.5);
                    center + j
                };
                indices.extend([center, from, to]);
                from = to;
            }
        }
    }
    json!({"verts":verts, "uvs":uvs, "indices":indices, "origin":[0.0,0.0], "strokeColors":colors})
}

fn pairs(flat: &Value) -> Value {
    Value::Array(
        flat.as_array().into_iter().flat_map(|a| a.chunks_exact(2)).map(|pair| Value::Array(pair.to_vec())).collect(),
    )
}

/// Keep the paired arrays used by the editor in sync with the flat mesh used by the renderer.
fn install_mesh(node: &mut Value, generated: Value) {
    node["vertices"] = pairs(&generated["verts"]);
    node["uvs"] = pairs(&generated["uvs"]);
    node["indices"] = generated["indices"].clone();
    node["mesh"] = generated;
}

fn visit_strokes(node: &Value, visit: &mut impl FnMut(&Value) -> Result<(), String>) -> Result<(), String> {
    if node.get(FIELD).is_some() {
        visit(node)?;
    }
    for child in node["children"].as_array().into_iter().flatten() {
        visit_strokes(child, visit)?;
    }
    Ok(())
}

/// Only an unchanged generated mesh can be stored. This also catches destructive generic mesh edits,
/// parameter deletion and stale texture indices before a candidate leaves the Session.
pub(crate) fn validate(model: &Value, slots: usize) -> Result<(), String> {
    let mut budget = MAX_SAMPLES;
    visit_strokes(&model["nodes"], &mut |node| {
        let (stroke, _) = Stroke::parse(&node[FIELD], model)?;
        let cost = stroke.points.len() * (stroke.keys.len() + if stroke.brush.smooth { 6 } else { 1 });
        budget = budget.checked_sub(cost).ok_or("INX exceeds the stroke point budget")?;
        if node["type"] != "Part" || node["textures"][0].as_u64().is_none_or(|i| i >= slots as u64) {
            return Err("a stroke needs a Part with an embedded albedo texture".into());
        }
        let expected = mesh(&stroke.points, &stroke.brush);
        if node["mesh"] != expected
            || node["vertices"] != pairs(&expected["verts"])
            || node["uvs"] != pairs(&expected["uvs"])
            || node["indices"] != expected["indices"]
        {
            return Err("edit stroke control points instead of changing the generated mesh".into());
        }
        Ok(())
    })
}

pub(crate) fn pose(model: &Value, output: &mut Value, values: &BTreeMap<u32, [f64; 2]>) -> Result<(), String> {
    fn walk(model: &Value, node: &mut Value, values: &BTreeMap<u32, [f64; 2]>) -> Result<(), String> {
        if let Some(raw) = node.get(FIELD) {
            let (stroke, axis) = Stroke::parse(raw, model)?;
            let value = axis.sample(stroke.parameter.and_then(|id| values.get(&id)).map_or(axis.default, |x| x[0]))?;
            if value != axis.default {
                let points = stroke.pose(axis.default, value);
                install_mesh(node, mesh(&points, &stroke.brush));
            }
        }
        if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                walk(model, child, values)?;
            }
        }
        Ok(())
    }
    if let Some(root) = output.get_mut("nodes") {
        walk(model, root, values)?;
    }
    Ok(())
}

/// Fit an ordered band to alpha coverage along the long axis. Keep this operation explicit:
/// the traced texture is a construction input and the brush can use an unrelated image.
fn trace(options: &Value, slots: &[TextureBlob]) -> Result<Vec<Point>, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Trace {
        slot: usize,
        axis: Option<String>,
        samples: Option<usize>,
        threshold: Option<u8>,
    }
    let trace: Trace = serde_json::from_value(options.clone()).map_err(|e| format!("invalid stroke trace: {e}"))?;
    let blob = slots.get(trace.slot).ok_or("trace needs an embedded image slot")?;
    let tex = render::decode_texture(blob, trace.slot)?;
    let (width, height) = (tex.width as usize, tex.height as usize);
    let horizontal = match trace.axis.as_deref() {
        None => width >= height,
        Some("x") => true,
        Some("y") => false,
        _ => return Err("a trace axis must be x or y".into()),
    };
    let (major, minor) = if horizontal { (width, height) } else { (height, width) };
    let count = trace.samples.unwrap_or(32.min(major));
    if !(2..=MAX_POINTS.min(major)).contains(&count) || trace.threshold == Some(0) {
        return Err("trace needs 2 to 512 samples within the texture and a nonzero alpha threshold".into());
    }
    let mut result = Vec::new();
    for bin in 0..count {
        let mut weight = 0.0;
        let (mut pos, mut span) = ([0.0; 2], 0.0);
        let mut covered = 0;
        for i in bin * major / count..(bin + 1) * major / count {
            let mut thickness = 0.0;
            for j in 0..minor {
                let (x, y) = if horizontal { (i, j) } else { (j, i) };
                let alpha = tex.rgba[4 * (x + width * y) + 3];
                if alpha >= trace.threshold.unwrap_or(1) {
                    let a = f64::from(alpha) / 255.0;
                    weight += a;
                    thickness += a;
                    pos[0] += (x as f64 + 0.5) * a;
                    pos[1] += (y as f64 + 0.5) * a;
                }
            }
            if thickness > 0.0 {
                span += thickness;
                covered += 1;
            }
        }
        if weight > 0.0 {
            let position = [pos[0] / weight - width as f64 * 0.5, pos[1] / weight - height as f64 * 0.5];
            result.push(Point { position, width: span / f64::from(covered), opacity: 1.0, color: WHITE });
        }
    }
    if result.len() < 2 {
        return Err("not enough distinct covered bands to trace a stroke".into());
    }
    Ok(result)
}

fn brush_image(
    request: &Value,
    existing: Option<usize>,
    slots: &[TextureBlob],
) -> Result<(usize, Option<TextureBlob>), String> {
    let image = match (request.get("texture"), request.get("imagePath")) {
        (Some(_), Some(_)) => return Err("specify either a texture slot or imagePath".into()),
        (Some(slot), None) if !slot.is_null() => {
            let index = slot.as_u64().filter(|i| *i < slots.len() as u64).ok_or("missing brush texture slot")? as usize;
            render::decode_texture(&slots[index], index)?;
            return Ok((index, None));
        }
        (None, None) if existing.is_some() => return Ok((existing.unwrap(), None)),
        (None, Some(path)) => {
            let path = path.as_str().filter(|s| !s.is_empty()).ok_or("imagePath must be a local image path")?;
            model_import::read_image(std::path::Path::new(path))?
        }
        _ => model_import::image_from_rgba(
            "ink.png".into(),
            "ink".into(),
            image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4])),
        )?,
    };
    let texture = TextureBlob { tag: image.texture.tag, data: image.texture.data };
    if let Some(index) = slots.iter().position(|slot| *slot == texture) {
        return Ok((index, None));
    }
    Ok((slots.len(), Some(texture)))
}

impl Session {
    pub(crate) fn op_stroke_read(&self, request: &Value) -> Result<Value, String> {
        self.require_inx("stroke.read")?;
        let id = Self::request_id(request, "node")?;
        let node = nodes::find_node(&self.document.model, id).ok_or("stroke Part was not found")?;
        let (stroke, axis) = Stroke::parse(&node[FIELD], &self.document.model)?;
        let value = match (request.get("value"), stroke.parameter) {
            (Some(value), _) => value.as_f64().filter(|n| n.is_finite()).ok_or("a stroke sample needs a finite value")?,
            (None, Some(id)) => crate::evaluation::resolve_links(&self.document.model, self.effective_values())?
                .get(&id).map_or(axis.default, |p| p[0]),
            (None, None) => axis.default,
        };
        let x = axis.sample(value)?;
        Ok(json!({"revision":self.revision,"node":id,"stroke":stroke,"texture":node["textures"][0],
            "value":x,"default":axis.default,"sample":stroke.pose(axis.default,x)}))
    }

    pub(crate) fn op_stroke_write(&mut self, request: &Value) -> Result<Value, String> {
        self.require_inx("stroke edits")?;
        if request["expectedRevision"].as_u64() != Some(self.revision) {
            return Err("stroke edit revision conflict".into());
        }
        let create = request["op"] == "stroke.create";
        for key in request.as_object().ok_or("stroke edit must be an object")?.keys() {
            if !matches!(
                key.as_str(),
                "op" | "expectedRevision"
                    | "points"
                    | "trace"
                    | "brush"
                    | "texture"
                    | "imagePath"
                    | "parameter"
                    | "keys"
                    | "interpolation"
            ) && !(create && matches!(key.as_str(), "parent" | "name"))
                && !(!create && key == "node")
            {
                return Err(format!("unknown stroke edit field {key:?}"));
            }
        }
        let model = &self.document.model;
        let (mut candidate, id, mut raw, existing) = if create {
            let parent = if request.get("parent").is_some() {
                Self::request_id(request, "parent")?
            } else {
                Self::request_id(&model["nodes"], "uuid")?
            };
            let name = crate::required_string(request, "name")?;
            let (mut result, created) = nodes::create_nodes(model, &[parent], "Node", None, Some(name), None)?;
            let id = Self::request_id(&created[0], "uuid")?;
            let node = nodes::find_node_mut(&mut result, id).ok_or("could not create stroke Part")?;
            node["type"] = json!("Part");
            node["opacity"] = json!(1.0);
            node["tint"] = json!(WHITE);
            node["screenTint"] = json!([0.0, 0.0, 0.0]);
            node["blend_mode"] = json!("Normal");
            node["mask_threshold"] = json!(0.5);
            (result, id, json!({"version":1,"brush":{}}), None)
        } else {
            let id = Self::request_id(request, "node")?;
            let node = nodes::find_node(model, id).ok_or("stroke Part was not found")?;
            let raw = node.get(FIELD).ok_or("selected Part has no brush stroke")?;
            (model.clone(), id, raw.clone(), node["textures"][0].as_u64().map(|v| v as usize))
        };
        let textures = self.document.textures();
        if let Some(options) = request.get("trace") {
            if request.get("points").is_some() {
                return Err("choose manual points or trace".into());
            }
            raw["points"] = json!(trace(options, textures)?);
        }
        for key in ["points", "parameter", "keys", "interpolation"] {
            if let Some(v) = request.get(key) {
                raw[key] = v.clone();
            }
        }
        if let Some(value) = request.get("brush") {
            let brush = value.as_object().ok_or("brush must be an object")?;
            for (field, v) in brush {
                raw["brush"][field] = v.clone();
            }
        }
        let (stroke, _) = Stroke::parse(&raw, model)?;
        let (slot, additional) = brush_image(request, existing, textures)?;
        let node = nodes::find_node_mut(&mut candidate, id).ok_or("missing stroke Part")?;
        let generated = mesh(&stroke.points, &stroke.brush);
        if !create && node["mesh"]["indices"] != generated["indices"] {
            check_topology_change(model, id)?;
        }
        if create {
            node["textures"] = json!([slot]);
        } else {
            node["textures"][0] = json!(slot);
        }
        install_mesh(node, generated);
        node[FIELD] = json!(stroke);
        let changed = candidate != *model;
        if let Some(texture) = additional {
            let mut all = textures.to_vec();
            all.push(texture);
            let sections = self.document.sections_with_textures(all)?;
            self.commit_with_sections(candidate, sections)?;
        } else {
            self.commit_model(candidate)?;
        }
        Ok(json!({"revision":self.revision, "node":id, "texture":slot, "changed":changed}))
    }
}

fn check_topology_change(model: &Value, id: u32) -> Result<(), String> {
    let node = nodes::find_node(model, id).ok_or("missing stroke Part")?;
    if crate::mesh_edit::has_welds(model, id)
        || crate::mesh_edit::has_depth_payload(node)
        || crate::deformers::has_deform_binding(model, id)
        || model["animations"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
            .flat_map(|clip| clip["forms"].as_array().into_iter().flatten())
            .any(|form| form["node"] == id)
    {
        return Err("cannot change stroke topology while its vertices have welds, depth, bindings or form keys".into());
    }
    crate::bindings::reject_vertex_weight_resize(model, id, usize::MAX)
}

/// Read only the validated INX mesh extension. Other Parts keep the original shading path.
pub(crate) fn colors(node: &Value, indices: [usize; 3]) -> Option<[[f32; 4]; 3]> {
    node.get(FIELD)?;
    let colors = &node["mesh"]["strokeColors"];
    Some(indices.map(|index| std::array::from_fn(|i| colors[index][i].as_f64().unwrap_or(1.0) as f32)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Value {
        let base = json!([{"position":[-7,0],"width":1.5},{"position":[7,0],"width":2.25}]);
        let moved = json!([{"position":[7,0],"width":2.5},{"position":[-7,0],"width":3.5}]);
        let mut model = json!({
            "param":[{"uuid":7,"min":[-1.0],"max":[1.0],"defaults":[0.0]}],
            "nodes":{"children":[{"type":"Part","textures":[0],"soul2dStroke":{
                "version":1,"parameter":7,"brush":{"roundCaps":true,"smooth":true},
                "points":base,"keys":[{"value":1,"points":moved}]
            }}]}
        });
        let (s, _) = Stroke::parse(&model["nodes"]["children"][0][FIELD], &model).unwrap();
        install_mesh(&mut model["nodes"]["children"][0], mesh(&s.points, &s.brush));
        model
    }

    #[test]
    fn stored_mesh_and_references_are_checked_before_editing() {
        let original = model();
        let encoded = serde_json::to_vec(&original).unwrap();
        let decoded = serde_json::from_slice(&encoded).unwrap();
        validate(&decoded, 1).unwrap();
        assert!(validate(&decoded, 0).is_err());
        for pointer in [
            "/param/0/uuid",
            "/nodes/children/0/soul2dStroke/version",
            "/nodes/children/0/mesh/verts/1",
            "/nodes/children/0/mesh/strokeColors/2/3",
            "/nodes/children/0/vertices/1/1",
            "/nodes/children/0/indices/2",
            "/nodes/children/0/soul2dStroke/keys/0/value",
        ] {
            let mut invalid = original.clone();
            *invalid.pointer_mut(pointer).unwrap() = json!(90);
            assert!(validate(&invalid, 1).is_err(), "{pointer}");
        }
    }

    #[test]
    fn a_reused_tree_holds_nothing_of_the_last_pose() {
        use crate::evaluation::{evaluate_nodes, evaluate_nodes_again};
        let mut model = model();
        model["nodes"]["uuid"] = json!(1);
        model["nodes"]["children"][0]["uuid"] = json!(2);
        model["nodes"]["transform"] = json!({});
        model["nodes"]["children"][0]["transform"] = json!({});
        let binding = |name: &str, low: f64, high: f64| {
            json!({"node":2, "param_name":name, "interpolate_mode":"Linear", "values":[[low],[high]], "isSet":[[true],[true]]})
        };
        model["param"] = json!([{"uuid":7, "is_vec2":false, "min":[-1.0,0.0], "max":[1.0,1.0], "defaults":[0.0,0.0],
            "axis_points":[[0.0,1.0],[0.0]],
            "bindings":[binding("opacity", 0.5, 1.0), binding("transform.t.x", 0.0, 8.0)]}]);
        let at = |value: f64| BTreeMap::from([(7, [value, 0.0])]);
        let [rest, moved] = [0.0, 1.0].map(|value| evaluate_nodes(&model, &at(value)).unwrap());
        for field in ["mesh", "vertices", "opacity", "transform"] {
            assert_ne!(rest["nodes"]["children"][0][field], moved["nodes"]["children"][0][field], "{field}");
        }
        let mut worn = moved.clone();
        worn["nodes"]["children"][0]["enabled"] = json!(false);
        assert_eq!(evaluate_nodes_again(&model, &at(0.0), worn).unwrap(), rest);
        assert_eq!(evaluate_nodes_again(&model, &at(1.0), rest).unwrap(), moved);
    }

    #[test]
    fn crossing_control_points_keep_valid_mesh_topology_at_the_intersection() {
        let source = model();
        let mut posed = source.clone();
        pose(&source, &mut posed, &BTreeMap::from([(7, [0.5, 0.0])])).unwrap();
        let rest = &source["nodes"]["children"][0]["mesh"];
        let frame = &posed["nodes"]["children"][0]["mesh"];
        assert_eq!(rest["indices"], frame["indices"]);
        assert_ne!(rest["verts"], frame["verts"]);
        for array in ["verts", "uvs"] {
            assert_eq!(frame[array].as_array().unwrap().len(), rest[array].as_array().unwrap().len());
            assert!(frame[array].as_array().unwrap().iter().all(|v| v.as_f64().is_some_and(f64::is_finite)));
        }
        validate(&source, 1).unwrap();
    }
}
