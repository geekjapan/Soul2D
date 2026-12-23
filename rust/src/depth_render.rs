//! `depth_render`: the depth heat map of the editor as a picture. The colours are `depth_draw::depth_ramp_color`.

use crate::{depth_draw, depth_ops, nodes, Session};
use base64::Engine;
use serde_json::{json, Value};
use std::path::Path;

/// `{target, width, height, path?}` to `{png, …}`, the shape `mcp::call_tool` turns into image content.
pub(crate) fn render(session: &Session, request: &Value) -> Result<Value, String> {
    let side = |key: &str| {
        request.get(key).and_then(Value::as_u64).and_then(|side| u32::try_from(side).ok()).filter(|side| *side >= 2)
            .ok_or_else(|| format!("{key} must be an integer of at least 2"))
    };
    let (width, height) = (side("width")?, side("height")?);
    if u64::from(width) * u64::from(height) > crate::MAX_RENDER_PIXELS {
        return Err("render dimensions exceed the pixel limit".into());
    }
    let path = match request.get("path") {
        None | Some(Value::Null) => None,
        Some(Value::String(path)) => {
            Some(crate::normalized_export_target(path, Path::new(path), session.file_path.as_deref(), "depth.render")?)
        }
        Some(_) => return Err("path must be a string".into()),
    };
    let id = crate::required_id(request, "target")?;
    let node = nodes::find_node(&session.document.model, id).ok_or_else(|| format!("node {id} was not found"))?;
    if node["type"] != "GridDeformer" {
        return Err("target must be a GridDeformer".into());
    }
    let points = depth_ops::grid_points(node)?;
    let depths = depth_ops::read_depth_array(node, "depths")?.ok_or_else(|| format!("GridDeformer {id} has no depths"))?;
    if depths.len() != points.len() {
        return Err(format!("GridDeformer {id} has {} depths for {} vertices", depths.len(), points.len()));
    }
    let min = depths.iter().copied().fold(f32::INFINITY, f32::min);
    let max = depths.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let colors: Vec<[f64; 4]> =
        depths.iter().map(|depth| depth_draw::depth_ramp_color(*depth, min, max).map(f64::from)).collect();

    let columns = points.iter().take_while(|point| point[1] == points[0][1]).count();
    let xs: Vec<f64> = points[..columns].iter().map(|point| f64::from(point[0])).collect();
    let ys: Vec<f64> = points.iter().step_by(columns).map(|point| f64::from(point[1])).collect();
    let extent = |axis: &[f64]| {
        let (first, last) = (axis[0], axis[axis.len() - 1]);
        (first.min(last), first.max(last))
    };
    let ((left, right), (top, bottom)) = (extent(&xs), extent(&ys));
    // The grid fills the picture on one side; its outermost vertices lie on pixel centres.
    let unit = ((right - left) / f64::from(width - 1)).max((bottom - top) / f64::from(height - 1));
    let start = |low: f64, high: f64, side: u32| (low + high - unit * f64::from(side - 1)) / 2.0;
    let (x0, y0) = (start(left, right, width), start(top, bottom, height));
    // The cell of a pixel column or row and how far into it.
    let place = |axis: &[f64], start: f64, pixel: u32| {
        let at = start + unit * f64::from(pixel);
        let slack = 1e-6 * unit;
        axis.windows(2).enumerate().find_map(|(cell, ends)| {
            let inside = at >= ends[0].min(ends[1]) - slack && at <= ends[0].max(ends[1]) + slack;
            inside.then(|| (cell, ((at - ends[0]) / (ends[1] - ends[0])).clamp(0.0, 1.0)))
        })
    };
    let across: Vec<_> = (0..width).map(|pixel| place(&xs, x0, pixel)).collect();
    let mut image = image::RgbaImage::new(width, height);
    for y in 0..height {
        let Some((row, v)) = place(&ys, y0, y) else { continue };
        for (x, place) in across.iter().enumerate() {
            let Some((column, u)) = *place else { continue };
            // The two triangles of a cell, as the editor draws them.
            let corner = row * columns + column;
            let far = corner + columns + 1;
            let (side, near, middle, end) =
                if u >= v { (corner + 1, 1.0 - u, u - v, v) } else { (corner + columns, 1.0 - v, v - u, u) };
            let color = [0, 1, 2, 3].map(|channel| {
                let of = |vertex: usize| colors[vertex][channel];
                (of(corner) * near + of(side) * middle + of(far) * end).round() as u8
            });
            image.put_pixel(x as u32, y, image::Rgba(color));
        }
    }
    let mut png = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| format!("could not encode the depth picture: {error}"))?;
    let mut result = json!({
        "target": id, "width": width, "height": height, "min": min, "max": max,
        "bounds": [x0, y0, x0 + unit * f64::from(width - 1), y0 + unit * f64::from(height - 1)],
        "png": base64::engine::general_purpose::STANDARD.encode(&png),
    });
    if let Some(path) = path {
        crate::write_atomic(&path, &png, true)?;
        result["path"] = request["path"].clone();
    }
    Ok(result)
}
