//! `soul2d-core convert|render|export|validate` and the JSON Lines host, through the program itself.

mod common;

use base64::Engine;
use serde_json::{json, Value};
use soul2d_core::caff::CaffDocument;
use soul2d_core::model_import::{inx_bytes, Texture};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const CMO3: &[u8] = include_bytes!("fixtures/physics3-editor.cmo3");
const CAN3_XML: &str = include_str!("fixtures/can3-key-editor.xml");
const BODY: [u8; 4] = [200, 100, 80, 255];

fn temp_dir() -> PathBuf {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!("soul2d-one-shot-{}-{}", std::process::id(), SEQUENCE.fetch_add(1, Ordering::Relaxed)));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    common::scratch(path)
}

// ------------------------------------------------------------------------------------------- the program

fn core(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_soul2d-core"));
    command.current_dir(dir).env("INOCHI_CONFIG_PATH", dir.join("config"));
    command
}

fn status(output: &Output) -> (Option<i32>, String) {
    (output.status.code(), String::from_utf8_lossy(&output.stderr).into_owned())
}

fn ok(dir: &Path, args: &[&str]) -> Value {
    let output = core(dir).args(args).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{args:?}: {}", status(&output).1);
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Runs a job that must fail with `code`, print nothing on stdout and leave the folder as it was.
fn fails(dir: &Path, code: i32, args: &[&str]) -> String {
    let before = files(dir);
    let output = core(dir).args(args).output().unwrap();
    let (exit, message) = status(&output);
    assert_eq!(exit, Some(code), "{args:?}: {message}");
    assert!(output.stdout.is_empty(), "{args:?}");
    assert_eq!(files(dir), before, "{args:?}");
    message
}

/// Every path below `dir` with its bytes.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
            found.push((path, Vec::new()));
        } else {
            found.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    found.sort();
    found
}

// ---------------------------------------------------------------------------------------------- fixtures

fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba(color)).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A 4x4 quad at (2,2) that parameter `Slide` moves right by as much as its X, `Slide` in a clip `Idle` of 4 frames
/// at 4 fps from 0 to 3, a second clip `Rest`, and with `camera` a view of (0,0)..(8,4) in 16x8 pixels.
fn model(camera: bool) -> Value {
    let transform = |x: f64, y: f64, scale: f64| json!({"trans": [x, y, 0.0], "rot": [0.0, 0.0, 0.0], "scale": [scale, scale]});
    let mut children = vec![json!({"uuid": 5, "name": "Quad", "type": "Part", "enabled": true, "zsort": 0.0, "children": [],
        "transform": transform(0.0, 0.0, 1.0), "textures": [0], "blend_mode": "Normal", "opacity": 1,
        "tint": [1, 1, 1], "screenTint": [0, 0, 0], "emissionStrength": 1,
        "mesh": {"verts": [2, 0, 6, 0, 6, 4, 2, 4], "uvs": [0, 0, 1, 0, 1, 1, 0, 1], "indices": [0, 1, 2, 0, 2, 3], "origin": [0, 0]}})];
    if camera {
        children.push(json!({"uuid": 6, "name": "Shot", "type": "Camera", "enabled": true, "zsort": 0.0, "children": [],
            "transform": transform(4.0, 2.0, 0.5), "viewport": [16, 8]}));
    }
    let clip = |lanes: Value| json!({"length": 4, "timestep": 0.25, "additive": false, "animationWeight": 1.0,
        "leadIn": -1, "leadOut": -1, "lanes": lanes});
    json!({
        "meta": {"name": "fixture", "version": "1.0-alpha"},
        "nodes": {"uuid": 1, "name": "Root", "type": "Node", "enabled": true, "zsort": 0.0,
            "transform": transform(0.0, 0.0, 1.0), "children": children},
        "param": [{"uuid": 17, "name": "Slide", "is_vec2": true, "min": [0, -1], "max": [6, 1], "defaults": [0, 0],
            "axis_points": [[0, 1], [0, 1]], "merge_mode": "Additive",
            "bindings": [{"node": 5, "param_name": "transform.t.x", "interpolate_mode": "Linear",
                "values": [[0, 0], [6, 6]], "isSet": [[true, true], [true, true]]}]}],
        "animations": {
            "Idle": clip(json!([{"uuid": 17, "target": 0, "interpolation": "Linear", "merge_mode": "Forced",
                "keyframes": [{"frame": 0, "value": 0, "tension": 0.5}, {"frame": 3, "value": 3, "tension": 0.5}]}])),
            "Rest": clip(json!([])),
        },
    })
}

fn inx(camera: bool) -> Vec<u8> {
    inx_bytes(&model(camera), &[Texture { tag: 0, data: png(4, 4, BODY) }]).unwrap()
}

/// One opaque layer `Body` over the whole 8x8 canvas.
fn psd() -> Vec<u8> {
    let be16 = |value: u16| value.to_be_bytes().to_vec();
    let be32 = |value: u32| value.to_be_bytes().to_vec();
    let mut info = [be16(1), be32(0), be32(0), be32(8), be32(8), be16(4)].concat();
    for channel in [0u16, 1, 2, 0xffff] {
        info.extend([be16(channel), be32(2 + 64)].concat());
    }
    info.extend(b"8BIMnorm\xff\0\0\0");
    info.extend([be32(16), be32(0), be32(0), b"\x04Body\0\0\0".to_vec()].concat());
    for channel in BODY {
        info.extend([be16(0), vec![channel; 64]].concat());
    }
    let layers = [be32(info.len() as u32), info].concat();
    [b"8BPS".to_vec(), be16(1), vec![0; 6], be16(4), be32(8), be32(8), be16(8), be16(3), be32(0), be32(0),
        be32(layers.len() as u32), layers, vec![0; 2]].concat()
}

/// One opaque 8x8 paint layer `Body`, in one raw tile, in an uncompressed ZIP. `more` is the XML of other layers.
fn kra(more: &str) -> Vec<u8> {
    let maindoc = r#"<DOC><IMAGE name="doc" width="8" height="8" colorspacename="RGBA"><layers><layer name="Body"
        nodetype="paintlayer" uuid="{b}" filename="layer1" colorspacename="RGBA" visible="1" opacity="255" compositeop="normal" x="0"
        y="0"/>MORE</layers></IMAGE></DOC>"#.replace("MORE", more);
    let [r, g, b, a] = BODY.map(|channel| vec![channel; 64]);
    let tile = [b"VERSION 2\nTILEWIDTH 8\nTILEHEIGHT 8\nPIXELSIZE 4\nDATA 1\n0,0,LZF,257\n\0".to_vec(), b, g, r, a].concat();
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    let members: [(&str, &[u8]); 3] =
        [("mimetype", b"application/x-krita"), ("maindoc.xml", maindoc.as_bytes()), ("doc/layers/layer1", &tile)];
    for (name, data) in members {
        let size = (data.len() as u32).to_le_bytes();
        let common = [&[0; 8][..], &crc32fast::hash(data).to_le_bytes(), &size, &size, &(name.len() as u16).to_le_bytes(), &[0; 2]].concat();
        directory.extend([b"PK\x01\x02\x14\0\x14\0".as_slice(), &common, &[0; 10], &(out.len() as u32).to_le_bytes(), name.as_bytes()].concat());
        out.extend([b"PK\x03\x04\x14\0".as_slice(), &common, name.as_bytes(), data].concat());
    }
    let (at, count) = ((out.len() as u32).to_le_bytes(), (members.len() as u16).to_le_bytes());
    let end = [b"PK\x05\x06\0\0\0\0".as_slice(), &count, &count, &(directory.len() as u32).to_le_bytes(), &at, &[0; 2]].concat();
    [out, directory, end].concat()
}

/// A `.moc3` of one Part and one triangle with the texture 0 that `ParamA` slides along x, by slot number as
/// `src/moc3.rs` names them.
fn moc3() -> Vec<u8> {
    let ints = |values: &[i32]| values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<u8>>();
    let floats = |values: &[f32]| values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<u8>>();
    let id = |name: &str| { let mut bytes = name.as_bytes().to_vec(); bytes.resize(64, 0); bytes };
    let mut counts = [0; 24];
    for (slot, count) in [(0, 1), (4, 1), (5, 1), (6, 1), (9, 3), (10, 18), (11, 1), (12, 2), (13, 1), (14, 3), (15, 6), (16, 3)] {
        counts[slot] = count;
    }
    let positions: Vec<f32> = [0.0, 0.1, 0.2].into_iter().flat_map(|x| [x - 0.5, -0.5, x + 0.5, -0.5, x, 0.5]).collect();
    let mut sections = vec![(0, ints(&counts)), (1, floats(&[100.0, 50.0, 50.0, 100.0, 100.0])), (3, id("PartA")), (6, ints(&[1])),
        (9, ints(&[-1])), (58, floats(&[500.0])), (33, id("MeshA")), (34, ints(&[1])), (36, ints(&[3])), (40, ints(&[-1])), (42, vec![4]),
        (43, ints(&[3])), (46, ints(&[3])), (68, floats(&[1.0; 3])), (69, floats(&[500.0; 3])), (70, ints(&[0, 6, 12])), (71, floats(&positions)),
        (50, id("ParamA")), (51, floats(&[1.0])), (52, floats(&[-1.0])), (53, floats(&[0.0])), (57, ints(&[1])), (73, ints(&[0, 0])),
        (74, ints(&[0, 1])), (76, ints(&[3])), (77, floats(&[-1.0, 0.0, 1.0])), (78, floats(&[0.0, 0.0, 1.0, 0.0, 0.5, 1.0])), (79, vec![0, 0, 1, 0, 2, 0])];
    // First indexes and flags that are all zero.
    sections.extend([4, 5, 35, 39, 41, 44, 45, 47, 48, 54, 56, 72, 75].map(|slot| (slot, ints(&[0]))));
    let mut bytes = [b"MOC3\x03".to_vec(), vec![0; 0x40 - 5 + 4 * 480]].concat();
    for (slot, data) in sections {
        bytes.resize(bytes.len().next_multiple_of(64), 0);
        let offset = (bytes.len() as u32).to_le_bytes();
        bytes[0x40 + 4 * slot..][..4].copy_from_slice(&offset);
        bytes.extend(data);
    }
    bytes.resize(bytes.len().next_multiple_of(64), 0);
    bytes
}

fn with_xml(xml: &str) -> Vec<u8> {
    CaffDocument::parse(CMO3).unwrap().replace_main_xml(xml.as_bytes()).unwrap()
}

/// The repository's CMO3 with its triangle, which is a line, opened and keyed on `ParamTest`.
fn keyed_cmo3() -> Vec<u8> {
    let mut xml = String::from_utf8(CaffDocument::parse(CMO3).unwrap().main_xml()).unwrap();
    let cell = |form: &str, index: usize| format!("<KeyformOnGrid><KeyformGridAccessKey xs.n='accessKey'><array_list \
        xs.n='_keyOnParameterList' count='1'><KeyOnParameter><KeyformBindingSource xs.n='binding' xs.ref='binding'/><i xs.n='keyIndex'>{index}</i>\
        </KeyOnParameter></array_list></KeyformGridAccessKey><CFormGuid xs.n='keyformGuid' uuid='{form}'/></KeyformOnGrid>");
    let form = xml[xml.find("<CArtMeshForm>").unwrap()..xml.find("</CArtMeshForm>").unwrap()].to_owned() + "</CArtMeshForm>";
    assert!(form.contains(">1 2 3 4 5 6<"));
    let lower = form.replace("1 2 3 4 5 6", "0 0 40 0 0 30");
    let upper = form.replace("form-guid", "upper-form-guid").replace("1 2 3 4 5 6", "0 0 40 0 40 30");
    let grid = xml.find("<array_list xs.n='keyformBindings'").unwrap()..xml.find("</KeyformGridSource>").unwrap();
    xml = xml.replace(&form, &format!("{lower}{upper}")).replacen("<carray_list xs.n='keyforms' count='1'><CArtMeshForm>",
        "<carray_list xs.n='keyforms' count='2'><CArtMeshForm>", 1);
    xml.replace_range(grid, &format!("<array_list xs.n='keyformBindings' count='1'><KeyformBindingSource xs.id='binding'>\
        <CParameterGuid xs.n='parameterGuid' uuid='parameter-guid'/><array_list xs.n='keys' count='2'><f>-1</f><f>1</f></array_list>\
        <InterpolationType xs.n='interpolationType' v='LINEAR'/><ExtendedInterpolationType xs.n='extendedInterpolationType' v='LINEAR'/>\
        <i xs.n='insertPointCount'>0</i><f xs.n='extendedInterpolationScale'>1</f></KeyformBindingSource></array_list>\
        <array_list xs.n='keyformsOnGrid' count='2'>{}{}</array_list>", cell("form-guid", 0), cell("upper-form-guid", 1)));
    with_xml(&xml)
}

/// A folder with one file of every type IN can be. The CAN3 names `fixture.cmo3`, which moves with `ParamTest`.
fn every_input() -> (PathBuf, [&'static str; 9]) {
    let dir = temp_dir();
    fs::create_dir(dir.join("layers")).unwrap();
    for (name, bytes) in [("puppet.inx", inx(false)), ("drawing.psd", psd()), ("drawing.kra", kra("")), ("layers/one.png", png(8, 8, BODY)),
        ("eye.iki", include_bytes!("fixtures/eye.iki").to_vec()),
        ("runtime.model3.json", json!({"Version": 3, "FileReferences": {"Moc": "runtime.moc3", "Textures": ["layers/one.png"]}}).to_string().into()),
        ("runtime.moc3", moc3()), ("fixture.cmo3", keyed_cmo3()), ("motion.can3", with_xml(CAN3_XML))] {
        fs::write(dir.join(name), bytes).unwrap();
    }
    ok(&dir, &["convert", "puppet.inx", "puppet.inp"]);
    (dir, ["puppet.inx", "puppet.inp", "drawing.psd", "drawing.kra", "eye.iki", "layers", "runtime.model3.json", "fixture.cmo3", "motion.can3"])
}

// ----------------------------------------------------------------------------------------------- pictures

fn picture(dir: &Path, input: &str, more: &[&str]) -> image::RgbaImage {
    let args = [&["render", input, "picture.png", "--overwrite", "--width", "64", "--height", "48"], more].concat();
    let reply = ok(dir, &args);
    assert_eq!((&reply["width"], &reply["height"]), (&json!(64), &json!(48)), "{reply}");
    let picture = image::open(dir.join("picture.png")).unwrap().into_rgba8();
    assert_eq!(picture.dimensions(), (64, 48));
    picture
}

/// The pixels something is drawn on.
fn drawn(picture: &image::RgbaImage) -> Vec<(u32, u32)> {
    picture.enumerate_pixels().filter(|(_, _, pixel)| pixel.0[3] > 127).map(|(x, y, _)| (x, y)).collect()
}

/// The share of pixels that are clearly different.
fn difference(a: &image::RgbaImage, b: &image::RgbaImage) -> f64 {
    let far = a.pixels().zip(b.pixels()).filter(|(a, b)| a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 40)).count();
    far as f64 / f64::from(a.width() * a.height())
}

fn meshes(gltf: &Value) -> usize {
    gltf["meshes"].as_array().unwrap().len()
}

// ------------------------------------------------------------------------------------------------- tests

#[test]
fn iki_occlusion_scales_only_the_covered_pixels_of_a_part_and_tracks_the_mask_alpha() {
    let (dir, _) = every_input();
    let model = json!({
        "version":1,"name":"Covered","canvas":{"width":80,"height":60},
        "parameters":[{"id":"Cover","min":0,"max":1,"default":0.5},{"id":"Shade","min":0,"max":1,"default":1}],
        "parts":[
            {"id":"blue","width":40,"height":60,"order":0,"color":[0,0,1,1],"transform":{"x":-20,"y":0},
             "mesh":{"vertices":[-0.5,0.5,0.5,0.5,0.5,-0.5,-0.5,-0.5],
                "uvs":[0,0,1,0,1,1,0,1],"indices":[0,1,2,0,2,3]},
             "bindings":[{"parameter":"Shade","channel":"opacity","from":0,"to":1}]},
            {"id":"red","width":80,"height":60,"order":1,"color":[1,0,0,1],"transform":{"x":0,"y":0},
             "occlusion":{"by":["blue"],"parameter":"Cover","stops":[{"value":0.2,"amount":0},{"value":0.8,"amount":1}]}}
        ]
    });
    fs::write(dir.join("layers.iki"),model.to_string()).unwrap();
    ok(&dir, &["convert","layers.iki","layers.inx"]);
    ok(&dir, &["convert","layers.inx","returned.iki"]);
    for path in ["layers.iki","layers.inx","returned.iki"] {
        let pixel = |args:&[&str]| {
            let image = picture(&dir,path,args);
            assert_eq!(image.get_pixel(48,24).0,[255,0,0,255],"{path} outside");
            image.get_pixel(16,24).0
        };
        assert_eq!(pixel(&["--value","Cover=0"]),[255,0,0,255],"{path}");
        let [r,g,b,a] = pixel(&[]);
        assert!(r.abs_diff(128) <= 1 && g==0 && b.abs_diff(128)<=1 && a==255,"{path} {r},{g},{b},{a}");
        assert_eq!(pixel(&["--value","Cover=1"]),[0,0,255,255],"{path}");
        assert_eq!(pixel(&["--value","Cover=1","--value","Shade=0.49"]),[255,0,0,255],"{path}");
        assert_eq!(pixel(&["--value","Cover=1","--value","Shade=0.5"]),[0,0,255,128],"{path}");
    }
}

#[test]
fn iki_key_priority_requires_an_explicit_iki_copy_and_warns_by_default() {
    let (dir, _) = every_input();
    let mut model: Value = serde_json::from_slice(include_bytes!("fixtures/eye.iki")).unwrap();
    model["parameters"].as_array_mut().unwrap().push(json!({"id":"Move","min":-1,"max":1,"default":0}));
    model["physics"] = json!([{"id":"Spring","mass":1,"stiffness":10,"damping":3,
        "input":{"parameter":"ParamEyeLOpen","weight":1},"output":{"parameter":"Move","scale":1}}]);
    model["motions"] = json!({"Pose":[{"description":"Pose","duration":1,
        "curves":[{"parameter":"Move","keys":[[0,0],[1,1]]}]}]});
    fs::write(dir.join("keys.iki"), model.to_string()).unwrap();
    fails(&dir, 2, &["convert", "keys.iki", "edit.inx", "--iki-prefer-keys"]);
    let normal = ok(&dir, &["convert", "keys.iki", "normal.iki", "--report"]);
    assert_eq!(normal["report"]["export.iki"]["physicsOverrides"], json!(["Move"]));
    assert!(normal["warnings"][0].as_str().unwrap().contains("physics"));
    let preferred = ok(&dir, &["convert", "keys.iki", "copy.iki", "--iki-prefer-keys", "--report"]);
    assert_eq!(preferred["report"]["export.iki"]["notConverted"]["physics"], 1);
    let copy: Value = serde_json::from_slice(&fs::read(dir.join("copy.iki")).unwrap()).unwrap();
    assert_eq!(copy["physics"], json!([]));
    assert_eq!(copy["motions"]["Pose"][0]["curves"][0]["parameter"], "Move");
    assert_eq!(fs::read_to_string(dir.join("keys.iki")).unwrap(), model.to_string());
}

#[test]
fn iki_parameters_and_expressions_survive_the_command_line() {
    let (dir, _) = every_input();
    let open = picture(&dir, "eye.iki", &[]);
    let blink = picture(&dir, "eye.iki", &["--value", "ParamEyeLOpen=0.25"]);
    assert!(drawn(&blink).len() < drawn(&open).len() / 2);
    let mut model: Value = serde_json::from_slice(include_bytes!("fixtures/eye.iki")).unwrap();
    model["expressions"] = json!([{"id":"blink","description":"Close the eye",
        "parameters":[{"parameter":"ParamEyeLOpen","value":0.25,"blend":"multiply"}]}]);
    fs::write(dir.join("more.IKI"), model.to_string()).unwrap();
    let done = ok(&dir, &["validate", "more.IKI", "--report"]);
    assert_eq!(done["report"]["import.iki"]["expressions"], 1, "{done}");
    assert_eq!(done["counts"]["animations"], 1);
    assert_eq!(done["warnings"], json!([]));
    ok(&dir, &["convert", "more.IKI", "edit.inx"]);
    ok(&dir, &["convert", "edit.inx", "returned.iki"]);
    let pose = picture(&dir, "returned.iki", &["--animation", "Expression / blink", "--frame", "0"]);
    assert_eq!(pose, blink);
}

#[test]
fn every_input_converts_to_every_output_that_opens_with_the_same_picture() {
    let (dir, inputs) = every_input();
    for input in inputs {
        let source = picture(&dir, input, &[]);
        let covered = drawn(&source).len();
        assert!((200..64 * 48).contains(&covered), "{input} draws {covered} pixels");
        let kind = ok(&dir, &["validate", input])["format"].as_str().unwrap().to_owned();
        let outputs: &[&str] = match kind.as_str() {
            "cmo3" => &["inx", "inp", "gltf", "glb", "cmo3"],
            "iki" | "inp" | "inx" => &["inx", "inp", "iki", "gltf", "glb"],
            _ => &["inx", "inp", "gltf", "glb"],
        };
        for to in outputs {
            let out = format!("{}.out.{to}", input.replace('.', "-"));
            let reply = ok(&dir, &["convert", input, &out]);
            let bytes = fs::read(dir.join(&out)).unwrap();
            assert_eq!((&reply["from"], &reply["to"], &reply["bytes"]), (&json!(kind), &json!(to), &json!(bytes.len())), "{reply}");
            match *to {
                "gltf" => assert_eq!(meshes(&serde_json::from_slice(&bytes).unwrap()), 1, "{out}"),
                "glb" => {
                    assert_eq!(&bytes[..4], b"glTF");
                    let length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
                    assert_eq!(meshes(&serde_json::from_slice(&bytes[20..20 + length]).unwrap()), 1, "{out}");
                }
                _ => {
                    let opened = ok(&dir, &["validate", &out]);
                    assert_eq!(opened["format"], *to, "{opened}");
                    assert!(opened["bounds"].is_array(), "{opened}");
                    let difference = difference(&source, &picture(&dir, &out, &[]));
                    assert!(difference < 0.03, "{out} differs from {input} on {difference} of the picture");
                }
            }
        }
    }
    assert!(files(&dir).iter().all(|(path, _)| !path.to_string_lossy().contains(".tmp")), "a stage is left");
}

#[test]
fn validate_counts_what_is_in_the_file_and_warns() {
    let (dir, _) = every_input();
    let puppet = ok(&dir, &["validate", "puppet.inx"]);
    assert_eq!(puppet["counts"], json!({"animations": 2, "nodes": 2, "parameters": 1, "textures": 1, "types": {"Part": 1}}));
    assert_eq!(puppet["warnings"], json!([]));
    assert_eq!(ok(&dir, &["validate", "drawing.kra"])["warnings"], json!([]));
    fs::write(dir.join("more.kra"), kra(r#"<layer name="Linked" nodetype="filelayer" uuid="{c}" visible="1"/>"#)).unwrap();
    let lossy = ok(&dir, &["validate", "more.kra"]);
    assert!(lossy["warnings"][0].as_str().unwrap().contains("filelayer"), "a layer that is left out: {lossy}");
    let motion = ok(&dir, &["validate", "motion.can3"]);
    assert_eq!((&motion["counts"]["animations"], &motion["counts"]["parameters"]), (&json!(1), &json!(1)), "{motion}");
    // Without its model the CAN3 still opens, and the answer says what is missing.
    fs::rename(dir.join("fixture.cmo3"), dir.join("elsewhere.cmo3")).unwrap();
    let alone = ok(&dir, &["validate", "motion.can3"]);
    assert_eq!(alone["counts"]["animations"], 1);
    assert!(alone["warnings"][0].as_str().unwrap().contains("fixture.cmo3"), "{alone}");
    assert!(fails(&dir, 1, &["render", "motion.can3", "x.png"]).contains("--model"));
    assert_eq!(ok(&dir, &["validate", "motion.can3", "--model", "elsewhere.cmo3"])["warnings"].as_array().unwrap().len(), 1,
        "only the palette order of the model is left");
}

#[test]
fn a_render_shows_the_values_and_the_frame_it_is_given() {
    let (dir, _) = every_input();
    // `render` frames what it draws, so the camera of an INX does not matter and a lone quad looks alike everywhere.
    // The CMO3 triangle changes its shape instead.
    let low = picture(&dir, "fixture.cmo3", &["--value", "ParamTest=-1"]);
    let high = picture(&dir, "fixture.cmo3", &["--value", "ParamTest=1"]);
    let far = difference(&low, &high);
    assert!(far > 0.1, "{far}");
    let frame = |frame: &str| picture(&dir, "motion.can3", &["--animation", "Scene", "--frame", frame]);
    assert_eq!(frame("10"), high, "the curve of the CAN3 reaches 1 at frame 10");
    assert!(difference(&frame("0"), &high) > 0.05);
    ok(&dir, &["convert", "motion.can3", "motion.inx"]);
    assert!(difference(&picture(&dir, "motion.inx", &["--animation", "Scene", "--frame", "10"]), &high) < 0.03);

    let left = |more: &[&str]| ok(&dir, &[&["render", "puppet.inx", "slide.png", "--overwrite"], more].concat())["bounds"][0].as_f64().unwrap();
    let rest = left(&[]);
    let moved = |more: &[&str]| ((left(more) - rest) * 100.0).round() / 100.0;
    assert_eq!(moved(&["--value", "Slide=3,0"]), 3.0);
    assert_eq!(moved(&["--value", "17=3,0"]), 3.0);
    assert_eq!(moved(&["--animation", "Idle", "--frame", "2"]), 2.0);
    assert_eq!(moved(&["--animation", "Rest", "--value", "Slide=3,0"]), 3.0);

    // A parameter in a group is a parameter, the group is none.
    let mut grouped = model(false);
    grouped["param"] = json!([{"groupUUID": 30, "name": "Face", "children": grouped["param"]}, {"groupUUID": 31, "name": "Empty", "children": []}]);
    fs::write(dir.join("grouped.inx"), inx_bytes(&grouped, &[Texture { tag: 0, data: png(4, 4, BODY) }]).unwrap()).unwrap();
    assert_eq!(ok(&dir, &["validate", "grouped.inx"])["counts"]["parameters"], 1);
    let shifted = ok(&dir, &["render", "grouped.inx", "grouped.png", "--value", "Slide=3,0"]);
    assert_eq!(((shifted["bounds"][0].as_f64().unwrap() - rest) * 100.0).round() / 100.0, 3.0);
    assert!(fails(&dir, 1, &["render", "grouped.inx", "x.png", "--value", "Face=3"]).contains("Face was not found"));

    for (wrong, text) in [("Slide=3", "two numbers"), ("Slide=99,0", "Slide"), ("Nose=1", "Nose was not found")] {
        assert!(fails(&dir, 1, &["render", "puppet.inx", "x.png", "--value", wrong]).contains(text), "{wrong}");
    }
    let animated = fails(&dir, 1, &["render", "puppet.inx", "x.png", "--animation", "Idle", "--frame", "2", "--value", "Slide=0,0"]);
    assert!(animated.contains("the animation moves Slide"), "{animated}");
    for (input, clip, last) in [("puppet.inx", "Idle", "4"), ("motion.can3", "Scene", "119")] {
        ok(&dir, &["render", input, "slide.png", "--overwrite", "--animation", clip, "--frame", last]);
        let late = fails(&dir, 1, &["render", input, "x.png", "--animation", clip, "--frame", "500"]);
        assert!(late.contains(&format!("last frame is {last}")), "{late}");
    }
    let unknown = fails(&dir, 1, &["render", "puppet.inx", "x.png", "--animation", "Walk"]);
    assert!(unknown.contains("Idle, Rest"), "{unknown}");
}

#[test]
fn an_existing_output_is_replaced_only_with_overwrite() {
    let (dir, _) = every_input();
    fs::create_dir(dir.join("frames")).unwrap();
    for out in ["a.inx", "a.inp", "a.glb", "a.png", "a.gif", "frames/frame-1.png", "frames/frame-9.png", "frames/keep.png"] {
        fs::write(dir.join(out), b"mine").unwrap();
    }
    let jobs: [&[&str]; 6] = [&["convert", "puppet.inx", "a.inx"], &["convert", "puppet.inx", "a.inp"], &["convert", "puppet.inx", "a.glb"],
        &["render", "puppet.inx", "a.png"], &["export", "puppet.inx", "a.gif", "--width", "8"], &["export", "puppet.inx", "frames", "--width", "8"]];
    for job in jobs {
        assert!(fails(&dir, 1, job).contains("already exists"), "{job:?}");
        ok(&dir, &[job, &["--overwrite"]].concat());
        if job[2] != "frames" {
            assert_ne!(fs::read(dir.join(job[2])).unwrap(), b"mine", "{job:?}");
        }
    }
    // The old frames went, the file that is no frame stayed.
    let mut left: Vec<String> = fs::read_dir(dir.join("frames")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["frame-1.png", "frame-2.png", "frame-3.png", "frame-4.png", "keep.png"]);
    assert_eq!(fs::read(dir.join("frames/keep.png")).unwrap(), b"mine");

    // A file the job reads is never its output, under any spelling.
    for (input, out) in [("puppet.inx", "./puppet.inx"), ("puppet.inx", "layers/../puppet.inx"), ("fixture.cmo3", "fixture.cmo3")] {
        assert!(fails(&dir, 1, &["convert", input, out, "--overwrite"]).contains("this job reads"), "{out}");
    }
    // Of a folder that is every image, also the preview an earlier job wrote there.
    ok(&dir, &["render", "layers", "layers/preview.png", "--width", "8"]);
    assert!(fails(&dir, 1, &["render", "layers", "layers/preview.png", "--width", "8", "--overwrite"]).contains("this job reads"));
    fs::write(dir.join("layers/model.inx"), b"mine").unwrap();
    ok(&dir, &["convert", "layers", "layers/model.inx", "--overwrite"]);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("puppet.inx", dir.join("link.inx")).unwrap();
        assert!(fails(&dir, 1, &["convert", "puppet.inx", "link.inx", "--overwrite"]).contains("this job reads"));
        std::os::unix::fs::symlink("nowhere.inx", dir.join("dangling.inx")).unwrap();
        assert!(core(&dir).args(["convert", "puppet.inx", "dangling.inx"]).output().unwrap().status.code() == Some(1));
    }
}

#[test]
fn a_refused_job_leaves_nothing_behind() {
    let (dir, _) = every_input();
    fs::create_dir(dir.join("folder.inx")).unwrap();
    for name in ["broken.inx", "broken.psd", "broken.kra", "broken.iki", "broken.cmo3", "broken.model3.json"] {
        fs::write(dir.join(name), b"not a model").unwrap();
        fails(&dir, 1, &["validate", name]);
        fails(&dir, 1, &["convert", name, "x.inx"]);
        fails(&dir, 1, &["render", name, "x.png"]);
    }
    fs::write(dir.join("renamed.inx"), CMO3).unwrap();
    assert!(fails(&dir, 1, &["convert", "renamed.inx", "x.inx"]).contains("is a .cmo3 file, not a .inx"));
    fails(&dir, 1, &["convert", "missing.psd", "x.inx"]);
    fails(&dir, 1, &["convert", "puppet.inx", "missing/x.inx"]);
    assert!(fails(&dir, 1, &["convert", "puppet.inx", "folder.inx", "--overwrite"]).contains("is a folder"));
    // This one fails after the stage exists.
    fails(&dir, 1, &["render", "puppet.inx", "x.png", "--width", "60000", "--height", "60000"]);
    assert!(fails(&dir, 1, &["export", "drawing.psd", "x.gif"]).contains("no animation"));
    fails(&dir, 1, &["export", "puppet.inx", "x.gif", "--width", "60000", "--height", "60000"]);
}

#[test]
fn a_wrong_call_exits_with_2_and_names_what_is_supported() {
    let (dir, _) = every_input();
    for (input, out) in [("puppet.inx", "x.cmo3"), ("puppet.inx", "x.fbx"), ("puppet.inx", "x"), ("notes.txt", "x.inx"), ("motion.can3", "x.can3")] {
        let message = fails(&dir, 2, &["convert", input, out]);
        for pair in [".psd, .kra, .model3.json, a folder of images -> .inx, .inp, .gltf, .glb\n", ".cmo3 -> .inx, .inp, .gltf, .glb, .cmo3\n", ".can3 -> "] {
            assert!(message.contains(pair), "{message}");
        }
    }
    let wrong: [&[&str]; 14] = [&["convert", "puppet.inx"], &["convert", "puppet.inx", "a.inx", "b.inx"], &["convert", "puppet.inx", "x.inx", "--force"],
        &["convert", "puppet.inx", "x.inx", "--units-per-metre", "5"], &["convert", "puppet.inx", "x.glb", "--units-per-metre", "0"],
        &["render", "puppet.inx", "x.jpg"], &["render", "puppet.inx", "x.png", "--width", "0"], &["render", "puppet.inx", "x.png", "--width"],
        &["render", "puppet.inx", "x.png", "--frame", "3"], &["render", "puppet.inx", "x.png", "--value", "Slide"],
        &["render", "puppet.inx", "x.png", "--width", "8", "--width", "9"], &["render", "puppet.inx", "x.png", "--model", "fixture.cmo3"],
        &["export", "puppet.inx", "x.avi"], &["export", "puppet.inx", "x.gif", "--audio", "a.wav"]];
    for args in wrong {
        assert!(fails(&dir, 2, args).contains("usage: soul2d-core convert"), "{args:?}");
    }
}

#[test]
fn rights_data_goes_into_a_gltf_only_with_consent() {
    let dir = temp_dir();
    fs::write(dir.join("puppet.inx"), inx(false)).unwrap();
    let terms = base64::engine::general_purpose::STANDARD.encode(br#"{"licenseUrl":"https://example.invalid/terms"}"#);
    let mut session = soul2d_core::Session::new();
    for request in [json!({"op": "open", "path": dir.join("puppet.inx")}),
        json!({"op": "extdata.set", "key": "io.github.geekjapan.soul2d.VrmMeta", "base64": terms}),
        json!({"op": "save", "path": dir.join("licensed.inx")})] {
        assert_eq!(session.handle_request(&request)["succeeded"], true);
    }
    let message = fails(&dir, 1, &["convert", "licensed.inx", "x.glb"]);
    assert!(message.contains("--acknowledge-rights") && message.contains("example.invalid/terms"), "{message}");
    let reply = ok(&dir, &["convert", "licensed.inx", "x.glb", "--acknowledge-rights", "--units-per-metre", "50", "--report"]);
    assert_eq!(reply["report"]["export.gltf"]["unitsPerMetre"], 50.0);
}

#[test]
fn a_conversion_says_what_it_loses_in_a_few_lines() {
    let dir = temp_dir();
    let mut many = model(true);
    let part = many["nodes"]["children"][0].clone();
    for index in 0..40 {
        let mut copy = part.clone();
        copy["uuid"] = json!(1000 + index);
        copy["tint"] = json!([0.5, 1.0, 1.0]);
        many["nodes"]["children"].as_array_mut().unwrap().push(copy);
    }
    fs::write(dir.join("many.inx"), inx_bytes(&many, &[Texture { tag: 0, data: png(4, 4, BODY) }]).unwrap()).unwrap();
    let brief = ok(&dir, &["convert", "many.inx", "a.glb"]);
    assert!(brief.get("report").is_none() && brief.to_string().len() < 2000, "{brief}");
    let warnings: Vec<&str> = brief["warnings"].as_array().unwrap().iter().map(|text| text.as_str().unwrap()).collect();
    assert!(warnings.contains(&"animation dropped: motion is not exported (2 times)"), "{brief}");
    assert!(warnings.iter().any(|text| text.contains(" times)")), "a loss of many Parts is one line: {brief}");
    let full = ok(&dir, &["convert", "many.inx", "b.glb", "--report"]);
    assert_eq!(full["warnings"], brief["warnings"]);
    assert!(full["report"]["export.gltf"]["items"].as_array().unwrap().len() > 2 * warnings.len(), "{full}");
    assert!(ok(&dir, &["export", "many.inx", "frames/", "--width", "16"]).get("report").is_none());

    fs::write(dir.join("model.cmo3"), CMO3).unwrap();
    let live2d = ok(&dir, &["convert", "model.cmo3", "c.inx"]);
    assert!(live2d["warnings"].as_array().unwrap().iter().any(|text| text == "not converted: physics true"), "{live2d}");
}

/// The columns where the first and the last drawn pixel of row `y` are.
fn span(picture: &image::RgbaImage, y: u32) -> (u32, u32) {
    let columns: Vec<u32> = (0..picture.width()).filter(|x| picture.get_pixel(*x, y).0[3] > 127 && picture.get_pixel(*x, y).0[0] > 100).collect();
    (columns[0], columns[columns.len() - 1])
}

#[test]
fn an_export_to_a_folder_writes_every_frame_of_the_clip() {
    let dir = temp_dir();
    fs::write(dir.join("plain.inx"), inx(false)).unwrap();
    fs::write(dir.join("shot.inx"), inx(true)).unwrap();
    let frames = |input: &str, out: &str, more: &[&str]| {
        let reply = ok(&dir, &[&["export", input, out], more].concat());
        let count = reply["frames"].as_u64().unwrap() as usize;
        assert_eq!(fs::read_dir(dir.join(out)).unwrap().count(), count, "{reply}");
        assert_eq!(Path::new(reply["last"].as_str().unwrap()), dir.join(out).canonicalize().unwrap().join(format!("frame-{count}.png")));
        let images: Vec<_> = (1..=count).map(|number| image::open(dir.join(out).join(format!("frame-{number}.png"))).unwrap().into_rgba8()).collect();
        assert!(images.iter().all(|image| json!([image.width(), image.height()]) == json!([reply["width"], reply["height"]])), "{reply}");
        images
    };
    // The camera shows x 0 to 8 in 16 pixels, and the quad starts at 2 and moves 1 a frame.
    let own = frames("shot.inx", "own/", &[]);
    assert_eq!(own.iter().map(|frame| frame.dimensions()).collect::<Vec<_>>(), [(16, 8); 4]);
    assert_eq!(own.iter().map(|frame| span(frame, 4).0).collect::<Vec<_>>(), [4, 6, 8, 10]);
    // One side keeps the shape. Another shape keeps all the camera shows: 8 units now take 32 pixels, 8 rows up and down are new.
    assert_eq!(frames("shot.inx", "double/", &["--width", "32"])[1].dimensions(), (32, 16));
    let square = frames("shot.inx", "square/", &["--width", "32", "--height", "32"]);
    assert_eq!(square.iter().map(|frame| span(frame, 16).0).collect::<Vec<_>>(), [8, 12, 16, 20]);
    assert_eq!((square[0].get_pixel(10, 6).0[3], square[0].get_pixel(10, 10).0[3]), (0, 255));
    // Without a camera the whole way of the quad fits.
    let fitted = frames("plain.inx", "fitted/", &["--width", "70", "--height", "40"]);
    let (first, last) = (span(&fitted[0], 20), span(&fitted[3], 20));
    assert!(first.0 > 0 && first.0 < 12 && last.1 < 69 && last.1 > 57 && last.0 > first.0 + 15, "{first:?} {last:?}");
    assert_eq!(frames("shot.inx", "odd/", &["--width", "31"])[0].dimensions(), (32, 16));
    // Also the way it goes in one frame of a longer clip.
    let mut jump = model(false);
    let key = |frame: usize, value: usize| json!({"frame": frame, "value": value, "tension": 0.5});
    jump["animations"]["Idle"]["length"] = json!(40);
    jump["animations"]["Idle"]["lanes"][0]["keyframes"] = json!([key(0, 0), key(6, 0), key(7, 6), key(8, 0), key(39, 0)]);
    fs::write(dir.join("jump.inx"), inx_bytes(&jump, &[Texture { tag: 0, data: png(4, 4, BODY) }]).unwrap()).unwrap();
    let jumped = frames("jump.inx", "jump/", &["--width", "70", "--height", "40"]);
    let (start, end) = (span(&jumped[0], 20), jumped.iter().map(|frame| span(frame, 20)).max().unwrap());
    assert!(end.1 < 69 && end.0 > start.0 + 30, "{start:?} {end:?}");
    assert_eq!(frames("shot.inx", "slow/", &["--fps", "2", "--animation", "Idle"]).len(), 2);
    let still = frames("shot.inx", "rest/", &["--animation", "Rest"]);
    assert_eq!(still[0], still[3]);
    assert!(fails(&dir, 1, &["export", "shot.inx", "own/"]).contains("already exists"));
}

#[test]
fn a_can3_exports_as_a_gif() {
    let (dir, _) = every_input();
    let reply = ok(&dir, &["export", "motion.can3", "a.gif", "--width", "32", "--fps", "10"]);
    let gif = fs::read(dir.join("a.gif")).unwrap();
    assert_eq!((&gif[..6], &gif[6..10], gif[gif.len() - 1]), (&b"GIF89a"[..], &[32, 0, 0, 4][..], 0x3b));
    assert_eq!((&reply["frames"], &reply["bytes"], &reply["from"]), (&json!(20), &json!(gif.len()), &json!("can3")), "{reply}");
}

/// An `ffmpeg` that writes the start of its output file and then does `then`.
#[cfg(unix)]
fn fake_ffmpeg(dir: &Path, then: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("ffmpeg"), format!("#!/bin/sh\nfor out; do :; done\nprintf part > \"$out\"\n: > \"{0}/started\"\n{then}\n", dir.display())).unwrap();
    fs::set_permissions(bin.join("ffmpeg"), fs::Permissions::from_mode(0o755)).unwrap();
    format!("{}:/usr/bin:/bin", bin.display())
}

#[cfg(unix)]
#[test]
fn a_video_that_fails_or_is_stopped_leaves_the_old_file() {
    let dir = temp_dir();
    fs::write(dir.join("shot.inx"), inx(true)).unwrap();
    fs::write(dir.join("old.mp4"), b"mine").unwrap();
    let names = || {
        let mut names: Vec<_> = fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    };
    let left = ["bin", "old.mp4", "shot.inx", "started"];

    let path = fake_ffmpeg(&dir, "cat > /dev/null; echo no such encoder >&2; exit 1");
    for args in [&["export", "shot.inx", "old.mp4", "--overwrite"][..], &["export", "shot.inx", "new.webm"]] {
        let (code, message) = status(&core(&dir).env("PATH", &path).args(args).output().unwrap());
        assert_eq!(code, Some(1));
        assert!(message.contains("no such encoder"), "{message}");
        assert_eq!(names(), left);
    }
    let (code, message) = status(&core(&dir).env("PATH", dir.join("none")).args(["export", "shot.inx", "new.mov"]).output().unwrap());
    assert_eq!(code, Some(1));
    assert!(message.contains("ffmpeg"), "{message}");

    fs::remove_file(dir.join("started")).unwrap();
    let path = fake_ffmpeg(&dir, "exec sleep 20");
    let child = core(&dir).env("PATH", path).args(["export", "shot.inx", "old.mp4", "--overwrite"])
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    for _ in 0..500 {
        if dir.join("started").exists() { break; }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(names().len(), 5, "the stage is there while the encoder runs");
    // SAFETY: the child is ours and not reaped yet.
    assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) }, 0);
    let mut child = child;
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert_eq!(names(), left);
    assert_eq!(fs::read(dir.join("old.mp4")).unwrap(), b"mine");
}

/// Without a terminal the progress is a line at each quarter, however long the encoder takes.
#[cfg(unix)]
#[test]
fn the_progress_of_a_video_in_a_log_is_a_few_lines() {
    let dir = temp_dir();
    let mut long = model(true);
    long["animations"]["Idle"]["length"] = json!(400);
    fs::write(dir.join("long.inx"), inx_bytes(&long, &[Texture { tag: 0, data: png(4, 4, BODY) }]).unwrap()).unwrap();
    // Takes one frame of 64 x 64 pixels in RGBA after the other, slower than they are drawn.
    let path = fake_ffmpeg(&dir, "while [ \"$(head -c 163840 | wc -c)\" -gt 0 ]; do sleep 0.2; done");
    let output = core(&dir).env("PATH", path)
        .args(["export", "long.inx", "a.mp4", "--animation", "Idle", "--width", "64", "--height", "64"]).output().unwrap();
    let (code, log) = status(&output);
    assert_eq!(code, Some(0), "{log}");
    let frames: Vec<&str> = log.lines().filter(|line| line.starts_with("frame ")).collect();
    assert!((1..=4).contains(&frames.len()), "{log}");
}

#[cfg(unix)]
#[test]
fn an_interrupt_while_frames_are_written_leaves_no_folder() {
    let dir = temp_dir();
    let mut long = model(true);
    long["animations"]["Idle"]["length"] = json!(20_000);
    fs::write(dir.join("long.inx"), inx_bytes(&long, &[Texture { tag: 0, data: png(4, 4, BODY) }]).unwrap()).unwrap();
    for turn in 0..12 {
        let signal = if turn % 2 == 0 { libc::SIGINT } else { libc::SIGHUP };
        let mut child = core(&dir).args(["export", "long.inx", "frames/"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let stage = dir.join(format!(".soul2d-{}-0.tmp", child.id()));
        while fs::read_dir(&stage).map_or(0, Iterator::count) < 20 {
            assert_eq!(child.try_wait().unwrap(), None);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // SAFETY: the child is ours and not reaped yet.
        assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, signal) }, 0);
        assert_eq!(child.wait().unwrap().code(), Some(1));
        let left: Vec<_> = fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(left, ["long.inx"], "turn {turn}");
    }
}

/// `cargo test --test one_shot -- --ignored real_ffmpeg`.
#[test]
#[ignore = "needs real ffmpeg and ffprobe"]
fn real_ffmpeg_exports_videos_with_the_size_rate_and_sound_asked_for() {
    let dir = temp_dir();
    fs::write(dir.join("shot.inx"), inx(true)).unwrap();
    let sound = Command::new("ffmpeg").args(["-loglevel", "error", "-f", "lavfi", "-i", "sine=duration=3", "s.wav"]).current_dir(&dir).status().unwrap();
    assert!(sound.success());
    for (out, audio) in [("a.mp4", true), ("a.webm", false), ("a.mov", false)] {
        let sound: &[&str] = if audio { &["--audio", "s.wav"] } else { &[] };
        let reply = ok(&dir, &[&["export", "shot.inx", out, "--width", "64", "--fps", "8"], sound].concat());
        assert_eq!((&reply["frames"], &reply["fps"], &reply["path"]), (&json!(8), &json!(8), &json!(out)), "{reply}");
        let probe = Command::new("ffprobe").args(["-v", "error", "-count_frames", "-show_streams", "-of", "json", out]).current_dir(&dir).output().unwrap();
        let probe: Value = serde_json::from_slice(&probe.stdout).unwrap();
        let video = &probe["streams"][0];
        assert_eq!((&video["width"], &video["height"], &video["r_frame_rate"], &video["nb_read_frames"]), (&json!(64), &json!(32), &json!("8/1"), &json!("8")), "{probe}");
        assert_eq!(probe["streams"].as_array().unwrap().iter().any(|stream| stream["codec_type"] == "audio"), audio, "{out}");
    }
    // The audio file is read, so it cannot be the output.
    fs::copy(dir.join("a.mp4"), dir.join("song.mp4")).unwrap();
    assert!(fails(&dir, 1, &["export", "shot.inx", "song.mp4", "--audio", "song.mp4", "--overwrite"]).contains("this job reads"));
}

// ------------------------------------------------------------------------------------------- JSON Lines

fn lines(input: &[u8]) -> Vec<Value> {
    let dir = temp_dir();
    let mut child = core(&dir).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

#[test]
fn json_lines_calls_tools_by_name_and_echoes_the_id() {
    let replies = lines(br#"{"tool":"node_create","arguments":{"className":"Node","name":"A"},"id":7}
{"tool":"nodes_list","id":"list"}
{"op":"node.rename","id":2,"name":"B"}
{"tool":"node_get","arguments":{"id":2}}
{"tool":"render","arguments":{"width":2,"height":2,"bounds":[0,0,1,1]},"id":null}
{"tools":"list","id":1}
"#);
    assert_eq!((&replies[0]["id"], &replies[0]["result"]["created"][0]["name"]), (&json!(7), &json!("A")), "{}", replies[0]);
    assert_eq!((&replies[1]["id"], replies[1]["result"].as_array().map(Vec::len)), (&json!("list"), Some(2)));
    assert_eq!(replies[2].get("id"), None, "the id of an operation belongs to the operation");
    assert!(replies[3]["result"].to_string().contains(r#""name":"B""#), "{}", replies[3]);
    assert_eq!(replies[3].get("id"), None);
    assert_eq!((&replies[4]["id"], &replies[4]["images"][0]["mimeType"], &replies[4]["result"]["width"]), (&Value::Null, &json!("image/png"), &json!(2)));
    assert!(replies[5]["result"]["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == "node_rename"));
    assert!(replies.iter().all(|reply| reply["succeeded"] == true));
}

#[test]
fn json_lines_answers_a_bad_line_and_goes_on() {
    let replies = lines(b"{bad\n\xff\xfe\n\r\n{\"tool\":\"nope\",\"id\":3}\n{\"tool\":\"node_rename\",\"arguments\":{\"id\":1,\"nam\":\"x\"}}\n\
        {\"tool\":\"node_rename\",\"args\":{}}\n{\"tool\":1}\n{\"tools\":\"all\"}\n{\"tool\":\"editor_quit\"}\n{\"tool\":\"studio_status\"}\n\
        {\"op\":\"nope\"}\n{\"tool\":\"bounds\",\"id\":4}");
    let codes: Vec<_> = replies.iter().map(|reply| reply["error"]["code"].as_str()).collect();
    assert_eq!(codes, [None, None, Some("unknown_tool"), Some("invalid_argument"), Some("bad_request"), Some("bad_request"), Some("bad_request"),
        Some("needs_editor"), Some("studio_offline"), None, None]);
    for reply in &replies[..2] {
        assert!(reply["message"].as_str().unwrap().starts_with("invalid JSON: "), "{reply}");
    }
    assert_eq!(replies[2]["id"], 3);
    assert_eq!(replies[9], json!({"succeeded": false, "status": "error", "message": "unknown operation: nope", "result": null}));
    assert_eq!((&replies[10]["succeeded"], &replies[10]["id"]), (&json!(true), &json!(4)));
}
