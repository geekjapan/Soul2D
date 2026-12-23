//! Which Parts lie at a point of the canvas. The editor's viewport picks with it, and `scene_pick` will (part D2).

use crate::Session;
use serde_json::Value;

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

/// `scene_pick {point, limit?, respectLocks?, alphaThreshold?}` to `{items: [{uuid, name, type, zsort, alpha}]}`, front first.
#[allow(dead_code)] // part D2 calls it from mcp_edit_tools::dispatch
pub(crate) fn pick(_session: &Session, _request: &Value) -> Result<Value, String> {
    Err("scene_pick is not implemented".into())
}
