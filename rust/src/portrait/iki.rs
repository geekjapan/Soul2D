//! Local Iki auto-rig. Only a validated result can replace a document.
use super::{paint, Point};
use crate::{caller::CancelToken, model_import, psd};
use image::{imageops, RgbaImage};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type Layers = Vec<(String, RgbaImage)>;

pub struct Rig(pub(crate) model_import::ImportedModel);

impl Rig {
    pub fn parts(&self) -> usize {
        self.0.textures.len()
    }
}

fn check_size(w: u32, h: u32, count: usize) -> Result<(), String> {
    if w == 0 || h == 0 || w.max(h) > 8192 || count > 48 || w as u64 * h as u64 * count as u64 > 64_000_000 {
        return Err("Iki supports up to 48 layers, 8192 px per side and 64 MP across layers".into());
    }
    Ok(())
}

fn check_cancel(cancel: &CancelToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("Iki cancelled".into())
    } else {
        Ok(())
    }
}

fn folder(path: &Path, cancel: &CancelToken) -> Result<Layers, String> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry
            .path()
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            return Err(format!(
                "Use a regular PNG instead of a symbolic link: {}",
                entry.path().display()
            ));
        }
        if kind.is_file() {
            files.push(entry.path());
            check_size(1, 1, files.len())?;
        }
    }
    files.sort();
    let mut size = None;
    let mut layers = Vec::new();
    for file in &files {
        check_cancel(cancel)?;
        let (name, image) = model_import::read_rgba(file)?;
        check_size(image.width(), image.height(), files.len())?;
        if *size.get_or_insert(image.dimensions()) != image.dimensions() {
            return Err(format!("{name}: PNG layers must share one canvas size"));
        }
        layers.push((name, image));
    }
    Ok(layers)
}

fn photoshop(path: &str, cancel: &CancelToken) -> Result<Layers, String> {
    let bytes = crate::read_bounded_file(path, crate::MAX_PSD_BYTES, "PSD")?;
    let doc = psd::parse(&bytes, &psd::Limits::default())?;
    let mut layers = Vec::new();
    for (i, layer) in doc.layers.iter().enumerate() {
        check_cancel(cancel)?;
        if layer.kind != psd::LayerType::Any {
            return Err("Use flat, unclipped Normal PSD layers for Iki".into());
        }
        if !layer.visible() || !layer.has_pixel_data() {
            continue;
        }
        if layer.clipped || layer.blend_mode != psd::BlendMode::Normal {
            return Err("Use flat, unclipped Normal PSD layers for Iki".into());
        }
        check_size(doc.width, doc.height, layers.len() + 1)?;
        check_size(layer.width(), layer.height(), 1)?;
        let mut pixels =
            RgbaImage::from_raw(layer.width(), layer.height(), doc.layer_rgba(i)?).ok_or("Invalid PSD layer")?;
        for p in pixels.pixels_mut() {
            p[3] = (p[3] as u16 * layer.opacity as u16 / 255) as u8;
        }
        let mut canvas = RgbaImage::new(doc.width, doc.height);
        imageops::replace(&mut canvas, &pixels, layer.left.into(), layer.top.into());
        layers.push((layer.name.clone(), canvas));
    }
    Ok(layers)
}

// Drain both pipes while feeding pixels so a failed helper cannot block the editor on a full pipe.
fn run(
    command: &mut Command,
    cancel: &CancelToken,
    write: impl FnOnce(&mut std::process::ChildStdin) -> std::io::Result<()> + Send,
) -> Result<Vec<u8>, String> {
    check_cancel(cancel)?;
    let mut child = command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Iki helper unavailable ({e}). Check tools/iki/setup.py and Node."))?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let errors = child.stderr.take().unwrap();
    let mut bytes = Vec::new();
    let mut diagnostics = Vec::new();
    const MAX: u64 = 32 * 1024 * 1024;
    std::thread::scope(|scope| {
        let sent = scope.spawn(move || write(&mut input));
        let read = scope.spawn(|| output.take(MAX + 1).read_to_end(&mut bytes));
        let log = scope.spawn(|| errors.take(65536).read_to_end(&mut diagnostics));
        let started = Instant::now();
        let status = loop {
            if cancel.is_cancelled() || started.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                check_cancel(cancel)?;
                return Err("Iki timed out".into());
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e.to_string());
                }
            }
        };
        log.join().unwrap().map_err(|e| e.to_string())?;
        let len = read.join().unwrap().map_err(|e| e.to_string())?;
        if len as u64 > MAX {
            return Err("Iki output exceeds 32 MiB".into());
        }
        if !status.success() {
            return Err(format!("Iki helper exited with {status}"));
        }
        sent.join()
            .unwrap()
            .map_err(|e| format!("Iki helper stopped reading the input: {e}"))?;
        if len == 0 {
            return Err("Iki helper returned no result".into());
        }
        Ok(())
    })
    .map_err(|e| {
        if cancel.is_cancelled() {
            return "Iki cancelled".to_owned();
        }
        let detail = String::from_utf8_lossy(&diagnostics);
        // The status bar is one line. Prefer the helper's reason over system logs.
        let reason = detail
            .lines()
            .find_map(|line| line.strip_prefix("Iki Vision: "))
            .unwrap_or(detail.trim());
        if reason.is_empty() {
            e
        } else {
            format!("{} ({e})", reason.chars().take(2048).collect::<String>())
        }
    })?;
    Ok(bytes)
}

fn split(mut face: RgbaImage, mut regions: [Vec<Point>; 3]) -> Result<Layers, String> {
    let (w, h) = face.dimensions();
    let mut layers = Vec::new();
    for points in &regions {
        if !(3..=128).contains(&points.len())
            || points
                .iter()
                .any(|&[x, y]| !(0.0..w as f64).contains(&x) || !(0.0..h as f64).contains(&y))
        {
            return Err("Invalid Vision landmarks".into());
        }
    }
    let center = |points: &[Point]| {
        [0, 1].map(|i| {
            let (lo, hi) = points
                .iter()
                .map(|p| p[i])
                .fold((f64::MAX, 0_f64), |(a, b), v| (a.min(v), b.max(v)));
            (lo + hi) * 0.5
        })
    };
    // Left and right are the character's own sides.
    regions[..2].sort_by(|a, b| center(b)[0].total_cmp(&center(a)[0]));
    let [lx, ly] = center(&regions[0]);
    let [rx, ry] = center(&regions[1]);
    let gap = lx - rx;
    let [mx, my] = center(&regions[2]);
    let eye_y = (ly + ry) / 2.;
    if gap < 4.
        || (ly - ry).abs() > gap * 0.25
        || (mx - (lx + rx) / 2.).abs() > gap * 0.3
        || !(0.35..=1.1).contains(&((my - eye_y) / gap))
    {
        return Err("Vision needs one upright face with both eyes and lips visible".into());
    }
    let (left, [lx, ly]) = paint::landmark_eye(&mut face, [lx, ly], gap, 1.)?;
    let (right, [rx, ry]) = paint::landmark_eye(&mut face, [rx, ry], gap, -1.)?;
    layers.push(("eye_L".into(), left));
    layers.push(("eye_R".into(), right));
    let eye_y = (ly + ry) / 2.;
    let gap = lx - rx;
    layers.push(("mouth".into(), paint::landmark_mouth(&mut face, [mx, my], eye_y, gap)?));
    layers.push(("face".into(), face));
    Ok(layers)
}

#[derive(Deserialize)]
struct Part {
    name: String,
    opacity: f64,
    source: usize,
    crop: [u32; 4],
    mesh: Value,
    masks: Value,
}

#[derive(Deserialize)]
struct Bake {
    parts: Vec<Part>,
    param: Vec<Value>,
}

pub fn generate(path: &str, single: bool, cancel: &CancelToken) -> Result<Rig, String> {
    let root = std::env::var_os("SOUL2D_IKI_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.join("iki.mjs").is_file())
        .ok_or("Run tools/iki/setup.py and set SOUL2D_IKI_DIR before opening the editor")?;
    let file = Path::new(path);
    if !file.is_file() && !file.is_dir() {
        return Err("Choose an existing PNG, folder or PSD".into());
    }
    let layers = if single {
        if !root.join("landmarks").is_file() {
            return Err("One PNG needs macOS Vision and Swift. Rebuild tools/iki/setup.py or use layers.".into());
        }
        if !file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
            return Err("Select one upright PNG portrait for Vision".into());
        }
        let (_, face) = model_import::read_rgba(file)?;
        let (w, h) = face.dimensions();
        check_size(w, h, 4)?;
        let output = run(
            Command::new(root.join("landmarks")).args([w.to_string(), h.to_string()]),
            cancel,
            |input| input.write_all(&face),
        )?;
        split(face, serde_json::from_slice(&output).map_err(|e| e.to_string())?)?
    } else if file.is_dir() {
        folder(file, cancel)?
    } else if file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("psd")) {
        photoshop(path, cancel)?
    } else {
        return Err("Select a PNG folder or layered PSD for Iki".into());
    };
    let (w, h) = layers.first().ok_or("No visible layers for Iki")?.1.dimensions();
    let names: Vec<_> = layers.iter().map(|(name, _)| name).collect();
    let script = root
        .join("iki.mjs")
        .canonicalize()
        .map_err(|e| format!("Cannot resolve Iki helper: {e}"))?;
    let script = script
        .to_str()
        .filter(|s| !s.contains('*'))
        .ok_or("Unsupported Iki helper path")?;
    let mut node = Command::new("node");
    node.arg("--permission")
        .arg(format!("--allow-fs-read={script}"))
        .arg(script);
    let raw = run(&mut node, cancel, |input| {
        writeln!(
            input,
            "{}",
            json!({"width":w,"height":h,"names":names,"portrait":single})
        )?;
        for (_, image) in &layers {
            input.write_all(image)?;
        }
        Ok(())
    })?;
    assemble(layers, &raw, cancel)
}

fn assemble(layers: Layers, raw: &[u8], cancel: &CancelToken) -> Result<Rig, String> {
    let baked: Bake = serde_json::from_slice(raw).map_err(|e| format!("Invalid Iki result: {e}"))?;
    let mut images = Vec::new();
    let mut pixels = 0u64;
    for part in &baked.parts {
        check_cancel(cancel)?;
        let image = &layers.get(part.source).ok_or("Unknown Iki source")?.1;
        let (w, h) = image.dimensions();
        let [x, y, cw, ch] = part.crop;
        if cw == 0 || ch == 0 || x.saturating_add(cw) > w || y.saturating_add(ch) > h {
            return Err("Invalid Iki crop".into());
        }
        pixels += cw as u64 * ch as u64;
        if pixels > 64_000_000 {
            return Err("Iki texture budget exceeded".into());
        }
        let crop = imageops::crop_imm(image, x, y, cw, ch).to_image();
        images.push(model_import::image_from_rgba(
            part.name.clone(),
            part.name.clone(),
            crop,
        )?);
    }
    let mut imported = model_import::image_folder_model(&images)?;
    let nodes = imported.model["nodes"]["children"]
        .as_array_mut()
        .ok_or("Missing Iki parts")?;
    let mut counts = std::collections::BTreeMap::new();
    for (node, part) in nodes.iter_mut().zip(baked.parts) {
        if !(0.0..=1.0).contains(&part.opacity) {
            return Err("Invalid Iki opacity".into());
        }
        node["opacity"] = json!(part.opacity);
        node["mesh"] = part.mesh;
        let mesh = crate::deformers::parse_part_mesh(node)?;
        if node["mesh"].get("uvs").is_none()
            || mesh.vertices.iter().flatten().any(|x| !(*x as f32).is_finite())
            || mesh.origin != [0., 0.]
            || mesh.uvs.iter().flatten().any(|x| !(0.0..=1.0).contains(x))
            || mesh.indices.is_empty()
            || mesh
                .indices
                .chunks_exact(3)
                .any(|t| t[0] == t[1] || t[1] == t[2] || t[0] == t[2])
        {
            return Err("Invalid Iki textured triangles".into());
        }
        counts.insert(node["uuid"].as_u64().ok_or("Missing Iki node")?, mesh.vertices.len());
        node["masks"] = part.masks;
    }
    for node in nodes {
        for mask in node["masks"].as_array().ok_or("Invalid Iki masks")? {
            let source = mask["source"].as_u64().ok_or("Missing Iki mask source")?;
            if mask["mode"] != "Mask" || node["uuid"] == source || !counts.contains_key(&source) {
                return Err("Invalid Iki mask mode or source".into());
            }
        }
    }
    if baked.param.is_empty() {
        return Err("Missing Iki parameters".into());
    }
    for param in &baked.param {
        let keys = param["axis_points"][0].as_array().ok_or("Missing Iki keys")?.len();
        let bindings = param["bindings"]
            .as_array()
            .filter(|b| !b.is_empty())
            .ok_or("Missing Iki bindings")?;
        for binding in bindings {
            let target = binding["node"]
                .as_u64()
                .and_then(|id| counts.get(&id))
                .ok_or("Unknown Iki binding target")?;
            let values = binding["values"].as_array().ok_or("Missing Iki binding values")?;
            if values.len() != keys
                || values.iter().any(|column| {
                    column.as_array().is_none_or(|c| c.len() != 1)
                        || match binding["param_name"].as_str() {
                            Some("deform") => column[0].as_array().is_none_or(|v| v.len() != *target),
                            Some("opacity") => column[0].as_f64().is_none_or(|v| !(0.0..=1.0).contains(&v)),
                            _ => true,
                        }
                })
            {
                return Err("Invalid Iki binding channel or key grid".into());
            }
        }
    }
    imported.model["param"] = Value::Array(baked.param);
    crate::validate_model(&imported.model)?;
    crate::evaluation::evaluate_nodes(&imported.model, &Default::default())?;
    // The default pose alone does not visit all stored deformation keys.
    for forms in crate::evaluation::deform_key_forms(&imported.model)?.values() {
        if forms.iter().flatten().flatten().any(|x| !(*x as f32).is_finite()) {
            return Err("Invalid Iki vertex offset".into());
        }
    }
    Ok(Rig(imported))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_mouth_landmark_keeps_the_jaw_and_neck_on_the_face() {
        let skin = image::Rgba([252, 215, 198, 255]);
        let shadow = image::Rgba([196, 145, 130, 255]);
        let ink = image::Rgba([36, 20, 28, 255]);
        let jaw = RgbaImage::from_fn(160, 130, |x, y| match y + x.abs_diff(80) / 2 {
            0..=100 => skin,
            101..=103 => ink,
            _ => shadow,
        });
        let mut face = jaw.clone();
        for x in 66..=94 {
            face.put_pixel(x, 72, ink);
        }
        for estimate in [102., 116.] {
            let mut base = face.clone();
            let mouth = paint::landmark_mouth(&mut base, [80., estimate], 30., 80.).unwrap();
            assert!(
                (66..=94).all(|x| *mouth.get_pixel(x, 72) == ink),
                "estimate {estimate}"
            );
            assert!(mouth
                .enumerate_pixels()
                .all(|(_, y, p)| p[3] == 0 || y.abs_diff(72) <= 2));
            assert_eq!(base, jaw);
        }
        let mut base = jaw.clone();
        assert!(paint::landmark_mouth(&mut base, [80., 102.], 30., 80.).is_err());
        assert_eq!(base, jaw);
    }

    #[test]
    fn long_upper_lashes_leave_with_the_eye_but_not_the_brow_or_side_lock() {
        let skin = image::Rgba([252, 215, 198, 255]);
        let ink = image::Rgba([36, 20, 28, 255]);
        let mut face = RgbaImage::from_pixel(200, 170, skin);
        let mut lashes = Vec::new();
        for (cx, side) in [(55i32, -1), (145, 1)] {
            for x in cx - 22..=cx + 22 {
                face.put_pixel(x as u32, 40, ink);
                for y in 62..=88 {
                    if (x - cx).abs() < 9 || y <= 66 {
                        face.put_pixel(x as u32, y, ink);
                    }
                }
            }
            // Swept tips reach a third of the eye spacing above the iris.
            for step in 0..=16 {
                for dx in 0..4 {
                    let x = (cx + side * (13 + step / 2 + dx)) as u32;
                    let y = 62 - step as u32;
                    face.put_pixel(x, y, ink);
                    lashes.push((x, y));
                }
            }
            for y in 32..=108 {
                face.put_pixel((cx + side * 32) as u32, y, ink);
            }
            // A single skin pixel separates the outer lash from a lock along the cheek.
            let corner = (cx + side * 22) as u32;
            for y in 48..=66 {
                face.put_pixel(corner, y, ink);
                lashes.push((corner, y));
            }
            for y in 68..=108 {
                face.put_pixel(corner, y, ink);
            }
        }
        for x in 86..=114 {
            face.put_pixel(x, 136, ink);
        }
        let eye = |x: f64| vec![[x - 22., 62.], [x + 22., 62.], [x + 22., 88.], [x - 22., 88.]];
        let mouth = vec![[86., 136.], [114., 136.], [100., 138.]];
        let layers = split(face, [eye(55.), eye(145.), mouth]).unwrap();
        let face = &layers[3].1;
        for (x, y) in lashes {
            assert_eq!(*face.get_pixel(x, y), skin, "lash left on face at ({x},{y})");
            assert_eq!(*layers[usize::from(x < 100)].1.get_pixel(x, y), ink);
        }
        for (cx, lock, corner) in [(55, 23, 33), (145, 177, 167)] {
            assert!((cx - 22..=cx + 22).all(|x| *face.get_pixel(x, 40) == ink));
            assert!((32..=108).all(|y| *face.get_pixel(lock, y) == ink));
            assert!((68..=108).all(|y| *face.get_pixel(corner, y) == ink));
        }
    }

    #[test]
    fn closed_eye_background_has_no_sclera_or_lashes_and_keeps_brows_and_nose() {
        let skin = image::Rgba([218, 166, 133, 255]);
        let ink = image::Rgba([30, 20, 16, 255]);
        let mut face = RgbaImage::from_pixel(144, 128, skin);
        for cx in [42i32, 102] {
            for y in -10i32..=9 {
                for x in -18i32..=18 {
                    if x * x + 4 * y * y <= 400 {
                        let p = if y <= -6 || x.abs() < 6 {
                            ink
                        } else {
                            image::Rgba([255, 243, 201, 255])
                        };
                        face.put_pixel((cx + x) as u32, (56 + y) as u32, p);
                    }
                }
            }
            for x in cx - 16..=cx + 16 {
                face.put_pixel(x as u32, 36, ink);
            }
            let side = if cx < 72 { 18 } else { 126 };
            for y in 30..83 {
                face.put_pixel(side, y, ink);
            }
        }
        face.put_pixel(72, 61, ink);
        for x in 60..84 {
            face.put_pixel(x, 97, ink);
            face.put_pixel(x, 119, ink);
        }
        let eye = |x: f64| {
            vec![
                [x - 10., 50.],
                [x - 6., 47.],
                [x + 6., 47.],
                [x + 10., 50.],
                [x + 6., 53.],
                [x - 6., 53.],
            ]
        };
        let layers = split(face, [eye(42.), eye(102.), vec![[50., 95.], [94., 95.], [72., 100.]]]).unwrap();
        // Render the exposed background in isolation, as when the eye moves away.
        let image = model_import::image_from_rgba("face".into(), "face".into(), layers[3].1.clone()).unwrap();
        let model = model_import::image_folder_model(&[image]).unwrap();
        let mut session = crate::Session::new();
        session.import_iki(Rig(model)).unwrap();
        let png = crate::render::render_png(
            &session.document.model,
            session.document.textures(),
            144,
            128,
            [-72., -64., 72., 64.],
        )
        .unwrap();
        let base = image::load_from_memory(&png).unwrap().to_rgba8();
        for cx in [42, 102] {
            for (x, y, p) in imageops::crop_imm(&base, cx - 19, 44, 39, 24)
                .to_image()
                .enumerate_pixels()
            {
                assert!(
                    p.0.iter().zip(skin.0).all(|(a, b)| a.abs_diff(b) < 8),
                    "eye {cx} ({x},{y}) {p:?}"
                );
            }
            assert_eq!(*base.get_pixel(cx, 36), ink);
        }
        assert_eq!(*base.get_pixel(72, 61), ink);
        assert_eq!(*base.get_pixel(72, 119), ink);
        assert_eq!(*layers[2].1.get_pixel(72, 97), ink);
        assert!(layers[2].1.enumerate_pixels().all(|(_, y, p)| y < 110 || p[3] == 0));
        for x in [18, 126] {
            assert!((30..83).all(|y| *base.get_pixel(x, y) == ink));
        }
    }

    #[test]
    fn neutral_opacity_survives_inx_and_bad_meshes_are_rejected_before_import() {
        let bake = |raw: &Value| {
            assemble(
                vec![("blush_L".into(), RgbaImage::from_pixel(4, 4, image::Rgba([255; 4])))],
                raw.to_string().as_bytes(),
                &CancelToken::default(),
            )
        };
        let mesh = json!({"verts":[-2,2,2,2,2,-2], "uvs":[0,0,1,0,1,1], "indices":[0,1,2], "origin":[0,0]});
        let raw = json!({"parts":[{"name":"blush_L","opacity":0.4,"source":0,"crop":[0,0,4,4],
            "mesh":mesh,"masks":[]}],"param":[{"uuid":100,"axis_points":[[0,1],[0]],"bindings":[
                {"node":2,"param_name":"opacity","values":[[1],[1]],"isSet":[[true],[true]]}]}]});
        let mut session = crate::Session::new();
        session.import_iki(bake(&raw).unwrap()).unwrap();
        let before = session.snapshot();
        assert_eq!(before["model"]["nodes"]["children"][0]["opacity"], 0.4);
        assert_eq!(before["modified"], true);
        for (field, bad) in [
            ("/parts/0/mesh", Value::Null),
            ("/parts/0/mesh/indices", json!([0, 1, 3])),
            ("/parts/0/mesh/indices", json!([])),
            ("/parts/0/mesh/indices", json!([0, 0, 1])),
            ("/parts/0/mesh/verts", json!([1, null])),
            ("/parts/0/mesh/verts", json!([1e300, 2, 2, 2, 2, -2])),
            ("/parts/0/mesh/uvs", json!([0, 1])),
            ("/parts/0/masks", json!([{"source":2,"mode":"Mask"}])),
            ("/param/0/bindings/0/node", json!(999)),
            ("/param/0/bindings/0/param_name", json!("unsupported")),
            ("/param/0/bindings/0/values", json!([[1]])),
        ] {
            let mut broken = raw.clone();
            *broken.pointer_mut(field).unwrap() = bad;
            assert!(bake(&broken).is_err(), "{field}");
        }
        let rejected = session.handle_request(&json!({"op":"import.inp","iki":"bad","path":"bad"}));
        assert_eq!(rejected["succeeded"], false);
        assert_eq!(session.snapshot(), before);
    }

    #[cfg(unix)]
    #[test]
    fn helper_failure_keeps_cause_and_in_flight_cancellation_stops_the_child() {
        let cancel = CancelToken::default();
        let error = run(
            Command::new("sh").args(["-c", "echo 'permission denied' >&2; echo version >&2; exit 7"]),
            &cancel,
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(error.contains("7") && error.contains("permission denied"), "{error}");
        let started = Instant::now();
        let error = run(Command::new("sleep").arg("10"), &cancel, |_| {
            cancel.cancel();
            Ok(())
        })
        .unwrap_err();
        assert!(
            error.contains("cancelled") && started.elapsed() < Duration::from_secs(5),
            "{error}"
        );
    }

    #[test]
    fn landmark_masks_keep_character_sides_and_reject_off_canvas_points() {
        let eye = |x| vec![[x, 3.], [x + 4., 3.], [x + 4., 6.], [x, 6.]];
        let mut face = RgbaImage::from_pixel(24, 24, image::Rgba([120, 70, 90, 255]));
        for x in [5, 18] {
            face.put_pixel(x, 4, image::Rgba([10, 4, 7, 255]));
        }
        face.put_pixel(12, 16, image::Rgba([20, 4, 7, 255]));
        let lips = vec![[8., 15.], [16., 15.], [12., 18.]];
        assert!(split(face.clone(), [eye(-1.), eye(16.), lips.clone()]).is_err());
        let layers = split(face, [eye(3.), eye(16.), lips]).unwrap();
        assert_eq!(layers[0].0, "eye_L");
        assert_eq!(layers[0].1.get_pixel(18, 4)[3], 255);
        assert_eq!(layers[0].1.get_pixel(5, 4)[3], 0);
        assert_eq!(layers[1].1.get_pixel(5, 4)[3], 255);
        assert_eq!(layers[2].1.get_pixel(12, 16)[3], 255);
    }
}
