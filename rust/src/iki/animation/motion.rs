//! Motion and loop groups keep their order even when another clip has the same display name.

use super::{parameter, Controls, ControlsByAxis, Model, Playback, MAX_ELEMENTS};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};

mod curve;
pub(crate) use curve::sample_motion;

pub(in crate::iki) type Groups = BTreeMap<String, Vec<Clip>>;
const MAX_FRAMES: usize = crate::animation::MAX_ANIMATION_LENGTH as usize - 1;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::iki) struct Clip {
    description: String,
    duration: f64,
    fade_in: Option<f64>,
    fade_out: Option<f64>,
    curves: Vec<Curve>,
}

#[derive(Deserialize)]
struct Curve {
    parameter: String,
    interpolation: Option<String>,
    keys: Vec<[f64; 2]>,
}

fn procedural(id: &str) -> bool {
    matches!(id, "ParamEyeLOpen" | "ParamEyeROpen" | "ParamBreath" | "ParamAmbientSway")
}

impl Clip {
    fn intervals(&self) -> Result<usize, String> {
        // Prefer a convenient editing rate that places all original keys on exact frames.
        // For fractional timings keep the seconds on each key and only require distinct frames.
        let mut fallback = None;
        for rate in [60.0, 100.0, 120.0, 240.0, 1000.0, f64::INFINITY] {
            let n = ((rate * self.duration).round() as usize).clamp(1, MAX_FRAMES);
            let dt = self.duration / n as f64;
            if !(dt as f32 > 0.0 && dt <= 60.0) {
                continue;
            }
            let mut exact = true;
            let distinct = self.curves.iter().all(|curve| {
                let mut previous = -1.0;
                curve.keys.iter().all(|[t, _]| {
                    let f = t / dt;
                    exact &= (f - f.round()).abs() < 1e-7;
                    let next = f.round() > previous;
                    previous = f.round();
                    next
                })
            });
            if distinct && exact {
                return Ok(n);
            }
            if distinct && (fallback.is_none() || rate.is_finite()) {
                fallback = Some(n);
            }
        }
        fallback.ok_or_else(|| "Iki key timing exceeds the INX frame limit".into())
    }

    fn read(&self, controls: &Controls, looping: bool) -> Result<(Value, HashSet<usize>), String> {
        let playback =
            Playback { description: self.description.clone(), fade_in: self.fade_in, fade_out: self.fade_out };
        playback.check((!looping).then_some(self.duration))?;
        if self.duration <= 0.0 || self.curves.is_empty() {
            return Err("Iki clips need a positive duration and at least one curve".into());
        }
        let n = self.intervals()?;
        let dt = self.duration / n as f64;
        let mut seen = HashSet::new();
        let mut lanes = Vec::new();
        for c in &self.curves {
            let uuid = controls.uuid(&c.parameter)?;
            if !seen.insert(uuid) || (looping && procedural(&c.parameter)) {
                return Err(format!("duplicate or reserved Iki curve {:?}", c.parameter));
            }
            let mode = match c.interpolation.as_deref().unwrap_or("smooth") {
                "smooth" => "Cubic",
                "linear" => "Linear",
                _ => return Err("unsupported Iki curve interpolation".into()),
            };
            if c.keys.is_empty()
                || c.keys.windows(2).any(|k| k[1][0] <= k[0][0])
                || c.keys.iter().any(|[t, v]| !(0.0..=self.duration).contains(t) || !(*v as f32).is_finite())
            {
                return Err(format!("invalid Iki motion keys for {:?}", c.parameter));
            }
            let keys: Vec<_> =
                c.keys.iter().map(|[t, v]| json!({"frame":(t/dt).round() as usize,"ikiTime":t,"value":v})).collect();
            lanes.push(json!({"uuid":uuid,"target":0,"merge_mode":"Forced","interpolation":mode,
                "ikiDefaultCurve":c.interpolation.is_none(),"keyframes":keys}));
        }
        let mut meta = json!(playback);
        meta["loop"] = json!(looping);
        meta["duration"] = json!(self.duration);
        Ok((
            json!({"length":n+1,"timestep":dt,"additive":false,"animationWeight":1.0,
            "leadIn":-1,"leadOut":-1,"lanes":lanes,"ikiMotion":meta}),
            seen,
        ))
    }
}

pub(super) fn import(
    model: &Model,
    controls: &Controls,
    report: &mut Map<String, Value>,
    clips: &mut Map<String, Value>,
) -> Result<(), String> {
    let all = model.motions.values().chain(model.loops.values()).flatten();
    if all.clone().count() > 4096
        || all.clone().map(|c| c.curves.len()).sum::<usize>() > MAX_ELEMENTS
        || all.flat_map(|c| &c.curves).map(|c| c.keys.len()).sum::<usize>() > 250_000
    {
        return Err("Iki clips exceed the animation import budget".into());
    }
    for (field, groups, looping) in [("motions", &model.motions, false), ("loops", &model.loops, true)] {
        if !groups.is_empty() {
            report.insert(field.into(), json!(groups.values().map(Vec::len).sum::<usize>()));
        }
        for (group, variants) in groups {
            if group.trim().is_empty() || group.len() > 1024 || (!looping && group == "Idle") || variants.is_empty() {
                return Err(format!("invalid Iki {field} group {group:?}"));
            }
            let mut targets = None;
            for (index, source) in variants.iter().enumerate() {
                let (mut clip, axes) = source.read(controls, looping)?;
                if looping && *targets.get_or_insert_with(|| axes.clone()) != axes {
                    return Err(format!("Iki loop {group:?} must use the same parameters in every clip"));
                }
                let mut name = if looping { format!("Loop / {group}") } else { group.clone() };
                if index != 0 {
                    name.push_str(&format!(" [{}]", index + 1));
                }
                while clips.contains_key(&name) {
                    name.push('_');
                }
                let meta = &mut clip["ikiMotion"];
                meta["group"] = json!(group);
                meta["title"] = json!(name);
                meta["index"] = json!(index);
                clips.insert(name, clip);
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Output {
    groups: BTreeMap<(&'static str, String), Vec<(u64, Value)>>,
    skipped: Vec<Value>,
}

impl Output {
    pub(super) fn push(&mut self, name: &str, clip: &Value, controls: &ControlsByAxis) -> Result<(), String> {
        // Preserve unsupported native clips in the project and report precisely which ones
        // were omitted. An incompatible edit of an imported Iki clip must stop the export.
        match self.encode(name, clip, controls) {
            Err(reason) if clip.get("ikiMotion").is_none() => {
                self.skipped.push(json!({"name":name,"reason":reason}));
                Ok(())
            }
            result => result,
        }
    }

    fn encode(&mut self, name: &str, clip: &Value, controls: &ControlsByAxis) -> Result<(), String> {
        let dt = crate::finite_number(&clip["timestep"], "animation timestep")?;
        let length = crate::animation::validate_animation_header(clip)?;
        if name.trim().is_empty()
            || name.len() > 1024
            || clip["additive"] == true
            || clip["animationWeight"].as_f64().unwrap_or(1.0) != 1.0
            || clip["loopEditing"] == true
            || clip["leadIn"].as_i64().unwrap_or(-1) > 0
            || clip["leadOut"].as_i64().is_some_and(|n| n >= 0 && n != length as i64)
        {
            return Err(format!("unsupported clip timing, weight or title in {name:?}"));
        }
        for (field, value) in clip.as_object().into_iter().flatten() {
            if !matches!(
                field.as_str(),
                "length"
                    | "audio"
                    | "timestep"
                    | "additive"
                    | "animationWeight"
                    | "leadIn"
                    | "leadOut"
                    | "lanes"
                    | "loopEditing"
                    | "ikiMotion"
                    | "shyActive"
            ) && !value.is_null()
                && !value.as_array().is_some_and(Vec::is_empty)
                && !value.as_object().is_some_and(Map::is_empty)
            {
                return Err(format!("Iki cannot carry {field} on animation {name:?}"));
            }
        }
        let meta = &clip["ikiMotion"];
        let native = meta.is_null();
        let (title, field, index, duration, mut result) = if native {
            // Keep the last INX frame on screen for one timestep. Iki returns to rest at
            // the exact end of a one-shot, and reserves the group Idle for loops.
            let field = if name == "Idle" { "loops" } else { "motions" };
            (name, field, 0, dt * length as f64, json!({"description":name,"fadeIn":0.0,"fadeOut":0.0}))
        } else {
            let title = if meta["title"] == name { meta["group"].as_str().ok_or("missing Iki group")? } else { name };
            let field = if meta["loop"] == true { "loops" } else { "motions" };
            let index = meta["index"].as_u64().unwrap_or(u64::MAX);
            let playback = Playback::deserialize(meta).map_err(|e| format!("invalid Iki motion: {e}"))?;
            (title, field, index, curve::duration(clip)?, json!(playback))
        };
        let mut curves = Vec::new();
        let mut seen = HashSet::new();
        for lane in clip["lanes"].as_array().ok_or("missing Iki motion lanes")? {
            if lane["merge_mode"].as_str().unwrap_or("Forced") != "Forced" {
                return Err(format!("Iki motion {name:?} requires forced lanes"));
            }
            let id = parameter(lane, controls)?;
            if !seen.insert(id) || (field == "loops" && procedural(id)) {
                return Err(format!("duplicate or reserved parameter {id:?} in {name:?}"));
            }
            let mut curve = json!({"parameter":id});
            match lane["interpolation"].as_str() {
                Some("Linear") => curve["interpolation"] = json!("linear"),
                Some("Cubic") if !native && lane["ikiDefaultCurve"] == true => {}
                Some("Cubic") if !native => curve["interpolation"] = json!("smooth"),
                _ => return Err(format!("unsupported Iki motion interpolation in {name:?}")),
            }
            let mut keys = Vec::new();
            for key in lane["keyframes"].as_array().ok_or("missing motion keys")? {
                if key["frame"].as_u64().is_none_or(|frame| frame >= length as u64) {
                    return Err(format!("out-of-range animation key on {id:?} in {name:?}"));
                }
                let [t, v] = curve::point(key, dt)?;
                keys.push(json!([t.min(duration), v]));
            }
            if keys.is_empty() {
                return Err(format!("empty parameter lane {id:?} in {name:?}"));
            }
            curve["keys"] = Value::Array(keys);
            curves.push(curve);
        }
        if curves.is_empty() {
            return Err(format!("animation {name:?} has no parameter lanes"));
        }
        result["curves"] = Value::Array(curves);
        result["duration"] = json!(duration);
        self.groups.entry((field, title.into())).or_default().push((index, result));
        Ok(())
    }

    pub(super) fn finish(self, root: &mut Value, report: &mut Value) -> usize {
        for ((field, group), mut clips) in self.groups {
            clips.sort_by_key(|(index, _)| *index);
            report[field] = json!(report[field].as_u64().unwrap_or(0) + clips.len() as u64);
            root[field][&group] = Value::Array(clips.into_iter().map(|(_, v)| v).collect());
        }
        let count = self.skipped.len();
        if count > 0 {
            report["skippedAnimations"] = Value::Array(self.skipped);
        }
        count
    }
}
