//! Iki keeps key times in seconds and uses monotone Hermite curves with flat endpoints.
//! The integer INX frame is authoritative after moving a key or retiming a clip.

use crate::finite_number;
use serde_json::Value;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-10 * a.abs().max(b.abs())
}

#[derive(Clone, Copy)]
pub(super) struct Timing {
    pub(super) length: usize,
    pub(super) duration: f64,
    step: f64,
    original: bool,
}

impl Timing {
    pub(super) fn new(clip: &Value) -> Result<Self, String> {
        let length = crate::animation::validate_animation_header(clip)?;
        let step = finite_number(&clip["timestep"], "animation timestep")?;
        if clip["ikiMotion"].is_null() {
            return Ok(Self { length, duration: step * length as f64, step, original: false });
        }
        let intervals = length.saturating_sub(1).max(1) as f64;
        let duration = clip["ikiMotion"]["duration"].as_f64();
        // animation.set stores f32. Do not snap fractional keys for a no-op edit.
        let source = clip["ikiMotion"]["timestep"]
            .as_f64()
            .or_else(|| duration.map(|d| d / intervals))
            .filter(|&dt| dt as f32 == step as f32);
        let step = source.unwrap_or(step);
        let seconds = step * intervals;
        let duration = duration.filter(|&d| near(d, seconds)).unwrap_or(seconds);
        Ok(Self { length, duration, step, original: source.is_some() })
    }

    pub(super) fn point(self, key: &Value) -> Result<[f64; 2], String> {
        let frame = finite_number(&key["frame"], "animation frame")?;
        let t = key["ikiTime"]
            .as_f64()
            .filter(|&s| self.original && (s / self.step).round() == frame)
            .unwrap_or(frame * self.step);
        Ok([t, finite_number(&key["value"], "animation value")?])
    }
}

fn slope(keys: &[Value], i: usize, timing: Timing) -> Result<f64, String> {
    if i == 0 || i + 1 == keys.len() {
        return Ok(0.0);
    }
    let [a, x] = timing.point(&keys[i - 1])?;
    let [b, y] = timing.point(&keys[i])?;
    let [c, z] = timing.point(&keys[i + 1])?;
    let left = (y - x) / (b - a);
    let right = (z - y) / (c - b);
    if left * right <= 0.0 {
        return Ok(0.0);
    }
    let tangent = (left * (c - b) + right * (b - a)) / (c - a);
    Ok(tangent.signum() * tangent.abs().min(2.0 * left.abs().min(right.abs())))
}

fn smooth(t: f64) -> f64 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn value(keys: &[Value], t: f64, timing: Timing, cubic: bool) -> Result<f64, String> {
    // The caller has checked strict frame order. Only neighboring keys affect a segment.
    let mut lo = 0;
    let mut hi = keys.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if timing.point(&keys[mid])?[0] <= t {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == 0 || lo == keys.len() {
        return Ok(timing.point(&keys[lo.saturating_sub(1)])?[1]);
    }
    let [a, x] = timing.point(&keys[lo - 1])?;
    let [b, y] = timing.point(&keys[lo])?;
    let f = (t - a) / (b - a);
    if !cubic {
        return Ok(x + f * (y - x));
    }
    let tangent = slope(keys, lo - 1, timing)? * (1.0 - f) - slope(keys, lo, timing)? * f;
    Ok(x + smooth(f) * (y - x) + (b - a) * f * (1.0 - f) * tangent)
}

/// A one-shot fades against the incoming pose. A loop preview is one pass at full weight.
pub(crate) fn sample_motion(clip: &Value, keys: &[Value], frame: f32, base: f64, cubic: bool) -> Result<f32, String> {
    if keys.is_empty() {
        return Ok(base as f32);
    }
    let timing = Timing::new(clip)?;
    let duration = timing.duration;
    let t = (f64::from(frame) * timing.step).clamp(0.0, duration);
    let sample = value(keys, t, timing, cubic)?;
    let playback = &clip["ikiMotion"];
    if playback["loop"] == true {
        return Ok(sample as f32);
    }
    if t >= duration || near(t, duration) {
        return Ok(base as f32);
    }
    let weight = |name: &str, elapsed: f64| {
        let fade = playback[name].as_f64().unwrap_or(0.4_f64.min(duration * 0.5));
        if fade > 0.0 {
            smooth(elapsed / fade)
        } else {
            1.0
        }
    };
    Ok((base + (sample - base) * weight("fadeIn", t) * weight("fadeOut", duration - t)) as f32)
}
