//! Map Iki poses and clips to editable INX parameter lanes, retaining playback metadata.

use super::{Controls, Model, MAX_ELEMENTS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

mod motion;
pub(crate) use motion::sample_motion;
pub(super) use motion::Groups;

const EXPRESSION: &str = "Expression / ";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Playback {
    description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    fade_in: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fade_out: Option<f64>,
}

impl Playback {
    fn check(&self, duration: Option<f64>) -> Result<(), String> {
        if self.description.trim().is_empty()
            || [self.fade_in, self.fade_out].into_iter().flatten().any(|v| v < 0.0 || duration.is_some_and(|d| v > d))
        {
            return Err("invalid Iki description or fade time".into());
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Expression {
    id: String,
    description: String,
    fade_in: Option<f64>,
    fade_out: Option<f64>,
    parameters: Vec<PoseValue>,
}

#[derive(Deserialize)]
struct PoseValue {
    parameter: String,
    blend: Option<String>,
    value: f64,
}

impl Expression {
    fn read(&self, controls: &Controls, index: usize) -> Result<Value, String> {
        let playback =
            Playback { description: self.description.clone(), fade_in: self.fade_in, fade_out: self.fade_out };
        playback.check(None)?;
        if self.id.is_empty() || self.parameters.is_empty() {
            return Err("Iki expressions need an id and at least one parameter".into());
        }
        let mut seen = HashSet::new();
        let mut lanes = Vec::new();
        for v in &self.parameters {
            let uuid = controls.uuid(&v.parameter)?;
            if !seen.insert(uuid) || !(v.value as f32).is_finite() {
                return Err(format!("invalid or duplicate parameter in Iki expression {:?}", self.id));
            }
            let mode = match v.blend.as_deref().unwrap_or("add") {
                "add" => "Additive",
                "multiply" => "Multiplicative",
                "overwrite" => "Forced",
                _ => return Err(format!("invalid blend mode in Iki expression {:?}", self.id)),
            };
            lanes.push(json!({"uuid":uuid,"target":0,"interpolation":"Linear","merge_mode":mode,
                "keyframes":[{"frame":0,"value":v.value}]}));
        }
        // A held pose, evaluated on top of the current parameter values. Fades belong to transitions.
        Ok(json!({"length":1,"timestep":1.0/60.0,"additive":false,"animationWeight":1.0,
            "leadIn":-1,"leadOut":-1,"lanes":lanes,"ikiExpression":playback,"ikiIndex":index}))
    }
}

pub(super) fn import(model: &Model, controls: &Controls, report: &mut Map<String, Value>) -> Result<Value, String> {
    let mut clips = Map::new();
    if model.expressions.iter().map(|e| e.parameters.len()).sum::<usize>() > MAX_ELEMENTS {
        return Err("too many Iki expression lanes".into());
    }
    for (i, expression) in model.expressions.iter().enumerate() {
        let name = format!("{EXPRESSION}{}", expression.id);
        if clips.insert(name, expression.read(controls, i)?).is_some() {
            return Err(format!("duplicate Iki expression {:?}", expression.id));
        }
    }
    if !clips.is_empty() {
        report.insert("expressions".into(), json!(clips.len()));
    }
    motion::import(model, controls, report, &mut clips)?;
    Ok(Value::Object(clips))
}

type ControlsByAxis = HashMap<(u32, usize), String>;

fn parameter<'a>(lane: &Value, controls: &'a ControlsByAxis) -> Result<&'a str, String> {
    let id = lane["uuid"].as_u64().and_then(crate::valid_id).ok_or("invalid animation parameter")?;
    let axis = lane["target"].as_u64().ok_or("invalid animation axis")? as usize;
    controls.get(&(id, axis)).map(String::as_str).ok_or_else(|| format!("unknown Iki animation target {id}:{axis}"))
}

fn expression(name: &str, clip: &Value, controls: &ControlsByAxis) -> Result<Value, String> {
    let metadata = Playback::deserialize(&clip["ikiExpression"]).map_err(|e| format!("invalid Iki expression: {e}"))?;
    let mut result = json!(metadata);
    result["id"] = json!(name.strip_prefix(EXPRESSION).unwrap_or(name));
    let mut values = Vec::new();
    for lane in clip["lanes"].as_array().ok_or("missing expression lanes")? {
        let keys = lane["keyframes"].as_array().ok_or("missing expression keys")?;
        if keys.len() != 1 || keys[0]["frame"] != 0 {
            return Err(format!("Iki expression {name:?} needs one key per parameter at frame zero"));
        }
        let blend = match lane["merge_mode"].as_str().unwrap_or("Forced") {
            "Additive" => "add",
            "Multiplicative" => "multiply",
            "Forced" => "overwrite",
            _ => return Err(format!("unsupported blend mode in Iki expression {name:?}")),
        };
        let value = crate::finite_number(&keys[0]["value"], "expression value")?;
        values.push(json!({"parameter":parameter(lane,controls)?,"blend":blend,"value":value}));
    }
    result["parameters"] = Value::Array(values);
    Ok(result)
}

pub(super) fn export(
    clips: &Value,
    controls: &ControlsByAxis,
    root: &mut Value,
    report: &mut Value,
) -> Result<usize, String> {
    let mut groups = motion::Output::default();
    let mut expressions = Vec::new();
    for (name, clip) in clips.as_object().into_iter().flatten() {
        if clip.get("ikiExpression").is_some() {
            let index = clip["ikiIndex"].as_u64().unwrap_or(u64::MAX);
            expressions.push((index, expression(name, clip, controls)?));
        } else {
            groups.push(name, clip, controls)?;
        }
    }
    if !expressions.is_empty() {
        expressions.sort_by_key(|(index, _)| *index);
        report["expressions"] = json!(expressions.len());
        root["expressions"] = Value::Array(expressions.into_iter().map(|(_, v)| v).collect());
    }
    Ok(groups.finish(root, report))
}
