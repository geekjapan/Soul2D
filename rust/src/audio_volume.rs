use crate::animation_source::SoundVolumeDb;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

const MAX_VOLUME_KEYS: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum Segment {
    #[default]
    Linear,
    Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    frame: u32,
    value: f64,
    #[serde(rename = "type", default)]
    segment: Segment,
}

impl Key {
    fn read(key: &Value) -> Result<Self, String> {
        let key: Self = serde_json::from_value(key.clone()).map_err(|_| {
            "volumeKey requires a local integer frame and value in dB, with optional LINEAR or STEP type"
        })?;
        SoundVolumeDb::parse(key.value)?;
        Ok(key)
    }
}

fn volume_db(value: &Value) -> Result<f64, String> {
    let db = value.as_f64().ok_or("volumeDb must be a number")?;
    SoundVolumeDb::parse(db)?;
    Ok(db)
}

fn read_keys(keys: Option<&Value>) -> Result<Vec<Key>, String> {
    let Some(keys) = keys else { return Ok(Vec::new()) };
    let list = keys.as_array().ok_or("volumeKeys must be an array")?;
    if list.len() > MAX_VOLUME_KEYS {
        return Err(format!("each audio track supports up to {MAX_VOLUME_KEYS} volume keys"));
    }
    let keys = list.iter().map(Key::read).collect::<Result<Vec<_>, _>>()?;
    if keys.windows(2).any(|pair| pair[0].frame >= pair[1].frame) {
        return Err("volumeKeys must use increasing, unique frames".into());
    }
    Ok(keys)
}

pub(crate) fn edit(track: &mut Map<String, Value>, request: &Value) -> Result<(), String> {
    if let Some(value) = request.get("volumeDb") {
        let level = volume_db(value)?;
        if level == 0.0 {
            track.remove("volumeDb");
        } else {
            track.insert("volumeDb".into(), json!(level));
        }
    }
    let mut keys = read_keys(track.get("volumeKeys"))?;
    match (request.get("volumeKey"), request.get("deleteVolumeKey")) {
        (None, None) => return Ok(()),
        (Some(_), Some(_)) => return Err("choose either volumeKey or deleteVolumeKey".into()),
        (Some(value), None) => {
            let key = Key::read(value)?;
            match keys.binary_search_by_key(&key.frame, |key| key.frame) {
                Ok(index) => keys[index] = key,
                Err(index) => keys.insert(index, key),
            }
        }
        (None, Some(value)) => {
            let frame = value.as_u64().and_then(|f| u32::try_from(f).ok()).ok_or("deleteVolumeKey must be a frame")?;
            let index = keys.binary_search_by_key(&frame, |key| key.frame).map_err(|_| "volume key does not exist")?;
            keys.remove(index);
        }
    }
    if keys.is_empty() {
        track.remove("volumeKeys");
    } else {
        track.insert("volumeKeys".into(), json!(keys));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct VolumeEnvelope {
    base: f64,
    keys: Vec<Key>,
    timestep: f64,
}

impl VolumeEnvelope {
    pub(crate) fn read(clip: &Value, track: &Value) -> Result<Option<Self>, String> {
        let base = track.get("volumeDb").map(volume_db).transpose()?.unwrap_or_default();
        let keys = read_keys(track.get("volumeKeys"))?;
        if base == 0.0 && keys.is_empty() {
            return Ok(None);
        }
        let timestep =
            clip["timestep"].as_f64().filter(|v| v.is_finite() && *v > 0.0).ok_or("invalid clip timestep")?;
        if let Some(last) = keys.last() {
            let start = track["frame"].as_u64().ok_or("audio frame must be an integer")?;
            let length = clip["length"].as_u64().ok_or("clip length must be an integer")?;
            if u64::from(last.frame) >= length.saturating_sub(start) {
                return Err("volume key is outside the clip after the start of the audio track".into());
            }
        }
        Ok(Some(Self { base, keys, timestep }))
    }

    pub(crate) fn for_video(mut self, output_fps: i32) -> Self {
        self.timestep = 1.0 / crate::export::video_clip_fps(self.timestep as f32, output_fps);
        self
    }

    fn sample(&self, frame: f64) -> f64 {
        let index = self.keys.partition_point(|key| f64::from(key.frame) <= frame);
        let Some(left) = index.checked_sub(1).and_then(|i| self.keys.get(i)) else {
            return self.keys.first().map_or(self.base, |key| key.value);
        };
        match self.keys.get(index) {
            Some(right) if left.segment == Segment::Linear => {
                let t = (frame - f64::from(left.frame)) / f64::from(right.frame - left.frame);
                left.value + (right.value - left.value) * t
            }
            _ => left.value,
        }
    }

    fn db_expression(&self, begin: usize, end: usize) -> String {
        if end - begin == 1 {
            let key = self.keys[begin];
            if let Some(next) = self.keys.get(end).filter(|_| key.segment == Segment::Linear) {
                let start = f64::from(key.frame) * self.timestep;
                let duration = f64::from(next.frame - key.frame) * self.timestep;
                return format!("({})+({})*max(0,t-{start:e})/{duration:e}", key.value, next.value - key.value);
            }
            return key.value.to_string();
        }
        let mid = begin + (end - begin) / 2;
        let at = f64::from(self.keys[mid].frame) * self.timestep;
        let left = self.db_expression(begin, mid);
        let right = self.db_expression(mid, end);
        format!("if(lt(t,{at:e}),{left},{right})")
    }

    pub(crate) fn filter(&self) -> String {
        if self.keys.is_empty() {
            return format!("volume={}dB,", self.base);
        }
        let db = self.db_expression(0, self.keys.len());
        format!("aeval='val(ch)*pow(10,({db})/20)':c=same,")
    }
}

pub fn sample_audio_levels(clip: &Value, frame: f64) -> Result<Vec<Value>, String> {
    let Some(tracks) = clip.get("audio").filter(|v| !v.is_null()) else { return Ok(Vec::new()) };
    let tracks = tracks.as_array().ok_or("animation.audio must be an array")?;
    let length = clip["length"].as_f64().filter(|v| v.is_finite() && *v > 0.0).ok_or("invalid clip length")?;
    if !frame.is_finite() {
        return Err("audio sample frame must be finite".into());
    }
    let mut levels = Vec::with_capacity(tracks.len());
    for (index, track) in tracks.iter().enumerate() {
        let local = frame - track["frame"].as_f64().ok_or("audio frame must be an integer")?;
        let active =
            local >= 0.0 && frame < length && track["mute"] != true && !crate::export::in_hidden_group(clip, track);
        let envelope = VolumeEnvelope::read(clip, track)?;
        let db = envelope.map_or(0.0, |curve| curve.sample(local));
        levels.push(json!({"index":index, "active":active, "localFrame":local, "volumeDb":db}));
    }
    Ok(levels)
}
