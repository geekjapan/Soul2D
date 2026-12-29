//! Export the live INX binding grids. Identity X/Y links become two independent Iki controls
//! driving a single joint warp; a freestanding vector parameter becomes two named controls.

use super::{component, id, number, Output, Target};
use crate::{
    binding_grid::{Axes, Binding, Mode},
    evaluation,
    parameter_edit::channel_default,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

struct Control<'a> {
    uuid: u32,
    axes: Axes,
    keys: [Vec<f64>; 2],
    bindings: &'a [Value],
    input: &'a Value,
}

fn target(binding: &Value) -> Result<u32, String> {
    binding["node"].as_u64().and_then(crate::valid_id).ok_or_else(|| "invalid Iki binding target".into())
}

fn equal(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()))
}

fn list<'a>(out: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    if out[key].is_null() {
        out[key] = json!([]);
    }
    out[key].as_array_mut().unwrap()
}

impl<'a> Control<'a> {
    fn new(p: &'a Value) -> Result<Self, String> {
        let axes = Axes::of(p)?;
        if axes.repeat {
            return Err(format!("Iki does not support repeating parameter {}", p["name"]));
        }
        let mut keys = evaluation::parameter_key_values(p)?;
        for (axis, points) in keys.iter_mut().enumerate().take(if axes.is_vec2 { 2 } else { 1 }) {
            let [min, max] = evaluation::parameter_axis_range(p, axis)?;
            if !equal(points[0], min) || !equal(points[points.len() - 1], max) {
                return Err(format!("Iki needs the full parameter axis of {}", p["name"]));
            }
            points[0] = min;
            *points.last_mut().unwrap() = max;
        }
        Ok(Self { uuid: id(p)?, axes, keys, bindings: p["bindings"].as_array().map_or(&[], Vec::as_slice), input: p })
    }

    fn links(&self, links: &mut HashMap<(u32, usize), u32>) -> Result<(), String> {
        for binding in self.bindings {
            if let Some(axis) = evaluation::link_axis(binding) {
                let key = (target(binding)?, axis);
                let values = Binding::parse(binding, &self.axes, 0.0, None)?;
                if self.axes.is_vec2
                    || !matches!(values.mode, Mode::Linear)
                    || self.keys[0].iter().enumerate().any(|(i, &v)| !equal(values.value([i, 0])[0], v))
                    || links.insert(key, self.uuid).is_some()
                {
                    return Err(format!("Iki cannot preserve the parameter link from {}", self.input["name"]));
                }
            }
        }
        Ok(())
    }

    fn write(&self, names: &HashMap<(u32, usize), String>, output: &mut Output) -> Result<(), String> {
        let x_name = &names[&(self.uuid, 0)];
        for raw in self.bindings {
            if evaluation::link_axis(raw).is_some() {
                continue;
            }
            let channel = raw["param_name"].as_str().ok_or("missing INX binding channel")?;
            let mut binding = Binding::parse(raw, &self.axes, channel_default(channel), None)?;
            if !matches!(binding.mode, Mode::Linear)
                || raw.get("weightLimits").is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
            {
                return Err(format!("Iki requires linear, unweighted bindings on {x_name:?}"));
            }
            let add_scale = raw["ikiAddScale"] == true;
            if matches!(channel, "transform.s.x" | "transform.s.y") {
                let key = (binding.node, usize::from(channel.ends_with(".y")));
                if output.scale_modes.insert(key, add_scale).is_some_and(|previous| !previous || !add_scale) {
                    return Err(format!("Iki cannot multiply multiple scale bindings on node {}", binding.node));
                }
            }
            let node = match output.targets.get(&binding.node) {
                Some(Target::Part(i)) => &mut output.parts[*i],
                Some(Target::Group(i)) => &mut output.groups[*i],
                None => return Err(format!("no Iki target for {channel} on node {}", binding.node)),
            };
            if binding.deform {
                binding.reinterpolate(&self.axes)?;
                self.deform(node, &binding, names)?;
            } else {
                self.scalar(node, &binding, names, add_scale)?;
            }
        }
        Ok(())
    }

    fn scalar(
        &self,
        node: &mut Value,
        b: &Binding,
        names: &HashMap<(u32, usize), String>,
        add_scale: bool,
    ) -> Result<(), String> {
        // A vector control can still drive a linear scalar channel on just one of its axes.
        let from = b.value([0, 0])[0];
        let matches = |axis: usize, to: f64| {
            self.axes.x.iter().enumerate().all(|(x, &u)| {
                self.axes.y.iter().enumerate().all(|(y, &v)| {
                    let t = if axis == 0 { u } else { v };
                    equal(b.value([x, y])[0], from * (1.0 - t) + to * t)
                })
            })
        };
        let mut axis = 0;
        let mut to = b.value([self.axes.x.len() - 1, 0])[0];
        if !matches(0, to) {
            axis = 1;
            to = b.value([0, self.axes.y.len() - 1])[0];
            if !self.axes.is_vec2 || !matches(1, to) {
                return Err(format!(
                    "Iki cannot represent a nonlinear {} binding on {}",
                    b.channel, self.input["name"]
                ));
            }
        }
        let name = &names[&(self.uuid, axis)];
        let (channel, from, to) = match b.channel.as_str() {
            "transform.t.x" => ("translateX", from, to),
            "transform.t.y" => ("translateY", -from, -to),
            "transform.r.z" => ("rotate", -from.to_degrees(), -to.to_degrees()),
            "transform.s.x" | "transform.s.y" => {
                let channel = if b.channel.ends_with(".x") { "scaleX" } else { "scaleY" };
                let base = if add_scale { 1.0 } else { number(&node["transform"][channel], 1.0)? };
                (channel, base * (from - 1.0), base * (to - 1.0))
            }
            "opacity" if node.get("mesh").is_some() => ("opacity", from, to),
            other => return Err(format!("Iki cannot represent the {other} binding on {name:?}")),
        };
        list(node, "bindings").push(json!({"parameter":name,"channel":channel,"from":from,"to":to}));
        Ok(())
    }

    fn deform(&self, node: &mut Value, b: &Binding, names: &HashMap<(u32, usize), String>) -> Result<(), String> {
        let parameter = &names[&(self.uuid, 0)];
        let width = number(&node["width"], 1.0)?;
        let height = number(&node["height"], 1.0)?;
        let offsets =
            |x, y| b.value([x, y]).chunks_exact(2).flat_map(|p| [p[0] / width, -p[1] / height]).collect::<Vec<_>>();
        if !self.axes.is_vec2 {
            let keyforms: Vec<_> =
                self.keys[0].iter().enumerate().map(|(x, v)| json!({"value":v,"offsets":offsets(x,0)})).collect();
            list(node, "warps").push(json!({"parameter":parameter,"keyforms":keyforms}));
        } else {
            let mut frames = Vec::new();
            for y in 0..self.axes.y.len() {
                for x in 0..self.axes.x.len() {
                    frames.push(json!({"offsets":offsets(x,y)}));
                }
            }
            let mut joint = json!({"parameter":parameter,"parameterY":names[&(self.uuid,1)],
                "valuesX":self.keys[0],"valuesY":self.keys[1]});
            joint["keyforms2d"] = Value::Array(frames);
            if node.get("warp2d").is_none() {
                node["warp2d"] = joint;
            } else if node.get("mesh").is_some() {
                list(node, "warps2d").push(joint);
            } else {
                return Err("Iki grids can only have a single joint warp".into());
            }
        }
        Ok(())
    }
}

impl Output {
    pub(super) fn parameters(&mut self, raw: &Value) -> Result<Vec<Value>, String> {
        let mut leaves = Vec::new();
        for p in raw.as_array().into_iter().flatten() {
            evaluation::collect_parameters(p, &mut leaves)?;
        }
        let controls: Vec<_> = leaves.iter().map(|p| Control::new(p)).collect::<Result<_, _>>()?;
        let mut links = HashMap::new();
        for p in &controls {
            p.links(&mut links)?;
        }
        let mut names = HashMap::new();
        let mut seen = HashSet::new();
        let mut params = Vec::new();
        for p in &controls {
            for axis in 0..if p.axes.is_vec2 { 2 } else { 1 } {
                if links.contains_key(&(p.uuid, axis)) {
                    continue;
                }
                let base = p.input["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Param");
                let mut name = if p.axes.is_vec2 { format!("{base}.{}", ["X", "Y"][axis]) } else { base.to_owned() };
                if !seen.insert(name.clone()) {
                    name.push_str(&format!(" #{}", p.uuid));
                    while !seen.insert(name.clone()) {
                        name.push('_');
                    }
                }
                let [min, max] = evaluation::parameter_axis_range(p.input, axis)?;
                let default = component(&p.input["defaults"], axis, 0.0)?;
                let mut descriptor = json!({"id":name,"min":min,"max":max,"default":default.clamp(min,max)});
                if let Some(label) = p.input["ikiLabel"].as_str().filter(|s| !s.is_empty()) {
                    descriptor["name"] = json!(label);
                }
                params.push(descriptor);
                names.insert((p.uuid, axis), name);
            }
        }
        for (key, source) in links {
            let name = names.get(&(source, 0)).ok_or("Iki does not support chained parameter links")?.clone();
            names.insert(key, name);
        }
        for p in controls {
            p.write(&names, self)?;
        }
        self.controls = names;
        Ok(params)
    }
}
