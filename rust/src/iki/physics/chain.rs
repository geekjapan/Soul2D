//! Angular chains are relative to a matrix deformer. Take its current world angle after
//! spring outputs and all ancestor grids have been evaluated, before moving any segment.

use super::{name, Connections, Controls, Model, Names, Output, Range, Runtime, Values, MAX_ELEMENTS};
use crate::{evaluation, iki::hierarchy::Hierarchy, scene_deform};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::iki) struct Chain<T> {
    id: String,
    anchor_deformer: T,
    gravity: Gravity,
    segments: Vec<Segment<T>>,
}

#[derive(Deserialize, Serialize, Clone, Copy)]
struct Gravity {
    angle: f64,
    strength: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Segment<T> {
    output: Output<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rest_angle: Option<f64>,
    mass: f64,
    stiffness: f64,
    damping: f64,
}

impl<T> Chain<T> {
    fn convert<U>(&self, anchor_deformer: U, resolve: impl Fn(&T) -> Result<U, String>) -> Result<Chain<U>, String> {
        let mut segments = Vec::new();
        for s in &self.segments {
            segments.push(Segment {
                output: Output { parameter: resolve(&s.output.parameter)?, scale: s.output.scale },
                rest_angle: s.rest_angle,
                mass: s.mass,
                stiffness: s.stiffness,
                damping: s.damping,
            });
        }
        Ok(Chain { id: self.id.clone(), anchor_deformer, gravity: self.gravity, segments })
    }
}

impl Connections {
    pub(super) fn chains(&mut self, chains: &[Chain<u32>]) -> Result<(), String> {
        let mut total = 0;
        for chain in chains {
            total += chain.segments.len();
            if chain.gravity.strength < 0.0
                || chain.segments.is_empty()
                || total > MAX_ELEMENTS
                || chain.id.is_empty()
                || !self.ids.insert(chain.id.clone())
            {
                return Err(format!("invalid or duplicate Iki physics chain {:?}", chain.id));
            }
            for segment in &chain.segments {
                let id = segment.output.parameter;
                if segment.mass <= 0.0
                    || segment.stiffness < 0.0
                    || segment.damping < 0.0
                    || self.inputs.contains(&id)
                    || !self.outputs.insert(id)
                {
                    return Err(format!("invalid Iki segment or feedback to parameter {id}"));
                }
            }
        }
        Ok(())
    }
}

pub(super) fn import(
    model: &Model,
    controls: &Controls,
    tree: &Hierarchy,
    physics: &mut Value,
    report: &mut Map<String, Value>,
    connections: &mut Connections,
) -> Result<(), String> {
    if model.physics_chains.is_empty() {
        return Ok(());
    }
    let mut chains = Vec::new();
    for chain in &model.physics_chains {
        let outputs = chain.segments.iter().map(|s| s.output.parameter.as_str()).collect();
        let anchor = tree.anchor(model, &chain.anchor_deformer, &outputs)?;
        chains.push(chain.convert(anchor, |name| Ok(controls.uuid(name)? as u32))?);
    }
    connections.chains(&chains)?;
    report.insert("physicsChains".into(), json!(chains.len()));
    physics["ikiChains"] = json!(chains);
    Ok(())
}

pub(super) fn read(model: &Value) -> Result<Vec<Chain<u32>>, String> {
    match model["physics"].get("ikiChains") {
        None => Ok(Vec::new()),
        Some(data) => Vec::deserialize(data).map_err(|e| format!("invalid Iki physics chains: {e}")),
    }
}

pub(super) fn export(
    model: &Value,
    controls: &Names,
    nodes: &HashMap<u32, String>,
    root: &mut Value,
    report: &mut Value,
) -> Result<(), String> {
    let mut chains = Vec::new();
    for chain in read(model)? {
        let anchor = nodes.get(&chain.anchor_deformer).ok_or("missing Iki chain anchor")?;
        chains.push(chain.convert(anchor.clone(), |id| name(controls, id))?);
    }
    if !chains.is_empty() {
        report["physicsChains"] = json!(chains.len());
        root["physicsChains"] = json!(chains);
    }
    Ok(())
}

impl Runtime {
    pub(super) fn chains(
        &mut self,
        model: &Value,
        values: &mut Values,
        ranges: &HashMap<u32, Range>,
        chains: &[Chain<u32>],
        steps: usize,
    ) -> Result<(), String> {
        let posed = evaluation::evaluate_nodes(model, values)?;
        let offsets = evaluation::raster_deformations(model, values)?;
        let scene =
            scene_deform::evaluate_with_path_update(&posed, &model["nodes"], &offsets, &mut |_, _, _, _, _| Ok(None))?;
        for chain in chains {
            let world = scene.world_matrices.get(&chain.anchor_deformer).ok_or("missing Iki chain anchor")?;
            // INX is Y-down. Integrate the chain in the original Y-up coordinate system.
            let anchor = (-world[1][0]).atan2(world[0][0]);
            let gravity = chain.gravity.angle.to_radians();
            for _ in 0..steps {
                let mut angle = anchor;
                for segment in &chain.segments {
                    let state = self.states.entry(segment.output.parameter).or_default();
                    angle += segment.rest_angle.unwrap_or_default().to_radians() + state.position;
                    let force = -segment.stiffness * state.position - chain.gravity.strength * (angle - gravity).sin();
                    state.advance(force, segment.mass, segment.damping);
                }
            }
            for segment in &chain.segments {
                let id = segment.output.parameter;
                let state = self.states.entry(id).or_default();
                if !state.position.is_finite() || !state.speed.is_finite() {
                    *state = Default::default();
                }
                let rest = ranges.get(&id).ok_or("missing Iki chain output")?.rest;
                let value = rest + state.position.to_degrees() * segment.output.scale;
                if !value.is_finite() {
                    return Err(format!("non-finite Iki chain output on {id}"));
                }
                values.get_mut(&id).ok_or("missing Iki chain parameter")?[0] = value;
            }
        }
        Ok(())
    }
}
