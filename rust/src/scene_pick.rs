//! Which Parts lie at a point of the canvas. The editor's viewport and `scene_pick` pick with it.

use crate::{nodes, render, valid_id, Session};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

type V2 = [f64; 2];

/// One drawn Part in world space: evaluated vertices and triangles from `scene.geometry`.
#[derive(Clone, Debug, PartialEq)]
pub struct PartGeom {
    pub id: u32,
    pub verts: Vec<V2>,
    pub tris: Vec<[usize; 3]>,
    /// The node or one above it is locked: a click in the viewport does not pick this Part.
    pub locked: bool,
}

impl PartGeom {
    pub fn bounds(&self) -> Option<[f64; 4]> {
        union_bounds(self.verts.iter().map(|v| [v[0], v[1], v[0], v[1]]))
    }

    fn area(&self) -> f64 {
        self.bounds().map_or(0.0, |b| (b[2] - b[0]) * (b[3] - b[1]))
    }
}

pub fn union_bounds(boxes: impl Iterator<Item = [f64; 4]>) -> Option<[f64; 4]> {
    boxes.reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}

/// Parts of a `scene.geometry` result in painter order (first drawn first). The session already lists a
/// composite's Parts at the composite's place, so there is nothing to walk.
pub fn parse_geometry(result: &Value) -> Result<Vec<PartGeom>, String> {
    result["parts"].as_array().ok_or("scene.geometry has no parts")?.iter().map(parse_part).collect()
}

fn parse_part(part: &Value) -> Result<PartGeom, String> {
    let id = part["id"].as_u64().and_then(|id| u32::try_from(id).ok()).ok_or("part id must be a u32")?;
    let verts = part["vertices"]
        .as_array()
        .ok_or("part vertices must be an array")?
        .iter()
        .map(|v| Some([v[0].as_f64()?, v[1].as_f64()?]))
        .collect::<Option<Vec<V2>>>()
        .ok_or("part vertex must be two numbers")?;
    let indices = part["indices"]
        .as_array()
        .ok_or("part indices must be an array")?
        .iter()
        .map(|i| i.as_u64().map(|i| i as usize).filter(|i| *i < verts.len()))
        .collect::<Option<Vec<usize>>>()
        .ok_or("part index is out of range")?;
    let tris = indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    Ok(PartGeom { id, verts, tris, locked: part["locked"] == true })
}

/// Topmost Part that is not locked and whose evaluated mesh covers `point`: a click goes through a locked Part
/// to the one below it.
pub fn hit_test(parts: &[PartGeom], point: V2) -> Option<u32> {
    parts.iter().rev().find(|part| !part.locked && covers(part, point)).map(|part| part.id)
}

pub fn covers(part: &PartGeom, point: V2) -> bool {
    part.tris.iter().any(|t| {
        crate::geometry::point_in_triangle(point, [part.verts[t[0]], part.verts[t[1]], part.verts[t[2]]])
            .unwrap_or(false)
    })
}

/// The right-click list of `ModelViewport.menuOpening`: every unselected, unlocked Part whose bounds contain the
/// point, front to back (ascending z-sort) or smallest first.
pub fn parts_under(parts: &[PartGeom], point: V2, selected: Option<u32>, by_size: bool) -> Vec<u32> {
    let mut found: Vec<&PartGeom> = parts
        .iter()
        .rev()
        .filter(|part| Some(part.id) != selected && !part.locked)
        .filter(|part| {
            part.bounds().is_some_and(|b| point[0] >= b[0] && point[0] <= b[2] && point[1] >= b[1] && point[1] <= b[3])
        })
        .collect();
    if by_size {
        found.sort_by(|a, b| a.area().total_cmp(&b.area()));
    }
    found.into_iter().map(|part| part.id).collect()
}

/// The document as it is drawn at the current parameter values, or at `values`: its evaluated nodes and the result of
/// `scene.geometry`.
fn drawn(session: &mut Session, values: Option<&Value>) -> Result<(Value, Value), String> {
    let request = values.map_or(json!({}), |values| json!({"values": values}));
    let native = session.document.is_native() || session.document.is_animation();
    let evaluated = if native { session.native_render_scene(&request)?.0 } else { session.evaluate_scene(&request)?.0 };
    Ok((evaluated, session.op_scene_geometry(&request)?))
}

/// `scene_pick {point, limit?, respectLocks?, alphaThreshold?}` to `{items: [{uuid, name, type, zsort, alpha}]}`, front first.
pub(crate) fn pick(session: &mut Session, request: &Value) -> Result<Value, String> {
    let point = crate::required_pair(request, "point")?;
    let limit = match request.get("limit") {
        None => 10,
        Some(limit) => limit.as_u64().filter(|limit| *limit > 0).ok_or("limit must be a positive integer")? as usize,
    };
    let respect_locks =
        request.get("respectLocks").map_or(Ok(true), |lock| lock.as_bool().ok_or("respectLocks must be a boolean"))?;
    let threshold = request.get("alphaThreshold").map_or(Ok(0.0), |alpha| crate::finite_number(alpha, "alphaThreshold"))?;
    let (evaluated, geometry) = drawn(session, None)?;
    let blobs = if session.document.is_native() || session.document.is_animation() {
        session.active_native_scene()?.textures()
    } else {
        session.document.textures()
    };
    let mut decoded: BTreeMap<usize, render::CpuTexture> = BTreeMap::new();
    let mut items = Vec::new();
    for (at, part) in parse_geometry(&geometry)?.iter().enumerate().rev() {
        if items.len() == limit {
            break;
        }
        if (respect_locks && part.locked) || !covers(part, point) {
            continue;
        }
        let node = nodes::find_node(&evaluated, part.id).ok_or_else(|| format!("node {} was not found", part.id))?;
        let slot = render::texture_slot(&node["textures"][0], u64::from(part.id), 0)?;
        let drawn = &geometry["parts"][at];
        let mut alpha = drawn["opacity"].as_f64().unwrap_or(1.0);
        if let Some(slot) = slot {
            if let std::collections::btree_map::Entry::Vacant(entry) = decoded.entry(slot) {
                let blob = blobs.get(slot).ok_or_else(|| format!("texture slot {slot} is missing"))?;
                entry.insert(render::decode_texture(blob, slot)?);
            }
            alpha *= texture_alpha(part, node, &decoded[&slot], point);
        }
        if alpha >= threshold {
            items.push(json!({
                "uuid": part.id, "name": node["name"], "type": node["type"], "zsort": drawn["zsort"], "alpha": alpha,
            }));
        }
    }
    Ok(json!({"items": items}))
}

/// Alpha of the texel that `part` shows at `point`, the largest where its triangles overlap.
fn texture_alpha(part: &PartGeom, node: &Value, texture: &render::CpuTexture, point: V2) -> f64 {
    let uvs = &node["mesh"]["uvs"];
    let mut alpha = 0u8;
    for t in &part.tris {
        let [a, b, c] = t.map(|i| part.verts[i]);
        if !crate::geometry::point_in_triangle(point, [a, b, c]).unwrap_or(false) {
            continue;
        }
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let v = ((point[0] - a[0]) * (c[1] - a[1]) - (point[1] - a[1]) * (c[0] - a[0])) / area;
        let w = ((b[0] - a[0]) * (point[1] - a[1]) - (b[1] - a[1]) * (point[0] - a[0])) / area;
        let uv = [0, 1].map(|side| {
            let at = |i: usize| uvs[2 * i + side].as_f64().unwrap_or(0.0);
            at(t[0]) * (1.0 - v - w) + at(t[1]) * v + at(t[2]) * w
        });
        let texel = |value: f64, size: u32| (value * f64::from(size)).clamp(0.0, f64::from(size - 1)) as usize;
        let place = texel(uv[1], texture.height) * texture.width as usize + texel(uv[0], texture.width);
        alpha = alpha.max(texture.rgba[4 * place + 3]);
    }
    f64::from(alpha) / 255.0
}

/// `bounds` with `nodes`: the smallest rectangle around the drawn vertices of those nodes and of what is below them.
pub(crate) fn bounds_of(session: &mut Session, request: &Value) -> Result<Value, String> {
    let (evaluated, geometry) = drawn(session, request.get("values"))?;
    let mut wanted = HashSet::new();
    let bad = "nodes must be a non-empty array of node UUIDs";
    for id in request["nodes"].as_array().filter(|ids| !ids.is_empty()).ok_or(bad)? {
        let id = id.as_u64().and_then(valid_id).ok_or(bad)?;
        let node = nodes::find_node(&evaluated, id).ok_or_else(|| format!("node {id} was not found"))?;
        nodes::collect_node_ids(node, &mut wanted);
    }
    let parts = parse_geometry(&geometry)?;
    let bounds = union_bounds(parts.iter().filter(|part| wanted.contains(&part.id)).filter_map(PartGeom::bounds))
        .ok_or("none of the nodes is drawn, so they have no bounds")?;
    let mut result = json!({"bounds": bounds});
    if let Some(warnings) = geometry.get("warnings") {
        result["warnings"] = warnings.clone();
    }
    Ok(result)
}
