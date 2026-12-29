use super::{local_image, Curve, Edits, Eye, Guide, Layer, Point};
use image::{imageops, GrayImage, Luma, Rgba, RgbaImage};

pub(super) fn curve([a, b, c]: Curve, x: f64) -> f64 {
    let t = ((x - a[0]) / (c[0] - a[0])).clamp(0.0, 1.0);
    let m = ((b[0] - a[0]) / (c[0] - a[0])).clamp(0.05, 0.95);
    let bow = b[1] - a[1] * (1.0 - m) - c[1] * m;
    a[1] * (1.0 - t) + c[1] * t + bow * libm::pow(t * (1.0 - t) / (m * (1.0 - m)), 0.76)
}

#[derive(Clone, Copy)]
struct Area {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

impl Area {
    fn around([w, h]: [u32; 2], points: &[Point], pad_x: f64, pad_y: f64) -> Self {
        let mut lo = [w as f64, h as f64];
        let mut hi = [0.0_f64; 2];
        for p in points {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        let left = (lo[0] - pad_x).floor().max(0.0) as u32;
        let top = (lo[1] - pad_y).floor().max(0.0) as u32;
        let right = (hi[0] + pad_x).ceil().min(w as f64) as u32;
        let bottom = (hi[1] + pad_y).ceil().min(h as f64) as u32;
        Self {
            left,
            top,
            width: right - left,
            height: bottom - top,
        }
    }

    fn point(self, x: u32, y: u32) -> Point {
        [(x + self.left) as f64 + 0.5, (y + self.top) as f64 + 0.5]
    }

    fn layer(self, name: &str, visible: bool, mut paint: impl FnMut(Point) -> Rgba<u8>) -> Layer {
        let image = RgbaImage::from_fn(self.width, self.height, |x, y| paint(self.point(x, y)));
        Layer {
            name: name.into(),
            left: self.left,
            top: self.top,
            image,
            visible,
        }
    }
}

const CLEAR: Rgba<u8> = Rgba([0; 4]);
const MIN_COVER_ALPHA: u8 = 247;

pub(super) fn cropped(name: &str, pixels: &RgbaImage, left: u32, top: u32, visible: bool) -> Result<Layer, String> {
    let mut x0 = pixels.width();
    let mut y0 = pixels.height();
    let (mut x1, mut y1) = (0, 0);
    for (x, y, p) in pixels.enumerate_pixels() {
        if p[3] > 0 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    if x0 >= x1 || y0 >= y1 {
        return Err(format!(
            "Layer {name} contains no visible pixels. Check its guide or mask."
        ));
    }
    Ok(Layer {
        name: name.into(),
        left: left + x0,
        top: top + y0,
        visible,
        image: imageops::crop_imm(pixels, x0, y0, x1 - x0, y1 - y0).to_image(),
    })
}

fn polygon(mask: &mut GrayImage, points: &[Point], value: u8) {
    let mut cuts = Vec::with_capacity(points.len());
    for y in 0..mask.height() {
        let scan = y as f64 + 0.5;
        cuts.clear();
        for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
            if (a[1] > scan) != (b[1] > scan) {
                let x = a[0] + (b[0] - a[0]) * (scan - a[1]) / (b[1] - a[1]);
                cuts.push(((x - 0.5).ceil() as u32).min(mask.width()));
            }
        }
        cuts.sort_unstable();
        for ends in cuts.chunks_exact(2) {
            for x in ends[0]..ends[1] {
                mask.put_pixel(x, y, Luma([value]));
            }
        }
    }
}

fn blend(a: Rgba<u8>, b: Rgba<u8>, t: f64) -> Rgba<u8> {
    Rgba(std::array::from_fn(|i| {
        ((1.0 - t) * a[i] as f64 + t * b[i] as f64).round() as u8
    }))
}

fn fill_holes(pixels: &mut RgbaImage, mask: &GrayImage) {
    let (w, h) = mask.dimensions();
    if w == 1 && h == 1 {
        if mask.get_pixel(0, 0)[0] != 0 {
            pixels.put_pixel(0, 0, CLEAR);
        }
        return;
    }
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut missing = GrayImage::new(cw, ch);
    let mut coarse = RgbaImage::from_fn(cw, ch, |x, y| {
        let mut sum = [0_u32; 4];
        let mut count = 0;
        for py in 2 * y..(2 * y + 2).min(h) {
            for px in 2 * x..(2 * x + 2).min(w) {
                if mask.get_pixel(px, py)[0] != 0 {
                    continue;
                }
                let p = pixels.get_pixel(px, py);
                count += 1;
                for i in 0..4 {
                    sum[i] += u32::from(p[i]);
                }
            }
        }
        if count == 0 {
            missing.put_pixel(x, y, Luma([255]));
            CLEAR
        } else {
            Rgba(sum.map(|v| ((v + count / 2) / count) as u8))
        }
    });
    if missing.pixels().any(|v| v[0] > 0) {
        fill_holes(&mut coarse, &missing);
    }
    let filled = imageops::resize(&coarse, w, h, imageops::FilterType::Triangle);
    for (x, y, p) in mask.enumerate_pixels() {
        if p[0] > 0 {
            pixels.put_pixel(x, y, *filled.get_pixel(x, y));
        }
    }
}

fn inpaint(base: &mut RgbaImage, mask: &GrayImage, left: u32, top: u32, skin: Option<Rgba<u8>>) {
    let (w, h) = mask.dimensions();
    let mut premul = RgbaImage::from_fn(w, h, |x, y| {
        if mask.get_pixel(x, y)[0] > 0 {
            return CLEAR;
        }
        let [r, g, b, a] = base.get_pixel(left + x, top + y).0;
        let mul = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
        Rgba([mul(r), mul(g), mul(b), a])
    });
    fill_holes(&mut premul, mask);
    let influence = skin.map(|color| {
        let spread = (w.min(h) as f32 * 0.14).max(1.0);
        (color, imageops::fast_blur(mask, spread))
    });
    for (x, y, p) in mask.enumerate_pixels() {
        if p[0] == 0 {
            continue;
        }
        let dest = base.get_pixel_mut(left + x, top + y);
        let [r, g, b, a] = premul.get_pixel(x, y).0;
        if a < 125 || dest[3] < MIN_COVER_ALPHA {
            *dest = CLEAR;
            continue;
        }
        let div = |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
        let fill = Rgba([div(r), div(g), div(b), a.min(dest[3])]);
        *dest = if let Some((tone, field)) = &influence {
            let depth = ((f64::from(field.get_pixel(x, y)[0]) - 108.0) / 146.0).clamp(0.0, 1.0);
            blend(fill, *tone, 0.80 * depth)
        } else {
            fill
        };
    }
}

fn foreground(base: &mut RgbaImage, guide: &Guide, edits: &Edits) -> Result<Vec<Layer>, String> {
    let [w, h] = guide.size;
    let mut output = Vec::new();
    let mut total = 0;
    for overlay in guide.overlays.iter().rev() {
        let mask = if let Some(name) = &overlay.mask_path {
            let img = local_image(edits, name, guide.size)?;
            let alpha = img.pixels().any(|p| p[3] < 255);
            GrayImage::from_fn(w, h, |x, y| {
                let p = img.get_pixel(x, y);
                Luma([if p[if alpha { 3 } else { 0 }] >= 128 { 255 } else { 0 }])
            })
        } else {
            let mut mask = GrayImage::new(w, h);
            polygon(&mut mask, &overlay.outline, 255);
            for hole in &overlay.holes {
                polygon(&mut mask, hole, 0);
            }
            mask
        };
        let name = format!("Front.{}", overlay.name);
        let image = RgbaImage::from_fn(w, h, |x, y| {
            if mask.get_pixel(x, y)[0] == 0 {
                CLEAR
            } else {
                *base.get_pixel(x, y)
            }
        });
        let layer = cropped(&name, &image, 0, 0, true)?;
        total += u64::from(layer.image.width()) * u64::from(layer.image.height());
        if total > 24 * 1024 * 1024 {
            return Err("The cropped overlays exceed 24 megapixels".into());
        }
        let x = layer.left.saturating_sub(4);
        let y = layer.top.saturating_sub(4);
        let right = (layer.left + layer.image.width() + 4).min(w);
        let bottom = (layer.top + layer.image.height() + 4).min(h);
        let mask = GrayImage::from_fn(right - x, bottom - y, |u, v| {
            if base.get_pixel(u + x, v + y)[3] == 0 {
                Luma([0])
            } else {
                *mask.get_pixel(u + x, v + y)
            }
        });
        inpaint(base, &mask, x, y, None);
        output.push(layer);
    }
    output.reverse();
    Ok(output)
}

fn skin_sample(base: &RgbaImage, [cx, cy]: Point, width: f64) -> Option<Rgba<u8>> {
    let mut colors = Vec::new();
    for dx in -6..=6 {
        for dy in -3..=3 {
            let x = (cx + width * 0.045 * dx as f64) as u32;
            let y = (cy + width * 0.035 * dy as f64) as u32;
            if let Some(p) = base.get_pixel_checked(x, y).filter(|p| p[3] >= 128) {
                colors.push(*p);
            }
        }
    }
    let mid = colors.len() / 2;
    if mid == 0 {
        return None;
    }
    Some(Rgba(std::array::from_fn(|i| {
        colors.select_nth_unstable_by_key(mid, |p| p[i]).1[i]
    })))
}

fn lift(
    base: &mut RgbaImage,
    area: Area,
    skin: Option<Rgba<u8>>,
    mut contains: impl FnMut(Point) -> bool,
) -> RgbaImage {
    let mask = GrayImage::from_fn(area.width, area.height, |x, y| {
        Luma([if contains(area.point(x, y)) { 255 } else { 0 }])
    });
    let image = RgbaImage::from_fn(area.width, area.height, |x, y| {
        if mask.get_pixel(x, y)[0] == 0 {
            CLEAR
        } else {
            *base.get_pixel(area.left + x, area.top + y)
        }
    });
    inpaint(base, &mask, area.left, area.top, skin);
    image
}

fn brow(base: &mut RgbaImage, points: Curve, suffix: &str) -> Result<Layer, String> {
    let width = points[2][0] - points[0][0];
    let area = Area::around([base.width(), base.height()], &points, 0.14 * width, 0.24 * width);
    let skin = skin_sample(base, [points[1][0], points[1][1] + width * 0.2], width);
    let image = lift(base, area, skin, |[x, y]| {
        let dx = (points[0][0] - x).max(x - points[2][0]).max(0.0);
        libm::hypot(dx, y - curve(points, x)) < 0.095 * width
    });
    cropped(&format!("Brow.{suffix}"), &image, area.left, area.top, true)
}

pub(super) fn shut_y(eye: &Eye, x: f64) -> f64 {
    let [l, t, r, b] = eye.rim;
    let u = (x - l[0]) / (r[0] - l[0]);
    let height = b[1] - t[1];
    l[1] + (r[1] - l[1]) * u + height * (0.12 + 0.18 * 4.0 * u * (1.0 - u))
}

fn lift_eye(base: &mut RgbaImage, eye: &Eye, area: Area, outward: f64) -> RgbaImage {
    let [l, t, r, b] = eye.rim;
    let [ix, iy, rx, ry] = eye.iris;
    let width = r[0] - l[0];
    let height = b[1] - t[1];
    let mid = (l[0] + r[0]) * 0.5;
    let slope = (r[1] - l[1]) / width;
    let axis = |x: f64| l[1] + slope * (x - l[0]);
    let above = (axis(t[0]) - t[1]).max(0.25 * width) + (0.28 * width).max(0.55 * height);
    let below = (b[1] - axis(b[0]) + 0.35 * height).max(0.34 * width);

    // A lash, frame or wisp on the cut edge must not bleed into the entire eyelid.
    // Estimate a gradient from four small patches, discounting outliers relative to the cheek.
    let Some(tone) = skin_sample(base, [mid, b[1] + width * 0.24], width)
        .or_else(|| skin_sample(base, [mid, t[1] - width * 0.3], width))
    else {
        return lift(base, area, None, |[x, y]| {
            (l[0]..=r[0]).contains(&x)
                && (curve([l, t, r], x) - height * 0.5..=curve([l, b, r], x) + height * 0.25).contains(&y)
        });
    };
    let contrast = |a: Rgba<u8>, b: Rgba<u8>| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap() as f64;
    let sample = |x: f64, y: f64| {
        let patch = skin_sample(base, [x, y], width * 0.65).unwrap_or(tone);
        blend(tone, patch, 1.0 / (1.0 + (contrast(tone, patch) / 38.0).powi(4)))
    };
    let corners = [mid - 0.3 * width, mid + 0.3 * width]
        .map(|x| [sample(x, axis(x) - above), sample(x, axis(x) + below + 0.04 * width)]);
    let mut cut = RgbaImage::new(area.width, area.height);
    for x in 0..area.width {
        let px = area.point(x, 0)[0];
        let u = (px - mid) / width;
        // A rounded envelope follows the tilted eye, including the fan beyond the outer corner.
        // The top edge tilts less than the corner line, leaving room for the inner lashes.
        let outer = u * outward > 0.0;
        let radius = if outer {
            0.79
        } else {
            0.61 + 0.22 * slope.abs().min(0.6)
        };
        if u.abs() >= radius {
            continue;
        }
        let d = (u / radius).powi(2);
        let span = (1.0 - d * d).sqrt();
        let arch = if outer { (1.0 - d).sqrt() } else { span };
        let mut top = axis(px) - (above + 0.5 * slope * (px - mid)) * arch;
        if let Some(brow) = eye.brow {
            top = top.max(curve(brow, px) + width * 0.11);
        }
        let mut bottom = axis(px) + below * span;
        if u.abs() <= 0.50 {
            top = top.min(curve([l, t, r], px) - width * 0.09);
            bottom = bottom.max(curve([l, b, r], px) + width * 0.06);
            let dx = (px - ix) / rx;
            if dx.abs() < 1.0 {
                let radius = ry * (1.0 - dx * dx).sqrt();
                top = top.min(iy - radius);
                bottom = bottom.max(iy + radius);
            }
        }
        if bottom <= top {
            continue;
        }
        let across = (u + 0.5).clamp(0.0, 1.0);
        let upper = blend(corners[0][0], corners[1][0], across);
        let lower = blend(corners[0][1], corners[1][1], across);
        // Softly preserve hair framing the eye. Sample small patches beyond the lash tips.
        // A lone strand above an eye must not leave a vertical stripe across a closed lid.
        let margin = u * outward;
        let (outer_top, outer_bottom, outside) = if margin > 0.37 {
            let sample = |y| skin_sample(base, [px, y], width * 0.24).unwrap_or(tone);
            let a = sample(top.min(axis(px) - 0.35 * width) - 0.06 * width);
            let b = sample(bottom.max(axis(px) + 0.35 * width) + 0.06 * width);
            let agreement = 1.0 / (1.0 + (contrast(a, b) / 76.0).powi(4));
            (a, b, ((margin - 0.37) / 0.18).min(1.0) * agreement)
        } else {
            (upper, lower, 0.0)
        };
        for y in 0..area.height {
            let py = area.point(x, y)[1];
            let edge = (py - top).min(bottom - py);
            if edge < 0.0 {
                continue;
            }
            let pixel = base.get_pixel_mut(area.left + x, area.top + y);
            cut.put_pixel(x, y, *pixel);
            if pixel[3] < MIN_COVER_ALPHA {
                *pixel = CLEAR;
                continue;
            }
            let v = (py - top) / (bottom - top);
            let mut skin = blend(upper, lower, v);
            if outside > 0.0 {
                let adjacent = blend(outer_top, outer_bottom, ((v - 0.16) / 0.68).clamp(0.0, 1.0));
                skin = blend(skin, adjacent, outside);
            }
            skin[3] = pixel[3];
            // Feather the boundary on skin, but fully remove contrasting lash tips there.
            let strength = (edge / (0.12 * width)).max(contrast(*pixel, skin) / 55.0);
            *pixel = blend(*pixel, skin, strength.min(1.0));
        }
    }
    cut
}

/// Vision may return the inner lid or an ink box including hair. Grow from the
/// iris through contrasting pixels, not through the strip of skin beside it.
pub(super) fn landmark_eye(
    base: &mut RgbaImage,
    [x, y]: Point,
    gap: f64,
    side: f64,
) -> Result<(RgbaImage, Point), String> {
    let area = Area::around([base.width(), base.height()], &[[x, y]], gap * 0.5, gap * 0.52);
    let cheek = skin_sample(base, [x - side * gap * 0.09, y + gap * 0.42], gap * 0.55)
        .ok_or("Cannot sample skin below the eye")?;
    let contrast = |a: Rgba<u8>, b: Rgba<u8>| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap();
    let pixel = |i, j| *base.get_pixel(area.left + i, area.top + j);
    let mut mass = 0.;
    let (mut cx, mut cy) = (0., 0.);
    for j in 0..area.height {
        for i in 0..area.width {
            let [px, py] = area.point(i, j);
            if (px - x).abs() > 0.19 * gap || !(y - gap * 0.14..y + gap * 0.29).contains(&py) {
                continue;
            }
            let p = pixel(i, j);
            let weight = f64::from(cheek[0].saturating_sub(p[0]).saturating_sub(30));
            if p[3] >= 128 {
                mass += weight;
                cx += px * weight;
                cy += py * weight;
            }
        }
    }
    if mass == 0. {
        return Err("No visible iris at Vision eye landmarks".into());
    }
    let (cx, cy) = (cx / mass, cy / mass);
    let temple = skin_sample(base, [cx - side * 0.14 * gap, cy - 0.24 * gap], gap * 0.32)
        .filter(|&p| contrast(p, cheek) < 55)
        .unwrap_or(cheek);
    let skin_distance = |p| contrast(p, cheek).min(contrast(p, temple));
    let ink = |p: Rgba<u8>| u16::from(p[0]) * 3 < u16::from(cheek[0]) * 2;
    // A side lock can touch the lashes. Stop at the first column of paint
    // continuing above and below the eye, even when the two have the same colour.
    let row = |v: f64| ((cy + gap * v) as u32).saturating_sub(area.top).min(area.height);
    let (mut outer, mut lower) = (0.43_f64, 0.43_f64);
    for i in 0..area.width {
        let u = side * (area.point(i, 0)[0] - cx) / gap;
        if !(0.19..0.44).contains(&u) {
            continue;
        }
        let skin = |j| j < area.height && skin_distance(pixel(i, j)) < 35;
        if (-6..=6).filter(|&k| skin(row(k as f64 * 0.045))).count() <= 1 {
            // A long lash may leave a narrow gap above it while hair still borders the cheek.
            if !(row(-0.35)..row(-0.11)).any(skin) {
                outer = outer.min(u);
            }
            if !(row(0.11)..row(0.35)).any(skin) {
                lower = lower.min(u);
            }
        }
    }
    let lower = lower.min(outer);
    const LASH: u8 = 2;
    let mut seeds = Vec::new();
    let mut mask = GrayImage::from_fn(area.width, area.height, |i, j| {
        let [px, py] = area.point(i, j);
        let (u, v) = ((px - cx) / gap, (py - cy) / gap);
        let p = pixel(i, j);
        if side * u >= outer || u.abs() >= 0.43 || p[3] < 128 || (v >= 0. && side * u >= lower) {
            return Luma([0]);
        }
        // Beyond the lid, follow dark lash tips only upwards from connected eye ink.
        let ry = if v < 0. { 0.225 } else { 0.35 };
        if (u / 0.43).powi(4) + (v / ry).powi(4) > 1. {
            return Luma([if v < 0. && ink(p) { LASH } else { 0 }]);
        }
        let core = u * u + v * v < 0.13 * 0.13;
        if core {
            seeds.push((i, j));
            Luma([255])
        } else {
            Luma([u8::from(skin_distance(p) >= 26)])
        }
    });
    while let Some((i, j)) = seeds.pop() {
        for b in j.saturating_sub(1)..=(j + 1).min(area.height - 1) {
            for a in i.saturating_sub(1)..=(i + 1).min(area.width - 1) {
                let candidate = mask.get_pixel(a, b)[0];
                if candidate == 1 || (candidate == LASH && b < j && ink(pixel(i, j))) {
                    mask.put_pixel(a, b, Luma([255]));
                    seeds.push((a, b));
                }
            }
        }
    }
    let edge = imageops::fast_blur(&mask, (gap as f32 * 0.018).max(0.8));
    let mut canvas = RgbaImage::new(base.width(), base.height());
    for i in 0..area.width {
        let px = area.point(i, 0)[0];
        let outward = side * (px - cx) / gap;
        if outward >= outer {
            // A horizontal lash can cross a vertical lock. Restore the lock
            // from its own colour above and below the short stroke.
            if outward < outer + 0.06 {
                let radius = (gap * 0.08).ceil() as u32;
                let inside = (i as f64 - side * f64::from(radius)) as u32;
                for j in radius..area.height.saturating_sub(radius) {
                    if (area.point(i, j)[1] - cy).abs() > 0.1 * gap
                        || !mask.get_pixel_checked(inside, j).is_some_and(|p| p[0] == 255)
                    {
                        continue;
                    }
                    let (x, y) = (area.left + i, area.top + j);
                    let a = *base.get_pixel(x, y - radius);
                    let b = *base.get_pixel(x, y + radius);
                    let p = base.get_pixel_mut(x, y);
                    if a[0].min(b[0]).saturating_sub(p[0]) > 50 && contrast(a, b) < 55 {
                        canvas.put_pixel(x, y, *p);
                        *p = blend(a, b, 0.5);
                    }
                }
            }
            continue;
        }
        // At a lock below the outer corner, stop at the lightest gap under the lash.
        let end = if outward >= lower {
            (row(-0.11)..=row(0.).min(area.height - 1))
                .max_by_key(|&j| base.get_pixel(area.left + i, area.top + j)[0])
                .unwrap_or(row(0.))
        } else {
            area.height
        };
        let mut rows = (0..end).filter(|&j| mask.get_pixel(i, j)[0] == 255 || edge.get_pixel(i, j)[0] > 8);
        let Some(top) = rows.next() else { continue };
        let bottom = rows.last().unwrap_or(top);
        let sample = |row: f64| {
            let patch = skin_sample(base, [px, row], gap * 0.18).unwrap_or(cheek);
            blend(
                cheek,
                patch,
                1. / (1. + (f64::from(contrast(patch, cheek)) / 45.).powi(4)),
            )
        };
        let above = sample(area.point(i, top)[1] - gap * 0.055);
        let below = sample(area.point(i, bottom)[1] + gap * 0.055);
        for j in top..=bottom {
            let py = area.point(i, j)[1];
            // A thin lock along the cheek can meet a lash and then curve inward.
            if lower < 0.4 && outward > 0.17 && py > cy && outward + 0.48 * (py - cy) / gap >= lower + 0.045 {
                continue;
            }
            let p = base.get_pixel_mut(area.left + i, area.top + j);
            let mut fill = blend(above, below, f64::from(j - top + 1) / f64::from(bottom - top + 2));
            fill[3] = p[3];
            if mask.get_pixel(i, j)[0] != 255 && skin_distance(*p) > 55 {
                continue;
            }
            let delta = contrast(*p, fill);
            if delta > 3 {
                let mut moved = *p;
                moved[3] = (u16::from(moved[3]) * u16::from(delta.min(18)) / 18) as u8;
                canvas.put_pixel(area.left + i, area.top + j, moved);
                *p = fill;
            }
        }
    }
    Ok((canvas, [cx, cy]))
}

/// Find the lip stroke within the face. A landmark box extending down to the
/// neck must not turn the chin and its surrounding skin into a mouth texture.
pub(super) fn landmark_mouth(base: &mut RgbaImage, [x, y]: Point, eye_y: f64, gap: f64) -> Result<RgbaImage, String> {
    // Vision can land on the chin. Search the whole eye-relative band.
    let size = [base.width(), base.height()];
    let top = eye_y + 0.42 * gap;
    let bottom = eye_y + 0.92 * gap + 0.5;
    let search = Area::around(size, &[[x, top], [x, bottom]], gap * 0.24, 0.);
    let radius = (gap * 0.13).ceil() as u32;
    let stroke = |px, py| {
        let p = base.get_pixel(px, py);
        let above = base.get_pixel(px, py.saturating_sub(radius));
        let below = base.get_pixel(px, (py + radius).min(base.height() - 1));
        // Exclude the transition from facial skin to the shadow under the jaw.
        if p[3].min(above[3]).min(below[3]) < 128 || above[1].abs_diff(below[1]) > 30 {
            return 0;
        }
        above[1].min(below[1]).saturating_sub(p[1])
    };
    let mut best = None;
    for j in 0..search.height {
        let py = search.point(0, j)[1];
        if !(top..=bottom).contains(&py) {
            continue;
        }
        let score: u32 = (0..search.width)
            .filter(|&i| (search.point(i, j)[0] - x).abs() < gap * 0.24)
            .map(|i| u32::from(stroke(search.left + i, search.top + j).saturating_sub(12)))
            .sum();
        let rank = score as f64 / (1. + ((py - y) / gap).powi(2));
        if rank > best.map_or(0., |(r, _)| r) {
            best = Some((rank, py));
        }
    }
    let (_, row) = best.ok_or("No visible lips inside the face")?;
    let sample = skin_sample(base, [x, row - gap * 0.16], gap * 0.4).ok_or("No skin above the lips")?;
    // Keep the original inpainting grid unless it would clip the lip mask and its edge.
    let pad = (gap * 0.46).max((row - y).abs() + gap * 0.2);
    let area = Area::around(size, &[[x, y]], gap * 0.4, pad);
    let mask = GrayImage::from_fn(area.width, area.height, |i, j| {
        let [px, py] = area.point(i, j);
        let inside = ((px - x) / (gap * 0.37)).powi(2) + ((py - row) / (gap * 0.17)).powi(2) <= 1.;
        let (i, j) = (area.left + i, area.top + j);
        let dark = sample[1].saturating_sub(base.get_pixel(i, j)[1]);
        Luma([if inside && (stroke(i, j) > 8 || dark > 30) {
            255
        } else {
            0
        }])
    });
    // Include antialiased lip edges so they cannot seed the inpainting.
    let edge = imageops::fast_blur(&mask, (gap as f32 * 0.01).max(0.8));
    let mut mask = mask;
    let mut canvas = RgbaImage::new(base.width(), base.height());
    for (i, j, p) in mask.enumerate_pixels_mut() {
        if p[0] > 0 || edge.get_pixel(i, j)[0] > 12 {
            p[0] = 255;
            canvas.put_pixel(
                area.left + i,
                area.top + j,
                *base.get_pixel(area.left + i, area.top + j),
            );
        }
    }
    inpaint(base, &mask, area.left, area.top, None);
    Ok(canvas)
}

fn eye_parts(base: &mut RgbaImage, eye: &Eye, suffix: &str, parts: &mut Vec<Layer>) -> Result<(), String> {
    let [l, t, r, b] = eye.rim;
    let [ix, iy, rx, ry] = eye.iris;
    let width = r[0] - l[0];
    let height = b[1] - t[1];
    let size = [base.width(), base.height()];
    let area = Area::around(size, &eye.rim, width * 0.38, (height * 1.04).max(width * 0.55));
    let mid = (r[0] + l[0]) * 0.5;
    let direction = if suffix == "L" { -1.0 } else { 1.0 };
    let cut = lift_eye(base, eye, area, direction);
    let mut layers: [_; 4] = std::array::from_fn(|_| RgbaImage::new(area.width, area.height));
    let mut ink = Rgba([56, 31, 42, 255]);
    for (x, y, p) in cut.enumerate_pixels() {
        if p[3] == 0 {
            continue;
        }
        let [px, py] = area.point(x, y);
        let up = curve([l, t, r], px);
        let low = curve([l, b, r], px);
        if px >= l[0] && px <= r[0] && py >= up && py < low {
            if ((px - ix) / rx).powi(2) + ((py - iy) / ry).powi(2) <= 1.07 {
                let shade = (1.0 - (py - up) / (low - up)).powi(4);
                layers[0].put_pixel(
                    x,
                    y,
                    blend(Rgba([253, 246, 243, 255]), Rgba([160, 121, 121, 255]), shade * 0.52),
                );
                layers[1].put_pixel(x, y, *p);
            } else {
                layers[0].put_pixel(x, y, *p);
            }
        } else if py < (up + low) * 0.5 {
            if p[3] > 200 && p[0] < ink[0] && p[1] < ink[1] {
                ink = *p;
            }
            layers[2].put_pixel(x, y, *p);
        } else {
            layers[3].put_pixel(x, y, *p);
        }
    }
    for x in 0..area.width {
        let dx = (area.point(x, 0)[0] - ix) / rx;
        if dx.abs() >= 1.0 {
            continue;
        }
        let mut visible = (0..area.height).filter(|&y| layers[1].get_pixel(x, y)[3] > 0);
        let Some(first) = visible.next() else {
            continue;
        };
        let last = visible.next_back().unwrap_or(first);
        let radius = ry * (1.0 - dx * dx).sqrt();
        for y in 0..area.height {
            if (first..=last).contains(&y) || (area.point(x, y)[1] - iy).abs() > radius {
                continue;
            }
            let nearest = y.clamp(first, last);
            let color = *layers[1].get_pixel(x, nearest);
            let fade = (y.abs_diff(nearest) as f64 / ry).min(1.0);
            layers[1].put_pixel(x, y, blend(color, ink, fade * 0.56));
        }
    }
    for (kind, image) in ["Sclera", "Iris", "UpperLid", "LowerLid"].iter().zip(&layers) {
        parts.push(cropped(&format!("{kind}.{suffix}"), image, area.left, area.top, true)?);
    }
    let closed = area.layer(&format!("Closed.{suffix}"), false, |[x, y]| {
        let u = (x - mid) / (width * 0.59);
        let line = shut_y(eye, x);
        let wing = (u * direction - 0.52).max(0.0);
        let thickness = width * (0.029 + 0.023 * u * direction).max(0.013) * (1.0 - u.powi(4)).max(0.0);
        let d = (y - line + width * wing * wing * 0.22).abs();
        let mut p = ink;
        let mut alpha = (thickness + 0.5 - d).clamp(0.0, 1.0);
        for start in [0.45, 0.61, 0.72] {
            let t = (u * direction - start) / 0.20;
            if (0.0..1.0).contains(&t) {
                let lash = (line - y - width * (t * 0.095 + t * t * 0.026)).abs();
                alpha = alpha.max((width * 0.021 * (1.0 - t) + 0.5 - lash).clamp(0.0, 1.0));
            }
        }
        p[3] = (255.0 * alpha) as u8;
        if u.abs() < 1.0 {
            p
        } else {
            CLEAR
        }
    });
    parts.push(closed);
    let center = [b[0], b[1] + width * 0.24];
    let cheek = Area::around(size, &[center], width * 0.57, width * 0.22);
    parts.push(cheek.layer(&format!("Blush.{suffix}"), false, |[x, y]| {
        let falloff = 1.0 - ((x - center[0]) / (width * 0.56)).powi(2) - ((y - center[1]) / (width * 0.21)).powi(2);
        Rgba([245, 89, 99, (104.0 * falloff.clamp(0.0, 1.0).powi(2)) as u8])
    }));
    if let Some(points) = eye.brow {
        parts.push(brow(base, points, suffix)?);
    }
    Ok(())
}

pub(super) fn lip_shape(points: Curve, x: f64) -> (f64, f64) {
    let width = points[2][0] - points[0][0];
    let t = 2.0 * (x - points[0][0]) / width - 1.0;
    (curve(points, x), width * libm::pow((1.0 - t * t).max(0.0), 0.75))
}

fn lips(base: &mut RgbaImage, mouth: Curve, parts: &mut Vec<Layer>) -> Result<(), String> {
    let width = mouth[2][0] - mouth[0][0];
    let area = Area::around([base.width(), base.height()], &mouth, width * 0.19, width * 0.43);
    let skin = skin_sample(base, [mouth[1][0], mouth[1][1] + width * 0.37], width);
    let cut = lift(base, area, skin, |[x, y]| {
        let t = ((x - mouth[0][0]) / width - 0.5) / 0.62;
        let edge = (1.0 - t * t).max(0.0).sqrt();
        let d = y - curve(mouth, x);
        d >= -width * edge * 0.21 && d <= width * edge * 0.32 && t.abs() < 1.0
    });
    for name in ["Mouth", "Tongue", "Teeth"] {
        let layer = area.layer(name, false, |[x, y]| {
            let (line, span) = lip_shape(mouth, x);
            let v = y - line;
            let normalized = ((x - mouth[0][0]) / width - 0.5) * 2.0;
            if span == 0.0 || v < -span * 0.11 || v > span * 0.27 {
                return CLEAR;
            }
            let t = (v / span + 0.11) / 0.38;
            match name {
                "Mouth" => blend(Rgba([75, 22, 39, 255]), Rgba([162, 48, 76, 255]), t),
                "Teeth" if t < 0.21 && normalized.abs() < 0.8 => Rgba([255, 240, 226, 244]),
                "Tongue" if t > 0.59 + 0.5 * normalized.powi(2) => {
                    blend(Rgba([246, 127, 144, 255]), Rgba([203, 61, 87, 255]), t)
                }
                _ => CLEAR,
            }
        });
        parts.push(layer);
    }
    for (top, name) in [(true, "Lip.Top"), (false, "Lip.Bottom")] {
        let pixels = RgbaImage::from_fn(area.width, area.height, |x, y| {
            let [px, py] = area.point(x, y);
            if (py < curve(mouth, px)) == top {
                *cut.get_pixel(x, y)
            } else {
                CLEAR
            }
        });
        parts.push(cropped(name, &pixels, area.left, area.top, true)?);
    }
    Ok(())
}

pub(super) fn separate(source: &RgbaImage, guide: &Guide, edits: &Edits) -> Result<Vec<Layer>, String> {
    let mut base = source.clone();
    let front = foreground(&mut base, guide, edits)?;
    let mut face = Vec::new();
    for (eye, side) in guide.eyes.iter().zip(["L", "R"]) {
        eye_parts(&mut base, eye, side, &mut face)?;
    }
    lips(&mut base, guide.mouth, &mut face)?;
    let [w, h] = guide.size;
    let line = ((guide.chin[1] + guide.spacing() * 0.09).round() as u32).min(h);
    let mut layers = Vec::new();
    if line < h {
        let body = imageops::crop_imm(&base, 0, line, w, h - line).to_image();
        if let Ok(part) = cropped("Body", &body, 0, line, true) {
            layers.push(part);
        }
    }
    let head = imageops::crop_imm(&base, 0, 0, w, line).to_image();
    layers.push(cropped("Head", &head, 0, 0, true)?);
    layers.extend(face);
    layers.extend(front);
    if let Some(gloves) = &guide.gloves {
        layers.extend(gloves.layers(guide.size)?);
    }
    let mut total = 0;
    for name in guide.paints.keys() {
        if !layers.iter().any(|layer| layer.name == *name) {
            let known = crate::mcp::known_names(name, layers.iter().map(|layer| layer.name.as_str()));
            return Err(format!("paints: there is no layer {}; this portrait has {known}", crate::mcp::echoed([name.as_str()])));
        }
    }
    for layer in &mut layers {
        if let Some(name) = guide.paints.get(&layer.name) {
            let image = local_image(edits, name, guide.size)?;
            *layer = cropped(&layer.name, &image, 0, 0, layer.visible)?;
        }
        total += u64::from(layer.image.width()) * u64::from(layer.image.height());
        if total > 48 * 1024 * 1024 {
            return Err("Portrait layers exceed 48 megapixels".into());
        }
    }
    Ok(layers)
}
