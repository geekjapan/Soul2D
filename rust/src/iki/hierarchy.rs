//! Iki deformers use absolute canvas coordinates. Each INX group moves its origin to its
//! pivot, so only the nearest matrix ancestor contributes a change of origin at import.

use super::{model_import, transform, Binding, Controls, Joint, Model, Part, Transform, Warp};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    Matrix,
    Warp,
}

#[derive(Deserialize)]
pub(super) struct Deformer {
    id: String,
    #[serde(default)]
    kind: Kind,
    parent: Option<String>,
    grid: Option<Grid>,
    pivot: Option<Pivot>,
    transform: Option<Transform>,
    #[serde(default)]
    pub(super) bindings: Vec<Binding>,
    #[serde(default)]
    pub(super) warps: Vec<Warp>,
    warp2d: Option<Joint>,
}

#[derive(Deserialize)]
struct Pivot {
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
struct Grid {
    cols: usize,
    rows: usize,
    points: Vec<f64>,
}

impl Grid {
    fn axes(&self, base: [f64; 2]) -> Result<[Vec<f64>; 2], String> {
        if !(1..256).contains(&self.rows)
            || !(1..256).contains(&self.cols)
            || self.points.len() != 2 * (self.cols + 1) * (self.rows + 1)
        {
            return Err("invalid Iki grid dimensions".into());
        }
        let stride = self.cols + 1;
        let x: Vec<_> = (0..=self.cols).map(|c| self.points[2 * c] - base[0]).collect();
        let y: Vec<_> = (0..=self.rows).map(|r| base[1] - self.points[2 * r * stride + 1]).collect();
        if [&x, &y]
            .iter()
            .any(|axis| axis.windows(2).any(|w| w[0] >= w[1] || crate::scene_deform::close_axis(w[0], w[1])))
        {
            return Err("Iki grid axes must increase with distinct INX coordinates".into());
        }
        for (i, p) in self.points.chunks_exact(2).enumerate() {
            if (p[0] - base[0] - x[i % stride]).abs() > 1e-6 || (base[1] - p[1] - y[i / stride]).abs() > 1e-6 {
                return Err("Iki grid must be axis-aligned".into());
            }
        }
        Ok([x, y])
    }
}

struct Group {
    node: Value,
    parent: usize,
    depth: usize,
    origin: [f64; 2],
    grid: bool,
}

pub(super) struct Hierarchy<'a> {
    index: HashMap<&'a str, usize>,
    groups: Vec<Group>,
}

impl<'a> Hierarchy<'a> {
    pub(super) fn new(
        model: &'a Model,
        parts: &HashMap<&str, usize>,
        controls: &mut Controls<'_>,
    ) -> Result<Self, String> {
        let mut index = HashMap::new();
        for (i, d) in model.deformers.iter().enumerate() {
            if d.id.is_empty() || parts.contains_key(d.id.as_str()) || index.insert(d.id.as_str(), i + 1).is_some() {
                return Err(format!("invalid or duplicate Iki deformer {:?}", d.id));
            }
        }
        // The INX container must never take an authored part or deformer ID.
        let mut root = "Root".to_owned();
        while parts.contains_key(root.as_str()) || index.contains_key(root.as_str()) {
            root.push('_');
        }
        let mut groups = vec![Group {
            node: Value::Object(model_import::node_json(1, &root, "Node", true, 0.0, [0.0; 3])),
            parent: 0,
            depth: 0,
            origin: [0.0; 2],
            grid: false,
        }];
        for d in &model.deformers {
            let parent = match d.parent.as_deref() {
                Some(name) => *index.get(name).ok_or_else(|| format!("unknown Iki deformer parent {name:?}"))?,
                None => 0,
            };
            groups.push(Group { node: Value::Null, parent, depth: 0, origin: [0.0; 2], grid: d.kind == Kind::Warp });
        }
        // Check the entire graph before building a nested value, including unused groups and forward references.
        for i in 1..groups.len() {
            let mut parent = i;
            while parent != 0 {
                groups[i].depth += 1;
                if groups[i].depth > 40 {
                    return Err("cyclic or too deeply nested Iki deformers".into());
                }
                parent = groups[parent].parent;
            }
        }
        let mut order: Vec<_> = (1..groups.len()).collect();
        order.sort_by_key(|&i| groups[i].depth);
        let mut total_points = 0;
        for i in order {
            let d = &model.deformers[i - 1];
            let parent = groups[i].parent;
            let base = groups[parent].origin;
            let id = 1 + model.parts.len() + i;
            let make = |kind, at| model_import::node_json(id as u32, &d.id, kind, true, 0.0, at);
            let node = match d.kind {
                Kind::Matrix => {
                    let p = d.pivot.as_ref().ok_or("Iki matrix deformer is missing its pivot")?;
                    if d.grid.is_some()
                        || !d.warps.is_empty()
                        || d.warp2d.is_some()
                        || d.bindings.iter().any(|b| b.channel == "opacity")
                        || d.transform.as_ref().is_some_and(|t| t.opacity.is_some())
                    {
                        return Err(format!("invalid Iki matrix deformer {:?}", d.id));
                    }
                    let pivot = [p.x - base[0], base[1] - p.y];
                    let identity =
                        Transform { x: 0.0, y: 0.0, rotation: 0.0, scale_x: 1.0, scale_y: 1.0, opacity: None };
                    let t = d.transform.as_ref().unwrap_or(&identity);
                    let mut node = make("Node", [pivot[0] + t.x, pivot[1] - t.y, 0.0]);
                    transform(&mut node, t, &d.bindings, controls)?;
                    if groups[parent].grid {
                        let grid = model.deformers[parent - 1].grid.as_ref().unwrap();
                        let points = &grid.points;
                        if !(points[0]..=points[2 * grid.cols]).contains(&p.x)
                            || !(points[points.len() - 1]..=points[1]).contains(&p.y)
                        {
                            return Err(format!("Iki pivot {:?} lies outside the parent grid", d.id));
                        }
                        node.insert("ikiRigidPivot".into(), json!(pivot));
                    }
                    groups[i].origin = [p.x, p.y];
                    node
                }
                Kind::Warp => {
                    if groups[parent].grid
                        || d.transform.is_some()
                        || !d.bindings.is_empty()
                        || (!d.warps.is_empty() && d.warp2d.is_some())
                    {
                        return Err(format!("invalid Iki warp deformer {:?}", d.id));
                    }
                    let grid = d.grid.as_ref().ok_or("Iki warp deformer is missing its grid")?;
                    let [x, y] = grid.axes(base)?;
                    total_points += x.len() * y.len();
                    if total_points > super::MAX_VERTICES {
                        return Err("too many Iki grid points".into());
                    }
                    let mut node = make("GridDeformer", [0.0; 3]);
                    node.insert("grid_axis_x".into(), json!(x));
                    node.insert("grid_axis_y".into(), json!(y));
                    node.insert("dynamic".into(), json!(true));
                    node.insert("translate_children".into(), json!(false));
                    node.insert("ikiGrid".into(), json!(true));
                    let mut driven = HashSet::new();
                    for w in &d.warps {
                        if !driven.insert(&w.parameter) {
                            return Err(format!("duplicate Iki grid driver on {:?}", d.id));
                        }
                        controls.warp(id, w, grid.points.len(), [1.0, 1.0])?;
                    }
                    if let Some(w) = &d.warp2d {
                        controls.joint(id, w, grid.points.len(), [1.0, 1.0])?;
                    }
                    groups[i].origin = base;
                    node
                }
            };
            groups[i].node = Value::Object(node);
        }
        Ok(Self { index, groups })
    }

    pub(super) fn anchor(&self, model: &Model, name: &str, outputs: &HashSet<&str>) -> Result<u32, String> {
        let index = *self.index.get(name).ok_or_else(|| format!("unknown Iki chain anchor {name:?}"))?;
        if self.groups[index].grid {
            return Err("an Iki chain needs a matrix anchor".into());
        }
        let mut current = index;
        while current != 0 {
            let group = &model.deformers[current - 1];
            if group.bindings.iter().any(|b| outputs.contains(b.parameter.as_str()))
                || group.warps.iter().any(|w| outputs.contains(w.parameter.as_str()))
                || group
                    .warp2d
                    .as_ref()
                    .is_some_and(|w| outputs.contains(w.parameter.as_str()) || outputs.contains(w.parameter_y.as_str()))
            {
                return Err(format!("Iki chain output feeds back into its anchor {name:?}"));
            }
            current = self.groups[current].parent;
        }
        Ok((1 + model.parts.len() + index) as u32)
    }

    pub(super) fn parent(&self, part: &Part) -> Result<(usize, [f64; 2]), String> {
        let group = match part.deformer.as_deref() {
            None => 0,
            Some(name) => *self.index.get(name).ok_or_else(|| format!("unknown Iki deformer {name:?}"))?,
        };
        if self.groups[group].grid && part.mesh.is_none() {
            return Err(format!("Iki part {:?} needs a mesh under a warp deformer", part.id));
        }
        Ok((group, self.groups[group].origin))
    }

    pub(super) fn push(&mut self, parent: usize, node: Value) {
        self.groups[parent].node["children"].as_array_mut().unwrap().push(node);
    }

    pub(super) fn finish(mut self) -> Value {
        let mut order: Vec<_> = (1..self.groups.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(self.groups[i].depth));
        for i in order {
            let node = self.groups[i].node.take();
            self.push(self.groups[i].parent, node);
        }
        self.groups[0].node.take()
    }
}
