//! One Studio render starts with the live values and no form offsets. Nothing is written to the preview.
use crate::{animation, evaluation, find_parameter, form};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Pose {
    pub values: BTreeMap<u32, [f64; 2]>,
    pub targets: BTreeSet<u32>,
    pub forms: form::Sample,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Replace,
    Add,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Layer<'a> {
    clip: &'a str,
    frame: f64,
    weight: f64,
    mode: Mode,
    #[serde(default, borrow)]
    targets: BTreeSet<&'a str>,
    #[serde(default)]
    nodes: BTreeSet<u32>,
}

impl Layer<'_> {
    fn blend(&self, current: f64, sampled: f64, default: f64) -> f64 {
        let origin = match self.mode {
            Mode::Replace => current,
            Mode::Add => default,
        };
        current + (sampled - origin) * self.weight
    }

    fn blend_forms(&self, pose: &mut form::Sample, sampled: &form::Sample) -> Result<(), String> {
        for &id in &self.nodes {
            let local = sampled.local.get(&id);
            let world = sampled.world.get(&id);
            if local.is_none() && world.is_none() {
                return Err(format!("animation {:?} has no drawable form for node {id}", self.clip));
            }
            for (out, offsets) in [(&mut pose.local, local), (&mut pose.world, world)] {
                let Some(offsets) = offsets else { continue };
                let vertices = out.entry(id).or_insert_with(|| vec![[0.0; 2]; offsets.len()]);
                for (current, offset) in vertices.iter_mut().zip(offsets) {
                    for axis in 0..2 {
                        current[axis] = self.blend(current[axis], offset[axis], 0.0);
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn sample(model: &Value, mut values: BTreeMap<u32, [f64; 2]>, layers: &Value) -> Result<Pose, String> {
    let layers = layers.as_array().filter(|layers| layers.len() <= 4).ok_or("expected up to four Studio layers")?;
    let mut forms = form::Sample::default();
    let mut targets = BTreeSet::new();
    for raw in layers {
        if !raw["mode"].is_string() {
            return Err("Studio layer mode must be a string".into());
        }
        let mut layer = Layer::deserialize(raw).map_err(|error| format!("invalid Studio layer: {error}"))?;
        if !(0.0..=1.0).contains(&layer.weight) {
            return Err("Studio layer weight must be between 0 and 1".into());
        }
        if layer.targets.is_empty() && layer.nodes.is_empty() {
            return Err("a Studio layer needs a keyed axis or form node".into());
        }

        let clip = &model["animations"][layer.clip];
        // Iki expressions and one-shot fades act on the pose entering a replace layer.
        // Add layers always need a delta from rest to avoid counting live input twice.
        let defaults = BTreeMap::new();
        let base = if matches!(layer.mode, Mode::Replace)
            && (clip.get("ikiExpression").is_some() || clip.get("ikiMotion").is_some())
        {
            &values
        } else {
            &defaults
        };
        let sampled = animation::sample(model, layer.clip, layer.frame, base, true)?;
        for lane in clip["lanes"].as_array().into_iter().flatten() {
            if layer.targets.is_empty() {
                break;
            }
            if lane["keyframes"].as_array().is_none_or(Vec::is_empty) {
                continue;
            }
            // The native sampler validates the axes and resolves duplicate tracks before masking.
            let id = lane["uuid"].as_u64().and_then(crate::valid_id).ok_or("missing lane UUID")?;
            let axis = lane["target"].as_u64().ok_or("missing lane axis")? as usize;
            if !layer.targets.remove(format!("{id}:{axis}").as_str()) {
                continue;
            }
            let parameter = find_parameter(model, id).ok_or("missing lane parameter")?;
            let [min, max] = evaluation::parameter_axis_range(parameter, axis)?;
            if min > max {
                return Err(format!("invalid range for parameter {id}"));
            }
            let default = parameter["defaults"][axis].as_f64().unwrap_or(0.0);
            let current = values.get_mut(&id).ok_or("missing parameter value")?;
            current[axis] = layer.blend(current[axis], sampled[&id][axis], default).clamp(min, max);
            targets.insert(id);
        }
        if let Some(target) = layer.targets.first() {
            return Err(format!("animation {:?} has no keyed axis {target}", layer.clip));
        }
        if !layer.nodes.is_empty() {
            let length = clip["length"].as_f64().ok_or("missing animation length")?;
            let sampled = form::sample(model, layer.clip, layer.frame.clamp(0.0, length))?;
            layer.blend_forms(&mut forms, &sampled)?;
        }
    }
    Ok(Pose { values, targets, forms })
}
