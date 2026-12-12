use super::inverse_warp::InverseWarp;
use super::{
    number_array, optional_string, rotation_offset, string_field, RotationTransform, WarpBasis, WarpGrid,
    MAX_DEFORMER_DEPTH,
};
use crate::authoring_hierarchy::{target_coordinate, ROOT_DEFORMER_GUID};
use crate::authoring_values::Budget;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::rc::Rc;

const TOLERANCE: f64 = 1.0e-6;

fn target_guid(source: &Value) -> Result<&str, String> {
    Ok(optional_string(source, "targetDeformerGuid")?.unwrap_or(ROOT_DEFORMER_GUID))
}

#[derive(PartialEq)]
struct Axis<'a> {
    guid: &'a str,
    keys: &'a [Value],
}

impl Axis<'_> {
    fn contains(&self, key: &Value) -> bool {
        let i = self.keys.partition_point(|v| v.as_f64() < key.as_f64());
        self.keys.get(i).is_some_and(|v| v.as_f64() == key.as_f64())
    }
}

struct Keyforms<'a> {
    axes: Vec<Axis<'a>>,
    forms: &'a [Value],
    // In stored form order. A blend shape stores a whole form outside the primary grid.
    poses: Vec<Option<Vec<usize>>>,
}

impl<'a> Keyforms<'a> {
    fn read(source: &'a Value) -> Result<Self, String> {
        let forms = source["forms"]
            .as_array()
            .filter(|forms| !forms.is_empty())
            .ok_or("deformer reparent requires primary forms")?;
        if !source["extendedInterpolations"].as_array().is_some_and(Vec::is_empty)
            || source.get("evaluatedForms").is_some()
        {
            return Err("deformer reparent does not support extended or generated forms".into());
        }
        let coordinate = target_coordinate(target_guid(source)?);
        let mut axes = Vec::new();
        let mut by_guid = HashMap::new();
        let grid = &source["grid"];
        if grid.is_null() {
            let [form] = forms.as_slice() else {
                return Err("deformer reparent requires a grid for multiple forms".into());
            };
            by_guid.insert(string_field(form, "guid", "form")?, Some(Vec::new()));
        } else {
            let mut count = 1usize;
            let mut seen = HashSet::new();
            for axis in grid["axes"].as_array().ok_or("deformer reparent requires grid axes")? {
                let guid = string_field(axis, "parameterGuid", "axis")?;
                let keys = axis["keys"]
                    .as_array()
                    .filter(|keys| !keys.is_empty())
                    .ok_or("deformer reparent requires a nonempty key axis")?;
                if keys.iter().any(|key| key.as_f64().is_none())
                    || keys.windows(2).any(|pair| pair[0].as_f64() >= pair[1].as_f64())
                {
                    return Err("deformer reparent requires ordered numeric keys".into());
                }
                if !seen.insert(guid) || axis["interpolation"] != "LINEAR" || axis["extendedInterpolation"] != "LINEAR"
                {
                    return Err("deformer reparent requires distinct linear axes".into());
                }
                count = count.checked_mul(keys.len()).ok_or("deformer reparent grid size overflow")?;
                axes.push(Axis { guid, keys });
            }
            let cells = grid["cells"]
                .as_array()
                .filter(|cells| cells.len() == count)
                .ok_or("deformer reparent requires a complete grid")?;
            let mut visited = HashSet::new();
            for cell in cells {
                let indices = cell["indices"]
                    .as_array()
                    .filter(|indices| indices.len() == axes.len())
                    .ok_or("deformer reparent requires a key index on every axis")?;
                let pose = indices
                    .iter()
                    .zip(&axes)
                    .map(|(index, axis)| {
                        index
                            .as_u64()
                            .and_then(|i| usize::try_from(i).ok())
                            .filter(|i| *i < axis.keys.len())
                            .ok_or("deformer reparent key index out of range")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if !visited.insert(pose.clone()) {
                    return Err("deformer reparent requires distinct grid cells".into());
                }
                if by_guid.insert(string_field(cell, "formGuid", "cell")?, Some(pose)).is_some() {
                    return Err("deformer reparent cannot move a form shared by grid cells".into());
                }
            }
        }
        let morph = &source["morphTargets"];
        if !morph.is_null() {
            let targets = morph["targets"].as_array().ok_or("deformer reparent requires morph targets")?;
            let constraints =
                morph["blendWeightConstraints"].as_array().ok_or("deformer reparent requires morph constraints")?;
            if targets.is_empty() && !constraints.is_empty() {
                return Err("deformer reparent found morph constraints without targets".into());
            }
            for shape in targets {
                if grid.is_null() || by_guid.insert(string_field(shape, "formGuid", "shape")?, None).is_some() {
                    return Err("deformer reparent requires separate base and morph forms".into());
                }
            }
        }
        let mut poses = Vec::with_capacity(forms.len());
        for form in forms {
            if source["data"]["type"] == "Rotation"
                && ["reflectX", "reflectY"].iter().any(|key| form["data"][*key] != forms[0]["data"][*key])
            {
                return Err("deformer reparent requires consistent reflection across rotation forms".into());
            }
            if form["data"]["type"] != source["data"]["type"]
                || form["animated"] != false
                || form["localAnimated"] != false
                || form["vertexCountMatchesSource"] == false
                || form["coordinateType"] != coordinate
            {
                return Err(format!("deformer reparent requires unanimated {coordinate} forms of the source type"));
            }
            poses.push(
                by_guid
                    .remove(string_field(form, "guid", "form")?)
                    .ok_or("deformer reparent requires one representation per bound form")?,
            );
        }
        if !by_guid.is_empty() {
            return Err("deformer reparent has missing bound forms".into());
        }
        Ok(Self { axes, forms, poses })
    }

    fn align(&self, child: &Self, budget: &mut Budget) -> Result<Vec<usize>, String> {
        if self.poses.iter().any(Option::is_none) {
            return Err("deformer reparent does not support morphing ancestors".into());
        }
        if self.axes.is_empty() {
            return Ok(vec![0]);
        }
        budget.consume(self.axes.len().saturating_mul(child.poses.len().saturating_add(child.axes.len())))?;
        let columns = self
            .axes
            .iter()
            .map(|axis| {
                child
                    .axes
                    .iter()
                    .position(|candidate| candidate == axis)
                    .ok_or("deformer reparent requires every ancestor axis and key on the child")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let by_pose = self.poses.iter().flatten().zip(0..).collect::<HashMap<_, _>>();
        child
            .poses
            .iter()
            .map(|pose| {
                let pose = pose.as_deref().ok_or("deformer reparent requires static ancestors for blend shapes")?;
                let key = columns.iter().map(|&i| pose[i]).collect::<Vec<_>>();
                by_pose.get(&key).copied().ok_or_else(|| "deformer reparent cannot resolve a parent form".into())
            })
            .collect()
    }
}

struct Parent<'a> {
    source: &'a Value,
    forms: Vec<&'a Value>,
    shared: bool,
}

struct Chain<'a>(Vec<Parent<'a>>);

impl<'a> Chain<'a> {
    fn path(
        sources: &HashMap<&'a str, &'a Value>,
        mut target: &'a str,
        child_guid: &str,
    ) -> Result<Vec<&'a Value>, String> {
        let mut links = Vec::new();
        let mut seen = HashSet::new();
        while target != ROOT_DEFORMER_GUID {
            if links.len() >= MAX_DEFORMER_DEPTH || target == child_guid || !seen.insert(target) {
                return Err("deformer reparent chain is cyclic or too deep".into());
            }
            let source = *sources.get(target).ok_or("deformer reparent target does not resolve")?;
            if !matches!(source["data"]["type"].as_str(), Some("Rotation" | "Warp")) {
                return Err("deformer reparent requires a Rotation or Warp destination".into());
            }
            links.push(source);
            target = target_guid(source)?;
        }
        links.reverse();
        Ok(links)
    }

    fn read(path: Vec<&'a Value>, common: usize, child: &Keyforms<'a>, budget: &mut Budget) -> Result<Self, String> {
        let mut links = Vec::with_capacity(path.len());
        for (index, source) in path.into_iter().enumerate() {
            let keys = Keyforms::read(source)?;
            let shared = index < common;
            let forms = if shared {
                if keys.poses.iter().any(Option::is_none) {
                    return Err("deformer reparent does not support morphing ancestors".into());
                }
                keys.forms.iter().collect()
            } else {
                if keys.forms.iter().any(|form| form["opacity"].as_f64() != Some(1.0)) {
                    return Err("deformer reparent requires neutral ancestor opacity".into());
                }
                keys.align(child, budget)?.into_iter().map(|i| &keys.forms[i]).collect()
            };
            links.push(Parent { source, forms, shared });
        }
        Ok(Self(links))
    }

    fn at(&self, pose: usize, mut variant: usize, budget: &mut Budget) -> Result<Space, String> {
        let mut space = Space { surface: Surface::Canvas, rotations: Vec::new(), unit: 1.0 };
        for parent in &self.0 {
            let form = if parent.shared {
                let selected = parent.forms[variant % parent.forms.len()];
                variant /= parent.forms.len();
                selected
            } else if parent.forms.len() == 1 {
                parent.forms[0]
            } else {
                parent.forms[pose]
            };
            space.push(parent.source, form, budget)?;
        }
        if space.unit < TOLERANCE {
            return Err("deformer reparent requires a rotation chain with scale at least 1e-6".into());
        }
        Ok(space)
    }
}

fn rotation(source: &Value, form: &Value) -> Result<RotationTransform, String> {
    let data = &form["data"];
    if ![&data["angle"], &data["scale"], &source["data"]["baseAngle"]]
        .iter()
        .all(|value| value.as_f64().is_some_and(f64::is_finite))
        || !data["reflectX"].is_boolean()
        || !data["reflectY"].is_boolean()
        || data["origin"].as_array().map(Vec::len) != Some(2)
    {
        return Err("deformer reparent requires explicit finite rotation fields".into());
    }
    let transform = RotationTransform::read(source, form)?;
    if transform.scale < TOLERANCE || !transform.angle.is_finite() {
        return Err("deformer reparent rotation is not invertible".into());
    }
    Ok(transform)
}

#[derive(Clone)]
enum Surface {
    Canvas,
    Warp(Rc<InverseWarp>),
    Tangent(WarpBasis),
}

#[derive(Clone)]
struct Space {
    surface: Surface,
    rotations: Vec<RotationTransform>,
    unit: f64,
}

impl Space {
    fn push(&mut self, source: &Value, form: &Value, budget: &mut Budget) -> Result<(), String> {
        if source["data"]["type"] == "Warp" {
            let count = form["data"]["positions"].as_array().map_or(0, Vec::len) / 2;
            budget.consume(count.saturating_mul(1 + self.rotations.len()))?;
            let grid = WarpGrid::read(source, form, |point| self.to_canvas(point))?;
            self.surface = Surface::Warp(Rc::new(InverseWarp::new(grid, budget)?));
            self.rotations.clear();
        } else {
            self.push_rotation(rotation(source, form)?)?;
        }
        Ok(())
    }

    fn push_rotation(&mut self, mut transform: RotationTransform) -> Result<(), String> {
        if let Surface::Warp(warp) = &self.surface {
            let basis = WarpBasis::read(transform.origin, self.unit, |point| warp.grid.map(point))?;
            self.surface = Surface::Tangent(basis);
            transform.origin = [0.0; 2];
        }
        self.unit *= transform.scale;
        if !self.unit.is_finite() || !(1.0 / self.unit).is_finite() {
            return Err("deformer reparent rotation chain scale is not invertible".into());
        }
        self.rotations.push(transform);
        Ok(())
    }

    fn reserve(&self, queries: usize, shape: bool, budget: &mut Budget) -> Result<(), String> {
        if let Surface::Warp(warp) = &self.surface {
            if shape && !warp.is_affine() {
                return Err("deformer reparent requires affine parents for blend shapes".into());
            }
            warp.reserve(queries, budget)?;
        }
        budget.consume(queries.saturating_mul(1 + self.rotations.len()))
    }

    fn to_canvas(&self, mut point: [f64; 2]) -> Result<[f64; 2], String> {
        for step in self.rotations.iter().rev() {
            point = step.map(point);
        }
        point = match &self.surface {
            Surface::Canvas => point,
            Surface::Warp(warp) => warp.grid.map(point)?,
            Surface::Tangent(basis) => basis.map(point),
        };
        if point.iter().any(|n| !n.is_finite()) {
            return Err("deformer reparent produced non-finite canvas coordinates".into());
        }
        Ok(point)
    }

    fn to_local(&self, mut point: [f64; 2]) -> Result<[f64; 2], String> {
        point = match &self.surface {
            Surface::Canvas => point,
            Surface::Warp(warp) => warp.local(point)?,
            Surface::Tangent(basis) => {
                let [u, v] = basis.down;
                let (x, y) = (point[0] - basis.center[0], point[1] - basis.center[1]);
                [(v * x - u * y) / basis.unit, (v * y + u * x) / basis.unit]
            }
        };
        for step in &self.rotations {
            point = rotation_offset(
                [point[0] - step.origin[0], point[1] - step.origin[1]],
                -step.angle,
                1.0 / step.scale,
                false,
                false,
            );
            if step.reflect_x {
                point[0] = -point[0];
            }
            if step.reflect_y {
                point[1] = -point[1];
            }
        }
        if point.iter().any(|n| !n.is_finite()) {
            return Err("deformer reparent produced non-finite local coordinates".into());
        }
        Ok(point)
    }

    fn checked_point(&self, pair: [f64; 2], destination: &Self, stored: Option<[f64; 2]>) -> Result<[f64; 2], String> {
        let check_local = |canvas| {
            let restored = self.to_local(canvas)?;
            if (0..2).any(|axis| (restored[axis] - pair[axis]).abs() > TOLERANCE) {
                return Err("deformer reparent loses more than 1e-6 source-local coordinate precision".to_owned());
            }
            Ok(())
        };
        let canvas = self.to_canvas(pair)?;
        check_local(canvas)?;
        let point = match stored {
            None => destination.to_local(canvas)?,
            Some(point) => point,
        };
        if point.iter().any(|n| !(*n as f32).is_finite()) {
            return Err("deformer reparent positions exceed native float range".into());
        }
        let verified = destination.to_canvas(point)?;
        if (0..2).any(|axis| (verified[axis] - canvas[axis]).abs() > TOLERANCE) {
            return Err("deformer reparent exceeds 1e-6 canvas coordinate error".into());
        }
        check_local(verified)?;
        Ok(point)
    }

    // Record turns in the authored angle range. Taking atan2 of the composed
    // matrix alone would silently remove full turns between rotation keys.
    fn orientation(&self, origin: [f64; 2]) -> Result<(f64, f64), String> {
        let tangent = |[x, y]: [f64; 2]| (-x).atan2(y);
        let mut angle = match &self.surface {
            Surface::Canvas => 0.0,
            Surface::Tangent(basis) => tangent(basis.down),
            Surface::Warp(warp) => {
                let basis = WarpBasis::read(origin, self.unit, |point| warp.grid.map(point))?;
                tangent(basis.down)
            }
        };
        let mut sign = 1.0;
        for rotation in &self.rotations {
            angle += sign * (rotation.angle + if rotation.reflect_x { PI } else { 0.0 });
            if rotation.reflect_x != rotation.reflect_y {
                sign = -sign;
            }
        }
        Ok((angle, sign))
    }

    fn move_rotation(
        &self,
        destination: &Self,
        source: &Value,
        local: RotationTransform,
        form: &mut Value,
    ) -> Result<(), String> {
        let origin = self.checked_point(local.origin, destination, None)?;
        let (old_angle, old_sign) = self.orientation(local.origin)?;
        let (new_angle, new_sign) = destination.orientation(origin)?;
        let flip = if local.reflect_x { PI } else { 0.0 };
        let angle = new_sign * (old_angle - new_angle + old_sign * (local.angle + flip)) - flip;
        let base = source["data"]["baseAngle"].as_f64().ok_or("deformer reparent requires a base angle")?;
        let degrees = angle.to_degrees() - base;
        let scale = checked_scale(local.scale * self.unit / destination.unit)?;
        if !(degrees as f32).is_finite() {
            return Err("deformer reparent angle exceeds native float range".into());
        }
        form["data"]["origin"] = json!(origin);
        form["data"]["angle"] = json!(degrees);
        form["data"]["scale"] = json!(scale);
        form["data"]["reflectY"] = json!(local.reflect_y != (old_sign != new_sign));
        Ok(())
    }

    fn verify_rotation(
        mut self,
        mut destination: Self,
        local: RotationTransform,
        moved: RotationTransform,
    ) -> Result<(), String> {
        self.checked_point(local.origin, &destination, Some(moved.origin))?;
        self.push_rotation(local)?;
        destination.push_rotation(moved)?;
        for point in [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]] {
            let expected = self.to_canvas(point)?;
            let actual = destination.to_canvas(point)?;
            if (0..2).any(|i| (actual[i] - expected[i]).abs() > TOLERANCE) {
                return Err("deformer reparent exceeds 1e-6 rotation basis error".into());
            }
        }
        Ok(())
    }
}

fn checked_scale(scale: f64) -> Result<f64, String> {
    if !(scale as f32).is_finite() || scale < TOLERANCE {
        return Err("deformer reparent scale exceeds the invertible native range".into());
    }
    Ok(scale)
}

struct Descendant<'a> {
    index: usize,
    keys: Keyforms<'a>,
    // Pairs of matching columns in the moved source and this descendant.
    shared: Vec<(usize, usize)>,
}

struct Subtree<'a> {
    children: HashMap<usize, Vec<Descendant<'a>>>,
    adjust: Vec<usize>,
}

// Under a Warp the first Rotation on each branch measures scale in the
// space above the Warp. Only those rotations need compensation.
fn descendants<'a>(
    list: &'a [Value], root: usize, parent_depth: usize, moved: &Keyforms<'_>,
    static_rotations: bool, budget: &mut Budget,
) -> Result<Subtree<'a>, String> {
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, source) in list.iter().enumerate() {
        if let Some(parent) = source["targetDeformerGuid"].as_str() {
            children.entry(parent).or_default().push(index);
        }
    }
    let mut affected = HashSet::new();
    let mut tree = Subtree { children: HashMap::new(), adjust: Vec::new() };
    let mut pending = vec![(root, parent_depth, list[root]["data"]["type"] == "Warp")];
    while let Some((i, depth, mut compensate)) = pending.pop() {
        let source = &list[i];
        let guid = string_field(source, "guid", "source")?;
        if !affected.insert(guid) {
            return Err("deformer reparent found a cyclic subtree".into());
        }
        if matches!(source["data"]["type"].as_str(), Some("Warp" | "Rotation")) && depth >= MAX_DEFORMER_DEPTH {
            return Err("deformer reparent would make a descendant chain too deep".into());
        }
        if compensate && source["data"]["type"] == "Rotation" {
            tree.adjust.push(i);
            compensate = false;
        }
        if let Some(dependents) = children.get(guid) {
            for &index in dependents {
                let child = &list[index];
                let count = child["forms"].as_array().map_or(0, Vec::len);
                let axes = child["grid"]["axes"].as_array().map_or(0, Vec::len);
                budget.consume((1 + axes).saturating_mul(count.saturating_add(moved.axes.len())))?;
                let keys = Keyforms::read(child)?;
                let mut shared = Vec::new();
                for (column, axis) in keys.axes.iter().enumerate() {
                    let Some(parent) = moved.axes.iter().position(|a| a.guid == axis.guid) else { continue };
                    let stored = &moved.axes[parent];
                    // A descendant's extra key is a stored pose even when it
                    // falls between two keys of the moved deformer. A fixed
                    // rotation chain commutes with this interpolation.
                    if stored.keys == axis.keys {
                        shared.push((parent, column));
                    } else if !static_rotations && axis.keys.iter().any(|key| !stored.contains(key)) {
                        return Err("deformer reparent cannot preserve an extra descendant key".into());
                    }
                }
                if !static_rotations {
                    for shape in child["morphTargets"]["targets"].as_array().into_iter().flatten() {
                        budget.consume(1 + moved.axes.len())?;
                        if moved.axes.iter().any(|axis| {
                            shape["parameterGuid"] == axis.guid && !axis.contains(&shape["keyValue"])
                        }) {
                            return Err("deformer reparent cannot preserve an extra descendant blend key".into());
                        }
                    }
                }
                tree.children.entry(i).or_default().push(Descendant { index, keys, shared });
                pending.push((index, depth + 1, compensate));
            }
        }
    }
    for glue in list.iter().filter(|source| source["data"]["type"] == "Glue") {
        let data = &glue["data"];
        let targets = ["targetArtMeshAGuid", "targetArtMeshBGuid"].map(|key| data[key].as_str());
        if targets.iter().flatten().any(|guid| affected.contains(guid))
            && (targets.contains(&None) || data["staleBindPairs"].as_array().is_some_and(|pairs| !pairs.is_empty()))
        {
            return Err("deformer reparent requires complete Glue bindings".into());
        }
    }
    Ok(tree)
}

impl Subtree<'_> {
    // A small grid-node error can rotate a normalized tangent or make it
    // singular. Rebuild the frames and check the actual points below them.
    fn verify(
        &self, index: usize, pose: Option<&[usize]>, result: &[Value],
        before: &Space, after: &Space, budget: &mut Budget,
    ) -> Result<(), String> {
        let Some(children) = self.children.get(&index) else { return Ok(()) };
        let work = 2 + before.rotations.len() + after.rotations.len();
        for child in children {
            let source = &result[child.index];
            let kind = source["data"]["type"].as_str();
            for (j, form) in child.keys.forms.iter().enumerate() {
                budget.consume(1 + child.shared.len())?;
                if let (Some(root), Some(key)) = (pose, child.keys.poses[j].as_deref()) {
                    if child.shared.iter().any(|&(a, b)| root[a] != key[b]) {
                        continue;
                    }
                }
                let check = |a: &Space, b: &Space, point| -> Result<(), String> {
                    let expected = a.to_canvas(point)?;
                    let actual = b.to_canvas(point)?;
                    if (0..2).any(|axis| (actual[axis] - expected[axis]).abs() > TOLERANCE) {
                        return Err("deformer reparent exceeds 1e-6 descendant coordinate error".into());
                    }
                    Ok(())
                };
                if matches!(kind, Some("ArtMesh" | "Warp")) {
                    let positions = &form["data"]["positions"];
                    budget.consume(work.saturating_mul(positions.as_array().map_or(0, Vec::len)))?;
                    for pair in number_array(positions, "descendant positions")?.chunks_exact(2) {
                        check(before, after, [pair[0], pair[1]])?;
                    }
                    if kind == Some("ArtMesh") {
                        continue;
                    }
                } else if kind != Some("Rotation") {
                    return Err("deformer reparent cannot verify this descendant type".into());
                }
                budget.consume(4 * (work + 2))?;
                let (mut a, mut b) = (before.clone(), after.clone());
                a.push(source, form, budget)?;
                b.push(source, &source["forms"][j], budget)?;
                if kind == Some("Rotation") {
                    for point in [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]] {
                        check(&a, &b, point)?;
                    }
                }
                self.verify(child.index, pose, result, &a, &b, budget)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn reexpress(
    model: &Value,
    source_guid: &str,
    target: &str,
    initial: Option<&Value>,
) -> Result<Value, String> {
    let list = model["sources"].as_array().ok_or("deformer reparent requires sources")?;
    let mut sources = HashMap::new();
    let mut moved = None;
    for (i, source) in list.iter().enumerate() {
        let guid = string_field(source, "guid", "source")?;
        if guid.is_empty() || guid == ROOT_DEFORMER_GUID || sources.insert(guid, source).is_some() {
            return Err("deformer reparent source GUID is ambiguous".into());
        }
        if guid == source_guid {
            moved = Some(i);
        }
    }
    let moved = moved.ok_or("deformer reparent source was not found")?;
    let child = &list[moved];
    let forms = Keyforms::read(child)?;
    // Reuse the exact stored base on a round trip only when it still describes
    // the same canvas point. A base or a parent may have been edited meanwhile.
    let original = initial
        .filter(|_| forms.poses.iter().any(Option::is_none))
        .and_then(|model| model["sources"].as_array())
        .and_then(|sources| sources.iter().find(|source| source["guid"] == source_guid))
        .filter(|source| source["targetDeformerGuid"] == target);
    let kind = string_field(&child["data"], "type", "source")?;
    let expected =
        if kind == "Rotation" { 2 } else { crate::authoring_edit::source_position_count(&child["data"], kind)? };
    let from = target_guid(child)?;
    let mut budget = Budget::new(5_000_000);
    let old = Chain::path(&sources, from, source_guid)?;
    let new = Chain::path(&sources, target, source_guid)?;
    // A shared outer rotation acts on both sides of a rotation-only move.
    // Its parameters need no duplicate keys on the child. Verify the same
    // stored result under every combination of shared rotation forms.
    let common = if old.iter().chain(&new).all(|s| s["data"]["type"] == "Rotation") {
        old.iter().zip(&new).take_while(|(a, b)| a["guid"] == b["guid"]).count()
    } else {
        0
    };
    let old = Chain::read(old, common, &forms, &mut budget)?;
    let new = Chain::read(new, common, &forms, &mut budget)?;
    let variants = old.0.iter().take(common).fold(1usize, |product, p| product.saturating_mul(p.forms.len()));
    budget.consume(variants.saturating_mul(forms.forms.len()))?;
    let static_rotations = old.0.iter().chain(&new.0).all(|p| {
        p.source["data"]["type"] == "Rotation" && (p.shared || p.forms.len() == 1)
    });
    let tree = descendants(list, moved, new.0.len(), &forms, static_rotations, &mut budget)?;
    let mut result = model.clone();
    result["sources"][moved]["targetDeformerGuid"] = json!(target);
    let mut ratios = Vec::with_capacity(forms.forms.len());
    for (i, pose) in forms.poses.iter().enumerate() {
        let form = &mut result["sources"][moved]["forms"][i];
        form["coordinateType"] = json!(target_coordinate(target));
        let mut mapped = Vec::new();
        let base = original
            .filter(|_| pose.is_some())
            .and_then(|source| source["forms"].as_array())
            .and_then(|forms| forms.get(i))
            .filter(|old| old["guid"] == form["guid"]);
        let positions = if kind == "Rotation" {
            Vec::new()
        } else {
            let positions = number_array(&forms.forms[i]["data"]["positions"], "deformer reparent positions")?;
            if positions.len() != expected {
                return Err("deformer reparent form positions do not match its source".into());
            }
            positions
        };
        let base = base
            .filter(|old| old["data"]["positions"].as_array().map(Vec::len) == Some(expected))
            .map(|old| number_array(&old["data"]["positions"], "original blend shape base"))
            .transpose()?;
        for variant in 0..variants {
            let before = old.at(i, variant, &mut budget)?;
            let after = new.at(i, variant, &mut budget)?;
            before.reserve(expected, pose.is_none(), &mut budget)?;
            after.reserve(expected / 2, pose.is_none(), &mut budget)?;
            if variant == 0 {
                ratios.push(before.unit / after.unit);
            }
            if kind == "Rotation" {
                let local = rotation(child, &forms.forms[i])?;
                if variant == 0 {
                    before.move_rotation(&after, child, local, form)?;
                }
                before.verify_rotation(after, local, rotation(child, form)?)?;
            } else {
                for (j, pair) in positions.chunks_exact(2).enumerate() {
                    let stored = if variant > 0 {
                        Some([mapped[2 * j], mapped[2 * j + 1]])
                    } else if let Some(base) = &base {
                        let original = [base[2 * j], base[2 * j + 1]];
                        let current = before.to_canvas([pair[0], pair[1]])?;
                        let restored = after.to_canvas(original)?;
                        (0..2).all(|axis| (current[axis] - restored[axis]).abs() <= 1e-12).then_some(original)
                    } else {
                        None
                    };
                    let point = before.checked_point([pair[0], pair[1]], &after, stored)?;
                    if variant == 0 {
                        mapped.extend(point);
                    }
                }
            }
        }
        if !mapped.is_empty() {
            form["data"]["positions"] = json!(mapped);
        }
    }
    if !tree.adjust.is_empty() && ratios.iter().any(|&ratio| ratio != 1.0) {
        let constant = ratios.iter().all(|&ratio| (ratio / ratios[0] - 1.0).abs() <= 1e-12);
        for &i in &tree.adjust {
            let descendant = &list[i];
            let keys = Keyforms::read(descendant)?;
            let mapped = if constant {
                Vec::new()
            } else {
                // The ancestor scales vary. The descendant must store each of those keys too.
                forms.align(&keys, &mut budget)?
            };
            for (j, form) in keys.forms.iter().enumerate() {
                let ratio = if constant { ratios[0] } else { ratios[mapped[j]] };
                let scale = checked_scale(rotation(descendant, form)?.scale * ratio)?;
                result["sources"][i]["forms"][j]["data"]["scale"] = json!(scale);
            }
        }
    }
    if tree.children.contains_key(&moved) {
        let edited = result["sources"].as_array().ok_or("deformer reparent requires sources")?;
        for (i, pose) in forms.poses.iter().enumerate() {
            for variant in 0..variants {
                let mut before = old.at(i, variant, &mut budget)?;
                let mut after = new.at(i, variant, &mut budget)?;
                before.push(child, &forms.forms[i], &mut budget)?;
                after.push(child, &edited[moved]["forms"][i], &mut budget)?;
                tree.verify(moved, pose.as_deref(), edited, &before, &after, &mut budget)?;
            }
        }
    }
    Ok(result)
}
