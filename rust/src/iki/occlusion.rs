//! A DodgeMask marks the occluders' union. Scale the covered pixels only, leaving the rest
//! of the part at its normal opacity. The rule follows the INX parameter's UUID.

use super::{Controls, Model, Part};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Deserialize)]
pub(super) struct Occlusion {
    pub(super) by: Vec<String>,
    parameter: String,
    stops: Vec<Stop>,
}

#[derive(Deserialize, Serialize)]
struct Stop {
    value: f64,
    amount: f64,
}

impl Occlusion {
    pub(super) fn import(
        &self,
        node: &mut Map<String, Value>,
        part: &Part,
        model: &Model,
        index: &HashMap<&str, usize>,
        controls: &Controls,
        outputs: &HashSet<u32>,
    ) -> Result<(), String> {
        let uuid = controls.uuid(&self.parameter)? as u32;
        let param = &model.parameters[controls.index(&self.parameter)?];
        if part.clip.is_some()
            || self.by.is_empty()
            || outputs.contains(&uuid)
            || self.stops.is_empty()
            || self.stops.windows(2).any(|w| w[0].value >= w[1].value)
            || self
                .stops
                .iter()
                .any(|s| !(0.0..=1.0).contains(&s.amount) || !(param.min..=param.max).contains(&s.value))
        {
            return Err(format!("invalid Iki occlusion on {:?}", part.id));
        }
        let mut masks = Vec::new();
        let mut seen = HashSet::new();
        for name in &self.by {
            let i = *index.get(name.as_str()).ok_or_else(|| format!("unknown Iki occluder {name:?}"))?;
            let source = &model.parts[i];
            if !seen.insert(i) || source.mesh.is_none() || source.clip.is_some() || source.occlusion.is_some() {
                return Err(format!("invalid or repeated Iki occluder {name:?}"));
            }
            masks.push(json!({"mode":"DodgeMask","source":i+2}));
        }
        node.insert("masks".into(), Value::Array(masks));
        node.insert("ikiOcclusion".into(), json!({"parameter":uuid,"stops":self.stops}));
        Ok(())
    }
}

fn update(node: &mut Value, pose: &HashMap<u32, f64>) -> Result<(), String> {
    if let Some(rule) = node.get("ikiOcclusion") {
        let id = rule["parameter"].as_u64().and_then(crate::valid_id).ok_or("invalid Iki occlusion parameter")?;
        let x = *pose.get(&id).ok_or("missing Iki occlusion parameter")?;
        let stops: Vec<Stop> = Vec::deserialize(&rule["stops"]).map_err(|e| format!("invalid Iki occlusion: {e}"))?;
        if stops.is_empty()
            || stops.windows(2).any(|w| w[0].value >= w[1].value)
            || stops.iter().any(|s| !(0.0..=1.0).contains(&s.amount))
        {
            return Err("invalid Iki occlusion stops".into());
        }
        let i = stops.partition_point(|s| s.value < x);
        let amount = if i == 0 {
            stops[0].amount
        } else if i == stops.len() {
            stops[i - 1].amount
        } else {
            let (a, b) = (&stops[i - 1], &stops[i]);
            let u = (x - a.value) / (b.value - a.value);
            a.amount * (1.0 - u) + b.amount * u
        };
        node["ikiCoveredOpacity"] = json!(1.0 - amount);
    }
    for child in node.get_mut("children").and_then(Value::as_array_mut).into_iter().flatten() {
        update(child, pose)?;
    }
    Ok(())
}

pub(crate) fn pose(root: &mut Value, params: &[&Value], values: &BTreeMap<u32, [f64; 2]>) -> Result<(), String> {
    let mut pose = HashMap::new();
    for p in params {
        let id = p["uuid"].as_u64().and_then(crate::valid_id).ok_or("invalid Iki parameter")?;
        let default = p["defaults"][0].as_f64().unwrap_or(0.0);
        pose.insert(id, values.get(&id).map_or(default, |v| v[0]));
    }
    update(root, &pose)
}
