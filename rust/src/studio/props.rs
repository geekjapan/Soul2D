use crate::scene_deform::{self, SceneDeform};
use crate::{bone_deform, deformers, required_quad};
use serde::Deserialize;
use serde_json::Value;

const SLOTS: usize = 8;

#[derive(Default)]
pub(super) struct Assets {
    images: [Option<Image>; SLOTS],
}

struct Image {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prop {
    slot: usize,
    node: Option<u32>,
    x: f64,
    y: f64,
    size: f64,
    angle: f64,
    opacity: f64,
    behind: bool,
}

struct Draw<'a> {
    image: &'a Image,
    center: [f64; 2],
    width: f64,
    radians: f64,
    opacity: f64,
    behind: bool,
}

struct Anchor {
    center: [f64; 2],
    rotation: f64,
    opacity: f64,
}

impl Assets {
    pub(super) fn put(&mut self, slot: usize, width: u32, height: u32, pixels: Vec<u8>) -> Result<(), String> {
        let target = self.images.get_mut(slot).ok_or("Invalid Studio prop slot")?;
        if !(1..=1024).contains(&width)
            || !(1..=1024).contains(&height)
            || pixels.len() != (width * height * 4) as usize
        {
            return Err("Invalid Studio prop dimensions or RGBA length".into());
        }
        *target = Some(Image {
            width: width as usize,
            height: height as usize,
            pixels,
        });
        Ok(())
    }

    pub(super) fn paint(
        &self,
        pixels: &mut [u8],
        model: &Value,
        scene: &SceneDeform,
        request: &Value,
    ) -> Result<(), String> {
        let props = request["props"]
            .as_array()
            .filter(|v| v.len() <= SLOTS)
            .ok_or("Expected up to eight Studio props")?;
        if props.is_empty() {
            return Ok(());
        }
        let side = request["width"]
            .as_u64()
            .filter(|n| (1..=1080).contains(n))
            .ok_or("Invalid Studio frame size")?;
        if request["height"].as_u64() != Some(side) || pixels.len() != (side * side * 4) as usize {
            return Err("Invalid Studio prop layer".into());
        }
        let [x0, y0, x1, y1] = required_quad(request, "bounds")?;
        let zoom = request["zoom"]
            .as_f64()
            .filter(|n| (0.75..=5.0).contains(n))
            .ok_or("Invalid Studio zoom")?;
        let span = side as f64;
        let scale = [span / (x1 - x0), span / (y1 - y0)];
        if scale.iter().any(|s| !s.is_finite() || *s <= 0.0) {
            return Err("Invalid Studio prop bounds".into());
        }

        let mut used = [false; SLOTS];
        let mut draws = Vec::with_capacity(props.len());
        for raw in props {
            let prop = Prop::deserialize(raw).map_err(|error| format!("Invalid Studio prop: {error}"))?;
            if raw.get("node").is_none()
                || !(-1.5..=1.5).contains(&prop.x)
                || !(-1.5..=1.5).contains(&prop.y)
                || !(0.01..=1.5).contains(&prop.size)
                || !(-180.0..=180.0).contains(&prop.angle)
                || !(0.0..=1.0).contains(&prop.opacity)
            {
                return Err("Invalid Studio prop placement".into());
            }
            let image = self
                .images
                .get(prop.slot)
                .and_then(Option::as_ref)
                .ok_or("Missing Studio prop image")?;
            if used[prop.slot] {
                return Err("Duplicate Studio prop slot".into());
            }
            used[prop.slot] = true;
            let (origin, rotation, basis, opacity) = if let Some(id) = prop.node {
                let Some(anchor) = anchor(model, scene, id)? else {
                    continue;
                };
                let [x, y] = anchor.center;
                (
                    [(x - x0) * scale[0], (y - y0) * scale[1]],
                    anchor.rotation,
                    span * zoom,
                    anchor.opacity,
                )
            } else {
                ([span * 0.5; 2], 0.0, span, 1.0)
            };
            let (sin, cos) = rotation.sin_cos();
            let center = [
                origin[0] + basis * (cos * prop.x - sin * prop.y),
                origin[1] + basis * (sin * prop.x + cos * prop.y),
            ];
            if center.iter().any(|v| !v.is_finite()) {
                return Err("Non-finite Studio prop position".into());
            }
            draws.push(Draw {
                image,
                center,
                width: prop.size * basis,
                radians: rotation + prop.angle.to_radians(),
                opacity: prop.opacity * opacity,
                behind: prop.behind,
            });
        }

        for draw in draws
            .iter()
            .rev()
            .filter(|d| d.behind)
            .chain(draws.iter().filter(|d| !d.behind))
        {
            draw.paint(pixels, side as usize);
        }
        Ok(())
    }
}

fn anchor(model: &Value, scene: &SceneDeform, id: u32) -> Result<Option<Anchor>, String> {
    // Disabled mask and weld sources can still have evaluated matrices.
    fn find(node: &Value, id: u32, inherited: f64) -> Option<(&Value, f64)> {
        let inherited = if node["enabled"] == false { 0.0 } else { inherited };
        let alpha = node["opacity"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) * inherited;
        if node["uuid"].as_u64() == Some(u64::from(id)) {
            return Some((node, alpha));
        }
        let composite = matches!(node["type"].as_str(), Some("Composite" | "DynamicComposite"));
        let opacity = if composite { alpha } else { inherited };
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find(child, id, opacity))
    }
    let (node, opacity) = find(&model["nodes"], id, 1.0).ok_or_else(|| format!("Unknown Studio prop node {id}"))?;
    if opacity * 255.0 < 0.5 {
        return Ok(None);
    }
    let matrix = *scene
        .world_matrices
        .get(&id)
        .ok_or_else(|| format!("Missing pose for Studio prop node {id}"))?;
    let [x, y, _] = bone_deform::transform_point(matrix, [0.0; 3])?;
    let mut center = [x, y];
    let rotation = matrix[1][0].atan2(matrix[0][0]);
    if node["type"] == "Part" {
        let points = scene_deform::geometry_points(node, id)?;
        let [ox, oy] = deformers::mesh_origin(node.get("mesh"))?;
        let local = scene.local_offsets.get(&id);
        let world = scene.world_offsets.get(&id);
        if [local, world]
            .into_iter()
            .flatten()
            .any(|offsets| offsets.len() != points.len())
        {
            return Err(format!("Mismatched mesh offsets for Studio prop node {id}"));
        }
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for (i, [x, y]) in points.iter().enumerate() {
            let [dx, dy] = local.map_or([0.0; 2], |offsets| offsets[i]);
            let [x, y, _] = bone_deform::transform_point(matrix, [x + dx - ox, y + dy - oy, 0.0])?;
            let [wx, wy] = world.map_or([0.0; 2], |offsets| offsets[i]);
            for (axis, value) in [x + wx, y + wy].into_iter().enumerate() {
                if !value.is_finite() {
                    return Err("Non-finite Studio prop anchor".into());
                }
                low[axis] = low[axis].min(value);
                high[axis] = high[axis].max(value);
            }
        }
        if !points.is_empty() {
            center = std::array::from_fn(|i| low[i].midpoint(high[i]));
        }
    }
    Ok(Some(Anchor {
        center,
        rotation,
        opacity,
    }))
}

impl Draw<'_> {
    fn paint(&self, pixels: &mut [u8], side: usize) {
        if self.opacity == 0.0 {
            return;
        }
        let [cx, cy] = self.center;
        let (sin, cos) = self.radians.sin_cos();
        let w = self.image.width as f64;
        let h = self.image.height as f64;
        let scale = self.width / w;
        let clip = |center: f64, extent: f64| {
            let half = extent * scale * 0.5;
            ((center - half).floor() as usize).min(side)..((center + half).ceil() as usize).min(side)
        };
        let columns = clip(cx, w * cos.abs() + h * sin.abs());
        let rows = clip(cy, h * cos.abs() + w * sin.abs());
        for y in rows {
            let dy = (y as f64 + 0.5 - cy) / scale;
            for x in columns.clone() {
                let dx = (x as f64 + 0.5 - cx) / scale;
                let u = dx * cos + dy * sin + w * 0.5;
                let v = dy * cos - dx * sin + h * 0.5;
                if !(0.0..w).contains(&u) || !(0.0..h).contains(&v) {
                    continue;
                }
                let offset = (y * side + x) * 4;
                let dst = &mut pixels[offset..offset + 4];
                let da = f64::from(dst[3]) / 255.0;
                let weight = if self.behind {
                    self.opacity * (1.0 - da)
                } else {
                    self.opacity
                };
                if weight == 0.0 {
                    continue;
                }
                let src = self.image.sample(u, v);
                let sa = src[3] * weight;
                if sa * 255.0 < 0.5 {
                    continue;
                }
                let retained = if self.behind { da } else { da * (1.0 - sa) };
                let alpha = sa + retained;
                for i in 0..3 {
                    dst[i] = ((src[i] * weight + f64::from(dst[i]) * retained) / alpha).round() as u8;
                }
                dst[3] = (alpha * 255.0).round() as u8;
            }
        }
    }
}

impl Image {
    // Interpolate premultiplied colors so transparent texels cannot tint an edge.
    fn sample(&self, u: f64, v: f64) -> [f64; 4] {
        let axis = |p: f64, n: usize| {
            let p = (p - 0.5).clamp(0.0, (n - 1) as f64);
            (p as usize, (p as usize + 1).min(n - 1), p.fract())
        };
        let (x0, x1, tx) = axis(u, self.width);
        let (y0, y1, ty) = axis(v, self.height);
        let mut sample = [0.0; 4];
        for (y, wy) in [(y0, 1.0 - ty), (y1, ty)] {
            for (x, wx) in [(x0, 1.0 - tx), (x1, tx)] {
                let index = (y * self.width + x) * 4;
                let alpha = f64::from(self.pixels[index + 3]) * wx * wy / 255.0;
                for i in 0..3 {
                    sample[i] += f64::from(self.pixels[index + i]) * alpha;
                }
                sample[3] += alpha;
            }
        }
        sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn prop(slot: usize, behind: bool) -> Value {
        json!({"slot":slot,"node":null,"x":0,"y":0,"size":1,"angle":0,"opacity":1,"behind":behind})
    }

    fn frame(side: usize, props: Value) -> Value {
        json!({"width":side,"height":side,"bounds":[0,0,side,side],"zoom":1,"props":props})
    }

    fn visible_pixels(
        images: &Assets,
        model: &Value,
        scene: &SceneDeform,
        draw: &Value,
    ) -> Vec<(usize, usize, [u8; 4])> {
        let mut layer = [0; 8 * 8 * 4];
        images.paint(&mut layer, model, scene, draw).unwrap();
        layer
            .chunks_exact(4)
            .enumerate()
            .filter(|(_, rgba)| rgba[3] != 0)
            .map(|(i, rgba)| (i % 8, i / 8, rgba.try_into().unwrap()))
            .collect()
    }

    #[test]
    fn attached_image_and_offset_rotate_with_the_parent_and_hide_with_it() {
        let mut model = crate::empty_model();
        model["nodes"]["transform"]["trans"] = json!([2.5, 2.5, 0]);
        model["nodes"]["children"] = json!([{
            "uuid":2, "type":"Node", "transform":{"trans":[1,0,0],"rot":[0,0,0],"scale":[1,1]}
        }]);
        let mut images = Assets::default();
        let (red, green, blue) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]);
        images.put(0, 3, 1, [red, green, blue].concat()).unwrap();
        let mut draw = frame(8, json!([prop(0, false)]));
        draw["zoom"] = json!(2);
        draw["props"][0]["node"] = json!(2);
        draw["props"][0]["size"] = json!(0.1875);
        draw["props"][0]["x"] = json!(0.0625);
        let pose = scene_deform::evaluate(&model, &Default::default()).unwrap();
        assert_eq!(
            visible_pixels(&images, &model, &pose, &draw),
            [(3, 2, red), (4, 2, green), (5, 2, blue)]
        );
        model["nodes"]["transform"]["trans"] = json!([3.5, 3.5, 0]);
        model["nodes"]["transform"]["rot"][2] = json!(std::f64::consts::FRAC_PI_2);
        let pose = scene_deform::evaluate(&model, &Default::default()).unwrap();
        assert_eq!(
            visible_pixels(&images, &model, &pose, &draw),
            [(3, 4, red), (3, 5, green), (3, 6, blue)]
        );
        draw["props"][0]["angle"] = json!(-90);
        assert_eq!(
            visible_pixels(&images, &model, &pose, &draw),
            [(2, 5, red), (3, 5, green), (4, 5, blue)]
        );
        model["nodes"]["enabled"] = json!(false);
        assert!(visible_pixels(&images, &model, &pose, &draw).is_empty());
        model["nodes"]["enabled"] = json!(true);
        model["nodes"]["type"] = json!("Composite");
        model["nodes"]["opacity"] = json!(0);
        assert!(visible_pixels(&images, &model, &pose, &draw).is_empty());
        model["nodes"]["opacity"] = json!(0.5);
        model["nodes"]["children"][0]["opacity"] = json!(0.5);
        draw["props"][0]["opacity"] = json!(0.5);
        let faded = visible_pixels(&images, &model, &pose, &draw);
        assert_eq!(faded.len(), 3);
        assert!(faded.iter().all(|p| p.2[3] == 32));
        model["nodes"]["children"][0]["opacity"] = json!(5.78e-8);
        assert!(visible_pixels(&images, &model, &pose, &draw).is_empty());
    }

    #[test]
    fn part_anchor_tracks_the_projected_mesh_including_local_and_world_forms() {
        let mut model = crate::empty_model();
        model["nodes"]["children"] = json!([{
            "uuid":2, "type":"Part", "transform":{"trans":[0.5,0.5,0],"rot":[0,0,0],"scale":[2,2]},
            "mesh":{"verts":[2,2, 4,2, 2,4], "indices":[0,1,2], "origin":[2,2]}
        }]);
        let mut images = Assets::default();
        let color = [5, 10, 15, 255];
        images.put(0, 1, 1, color.to_vec()).unwrap();
        let mut draw = frame(8, json!([prop(0, false)]));
        draw["props"][0]["node"] = json!(2);
        draw["props"][0]["size"] = json!(0.125);
        let rest = scene_deform::evaluate(&model, &Default::default()).unwrap();
        assert_eq!(visible_pixels(&images, &model, &rest, &draw), [(2, 2, color)]);
        let mut pose = scene_deform::evaluate(&model, &[(2, vec![[1.0, 0.0]; 3])].into()).unwrap();
        pose.world_offsets.insert(2, vec![[0.0, 1.0]; 3]);
        assert_eq!(visible_pixels(&images, &model, &pose, &draw), [(4, 3, color)]);
        draw["bounds"] = json!([2, 1, 6, 5]);
        draw["zoom"] = json!(2);
        assert_eq!(
            visible_pixels(&images, &model, &pose, &draw),
            [(4, 4, color), (5, 4, color), (4, 5, color), (5, 5, color)]
        );
        draw["props"][0]["node"] = Value::Null;
        draw["props"][0]["x"] = json!(0.0625);
        draw["props"][0]["y"] = json!(-0.0625);
        assert_eq!(visible_pixels(&images, &model, &pose, &draw), [(4, 3, color)]);
    }

    #[test]
    fn bilinear_samples_preserve_straight_color_and_apply_opacity_once() {
        let mut images = Assets::default();
        images
            .put(
                0,
                2,
                2,
                vec![200, 40, 0, 255, 0, 0, 255, 0, 0, 0, 255, 0, 0, 60, 100, 255],
            )
            .unwrap();
        let mut draw = frame(1, json!([prop(0, false)]));
        draw["props"][0]["opacity"] = json!(0.5);
        let mut pixel = [0; 4];
        images
            .paint(&mut pixel, &Value::Null, &SceneDeform::default(), &draw)
            .unwrap();
        assert_eq!(pixel, [100, 50, 50, 64]);
        draw["props"][0]["opacity"] = json!(0);
        images
            .paint(&mut pixel, &Value::Null, &SceneDeform::default(), &draw)
            .unwrap();
        assert_eq!(pixel, [100, 50, 50, 64]);
    }

    #[test]
    fn last_prop_on_each_side_is_nearest_the_viewer() {
        let mut images = Assets::default();
        images.put(0, 1, 1, vec![255, 0, 0, 255]).unwrap();
        images.put(1, 1, 1, vec![0, 255, 0, 255]).unwrap();
        for (behind, expected) in [(true, [0, 127, 128, 255]), (false, [0, 255, 0, 255])] {
            let draw = frame(1, json!([prop(0, behind), prop(1, behind)]));
            let mut pixel = [0, 0, 255, 128];
            images
                .paint(&mut pixel, &Value::Null, &SceneDeform::default(), &draw)
                .unwrap();
            assert_eq!(pixel, expected);
        }
        let mut draw = frame(1, json!([prop(0, false), prop(1, true)]));
        draw["props"][0]["opacity"] = json!(0.25);
        let mut pixel = [0, 0, 255, 128];
        images
            .paint(&mut pixel, &Value::Null, &SceneDeform::default(), &draw)
            .unwrap();
        assert_eq!(pixel, [64, 95, 96, 255]);
    }

    #[test]
    fn malformed_uploads_and_frames_leave_images_and_layer_intact() {
        let mut images = Assets::default();
        images.put(0, 1, 1, vec![5, 10, 15, 255]).unwrap();
        images.put(7, 1, 1, vec![1; 4]).unwrap();
        for (slot, w, h, len) in [
            (8, 1, 1, 4),
            (0, 0, 1, 0),
            (0, 1, 1025, 4100),
            (0, 1, 1, 3),
            (0, 1, 1, 5),
        ] {
            assert!(images.put(slot, w, h, vec![0; len]).is_err());
        }
        let mut pixel = [1, 2, 3, 4];
        let scene = SceneDeform::default();
        let model = crate::empty_model();
        let mut draw = frame(1, json!([prop(0, false), prop(7, true)]));
        for (field, bad) in [
            ("slot", json!(0)),
            ("slot", json!(5)),
            ("slot", json!(8)),
            ("node", json!(99)),
            ("node", json!("1")),
            ("x", json!(-1.51)),
            ("y", json!(1.51)),
            ("size", json!(0.009)),
            ("size", json!(1.51)),
            ("angle", json!(181)),
            ("opacity", json!(-0.01)),
            ("behind", json!(1)),
            ("path", json!("bad")),
        ] {
            draw["props"][1] = prop(7, true);
            draw["props"][1][field] = bad;
            assert!(images.paint(&mut pixel, &model, &scene, &draw).is_err(), "{draw}");
        }
        let valid = frame(1, json!([prop(0, false)]));
        for (field, bad) in [
            ("props", json!(vec![prop(0, false); 9])),
            ("height", json!(2)),
            ("bounds", json!([0, 0, 0, 1])),
            ("zoom", json!(5.01)),
            ("zoom", serde_json::from_str("1e500").unwrap()),
        ] {
            let mut draw = valid.clone();
            draw[field] = bad;
            assert!(images.paint(&mut pixel, &model, &scene, &draw).is_err(), "{draw}");
        }
        assert!(images.paint(&mut pixel[..3], &model, &scene, &valid).is_err());
        assert_eq!(pixel, [1, 2, 3, 4]);
        images.paint(&mut pixel, &model, &scene, &valid).unwrap();
        assert_eq!(pixel, [5, 10, 15, 255]);
    }
}
