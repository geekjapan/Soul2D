use crate::animation::sample_track;
use serde::Serialize;
use serde_json::{json, Map, Value};

pub const IMAGE_CHANNELS: [&str; 10] =
    ["x", "y", "scale", "opacity", "scaleX", "scaleY", "rotate", "shear", "anchorX", "anchorY"];

fn channel(id: &Value) -> Result<&str, String> {
    id.as_str().filter(|id| IMAGE_CHANNELS.contains(id)).ok_or_else(|| "unknown image motion channel".into())
}

fn check_value(id: &str, value: &Value) -> Result<f64, String> {
    let value = value.as_f64().filter(|v| (*v as f32).is_finite()).ok_or("image motion needs a finite number")?;
    match id {
        "opacity" | "tension" if !(0.0..=1.0).contains(&value) => Err(format!("{id} must be in 0..=1")),
        "scale" | "scaleX" | "scaleY" if value as f32 <= 0.0 => Err(format!("{id} must be positive")),
        _ => Ok(value),
    }
}

pub(crate) fn edit(track: &mut Map<String, Value>, request: &Value) -> Result<(), String> {
    let (key, delete) = match (request.get("motionKey"), request.get("deleteMotionChannel")) {
        (None, None) => return Ok(()),
        (Some(_), Some(_)) => return Err("choose either motionKey or deleteMotionChannel".into()),
        (key, delete) => (key, delete),
    };
    let channels = track.entry("motion").or_insert_with(|| json!({})).as_object_mut().ok_or("invalid image motion")?;
    if let Some(id) = delete {
        channels.remove(channel(id)?).ok_or("image motion channel does not exist")?;
    }
    if let Some(key) = key {
        let fields = key.as_object().ok_or("motionKey must be an object")?;
        if fields.keys().any(|k| !matches!(k.as_str(), "id" | "frame" | "value" | "interpolation" | "tension")) {
            return Err("unknown motionKey field".into());
        }
        let id = channel(&key["id"])?;
        let frame = key["frame"].as_u64().ok_or("motionKey needs a nonnegative frame")?;
        let value = key.get("value").ok_or("motionKey requires value or null to delete")?;
        let curve = channels.entry(id).or_insert_with(|| json!({"keyframes":[]}));
        if let Some(mode) = key.get("interpolation") {
            if !mode.is_string() || !curve.is_object() {
                return Err("invalid image motion interpolation".into());
            }
            curve["interpolation"] = mode.clone();
        }
        let keys = curve.get_mut("keyframes").and_then(Value::as_array_mut).ok_or("invalid image keyframes")?;
        let index = keys.binary_search_by_key(&frame, |k| k["frame"].as_u64().unwrap_or(u64::MAX));
        if value.is_null() {
            if key.get("tension").is_some() || key.get("interpolation").is_some() {
                return Err("deleting a motion key accepts only id, frame and a null value".into());
            }
            keys.remove(index.map_err(|_| "image motion key does not exist")?);
            if keys.is_empty() {
                channels.remove(id);
            }
        } else {
            let index = index.unwrap_or_else(|i| {
                keys.insert(i, json!({"frame":frame}));
                i
            });
            let target = keys[index].as_object_mut().ok_or("image motion key must be an object")?;
            target.insert("value".into(), json!(check_value(id, value)?));
            if let Some(tension) = key.get("tension") {
                target.insert("tension".into(), json!(check_value("tension", tension)?));
            }
        }
    }
    if channels.is_empty() {
        track.remove("motion");
    }
    Ok(())
}

pub(crate) fn validate(image: &Value, length: usize) -> Result<(), String> {
    let Some(motion) = image.get("motion") else { return Ok(()) };
    for (id, curve) in motion.as_object().ok_or("image.motion must be an object")? {
        if !IMAGE_CHANNELS.contains(&id.as_str()) {
            return Err(format!("unsupported image motion channel {id}"));
        }
        sample_track(curve, length, 0.0, id)?.ok_or("empty image motion channel")?;
        for key in curve["keyframes"].as_array().into_iter().flatten() {
            check_value(id, &key["value"])?;
            if let Some(value) = key.get("tension") {
                check_value("tension", value)?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageTransform {
    pub scale_x: f64,
    pub scale_y: f64,
    pub rotate: f64,
    pub shear: f64,
    pub anchor_x: f64,
    pub anchor_y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ImagePose {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub opacity: f64,
    #[serde(flatten)]
    pub transform: ImageTransform,
}

pub fn sample_image_pose(image: &Value, length: usize, frame: f64) -> Result<ImagePose, String> {
    if !(frame as f32).is_finite() {
        return Err("image frame must be finite".into());
    }
    let sample = |id: &str, default: f64| -> Result<f64, String> {
        let Some(curve) = image["motion"].get(id) else {
            return Ok(image[id].as_f64().filter(|v| v.is_finite()).unwrap_or(default));
        };
        let level = sample_track(curve, length, frame as f32, id)?.ok_or("empty image motion channel")?;
        if let Some(exact) =
            curve["keyframes"].as_array().into_iter().flatten().find(|key| key["frame"].as_f64() == Some(frame))
        {
            return check_value(id, &exact["value"]);
        }
        Ok(f64::from(level))
    };
    let scale = |id: &str| sample(id, 1.0).map(|v| if v > 0.0 { v } else { 1.0 });
    Ok(ImagePose {
        x: sample("x", 0.0)?,
        y: sample("y", 0.0)?,
        scale: scale("scale")?,
        opacity: sample("opacity", 1.0)?.clamp(0.0, 1.0),
        transform: ImageTransform {
            scale_x: scale("scaleX")?,
            scale_y: scale("scaleY")?,
            rotate: sample("rotate", 0.0)?,
            shear: sample("shear", 0.0)?,
            anchor_x: sample("anchorX", 0.0)?,
            anchor_y: sample("anchorY", 0.0)?,
        },
    })
}

pub(crate) fn samples(clip: &Value, frame: f64) -> Result<Vec<Value>, String> {
    let length = crate::animation::validate_animation_header(clip)?;
    let mut result = Vec::new();
    for (index, image) in clip["images"].as_array().into_iter().flatten().enumerate() {
        let pose = sample_image_pose(image, length, frame)?;
        result.push(json!({"index":index,"guide":image["guide"]==true,"values":pose}));
    }
    Ok(result)
}
