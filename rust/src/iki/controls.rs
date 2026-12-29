//! Translate Iki keyforms to the dense binding grids the editor already evaluates and edits.

use super::{Model, Parameter, MAX_ELEMENTS};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

const MAX_KEYS: usize = 256;
const MAX_CELLS: usize = 1_000_000;

#[derive(Deserialize)]
pub(super) struct Warp {
    pub(super) parameter: String,
    keyforms: Vec<Keyform>,
}

#[derive(Deserialize)]
struct Keyform {
    value: f64,
    offsets: Vec<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Joint {
    pub(super) parameter: String,
    pub(super) parameter_y: String,
    values_x: Vec<f64>,
    values_y: Vec<f64>,
    keyforms2d: Vec<Offsets>,
}

#[derive(Deserialize)]
struct Offsets {
    offsets: Vec<f64>,
}

#[derive(Hash, PartialEq, Eq)]
struct Axes {
    sources: [usize; 2],
    stops: [Vec<u64>; 2],
}

pub(super) struct Controls<'a> {
    source: &'a [Parameter],
    indices: HashMap<&'a str, usize>,
    keys: Vec<Vec<f64>>,
    first: usize,
    pairs: HashMap<Axes, usize>,
    remaining: usize,
    pub(super) params: Vec<Value>,
}

fn normalized(keys: &[f64]) -> Result<Vec<f64>, String> {
    let (lo, hi) = (keys[0], keys[keys.len() - 1]);
    let points: Vec<_> = keys.iter().map(|key| (key - lo) / (hi - lo)).collect();
    if !points.iter().all(|p| p.is_finite()) || points.windows(2).any(|w| w[0] >= w[1]) {
        return Err("Iki key spacing cannot be represented in INX".into());
    }
    Ok(points)
}

fn check_keys(p: &Parameter, keys: &[f64], min_count: usize) -> Result<(), String> {
    if !(min_count..=MAX_KEYS).contains(&keys.len())
        || keys.windows(2).any(|w| w[0] >= w[1])
        || keys[0] < p.min
        || keys[keys.len() - 1] > p.max
    {
        return Err(format!("invalid Iki keyforms for {:?}", p.id));
    }
    Ok(())
}

impl<'a> Controls<'a> {
    pub(super) fn new(model: &'a Model, warps: impl Iterator<Item = &'a Warp>) -> Result<Self, String> {
        let mut indices = HashMap::new();
        let mut keys = Vec::new();
        for (i, p) in model.parameters.iter().enumerate() {
            if p.id.is_empty()
                || p.name.as_deref() == Some("")
                || indices.insert(p.id.as_str(), i).is_some()
                || p.min >= p.max
            {
                return Err(format!("invalid or duplicate Iki parameter {:?}", p.id));
            }
            keys.push(vec![p.min, p.max]);
        }
        // Iki permits different knots per binding. One INX parameter shares a single axis.
        for w in warps {
            let i =
                *indices.get(w.parameter.as_str()).ok_or_else(|| format!("unknown Iki parameter {:?}", w.parameter))?;
            let stops: Vec<_> = w.keyforms.iter().map(|k| k.value).collect();
            check_keys(&model.parameters[i], &stops, 1)?;
            keys[i].extend(stops);
        }
        let first = model.parts.len() + model.deformers.len() + 2;
        let mut params = Vec::new();
        for (i, p) in model.parameters.iter().enumerate() {
            keys[i].sort_by(f64::total_cmp);
            keys[i].dedup();
            check_keys(p, &keys[i], 2)?;
            params.push(json!({"uuid":first+i,"name":p.id,"min":[p.min,0],"max":[p.max,1],
                "defaults":[p.default.clamp(p.min, p.max),0],"is_vec2":false,"merge_mode":"Additive",
                "axis_points":[normalized(&keys[i])?,[0]],"bindings":[]}));
            if let Some(name) = &p.name {
                params[i]["ikiLabel"] = json!(name);
            }
        }
        Ok(Self {
            source: &model.parameters,
            indices,
            keys,
            first,
            pairs: HashMap::new(),
            remaining: MAX_CELLS,
            params,
        })
    }

    fn reserve(&mut self, count: usize) -> Result<(), String> {
        self.remaining = self.remaining.checked_sub(count).ok_or("Iki binding grids exceed the import budget")?;
        Ok(())
    }

    pub(super) fn uuid(&self, name: &str) -> Result<usize, String> {
        Ok(self.first + self.index(name)?)
    }

    pub(super) fn index(&self, name: &str) -> Result<usize, String> {
        self.indices.get(name).copied().ok_or_else(|| format!("unknown Iki parameter {name:?}"))
    }

    fn bind(&mut self, i: usize, target: usize, channel: &str, values: Vec<Vec<Value>>) -> &mut Value {
        let mut binding = json!({"node":target, "param_name":channel, "interpolate_mode":"Linear",
            "isSet":vec![vec![true;values[0].len()];values.len()]});
        binding["values"] = Value::Array(values.into_iter().map(Value::Array).collect());
        let bindings = self.params[i]["bindings"].as_array_mut().unwrap();
        bindings.push(binding);
        bindings.last_mut().unwrap()
    }

    pub(super) fn linear(
        &mut self,
        parameter: &str,
        target: usize,
        channel: &str,
        from_to: [f64; 2],
    ) -> Result<&mut Value, String> {
        let i = self.index(parameter)?;
        self.reserve(self.keys[i].len())?;
        let p = &self.source[i];
        let values = self.keys[i]
            .iter()
            .map(|v| {
                let t = (v - p.min) / (p.max - p.min);
                vec![json!(from_to[0] * (1.0 - t) + from_to[1] * t)]
            })
            .collect();
        Ok(self.bind(i, target, channel, values))
    }

    pub(super) fn warp(&mut self, target: usize, w: &Warp, components: usize, factor: [f64; 2]) -> Result<(), String> {
        let i = self.index(&w.parameter)?;
        self.reserve(self.keys[i].len() * components / 2)?;
        if w.keyforms.iter().any(|k| k.offsets.len() != components) {
            return Err(format!("wrong Iki offset count for {:?}", w.parameter));
        }
        let values = self.keys[i]
            .iter()
            .map(|&value| {
                let next = w.keyforms.partition_point(|k| k.value < value);
                let a = &w.keyforms[next.saturating_sub(1)];
                let b = &w.keyforms[next.min(w.keyforms.len() - 1)];
                let t = if a.value == b.value { 0.0 } else { (value - a.value) / (b.value - a.value) };
                let offsets = a.offsets.iter().zip(&b.offsets).map(|(x, y)| x * (1.0 - t) + y * t);
                vec![cell(offsets, factor)]
            })
            .collect();
        self.bind(i, target, "deform", values);
        Ok(())
    }

    // Link the two original controls to a vector parameter. Every node with the same key grid can
    // share it. INX clamps to the first and last stops just as Iki does outside a partial axis.
    fn pair(&mut self, w: &Joint) -> Result<usize, String> {
        let sources = [self.index(&w.parameter)?, self.index(&w.parameter_y)?];
        let stops = [&w.values_x, &w.values_y];
        if sources[0] == sources[1] {
            return Err("Iki warp2d needs two different parameters".into());
        }
        for axis in 0..2 {
            check_keys(&self.source[sources[axis]], stops[axis], 2)?;
        }
        let axes = Axes { sources, stops: stops.map(|v| v.iter().map(|n| n.to_bits()).collect()) };
        if let Some(&id) = self.pairs.get(&axes) {
            return Ok(id);
        }
        let i = self.params.len();
        if i >= MAX_ELEMENTS {
            return Err("too many Iki parameter grids".into());
        }
        let id = self.first + i;
        let min = stops.map(|v| v[0]);
        let max = stops.map(|v| v[v.len() - 1]);
        let defaults = [0, 1].map(|a| self.source[sources[a]].default.clamp(min[a], max[a]));
        let mut name = format!("Iki XY {id}");
        while self.indices.contains_key(name.as_str()) {
            name.push('_');
        }
        self.params.push(json!({"uuid":id, "name":name, "min":min,"max":max,
            "defaults":defaults,"is_vec2":true,"merge_mode":"Additive",
            "axis_points":[normalized(stops[0])?, normalized(stops[1])?],"bindings":[]}));
        for axis in 0..2 {
            let p = &self.source[sources[axis]];
            self.linear(&p.id, id, ["X", "Y"][axis], [p.min, p.max])?;
        }
        self.pairs.insert(axes, i);
        Ok(i)
    }

    pub(super) fn joint(
        &mut self,
        target: usize,
        w: &Joint,
        components: usize,
        factor: [f64; 2],
    ) -> Result<(), String> {
        let i = self.pair(w)?;
        let (nx, ny) = (w.values_x.len(), w.values_y.len());
        if w.keyforms2d.len() != nx * ny || w.keyforms2d.iter().any(|k| k.offsets.len() != components) {
            return Err("invalid Iki warp2d dimensions or offsets".into());
        }
        self.reserve(nx * ny * components / 2)?;
        // Iki stores row-major cells, whereas INX stores one column per X stop.
        let values = (0..nx)
            .map(|x| (0..ny).map(|y| cell(w.keyforms2d[y * nx + x].offsets.iter().copied(), factor)).collect())
            .collect();
        self.bind(i, target, "deform", values);
        Ok(())
    }
}

fn cell(mut values: impl Iterator<Item = f64>, factor: [f64; 2]) -> Value {
    let mut pairs = Vec::new();
    while let (Some(x), Some(y)) = (values.next(), values.next()) {
        pairs.push(json!([x * factor[0], -y * factor[1]]));
    }
    Value::Array(pairs)
}
