//! Local, deterministic illustration provider. Only its host can opt in, never a tool call.
//! Plans contain the clicked coordinates and algorithm version, so a different host can replay them.
use super::{
    charge, check_point, check_textures, evaluate_all, new_budget, statistics, validate, MaskStep, Mode, PartSpec,
    Session, Source, WorkBudget, MAX_PARTS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet, VecDeque};

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn request(revision: u64) -> Value {
        json!({"op":"split.propose","draftRevision":1,"expectedRevision":revision,"provider":NAME,
            "markers":[{"name":"Head","points":[[1,1]]},{"name":"HairFront","points":[[6,1]]}],
            "extendUnder":2})
    }

    fn open(s: &mut Session) -> Vec<u8> {
        let mut pixels = Vec::new();
        for y in 0..4 {
            for x in 0..8 {
                let mut color = if x < 4 { [237, 81, 31, 255] } else { [34, 140, 211, 255] };
                if y == 0 && x == 0 {
                    color[3] = 1;
                }
                if y == 3 && x == 4 {
                    color[3] = 110;
                }
                pixels.extend(color);
            }
        }
        s.part_split.source = Some(Source {
            path: "no-disk-read".into(),
            width: 8,
            height: 4,
            crc32: crc32fast::hash(&pixels),
            rgba: pixels.clone(),
        });
        s.part_split.touch();
        pixels
    }

    fn png(result: &Value) -> image::RgbaImage {
        let bytes = base64::engine::general_purpose::STANDARD.decode(result["png"].as_str().unwrap()).unwrap();
        image::load_from_memory(&bytes).unwrap().into_rgba8()
    }

    #[test]
    fn only_the_local_host_can_grant_and_revoke_the_provider() {
        let mut session = Session::new();
        open(&mut session);
        let mut req = request(0);
        assert!(session.op_split_propose(&req).is_err());
        req["consent"] = json!(true);
        assert_eq!(session.handle_request(&req)["succeeded"], false);
        assert!(!session.local_illustration_enabled());
        session.set_local_illustration_provider(true);
        assert!(session.op_split_propose(&req).is_err());
        let mut unknown = request(0);
        unknown["provider"] = json!("remote");
        assert!(session.op_split_propose(&unknown).is_err());
        let mut duplicate = request(0);
        duplicate["markers"][1]["points"] = json!([[1, 1]]);
        assert!(session.op_split_propose(&duplicate).is_err());
        assert_eq!(session.part_split.revision, 1);
        assert_eq!(session.handle_request(&json!({"op":"new"}))["succeeded"], true);
        open(&mut session);
        assert!(session.local_illustration_enabled());
        assert!(session.op_split_propose(&request(0)).is_err());
        session.op_split_propose(&request(1)).unwrap();
        assert!(session.op_split_propose(&request(1)).is_err());
        let mut next = request(1);
        next["draftRevision"] = json!(2);
        session.set_local_illustration_provider(false);
        assert!(session.op_split_propose(&next).is_err());
        assert_eq!(session.part_split.revision, 2);
        assert_eq!(session.revision, 1);
    }

    #[test]
    fn touching_portrait_parts_stay_covered_at_control_extremes() {
        let mut session = Session::new();
        session.set_local_illustration_provider(true);
        let mut rgba = vec![];
        for y in 0..120 {
            for x in 0..120 {
                rgba.extend(if (x < 60) ^ (y < 64) { [230, 101, 30, 255] } else { [34, 118, 199, 255] });
            }
        }
        rgba[3] = 17;
        session.part_split.source = Some(Source {
            path: "portrait".into(), width: 120, height: 120, crc32: crc32fast::hash(&rgba), rgba: rgba.clone(),
        });
        session.part_split.touch();
        for (name, rect) in [("Head", [0,0,60,120]), ("HairFront", [60,0,60,120])] {
            session.op_split_part_set(&json!({"name":name,"padding":2,"steps":[{"op":"box","rect":rect}]})).unwrap();
        }
        let split = session.op_split_apply(&json!({"automesh":{"algorithm":"grid"}})).unwrap();
        let assignments: Vec<_> = split["created"].as_array().unwrap().iter()
            .map(|p| json!({"name":p["name"],"node":p["id"]})).collect();
        let rig = session.op_deformer_accept_recognition(&json!({"op":"deformer.accept_recognition",
            "provider":NAME,"reviewed":true,"controls":true,"assignments":assignments,
            "expectedRevision":session.revision})).unwrap();
        assert_eq!(rig["targets"]["faceTurn"], rig["targets"]["sway"]);
        let controls = rig["controls"].as_array().unwrap();
        assert_eq!(controls.len(), 2);
        for turn in [-1, 0, 1] {
            for sway in [-1, 0, 1] {
                let mut values = json!({});
                for (control, value) in controls.iter().zip([turn, sway]) {
                    values[control["parameter"].to_string()] = json!([value,0]);
                }
                let result = session.handle_request(&json!({"op":"render","width":120,"height":120,
                    "bounds":[-60,-60,60,60],"values":values}));
                let image = png(&result["result"]);
                if turn == 0 && sway == 0 {
                    assert_eq!(image.as_raw(), &rgba);
                } else {
                    assert_ne!(image.as_raw(), &rgba);
                }
                for y in 10..110 {
                    for x in 45..75 {
                        assert!(image.get_pixel(x, y)[3] >= 128, "hole at {x},{y} for {turn},{sway}");
                    }
                }
            }
        }
    }

    #[test]
    fn hidden_fill_stays_under_opaque_layers_and_survives_history() {
        let mut session = Session::new();
        session.set_local_illustration_provider(true);
        let source = open(&mut session);
        let r = session.op_split_propose(&request(0)).unwrap();
        // The translucent pixel at [4,3] blocks the two-step path to [5,3] as well.
        assert_eq!(r["parts"][0]["generatedPixels"], 6);
        assert_eq!(r["parts"][1]["generatedPixels"], 0);
        assert_eq!(r["unclaimedPixels"], 0);
        assert_eq!(r["multiplyClaimedPixels"], 0);
        let view = png(&session.op_split_overlay(&json!({})).unwrap());
        assert_eq!(view.get_pixel(4, 1).0, [255, 0, 205, 255]);
        assert_ne!(view.get_pixel(4, 3).0, [255, 0, 205, 255]);
        assert_ne!(view.get_pixel(5, 3).0, [255, 0, 205, 255]);
        for args in [
            json!({}),
            json!({"expectedRevision":0,"draftRevision":1,"reviewed":true}),
            json!({"expectedRevision":0,"draftRevision":2,"reviewed":false}),
        ] {
            assert!(session.op_split_apply(&args).is_err());
            assert_eq!(session.revision, 0);
        }
        let applied = session.op_split_apply(&json!({"expectedRevision":0,"draftRevision":2,"reviewed":true})).unwrap();
        let id = applied["created"][0]["id"].as_u64().unwrap() as u32;
        let node = crate::nodes::find_node(&session.document.model, id).unwrap();
        assert!(node.get("soul2dSplitGroup").is_none());
        assert_eq!(node["soul2dGenerated"]["pixels"], 6);
        assert_eq!(node["soul2dGenerated"]["reviewRequired"], true);
        assert_eq!(node["soul2dGenerated"]["textureRuns"].as_array().unwrap().len(), 3);
        let rendered = session.handle_request(&json!({"op":"render","width":8,"height":4,"bounds":[-4,-2,4,2]}));
        assert_eq!(png(&rendered["result"]).into_raw(), source);
        let current = session.document.model.clone();
        assert_eq!(session.handle_request(&json!({"op":"undo"}))["succeeded"], true);
        assert!(!session.split_applied());
        assert_eq!(session.handle_request(&json!({"op":"redo"}))["succeeded"], true);
        assert_eq!(session.document.model, current);
        assert!(session.split_applied());
        assert!(session.part_split.labels.is_some());
        session.op_split_part_order(&json!({"names":["HairFront","Head"]})).unwrap();
        assert!(session.part_split.labels.is_none());
    }

    #[test]
    fn alpha_and_color_round_trip_across_a_full_byte_ramp() {
        let mut session = Session::new();
        let mut rgba = Vec::new();
        for alpha in 1..=255 {
            for v in 0..=255u8 {
                rgba.extend([v, 255 - v, v.rotate_left(1), alpha]);
            }
        }
        session.part_split.source = Some(Source {
            path: String::new(),
            width: 256,
            height: 255,
            crc32: crc32fast::hash(&rgba),
            rgba: rgba.clone(),
        });
        session.part_split.touch();
        session.set_local_illustration_provider(true);
        session
            .op_split_propose(&json!({"op":"split.propose","provider":NAME,
            "markers":[{"name":"All","points":[[128,128]]}],"draftRevision":1,"expectedRevision":0}))
            .unwrap();
        for mesh in [false, true] {
            let revision = session.revision;
            let applied = session.op_split_apply(&json!({
                "expectedRevision":revision,"draftRevision":2,"reviewed":true,"automesh":mesh
            })).unwrap();
            assert_eq!(applied["automesh"]["meshed"], usize::from(mesh));
            let rendered =
                session.handle_request(&json!({"op":"render","width":256,"height":255,"bounds":[-128,-127,128,128]}));
            let drawing = png(&rendered["result"]);
            assert_eq!(drawing.as_raw().len(), rgba.len());
            assert!(drawing.as_raw() == &rgba, "pixel loss with automatic mesh {mesh}");
            assert_eq!(session.handle_request(&json!({"op":"undo"}))["succeeded"], true);
        }
    }
}

pub(super) const NAME: &str = "local-v1";
const MAX_PIXELS: usize = 4 * 1024 * 1024;
const MAX_SEEDS: usize = 256;
const MAX_GENERATED: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    name: String,
    points: Vec<[u32; 2]>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Proposal {
    op: String,
    provider: String,
    expected_revision: u64,
    draft_revision: u64,
    #[serde(default)]
    layout: Option<String>,
    #[serde(default)]
    markers: Option<Vec<Marker>>,
    #[serde(default)]
    padding: u32,
    #[serde(default)]
    extend_under: u32,
}

pub(super) fn check(seeds: &[Vec<[u32; 2]>], label: u8, width: u32, height: u32) -> Result<(), String> {
    if seeds.is_empty() || seeds.len() > MAX_PARTS || label as usize >= seeds.len() || seeds.iter().any(Vec::is_empty) {
        return Err("each region needs at least one marker and a valid label".into());
    }
    if seeds.iter().map(Vec::len).sum::<usize>() > MAX_SEEDS {
        return Err(format!("at most {MAX_SEEDS} markers per partition"));
    }
    let mut distinct = HashSet::new();
    for &point in seeds.iter().flatten() {
        check_point(point, width, height, "marker")?;
        if !distinct.insert(point) {
            return Err("place each marker on a distinct pixel".into());
        }
    }
    Ok(())
}

fn neighbors(i: usize, width: usize, len: usize) -> impl Iterator<Item = usize> {
    [
        (i % width > 0).then(|| i - 1),
        (i % width + 1 < width).then(|| i + 1),
        (i >= width).then(|| i - width),
        (i + width < len).then(|| i + width),
    ]
    .into_iter()
    .flatten()
}

fn check_size(source: &Source) -> Result<(), String> {
    if source.len() > MAX_PIXELS {
        return Err(format!("local partition and edge extension need at most {MAX_PIXELS} pixels"));
    }
    Ok(())
}

/// Multi-source shortest paths over a four-connected pixel graph. A strong color edge costs more
/// than crossing a flat region. Transparent gaps can reach disconnected islands, never the output.
fn partition(source: &Source, seeds: &[Vec<[u32; 2]>], budget: &mut WorkBudget) -> Result<Vec<u8>, String> {
    check_size(source)?;
    let n = source.len();
    let width = source.width as usize;
    charge(budget, 32 * n as u64)?;
    let mut cost = vec![u64::MAX; n];
    let mut labels = vec![u8::MAX; n];
    let mut queue = BinaryHeap::new();
    for (label, group) in seeds.iter().enumerate() {
        for &[x, y] in group {
            let i = y as usize * width + x as usize;
            if source.alpha(i) == 0 {
                return Err(format!("marker [{x}, {y}] is transparent"));
            }
            cost[i] = 0;
            labels[i] = label as u8;
            queue.push(Reverse((0u64, label as u8, i as u32)));
        }
    }
    while let Some(Reverse((here, label, index))) = queue.pop() {
        let i = index as usize;
        if (here, label) != (cost[i], labels[i]) {
            continue;
        }
        let a = source.alpha(i);
        for next in neighbors(i, width, n) {
            if cost[next] <= here {
                continue;
            }
            let b = source.alpha(next);
            let weight = if (a == 0) != (b == 0) {
                1_000_000
            } else if a == 0 {
                32
            } else {
                let edge = (0..3)
                    .map(|channel| source.rgba[4 * i + channel].abs_diff(source.rgba[4 * next + channel]))
                    .max()
                    .unwrap_or(0) as u64;
                1 + edge * edge / 8
            };
            let candidate = here + weight;
            if (candidate, label) < (cost[next], labels[next]) {
                cost[next] = candidate;
                labels[next] = label;
                if queue.len() >= MAX_PIXELS {
                    return Err("local segmentation exceeded the queue limit".into());
                }
                queue.push(Reverse((candidate, label, next as u32)));
            }
        }
    }
    for (i, label) in labels.iter_mut().enumerate() {
        if source.alpha(i) == 0 {
            *label = u8::MAX;
        }
    }
    Ok(labels)
}

#[derive(Default)]
pub(super) struct Partition {
    seeds: Vec<Vec<[u32; 2]>>,
    labels: Vec<u8>,
}

impl Partition {
    pub(super) fn mask(
        &mut self,
        source: &Source,
        seeds: &[Vec<[u32; 2]>],
        label: u8,
        budget: &mut WorkBudget,
    ) -> Result<Vec<u8>, String> {
        check(seeds, label, source.width, source.height)?;
        if self.seeds != seeds {
            self.labels = partition(source, seeds, budget)?;
            self.seeds = seeds.to_vec();
        }
        Ok(self.labels.iter().map(|&v| if v == label { 255 } else { 0 }).collect())
    }
}

mod landmarks;
use landmarks::initial_markers;

impl Session {
    /// Host-only switch. No Session command, project, MCP request or persisted preference can grant this.
    pub fn set_local_illustration_provider(&mut self, enabled: bool) {
        self.local_illustration = enabled;
    }

    pub fn local_illustration_enabled(&self) -> bool {
        self.local_illustration
    }

    pub(crate) fn require_illustration_provider(&self, id: &str) -> Result<(), String> {
        if id != NAME {
            return Err("unknown illustration provider".into());
        }
        if !self.local_illustration {
            return Err(
                "the host must first allow local-v1 in the editor or with --illustration-provider local-v1".into()
            );
        }
        Ok(())
    }

    pub(crate) fn op_illustration_providers(&self) -> Result<Value, String> {
        Ok(json!({"providers":[{"id":NAME,"enabled":self.local_illustration,
            "capabilities":["segmentation","edgeExtension","recognition"],"network":false,"billable":false,
            "maxPixels":MAX_PIXELS,"maxMarkers":MAX_SEEDS}]}))
    }

    pub(crate) fn op_split_propose(&mut self, request: &Value) -> Result<Value, String> {
        self.require_inx("split.propose")?;
        let options: Proposal = serde_json::from_value(request.clone()).map_err(|e| format!("split proposal: {e}"))?;
        self.require_illustration_provider(&options.provider)?;
        if self.revision != options.expected_revision {
            return Err("split proposal document revision conflict".into());
        }
        if options.op != "split.propose" || options.draft_revision != self.part_split.revision {
            return Err("split proposal draft revision conflict".into());
        }
        let source = self.part_split.source()?;
        check_size(source)?;
        let markers = match (options.markers, options.layout) {
            (Some(markers), None) => markers,
            (None, Some(layout)) => initial_markers(source, &layout)?,
            _ => return Err("choose exactly one of layout or markers".into()),
        };
        let seeds: Vec<_> = markers.iter().map(|m| m.points.clone()).collect();
        check(&seeds, 0, source.width, source.height)?;
        let parts: Vec<_> = markers
            .iter()
            .enumerate()
            .map(|(i, marker)| PartSpec {
                name: marker.name.clone(),
                steps: vec![MaskStep::RegionV1 { seeds: seeds.clone(), label: i as u8, mode: Mode::Add }],
                padding: options.padding,
                extend_under: options.extend_under,
            })
            .collect();
        validate(&parts, source.width, source.height)?;
        let mut budget = new_budget(source);
        let masks = evaluate_all(source, &parts, &mut budget)?;
        check_textures(source, &parts, &masks, &mut budget)?;
        let mut result = statistics(source, &parts, &masks, &mut budget)?;
        charge(&mut budget, source.len() as u64 * masks.len() as u64)?;
        let mut labels = vec![u8::MAX; source.len()];
        for (index, mask) in masks.iter().enumerate() {
            for (label, &pixel) in labels.iter_mut().zip(mask) {
                if pixel != 0 {
                    *label = index as u8;
                }
            }
        }
        self.part_split.parts = parts;
        self.part_split.touch();
        self.part_split.labels = Some(labels);
        result["markers"] = json!(markers);
        result["revision"] = json!(self.part_split.revision);
        result["provider"] = json!(NAME);
        result["reviewRequired"] = json!(true);
        Ok(result)
    }
}

/// The pairs hold an occluded pixel and its nearest visible donor in this Part. Visible masks
/// stay untouched, including the alpha of the upper layer. They are what the IoU verifier reads.
#[derive(Default)]
pub(super) struct Fill {
    pub(super) copies: Vec<[u32; 2]>,
}

pub(super) fn fills(
    source: &Source,
    parts: &[PartSpec],
    masks: &[Vec<u8>],
    budget: &mut WorkBudget,
) -> Result<Vec<Fill>, String> {
    let mut output: Vec<Fill> = (0..parts.len()).map(|_| Fill::default()).collect();
    if parts.iter().all(|p| p.extend_under == 0) {
        return Ok(output);
    }
    check_size(source)?;
    let n = source.len();
    let width = source.width as usize;
    let mut covered = vec![false; n];
    let mut total = 0;
    charge(budget, n as u64 * parts.len() as u64)?;
    for (index, part) in parts.iter().enumerate().rev() {
        let mask = &masks[index];
        if part.extend_under > 0 && index + 1 < parts.len() {
            charge(budget, 6 * n as u64)?;
            let mut visited = vec![false; n];
            let mut frontier = VecDeque::new();
            for (i, &weight) in mask.iter().enumerate() {
                if weight == 255 && source.alpha(i) == 255 && neighbors(i, width, n).any(|j| mask[j] == 0 && covered[j])
                {
                    frontier.push_back((i as u32, i as u32, 0));
                }
            }
            while let Some((at, donor, distance)) = frontier.pop_front() {
                if distance == part.extend_under {
                    continue;
                }
                for next in neighbors(at as usize, width, n) {
                    if visited[next] || !covered[next] || mask[next] != 0 {
                        continue;
                    }
                    visited[next] = true;
                    total += 1;
                    if total > MAX_GENERATED {
                        return Err("edge extension exceeds the generated pixel limit".into());
                    }
                    output[index].copies.push([next as u32, donor]);
                    frontier.push_back((next as u32, donor, distance + 1));
                }
            }
            output[index].copies.sort_unstable();
        }
        for (i, &weight) in mask.iter().enumerate() {
            covered[i] |= weight == 255 && source.alpha(i) == 255;
        }
    }
    Ok(output)
}

impl Fill {
    pub(super) fn paint(
        &self,
        source: &Source,
        left: i64,
        top: i64,
        stride: i64,
        pixels: &mut [u8],
        radius: u32,
    ) -> Option<Value> {
        if self.copies.is_empty() {
            return None;
        }
        let mut runs: Vec<[i64; 3]> = Vec::new();
        for &[dest, src] in &self.copies {
            let x = i64::from(dest % source.width) - left;
            let y = i64::from(dest / source.width) - top;
            let pos = (y * stride + x) as usize * 4;
            let input = src as usize * 4;
            pixels[pos..pos + 4].copy_from_slice(&source.rgba[input..input + 4]);
            match runs.last_mut() {
                Some([row, start, count]) if *row == y && *start + *count == x => *count += 1,
                _ => runs.push([y, x, 1]),
            }
        }
        Some(json!({"method":"edge-v1","radius":radius,"pixels":self.copies.len(),
            "reviewRequired":true,"textureRuns":runs}))
    }
}
