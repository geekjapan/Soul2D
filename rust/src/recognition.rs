//! Reviewable part identities for editable INX models. No texture data leaves the Session.
//! Use neutral mesh geometry; preview poses and animated visibility must not change a proposal.
use crate::{bone_deform, deformers, nodes, scene_deform, Session};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const IDENTITY: &str = "soul2dIdentity";
const GRID_ROLE: &str = "soul2dWarpRole";
const JOINED: &str = "Split portrait";
const MAX_MESHES: usize = 256;

/// The editable label, the enclosing humanoid grid, and an optional standard skeletal target.
const IDENTITIES: &[(&str, &str, &str)] = &[
    ("Head", "Face", "Head"),
    ("Eye.L", "Eye L", "Head"),
    ("Eye.R", "Eye R", "Head"),
    ("Brow.L", "Brow L", "Head"),
    ("Brow.R", "Brow R", "Head"),
    ("Nose", "Nose", "Head"),
    ("Mouth", "Mouth", "Head"),
    ("HairFront", "Front Hair", "Head"),
    ("HairSide.L", "Side Hair L", "Head"),
    ("HairSide.R", "Side Hair R", "Head"),
    ("HairBack", "Back Hair", "Head"),
    ("Neck", "Neck", "Neck"),
    ("Chest", "Body", "Chest"),
    ("Spine", "Body", "Spine"),
    ("Pelvis", "Body", "Pelvis"),
    ("UpperArm.L", "Arm L", "UpperArm.L"),
    ("Forearm.L", "Arm L", "Forearm.L"),
    ("Hand.L", "Arm L", "Hand.L"),
    ("UpperArm.R", "Arm R", "UpperArm.R"),
    ("Forearm.R", "Arm R", "Forearm.R"),
    ("Hand.R", "Arm R", "Hand.R"),
    ("Thigh.L", "Leg L", "Thigh.L"),
    ("Shin.L", "Leg L", "Shin.L"),
    ("Foot.L", "Leg L", "Foot.L"),
    ("Thigh.R", "Leg R", "Thigh.R"),
    ("Shin.R", "Leg R", "Shin.R"),
    ("Foot.R", "Leg R", "Foot.R"),
];

type Identity = (&'static str, &'static str, &'static str);

fn identity(name: &str) -> Option<Identity> {
    IDENTITIES.iter().copied().find(|record| record.0 == name)
}

fn named(name: &str) -> Option<&'static str> {
    let key: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '.' | '_' | '-'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let canonical = match key.as_str() {
        "face" | "head" | "顔" | "顔色" | "顔ベース" => "Head",
        "body" | "torso" | "胴" | "胴体" | "体" => "Chest",
        "lefteye" | "eyel" | "irisleft" | "irisl" | "左目" => "Eye.L",
        "righteye" | "eyer" | "irisright" | "irisr" | "右目" => "Eye.R",
        "leftbrow" | "眉左" | "左眉" => "Brow.L",
        "rightbrow" | "眉右" | "右眉" => "Brow.R",
        "mouth" | "口" | "唇" => "Mouth",
        "鼻" => "Nose",
        "首" => "Neck",
        "hair" | "fringe" | "fronthair" | "bangs" | "前髪" => "HairFront",
        "backhair" | "後髪" | "後ろ髪" => "HairBack",
        "leftarm" | "arml" | "左腕" => "UpperArm.L",
        "rightarm" | "armr" | "右腕" => "UpperArm.R",
        "leftleg" | "legl" | "左脚" => "Thigh.L",
        "rightleg" | "legr" | "右脚" => "Thigh.R",
        _ => {
            return IDENTITIES.iter().find(|(name, _, _)| name.replace('.', "").eq_ignore_ascii_case(&key)).map(|r| r.0)
        }
    };
    Some(canonical)
}

#[derive(Clone, Copy)]
struct Bounds([f64; 4]);
impl Bounds {
    fn empty() -> Self {
        Self([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY])
    }
    fn include(&mut self, x: f64, y: f64) {
        self.0 = [self.0[0].min(x), self.0[1].min(y), self.0[2].max(x), self.0[3].max(y)];
    }
    fn width(self) -> f64 {
        self.0[2] - self.0[0]
    }
    fn height(self) -> f64 {
        self.0[3] - self.0[1]
    }
    fn x(self) -> f64 {
        (self.0[0] + self.0[2]) * 0.5
    }
    fn y(self) -> f64 {
        (self.0[1] + self.0[3]) * 0.5
    }
    fn valid(self) -> bool {
        self.0.iter().all(|x| x.is_finite() && x.abs() < 1e12) && self.width() > 1e-8 && self.height() > 1e-8
    }
}

struct Region {
    id: u32,
    bounds: Bounds,
    hint: Option<&'static str>,
}

fn walk(node: &Value, f: &mut impl FnMut(&Value) -> Result<(), String>) -> Result<(), String> {
    f(node)?;
    for child in node["children"].as_array().into_iter().flatten() {
        walk(child, f)?;
    }
    Ok(())
}

fn mesh_bounds(model: &Value, node: &Value, id: u32) -> Result<Bounds, String> {
    if !matches!(node["type"].as_str(), Some("Part" | "Mask" | "MeshGroup")) {
        return Err(format!("node {id} is not an editable mesh"));
    }
    let matrix = bone_deform::world_matrix(model, id)?;
    let mut b = Bounds::empty();
    for point in scene_deform::geometry_points(node, id)? {
        let [x, y, _] = bone_deform::transform_point(matrix, [point[0], point[1], 0.])?;
        b.include(x, y);
    }
    if !b.valid() {
        return Err(format!("node {id} has no finite rest extent"));
    }
    Ok(b)
}

fn collect(model: &Value, nodes: Option<Vec<u32>>, use_names: bool) -> Result<(Vec<Region>, Bounds), String> {
    let mut selected = if let Some(ids) = nodes {
        let n = ids.len();
        let distinct: BTreeSet<u32> = ids.into_iter().collect();
        if n == 0 || n > MAX_MESHES || n != distinct.len() {
            return Err("select 1 to 256 distinct mesh IDs".into());
        }
        Some(distinct)
    } else {
        None
    };
    let mut regions = Vec::new();
    let mut frame = Bounds::empty();
    walk(&model["nodes"], &mut |node| {
        let Some(id) = node["uuid"].as_u64().and_then(crate::valid_id) else {
            return Ok(());
        };
        if let Some(ids) = &mut selected {
            if !ids.remove(&id) {
                return Ok(());
            }
        } else if node["type"] != "Part" {
            return Ok(());
        }
        if regions.len() >= MAX_MESHES {
            return Err("select up to 256 mesh IDs".into());
        }
        let bounds = mesh_bounds(model, node, id)?;
        frame.include(bounds.0[0], bounds.0[1]);
        frame.include(bounds.0[2], bounds.0[3]);
        let hint = if use_names {
            node[IDENTITY].as_str().and_then(identity).map(|r| r.0).or_else(|| node["name"].as_str().and_then(named))
        } else {
            None
        };
        regions.push(Region { id, bounds, hint });
        Ok(())
    })?;
    if selected.is_some_and(|ids| !ids.is_empty()) {
        return Err("selected node was not found".into());
    }
    if !frame.valid() {
        return Err("recognition requires at least one mesh with a visible extent".into());
    }
    Ok((regions, frame))
}

/// A front-facing portrait prior. Fit the head and eye line first. Arms are ordered out from the
/// torso and legs down from the pelvis, all in rest coordinates. Unknowns stay unassigned.
fn spatial(regions: &[Region], frame: Bounds, full: bool) -> BTreeMap<u32, &'static str> {
    let mut output = BTreeMap::new();
    let relative_y = |b: Bounds| (b.y() - frame.0[1]) / frame.height();
    let relative_x = |b: Bounds| (b.x() - frame.x()) / frame.width();
    let head = regions
        .iter()
        .filter(|r| {
            let b = r.bounds;
            relative_x(b).abs() < 0.2
                && relative_y(b) < if full { 0.39 } else { 0.63 }
                && b.width() >= 0.24 * frame.width()
                && b.height() >= 0.12 * frame.height()
        })
        .max_by(|a, b| {
            // For layered hair, the face is usually centered lower and less wide than the hair mass.
            let score = |b: Bounds| b.height() * (1. + relative_y(b)) / (1. + relative_x(b).abs());
            score(a.bounds).total_cmp(&score(b.bounds))
        });
    let Some(head) = head else {
        return output;
    };
    output.insert(head.id, "Head");
    let face = head.bounds;
    let mut arms: [Vec<(f64, u32)>; 2] = [vec![], vec![]];
    let mut legs = arms.clone();
    for r in regions {
        if r.id == head.id {
            continue;
        }
        let b = r.bounds;
        let x = (b.x() - face.x()) / face.width();
        let y = (b.y() - face.y()) / face.height();
        let right = usize::from(x > 0.);
        let side = |left, right_name| if right == 0 { left } else { right_name };
        let name = if full && relative_y(b) > 0.66 && relative_x(b).abs() > 0.04 {
            legs[right].push((b.y(), r.id));
            continue;
        } else if full && relative_x(b).abs() > 0.21 && relative_y(b) > 0.28 {
            arms[right].push((relative_x(b).abs() + relative_y(b), r.id));
            continue;
        } else if y < -0.13 && b.width() > 0.5 * face.width() {
            if b.height() > face.height() * 1.35 {
                "HairBack"
            } else {
                "HairFront"
            }
        } else if y.abs() < 0.6 && x.abs() > 0.38 {
            side("HairSide.L", "HairSide.R")
        } else if y.abs() < 0.32 && (0.07..0.39).contains(&x.abs()) && b.width() < 0.4 * face.width() {
            if y < -0.115 && b.width() > b.height() * 1.55 {
                side("Brow.L", "Brow.R")
            } else {
                side("Eye.L", "Eye.R")
            }
        } else if x.abs() < 0.17 && (0.05..0.4).contains(&y) && b.width() < 0.48 * face.width() {
            if y < 0.14 && b.width() < 0.19 * face.width() {
                "Nose"
            } else {
                "Mouth"
            }
        } else if x.abs() < 0.32
            && (0.23..0.83).contains(&y)
            && b.width() < 0.77 * face.width()
            && b.height() < 0.5 * face.height()
        {
            "Neck"
        } else if full && relative_y(b) > 0.59 && relative_x(b).abs() < 0.15 {
            "Pelvis"
        } else if y > 0.35 && relative_x(b).abs() < 0.21 && b.width() > 0.2 * frame.width() {
            "Chest"
        } else {
            continue;
        };
        output.insert(r.id, name);
    }
    for (groups, labels) in [
        (arms, [["UpperArm.L", "Forearm.L", "Hand.L"], ["UpperArm.R", "Forearm.R", "Hand.R"]]),
        (legs, [["Thigh.L", "Shin.L", "Foot.L"], ["Thigh.R", "Shin.R", "Foot.R"]]),
    ] {
        for (mut chain, names) in groups.into_iter().zip(labels) {
            chain.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            for ((_, id), name) in chain.into_iter().zip(names) {
                output.insert(id, name);
            }
        }
    }
    output
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Proposal {
    op: String,
    provider: String,
    layout: String,
    nodes: Option<Vec<u32>>,
    use_names: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    node: u32,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Review {
    op: String,
    provider: String,
    expected_revision: u64,
    reviewed: bool,
    assignments: Vec<Assignment>,
    parent: Option<u32>,
    margin: Option<f64>,
    divisions: Option<usize>,
    rename: Option<bool>,
    controls: Option<bool>,
}

fn targets(roles: &[Value]) -> Value {
    let filter = |choices: &[&str]| {
        roles
            .iter()
            .filter(|grid| grid["role"].as_str().is_some_and(|role| choices.contains(&role)))
            .map(|g| g["node"].clone())
            .collect::<Vec<_>>()
    };
    json!({"faceTurn":filter(&["Face",JOINED]),"sway":filter(&["Front Hair","Back Hair","Side Hair L","Side Hair R",JOINED])})
}

// Never infer shared coverage from names or bounding boxes. Only a complete set of sibling
// parts cut from the same flat picture can opt into a common deformation field.
fn joined_parts(model: &Value, parent: u32, selected: &BTreeSet<u32>) -> Option<Vec<u32>> {
    let children = nodes::find_node(model, parent)?["children"].as_array()?;
    let mut ids = Vec::new();
    for child in children {
        let id = child["uuid"].as_u64().and_then(crate::valid_id)?;
        if selected.contains(&id) {
            let group = child.get("soul2dSplitGroup")?.as_array()?;
            if group.len() != selected.len() || group.iter().filter_map(|n| n.as_u64().and_then(crate::valid_id))
                .collect::<BTreeSet<_>>() != *selected {
                return None;
            }
            ids.push(id);
        }
    }
    (ids.len() == selected.len()).then_some(ids)
}

fn portrait_offsets(grid: &Value, turn: bool, full: bool) -> Result<[Vec<[f64; 2]>; 2], String> {
    let axis = |field: &str| -> Result<Vec<f64>, String> {
        serde_json::from_value(grid[field].clone()).map_err(|e| e.to_string())
    };
    let xs = axis("grid_axis_x")?;
    let ys = axis("grid_axis_y")?;
    if xs.len() < 3 || ys.len() < 3 {
        return Err("a split portrait needs at least two grid divisions on each axis".into());
    }
    let width = xs[xs.len()-1] - xs[0];
    let height = ys[ys.len()-1] - ys[0];
    let head = height * if full { 0.36 } else { 0.8 };
    let mut keys = [Vec::new(), Vec::new()];
    // Horizontal offsets are constant along a row. Both triangle diagonals then interpolate
    // the same field, even where one part ends halfway across another part's cell.
    for y in &ys {
        let v = ((y - ys[0]) / head).clamp(0., 1.);
        for _ in &xs {
            let shift = if turn {
                0.055 * width.min(head) * (std::f64::consts::PI * v).sin()
            } else {
                0.038 * width.min(head) * (1. - v).powi(2)
            };
            keys[0].push([-shift, 0.]);
            keys[1].push([shift, 0.]);
        }
    }
    Ok(keys)
}

impl Session {
    pub(crate) fn op_deformer_recognize(&self, request: &Value) -> Result<Value, String> {
        self.require_inx("deformer.recognize")?;
        let req: Proposal = serde_json::from_value(request.clone()).map_err(|e| format!("recognition: {e}"))?;
        self.require_illustration_provider(&req.provider)?;
        if req.op != "deformer.recognize" || !matches!(req.layout.as_str(), "bust" | "full") {
            return Err("choose layout bust or full".into());
        }
        let (regions, frame) = collect(&self.document.model, req.nodes, req.use_names.unwrap_or(true))?;
        let guesses = spatial(&regions, frame, req.layout == "full");
        let items = regions
            .iter()
            .map(|r| {
                let name = r.hint.or_else(|| guesses.get(&r.id).copied());
                let source = match (r.hint, name) {
                    (Some(_), _) => "name",
                    (_, Some(_)) => "geometry",
                    _ => "unassigned",
                };
                let record = name.and_then(identity);
                let original = nodes::find_node(&self.document.model, r.id).and_then(|n| n["name"].as_str());
                json!({"node":r.id,"original":original,"bounds":r.bounds.0,"name":name,"role":record.map(|r|r.1),
                "bone":record.map(|r|r.2),"basis":source})
            })
            .collect::<Vec<_>>();
        Ok(json!({"revision":self.revision,"provider":req.provider,"layout":req.layout,"reviewRequired":true,
            "items":items,"choices":IDENTITIES.iter().map(|r|r.0).collect::<Vec<_>>() }))
    }

    pub(crate) fn recognition_result(&self) -> Result<Value, String> {
        self.require_inx("deformer.recognition.read")?;
        let mut parts = Vec::new();
        let mut grids = Vec::new();
        walk(&self.document.model["nodes"], &mut |node| {
            if let Some((name, role, bone)) = node[IDENTITY].as_str().and_then(identity) {
                parts.push(json!({"node":node["uuid"],"name":name,"role":role,"bone":bone}));
            }
            if node["type"] == "GridDeformer" {
                if let Some(role) =
                    node[GRID_ROLE].as_str().filter(|role| *role == JOINED || deformers::HUMANOID_ROLES.iter().any(|r| r.0 == *role))
                {
                    grids.push(json!({"node":node["uuid"],"role":role}));
                }
            }
            Ok(())
        })?;
        Ok(json!({"revision":self.revision,"parts":parts,"grids":grids,"targets":targets(&grids)}))
    }

    pub(crate) fn op_deformer_accept_recognition(&mut self, request: &Value) -> Result<Value, String> {
        self.require_inx("deformer.accept_recognition")?;
        let req: Review = serde_json::from_value(request.clone()).map_err(|e| format!("recognition review: {e}"))?;
        self.require_illustration_provider(&req.provider)?;
        if req.expected_revision != self.revision {
            return Err("recognition review revision conflict".into());
        }
        if !req.reviewed
            || req.op != "deformer.accept_recognition"
            || !(1..=MAX_MESHES).contains(&req.assignments.len())
        {
            return Err("review one to 256 mesh assignments before generating deformers".into());
        }
        let mut candidate = self.document.model.clone();
        let mut roles: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut names = BTreeSet::new();
        let rename = req.rename.unwrap_or(false);
        let locked = nodes::locked_ids(&candidate);
        for a in &req.assignments {
            if !seen.insert(a.node) {
                return Err("a mesh can have only one accepted identity".into());
            }
            if locked.contains(&a.node) {
                return Err(format!("mesh {} is locked", a.node));
            }
            let (name, role, _) = identity(&a.name).ok_or("unknown reviewed mesh identity")?;
            let node = nodes::find_node(&candidate, a.node).ok_or("reviewed mesh was not found")?;
            mesh_bounds(&candidate, node, a.node)?;
            if node.get(IDENTITY).is_some() {
                return Err("mesh already has a reviewed role".into());
            }
            if rename && !names.insert(name) {
                return Err("renaming requires unique part names".into());
            }
            roles.entry(role.into()).or_default().push(a.node);
        }
        let parent = deformers::humanoid_parent(&candidate, req.parent, &roles)?;
        if locked.contains(&parent) {
            return Err(format!("parent {parent} is locked"));
        }
        if rename {
            walk(&candidate["nodes"], &mut |node| {
                let changing = node["uuid"].as_u64().and_then(crate::valid_id).is_some_and(|id| seen.contains(&id));
                if !changing && node["name"].as_str().is_some_and(|s| names.contains(s)) {
                    return Err("a chosen part name is already in use".into());
                }
                Ok(())
            })?;
        }
        for a in &req.assignments {
            let node = nodes::find_node_mut(&mut candidate, a.node).ok_or("missing mesh")?;
            node[IDENTITY] = json!(a.name);
            if rename {
                node["name"] = json!(a.name);
            }
        }
        let full = roles.contains_key("Leg L") || roles.contains_key("Leg R");
        let portrait = req.controls == Some(true) && roles.contains_key("Face")
            && ["Front Hair", "Back Hair", "Side Hair L", "Side Hair R"].iter().any(|r| roles.contains_key(*r));
        let joined = portrait.then(|| joined_parts(&candidate, parent, &seen)).flatten();
        let shared = joined.is_some();
        if let Some(ids) = joined {
            roles = BTreeMap::from([("Body".to_owned(), ids)]);
        }
        let (mut candidate, mut grids, _) = deformers::generate_humanoid(
            &candidate,
            parent,
            &roles,
            req.margin.unwrap_or(0.05),
            req.divisions.unwrap_or(if shared { 12 } else { 4 }),
        )?;
        for grid in &mut grids {
            if shared { grid["role"] = json!(JOINED); }
            let id = Self::request_id(grid, "node")?;
            nodes::find_node_mut(&mut candidate, id).ok_or("missing generated grid")?[GRID_ROLE] = grid["role"].clone();
        }
        let mut controls = Vec::new();
        if req.controls.unwrap_or(false) {
            // Stage the existing generators on private state. Failure, including a name collision,
            // cannot leave a partial tree or change the live history.
            let mut temporary = Session::from_document(self.document.with_model(candidate), 0, None, None);
            let selected = targets(&grids);
            for (key, name) in [("faceTurn", "Face::Turn X"), ("sway", "Hair::Sway")] {
                if selected[key].as_array().is_none_or(|ids| ids.is_empty()) {
                    continue;
                }
                let p = temporary.op_parameter_create(&json!({"name":name,"dimensions":1}))?;
                let op = json!({"parameter":p["uuid"],"nodes":selected[key],"axis":"x","replaceKeys":true});
                if shared {
                    let id = Self::request_id(&grids[0], "node")?;
                    temporary.key_grids_three(&op, Self::request_id(&p, "uuid")?, &[id], |grid| {
                        Ok((Value::Null, portrait_offsets(grid, key == "faceTurn", full)?))
                    })?;
                } else if key == "faceTurn" {
                    temporary.op_deformer_generate_face_turn(&op)?;
                } else {
                    temporary.op_deformer_generate_sway(&op)?;
                }
                controls.push(json!({"name":name,"parameter":p["uuid"],"nodes":selected[key]}));
            }
            if controls.is_empty() {
                return Err("controls need a face or hair target".into());
            }
            candidate = temporary.document.model.clone();
        }
        self.commit_model(candidate)?;
        let mut result = self.recognition_result()?;
        result["controls"] = json!(controls);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn portrait() -> Session {
        let mut model = crate::empty_model();
        let mesh = |id: u32, name: &str, width: f64, height: f64| {
            json!({"uuid":id,"type":"Part","enabled":true,"name":name,
                "mesh":{"verts":[0.,0.,width,0.,0.,height,width,height],
                    "uvs":[0.,0.,1.,0.,0.,1.,1.,1.],"indices":[0,1,2,2,1,3],"origin":[0.,0.]}})
        };
        model["nodes"]["children"] = json!([
            mesh(2,"顔",80.,80.),mesh(3,"前髪",86.,24.),
            {"name":"Destination","uuid":4,"type":"Node","enabled":true}
        ]);
        Session::from_document(crate::Document::new(model), 0, None, None)
    }

    fn review(revision: u64) -> Value {
        json!({"op":"deformer.accept_recognition","provider":"local-v1","expectedRevision":revision,
            "reviewed":true,"controls":true,"rename":true,
            "assignments":[{"node":2,"name":"Head"},{"node":3,"name":"HairFront"}]})
    }

    #[test]
    fn fitting_respects_group_opacity_visibility_and_tied_layer_order() {
        let mut session = portrait();
        let mut model = session.document.model.clone();
        let layers = model["nodes"]["children"].take();
        model["nodes"]["children"] = json!([{"uuid":8,"type":"DynamicComposite","name":"Foreground",
            "enabled":true,"opacity":0.5,"children":layers}]);
        session = Session::from_document(crate::Document::new(model.clone()), 0, None, None);
        session.set_local_illustration_provider(true);
        let mut request = review(0);
        request["assignments"] = json!([{"node":2,"name":"Head"}]);
        for (field, value) in [("parent", 1), ("divisions", 1)] {
            let mut bad = request.clone();
            bad[field] = json!(value);
            assert!(session.op_deformer_accept_recognition(&bad).is_err(), "{bad}");
            assert_eq!(session.document.model, model);
            assert_eq!(session.revision, 0);
        }
        let result = session.op_deformer_accept_recognition(&request).unwrap();
        let group = nodes::find_node(&session.document.model, 8).unwrap();
        assert_eq!(group["opacity"], 0.5);
        assert_eq!(group["children"][0]["uuid"], result["grids"][0]["node"]);
        assert_eq!(group["children"][1]["uuid"], 3);
        assert!(nodes::find_node(&session.document.model, 2).is_some());
        assert_eq!(session.handle_request(&json!({"op":"undo"}))["succeeded"], true);
        assert_eq!(session.document.model, model);
    }

    #[test]
    fn explicit_host_grant_and_review_are_required_at_both_stages() {
        let mut s = portrait();
        let inspect = json!({"op":"deformer.recognize","provider":"local-v1","layout":"bust"});
        let original = s.document.model.clone();
        assert!(s.op_deformer_recognize(&inspect).is_err());
        s.set_local_illustration_provider(true);
        let proposal = s.op_deformer_recognize(&inspect).unwrap();
        assert_eq!(proposal["items"][0]["basis"], "name");
        assert_eq!(proposal["items"][0]["name"], "Head");
        assert_eq!(proposal["items"][1]["name"], "HairFront");
        let mut wrong = inspect;
        wrong["nodes"] = json!([2, 2]);
        assert!(s.op_deformer_recognize(&wrong).is_err());
        wrong["nodes"] = json!([4]);
        assert!(s.op_deformer_recognize(&wrong).is_err());
        wrong["nodes"] = json!([42]);
        assert!(s.op_deformer_recognize(&wrong).is_err());
        s.set_local_illustration_provider(false);
        assert!(s.op_deformer_accept_recognition(&review(0)).is_err());
        s.set_local_illustration_provider(true);
        for (key, value) in [
            ("provider", json!("remote")),
            ("reviewed", json!(false)),
            ("expectedRevision", json!(1)),
            ("divisions", json!(0)),
            ("margin", json!(-1)),
            ("consent", json!(true)),
            ("assignments", json!([{"node":2,"name":"Eyes"}])),
            ("assignments", json!([{"node":2,"name":"Head"},{"node":3,"name":"Head"}])),
            ("assignments", json!([{"node":2,"name":"Chest"}])),
        ] {
            let mut request = review(0);
            request[key] = value;
            assert!(s.op_deformer_accept_recognition(&request).is_err(), "{key}");
        }
        assert_eq!(s.document.model, original);
        assert_eq!(s.revision, 0);
        let result = s.handle_request(&review(0));
        assert_eq!(result["succeeded"], true, "{result}");
        assert_eq!(result["result"]["controls"].as_array().unwrap().len(), 2);
        assert!(s.op_deformer_accept_recognition(&review(1)).is_err());
        assert_eq!(s.revision, 1);
        assert_eq!(s.handle_request(&json!({"op":"undo"}))["succeeded"], true);
        assert_eq!(s.document.model, original);
        assert_eq!(s.handle_request(&json!({"op":"redo"}))["succeeded"], true);
        s.set_local_illustration_provider(false);
        assert_eq!(s.recognition_result().unwrap()["parts"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn locked_destinations_sources_and_late_parameter_collisions_are_atomic() {
        for (edit, expected) in [
            (json!({"op":"node.lock.set","nodes":[4],"locked":true}), "locked"),
            (json!({"op":"node.lock.set","nodes":[2],"locked":true}), "locked"),
            (json!({"op":"parameter.create","dimensions":1,"name":"Hair::Sway"}), "Name already taken"),
        ] {
            let mut s = portrait();
            s.set_local_illustration_provider(true);
            let changed = s.handle_request(&edit);
            assert_eq!(changed["succeeded"], true, "{changed}");
            let original = s.document.model.clone();
            let mut request = review(1);
            request["parent"] = json!(4);
            let message = s.op_deformer_accept_recognition(&request).unwrap_err();
            assert!(message.contains(expected), "{message}");
            assert_eq!(s.document.model, original);
            assert_eq!(s.revision, 1);
        }
    }
}
