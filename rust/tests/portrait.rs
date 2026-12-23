mod common;

use image::{Rgba, RgbaImage};
use serde_json::{json, Value};
use soul2d_core::{portrait::generate, Session};
use std::fs;
use std::path::{Path, PathBuf};

fn fixture(label: &str) -> (PathBuf, Value) {
    let folder = std::env::temp_dir().join(format!("soul2d-portrait-{label}-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let folder = common::scratch(folder);
    let source = RgbaImage::from_fn(352, 512, |x, y| {
        let ink = [117, 232]
            .iter()
            .any(|cx| (x as i32 - cx).abs() < 13 && (164..189).contains(&y));
        if (13..28).contains(&x) && (258..267).contains(&y) {
            Rgba([83, 41, 165, 147])
        } else if ink || (y == 256 && (150..201).contains(&x)) {
            Rgba([38, 28, 55, 255])
        } else if y >= 315 {
            Rgba([58, 136, 221, 255])
        } else {
            Rgba([233, 195, 151, 255])
        }
    });
    source.save(folder.join("art.png")).unwrap();
    let guide = json!({"version":1,"size":[352,512],
        "eyes":[{"rim":[[90,174],[117,161],[145,178],[117,190]],"iris":[117,176,17,17],
                  "brow":[[92,132],[118,125],[145,129]]},
                {"rim":[[205,178],[232,164],[260,174],[232,190]],"iris":[232,176,17,17]}],
        "mouth":[[148,256],[176,256],[202,256]],"chin":[175,304],
        "overlays":[{"name":"Side","motion":"left","outline":[[4,0],[36,8],[50,328],[10,342]],
                   "holes":[[[18,26],[23,28],[23,69],[15,70]]]}]});
    (folder, guide)
}

fn store(folder: &Path, guide: &Value) -> PathBuf {
    let path = folder.join("mark.json");
    fs::write(&path, serde_json::to_vec(guide).unwrap()).unwrap();
    path
}

#[test]
fn reviewed_rig_roundtrips_with_independent_eyes_lips_and_foreground() {
    let (folder, guide) = fixture("bind");
    let mut session = Session::new();
    let source = folder.join("art.png");
    let original = fs::read(&source).unwrap();
    let before = session.snapshot();
    let output = folder.join("rig");
    let request = json!({"op":"portrait.generate","path":source,"guidePath":store(&folder,&guide),
        "output":output,"plateLayers":["Head","Closed.L"]});
    let report = session.handle_request(&request);
    assert_eq!(report["succeeded"], true, "{report}");
    assert_eq!(before, session.snapshot());
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(report["result"]["layers"], 21);
    assert_eq!(&fs::read(output.join("layers.psd")).unwrap()[..4], b"8BPS");
    let controls = fs::read_to_string(output.join("controls.csv")).unwrap();
    for key in [
        "ParamEyeLOpen",
        "ParamEyeROpen",
        "ParamEyeBallX",
        "ParamCheek",
        "ParamMouthWidth",
        "ParamMouthOpenY",
        "ParamAngleZ",
        "ParamHairSideL",
        "ParamCloth",
    ] {
        assert!(controls.lines().any(|row| row.starts_with(key)), "{key}");
    }
    let preview = |name: &str| image::open(output.join(name)).unwrap().to_rgba8();
    let neutral = preview("neutral.png");
    let blink = preview("plates/Closed.L.png");
    assert_eq!(blink.dimensions(), (352, 512));
    assert_eq!(blink.get_pixel(100, 75)[3], 0);
    assert!(blink.pixels().any(|p| p[3] > 128));
    assert_eq!(preview("plates/Head.png").get_pixel(117, 170).0, [233, 195, 151, 255]);
    let wink = preview("wink.png");
    assert_eq!(neutral.dimensions(), (352, 512));
    assert_eq!(neutral.get_pixel(20, 264)[3], 147);
    assert_eq!(neutral.get_pixel(117, 176).0, [38, 28, 55, 255]);
    assert_eq!(neutral.get_pixel(232, 176), wink.get_pixel(232, 176));
    assert!(controls.lines().any(|row| row.contains("Iris.L,opacity")));
    assert!(!controls
        .lines()
        .any(|row| row.starts_with("ParamEyeLOpen,") && row.ends_with("Iris.L,deform")));
    assert!(wink.get_pixel(117, 170)[0] > 150);
    assert!(neutral.get_pixel(117, 170)[0] < 50);
    assert_ne!(preview("talk.png"), neutral);
    assert_eq!(session.handle_request(&request)["succeeded"], false);
    assert_eq!(fs::read(&source).unwrap(), original);
}

#[test]
fn half_blink_moves_both_lashes_but_keeps_the_outer_skin_in_place() {
    let (folder, guide) = fixture("half-blink");
    let source = folder.join("art.png");
    let mut art = image::open(&source).unwrap().to_rgba8();
    let strand = Rgba([23, 137, 152, 255]);
    let lash = Rgba([13, 8, 22, 255]);
    let eyes = [("ParamEyeLOpen", 117, 159), ("ParamEyeROpen", 232, 162)];
    for (_, center, upper) in eyes {
        for x in center - 4..=center + 4 {
            for y in (upper - 14..upper - 9).chain(196..200) {
                art.put_pixel(x, y, strand);
            }
            for y in (upper - 1..=upper + 1).chain(190..193) {
                art.put_pixel(x, y, lash);
            }
        }
    }
    art.save(&source).unwrap();
    let rig = folder.join("rig");
    generate(&source, &store(&folder, &guide), &rig).unwrap();
    let mut session = Session::new();
    let opened = session.handle_request(&json!({"op":"open","path":rig.join("portrait.inx")}));
    assert_eq!(opened["succeeded"], true, "{opened}");
    let model = session.snapshot();
    let params = model["model"]["param"].as_array().unwrap();
    let open = image::open(rig.join("neutral.png")).unwrap().to_rgba8();
    for (name, x, upper) in eyes {
        let eye = params.iter().find(|p| p["name"] == name).unwrap();
        // Both lashes approach the common closure line at y=184. The right upper rim starts three pixels lower.
        let halfway = if x == 117 { 171 } else { 172 };
        for (amount, top, bottom) in [(0.5, halfway, 188), (0.24, 177, 186)] {
            let path = folder.join(format!("{name}-{amount}.png"));
            let rendered = session.handle_request(&json!({"op":"render","width":352,"height":512,
                "bounds":[-176,-256,176,256],"values":{(eye["uuid"].to_string()):[amount,0]},"path":path}));
            assert_eq!(rendered["succeeded"], true, "{rendered}");
            let blink = image::open(path).unwrap().to_rgba8();
            for y in [upper - 12, 198] {
                assert_eq!(*open.get_pixel(x, y), strand);
                assert_eq!(*blink.get_pixel(x, y), strand, "{name} at {amount}, strand y={y}");
            }
            // A bilinear edge can land between samples. Require a solid core within one texel of each target.
            for (before, after) in [(upper, top), (191, bottom)] {
                assert_eq!(*open.get_pixel(x, before), lash);
                assert_ne!(*blink.get_pixel(x, before), lash);
                assert!(
                    (after - 1..=after + 1).any(|y| *blink.get_pixel(x, y) == lash),
                    "{name} at {amount}, expected lash near {after}"
                );
            }
            let thickness = (145..200).filter(|&y| *blink.get_pixel(x, y) == lash).count();
            assert!((2..=6).contains(&thickness), "{name} at {amount}, thickness={thickness}");
            let other = eyes[0].1 + eyes[1].1 - x;
            for y in 140..201 {
                assert_eq!(blink.get_pixel(other, y), open.get_pixel(other, y), "{name} moved the other eye");
            }
        }
    }
}

#[test]
fn tilted_blink_keeps_the_wisp_and_lifts_both_lash_tips_off_dark_skin() {
    let (folder, mut guide) = fixture("tilted");
    guide["eyes"][0]["rim"] = json!([[90, 160], [117, 163], [145, 185], [117, 183]]);
    guide["eyes"][0]["iris"] = json!([117, 173, 15, 13]);
    guide["overlays"] = json!([{"name":"Wisp","motion":"fixed",
        "outline":[[113,136],[117,136],[117,198],[113,198]]}]);
    let skin = Rgba([82, 51, 67, 255]);
    let ink = Rgba([7, 3, 12, 255]);
    let hair = Rgba([21, 136, 147, 255]);
    let source = folder.join("art.png");
    RgbaImage::from_fn(352, 512, |x, y| {
        if (113..117).contains(&x) && (136..198).contains(&y) {
            hair
        } else if ((100..127).contains(&x) && (165..179).contains(&y))
            || ((140..146).contains(&x) && (165..171).contains(&y))
            || ((98..104).contains(&x) && (178..183).contains(&y))
            || ((96..113).contains(&x) && y == 137)
        {
            ink
        } else {
            skin
        }
    })
    .save(&source)
    .unwrap();
    let output = folder.join("rig");
    let report = Session::new().handle_request(&json!({"op":"portrait.generate","path":source,
        "guidePath":store(&folder,&guide),"output":output,"plateLayers":["Head"]}));
    assert_eq!(report["succeeded"], true, "{report}");
    let preview = |name: &str| image::open(output.join(name)).unwrap().to_rgba8();
    let neutral = preview("neutral.png");
    let wink = preview("wink.png");
    let head = preview("plates/Head.png");
    for (x, y) in [(144, 166), (100, 182), (120, 169)] {
        assert_eq!(*neutral.get_pixel(x, y), ink);
        assert_eq!(*head.get_pixel(x, y), skin);
        assert_eq!(*wink.get_pixel(x, y), skin);
    }
    for y in 140..195 {
        assert_eq!(*wink.get_pixel(115, y), hair);
    }
    assert_eq!(*wink.get_pixel(103, 137), ink);
}

#[test]
fn tilted_blink_removes_connected_lashes_and_keeps_the_foreground() {
    let (folder, mut guide) = fixture("angled-blink");
    guide["eyes"][0]["rim"] = json!([[90, 163], [117, 160], [145, 185], [117, 188]]);
    guide["overlays"][0] = json!({"name":"Strand","motion":"fixed",
        "outline":[[128,120],[131,120],[131,200],[128,200]]});
    let skin = Rgba([104, 67, 53, 255]);
    let ink = Rgba([19, 8, 14, 255]);
    let strand = Rgba([77, 106, 159, 255]);
    let hair = Rgba([33, 28, 63, 255]);
    let art = RgbaImage::from_fn(352, 512, |x, y| {
        if (128..131).contains(&x) && (120..200).contains(&y) {
            strand
        } else if (261..280).contains(&x) && !(170..177).contains(&y) {
            hair
        } else if ((235..280).contains(&x) && (170..177).contains(&y))
            || ((97..139).contains(&x) && (165..183).contains(&y))
            || ((79..110).contains(&x) && (152..=166).contains(&y))
            || ((90..105).contains(&x) && (166..185).contains(&y))
        {
            ink
        } else {
            skin
        }
    });
    let source = folder.join("angled.png");
    art.save(&source).unwrap();
    let output = folder.join("rig");
    let report = Session::new().handle_request(&json!({"op":"portrait.generate","path":source,
        "guidePath":store(&folder,&guide),"output":output,"plateLayers":["Head"]}));
    assert_eq!(report["succeeded"], true, "{report}");
    let head = image::open(output.join("plates/Head.png")).unwrap().to_rgba8();
    let neutral = image::open(output.join("neutral.png")).unwrap().to_rgba8();
    let wink = image::open(output.join("wink.png")).unwrap().to_rgba8();
    for (x, y) in [(82, 153), (93, 183), (117, 170)] {
        assert_eq!(*neutral.get_pixel(x, y), ink);
        assert_eq!(*wink.get_pixel(x, y), skin, "lash left at {x}, {y}");
    }
    for y in 140..198 {
        assert_eq!(*wink.get_pixel(129, y), strand, "strand cut at {y}");
    }
    assert!((173..190).any(|y| wink.get_pixel(117, y)[0] < 60));
    assert_eq!(*neutral.get_pixel(267, 173), ink);
    for y in 146..200 {
        assert_eq!(*head.get_pixel(267, y), hair, "hair cut at {y}");
    }
}

#[test]
fn generated_gloves_are_optional_independent_and_animated_after_reopen() {
    let (folder, mut guide) = fixture("hands");
    let source = folder.join("art.png");
    let base = folder.join("base");
    generate(&source, &store(&folder, &guide), &base).unwrap();
    let rig = folder.join("hands");
    guide["gloves"] = json!({"left":[292,346],"right":[60,346],"width":50});
    generate(&source, &store(&folder, &guide), &rig).unwrap();
    assert_eq!(
        fs::read(base.join("neutral.png")).unwrap(),
        fs::read(rig.join("neutral.png")).unwrap()
    );

    let mut session = Session::new();
    let opened = session.handle_request(&json!({"op":"open","path":rig.join("portrait.inx")}));
    assert_eq!(opened["succeeded"], true);
    let snapshot = session.snapshot();
    let parameters = snapshot["model"]["param"].as_array().unwrap();
    // A portable Studio profile identifies the model by its bytes. A visually identical
    // deformation with a platform-dependent last digit still breaks profile reuse.
    let fingerprints = ["AngleX", "AngleY", "AngleZ", "WristL", "PinchR"].map(|key| {
        let axis = parameters.iter().find(|p| p["name"] == format!("Param{key}")).unwrap();
        crc32fast::hash(&serde_json::to_vec(&axis["bindings"]).unwrap())
    });
    assert_eq!(fingerprints, [0xcb31_762b, 0xe032_c9c0, 0x37a6_ff8e, 0x0f20_9db6, 0x245b_0883]);
    let id = |key: &str| parameters.iter().find(|p| p["name"] == format!("Param{key}")).unwrap()["uuid"].to_string();
    let mut values = json!({});
    for side in ["L", "R"] {
        values[id(&format!("Hand{side}Visible"))] = json!([1, 0]);
    }
    let output = folder.join("frame.png");
    let mut render = |values: &Value| {
        let result = session.handle_request(&json!({"op":"render","width":352,"height":512,
            "bounds":[-176,-256,176,256],"values":values,"path":output}));
        assert_eq!(result["succeeded"], true, "{result}");
        image::open(&output).unwrap().to_rgba8()
    };
    let open = render(&values);
    assert_ne!(open, image::open(rig.join("neutral.png")).unwrap().to_rgba8());
    for side in ["L", "R"] {
        for name in [
            "Thumb", "Index", "Middle", "Ring", "Little", "Pinch", "Arm", "Elbow", "Wrist",
        ] {
            let key = format!("{name}{side}");
            let mut pose = values.clone();
            pose[id(&key)] = json!([1, 0]);
            let image = render(&pose);
            assert_ne!(open, image, "{key}");
            let opposite = if side == "L" { 0 } else { 176 };
            assert_eq!(
                image::imageops::crop_imm(&open, opposite, 0, 176, 512).to_image(),
                image::imageops::crop_imm(&image, opposite, 0, 176, 512).to_image(),
                "{key}"
            );
        }
    }
    let at_peak = session.handle_request(&json!({"op":"animation.seek","name":"Wave","frame":24}));
    assert_eq!(at_peak["succeeded"], true, "{at_peak}");
    assert_eq!(at_peak["result"]["values"][id("HandLVisible")][0].as_f64(), Some(1.0));
    assert!(at_peak["result"]["values"][id("ArmL")][0].as_f64().unwrap() > 0.5);
}

#[test]
fn correction_images_travel_with_the_guide() {
    let (folder, mut guide) = fixture("edit");
    let mut image = RgbaImage::new(352, 512);
    for y in 88..104 {
        for x in 190..207 {
            image.put_pixel(x, y, Rgba([180, 0, 220, 255]));
        }
    }
    let replace = folder.join("patch.png");
    image.save(&replace).unwrap();
    guide["overlays"][0] = json!({"motion":"fixed","name":"Patch","maskPath":"patch.png"});
    guide["paints"] = json!({"Front.Patch":"patch.png"});
    let source = folder.join("art.png");
    let rig = folder.join("rig");
    generate(&source, &store(&folder, &guide), &rig).unwrap();
    fs::rename(replace, folder.join("previous.png")).unwrap();
    let second = folder.join("second");
    generate(&source, &rig.join("guide.json"), &second).unwrap();
    assert_eq!(fs::read_dir(rig.join("edits")).unwrap().count(), 1);
    let pixels = image::open(second.join("neutral.png")).unwrap().to_rgba8();
    assert_eq!(pixels.get_pixel(197, 92).0, [180, 0, 220, 255]);
    assert_eq!(pixels, image::open(rig.join("neutral.png")).unwrap().to_rgba8());
}

/// The example of the served guide, with a picture that has what the example marks.
#[test]
fn the_example_in_the_served_guide_makes_a_model() {
    let mut session = Session::new();
    let mut rpc = |method: &str, params: Value| {
        session.handle_mcp(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})).unwrap()["result"].clone()
    };
    let tools = rpc("tools/list", json!({}));
    let tool = tools["tools"].as_array().unwrap().iter().find(|tool| tool["name"] == "portrait_generate").unwrap();
    let uri = "resource://soul2d/guides/portrait";
    assert!(tool["description"].as_str().unwrap().contains(uri));
    assert!(rpc("resources/list", json!({}))["resources"].as_array().unwrap().iter().any(|entry| entry["uri"] == uri));
    let page = rpc("resources/read", json!({"uri":uri}))["contents"][0]["text"].as_str().unwrap().to_owned();
    let example = page.split("```json\n").nth(1).unwrap().split("```").next().unwrap();
    let guide: Value = serde_json::from_str(example).unwrap();
    for section in [&guide, &guide["eyes"][0], &guide["overlays"][0], &guide["gloves"]] {
        for field in section.as_object().unwrap().keys() {
            assert!(page.contains(&format!("`{field}`")) || page.contains(&format!("[].{field}`")), "{field} is not explained");
        }
    }

    let folder = std::env::temp_dir().join(format!("soul2d-portrait-example-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let folder = common::scratch(folder);
    let size = |i: usize| guide["size"][i].as_u64().unwrap() as u32;
    let near = |p: &Value, x: u32, y: u32, rx: f64, ry: f64| {
        let at = |i: usize| p[i].as_f64().unwrap();
        ((x as f64 - at(0)) / rx).powi(2) + ((y as f64 - at(1)) / ry).powi(2) <= 1.0
    };
    RgbaImage::from_fn(size(0), size(1), |x, y| {
        if guide["eyes"].as_array().unwrap().iter().any(|eye| near(&eye["iris"], x, y, 34.0, 26.0)) {
            Rgba([38, 28, 55, 255])
        } else if near(&guide["mouth"][1], x, y, 56.0, 3.0) {
            Rgba([150, 60, 60, 255])
        } else if y as f64 > guide["chin"][1].as_f64().unwrap() {
            Rgba([58, 136, 221, 255])
        } else {
            Rgba([233, 195, 151, 255])
        }
    })
    .save(folder.join("art.png"))
    .unwrap();
    let made = rpc("tools/call", json!({"name":"portrait_generate","arguments":{"path":folder.join("art.png"),
        "guidePath":store(&folder, &guide),"output":folder.join("rig")}}));
    assert_eq!(made["isError"], false, "{made}");
    let made = &made["structuredContent"];
    assert_eq!(made["animations"], json!([{"name":"Wave","length":90,"fps":30.0,"lanes":7}]));
    for (list, count, name) in
        [("layerNames", "layers", "Front.Hair.Left"), ("parameterNames", "parameters", "ParamEyeLOpen")]
    {
        let names = made[list].as_array().unwrap();
        assert_eq!(names.len() as u64, made[count].as_u64().unwrap());
        assert!(names.iter().any(|entry| entry == name), "{names:?}");
        assert!(page.contains(name) || list == "layerNames");
    }
}

#[test]
fn a_refused_guide_says_what_to_change_and_where_the_format_is() {
    let (folder, guide) = fixture("messages");
    let source = folder.join("art.png");
    let rig = folder.join("rig");
    for (path, value, texts) in [
        ("/size", json!([176, 256]), &["size must be [352, 512]"][..]),
        ("/eyes/0/rim/1/0", json!(80), &["eyes[0].rim (its left, top and right points)", "2 px"]),
        ("/eyes/1/iris/2", json!(90), &["eyes[1].iris", "radii must be 1 to 55"]),
        ("/chin/1", json!(200), &["chin", "below the middle of the mouth"]),
        ("/overlays/0/name", json!("1st"), &["overlays[0].name"]),
        ("/overlays/0/motion", json!("swing"), &["unknown variant `swing`", "`cloth`"]),
        ("/nose", json!([1, 2]), &["unknown field `nose`", "`chin`"]),
        ("/paints", json!({"Hed":"art.png"}), &["there is no layer Hed; this portrait has Head, "]),
        ("/gloves", json!({"left":[292,346],"right":[40,346],"width":60}),
            &["gloves.right: at width 60 the wrist must have x from 51 to 286", "y from 141 to 453"]),
        ("/gloves", json!({"left":[330,346],"right":[60,346],"width":50}),
            &["gloves.left: at width 50 the wrist must have x from 55 to 309", "a width of at most 25"]),
        ("/gloves", json!({"left":[292,346],"right":[60,346],"width":200}), &["at most 153 fits"]),
    ] {
        let mut bad = guide.clone();
        let (parent, key) = path.rsplit_once('/').unwrap();
        match (bad.pointer_mut(parent).unwrap(), key.parse::<usize>()) {
            (list, Ok(i)) => list[i] = value,
            (object, Err(_)) => object[key] = value,
        }
        let error = generate(&source, &store(&folder, &bad), &rig).unwrap_err();
        for text in texts.iter().chain(&["Invalid portrait guide. ", "resource://soul2d/guides/portrait"]) {
            assert!(error.contains(text), "{path}: {error}");
        }
        assert!(!rig.exists());
    }
    let mut session = Session::new();
    let plates = session.handle_request(&json!({"op":"portrait.generate","path":source,"guidePath":store(&folder,&guide),
        "output":rig,"plateLayers":["Hair.Side"]}));
    let error = plates["message"].as_str().unwrap();
    assert!(error.starts_with("Unknown layer Hair.Side in plateLayers; this portrait has Front.Side, "), "{error}");
    assert!(error.ends_with(" and 11 more"), "{error}");
}

#[test]
fn refuses_invalid_guides_before_publishing() {
    let (folder, guide) = fixture("errors");
    for (path, value) in [
        ("/eyes/1/iris/0", json!(121)),
        ("/mouth/0/0", json!(200)),
        ("/chin/0", json!(-1)),
        ("/size/1", json!(511)),
        ("/angles", json!([1, 2, 3])),
        ("/overlays/0/name", json!("=bad")),
        ("/overlays/0/outline", json!([[3, 1]])),
        ("/paints", json!({"Head":"../art.png"})),
        ("/paints", json!({"NoLayer":"art.png"})),
    ] {
        let mut bad = guide.clone();
        let (parent, key) = path.rsplit_once('/').unwrap();
        let target = bad.pointer_mut(parent).unwrap();
        if let Ok(i) = key.parse::<usize>() {
            target[i] = value;
        } else {
            target[key] = value;
        }
        let rig = folder.join("rig");
        assert!(
            generate(&folder.join("art.png"), &store(&folder, &bad), &rig).is_err(),
            "{path}"
        );
        assert!(!rig.exists());
    }
}

#[test]
fn generation_leaves_an_open_native_model_or_animation_alone() {
    let (folder, guide) = fixture("native");
    let source = folder.join("art.png");
    let guide_path = store(&folder, &guide);
    let can3 = folder.join("fixture.can3");
    let container = soul2d_core::caff::CaffDocument::parse(include_bytes!("fixtures/physics3-editor.cmo3")).unwrap();
    fs::write(
        &can3,
        container
            .replace_main_xml(include_bytes!("fixtures/can3-curve-editor.xml"))
            .unwrap(),
    )
    .unwrap();
    let mut session = Session::new();
    for (name, path) in [
        ("cmo", PathBuf::from("tests/fixtures/physics3-editor.cmo3")),
        ("can", can3),
    ] {
        let opened = session.handle_request(&json!({"op":"open","path":path}));
        assert_eq!(opened["succeeded"], true);
        let before = session.snapshot();
        let response = session.handle_request(&json!({"op":"portrait.generate","path":source,
            "guidePath":guide_path,"output":folder.join(name)}));
        assert_eq!(response["succeeded"], true, "{response}");
        assert!(folder.join(name).join("portrait.inx").is_file());
        assert_eq!(session.snapshot(), before);
    }
}
