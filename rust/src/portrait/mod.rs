//! Use portable libm functions for curves, texture edges and deformations. Studio
//! identifies a copied portrait by all its INX bytes, including the last digit of each key.

mod gloves;
pub mod iki;
mod paint;
mod psd;
mod rig;

use crate::{model_import, Session};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

type Point = [f64; 2];
type Curve = [Point; 3];
const MAX_GUIDE_BYTES: u64 = 1024 * 1024;

struct GuideFormat;

impl serde_json::ser::Formatter for GuideFormat {
    fn write_f64<W: ?Sized + Write>(&mut self, out: &mut W, value: f64) -> std::io::Result<()> {
        if value.fract() == 0.0 {
            self.write_i64(out, value as i64)
        } else {
            serde_json::ser::CompactFormatter.write_f64(out, value)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Guide {
    version: u8,
    size: [u32; 2],
    eyes: [Eye; 2],
    mouth: Curve,
    chin: Point,
    #[serde(default)]
    overlays: Vec<Overlay>,
    #[serde(default = "default_angles")]
    angles: [f64; 3],
    #[serde(default)]
    paints: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gloves: Option<gloves::Gloves>,
}

fn default_angles() -> [f64; 3] {
    [1.0; 3]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Eye {
    rim: [Point; 4],
    iris: [f64; 4],
    brow: Option<Curve>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Overlay {
    name: String,
    motion: Motion,
    #[serde(default)]
    outline: Vec<Point>,
    #[serde(default)]
    holes: Vec<Vec<Point>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mask_path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Motion {
    Fixed,
    Front,
    Left,
    Right,
    Cloth,
}

#[derive(Clone)]
struct Layer {
    name: String,
    left: u32,
    top: u32,
    image: RgbaImage,
    visible: bool,
}

fn clip_base(layers: &[Layer], index: usize) -> Result<Option<usize>, String> {
    let Some(side) = layers[index].name.strip_prefix("Iris.") else {
        return Ok(None);
    };
    let base = index.checked_sub(1).filter(|i| layers[*i].name.strip_prefix("Sclera.") == Some(side));
    base.map(Some).ok_or_else(|| format!("Iris.{side} must follow Sclera.{side}"))
}

impl Guide {
    fn encode(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        self.serialize(&mut serde_json::Serializer::with_formatter(&mut bytes, GuideFormat))
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_GUIDE_BYTES {
            return Err("Reduce the portrait guide to 1 MiB before saving".into());
        }
        Ok(bytes)
    }

    fn spacing(&self) -> f64 {
        self.eyes[1].iris[0] - self.eyes[0].iris[0]
    }

    fn check(&self, [w, h]: [u32; 2]) -> Result<(), String> {
        if self.version != 1 {
            return Err("version must be 1".into());
        }
        if self.size != [w, h] {
            return Err(format!("size must be [{w}, {h}], the size of the picture"));
        }
        if w.min(h) < 256 || !(512..=4096).contains(&w.max(h)) {
            return Err("Use a portrait with sides of 256–4096 px and a long side of at least 512 px".into());
        }
        let inside = |&[x, y]: &Point| (0.0..=w as f64).contains(&x) && (0.0..=h as f64).contains(&y);
        let curve = |name: &str, points: Curve| {
            if !points.iter().all(inside) {
                return Err(format!("{name}: every point must be inside the picture"));
            }
            if points[1][0] - points[0][0] < 2.0 || points[2][0] - points[1][0] < 2.0 {
                return Err(format!("{name}: x must grow by at least 2 px from point to point"));
            }
            Ok(())
        };
        curve("mouth (left corner, middle, right corner)", self.mouth)?;
        if self.mouth[2][0] - self.mouth[0][0] < 10.0 {
            return Err("mouth: the corners must be at least 10 px apart".into());
        }
        if !inside(&self.chin) || self.chin[1] <= self.mouth[1][1] {
            return Err("chin must be inside the picture and below the middle of the mouth".into());
        }
        let apart = (w as f64 * 0.045).max(24.0);
        if self.spacing() < apart {
            return Err(format!(
                "eyes: the eye on the left of the picture comes first, and the iris centres must be at least {apart} px \
                 apart in x"
            ));
        }
        for (index, eye) in self.eyes.iter().enumerate() {
            let [l, t, r, b] = eye.rim;
            let [x, y, rx, ry] = eye.iris;
            curve(&format!("eyes[{index}].rim (its left, top and right points)"), [l, t, r])?;
            curve(&format!("eyes[{index}].rim (its left, bottom and right points)"), [l, b, r])?;
            if r[0] - l[0] < 10.0 || b[1] - t[1] < 4.0 {
                return Err(format!("eyes[{index}].rim: the eye must be at least 10 px wide and 4 px high"));
            }
            if !(l[0]..=r[0]).contains(&x) || !(t[1]..=b[1]).contains(&y) {
                return Err(format!("eyes[{index}].iris: the centre must be between the points of rim"));
            }
            let limits = [r[0] - l[0], 2.0 * (b[1] - t[1])];
            if !(1.0..=limits[0]).contains(&rx) || !(1.0..=limits[1]).contains(&ry) {
                return Err(format!(
                    "eyes[{index}].iris is [centre x, centre y, radius x, radius y]: the radii must be 1 to {} and 1 to {}",
                    limits[0], limits[1]
                ));
            }
            if b[1] >= self.mouth[1][1] {
                return Err(format!("eyes[{index}].rim: the bottom must be above the middle of the mouth"));
            }
            if let Some(brow) = eye.brow {
                curve(&format!("eyes[{index}].brow (left, middle, right)"), brow)?;
            }
        }
        if !self.angles.iter().all(|v| (0.0..=1.5).contains(v)) {
            return Err("angles are three multipliers of 0 to 1.5".into());
        }
        if self.overlays.len() > 24 || self.paints.len() > 64 {
            return Err("A portrait supports up to 24 overlays and 64 repainted layers".into());
        }
        let mut names = BTreeSet::new();
        for (index, overlay) in self.overlays.iter().enumerate() {
            if !overlay.name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                || overlay.name.len() > 48
                || !overlay
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || !names.insert(overlay.name.to_ascii_lowercase())
            {
                return Err(format!(
                    "overlays[{index}].name must be its own: up to 48 ASCII letters, digits or . _ -, the first a letter"
                ));
            }
            if overlay.mask_path.is_some() && overlay.outline.is_empty() && overlay.holes.is_empty() {
                continue;
            }
            if overlay.holes.len() > 16
                || std::iter::once(&overlay.outline)
                    .chain(&overlay.holes)
                    .any(|p| !(3..=512).contains(&p.len()) || !p.iter().all(inside))
            {
                return Err(format!(
                    "overlays[{index}] needs a maskPath, or an outline and at most 16 holes of 3 to 512 points each, all \
                     inside the picture"
                ));
            }
        }
        Ok(())
    }
}

type Edits = BTreeMap<String, Vec<u8>>;

fn load_edits(folder: &Path, guide: &mut Guide) -> Result<Edits, String> {
    let mut aliases = BTreeMap::<PathBuf, String>::new();
    let mut assets = Edits::new();
    let mut remaining = 128 * 1024 * 1024_u64;
    let masks = guide.overlays.iter_mut().filter_map(|o| o.mask_path.as_mut());
    for name in masks.chain(guide.paints.values_mut()) {
        let path = Path::new(name);
        if path.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err("Use a local PNG path relative to the guide for masks and painted layers".into());
        }
        let path = folder
            .join(path)
            .canonicalize()
            .map_err(|e| format!("Cannot find {name}. {e}"))?;
        if !path.starts_with(folder) || model_import::image_extension(&path).as_deref() != Some("png") {
            return Err("Masks and painted layers must be PNG files in the guide directory".into());
        }
        if let Some(alias) = aliases.get(&path) {
            *name = alias.clone();
            continue;
        }
        let bytes = crate::read_bounded_file(
            path.to_str().ok_or("Use UTF-8 paths")?,
            remaining,
            "portrait correction",
        )?;
        remaining -= bytes.len() as u64;
        *name = format!("edits/{:02}.png", assets.len() + 1);
        aliases.insert(path, name.clone());
        assets.insert(name.clone(), bytes);
    }
    Ok(assets)
}

fn local_image(edits: &Edits, name: &str, size: [u32; 2]) -> Result<RgbaImage, String> {
    let image = model_import::decode_complete_png(name, edits.get(name).ok_or("Missing correction PNG")?)?;
    if image.dimensions() != (size[0], size[1]) {
        return Err(format!("{name} must be the same size as the portrait"));
    }
    Ok(image)
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("Cannot write {}. {e}", path.display()))
}

fn output_path(folder: &Path, name: &str) -> Result<String, String> {
    folder
        .join(name)
        .into_os_string()
        .into_string()
        .map_err(|_| "Use a UTF-8 output path".into())
}

fn preview(session: &mut Session, size: [u32; 2], path: String, values: Value) -> Result<(), String> {
    let [w, h] = size.map(|n| n as f64);
    let scale = 1.0_f64.min(1536.0 / w.max(h));
    session.op_render(&json!({
        "width": (w*scale).round() as u32, "height": (h*scale).round() as u32,
        "bounds": [-w/2.0,-h/2.0,w/2.0,h/2.0], "path":path, "values":values
    }))?;
    Ok(())
}

fn write_plates(folder: &Path, [width, height]: [u32; 2], plates: &[&Layer]) -> Result<(), String> {
    use image::ImageEncoder;
    if plates.is_empty() {
        return Ok(());
    }
    let folder = folder.join("plates");
    fs::create_dir(&folder).map_err(|e| format!("Cannot create plates directory. {e}"))?;
    for layer in plates {
        let mut canvas = RgbaImage::new(width, height);
        image::imageops::replace(&mut canvas, &layer.image, layer.left.into(), layer.top.into());
        let path = folder.join(format!("{}.png", layer.name));
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| format!("Cannot write {}. {e}", path.display()))?;
        image::codecs::png::PngEncoder::new(file)
            .write_image(canvas.as_raw(), width, height, image::ExtendedColorType::Rgba8)
            .map_err(|e| format!("Cannot encode {}. {e}", layer.name))?;
    }
    Ok(())
}

fn publish(
    folder: &Path,
    guide: &Guide,
    edits: Edits,
    layers: &[Layer],
    plates: &[&Layer],
    project: &model_import::Merged,
) -> Result<Value, String> {
    let mut session = Session::new();
    session.commit_merged(project)?;
    let mut part_table = String::from("order,layer,node,left,top,width,height,visible\n");
    for (index, (layer, id)) in layers.iter().zip(&project.created).enumerate() {
        part_table.push_str(&format!(
            "{index},{},{id},{},{},{},{},{}\n",
            layer.name,
            layer.left,
            layer.top,
            layer.image.width(),
            layer.image.height(),
            layer.visible
        ));
    }
    let mut controls = String::from("parameter,uuid,min,default,max,layer,property\n");
    let params = project.model["param"].as_array().ok_or("No portrait controls")?;
    let names: Vec<&Value> = params.iter().map(|param| &param["name"]).collect();
    let animations = session.handle_request(&json!({"op":"animations.list"}))["result"]["items"].take();
    for param in params {
        for bind in param["bindings"].as_array().ok_or("Missing bindings")? {
            let layer = project
                .created
                .iter()
                .position(|id| bind["node"] == *id)
                .map(|i| layers[i].name.as_str())
                .unwrap_or("Root");
            controls.push_str(&format!(
                "{},{},{},{},{},{},{}\n",
                param["name"].as_str().ok_or("Missing parameter name")?,
                param["uuid"],
                param["min"][0],
                param["defaults"][0],
                param["max"][0],
                layer,
                bind["param_name"].as_str().ok_or("Missing property name")?
            ));
        }
    }
    let data = guide.encode()?;
    let psd = psd::encode(guide.size, layers)?;
    fs::create_dir(folder).map_err(|e| format!("Choose a new portrait directory. {e}"))?;
    write(&folder.join("layers.psd"), &psd)?;
    drop(psd);
    write(&folder.join("parts.csv"), part_table.as_bytes())?;
    write(&folder.join("controls.csv"), controls.as_bytes())?;
    if !edits.is_empty() {
        fs::create_dir(folder.join("edits")).map_err(|e| format!("Cannot create edits directory. {e}"))?;
        for (name, bytes) in edits {
            write(&folder.join(name), &bytes)?;
        }
    }
    write(&folder.join("guide.json"), &data)?;
    write_plates(folder, guide.size, plates)?;
    let inx = output_path(folder, "portrait.inx")?;
    session.op_save(&json!({"path":inx}))?;
    drop(session);
    let mut reopened = Session::new();
    reopened.op_open(&json!({"path":inx}))?;
    for (name, pose) in [
        ("neutral.png", vec![]),
        (
            "wink.png",
            vec![("ParamEyeLOpen", 0.0), ("ParamMouthForm", 0.85), ("ParamCheek", 0.85)],
        ),
        (
            "talk.png",
            vec![
                ("ParamAngleX", 22.0),
                ("ParamEyeBallX", -0.7),
                ("ParamMouthOpenY", 0.86),
                ("ParamAngleY", -10.0),
                ("ParamAngleZ", -11.0),
                ("Hair1", 0.45),
            ],
        ),
    ] {
        let mut values = json!({});
        for (key, value) in pose {
            if let Some(p) = params.iter().find(|p| p["name"] == key) {
                values[p["uuid"].to_string()] = json!([value, 0]);
            }
        }
        preview(&mut reopened, guide.size, output_path(folder, name)?, values)?;
    }
    Ok(
        json!({"path":inx, "psd":output_path(folder,"layers.psd")?, "layers":layers.len(),
              "layerNames":layers.iter().map(|layer| &layer.name).collect::<Vec<_>>(), "parameters":params.len(),
              "parameterNames":names, "animations":animations, "size":guide.size}),
    )
}

pub fn generate(source: &Path, guide: &Path, output: &Path) -> Result<Value, String> {
    generate_with_plates(source, guide, output, &[])
}

pub fn generate_with_plates(source: &Path, guide: &Path, output: &Path, names: &[String]) -> Result<Value, String> {
    if output.exists() || model_import::image_extension(source).as_deref() != Some("png") {
        return Err("Choose a PNG source and a new output directory".into());
    }
    let guide_path = guide
        .canonicalize()
        .map_err(|e| format!("Cannot open the portrait guide. {e}"))?;
    let folder = guide_path.parent().ok_or("Guide needs a parent directory")?;
    let bytes = crate::read_bounded_file(
        guide_path.to_str().ok_or("Use a UTF-8 guide path")?,
        MAX_GUIDE_BYTES,
        "portrait guide",
    )?;
    let (_, source) = model_import::read_rgba(source)?;
    let invalid = |e: String| format!("Invalid portrait guide. {}. Its format is in {}", e.trim_end_matches('.'), crate::mcp_guides::PORTRAIT_GUIDE_URI);
    let mut guide: Guide = serde_json::from_slice(&bytes).map_err(|e| invalid(e.to_string()))?;
    guide.check([source.width(), source.height()]).map_err(invalid)?;
    if names.len() > 8 || names.iter().collect::<BTreeSet<_>>().len() != names.len() {
        return Err("Request up to eight distinct portrait layers for painting".into());
    }
    let edits = load_edits(folder, &mut guide).map_err(invalid)?;
    let layers = paint::separate(&source, &guide, &edits).map_err(invalid)?;
    drop(source);
    let plates = names
        .iter()
        .map(|name| {
            layers
                .iter()
                .find(|p| p.name == *name)
                .ok_or_else(|| {
                    let known = crate::mcp::known_names(name, layers.iter().map(|p| p.name.as_str()));
                    format!("Unknown layer {} in plateLayers; this portrait has {known}", crate::mcp::echoed([name.as_str()]))
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let project = rig::build(&guide, &layers)?;
    publish(output, &guide, edits, &layers, &plates, &project)
}

pub(crate) fn request(request: &Value) -> Result<Value, String> {
    let path = |key| crate::required_string(request, key).map(PathBuf::from);
    let names: Vec<String> = request
        .get("plateLayers")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|_| "plateLayers must list layer names")?
        .unwrap_or_default();
    generate_with_plates(&path("path")?, &path("guidePath")?, &path("output")?, &names)
}

#[test]
fn dense_guides_keep_fractional_points_and_fit_the_reader_limit() {
    let eye = json!({"rim":[[90,174],[117,161],[145,178],[117,190]],"iris":[117,176,17,17]});
    let mut guide: Guide = serde_json::from_value(json!({
        "version":1,"size":[352,512],"eyes":[eye,eye],
        "mouth":[[148,256],[176,256],[202,256]],"chin":[175.375,304]
    }))
    .unwrap();
    for i in 0..11 {
        guide.overlays.push(Overlay {
            name: format!("Panel{i}"),
            motion: Motion::Cloth,
            outline: vec![[100., 330.], [225., 330.], [225., 440.], [100., 440.]],
            holes: vec![vec![[125., 350.]; 512]; 15],
            mask_path: None,
        });
    }
    assert!(serde_json::to_vec(&guide).unwrap().len() as u64 > MAX_GUIDE_BYTES);
    let bytes = guide.encode().unwrap();
    let reopened: Guide = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reopened.chin, guide.chin);
    assert_eq!(reopened.encode().unwrap(), bytes);
    for overlay in &mut guide.overlays {
        overlay.holes = vec![vec![[125.125, 350.25]; 512]; 15];
    }
    assert!(guide.encode().unwrap_err().contains("1 MiB"));
}
