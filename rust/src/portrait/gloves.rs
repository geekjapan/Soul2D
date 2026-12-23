use super::{paint, Layer, Point};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Gloves {
    pub left: Point,
    pub right: Point,
    pub width: f64,
}

// A palm is 100 units across. +y runs from wrist to fingertips, +x toward the little finger.
struct Digit {
    name: &'static str,
    base: Point,
    pad: Point,
    radius: f64,
    bow: f64,
}

const DIGITS: [Digit; 5] = [
    Digit {
        name: "Little",
        base: [36., 100.],
        pad: [66., 166.],
        radius: 10.5,
        bow: 2.2,
    },
    Digit {
        name: "Ring",
        base: [14., 110.],
        pad: [29., 201.],
        radius: 12.,
        bow: 1.8,
    },
    Digit {
        name: "Middle",
        base: [-10., 114.],
        pad: [-16., 215.],
        radius: 13.,
        bow: -1.2,
    },
    Digit {
        name: "Index",
        base: [-35., 111.],
        pad: [-57., 198.],
        radius: 12.5,
        bow: -2.5,
    },
    Digit {
        name: "Thumb",
        base: [-31., 41.],
        pad: [-94., 109.],
        radius: 15.,
        bow: -4.2,
    },
];

impl Gloves {
    pub(super) fn layers(&self, [w, h]: [u32; 2]) -> Result<Vec<Layer>, String> {
        if !(24.0..=512.0).contains(&self.width) {
            return Err("gloves.width must be 24 to 512 pixels".into());
        }
        let scale = self.width / 100.0;
        let mut parts = Vec::with_capacity(14);
        for (side, [wx, wy], sign) in [("L", self.left, 1.), ("R", self.right, -1.)] {
            let x = |u: f64| wx + sign * u * scale;
            let y = |v: f64| wy - v * scale;
            // How far the hand reaches from the wrist to each side, in palm widths.
            let (before, after) = if sign > 0. { (1.10, 0.85) } else { (0.85, 1.10) };
            let (above, below) = (2.35, 0.98);
            let [w, h] = [w, h].map(f64::from);
            if ![x(-110.), x(85.)].iter().all(|p| (0.0..=w).contains(p))
                || ![y(-98.), y(235.)].iter().all(|p| (0.0..=h).contains(p))
            {
                return Err(misfit(
                    ["left", "right"][usize::from(side == "R")],
                    self.width,
                    [
                        [before * self.width, w - after * self.width],
                        [above * self.width, h - below * self.width],
                    ],
                    [wx / before, (w - wx) / after, wy / above, (h - wy) / below],
                    [w / (before + after), h / (above + below)],
                ));
            }
            let mut draw = |name: &str, [u0, v0, u1, v1]: [f64; 4], color: &dyn Fn(Point, f64) -> Rgba<u8>| {
                let left = x(u0).min(x(u1)).floor() as u32;
                let top = y(v1).floor() as u32;
                let width = x(u0).max(x(u1)).ceil() as u32 - left;
                let height = y(v0).ceil() as u32 - top;
                let pixels = RgbaImage::from_fn(width, height, |i, j| {
                    let u = sign * ((left + i) as f64 + 0.5 - wx);
                    let v = wy - (top + j) as f64 - 0.5;
                    color([u / scale, v / scale], 1.0 / scale)
                });
                parts.push(paint::cropped(
                    &format!("Glove.{side}.{name}"),
                    &pixels,
                    left,
                    top,
                    false,
                )?);
                Ok::<_, String>(())
            };
            draw("Palm", [-55., -18., 55., 131.], &palm)?;
            draw("Cuff", [-51., -98., 51., 12.], &cuff)?;
            for d in &DIGITS {
                let [a, b] = d.base;
                let [c, e] = d.pad;
                let r = d.radius + 5.;
                let bounds = [(a.min(c) - r).max(-110.), b - r - 5., a.max(c) + r, e + r];
                draw(d.name, bounds, &|p, px| d.color(p, px))?;
            }
        }
        Ok(parts)
    }

    pub(super) fn pinch(&self, side: &str, digit: &str, [x, y]: Point, amount: f64) -> Point {
        let (target, turn): (Point, f64) = match digit {
            "Index" => ([-63., 152.], 2.0),
            "Thumb" => ([-73., 139.], 0.42),
            _ => return [0.; 2],
        };
        let Some(d) = DIGITS.iter().find(|d| d.name == digit) else {
            return [0.; 2];
        };
        let ([wx, wy], sign) = if side == "L" {
            (self.left, 1.)
        } else {
            (self.right, -1.)
        };
        let scale = self.width / 100.;
        let point = [sign * (x - wx) / scale, (wy - y) / scale];
        let [along, across, length] = d.coordinates(point);
        let t = (along / length).clamp(0., 1.);
        let [bx, by] = d.base;
        let (dx, dy) = (target[0] - bx, target[1] - by);
        let start = libm::atan2(dy, dx) - turn * 0.5;
        let radius = 0.5 * libm::hypot(dx, dy) / libm::sin(turn * 0.5);
        // Rotate each cross section with the arc so the bent fingertip retains its thickness.
        let (sin, cos) = libm::sincos(start + t * turn);
        let (start_sin, start_cos) = libm::sincos(start);
        let cap = along - length * t;
        let u = bx + radius * (sin - start_sin) + cap * cos + across * sin;
        let v = by + radius * (start_cos - cos) + cap * sin - across * cos;
        [sign * (u - point[0]) * scale * amount, (point[1] - v) * scale * amount]
    }

    pub(super) fn curl(&self, side: &str, digit: &str, [x, y]: Point, amount: f64) -> Point {
        if amount == 0. {
            return [0.; 2];
        }
        let Some(d) = DIGITS.iter().find(|d| d.name == digit) else {
            return [0.; 2];
        };
        let ([wx, wy], sign) = if side == "L" {
            (self.left, 1.)
        } else {
            (self.right, -1.)
        };
        let scale = self.width / 100.;
        let point = [sign * (x - wx) / scale, (wy - y) / scale];
        let [along, across, length] = d.coordinates(point);
        let [bx, by] = d.base;
        let k = amount.clamp(0., 1.);
        let [u, v] = if digit == "Thumb" {
            let angle = libm::atan2(d.pad[1] - by, d.pad[0] - bx) - 1.98 * k;
            let (sin, cos) = libm::sincos(angle);
            let reach = along * (1. - 0.36 * k);
            [bx + cos * reach + sin * across, by + sin * reach - cos * across]
        } else {
            let t = (along / length).clamp(0., 1.);
            let tucked_x = bx * (1. - 0.20 * t) + across;
            let arch = 0.036 * (across * (1. - t)).powi(2);
            let tucked_y = by + along * (0.36 - 0.81 * t) - arch;
            let pad = (along - length).max(0.) * (1.4 - 1.85 * k);
            [
                point[0] + k * (tucked_x - point[0]),
                point[1] + k * (tucked_y + pad - point[1]),
            ]
        };
        [sign * (u - point[0]) * scale, (point[1] - v) * scale]
    }
}

/// Why a hand does not fit: where its wrist can be at this width, and which width fits where the wrist is.
fn misfit(side: &str, width: f64, [xs, ys]: [[f64; 2]; 2], here: [f64; 4], anywhere: [f64; 2]) -> String {
    // A limit such as 1.1 * 50 is not a whole number in floating point.
    let least = |limit: f64| (limit - 1e-6).ceil();
    let most = |limit: f64| (limit + 1e-6).floor();
    let widest = most(anywhere[0].min(anywhere[1]));
    if width > widest {
        return format!("gloves.width {width} is too large for this picture: at most {widest} fits");
    }
    let place = format!(
        "gloves.{side}: at width {width} the wrist must have x from {} to {} and y from {} to {}",
        least(xs[0]),
        most(xs[1]),
        least(ys[0]),
        most(ys[1])
    );
    match most(here.into_iter().fold(f64::INFINITY, f64::min)) {
        smaller if smaller >= 24.0 => format!("{place}, or keep it there with a width of at most {smaller}"),
        _ => place,
    }
}

type Color = [f64; 3];
const IVORY: Color = [255., 247., 227.];
const SHADE: Color = [186., 133., 114.];
const INK: Color = [77., 42., 39.];
const GOLD: Color = [255., 217., 126.];

fn mix(a: Color, b: Color, weight: f64) -> Color {
    std::array::from_fn(|i| a[i] + weight.clamp(0., 1.) * (b[i] - a[i]))
}

fn coverage(distance: f64, pixel: f64) -> f64 {
    (0.5 + distance / pixel).clamp(0., 1.)
}

fn finish(fill: Color, inside: f64, outline: f64, alpha: f64, pixel: f64) -> Rgba<u8> {
    let edge = coverage(1.5_f64.max(pixel * 0.65) - inside, pixel);
    let [r, g, b] = mix(fill, INK, outline * edge).map(|v| v.round() as u8);
    Rgba([r, g, b, (255. * alpha * coverage(inside, pixel)).round() as u8])
}

impl Digit {
    fn coordinates(&self, [x, y]: Point) -> [f64; 3] {
        let [a, b] = self.base;
        let dx = self.pad[0] - a;
        let dy = self.pad[1] - b;
        let length = libm::hypot(dx, dy);
        [
            ((x - a) * dx + (y - b) * dy) / length,
            ((x - a) * dy - (y - b) * dx) / length,
            length,
        ]
    }

    fn color(&self, point: Point, px: f64) -> Rgba<u8> {
        let [along, across, length] = self.coordinates(point);
        let t = (along / length).clamp(0., 1.);
        let thumb = self.name == "Thumb";
        let x = across - 4. * self.bow * t * (1. - t);
        let swell = if thumb { 6. * (1. - t).powi(5) } else { 0. };
        let radius = self.radius * (1. - 0.23 * t) + swell;
        let edge = radius - libm::hypot(x, along - length * t);
        let u = x / radius;
        let shadow = (u + 0.18).powi(2) * 0.39 + 0.24 * coverage(4. - edge, px);
        let mut cloth = mix(IVORY, SHADE, shadow);
        for joint in [0.43, 0.74] {
            if thumb && joint < 0.5 {
                continue;
            }
            let seam = along - length * joint + 1.8 * u * u;
            let taper = (1. - 1.6 * u.abs()).max(0.);
            cloth = mix(cloth, SHADE, taper * coverage(0.8 - seam.abs(), px));
            cloth = mix(cloth, [255.; 3], taper * coverage(1.3 - (seam - 1.8).abs(), px));
        }
        let join = if thumb { along - 0.9 * x } else { along };
        let outline = coverage(join - 5., 12.);
        let alpha = coverage(join + 4., if thumb { 23. } else { 12. });
        finish(cloth, edge, outline, alpha, px)
    }
}

fn palm([x, y]: Point, px: f64) -> Rgba<u8> {
    let flare = (y / 72.).clamp(0., 1.);
    let width = 31. + 19. * flare * (2. - flare);
    let top = 118. - 0.0047 * (x + 11.).powi(2) - 0.000055 * x.max(0.).powi(3) - y;
    let side = width - x.abs();
    let mut edge = if side < 11. && top < 11. {
        11. - libm::hypot(11. - side, 11. - top)
    } else {
        side.min(top)
    };
    for d in &DIGITS[..4] {
        edge = edge.max(d.radius - libm::hypot(x - d.base[0], y - d.base[1]));
    }
    let shadow = 0.35 * (x / width + 0.18).powi(2) + 0.28 * coverage(6. - edge, px);
    let mut cloth = mix(IVORY, SHADE, shadow + 0.25 * (1. - flare));
    let life = x + 9. + 0.016 * (y - 40.).powi(2);
    let crease = y - 89. + 0.005 * (x - 16.).powi(2);
    for (line, taper) in [(life, 1. - ((y - 46.) / 39.).powi(2)), (crease, 1. - (x / 38.).powi(2))] {
        cloth = mix(cloth, SHADE, 0.65 * taper * coverage(0.86 - line.abs(), px));
        cloth = mix(cloth, [255.; 3], 0.38 * taper * coverage(1.6 - (line - 2.4).abs(), px));
    }
    finish(cloth, edge.min(y + 14.), 1., 1., px)
}

fn cuff([x, y]: Point, px: f64) -> Rgba<u8> {
    let depth = -y + x * x * 0.003;
    let u = x.abs();
    let trim = (depth - 13.).abs();
    let band = (39. - u + depth * 0.08).min(15. - trim);
    let sleeve = (33. + depth * 0.13 - u).min(depth - 12.);
    let pleat = libm::cos(x * 0.38 / (1. + depth * 0.004) + 0.014 * depth);
    let hem = u / (33. + depth * 0.13);
    let fold = 0.22 * pleat + 0.16 * pleat.powi(2) + 0.38 * hem.powi(3);
    let mut cloth = mix(IVORY, SHADE, 0.11 + fold + 0.35 * coverage(33. - depth, 9.));
    let brass = mix([135., 69., 23.], GOLD, 0.60 + 0.37 * libm::cos(x * 0.16));
    let mut ribbon = mix([63., 56., 43.], [116., 109., 69.], 1. - u / 38.);
    ribbon = mix(ribbon, brass, coverage(trim - 8., px));
    ribbon = mix(ribbon, GOLD, coverage(0.85 - (trim - 11.7).abs(), px));
    let vein = depth - 13. + (u - 21.) * 0.35;
    let leaf = libm::hypot(u - 21., vein * 2.3);
    ribbon = mix(ribbon, brass, coverage(6.5 - leaf, px));
    ribbon = mix(ribbon, GOLD, coverage(0.8 - vein.abs(), px) * coverage(5. - leaf, px));
    ribbon = mix(ribbon, GOLD, coverage(1.8 - libm::hypot(u - 32., depth - 13.), px));
    let jewel = libm::hypot(x * 1.24, depth - 13.);
    ribbon = mix(ribbon, brass, coverage(13.5 - jewel, px));
    ribbon = mix(ribbon, INK, coverage(10.9 - jewel, px));
    let amber = mix([121., 40., 16.], [255., 170., 39.], (depth - 6.) / 14.);
    ribbon = mix(ribbon, amber, coverage(9.5 - jewel, px));
    ribbon = mix(ribbon, IVORY, coverage(2.1 - libm::hypot(x + 2.8, depth - 9.4), px));
    cloth = mix(cloth, INK, coverage(band, px));
    cloth = mix(cloth, ribbon, coverage(band - 1.55, px));
    let fade = ((96. - depth) / 31.).clamp(0., 1.);
    finish(cloth, band.max(sleeve), 1., fade * fade * (3. - 2. * fade), px)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAIR: Gloves = Gloves {
        left: [390., 286.],
        right: [122., 286.],
        width: 100.,
    };

    #[test]
    fn hidden_parts_mirror_and_overlap_the_palm() {
        let layers = PAIR.layers([512, 512]).unwrap();
        let find = |name: &str| layers.iter().find(|part| part.name == name).unwrap();
        let palm = find("Glove.L.Palm");
        assert_eq!(layers.len(), 14);
        for name in ["Palm", "Cuff", "Thumb", "Index", "Middle", "Ring", "Little"] {
            let left = find(&format!("Glove.L.{name}"));
            let right = find(&format!("Glove.R.{name}"));
            assert!(!left.visible && !right.visible);
            assert_eq!(left.left + right.left + left.image.width(), 512);
            assert_eq!(left.top, right.top);
            assert_eq!(left.image, image::imageops::flip_horizontal(&right.image));
            assert!(left.image.pixels().any(|p| (1..255).contains(&p[3])));
            assert!(left.image.enumerate_pixels().any(|(x, y, p)| {
                let px = (x + left.left).wrapping_sub(palm.left);
                let py = (y + left.top).wrapping_sub(palm.top);
                p[3] == 255 && palm.image.get_pixel_checked(px, py).is_some_and(|base| base[3] == 255)
            }));
        }
    }

    #[test]
    fn fingertips_fold_into_the_palm_and_thumbs_cross_the_center() {
        let layers = PAIR.layers([512, 512]).unwrap();
        for layer in layers {
            let (side, digit) = layer.name.strip_prefix("Glove.").unwrap().split_once('.').unwrap();
            if matches!(digit, "Palm" | "Cuff") {
                continue;
            }
            let (x, y, _) = layer.image.enumerate_pixels().find(|(_, _, p)| p[3] > 128).unwrap();
            let tip = [(layer.left + x) as f64, (layer.top + y) as f64];
            let dx = if side == "L" { 1. } else { -1. };
            let wrist = if side == "L" { PAIR.left } else { PAIR.right };
            assert_eq!(PAIR.curl(side, digit, tip, 0.), [0.; 2]);
            let [u, v] = PAIR.curl(side, digit, tip, 1.);
            let x = (tip[0] + u - wrist[0]) * dx;
            let y = wrist[1] - tip[1] - v;
            assert!(x.abs() <= 45. && (32.0..90.0).contains(&y), "{} at {x},{y}", layer.name);
            if digit == "Thumb" {
                assert!((tip[0] - wrist[0]) * dx < -80. && x > 0.);
            }
        }
    }

    #[test]
    fn pinched_index_keeps_its_width_around_the_bend() {
        let index = DIGITS.iter().find(|d| d.name == "Index").unwrap();
        let [bx, by] = index.base;
        let dx = index.pad[0] - bx;
        let dy = index.pad[1] - by;
        let unit = PAIR.width / 100.;
        for step in 0..=10 {
            let t = step as f64 / 10.;
            let edge = |side: f64| {
                let u = bx + dx * t + side * dy / dx.hypot(dy);
                let v = by + dy * t - side * dx / dx.hypot(dy);
                let point = [PAIR.left[0] + unit * u, PAIR.left[1] - unit * v];
                let offset = PAIR.pinch("L", "Index", point, 1.);
                [point[0] + offset[0], point[1] + offset[1]]
            };
            let [x, y] = edge(-9.);
            let [u, v] = edge(9.);
            assert!(((x - u).hypot(y - v) - 18. * unit).abs() < 1e-6);
        }
    }

    #[test]
    fn rejects_nonfinite_or_clipped_hands() {
        for width in [f64::NAN, f64::INFINITY, 0., 23., 513.] {
            assert!(Gloves { width, ..PAIR }.layers([512, 512]).is_err());
        }
        for left in [[f64::NAN, 250.], [330., f64::INFINITY], [450., 300.], [270., 110.]] {
            assert!(Gloves { left, ..PAIR }.layers([512, 512]).is_err());
        }
        assert!(Gloves { width: 24., ..PAIR }.layers([512, 512]).is_ok());
    }

    #[test]
    fn largest_hands_fit_at_the_edges_of_a_large_portrait() {
        let gloves = Gloves {
            left: [3660.8, 1203.2],
            right: [435.2, 1203.2],
            width: 512.,
        };
        let layers = gloves.layers([4096, 4096]).unwrap();
        for layer in layers {
            assert!(layer.left + layer.image.width() <= 4096);
            assert!(layer.top + layer.image.height() <= 4096);
        }
    }
}
