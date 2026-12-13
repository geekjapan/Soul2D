//! Deterministic starting points for a single upright character on a transparent canvas.
//! These are suggestions for a reviewable partition, never evidence of a part identity.
use super::{check_size, Marker, Source};
use std::collections::HashSet;

type Point = [u32; 2];

struct Silhouette<'a> {
    image: &'a Source,
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl<'a> Silhouette<'a> {
    fn new(image: &'a Source) -> Result<Self, String> {
        let mut bounds = Self { image, left: image.width, top: image.height, right: 0, bottom: 0 };
        for i in 0..image.len() {
            if image.alpha(i) == 0 {
                continue;
            }
            let (x, y) = (i as u32 % image.width, i as u32 / image.width);
            bounds.left = bounds.left.min(x);
            bounds.right = bounds.right.max(x);
            bounds.top = bounds.top.min(y);
            bounds.bottom = bounds.bottom.max(y);
        }
        if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            return Err("the illustration has no visible area".into());
        }
        Ok(bounds)
    }

    fn index(&self, [x, y]: Point) -> usize {
        (y * self.image.width + x) as usize
    }
    fn solid(&self, point: Point) -> bool {
        self.image.alpha(self.index(point)) >= 96
    }
    fn point(&self, x: f64, y: f64) -> Point {
        [(x.round() as u32).clamp(self.left, self.right), (y.round() as u32).clamp(self.top, self.bottom)]
    }
    fn row(&self, y: u32) -> Option<(u32, u32)> {
        let mut row = self.left..=self.right;
        let x = row.find(|&x| self.solid([x, y]))?;
        Some((x, row.rfind(|&x| self.solid([x, y])).unwrap_or(x)))
    }

    // The narrowest row between head and shoulders gives a scale even for large-headed artwork.
    // If the character has no clear neck, keep a conservative portrait prior.
    fn face(&self, full: bool) -> (f64, f64, u32) {
        let height = self.bottom - self.top;
        let y = |percent: u32| self.top + height * percent / 100;
        let (start, end, prior) = if full { (17, 42, 26) } else { (45, 76, 61) };
        let neck = (y(start)..=y(end))
            .filter_map(|r| {
                let (l, h) = self.row(r)?;
                Some((h - l, r.abs_diff(y(prior)), r))
            })
            .filter(|&(width, _, _)| width > 1)
            .min()
            .map(|p| p.2)
            .unwrap_or(y(prior));
        let upper = self.top + (neck - self.top) / 3;
        let (width, mid) = (upper..neck)
            .filter_map(|row| self.row(row))
            .map(|(a, b)| (b - a, (a + b) as f64 / 2.))
            .max_by_key(|r| r.0)
            .unwrap_or((self.right - self.left, (self.left + self.right) as f64 / 2.));
        (mid, width.max(1) as f64, neck)
    }

    // Use a local reference instead of assuming a skin colour or looking only for dark features.
    // A light smile on a darker face should receive the same treatment as a dark smile.
    fn feature(&self, center: Point, face: Point, rx: f64, ry: f64) -> Point {
        let reference = self.index(face) * 4;
        let [x, y] = center;
        let [left, top] = self.point(x as f64 - rx, y as f64 - ry);
        let [right, bottom] = self.point(x as f64 + rx, y as f64 + ry);
        let mut best = (0., center);
        for j in top..=bottom {
            for i in left..=right {
                if !self.solid([i, j]) {
                    continue;
                }
                let offset = self.index([i, j]) * 4;
                let contrast = (0..3)
                    .map(|k| self.image.rgba[offset + k].abs_diff(self.image.rgba[reference + k]))
                    .max()
                    .unwrap_or(0);
                let d = (x.abs_diff(i) as f64 / rx.max(1.)).powi(2) + (y.abs_diff(j) as f64 / ry.max(1.)).powi(2);
                let score = f64::from(contrast) * (1. - d);
                if score > best.0 {
                    best = (score, [i, j]);
                }
            }
        }
        best.1
    }

    fn legs_start(&self, mid: u32, neck: u32) -> u32 {
        let height = self.bottom - neck;
        let at = |percent: u32| neck + height * percent / 100;
        // Require a gap with a visible leg on either side. Do not use gaps above the shoulders.
        (at(37)..=at(74))
            .find(|&j| !self.solid([mid, j]) && self.row(j).is_some_and(|(l, r)| l < mid && mid < r))
            .unwrap_or(at(54))
    }

    fn nearest(&self, p: Point, used: &HashSet<Point>) -> Result<Point, String> {
        if self.image.alpha(self.index(p)) > 0 && !used.contains(&p) {
            return Ok(p);
        }
        (0..self.image.len())
            .filter(|&i| self.image.alpha(i) > 0)
            .map(|i| [i as u32 % self.image.width, i as u32 / self.image.width])
            .filter(|q| !used.contains(q))
            .min_by_key(|q| u64::from(p[0].abs_diff(q[0])).pow(2) + u64::from(p[1].abs_diff(q[1])).pow(2))
            .ok_or_else(|| "the illustration has too few visible marker positions".into())
    }
}

pub(super) fn initial_markers(image: &Source, layout: &str) -> Result<Vec<Marker>, String> {
    check_size(image)?;
    let full = match layout {
        "bust" => false,
        "full" => true,
        _ => return Err("choose a bust or full layout, or supply named markers".into()),
    };
    let s = Silhouette::new(image)?;
    let (cx, width, neck) = s.face(full);
    let face_height = f64::from(neck - s.top);
    let head = |x: f64, y: f64| s.point(cx + width * x, s.top as f64 + face_height * y);
    let face = head(0., 0.55);
    let mut targets = Vec::new();
    let waist = if full { s.legs_start(cx as u32, neck) } else { s.bottom };
    let torso = |v: f64| neck as f64 + v * (waist - neck) as f64;
    if full {
        for (dir, labels) in [
            (-1., ["Shin.L", "Thigh.L", "Foot.L", "Hand.L", "Forearm.L", "UpperArm.L"]),
            (1., ["Shin.R", "Thigh.R", "Foot.R", "Hand.R", "Forearm.R", "UpperArm.R"]),
        ] {
            let at_side = |x: u32| (x as f64 - cx) * dir;
            let outer = if dir < 0. { s.left } else { s.right };
            // Follow each leg's visible span at three heights, even on a wide canvas.
            for (name, v) in labels[..3].iter().zip([0.62, 0.24, 0.90]) {
                let y = s.point(cx, waist as f64 + v * (s.bottom - waist) as f64)[1];
                let mut row = (s.left..=s.right).filter(|&x| at_side(x) > 0. && s.solid([x, y]));
                let x = if let Some(first) = row.next() {
                    (first + row.next_back().unwrap_or(first)) as f64 / 2.
                } else {
                    cx + 0.3 * dir * width
                };
                targets.push((*name, s.point(x, y as f64)));
            }
            // Estimate the hand from the outermost point between the shoulder and hip.
            let wrist = (neck..=waist)
                .filter_map(|y| s.row(y).map(|(l, r)| (if dir < 0. { l } else { r }, y)))
                .min_by_key(|&(x, y)| (x.abs_diff(outer), y.abs_diff(torso(0.75) as u32)))
                .unwrap_or((outer, waist));
            let length = at_side(wrist.0).max(1.);
            let shoulder = (0.45 * width).min(0.55 * length);
            let hand = 0.88 * length;
            for (name, v) in labels[3..].iter().zip([1., 0.72, 0.24]) {
                let x = cx + dir * (shoulder + v * (hand - shoulder));
                let y = torso(0.18) * (1. - v) + wrist.1 as f64 * v;
                targets.push((*name, s.point(x, y)));
            }
        }
        targets.push(("Pelvis", s.point(cx, torso(0.94))));
    }
    targets.extend([
        ("Neck", head(0., 1.13)),
        ("Chest", s.point(cx, torso(0.53))),
        ("Head", face),
        ("Eye.L", s.feature(head(-0.20, 0.65), face, width * 0.13, face_height * 0.15)),
        ("Eye.R", s.feature(head(0.20, 0.65), face, width * 0.13, face_height * 0.15)),
        ("Mouth", s.feature(head(0., 0.85), face, width * 0.15, face_height * 0.12)),
        ("HairFront", head(0., 0.15)),
    ]);
    let mut used = HashSet::new();
    let mut markers = targets
        .into_iter()
        .map(|(name, point)| {
            let point = s.nearest(point, &used)?;
            used.insert(point);
            Ok(Marker { name: name.into(), points: vec![point] })
        })
        .collect::<Result<Vec<_>, String>>()?;
    // Do not let the neck grow through a softly shaded chin, or a sleeve across the
    // chest. Only reinforce a region where the colour still agrees with its centre.
    for marker in &mut markers {
        let centre = s.index(marker.points[0]) * 4;
        let mut reinforce = |point| {
            let i = s.index(point) * 4;
            if s.solid(point)
                && (0..3).all(|k| image.rgba[centre + k].abs_diff(image.rgba[i + k]) <= 12)
                && used.insert(point)
            {
                marker.points.push(point);
            }
        };
        match marker.name.as_str() {
            "Head" => {
                reinforce(head(0., 1.0));
                // A lock of hair can isolate the forehead marker. Add matching skin
                // samples below the eyes so the cheeks are not claimed by the eyes.
                for side in [-0.14, 0.0, 0.14] {
                    for level in [0.74, 0.78, 0.91] {
                        reinforce(head(side, level));
                    }
                }
            }
            "Chest" if full => {
                for side in [-0.28, 0.28] {
                    reinforce(s.point(cx + width * side, torso(0.28)));
                }
            }
            _ => {}
        }
    }
    Ok(markers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32) -> Source {
        Source { path: "in memory".into(), width, height, crc32: 0, rgba: vec![0; (width * height * 4) as usize] }
    }

    #[test]
    fn contrasting_features_can_be_lighter_or_darker_than_the_face() {
        let mut source = image(84, 62);
        for x in 10..77 {
            for y in 11..52 {
                let i = (y * 84 + x) * 4;
                source.rgba[i..i + 4].copy_from_slice(&[100, 120, 100, 255]);
            }
        }
        for (x, c) in [(29, 0), (54, 255)] {
            let i = (27 * 84 + x) * 4;
            source.rgba[i..i + 4].copy_from_slice(&[c, c, c, 255]);
        }
        let s = Silhouette::new(&source).unwrap();
        assert_eq!(s.feature([31, 28], [42, 26], 5., 5.), [29, 27]);
        assert_eq!(s.feature([52, 28], [42, 26], 5., 5.), [54, 27]);
        for (layout, count) in [("bust", 7), ("full", 20)] {
            let markers = initial_markers(&source, layout).unwrap();
            assert_eq!(markers.len(), count);
            let mut points = HashSet::new();
            for p in markers.into_iter().flat_map(|m| m.points) {
                assert!(s.solid(p) && points.insert(p));
            }
        }
    }

    #[test]
    fn no_fabricated_coordinates_when_no_usable_foreground_exists() {
        let mut source = image(18, 9);
        assert!(initial_markers(&source, "bust").is_err());
        source.rgba[3] = 255;
        source.rgba[18 * 4 + 7] = 255;
        assert!(initial_markers(&source, "full").is_err());
        assert!(initial_markers(&source, "unknown").is_err());
    }
}
