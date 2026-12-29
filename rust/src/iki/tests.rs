use super::*;

fn input() -> Value {
    json!({
        "version":1, "name":"Eye", "canvas":{"width":256,"height":128},
        "parameters":[{"id":"ParamEyeLOpen","min":-1,"max":1,"default":0}],
        "parts":[{"id":"lid","width":40,"height":20,"color":[0.2,0.5,0.8,0.5],"order":1,
            "transform":{"x":10,"y":3,"scaleY":2,"rotation":90,"opacity":0.8},
            "bindings":[
                {"parameter":"ParamEyeLOpen","channel":"scaleY","from":-2,"to":1},
                {"parameter":"ParamEyeLOpen","channel":"translateY","from":0,"to":8},
                {"parameter":"ParamEyeLOpen","channel":"rotate","from":0,"to":90},
                {"parameter":"ParamEyeLOpen","channel":"opacity","from":0,"to":1}
            ]}]
    })
}

fn import(value: &Value) -> Result<ImportedModel, String> {
    import_iki(&serde_json::to_vec(value).unwrap())
}

fn open(source: &Value) -> crate::Session {
    let mut session = crate::Session::new();
    session.replace_import(import(source).unwrap(), None).unwrap();
    session
}

#[test]
fn generator_labels_survive_edits_without_forwarding_unknown_metadata() {
    let mut source = input();
    let generator = json!({"tool":"Example@1","rigger":"Rig@1.1","plugin":"🖌".repeat(64)});
    source["generator"] = generator.clone();
    let mut session = open(&source);
    let meta = &mut session.document.model["meta"];
    meta["name"] = json!("New title");
    meta["ikiGenerator"]["projectPath"] = json!("ignored");
    let back: Value = serde_json::from_slice(&session.export_iki().unwrap().bytes).unwrap();
    assert_eq!(back["name"], "New title");
    assert_eq!(back["generator"], generator);
    for bad in [
        json!(null),
        json!({}),
        json!({"tool":" "}),
        json!({"tool":"ok","plugin":null}),
        json!({"tool":"ok","rigger":"x\n"}),
        json!({"tool":"🖌".repeat(65)}),
        json!({"tool":"x\u{202e}y"}),
    ] {
        source["generator"] = bad;
        assert!(import(&source).is_err());
    }
}

#[test]
fn expression_blends_use_the_current_pose_and_export_the_edited_keys_and_names() {
    let mut source = input();
    source["parameters"] = json!([
        {"id":"ParamEyeLOpen","name":"Left lid","min":-1,"max":1,"default":0},
        {"id":"Lip","min":-1,"max":1,"default":0},
        {"id":"Brow","min":-1,"max":1,"default":0}
    ]);
    source["expressions"] = json!([{"id":"hello","description":"Greet","fadeIn":0.2,"fadeOut":0.4,
        "parameters":[{"parameter":"ParamEyeLOpen","value":0.5,"blend":"multiply"},
            {"parameter":"Lip","value":0.5},{"parameter":"Brow","value":0.125,"blend":"overwrite"}]}]);
    let mut session = open(&source);
    let name = "Expression / hello";
    let base = [(3, [0.75, 0.0]), (4, [-0.125, 0.0]), (5, [-1.0, 0.0])].into();
    let sample = crate::animation::sample(&session.document.model, name, 0.0, &base, false).unwrap();
    assert_eq!([3, 4, 5].map(|id| sample[&id][0]), [0.375, 0.375, 0.125]);
    let edited = session.handle_request(&json!({"op":"animation.key.set","name":name,
        "parameter":3,"axis":0,"frame":0,"value":0.875}));
    assert_eq!(edited["succeeded"], true, "{edited}");
    session.document.model["param"][0]["name"] = json!("Lid");
    let export = session.export_iki().unwrap();
    let back: Value = serde_json::from_slice(&export.bytes).unwrap();
    assert_eq!(export.report["expressions"], 1);
    assert!(export.report.get("notConverted").is_none());
    assert_eq!(back["parameters"][0]["name"], "Left lid");
    assert_eq!(back["expressions"][0]["fadeIn"], 0.2);
    assert_eq!(back["expressions"][0]["parameters"][0], json!({"parameter":"Lid","blend":"multiply","value":0.875}));
    source["expressions"][0]["parameters"][1]["parameter"] = json!("Brow");
    assert!(import(&source).is_err());
    source["expressions"][0]["parameters"][1]["parameter"] = json!("missing");
    assert!(import(&source).is_err());
}

#[test]
fn chains_follow_the_matrix_anchor_and_reject_feedback_through_ancestors() {
    let mut source = input();
    source["deformers"] = json!([
        {"id":"head","pivot":{"x":0,"y":0},"transform":{"x":0,"y":0,"rotation":90}},
        {"id":"pin","parent":"head","pivot":{"x":0,"y":0}}
    ]);
    source["physicsChains"] = json!([{
        "id":"earring","anchorDeformer":"pin","gravity":{"angle":0,"strength":10},
        "segments":[{"mass":1.0,"stiffness":0.0,"damping":0.0,"output":{"parameter":"ParamEyeLOpen","scale":1.0}}]
    }]);
    let mut session = open(&source);
    let step = json!({"op":"physics.step","dt":1.0/60.0});
    assert_eq!(session.handle_request(&step)["result"]["values"]["5"][0], 0.0);
    let delta = session.handle_request(&step)["result"]["values"]["5"][0].as_f64().unwrap();
    assert!((delta + (10_f64 / 3600.0).to_degrees()).abs() < 1e-7);
    session.document.model["nodes"]["children"][1]["children"][0]["name"] = json!("hook");
    let file = session.export_iki().unwrap();
    let back: Value = serde_json::from_slice(&file.bytes).unwrap();
    assert_eq!(back["physicsChains"][0]["anchorDeformer"], "hook");
    source["deformers"][0]["bindings"] = json!([{"parameter":"ParamEyeLOpen","channel":"rotate","from":0,"to":90}]);
    let reason = import(&source).err().unwrap();
    assert!(reason.contains("feeds back into its anchor"), "{reason}");
    source["physicsChains"][0]["anchorDeformer"] = json!("lid");
    assert!(import(&source).is_err());
}

#[test]
fn keyed_outputs_report_conflicts_and_only_opt_in_removes_complete_drivers() {
    let mut source = input();
    for id in ["Hair", "Tip", "Brow", "Lock"] {
        source["parameters"].as_array_mut().unwrap().push(json!({"id":id,"min":-20,"max":20,"default":0}));
    }
    let spring = |id| {
        json!({"id":id,"input":{"parameter":"ParamEyeLOpen","weight":1},
        "output":{"parameter":id,"scale":10},"mass":1,"stiffness":30,"damping":4})
    };
    let segment = |id| json!({"output":{"parameter":id,"scale":1},"mass":1,"stiffness":15,"damping":3});
    source["physics"] = json!([spring("Hair"), spring("Brow")]);
    source["deformers"] = json!([{"id":"Pin","pivot":{"x":0,"y":0}}]);
    source["physicsChains"] = json!([{"id":"Braid","anchorDeformer":"Pin","gravity":{"angle":-90,"strength":10},
        "segments":[segment("Lock"),segment("Tip")]}]);
    let curve = |id| json!({"parameter":id,"keys":[[0,0],[1,1]]});
    source["motions"] = json!({"Take":[{"description":"Take","duration":1,"curves":[curve("Hair"),curve("Tip")]}]});
    let session = open(&source);
    let normal = session.export_iki().unwrap();
    assert_eq!(normal.report["physicsOverrides"], json!(["Hair", "Tip"]));
    assert_eq!(normal.report["physics"], 2);
    assert!(session.export_iki_model(true).err().unwrap().contains("unkeyed outputs"));
    source["motions"]["Take"][0]["curves"].as_array_mut().unwrap().push(curve("Lock"));
    let session = open(&source);
    let preferred = session.export_iki_model(true).unwrap();
    assert_eq!(preferred.report["preferredKeys"], json!(["Hair", "Lock", "Tip"]));
    assert_eq!(preferred.report["notConverted"], json!({"physics":1,"physicsChains":1}));
    let back: Value = serde_json::from_slice(&preferred.bytes).unwrap();
    assert_eq!(back["physics"].as_array().unwrap().len(), 1);
    assert_eq!(back["physics"][0]["id"], "Brow");
    assert_eq!(back["physicsChains"], json!([]));
    assert_eq!(back["motions"]["Take"][0]["curves"].as_array().unwrap().len(), 3);
    assert_eq!(session.export_iki().unwrap().report["physicsChains"], 1);
}

#[test]
fn springs_seed_reset_and_keep_connections_across_renames() {
    let mut source = input();
    source["parameters"].as_array_mut().unwrap().push(json!({"id":"Sway","min":-20,"max":20,"default":1}));
    let rig = json!({"id":"hair","input":{"parameter":"ParamEyeLOpen","weight":1.0,"mode":"lag"},
        "output":{"parameter":"Sway","scale":10.0},"mass":1.0,"stiffness":60.0,"damping":4.0});
    source["physics"] = json!([rig]);
    let mut session = open(&source);
    let mut run = |req: Value| {
        let reply = session.handle_request(&req);
        assert_eq!(reply["succeeded"], true, "{reply}");
        reply["result"].clone()
    };
    let step = || json!({"op":"physics.step","dt":1.0/60.0});
    run(json!({"op":"value.set","id":3,"value":[-0.5,0]}));
    assert_eq!(run(step())["values"]["4"][0], 1.0);
    run(json!({"op":"value.set","id":3,"value":[0.5,0]}));
    let after = run(step())["values"]["4"][0].as_f64().unwrap();
    assert!((after - (1.0 - 10.0 * 59.0 / 60.0)).abs() < 1e-7);
    run(json!({"op":"physics.reset"}));
    assert_eq!(run(step())["values"]["4"][0], 1.0);
    session.document.model["param"][1]["name"] = json!("NewSway");
    let export = session.export_iki().unwrap();
    let back: Value = serde_json::from_slice(&export.bytes).unwrap();
    assert_eq!(back["physics"][0]["output"]["parameter"], "NewSway");
    assert_eq!(back["physics"][0]["input"], rig["input"]);
    assert_eq!(export.report["physics"], 1);
    source["physics"][0]["input"]["parameter"] = json!("Sway");
    assert!(import(&source).is_err());
    source["physics"] = json!([rig, rig]);
    assert!(import(&source).is_err());
    source["physics"] = json!([rig]);
    source["physics"][0]["mass"] = json!(0);
    assert!(import(&source).is_err());
}

#[test]
fn native_linear_clips_keep_the_last_frame_and_report_only_incompatible_tracks() {
    let mut session = open(&input());
    let take = json!({"length":5,"timestep":1.0/30.0,"lanes":[{"uuid":3,"target":0,
        "interpolation":"Linear","merge_mode":"Forced","keyframes":[
            {"frame":0,"value":-1.0},{"frame":4,"value":1.0}]}]});
    let mut audio = take.clone();
    audio["audio"] = json!([{"path":"/private/speech.wav"}]);
    let mut other = take.clone();
    other["lanes"][0]["interpolation"] = json!("Bezier");
    session.document.model["animations"] = json!({"Studio Take":audio,"Unrelated":other,"Idle":take});
    let reserved = session.export_iki().unwrap().report;
    assert_eq!(reserved["notConverted"]["animations"], 2);
    assert!(reserved["skippedAnimations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["name"] == "Idle" && s["reason"].as_str().unwrap().contains("reserved parameter")));
    session.document.model["param"][0]["name"] = json!("Lid");
    let file = session.export_iki().unwrap();
    assert_eq!(file.report["motions"], 1);
    assert_eq!(file.report["loops"], 1);
    assert_eq!(file.report["notConverted"], json!({"animations":1,"audioTracks":1}));
    assert_eq!(file.report["skippedAnimations"][0]["name"], "Unrelated");
    assert!(!String::from_utf8_lossy(&file.bytes).contains("private"));
    let back = import_iki(&file.bytes).unwrap().model;
    for title in ["Studio Take", "Loop / Idle"] {
        let dt = back["animations"][title]["timestep"].as_f64().unwrap();
        for i in 0..5 {
            let frame = f64::from(i) / 30.0 / dt;
            let sample = crate::animation::sample(&back, title, frame, &Default::default(), false).unwrap();
            assert!((sample[&3][0] - (f64::from(i) * 0.5 - 1.0)).abs() < 1e-6);
        }
    }
}

#[test]
fn retiming_a_motion_moves_keys_even_if_the_old_seconds_round_to_the_same_frame() {
    let mut source = input();
    source["motions"] = json!({"Close":[{"description":"Close","duration":1,"fadeIn":0,"fadeOut":0,
        "curves":[{"parameter":"ParamEyeLOpen","interpolation":"linear","keys":[[0,1],[0.37,0],[1,1]]}]}]});
    let mut session = open(&source);
    let reply = session.handle_request(&json!({"op":"animation.set","name":"Close","timestep":0.0101}));
    assert_eq!(reply["succeeded"], true, "{reply}");
    let model = &session.document.model;
    let dt = model["animations"]["Close"]["timestep"].as_f64().unwrap();
    let sample = crate::animation::sample(model, "Close", 37.0, &Default::default(), false).unwrap();
    assert_eq!(sample[&3][0], 0.0);
    let back: Value = serde_json::from_slice(&session.export_iki().unwrap().bytes).unwrap();
    let clip = &back["motions"]["Close"][0];
    assert_eq!(clip["curves"][0]["keys"][1][0], json!(37.0 * dt));
    assert_eq!(clip["duration"], json!(100.0 * dt));
}

#[test]
fn motion_variants_keep_original_seconds_and_export_edits_by_uuid() {
    let mut source = input();
    let first = json!({"description":"Close","duration":1.0,"fadeIn":0.1,"fadeOut":0.0,
        "curves":[{"parameter":"ParamEyeLOpen","interpolation":"linear","keys":[[0.0,1.0],[0.37,0.0],[1.0,1.0]]}]});
    let second = json!({"description":"Open","duration":0.9,
        "curves":[{"parameter":"ParamEyeLOpen","keys":[[0.0,0.0],[0.1234567,0.8],[0.9,1.0]]}]});
    source["motions"] = json!({"Blink":[first,second]});
    let mut session = open(&source);
    let clip = &session.document.model["animations"]["Blink"];
    let dt = clip["timestep"].as_f64().unwrap();
    let value = |t| {
        crate::animation::sample(&session.document.model, "Blink", t / dt, &Default::default(), false).unwrap()[&3][0]
    };
    assert!((value(0.185) - 0.5).abs() < 1e-6);
    assert!((value(0.05) - 0.5 * (1.0 - 0.05 / 0.37)).abs() < 1e-6);
    let edited = session.handle_request(&json!({"op":"animation.key.set","name":"Blink",
        "parameter":3,"axis":0,"frame":37,"value":0.25}));
    assert_eq!(edited["succeeded"], true, "{edited}");
    let step = session.document.model["animations"]["Blink [2]"]["timestep"].clone();
    let same = session.handle_request(&json!({"op":"animation.set","name":"Blink [2]","timestep":step}));
    assert_eq!(same["succeeded"], true, "{same}");
    let export = session.export_iki().unwrap();
    let back: Value = serde_json::from_slice(&export.bytes).unwrap();
    assert_eq!(export.report["motions"], 2);
    assert_eq!(back["motions"]["Blink"][0]["curves"][0]["keys"][1], json!([0.37, 0.25]));
    assert_eq!(back["motions"]["Blink"][1], second);
    assert!(import(&back).unwrap().model["animations"]["Blink [2]"].is_object());
}

#[test]
fn loops_enforce_procedural_channels_and_matching_curves_in_every_variant() {
    let mut source = input();
    source["parameters"] = json!([
        {"id":"ParamEyeLOpen","min":-1,"max":1,"default":0},
        {"id":"A","min":-1,"max":1,"default":0},
        {"id":"B","min":-1,"max":1,"default":0}
    ]);
    let clip = |id| json!({"description":"Sway","duration":1,"curves":[{"parameter":id,"keys":[[0,0],[0.5,1],[1,0]]}]});
    source["loops"] = json!({"Idle":[clip("ParamEyeLOpen")]});
    assert!(import(&source).is_err());
    source["loops"] = json!({"Idle":[clip("A"),clip("B")]});
    assert!(import(&source).is_err());
    source["loops"] = json!({"Idle":[clip("A"),clip("A")]});
    let session = open(&source);
    assert_eq!(session.export_iki().unwrap().report["loops"], 2);
    let sample =
        crate::animation::sample(&session.document.model, "Loop / Idle", 7.5, &Default::default(), false).unwrap();
    assert_eq!(sample[&4][0], 0.15625);
    source["motions"] = source.as_object_mut().unwrap().remove("loops").unwrap();
    assert!(import(&source).is_err());
}

#[test]
fn generated_names_leave_authored_mask_ids_and_chain_anchors_intact() {
    let mut source = input();
    let mut mask = source["parts"][0].clone();
    mask["id"] = json!("Root");
    mask["mesh"] = triangle();
    source["parts"].as_array_mut().unwrap().push(mask);
    source["parts"][0]["clip"] = json!({"masks":["Root"]});
    source["deformers"] = json!([{"id":"Root_","pivot":{"x":0,"y":0}}]);
    source["physicsChains"] = json!([{"id":"hair","anchorDeformer":"Root_","gravity":{"angle":-90,"strength":1},
        "segments":[{"mass":1,"stiffness":5,"damping":1,"output":{"parameter":"ParamEyeLOpen","scale":1}}]}]);
    let mut session = open(&source);
    assert_eq!(session.document.model["nodes"]["name"], "Root__");
    session.document.model["nodes"]["name"] = json!("Root");
    let result: Value = serde_json::from_slice(&session.export_iki().unwrap().bytes).unwrap();
    assert_eq!(result["parts"][1]["id"], "Root");
    assert_eq!(result["parts"][0]["clip"]["masks"][0], "Root");
    assert_eq!(result["deformers"][0]["id"], "Root_");
    assert_eq!(result["physicsChains"][0]["anchorDeformer"], "Root_");
}

#[test]
fn output_reflects_edits_and_does_not_grow_extra_containers() {
    let mut session = open(&input());
    let edit = session.handle_request(&json!({"op":"node.transform","id":2,"translation":[18,-11,0]}));
    assert_eq!(edit["succeeded"], true, "{edit}");
    for _ in 0..3 {
        let before = session.snapshot();
        let exported = session.export_iki().unwrap();
        assert_eq!(session.snapshot(), before);
        let model: Value = serde_json::from_slice(&exported.bytes).unwrap();
        assert_eq!(model["parts"][0]["transform"]["x"], 18.0);
        assert_eq!(model["parts"][0]["transform"]["y"], 11.0);
        assert_eq!(model["parts"][0]["transform"]["rotation"], 90.0);
        assert_eq!(model["canvas"]["height"], 128.0);
        assert_eq!(model["parameters"].as_array().unwrap().len(), 1);
        assert_eq!(model["deformers"], json!([]));
        assert!(model["textures"][0]["source"].as_str().unwrap().starts_with("data:image/png;base64,"));
        session = open(&model);
    }
}

#[test]
fn output_refuses_unrepresentable_edits_and_protected_metadata() {
    let mut session = open(&input());
    session.document.model["meta"]["licenseURL"] = json!("local-license");
    assert!(session.export_iki().err().unwrap().contains("rights"));
    session.document.model["meta"]["licenseURL"] = Value::Null;
    session.document.model["nodes"]["children"][0]["blend_mode"] = json!("Multiply");
    assert!(session.export_iki().err().unwrap().contains("Normal"));
    session.document.model["nodes"]["children"][0]["blend_mode"] = json!("Normal");
    session.document.model["param"][0]["bindings"][0]["interpolate_mode"] = json!("Cubic");
    assert!(session.export_iki().err().unwrap().contains("linear"));
}

fn triangle() -> Value {
    json!({"vertices":[-0.5,-0.25, 0.5,0, 0,0.5],"uvs":[0.0,0.75, 1.0,0.5, 0.5,0.0],"indices":[0,1,2]})
}

#[test]
fn independent_warps_share_the_union_of_stops_with_linear_transforms() {
    let mut source = input();
    let p = &mut source["parts"][0];
    p["mesh"] = triangle();
    p["warps"] = json!([{"parameter":"ParamEyeLOpen","keyforms":[
        {"value":-0.5,"offsets":[0,0,0,0,0,0]},
        {"value":0.5,"offsets":[0.5,0.25,0,0,0,0]}
    ]}]);
    let mut other = p.clone();
    other["id"] = json!("second");
    other["warps"][0]["keyforms"][0]["value"] = json!(0);
    source["parts"].as_array_mut().unwrap().push(other);
    let model = import(&source).unwrap().model;
    assert_eq!(model["param"][0]["axis_points"][0], json!([0.0, 0.25, 0.5, 0.75, 1.0]));
    let values = [(4, [0.25, 0.0])].into();
    let offsets = crate::evaluation::raster_deformations(&model, &values).unwrap();
    assert_eq!(offsets[&2][0], [15.0, -3.75]);
    assert_eq!(offsets[&3][0], [10.0, -2.5]);
    let posed = crate::evaluation::evaluate(&model, &values).unwrap();
    assert_eq!(posed["nodes"]["children"][0]["transform"]["trans"][1], -8.0);
    let end = crate::evaluation::raster_deformations(&model, &[(4, [1.0, 0.0])].into()).unwrap();
    assert_eq!(end[&2][0], [20.0, -5.0]);
    source["parts"][0]["warps"][0]["keyforms"][1]["value"] = json!(-0.5);
    assert!(import(&source).unwrap_err().contains("keyforms"));
}

#[test]
fn joint_warps_add_and_follow_the_two_source_parameters_in_row_major_order() {
    let mut source = input();
    source["parameters"].as_array_mut().unwrap().push(json!({"id":"Y","min":0,"max":4,"default":1}));
    let p = &mut source["parts"][0];
    p["mesh"] = triangle();
    let frames = [0, 1, 2, 4].map(|i| json!({"offsets":[i,i,0,0,0,0]}));
    let grid = json!({"parameter":"ParamEyeLOpen","parameterY":"Y","valuesX":[-1,1],
        "valuesY":[0,2],"keyforms2d":frames});
    p["warp2d"] = grid.clone();
    p["warps2d"] = json!([grid]);
    let model = import(&source).unwrap().model;
    assert_eq!(model["param"].as_array().unwrap().len(), 3);
    let sample =
        |x, y| crate::evaluation::raster_deformations(&model, &[(3, [x, 0.0]), (4, [y, 0.0])].into()).unwrap()[&2][0];
    assert_eq!(sample(1.0, 0.0), [80.0, -40.0]);
    assert_eq!(sample(-1.0, 4.0), [160.0, -80.0]);
    assert_eq!(sample(0.0, 1.0), [140.0, -70.0]);
    let file = open(&source).export_iki().unwrap();
    assert_eq!(file.report["parameters"], 2);
    let roundtrip = import_iki(&file.bytes).unwrap();
    let offsets =
        crate::evaluation::raster_deformations(&roundtrip.model, &[(3, [0.0, 0.0]), (4, [1.0, 0.0])].into()).unwrap();
    assert_eq!(offsets[&2][0], sample(0.0, 1.0));
    source["parameters"].as_array_mut().unwrap().push(json!({"id":"Iki XY 6","min":0,"max":1,"default":0}));
    let colliding = import(&source).unwrap().model;
    assert_eq!(colliding["param"][2]["name"], "Iki XY 6");
    assert_eq!(colliding["param"][3]["name"], "Iki XY 6_");
    source["parts"][0]["warp2d"]["keyforms2d"][2]["offsets"] = json!([]);
    assert!(import(&source).unwrap_err().contains("offsets"));
    source["parts"][0]["warp2d"]["parameterY"] = json!("ParamEyeLOpen");
    assert!(import(&source).unwrap_err().contains("different"));
}

#[test]
fn nested_deformers_move_a_rigid_child_without_stretching_it() {
    let mut source = input();
    let p = &mut source["parts"][0];
    p["transform"] = json!({"x":1,"y":0});
    p["deformer"] = json!("head");
    p["bindings"] = json!([]);
    source["deformers"] = json!([
        {"id":"head","parent":"body","pivot":{"x":0,"y":0}},
        {"id":"body","kind":"warp","grid":{"cols":1,"rows":1,"points":[-1,1,1,1,-1,-1,1,-1]},
            "warps":[{"parameter":"ParamEyeLOpen","keyforms":[
                {"value":0,"offsets":[0,0,0,0,0,0,0,0]},
                {"value":1,"offsets":[2,1,0,5,6,3,4,7]}
            ]}]}
    ]);
    let model = import(&source).unwrap().model;
    let values = [(5, [1.0, 0.0])].into();
    let posed = crate::evaluation::evaluate(&model, &values).unwrap();
    let offsets = crate::evaluation::raster_deformations(&model, &values).unwrap();
    let scene = crate::scene_deform::evaluate(&posed, &offsets).unwrap();
    let matrix = scene.world_matrices[&2];
    // The grid doubles, rotates 90 degrees and translates by (3,4). The head keeps its own scale.
    for (x, expected_y) in [(0.0, -5.0), (1.0, -6.0)] {
        let [px, py, _] = crate::bone_deform::transform_point(matrix, [x, 0.0, 0.0]).unwrap();
        assert!((px - 3.0).abs() < 1e-9 && (py - expected_y).abs() < 1e-9, "{px}, {py}");
    }
    let mut bad = source.clone();
    bad["deformers"][0]["pivot"]["x"] = json!(2);
    assert!(import(&bad).unwrap_err().contains("outside"));
    bad["deformers"][1]["parent"] = json!("head");
    assert!(import(&bad).unwrap_err().contains("cyclic"));
    bad["deformers"][1]["parent"] = json!("dangling");
    assert!(import(&bad).unwrap_err().contains("unknown"));
    let file = open(&source).export_iki().unwrap();
    assert_eq!(file.report["deformers"], 2);
    let roundtrip = import_iki(&file.bytes).unwrap();
    let posed = crate::evaluation::evaluate(&roundtrip.model, &values).unwrap();
    let offsets = crate::evaluation::raster_deformations(&roundtrip.model, &values).unwrap();
    assert_eq!(crate::scene_deform::evaluate(&posed, &offsets).unwrap().world_matrices[&2], matrix);
    source["deformers"][1]["grid"]["points"][2] = json!(-1);
    assert!(import(&source).unwrap_err().contains("grid axes"));
}

#[test]
fn grid_samples_the_moving_mesh_and_clamps_outside_vertices_even_at_rest() {
    let mut source = input();
    let p = &mut source["parts"][0];
    p["transform"] = json!({"x":0,"y":0});
    p["bindings"] = json!([]);
    p["mesh"] = triangle();
    p["deformer"] = json!("lattice");
    p["warps"] = json!([{"parameter":"ParamEyeLOpen","keyforms":[
        {"value":0,"offsets":[0.5,0,0,0,0,0]}
    ]}]);
    source["deformers"] = json!([
        {"id":"lattice","kind":"warp","grid":{"cols":1,"rows":1,"points":[-10,10,10,10,-10,-10,10,-10]}}
    ]);
    let model = import(&source).unwrap().model;
    let offsets = crate::evaluation::raster_deformations(&model, &Default::default()).unwrap();
    let scene = crate::scene_deform::evaluate(&model, &offsets).unwrap();
    assert_eq!(scene.local_offsets[&2], [[20.0, 0.0], [-10.0, 0.0], [0.0, 0.0]]);
}

#[test]
fn shared_scale_axes_sum_independent_offsets_and_reject_mixed_native_products() {
    let mut source = input();
    source["parameters"].as_array_mut().unwrap().push(json!({"id":"Squint","min":0,"max":1,"default":0}));
    source["parts"][0]["bindings"]
        .as_array_mut()
        .unwrap()
        .push(json!({"parameter":"Squint","channel":"scaleY","from":0,"to":-1}));
    let mut session = open(&source);
    let check = |model: &Value| {
        for (eye, squint, expected) in [(-1.0, 0.0, 0.0), (0.0, 0.5, 1.0), (-1.0, 0.5, -0.5), (1.0, 0.25, 2.75)] {
            let values = [(3, [eye, 0.0]), (4, [squint, 0.0])].into();
            let result = crate::evaluation::evaluate(model, &values).unwrap();
            assert_eq!(result["nodes"]["children"][0]["transform"]["scale"][1], expected);
        }
    };
    check(&session.document.model);
    let copy = import_iki(&session.export_iki().unwrap().bytes).unwrap();
    check(&copy.model);
    session.document.model["param"][1]["bindings"][0]["ikiAddScale"] = json!(false);
    assert!(session.export_iki().err().unwrap().contains("multiply multiple"));
}

#[test]
fn pose_controls_are_editable_in_inx_units() {
    let puppet = import(&input()).unwrap();
    assert_eq!(puppet.textures.len(), 1);
    assert!(puppet.report.is_empty());
    let model = &puppet.model;
    let node = &model["nodes"]["children"][0];
    assert_eq!(node["mesh"]["verts"], json!([-20.0, 10.0, 20.0, 10.0, -20.0, -10.0, 20.0, -10.0]));
    assert_eq!(node["tint"], json!([0.2, 0.5, 0.8]));
    assert_eq!(node["zsort"], -1.0);
    assert_eq!(model["param"][0]["name"], "ParamEyeLOpen");
    let id = model["param"][0]["uuid"].as_u64().unwrap() as u32;
    let posed = crate::evaluation::evaluate(model, &[(id, [0.0, 0.0])].into()).unwrap();
    let part = &posed["nodes"]["children"][0];
    assert_eq!(part["transform"]["trans"], json!([10.0, -7.0, 0.0]));
    assert_eq!(part["transform"]["scale"], json!([1.0, 1.5]));
    assert_eq!(part["transform"]["rot"][2], -135_f64.to_radians());
    assert_eq!(part["opacity"], 0.2);
}

#[test]
fn repeated_exports_preserve_premultiplied_color_at_every_alpha_level() {
    let mut source = input();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_fn(256, 1, |x, _| image::Rgba([65, 163, 251, x as u8]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    source["textures"] = json!([{"source":format!("data:image/png;base64,{}", STANDARD.encode(png.into_inner()))}]);
    source["parts"][0]["texture"] = json!({"index":0,"uv":{"x":0,"y":0,"width":1,"height":1}});
    let pixels = |m: &Value| image::load_from_memory(&import(m).unwrap().textures[0].data).unwrap().to_rgba8();
    let expected = pixels(&source);
    for _ in 0..3 {
        source = serde_json::from_slice(&open(&source).export_iki().unwrap().bytes).unwrap();
        assert_eq!(pixels(&source), expected);
    }
}

#[test]
fn occlusion_requires_valid_sources_stops_and_independent_controls() {
    let mut source = input();
    let mut other = source["parts"][0].clone();
    other["id"] = json!("cover");
    other["mesh"] = triangle();
    source["parts"].as_array_mut().unwrap().push(other);
    source["parts"][0]["occlusion"] = json!({"by":["cover"],"parameter":"ParamEyeLOpen",
        "stops":[{"value":-1,"amount":0},{"value":0,"amount":0.8}]});
    let mut session = open(&source);
    session.document.model["param"][0]["name"] = json!("Gaze");
    session.document.model["nodes"]["children"][1]["name"] = json!("Fringe");
    let out: Value = serde_json::from_slice(&session.export_iki().unwrap().bytes).unwrap();
    assert_eq!(out["parts"][0]["occlusion"]["parameter"], "Gaze");
    assert_eq!(out["parts"][0]["occlusion"]["by"], json!(["Fringe"]));
    for (key, bad) in [
        ("by", json!(["lid"])),
        ("by", json!(["cover", "cover"])),
        ("by", json!([])),
        ("stops", json!([{"value":0,"amount":0},{"value":0,"amount":1}])),
        ("stops", json!([{"value":0,"amount":1.1}])),
        ("parameter", json!("Unknown")),
    ] {
        let mut invalid = source.clone();
        invalid["parts"][0]["occlusion"][key] = bad;
        assert!(import(&invalid).is_err());
    }
    source["parameters"].as_array_mut().unwrap().push(json!({"id":"Input","min":0,"max":1,"default":0}));
    source["physics"] = json!([{"id":"hair","input":{"parameter":"Input","weight":1},
        "output":{"parameter":"ParamEyeLOpen","scale":1},"mass":1,"stiffness":2,"damping":1}]);
    assert!(import(&source).is_err());
}

#[test]
fn atlas_uvs_and_alpha_are_converted_once_and_clips_resolve_forward() {
    let mut source = input();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 64, 32, 128]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    source["textures"] = json!([{"source":format!("data:image/png;base64,{}", STANDARD.encode(png.into_inner()))}]);
    let part = &mut source["parts"][0];
    part["texture"] = json!({"index":0, "uv":{"x":0.5,"y":0,"width":0.5,"height":1}});
    let mut mask = part.clone();
    mask["id"] = json!("mask");
    mask["mesh"] = triangle();
    part["clip"] = json!({"masks":["mask"]});
    source["parts"].as_array_mut().unwrap().push(mask);
    let puppet = import(&source).unwrap();
    assert_eq!(puppet.textures.len(), 1);
    let pixels = image::load_from_memory(&puppet.textures[0].data).unwrap().to_rgba8();
    assert_eq!(pixels.get_pixel(0, 0).0, [128, 32, 16, 128]);
    let parts = &puppet.model["nodes"]["children"];
    assert_eq!(parts[0]["mesh"]["uvs"], json!([0.5, 1.0, 1.0, 1.0, 0.5, 0.0, 1.0, 0.0]));
    assert_eq!(parts[0]["masks"][0]["source"], parts[1]["uuid"]);
    assert_eq!(parts[1]["mesh"]["verts"], json!([-20.0, 5.0, 20.0, -0.0, 0.0, -10.0]));
    assert_eq!(parts[1]["mesh"]["uvs"], triangle()["uvs"]);
}

#[test]
fn scaled_mesh_and_binding_coordinates_must_remain_finite_after_conversion() {
    let mut source = input();
    let part = &mut source["parts"][0];
    part["mesh"] = triangle();
    part["width"] = json!(1e200);
    part["mesh"]["vertices"][0] = json!(1e130);
    assert!(import(&source).unwrap_err().contains("numeric range"));
    let part = &mut source["parts"][0];
    part["width"] = json!(40);
    part["mesh"] = triangle();
    part["warps"] = json!([{"parameter":"ParamEyeLOpen","keyforms":[{"value":0,
        "offsets":[1e308,0,0,0,0,0]}]}]);
    assert!(import(&source).unwrap_err().contains("numeric range"));
    source["parts"][0]["warps"][0]["keyforms"][0]["offsets"][0] = json!(0.25);
    assert!(import(&source).is_ok());
}

#[test]
fn rejects_bad_references_meshes_and_external_texture_sources() {
    for (pointer, bad) in [
        ("/version", json!(2)),
        ("/name", json!("")),
        ("/canvas/width", json!(0)),
        ("/canvas/height", json!(1e60)),
        ("/parts/0/transform/x", json!(1e42)),
        ("/parameters/0/max", json!(-1)),
        ("/parts/0/bindings/0/parameter", json!("missing")),
        ("/parts/0/bindings/0/channel", json!("typo")),
        ("/parts/0/mesh/indices/2", json!(3)),
        ("/parts/0/mesh/uvs/0", json!(1.1)),
    ] {
        let mut source = input();
        source["parts"][0]["mesh"] = triangle();
        *source.pointer_mut(pointer).unwrap() = bad;
        assert!(import(&source).is_err(), "{pointer}");
    }
    let mut source = input();
    source["parts"][0]["clip"] = json!({"masks":["lid"]});
    assert!(import(&source).unwrap_err().contains("mask"));
    for uri in ["file:///tmp/image.png", "https://example.invalid/texture", "data:image/png;base64,AA=="] {
        let mut source = input();
        source["textures"] = json!([{"source":uri}]);
        assert!(import(&source).is_err());
    }
}
