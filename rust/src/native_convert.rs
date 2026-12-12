//! Bake the native preview into editable INX keys. A control either drives the sampled bindings directly
//! or feeds one axis of a linked grid. All samples use the default pose for the remaining controls.
//! The report records skipped combinations and features that no longer have their own editable objects.

use crate::animation_bake::MAX_BAKE_KEYS;
use crate::model_import::Texture;
use crate::native_scene::NativeScene;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Converted {
    pub model: Value,
    pub textures: Vec<Texture>,
    pub report: Value,
    /// The INX parameter of each native parameter ID, for the CAN3 lanes.
    pub parameter_uuids: BTreeMap<String, u32>,
    /// The default value of each native parameter, the base a CAN3 scene is sampled over.
    pub defaults: BTreeMap<String, f64>,
    /// The first UUID no node or converted parameter uses, for the parameters the CAN3 Part lanes add.
    pub next_id: u32,
}

struct Posed {
    vertices: Vec<f64>,
    zsort: f64,
    opacity: f64,
    tint: [f64; 3],
    screen: [f64; 3],
}

const TINT: [&str; 3] = ["tint.r", "tint.g", "tint.b"];
const SCREEN: [&str; 3] = ["screenTint.r", "screenTint.g", "screenTint.b"];

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Factor {
    Opacity,
    Tint(usize),
}

impl Factor {
    fn value(self, pose: &Posed) -> f64 {
        match self {
            Self::Opacity => pose.opacity,
            Self::Tint(index) => pose.tint[index],
        }
    }

    fn channel(self) -> &'static str {
        match self {
            Self::Opacity => "opacity",
            Self::Tint(index) => TINT[index],
        }
    }
}

struct FactorSamples {
    parameter: usize,
    rows: usize,
    values: Vec<f64>,
}

/// Two normalized axis points this close are one key.
const KEY_EPSILON: f64 = 1e-9;

#[derive(Clone)]
struct Axis {
    id: String,
    points: Vec<f64>,
    min: f64,
    max: f64,
    default: f64,
    repeat: bool,
}

impl Axis {
    fn values(&self) -> Vec<f64> {
        self.points.iter().map(|&point| self.min + point * (self.max - self.min)).collect()
    }

    fn with_midpoints(&self) -> Self {
        let mut axis = self.clone();
        let mut points = Vec::with_capacity(self.points.len() * 2 - 1);
        for span in self.points.windows(2) {
            points.push(span[0]);
            let mid = (span[0] + span[1]) * 0.5;
            if mid - span[0] >= KEY_EPSILON && span[1] - mid >= KEY_EPSILON {
                points.push(mid);
            }
        }
        points.push(1.0);
        axis.points = points;
        axis
    }
}

struct SampleGrid {
    parameter: usize,
    x: Axis,
    y: Option<Axis>,
}

const MAX_GRID_SCALARS: usize = 5_000_000;
const MAX_POSES: usize = 4096;
const MAX_EVALUATED_SCALARS: usize = 100 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum AxisSampling {
    Independent,
    Linked(usize),
}

impl AxisSampling {
    pub(crate) fn parse(request: &Value, default_linked: bool) -> Result<Self, String> {
        let linked = match request.get("combineAxes") {
            Some(value) => value.as_bool().ok_or("combineAxes must be a boolean")?,
            None => default_linked,
        };
        match (linked, request.get("gridSubdivisions")) {
            (false, None) => Ok(Self::Independent),
            (false, Some(_)) => Err("gridSubdivisions requires combineAxes:true".into()),
            (true, None) => Ok(Self::Linked(2)),
            (true, Some(value)) => match value.as_u64() {
                Some(n @ (1 | 2 | 4)) => Ok(Self::Linked(n as usize)),
                _ => Err("gridSubdivisions must be 1, 2 or 4".into()),
            },
        }
    }
}

fn axis(parameter: &Value, keys: &BTreeMap<String, Vec<f64>>) -> Result<Axis, String> {
    let id = parameter_id(parameter)?;
    let (min, max) = (number(parameter, "minimum")?, number(parameter, "maximum")?);
    let default = number(parameter, "default")?;
    let span = max - min;
    let mut points = vec![0.0, 1.0];
    if span > 0.0 {
        let normalize = |value: f64| ((value - min) / span).clamp(0.0, 1.0);
        points.push(normalize(default));
        points.extend(keys.get(&id).into_iter().flatten().map(|key| normalize(*key)));
        points.sort_by(f64::total_cmp);
        points.dedup_by(|later, earlier| (*later - *earlier).abs() < KEY_EPSILON);
        *points.last_mut().unwrap() = 1.0;
    }
    if points.len() > crate::binding_grid::MAX_AXIS_POINTS {
        return Err(format!("parameter {id:?} exceeds the editable INX axis size"));
    }
    Ok(Axis { id, points, min, max, default, repeat: parameter["repeat"] == true })
}

fn source_pairs(sources: &[Value]) -> Vec<[String; 2]> {
    let mut counts = BTreeMap::new();
    for source in sources {
        let Some([a, b]) = source["grid"]["axes"].as_array().map(Vec::as_slice) else { continue };
        let (Some(a), Some(b)) = (a["parameterId"].as_str(), b["parameterId"].as_str()) else { continue };
        let mut pair = [a.to_owned(), b.to_owned()];
        pair.sort();
        *counts.entry(pair).or_insert(0usize) += 1;
    }
    let mut ranked: Vec<_> = counts.into_iter().collect();
    ranked.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    ranked.into_iter().map(|(pair, _)| pair).collect()
}

fn binding_from_cells(node: u32, channel: &str, rows: usize, mut cells: impl ExactSizeIterator<Item = Value>) -> Value {
    let columns = cells.len() / rows;
    let values = (0..columns).map(|_| Value::Array(cells.by_ref().take(rows).collect())).collect();
    let mut binding = json!({
        "node": node, "param_name": channel, "interpolate_mode": "Linear",
        "isSet": vec![vec![true; rows]; columns],
    });
    binding["values"] = Value::Array(values);
    binding
}

pub(crate) fn to_inx(scene: &NativeScene, sampling: AxisSampling) -> Result<Converted, String> {
    let parameters = scene.parameters();
    let sources = scene.source()["sources"].as_array().ok_or("native sources are missing")?;
    let keys = parameter_keys(sources)?;
    let axes = parameters.iter().map(|p| axis(p, &keys)).collect::<Result<Vec<_>, _>>()?;
    let defaults: BTreeMap<_, _> = axes.iter().map(|a| (a.id.clone(), a.default)).collect();
    if defaults.len() != axes.len() {
        return Err("each converted parameter needs a unique ID".into());
    }
    let (base, mut warnings) = scene.render_model_with_parts(&defaults, &BTreeMap::new())?;
    let mut nodes = base["nodes"].clone();
    complete_node(&mut nodes, "Root")?;
    let base_parts = posed_parts(&nodes)?;
    let mut next_id = fresh_id(&nodes)?;
    let count = u32::try_from(axes.len() + axes.len() / 2).map_err(|_| "too many native parameters")?;
    next_id.checked_add(count).ok_or("no unused INX parameter UUID remains")?;
    let mut inx_parameters = Vec::with_capacity(axes.len());
    let mut parameter_uuids = BTreeMap::new();
    let mut free = BTreeMap::new();
    for (index, (a, parameter)) in axes.iter().zip(parameters).enumerate() {
        if a.max > a.min {
            free.insert(a.id.clone(), index);
        } else {
            warnings.push(format!("parameter {:?} has an empty range; its keys are not converted", a.id));
        }
        parameter_uuids.insert(a.id.clone(), next_id);
        let name = parameter["name"].as_str().filter(|name| !name.is_empty()).unwrap_or(&a.id);
        inx_parameters.push(json!({
            "uuid":next_id, "name":name, "is_vec2":false, "min":[a.min, 0.0], "max":[a.max, 0.0],
            "defaults":[a.default, 0.0], "axis_points":[a.points, [0.0]], "repeat":a.repeat,
            "merge_mode":"Additive", "bindings":[],
        }));
        next_id += 1;
    }

    let scalars = base_parts.values().map(|part| part.vertices.len() + 2 + TINT.len() + SCREEN.len()).sum::<usize>().max(1);
    let mut poses: usize = free.values().map(|&i| axes[i].points.len()).sum();
    let max_poses = MAX_POSES.min(MAX_EVALUATED_SCALARS / scalars);
    let mut grids = Vec::new();
    let mut linked = Vec::new();
    let mut skipped = Vec::new();
    let requested = match sampling {
        AxisSampling::Independent => 0,
        AxisSampling::Linked(n) => n,
    };
    let mut pairs = Vec::new();
    // Reserve room for every eligible authored grid before inserting any intermediate samples.
    let fits = |a: &Axis, b: &Axis, other_poses: usize| {
        let cells = a.points.len() * b.points.len();
        cells <= MAX_GRID_SCALARS / scalars && other_poses + cells <= max_poses
            && a.points.len().max(b.points.len()) <= crate::binding_grid::MAX_AXIS_POINTS
    };
    for pair in source_pairs(sources) {
        let [x_id, y_id] = &pair;
        let (Some(&i), Some(&j)) = (free.get(x_id), free.get(y_id)) else {
            skipped.push(pair);
            continue;
        };
        let (x, y) = (&axes[i], &axes[j]);
        if requested == 0 || i == j || x.repeat || y.repeat {
            skipped.push(pair);
            continue;
        }
        let other = poses - x.points.len() - y.points.len();
        if !fits(x, y, other) {
            skipped.push(pair);
            continue;
        }
        poses = other + x.points.len() * y.points.len();
        free.remove(x_id);
        free.remove(y_id);
        pairs.push((i, j, x.clone(), y.clone(), 1));
    }
    for density in [2, 4] {
        if density > requested { break; }
        for (_, _, gx, gy, current) in &mut pairs {
            if *current * 2 != density { continue; }
            let other = poses - gx.points.len() * gy.points.len();
            let (x, y) = (gx.with_midpoints(), gy.with_midpoints());
            if fits(&x, &y, other) {
                poses = other + x.points.len() * y.points.len();
                (*gx, *gy, *current) = (x, y, density);
            }
        }
    }
    for (i, j, gx, gy, subdivisions) in pairs {
        let (x, y) = (&axes[i], &axes[j]);
        let (x_id, y_id) = (&x.id, &y.id);
        if subdivisions < requested {
            warnings.push(format!(
                "grid {x_id} × {y_id} uses {subdivisions} subdivisions instead of {requested} within sampling limits"
            ));
        }
        for (driver, axis, channel) in [(i, x, "X"), (j, y, "Y")] {
            inx_parameters[driver]["bindings"] = json!([value_binding(next_id, channel, &axis.values())]);
        }
        let index = inx_parameters.len();
        inx_parameters.push(json!({
            "uuid":next_id, "name":format!("{x_id} × {y_id}"), "is_vec2":true,
            "min":[gx.min, gy.min], "max":[gx.max, gy.max], "defaults":[gx.default, gy.default],
            "axis_points":[gx.points, gy.points], "repeat":false, "merge_mode":"Additive", "bindings":[],
        }));
        linked.push(json!({"axes":[x_id,y_id],"parameter":next_id,"size":[gx.points.len(),gy.points.len()],
            "subdivisions":subdivisions}));
        grids.push(SampleGrid { parameter:index, x:gx, y:Some(gy) });
        next_id += 1;
    }
    grids.extend(free.into_values().map(|i| SampleGrid { parameter:i, x:axes[i].clone(), y:None }));
    if poses > max_poses {
        return Err(format!("native conversion needs {poses} poses, exceeding the sampling limit of {max_poses} for this mesh"));
    }
    let mut remaining = MAX_GRID_SCALARS;
    let mut factors: BTreeMap<(u32, Factor), Vec<FactorSamples>> = BTreeMap::new();
    for SampleGrid { parameter, x, y } in grids {
        let xs = x.values();
        let ys = y.as_ref().map(Axis::values).unwrap_or_else(|| vec![0.0]);
        let rows = ys.len();
        let samples = xs.len() * rows;
        if samples > MAX_GRID_SCALARS / scalars {
            return Err(format!("the sampled grid for {:?} exceeds {MAX_GRID_SCALARS} scalar values", x.id));
        }
        let mut cells: BTreeMap<u32, Vec<Posed>> = BTreeMap::new();
        let mut values = defaults.clone();
        for vx in xs {
            values.insert(x.id.clone(), vx);
            for &vy in &ys {
                if let Some(y) = &y { values.insert(y.id.clone(), vy); }
                let (model, notes) = scene.render_model_with_parts(&values, &BTreeMap::new())?;
                for note in notes {
                    if !warnings.contains(&note) { warnings.push(note); }
                }
                let parts = posed_parts(&model["nodes"])?;
                if parts.keys().ne(base_parts.keys()) {
                    return Err(format!("the set of drawn nodes changes along {:?}", x.id));
                }
                for (node, posed) in parts {
                    let rest = &base_parts[&node];
                    if rest.vertices.len() != posed.vertices.len() {
                        return Err(format!("node {node} changes its vertex count along {:?}", x.id));
                    }
                    cells.entry(node).or_default().push(posed);
                }
            }
        }
        let mut consume = |count| -> Result<(), String> {
            remaining = remaining.checked_sub(count).ok_or_else(||
                format!("native conversion exceeds {MAX_GRID_SCALARS} stored binding components"))?;
            Ok(())
        };
        let bindings = inx_parameters[parameter]["bindings"].as_array_mut().ok_or("missing INX bindings")?;
        for (node, samples_at_node) in cells {
            let rest = &base_parts[&node];
            let changed = |a: f64, b: f64| (a - b).abs() > KEY_EPSILON;
            for factor in [Factor::Opacity, Factor::Tint(0), Factor::Tint(1), Factor::Tint(2)] {
                let base = factor.value(rest);
                if samples_at_node.iter().any(|pose| changed(factor.value(pose), base)) {
                    consume(samples)?;
                    let values = samples_at_node.iter().map(|pose| factor.value(pose)).collect();
                    factors.entry((node, factor)).or_default().push(FactorSamples { parameter, rows, values });
                }
            }
            let mut offset_binding = |channel: &str, delta: &dyn Fn(&Posed) -> f64| -> Result<(), String> {
                if samples_at_node.iter().any(|pose| delta(pose).abs() > KEY_EPSILON) {
                    consume(samples)?;
                    let values = samples_at_node.iter().map(|pose| Value::from(delta(pose)));
                    bindings.push(binding_from_cells(node, channel, rows, values));
                }
                Ok(())
            };
            offset_binding("zSort", &|pose| pose.zsort - rest.zsort)?;
            for (i, channel) in SCREEN.iter().enumerate() {
                offset_binding(channel, &|pose| pose.screen[i] - rest.screen[i])?;
            }
            if samples_at_node.iter().any(|pose| pose.vertices.iter().zip(&rest.vertices).any(|(&a, &b)| changed(a, b))) {
                consume(samples * rest.vertices.len())?;
                let values = samples_at_node.into_iter().map(|pose| {
                    let vertices = pose.vertices.chunks_exact(2).zip(rest.vertices.chunks_exact(2));
                    Value::Array(vertices.map(|(a, b)| json!([a[0] - b[0], a[1] - b[1]])).collect())
                });
                bindings.push(binding_from_cells(node, "deform", rows, values));
            }
        }
    }

    let mut model = json!({
        "meta": {"name": scene.source()["name"].as_str().unwrap_or(""), "version": "1.0-alpha"},
        "physics": {},
        "nodes": nodes,
        "param": inx_parameters,
        "automation": [],
        "animations": {},
    });
    // A single driver can store absolute values. Independent drivers need a nonzero denominator
    // to express each pose as a multiplier relative to the same rest value.
    let mut opacity_key_changes = 0;
    let mut tint_key_changes = 0;
    for ((node, factor), changes) in factors {
        let rest = factor.value(&base_parts[&node]);
        let scale = if changes.len() == 1 {
            let target = crate::nodes::find_node_mut(&mut model, node).ok_or("render node is missing")?;
            match factor {
                Factor::Opacity => target["opacity"] = json!(1.0),
                Factor::Tint(i) => target["tint"][i] = json!(1.0),
            }
            1.0
        } else if rest.abs() > KEY_EPSILON {
            rest
        } else {
            match factor {
                Factor::Opacity => opacity_key_changes += changes.len(),
                Factor::Tint(_) => tint_key_changes += changes.len(),
            }
            continue;
        };
        for FactorSamples { parameter, rows, values } in changes {
            let bindings = model["param"][parameter]["bindings"].as_array_mut().ok_or("INX bindings are not an array")?;
            let values = values.into_iter().map(|value| Value::from(value / scale));
            bindings.push(binding_from_cells(node, factor.channel(), rows, values));
        }
    }
    let textures = scene
        .textures()
        .iter()
        .map(|blob| Texture { tag: blob.tag, data: blob.data.clone() })
        .collect();
    let mut report = report(sources, &model, parameters.len(), count_bindings(&model, "deform"), opacity_key_changes, &warnings)?;
    report["colorBindings"] = json!(TINT.iter().chain(&SCREEN).map(|name| count_bindings(&model, name)).sum::<usize>());
    report["notConverted"]["tintKeyChanges"] = json!(tint_key_changes);
    report["baked"]["linkedGrids"] = Value::Array(linked);
    report["baked"]["sampledPoses"] = json!(poses);
    report["notConverted"]["unpairedAxes"] = json!(skipped);
    report["notConverted"]["higherOrderSources"] = json!(sources.iter()
        .filter(|source| source["grid"]["axes"].as_array().is_some_and(|axes| axes.len() > 2)).count());
    Ok(Converted { model, textures, report, parameter_uuids, defaults, next_id })
}

/// One CAN3 scene sampled at every frame: the parameter columns and, per Part GUID, the opacity columns
/// (NaN where no curve writes the Part).
struct Clip {
    name: String,
    guid: String,
    frames: i64,
    timestep: f32,
    columns: BTreeMap<String, Vec<f64>>,
    part_columns: BTreeMap<String, Vec<f64>>,
}

// A short XML track can request a very long scene. Bound work and allocations before expanding it.
struct AnimationBudget {
    work: usize,
    values: usize,
    keys: usize,
}

impl AnimationBudget {
    fn new() -> Self {
        Self { work: MAX_EVALUATED_SCALARS, values: MAX_GRID_SCALARS, keys: MAX_BAKE_KEYS as usize }
    }

    fn scene(&mut self, frames: usize, per_frame: usize) -> Result<(), String> {
        self.work = self.work.checked_sub(frames.saturating_mul(per_frame.max(1)))
            .ok_or_else(|| format!("CAN3 conversion exceeds {MAX_EVALUATED_SCALARS} evaluation steps"))?;
        Ok(())
    }

    fn record(
        &mut self, columns: &mut BTreeMap<String, Vec<f64>>, id: String, frame: usize, frames: usize,
        value: f64, default: f64,
    ) -> Result<(), String> {
        use std::collections::btree_map::Entry;
        let column = match columns.entry(id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                self.values = self.values.checked_sub(frames)
                    .ok_or_else(|| format!("CAN3 conversion exceeds {MAX_GRID_SCALARS} sampled values"))?;
                entry.insert(vec![default; frames])
            }
        };
        column[frame] = value;
        Ok(())
    }
}

impl Converted {
    pub(crate) fn with_animation(
        mut self, animation: &Value, resource: Option<&str>, scene: &NativeScene, runtime: bool,
    ) -> Result<Self, String> {
        let direction = if runtime { "model3+CAN3 -> INX" } else { "CMO3+CAN3 -> INX" };
        let mut model = std::mem::take(&mut self.model);
        let clips = add_can3_animations(&mut model, animation, resource, scene, &self, direction)?;
        self.model = model;
        self.report["notConverted"]["can3Animations"] = json!(clips["scenes"] == 0);
        self.report["animations"] = clips;
        Ok(self)
    }
}

/// Adds one INX animation per scene of a CAN3 that drives the converted model: the scene is sampled at every
/// frame with the CAN3 player, so the lanes are frame-exact Linear keyframes and the Bezier handles are baked.
/// A Part with opacity curves becomes a 0..1 parameter (see `part_opacity_parameters`) that the scene drives with
/// one lane; a Part that fades no node cannot be a parameter and is counted as not converted.
/// Returns the animation report.
fn add_can3_animations(
    model: &mut Value,
    animation: &Value,
    resource_guid: Option<&str>,
    scene: &NativeScene,
    converted: &Converted,
    direction: &str,
) -> Result<Value, String> {
    let resource = crate::native_playback::select_resource(animation, resource_guid)?;
    let scenes = animation["scenes"].as_array().ok_or("animation scenes are missing")?;
    let bindings = crate::animation_source::bindings(animation, scene.source(), &resource)?;
    let mut sampler = crate::native_playback::Sampler::from_bindings(animation, &resource, &bindings)?;
    let mut ranges = BTreeMap::new();
    for parameter in scene.parameters() {
        let (min, max) = (number(parameter, "minimum")?, number(parameter, "maximum")?);
        ranges.insert(parameter_id(parameter)?, (min, max, parameter["repeat"] == true));
    }
    let mut budget = AnimationBudget::new();
    let mut skipped = Vec::new();
    let mut other_tracks = Vec::new();
    let mut clips = Vec::new();
    let mut part_guids = BTreeSet::new();
    let mut known_can3_tracks = Vec::new();
    let mut scene_settings = Vec::new();
    for clip in scenes {
        let guid = clip["guid"].as_str().ok_or("animation scene has no GUID")?;
        let name = clip["name"].as_str().filter(|name| !name.trim().is_empty())
            .unwrap_or(if guid.trim().is_empty() { "Scene" } else { guid });
        if clip.get("loop").is_some() || clip.get("tag").is_some() {
            scene_settings.push(json!({"sceneGuid":guid, "sceneName":clip["name"], "loop":clip["loop"], "tag":clip["tag"]}));
        }
        for (field, feature) in [
            ("imageTracks", "CAN3.imageTracks"),
            ("soundTracks", "CAN3.soundTracks"),
            ("guideTracks", "CAN3.guideTracks"),
        ] {
            for track in clip[field].as_array().into_iter().flatten() {
                known_can3_tracks.push(json!({
                    "feature": feature,
                    "direction": direction,
                    "owner": {
                        "sceneGuid": guid, "sceneName": clip["name"],
                        "trackGuid": track["guid"], "trackName": track["name"],
                        "resourceGuid": track["resourceGuid"],
                    },
                }));
            }
        }
        let frames = clip["durationFrames"].as_i64().ok_or("animation durationFrames must be an integer")?;
        let fps = clip["fps"].as_f64().filter(|fps| *fps > 0.0).ok_or("animation FPS must be positive")?;
        let mut drives_model = false;
        let mut keyed = BTreeSet::new();
        let mut work = scenes.len() + converted.defaults.len();
        for track in clip["tracks"].as_array().into_iter().flatten() {
            work += 1;
            if track["resourceGuid"].as_str() != Some(resource.as_str()) {
                other_tracks.push(json!({"sceneGuid":guid, "trackGuid":track["guid"], "resourceGuid":track["resourceGuid"]}));
                continue;
            }
            drives_model = true;
            for curve in track["parameterCurves"].as_array().into_iter().flatten() {
                if curve["points"].as_array().is_some_and(|points| !points.is_empty()) {
                    keyed.insert(curve["parameterId"].as_str().ok_or("animation curve parameter ID is missing")?);
                }
            }
            for field in ["parameterCurves", "partOpacityCurves", "legacyPartOpacityCurves", "underscorePartOpacityCurves"] {
                work += track[field].as_array().map_or(0, Vec::len);
            }
        }
        if frames < 1 || frames > crate::animation::MAX_ANIMATION_LENGTH || !drives_model {
            skipped.push(json!({"scene": name, "frames": frames, "drivesModel": drives_model}));
            continue;
        }
        let timestep = (1.0 / fps) as f32;
        crate::animation::validate_animation_header(&json!({"length":frames,"timestep":timestep}))?;
        let mut columns: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        let mut part_columns: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        budget.scene(frames as usize, work)?;
        for frame in 0..frames as usize {
            let sampled = crate::native_playback::sample_bound(&mut sampler, guid, frame as f64, &converted.defaults)?;
            for (id, value) in sampled.values {
                // A keyed rest pose is still editable. Unkeyed defaults need no lane.
                if !keyed.contains(id.as_str()) { continue; }
                let &(min, max, repeat) = ranges.get(&id).ok_or("animation parameter range is missing")?;
                let value = crate::native_range_value(value, min, max, repeat);
                let default = converted.defaults.get(&id).copied().unwrap_or(0.0);
                budget.record(&mut columns, id, frame, frames as usize, value, default)?;
            }
            for (part, value) in sampled.part_opacities {
                budget.record(&mut part_columns, part, frame, frames as usize, value, f64::NAN)?;
            }
        }
        part_guids.extend(part_columns.keys().cloned());
        clips.push(Clip { name: name.to_owned(), guid: guid.to_owned(), frames, timestep, columns, part_columns });
    }
    let part_parameters = part_opacity_parameters(model, scene, converted, &part_guids)?;
    let animations = model
        .as_object_mut()
        .ok_or("INX model is not an object")?
        .entry("animations")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("INX animations are not an object")?;
    let (mut lanes_written, mut keyframes_written) = (0usize, 0usize);
    let (mut part_lanes, mut part_not_converted) = (0usize, 0usize);
    let mut unknown_parameters = BTreeMap::new();
    for clip in clips {
        let mut lanes = Vec::new();
        for (id, values) in &clip.columns {
            let Some(uuid) = converted.parameter_uuids.get(id) else {
                *unknown_parameters.entry(id.clone()).or_insert(0usize) += 1;
                continue;
            };
            lanes.push(lane(*uuid, values, &mut budget)?);
        }
        let parameter_lanes = lanes.len();
        for (part, values) in &clip.part_columns {
            let Some((uuid, part_rest)) = part_parameters.get(part) else {
                part_not_converted += 1;
                continue;
            };
            let filled: Vec<f64> =
                values.iter().map(|value| if value.is_nan() { *part_rest } else { *value }).collect();
            lanes.push(lane(*uuid, &filled, &mut budget)?);
        }
        part_lanes += lanes.len() - parameter_lanes;
        keyframes_written += lanes.iter().map(|lane| lane["keyframes"].as_array().map_or(0, Vec::len)).sum::<usize>();
        lanes_written += lanes.len();
        let mut key = clip.name.clone();
        if animations.contains_key(&key) {
            key = format!("{} ({})", clip.name, clip.guid);
            while animations.contains_key(&key) {
                key.push_str(" (copy)");
            }
        }
        animations.insert(key, json!({
            "length": clip.frames, "timestep": clip.timestep, "additive": false, "animationWeight": 1.0,
            "leadIn": -1, "leadOut": -1, "lanes": lanes,
        }));
    }
    Ok(json!({
        "resourceGuid": resource,
        "direction": direction,
        "scenes": scenes.len() - skipped.len(),
        "lanes": lanes_written,
        "keyframes": keyframes_written,
        "partOpacityParameters": part_parameters.len(),
        "partOpacityLanes": part_lanes,
        "sampledValues": MAX_GRID_SCALARS - budget.values,
        "evaluationSteps": MAX_EVALUATED_SCALARS - budget.work,
        "skippedScenes": skipped,
        "notConverted": {
            "partOpacityLanes": part_not_converted, "curvesOfUnknownParameters": unknown_parameters,
            "knownCan3Tracks": known_can3_tracks,
            "sceneSettings": scene_settings,
            "unboundLegacyPartCurves": bindings["unboundLegacyPartCurves"],
            "unboundUnderscorePartCurves": bindings["unboundUnderscorePartCurves"],
            "otherModelTracks": other_tracks,
            "uninspected": ["formAnimation", "controllers", "events", "unknownXml"],
        },
        "bezierHandles": "baked into frame-exact Linear keyframes",
    }))
}

/// Keep both ends of each constant run at the player's precision, including a keyed rest pose.
fn lane(uuid: u32, values: &[f64], budget: &mut AnimationBudget) -> Result<Value, String> {
    if values.iter().any(|value| !(*value as f32).is_finite()) {
        return Err("CAN3 lane value is outside the INX playback range".into());
    }
    let keyframes: Vec<Value> = values
        .iter()
        .enumerate()
        .filter(|(frame, value)| {
            let differs = |other: Option<&f64>| other.is_none_or(|other| *other as f32 != **value as f32);
            differs(values.get(frame.wrapping_sub(1))) || differs(values.get(frame + 1))
        })
        .map(|(frame, value)| {
            budget.keys = budget.keys.checked_sub(1)
                .ok_or_else(|| format!("CAN3 conversion exceeds {MAX_BAKE_KEYS} baked keys"))?;
            Ok(json!({"frame": frame, "value": value, "tension": 0.5}))
        })
        .collect::<Result<_, String>>()?;
    Ok(json!({"uuid": uuid, "target": 0, "interpolation": "Linear", "merge_mode": "Forced", "keyframes": keyframes}))
}

/// A one-channel Linear binding with one value per axis point.
fn value_binding(node: u32, channel: &str, values: &[f64]) -> Value {
    binding_from_cells(node, channel, 1, values.iter().copied().map(Value::from))
}

/// Every binding of every parameter of `model`.
fn all_bindings(model: &Value) -> impl Iterator<Item = &Value> {
    model["param"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|parameter| parameter["bindings"].as_array().into_iter().flatten())
}

fn count_bindings(model: &Value, channel: &str) -> usize {
    all_bindings(model).filter(|binding| binding["param_name"] == channel).count()
}

/// True when some parameter already binds the opacity of `node`.
fn has_opacity_binding(model: &Value, node: u32) -> bool {
    all_bindings(model)
        .any(|binding| binding["param_name"] == "opacity" && binding["node"].as_u64() == Some(u64::from(node)))
}

/// Adds one 0..1 parameter per Part GUID of `parts` that fades at least one drawn node, and returns its UUID and
/// default by GUID. The parameter value is the Part opacity that the CAN3 player gives the Part: the player
/// replaces the Part's form opacity with it, so a node under the Part draws at `value * k`, where `k` is the node
/// opacity with the Part at 1. That is linear in the value, so the axis points are 0 and 1 and the opacity
/// binding values are `0` and a factor, exact at every value. The default is the Part's own form opacity at the
/// default pose, `o_default / k`.
///
/// Every pass keeps one invariant: the tree opacity times every opacity binding at the defaults is the node
/// opacity at the default pose (`o_default`). A node without an opacity binding gets the tree opacity `k` and the
/// factor 1; a node with one keeps its tree opacity and gets the factor `k / o_default`, which is 1 at the
/// parameter default. A Part is left out (so the caller counts its lanes as not converted) when no node it fades is
/// drawn at the default pose, or when a node with an opacity binding is drawn at opacity 0 there. The nodes are
/// decided before any is changed, and each parameter is added before the next Part is looked at, so the scan for
/// existing bindings sees the parameters of earlier (for instance ancestor) Parts.
fn part_opacity_parameters(
    model: &mut Value,
    scene: &NativeScene,
    converted: &Converted,
    parts: &BTreeSet<String>,
) -> Result<BTreeMap<String, (u32, f64)>, String> {
    let mut made = BTreeMap::new();
    if parts.is_empty() {
        return Ok(made);
    }
    let render = |overrides: &BTreeMap<String, f64>| -> Result<BTreeMap<u32, Posed>, String> {
        let (rendered, _) = scene.render_model_with_parts(&converted.defaults, overrides)?;
        posed_parts(&rendered["nodes"])
    };
    let rest = render(&BTreeMap::new())?;
    let mut next_id = converted.next_id;
    for guid in parts {
        let full = render(&BTreeMap::from([(guid.clone(), 1.0)]))?;
        let hidden = render(&BTreeMap::from([(guid.clone(), 0.0)]))?;
        // (node, opacity with the Part at 1, opacity at the default pose) of every node the Part fades.
        let mut affected = Vec::new();
        for (node, at_one) in &full {
            let (Some(at_rest), Some(at_zero)) = (rest.get(node), hidden.get(node)) else {
                return Err(format!("node {node} is drawn with a part opacity but not at the default pose"));
            };
            if at_one.opacity > at_zero.opacity + KEY_EPSILON {
                affected.push((*node, at_one.opacity, at_rest.opacity));
            }
        }
        let Some(&(_, first_full, first_rest)) = affected.first() else { continue };
        let part_rest = (first_rest / first_full).clamp(0.0, 1.0);
        let plan: Option<Vec<(u32, f64, Option<f64>)>> = affected
            .iter()
            .map(|&(node, at_one, at_rest)| {
                if has_opacity_binding(model, node) {
                    (at_rest > KEY_EPSILON).then(|| (node, at_one / at_rest, None))
                } else {
                    Some((node, 1.0, Some(at_one)))
                }
            })
            .collect();
        let Some(plan) = plan else { continue };
        let mut bindings = Vec::new();
        for (node, factor, rebase) in plan {
            if let Some(opacity) = rebase {
                crate::nodes::find_node_mut(model, node).ok_or("render node is missing")?["opacity"] = json!(opacity);
            }
            bindings.push(value_binding(node, "opacity", &[0.0, factor]));
        }
        let source = scene.source()["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|source| source["guid"].as_str() == Some(guid.as_str()));
        let name = source
            .and_then(|source| {
                ["name", "id"].iter().find_map(|key| source[*key].as_str().filter(|name| !name.is_empty()))
            })
            .unwrap_or(guid);
        model["param"].as_array_mut().ok_or("INX parameters are not an array")?.push(json!({
            "uuid": next_id,
            "name": format!("{name} opacity"),
            "is_vec2": false,
            "min": [0.0, 0.0],
            "max": [1.0, 0.0],
            "defaults": [part_rest, 0.0],
            "axis_points": [[0.0, 1.0], [0.0]],
            "repeat": false,
            "merge_mode": "Additive",
            "bindings": bindings,
        }));
        made.insert(guid.clone(), (next_id, part_rest));
        next_id += 1;
    }
    Ok(made)
}

/// What the INX keeps and what it lost, so a partial conversion is never reported as a plain success.
fn report(
    sources: &[Value],
    model: &Value,
    parameters: usize,
    deform_bindings: usize,
    opacity_key_changes: usize,
    warnings: &[String],
) -> Result<Value, String> {
    let count = |kind: &str| sources.iter().filter(|source| source["data"]["type"] == kind).count();
    let on_several_parameters = sources
        .iter()
        .filter(|source| source["grid"]["axes"].as_array().is_some_and(|axes| axes.len() > 1))
        .count();
    let with_morph_targets = sources
        .iter()
        .filter(|source| source["morphTargets"]["targets"].as_array().is_some_and(|targets| !targets.is_empty()))
        .count();
    let mut blend_modes: BTreeMap<String, usize> = BTreeMap::new();
    let mut nodes = 0usize;
    count_nodes(&model["nodes"], &mut nodes, &mut blend_modes);
    Ok(json!({
        "nodes": nodes,
        "parameters": parameters,
        "deformBindings": deform_bindings,
        "opacityBindings": count_bindings(model, "opacity"),
        "zSortBindings": count_bindings(model, "zSort"),
        "baked": {
            "warpDeformers": count("Warp"),
            "rotationDeformers": count("Rotation"),
            "glues": count("Glue"),
            "sourcesWithBlendShapes": with_morph_targets,
            "sourcesOnSeveralParameters": on_several_parameters,
        },
        "notConverted": {
            "opacityKeyChanges": opacity_key_changes,
            "physics": true,
            "blendShapeConstraints": with_morph_targets > 0,
            "can3Animations": true,
        },
        "blendModes": blend_modes,
        "warnings": warnings,
    }))
}

fn count_nodes(node: &Value, nodes: &mut usize, blend_modes: &mut BTreeMap<String, usize>) {
    *nodes += 1;
    if let Some(mode) = node["blend_mode"].as_str() {
        *blend_modes.entry(mode.to_owned()).or_default() += 1;
    }
    for child in node["children"].as_array().into_iter().flatten() {
        count_nodes(child, nodes, blend_modes);
    }
}

/// The keys of every parameter, from the keyform grids of every source (a deformer's keys move its meshes).
fn parameter_keys(sources: &[Value]) -> Result<BTreeMap<String, Vec<f64>>, String> {
    let mut keys: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for source in sources {
        for target in source["morphTargets"]["targets"].as_array().into_iter().flatten() {
            let id = target["parameterId"].as_str().ok_or("a blend shape names no parameter")?;
            let key = target["keyValue"].as_f64().filter(|key| key.is_finite()).ok_or("a blend shape key is not finite")?;
            keys.entry(id.to_owned()).or_default().push(key);
        }
        for axis in source["grid"]["axes"].as_array().into_iter().flatten() {
            let id = axis["parameterId"].as_str().ok_or("a keyform grid axis names no parameter")?;
            let list = keys.entry(id.to_owned()).or_default();
            for key in axis["keys"].as_array().ok_or("a keyform grid axis has no keys")? {
                list.push(key.as_f64().filter(|key| key.is_finite()).ok_or("a keyform grid key is not finite")?);
            }
        }
    }
    Ok(keys)
}

/// Adds the fields `model_import` writes for every INX node and the render model leaves out.
fn complete_node(node: &mut Value, fallback_name: &str) -> Result<(), String> {
    let kind = node["type"].as_str().unwrap_or("").to_owned();
    let object = node.as_object_mut().ok_or("render node is not an object")?;
    if object.get("name").and_then(Value::as_str).is_none() {
        object.insert("name".into(), json!(fallback_name));
    }
    object.entry("lockToRoot").or_insert(json!(false));
    object.entry("pinToMesh").or_insert(json!(false));
    if kind == "Part" {
        object.entry("mask_threshold").or_insert(json!(0.5));
        object.entry("emissionStrength").or_insert(json!(1.0));
        // The renderer's copies of the mesh; the INX mesh carries them.
        for render_only in ["vertices", "uvs", "indices"] {
            object.remove(render_only);
        }
    }
    object.entry("children").or_insert(json!([]));
    for child in object["children"].as_array_mut().into_iter().flatten() {
        complete_node(child, "")?;
    }
    Ok(())
}

fn posed_parts(node: &Value) -> Result<BTreeMap<u32, Posed>, String> {
    fn visit(node: &Value, out: &mut BTreeMap<u32, Posed>) -> Result<(), String> {
        if node["type"] == "Part" || node["type"] == "Composite" {
            let id = node["uuid"].as_u64().and_then(crate::valid_id).ok_or("render node has no valid uuid")?;
            let vertices = if node["type"] == "Part" {
                node["mesh"]["verts"]
                    .as_array()
                    .ok_or("render Part has no mesh vertices")?
                    .iter()
                    .map(|value| value.as_f64().ok_or("render vertex is not a number".to_owned()))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                Vec::new()
            };
            let posed = Posed {
                vertices,
                zsort: node["zsort"].as_f64().unwrap_or(0.0),
                opacity: node["opacity"].as_f64().unwrap_or(1.0),
                tint: crate::evaluation::rgb(node, "tint")?,
                screen: crate::evaluation::rgb(node, "screenTint")?,
            };
            if out.insert(id, posed).is_some() {
                return Err(format!("render node {id} is drawn twice"));
            }
        }
        for child in node["children"].as_array().into_iter().flatten() {
            visit(child, out)?;
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    visit(node, &mut out)?;
    Ok(out)
}

fn fresh_id(nodes: &Value) -> Result<u32, String> {
    fn visit(node: &Value, highest: &mut u32) {
        if let Some(id) = node["uuid"].as_u64().and_then(crate::valid_id) {
            *highest = (*highest).max(id);
        }
        for child in node["children"].as_array().into_iter().flatten() {
            visit(child, highest);
        }
    }
    let mut highest = 1;
    visit(nodes, &mut highest);
    highest.checked_add(1).ok_or_else(|| "no unused resource UUID remains".to_owned())
}

fn parameter_id(parameter: &Value) -> Result<String, String> {
    parameter["id"].as_str().map(str::to_owned).ok_or_else(|| "a native parameter has no id".to_owned())
}

fn number(parameter: &Value, field: &str) -> Result<f64, String> {
    parameter[field]
        .as_f64()
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("native parameter {field} is missing"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_charges_each_frame_column_and_written_key_at_its_boundary() {
        let mut budget = AnimationBudget { work: 12, values: 4, keys: 4 };
        assert!(budget.scene(usize::MAX, 2).is_err());
        budget.scene(4, 3).unwrap();
        assert!(budget.scene(1, 0).is_err());
        let mut columns = BTreeMap::new();
        budget.record(&mut columns, "move".into(), 2, 4, 0.75, 0.25).unwrap();
        budget.record(&mut columns, "move".into(), 3, 4, 0.25, 0.25).unwrap();
        assert_eq!(columns["move"], [0.25, 0.25, 0.75, 0.25]);
        assert!(budget.record(&mut columns, "over".into(), 0, 1, 0.0, f64::NAN).is_err());
        assert!(!columns.contains_key("over"));
        let baked = lane(7, &columns["move"], &mut budget).unwrap();
        assert_eq!(baked["keyframes"].as_array().unwrap().len(), 4);
        assert_eq!(budget.keys, 0);
        assert!(lane(9, &[1.0], &mut budget).unwrap_err().contains("baked keys"));
        let mut budget = AnimationBudget::new();
        let flat = lane(8, &[0.0; 4], &mut budget).unwrap();
        assert_eq!(flat["keyframes"].as_array().unwrap().len(), 2);
        assert_eq!(flat["keyframes"][1]["frame"], 3);
        let tiny = lane(8, &[0.0, 5e-10, 0.0], &mut budget).unwrap();
        assert_eq!(tiny["keyframes"][1]["value"], 5e-10);
        assert!(lane(8, &[1e39], &mut budget).is_err());
    }
}
