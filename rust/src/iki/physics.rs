//! Iki secondary motion. Store parameter UUIDs in INX so renaming controls keeps their connections.

use super::{Controls, Model, MAX_ELEMENTS};
use crate::evaluation;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

mod chain;
pub(super) use chain::Chain;

const STEP: f64 = 1.0 / 60.0;
type Names = HashMap<(u32, usize), String>;
type Values = BTreeMap<u32, [f64; 2]>;

#[derive(Deserialize, Serialize)]
pub(super) struct Spring<T> {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    input: Option<Input<T>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inputs: Option<Vec<Input<T>>>,
    output: Output<T>,
    mass: f64,
    stiffness: f64,
    damping: f64,
}

#[derive(Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Follow,
    Lag,
}

#[derive(Deserialize, Serialize)]
struct Input<T> {
    parameter: T,
    weight: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<Mode>,
}

#[derive(Deserialize, Serialize)]
struct Output<T> {
    parameter: T,
    scale: f64,
}

fn constants(mass: f64, stiffness: f64, damping: f64) -> Result<(), String> {
    if mass <= 0.0 || stiffness <= 0.0 || damping < 0.0 {
        return Err("Iki physics needs positive mass and stiffness and nonnegative damping".into());
    }
    Ok(())
}

impl<T> Spring<T> {
    fn drivers(&self) -> Result<&[Input<T>], String> {
        match (&self.input, &self.inputs) {
            (Some(one), None) => Ok(std::slice::from_ref(one)),
            (None, Some(many)) if !many.is_empty() => Ok(many),
            _ => Err(format!("Iki spring {:?} requires input or nonempty inputs", self.id)),
        }
    }

    fn convert<U>(&self, resolve: impl Fn(&T) -> Result<U, String>) -> Result<Spring<U>, String> {
        let input = |v: &Input<T>| -> Result<_, String> {
            Ok(Input { parameter: resolve(&v.parameter)?, weight: v.weight, mode: v.mode })
        };
        Ok(Spring {
            id: self.id.clone(),
            mass: self.mass,
            stiffness: self.stiffness,
            damping: self.damping,
            input: self.input.as_ref().map(input).transpose()?,
            inputs: self.inputs.as_ref().map(|list| list.iter().map(input).collect::<Result<_, _>>()).transpose()?,
            output: Output { parameter: resolve(&self.output.parameter)?, scale: self.output.scale },
        })
    }
}

#[derive(Default)]
struct Connections {
    ids: HashSet<String>,
    inputs: HashSet<u32>,
    outputs: HashSet<u32>,
}

impl Connections {
    fn check(&mut self, springs: &[Spring<u32>]) -> Result<(), String> {
        let mut total = 0;
        for spring in springs {
            constants(spring.mass, spring.stiffness, spring.damping)?;
            if spring.id.is_empty()
                || !self.ids.insert(spring.id.clone())
                || !self.outputs.insert(spring.output.parameter)
            {
                return Err("empty or duplicate Iki physics id or repeated physics output".into());
            }
            let mut seen = HashSet::new();
            for input in spring.drivers()? {
                total += 1;
                if total > MAX_ELEMENTS || !seen.insert(input.parameter) {
                    return Err("too many or duplicate Iki physics inputs".into());
                }
                self.inputs.insert(input.parameter);
            }
        }
        if !self.inputs.is_disjoint(&self.outputs) {
            return Err("Iki physics outputs cannot feed physics inputs".into());
        }
        Ok(())
    }
}

pub(super) fn import(
    model: &Model,
    controls: &Controls,
    tree: &super::hierarchy::Hierarchy,
    physics: &mut Value,
    report: &mut Map<String, Value>,
) -> Result<HashSet<u32>, String> {
    let mut springs = Vec::new();
    for rig in &model.physics {
        springs.push(rig.convert(|name| Ok(controls.uuid(name)? as u32))?);
    }
    let mut connections = Connections::default();
    connections.check(&springs)?;
    chain::import(model, controls, tree, physics, report, &mut connections)?;
    if !springs.is_empty() {
        report.insert("physics".into(), json!(springs.len()));
        physics["ikiSprings"] = json!(springs);
    }
    Ok(connections.outputs)
}

fn springs(model: &Value) -> Result<Vec<Spring<u32>>, String> {
    match model["physics"].get("ikiSprings") {
        None => Ok(Vec::new()),
        Some(data) => Vec::deserialize(data).map_err(|e| format!("invalid Iki springs: {e}")),
    }
}

fn name(controls: &Names, id: &u32) -> Result<String, String> {
    controls.get(&(*id, 0)).cloned().ok_or_else(|| format!("unknown Iki physics parameter {id}"))
}

pub(super) fn export(
    model: &Value,
    controls: &Names,
    nodes: &HashMap<u32, String>,
    root: &mut Value,
    report: &mut Value,
) -> Result<(), String> {
    chain::export(model, controls, nodes, root, report)?;
    let mut rigs = Vec::new();
    for spring in springs(model)? {
        rigs.push(spring.convert(|id| name(controls, id))?);
    }
    if !rigs.is_empty() {
        report["physics"] = json!(rigs.len());
        root["physics"] = json!(rigs);
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Runtime {
    remainder: Option<f64>,
    states: BTreeMap<u32, State>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct State {
    position: f64,
    speed: f64,
}

impl State {
    fn advance(&mut self, force: f64, mass: f64, damping: f64) {
        self.speed += STEP * ((force - damping * self.speed) / mass);
        self.position += STEP * self.speed;
    }
}

struct Range {
    rest: f64,
    span: f64,
}

fn ranges(model: &Value) -> Result<HashMap<u32, Range>, String> {
    let mut params = Vec::new();
    for p in model["param"].as_array().into_iter().flatten() {
        evaluation::collect_parameters(p, &mut params)?;
    }
    let mut ranges = HashMap::new();
    for p in params {
        let id = p["uuid"].as_u64().and_then(crate::valid_id).ok_or("invalid INX parameter id")?;
        let [min, max] = evaluation::parameter_axis_range(p, 0)?;
        if min > max {
            return Err(format!("invalid Iki physics range on {id}"));
        }
        let rest = p["defaults"][0].as_f64().unwrap_or(0.0).clamp(min, max);
        ranges.insert(id, Range { rest, span: (max - rest).max(rest - min) });
    }
    Ok(ranges)
}

impl Runtime {
    fn steps(&mut self, dt: f64) -> usize {
        let Some(t) = &mut self.remainder else {
            self.remainder = Some(0.0);
            return 0;
        };
        *t += dt.min(0.1);
        let mut n = 0;
        while *t >= STEP && n < 6 {
            n += 1;
            *t -= STEP;
        }
        n
    }

    pub(crate) fn step(&mut self, model: &Value, values: &mut Values, dt: f64) -> Result<HashSet<u32>, String> {
        let rigs = springs(model)?;
        let chains = chain::read(model)?;
        if rigs.is_empty() && chains.is_empty() {
            return Ok(HashSet::new());
        }
        let mut connections = Connections::default();
        connections.check(&rigs)?;
        connections.chains(&chains)?;
        let steps = self.steps(dt);
        let remainder = self.remainder.unwrap_or_default();
        let ranges = ranges(model)?;
        let range = |id| ranges.get(&id).ok_or_else(|| format!("missing Iki physics parameter {id}"));
        for rig in rigs {
            let mut target = 0.0;
            let mut lag = 0.0;
            for input in rig.drivers()? {
                let r = range(input.parameter)?;
                let v = values.get(&input.parameter).ok_or("missing Iki physics input")?[0];
                let shift = if r.span > 0.0 { ((v - r.rest) / r.span).clamp(-1.0, 1.0) } else { 0.0 };
                let share = shift * input.weight;
                target += share;
                if matches!(input.mode, Some(Mode::Lag)) {
                    lag += share;
                }
            }
            let id = rig.output.parameter;
            // Seed at the current target. Starting in a moving pose should not produce a kick.
            let state = self.states.entry(id).or_insert(State { position: target, speed: 0.0 });
            for _ in 0..steps {
                state.advance(rig.stiffness * (target - state.position), rig.mass, rig.damping);
            }
            if !state.position.is_finite() || !state.speed.is_finite() {
                *state = State { position: target, speed: 0.0 };
            }
            let r = range(id)?;
            let output = r.rest + (state.position + remainder * state.speed - lag) * rig.output.scale;
            if !output.is_finite() {
                return Err(format!("non-finite Iki spring output on {id}"));
            }
            values.get_mut(&id).ok_or("missing Iki physics output")?[0] = output;
        }
        if !chains.is_empty() {
            self.chains(model, values, &ranges, &chains, steps)?;
        }
        Ok(connections.outputs)
    }
}
