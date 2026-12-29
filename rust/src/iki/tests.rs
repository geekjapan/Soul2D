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

fn triangle() -> Value {
    json!({"vertices":[-0.5,-0.25, 0.5,0, 0,0.5],"uvs":[0.0,0.75, 1.0,0.5, 0.5,0.0],"indices":[0,1,2]})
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
fn rejects_bad_references_meshes_and_external_texture_sources() {
    for (pointer, bad) in [
        ("/version", json!(2)),
        ("/canvas/width", json!(0)),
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
