use super::{paint, Eye, Guide, Layer, Motion, Point};
use crate::{mesh_edit, model_import};
use serde_json::{json, Value};
use std::collections::BTreeMap;

struct Control {
    key: &'static [f64],
    range: f64,
    rest: f64,
    bindings: Vec<Value>,
}

impl Control {
    fn new(name: &str) -> Self {
        let (key, range, rest): (&'static [f64], f64, f64) = match name {
            "ParamAngleX" | "ParamAngleY" | "ParamAngleZ" => (&[-1.0, 0.0, 1.0], 30.0, 0.0),
            "ParamBodyAngleX" | "ParamBodyAngleY" | "ParamBodyAngleZ" => (&[-1.0, 0.0, 1.0], 10.0, 0.0),
            "ParamEyeLOpen" | "ParamEyeROpen" => (&[0.0, 0.24, 1.0], 1.0, 1.0),
            "ParamMouthOpenY" => (&[0.0, 0.15, 1.0], 1.0, 0.0),
            "ParamWristL" | "ParamWristR" => (&[-1.0, -0.5, 0.0, 0.5, 1.0], 1.0, 0.0),
            "ParamBreath" | "ParamCheek" | "ParamMouthRound" => (&[0.0, 1.0], 1.0, 0.0),
            "ParamHandLVisible" | "ParamHandRVisible" | "ParamHandLOpen" | "ParamHandROpen" | "ParamElbowL"
            | "ParamElbowR" | "ParamPinchL" | "ParamPinchR" => (&[0.0, 1.0], 1.0, 0.0),
            "ParamThumbL" | "ParamThumbR" | "ParamIndexL" | "ParamIndexR" | "ParamMiddleL" | "ParamMiddleR"
            | "ParamRingL" | "ParamRingR" | "ParamLittleL" | "ParamLittleR" => (&[0.0, 0.45, 1.0], 1.0, 0.0),
            _ => (&[-1.0, 0.0, 1.0], 1.0, 0.0),
        };
        Self {
            key,
            range,
            rest,
            bindings: Vec::new(),
        }
    }

    fn bind(&mut self, id: u32, property: &str, sample: impl Fn(f64) -> Value) {
        let mut binding = json!({"node":id,"param_name":property,"interpolate_mode":"Linear",
            "isSet":vec![[true];self.key.len()]});
        binding["values"] = Value::Array(self.key.iter().map(|&k| Value::Array(vec![sample(k)])).collect());
        self.bindings.push(binding);
    }

    fn finish(self, name: &str, id: usize) -> Value {
        let start = self.key[0];
        let points: Vec<_> = self.key.iter().map(|k| (k - start) / (1.0 - start)).collect();
        let mut param = json!({"uuid":id,"name":name,"defaults":[self.rest,0],"min":[start*self.range,0],
            "max":[self.range,1],"is_vec2":false,"merge_mode":"Additive","axis_points":[points,[0]]});
        param["bindings"] = Value::Array(self.bindings);
        param
    }
}

type Controls = BTreeMap<&'static str, Control>;

struct Part<'a> {
    id: u32,
    points: &'a [Point],
    controls: &'a mut Controls,
}

impl Part<'_> {
    fn scalar(&mut self, name: &'static str, property: &str, sample: impl Fn(f64) -> f64) {
        let control = self.controls.entry(name).or_insert_with(|| Control::new(name));
        control.bind(self.id, property, |k| json!(sample(k)));
    }

    fn deform(&mut self, name: &'static str, sample: impl Fn(Point, f64) -> Point) {
        let control = self.controls.entry(name).or_insert_with(|| Control::new(name));
        control.bind(self.id, "deform", |k| {
            Value::Array(self.points.iter().map(|&p| json!(sample(p, k))).collect())
        });
    }
}

fn sway(part: &mut Part, guide: &Guide, layer: &Layer) {
    let d = guide.spacing();
    if let Some(name) = layer.name.strip_prefix("Front.") {
        let Some(overlay) = guide.overlays.iter().find(|o| o.name == name) else {
            return;
        };
        let fall = |y: f64| smooth((y - layer.top as f64) / f64::from(layer.image.height()));
        let (primary, specific) = match overlay.motion {
            Motion::Fixed => return,
            Motion::Front => ("Hair1", None),
            Motion::Left => ("Hair2", Some("ParamHairSideL")),
            Motion::Right => ("Hair2", Some("ParamHairSideR")),
            Motion::Cloth => ("ParamCloth", None),
        };
        let amount = (f64::from(layer.image.height()) * 0.08).min(d * 0.11);
        part.deform(primary, |[_, y], k| [fall(y) * amount * k, 0.0]);
        if let Some(control) = specific {
            part.deform(control, |[_, y], k| {
                [fall(y) * amount * 0.65 * k, -fall(y) * amount * k.abs() * 0.16]
            });
        }
        return;
    }
    let mid = (guide.eyes[0].iris[0] + guide.eyes[1].iris[0]) * 0.5;
    let brow = (guide.eyes[0].iris[1] + guide.eyes[1].iris[1]) * 0.5 - d * 0.5;
    let side = |x: f64| smooth(((x - mid).abs() / d - 0.9) / 0.72);
    if layer.name == "Head" {
        part.deform("Hair1", |[x, y], k| {
            [k * d * 0.045 * smooth((brow - y) / d) * side(x), 0.0]
        });
    }
    part.deform("Hair2", |[x, y], k| {
        [k * d * 0.065 * side(x) * smooth((y - brow) / (1.7 * d)), 0.0]
    });
    if layer.name == "Body" {
        let lower = |y: f64| smooth((y - f64::from(layer.top)) / d);
        part.deform("ParamCloth", |[x, y], k| {
            [k * d * 0.038 * lower(y), -k * d * 0.027 * lower(y) * side(x)]
        });
    }
}

pub(super) fn build(guide: &Guide, layers: &[Layer]) -> Result<model_import::Merged, String> {
    let images = layers
        .iter()
        .map(|layer| {
            let mut image = model_import::image_from_rgba(layer.name.clone(), layer.name.clone(), layer.image.clone())?;
            image.trans = [
                f64::from(layer.left) + (f64::from(image.width) - f64::from(guide.size[0])) * 0.5,
                f64::from(layer.top) + (f64::from(image.height) - f64::from(guide.size[1])) * 0.5,
                0.0,
            ];
            Ok::<_, String>(image)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut project = model_import::add_image_parts(&crate::empty_model(), &[], 1, &images)?;
    drop(images);
    let mut controls = Controls::new();
    let d = guide.spacing();
    let mut root = Part {
        id: 1,
        points: &[],
        controls: &mut controls,
    };
    root.scalar("ParamBodyAngleX", "transform.t.x", |k| k * d * 0.125);
    root.scalar("ParamBodyAngleY", "transform.t.y", |k| -k * d * 0.065);
    root.scalar("ParamBodyAngleZ", "transform.r.z", |k| k * 0.054);
    root.scalar("ParamBreath", "transform.t.y", |k| -k * d * 0.031);
    if guide.gloves.is_some() {
        root.scalar("ParamLeanX", "transform.r.z", |k| k * 0.1);
        root.scalar("ParamLeanY", "transform.t.y", |k| k * d * 0.12);
        root.scalar("ParamHipX", "transform.t.x", |k| k * d * 0.18);
        root.scalar("ParamHipZ", "transform.r.z", |k| k * 0.078);
    }
    let parts = project.model["nodes"]["children"]
        .as_array_mut()
        .ok_or("Missing portrait parts")?;
    let mut count = 0;
    for (i, (node, layer)) in parts.iter_mut().zip(layers).enumerate() {
        node["zsort"] = json!(-(i as f64));
        let points = mesh(guide, layer, node)?;
        count += points.len();
        if count > 32000 {
            return Err("Reduce the number or extent of foreground masks to fit 32000 vertices".into());
        }
        let mut part = Part {
            id: project.created[i],
            points: &points,
            controls: &mut controls,
        };
        let name = layer.name.as_str();
        if let Some(rest) = name.strip_prefix("Glove.") {
            let (side, digit) = rest.split_once('.').ok_or("Missing glove side")?;
            glove(&mut part, node, layer, guide, side, digit)?;
            continue;
        }
        head(&mut part, guide);
        if name == "Body" && guide.gloves.is_some() {
            let mid = guide.size[0] as f64 * 0.5;
            for (key, direction) in [("ParamShoulderL", 1.0), ("ParamShoulderR", -1.0)] {
                part.deform(key, |[x, y], k| {
                    let across = smooth((x - mid) * direction / d);
                    let vertical = ((y - guide.chin[1]) / d - 1.0).abs().min(1.0);
                    [0.0, -k * d * 0.14 * across * (1.0 - smooth(vertical))]
                });
            }
        }
        if name == "Head" || name == "Body" || name.starts_with("Front.") {
            sway(&mut part, guide, layer);
        } else if matches!(name, "Lip.Top" | "Lip.Bottom" | "Mouth" | "Tongue" | "Teeth") {
            speech(&mut part, guide, name);
        } else if let Some((kind, side)) = name.split_once('.') {
            if let Some(mask) = super::clip_base(layers, i)? {
                node["masks"] = json!([{"source":project.created[mask],"mode":"Mask"}]);
            }
            let guide_eye = &guide.eyes[usize::from(side == "R")];
            eye(&mut part, guide_eye, layer, kind, side == "L");
        }
    }
    project.model["param"] = Value::Array(
        controls
            .into_iter()
            .enumerate()
            .map(|(i, (name, control))| control.finish(name, 100 + i))
            .collect(),
    );
    if guide.gloves.is_some() {
        project.model["animations"] = json!({"Wave":wave(&project.model["param"])?});
    }
    Ok(project)
}

fn glove(
    part: &mut Part<'_>,
    node: &mut Value,
    layer: &Layer,
    guide: &Guide,
    side: &str,
    digit: &str,
) -> Result<(), String> {
    let gloves = guide.gloves.as_ref().ok_or("Missing wrist coordinates")?;
    let left = side == "L";
    let [x, y] = if left { gloves.left } else { gloves.right };
    let w = gloves.width;
    let sign = if left { 1.0 } else { -1.0 };
    node["mesh"]["origin"] = json!([
        x - layer.left as f64 - layer.image.width() as f64 * 0.5,
        y - layer.top as f64 - layer.image.height() as f64 * 0.5
    ]);
    node["transform"]["trans"] = json!([x - guide.size[0] as f64 * 0.5, y - guide.size[1] as f64 * 0.5, 0]);
    let axis = |l: &'static str, r: &'static str| if left { l } else { r };
    part.scalar(axis("ParamHandLVisible", "ParamHandRVisible"), "opacity", |k| k);
    let wrist = axis("ParamWristL", "ParamWristR");
    let travel = [
        (axis("ParamHandLX", "ParamHandRX"), 0.55, 0.0),
        (axis("ParamHandLY", "ParamHandRY"), 0.0, -0.92),
        (axis("ParamArmL", "ParamArmR"), 0.0, -1.22),
        (axis("ParamShoulderL", "ParamShoulderR"), 0.0, -0.18),
        (axis("ParamElbowL", "ParamElbowR"), -sign * 0.39, -0.43),
    ];
    if digit == "Cuff" {
        // Keep the raised forearm connected. Follow a descending wrist to avoid folding the sleeve inside out.
        let follow = |v| 1.0 - smooth(((v - y) / w - 0.28) / 0.56);
        for (name, dx, dy) in travel {
            part.deform(name, |[_, v], k| {
                let f = follow(v);
                [w * k * dx * f, w * k * dy * if k < 0.0 { 1.0 } else { f }]
            });
        }
        part.deform(wrist, |[u, v], k| {
            let (s, c) = libm::sincos(k * 0.77);
            let (a, b) = ((u - x) * follow(v), (v - y) * follow(v));
            [(c - 1.0) * a - s * b, s * a + (c - 1.0) * b]
        });
        return Ok(());
    }
    part.scalar(wrist, "transform.r.z", |k| k * 0.77);
    for (name, dx, dy) in travel {
        if dx != 0.0 {
            part.scalar(name, "transform.t.x", |k| w * k * dx);
        }
        if dy != 0.0 {
            part.scalar(name, "transform.t.y", |k| w * k * dy);
        }
    }
    let (name, spread) = match digit {
        "Thumb" => (axis("ParamThumbL", "ParamThumbR"), -0.095),
        "Index" => (axis("ParamIndexL", "ParamIndexR"), -0.062),
        "Middle" => (axis("ParamMiddleL", "ParamMiddleR"), 0.0),
        "Ring" => (axis("ParamRingL", "ParamRingR"), 0.043),
        "Little" => (axis("ParamLittleL", "ParamLittleR"), 0.091),
        "Palm" => return Ok(()),
        _ => return Err("Unknown glove component".into()),
    };
    part.deform(name, |p, k| gloves.curl(side, digit, p, k));
    part.deform(axis("ParamHandLOpen", "ParamHandROpen"), |[_, v], k| {
        [sign * spread * w * k * smooth((y - v) / w - 0.81), 0.0]
    });
    if matches!(digit, "Thumb" | "Index") {
        part.deform(axis("ParamPinchL", "ParamPinchR"), |p, k| {
            gloves.pinch(side, digit, p, k)
        });
    }
    Ok(())
}

fn wave(params: &Value) -> Result<Value, String> {
    let params = params.as_array().ok_or("Missing gesture parameters")?;
    let lane = |name: &str, points: &[(u32, f64)]| -> Result<Value, String> {
        let param = params
            .iter()
            .find(|p| p["name"] == name)
            .ok_or("Missing gesture axis")?;
        let keys: Vec<_> = points
            .iter()
            .map(|(frame, value)| json!({"frame":frame,"value":value}))
            .collect();
        Ok(json!({"uuid":param["uuid"],"target":0,"interpolation":"Linear","keyframes":keys}))
    };
    let raise = [(0, 0.), (12, 1.), (74, 1.), (89, 0.)];
    let lanes = [
        lane("ParamHandLVisible", &[(0, 0.), (5, 1.), (84, 1.), (89, 0.)])?,
        lane("ParamArmL", &raise)?,
        lane("ParamElbowL", &raise)?,
        lane("ParamHandLOpen", &raise)?,
        lane(
            "ParamWristL",
            &[
                (0, 0.),
                (15, -0.42),
                (24, 0.33),
                (34, -0.42),
                (45, 0.33),
                (55, -0.42),
                (66, 0.33),
                (75, -0.26),
                (89, 0.),
            ],
        )?,
        lane("ParamLittleL", &[(0, 0.), (30, 0.37), (50, 0.), (70, 0.41), (89, 0.)])?,
        lane("ParamBodyAngleX", &[(0, 0.), (25, -5.), (50, -1.), (68, -5.), (89, 0.)])?,
    ];
    Ok(json!({"length":90,"timestep":1./30.,"lanes":lanes}))
}

fn axis(start: u32, length: u32, step: u32) -> Vec<f64> {
    let center = length as f64 * 0.5;
    let mut v = vec![-center];
    let mut k = step - start % step;
    while k < length {
        v.push(k as f64 - center);
        k += step;
    }
    v.push(center);
    v
}

fn mesh(guide: &Guide, layer: &Layer, node: &mut Value) -> Result<Vec<Point>, String> {
    let [w, h] = [layer.image.width(), layer.image.height()];
    let side = w.max(h);
    let step = if layer.name == "Body" || layer.name == "Head" || layer.name.starts_with("Front.") {
        (guide.spacing() / 8.0)
            .round()
            .max(guide.size[0].max(guide.size[1]) as f64 / 60.0)
            .ceil() as u32
    } else if layer.name.starts_with("UpperLid.") || layer.name.starts_with("LowerLid.") {
        // Resolve the narrow bend between the moving lash and the stationary edge.
        side.div_ceil(32).max(2)
    } else {
        side.div_ceil(16).max(2)
    };
    let grid = mesh_edit::regenerate_grid(&axis(layer.top, h, step), &axis(layer.left, w, step))?;
    let built = mesh_edit::build_mesh(&grid, Some([w, h]))?;
    mesh_edit::write_part(node, &built)?;
    let center = [layer.left as f64 + w as f64 * 0.5, layer.top as f64 + h as f64 * 0.5];
    Ok(built
        .vertices
        .iter()
        .map(|[x, y]| [x + center[0], y + center[1]])
        .collect())
}

fn smooth(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn head(part: &mut Part, guide: &Guide) {
    let d = guide.spacing();
    let [cx, cy] = guide.chin;
    let mx = (guide.eyes[0].iris[0] + guide.eyes[1].iris[0]) * 0.5;
    let my = (guide.eyes[0].iris[1] + guide.eyes[1].iris[1]) * 0.5;
    let [yaw, pitch, roll] = guide.angles;
    let follow = |y: f64| 1.0 - smooth((y - cy + d * 0.12) / (1.32 * d));
    let dome = |x: f64, y: f64| {
        let r = libm::hypot((x - mx) / d, (y - my) / (1.3 * d));
        1.0 - smooth((r - 0.1) / 1.9)
    };
    part.deform("ParamAngleX", |[x, y], k| {
        let side = ((x - mx) / d).clamp(-1.5, 1.5);
        let weight = follow(y) * yaw * d;
        [
            weight * (k * (0.045 + 0.19 * dome(x, y)) - k.abs() * 0.041 * side),
            -weight * 0.016 * side * k,
        ]
    });
    part.deform("ParamAngleY", |[x, y], k| {
        let weight = follow(y) * pitch * d;
        [
            weight * k * ((x - mx) / d).clamp(-1.5, 1.5) * 0.017,
            -weight * (k * (0.045 + 0.117 * dome(x, y)) + k.abs() * 0.025 * ((y - my) / d).clamp(-1.0, 1.0)),
        ]
    });
    part.deform("ParamAngleZ", |[x, y], k| {
        let angle = 0.175 * k * roll * follow(y);
        let (sin, cos) = libm::sincos(angle);
        [
            (x - cx) * (cos - 1.0) - (y - cy) * sin,
            (y - cy) * (cos - 1.0) + (x - cx) * sin,
        ]
    });
}

fn lid_shift(eye: &Eye, layer: &Layer, upper: bool, [x, y]: Point) -> f64 {
    let [l, t, r, b] = eye.rim;
    let width = r[0] - l[0];
    let (tip, sign) = if upper { (t, 1.0) } else { (b, -1.0) };
    let rim = paint::curve([l, tip, r], x);
    let distance = sign * (rim - y);
    let shift = paint::shut_y(eye, x) - rim + (rim - y) * 0.4;
    // A corner can travel away from the opening. Tapering that motion could invert a thin strip.
    if sign * shift <= 0.0 || distance <= 0.0 {
        return shift;
    }

    // Anchor the painted edge even when a brow or fringe shortens this column.
    let column = (x as u32).saturating_sub(layer.left).min(layer.image.width() - 1);
    let mut covered = (0..layer.image.height()).filter(|&row| layer.image.get_pixel(column, row)[3] != 0);
    let outer = if upper {
        covered.next()
    } else {
        covered.next_back().map(|row| row + 1)
    };
    let depth = outer.map_or(0.0, |row| sign * (rim - f64::from(layer.top + row)));
    let span = (0.88 * depth.min(0.5 * width)).max(1.0);
    let lash = (width * if upper { 0.15 } else { 0.07 }).min(0.55 * span);
    // Keep the lashes together. Spread the stretch across the skin with a mostly linear taper.
    let t = ((span - distance) / (span - lash)).clamp(0.0, 1.0);
    shift * (0.8 * t + 0.2 * smooth(t))
}

fn eye(part: &mut Part, eye: &Eye, layer: &Layer, kind: &str, left: bool) {
    let open = if left { "ParamEyeLOpen" } else { "ParamEyeROpen" };
    let width = eye.rim[2][0] - eye.rim[0][0];
    match kind {
        "Closed" => part.scalar(open, "opacity", |k| if k == 0.0 { 1.0 } else { 0.0 }),
        "Brow" => {
            let form = if left { "ParamBrowLForm" } else { "ParamBrowRForm" };
            part.scalar(form, "transform.t.y", |k| -k * width * 0.117);
            part.scalar(form, "transform.r.z", |k| k * if left { -0.11 } else { 0.11 });
        }
        "Blush" => part.scalar("ParamCheek", "opacity", |k| k),
        _ => {
            part.scalar(open, "opacity", |k| if k == 0.0 { 0.0 } else { 1.0 });
            if kind == "Iris" {
                let tilt = eye.rim[2][1] - eye.rim[0][1];
                part.scalar("ParamEyeBallX", "transform.t.x", |k| k * width * 0.093);
                part.scalar("ParamEyeBallX", "transform.t.y", |k| k * tilt * 0.093);
                part.scalar("ParamEyeBallY", "transform.t.y", |k| -k * width * 0.056);
            } else {
                let [l, _, r, _] = eye.rim;
                part.deform(open, |[x, y], k| {
                    if k == 1.0 {
                        return [0.0, 0.0];
                    }
                    let shift = match kind {
                        "UpperLid" | "LowerLid" => lid_shift(eye, layer, kind == "UpperLid", [x, y]),
                        _ => paint::shut_y(eye, x) - y,
                    };
                    let falloff = 1.0 - smooth(((x - l[0]).min(r[0] - x).min(0.0)).abs() / (0.30 * width));
                    [0.0, shift * (1.0 - k) * 0.97 * falloff]
                });
            }
        }
    }
}

fn speech(part: &mut Part, guide: &Guide, kind: &str) {
    let mouth = guide.mouth;
    let width = mouth[2][0] - mouth[0][0];
    let center = (mouth[2][0] + mouth[0][0]) * 0.5;
    let interior = matches!(kind, "Mouth" | "Teeth" | "Tongue");
    if interior {
        part.scalar("ParamMouthOpenY", "opacity", |k| if k == 0.0 { 0.0 } else { 1.0 });
    }
    part.deform("ParamMouthOpenY", |[x, y], k| {
        let (line, span) = paint::lip_shape(mouth, x);
        let shift = match kind {
            "Lip.Top" => -0.11 * span * k,
            "Lip.Bottom" => 0.27 * span * k,
            _ => (line - y) * (1.0 - k) * 0.97,
        };
        [0.0, shift]
    });
    part.deform("ParamMouthForm", |[x, _], k| {
        let side = ((x - center) / (width * 0.5)).clamp(-1.0, 1.0);
        [width * 0.043 * side * k, width * (0.021 - 0.12 * side * side) * k]
    });
    part.deform("ParamMouthWidth", |[x, _], k| [(x - center) * 0.17 * k, 0.0]);
    part.deform("ParamMouthRound", |[x, _], k| [(center - x) * 0.26 * k, 0.0]);
    for (name, direction) in [("ParamMouthLeft", -1.0), ("ParamMouthRight", 1.0)] {
        part.deform(name, |[x, _], k| {
            let weight = smooth((x - center) * direction * 2.0 / width);
            [0.0, -0.089 * weight * width * k]
        });
    }
}
