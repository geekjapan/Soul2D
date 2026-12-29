use crate::{error, evaluation, required_quad, Session};
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};

mod mix;
mod props;

const MAX_LINE: u64 = 256 * 1024;

struct Performer {
    session: Session,
    cache: evaluation::DeformCache,
    posed: Option<Value>,
    props: props::Assets,
}

impl Performer {
    fn render(&mut self, request: &Value) -> Result<(Value, Vec<u8>), String> {
        let side = request["width"]
            .as_u64()
            .filter(|n| (1..=1080).contains(n))
            .ok_or("Invalid Studio frame size")? as u32;
        if request["height"].as_u64() != Some(u64::from(side)) {
            return Err("Studio renders square layers".into());
        }
        let bounds = required_quad(request, "bounds")?;
        let sections = self
            .session
            .document
            .inx_sections()
            .ok_or("Studio requires INX or INP")?;
        let cache = Some(&mut self.cache);
        let posed = self.posed.take();
        let evaluate = |model: &Value, values: &_| {
            let mut posed = match posed {
                Some(posed) => evaluation::evaluate_nodes_again(model, values, posed)?,
                None => evaluation::evaluate_nodes(model, values)?,
            };
            if let Some(visibility) = request.get("visibility") {
                let changes = visibility
                    .as_object()
                    .filter(|v| v.len() <= 256)
                    .ok_or("Invalid Studio outfit")?;
                for (key, enabled) in changes {
                    let id = key.parse().map_err(|_| "Invalid outfit node")?;
                    let part = crate::nodes::find_node_mut(&mut posed, id).ok_or("Unknown outfit node")?;
                    part["enabled"] = Value::Bool(enabled.as_bool().ok_or("Invalid visibility")?);
                }
            }
            Ok(posed)
        };
        let mut reply = json!({"succeeded":true,"result":{}});
        let (model, geometry) = if let Some(layers) = request.get("layers") {
            let live = request["values"]
                .as_object()
                .ok_or("Studio layers require explicit values")?;
            let mut pose = mix::sample(
                &self.session.document.model,
                self.session.request_values(request)?,
                layers,
            )?;
            if let Some(request) = request.get("dynamics") {
                reply["result"]["dynamics"] = pose.advance(&self.session.document.model, request)?;
            }
            let scene =
                self.session
                    .pose_scene_with_values(request, evaluate, cache, &pose.values, Some(&pose.forms))?;
            // Journal live controls, keyed targets and simulated outputs without unrelated defaults.
            pose.targets
                .extend(live.keys().filter_map(|key| key.parse::<u32>().ok()));
            pose.values.retain(|id, _| pose.targets.contains(id));
            reply["result"]["values"] = crate::values_json(&pose.values);
            scene
        } else {
            self.session.pose_scene(request, evaluate, cache)?
        };
        let ambient = self.session.scene_ambient.map(|c| c as f32);
        let mut pixels = self
            .session
            .inx_preview
            .render_rgba(&model, &geometry, &sections, [side; 2], bounds, ambient)?;
        if request.get("props").is_some() {
            self.props.paint(&mut pixels, &model, &geometry, request)?;
        }
        self.posed = Some(model);
        reply["result"]["bytes"] = json!(pixels.len());
        Ok((reply, pixels))
    }

    fn run(&mut self, request: &Value) -> (Value, Vec<u8>) {
        let response = match request["op"].as_str() {
            Some("render") => match self.render(request) {
                Ok(rendered) => return rendered,
                Err(reason) => error(&reason),
            },
            Some("open" | "import.iki") => {
                self.cache = evaluation::DeformCache::default();
                self.posed = None;
                self.props = props::Assets::default();
                self.session.handle_request(request)
            }
            Some("bounds" | "animation.seek" | "animation.reset") => self.session.handle_request(request),
            _ => error("Unsupported Studio operation"),
        };
        (response, Vec::new())
    }
}

fn upload(actor: &mut Performer, request: &Value, input: &mut impl Read) -> io::Result<Value> {
    let dimension = |key: &str| {
        request[key]
            .as_u64()
            .filter(|n| (1..=1024).contains(n))
            .map(|n| n as u32)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid Studio prop size"))
    };
    let (w, h) = (dimension("width")?, dimension("height")?);
    let mut pixels = vec![0; (w * h * 4) as usize];
    input.read_exact(&mut pixels)?;
    let Some(slot) = request["slot"].as_u64().filter(|n| *n < 8) else {
        return Ok(error("Invalid prop slot"));
    };
    Ok(match actor.props.put(slot as usize, w, h, pixels) {
        Ok(()) => json!({"succeeded":true,"result":{}}),
        Err(reason) => error(&reason),
    })
}

/// Prop uploads and render replies append exactly width × height straight RGBA pixels to a JSON line.
pub fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    let mut actor = Performer {
        session: Session::new(),
        cache: Default::default(),
        posed: None,
        props: Default::default(),
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if !line.ends_with(b"\n") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Oversize or incomplete Studio request",
            ));
        }
        let (response, pixels) = match serde_json::from_slice::<Value>(&line) {
            Ok(request) if request["op"] == "asset" => (upload(&mut actor, &request, &mut input)?, Vec::new()),
            Ok(request) => actor.run(&request),
            Err(_) => (error("Invalid Studio request"), Vec::new()),
        };
        writeln!(output, "{response}")?;
        output.write_all(&pixels)?;
        output.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, TextureBlob};
    use image::ImageEncoder;

    fn animated_actor() -> (Performer, Value) {
        let mut model = crate::empty_model();
        model["nodes"]["children"] = json!([{
            "uuid":9, "name":"Triangle", "type":"Part", "enabled":true, "zsort":0,
            "textures":[0, u32::MAX, u32::MAX],
            "transform":{"trans":[0,0,0],"rot":[0,0,0],"scale":[2,2]},
            "mesh":{"verts":[0,0, 1,0, 0,1], "uvs":[0,0, 1,0, 0,1], "indices":[0,1,2], "origin":[0,0]}
        }]);
        model["param"] = json!([
            {"uuid":17, "is_vec2":true, "min":[0,-1], "max":[1,1], "defaults":[0.25,0], "axis_points":[[0,1],[0,1]],
             "bindings":[{"node":9, "param_name":"transform.t.x", "interpolate_mode":"Linear",
                          "values":[[0,0],[2,2]], "isSet":[[true,true],[true,true]]}]},
            {"uuid":18, "is_vec2":false, "min":[0,0], "max":[1,0], "defaults":[0,0], "axis_points":[[0,1],[0]]}
        ]);
        model["animations"]["Wave"] = json!({
            "length":5, "timestep":0.1, "lanes":[
                {"uuid":17,"target":0,"interpolation":"Linear",
                 "keyframes":[{"frame":0,"value":0},{"frame":4,"value":1}]},
                {"uuid":17,"target":1,"keyframes":[{"frame":0,"value":0.875}]},
                {"uuid":18,"target":0,"keyframes":[]}
            ],
            "formTime":{"keyframes":[{"frame":0,"value":0},{"frame":4,"value":2}]},
            "forms":[
                {"node":9,"mode":1,"keys":[{"frame":0,"offsets":[[0,0],[0,0],[0,0]]},
                                          {"frame":4,"offsets":[[0.5,0],[0.5,0],[0.5,0]]}]},
                {"node":9,"mode":2,"keys":[{"frame":0,"offsets":[[0,0],[0,0],[0,0]]},
                                          {"frame":4,"offsets":[[0,1],[0,1],[0,1]]}]}
            ]
        });
        model["animations"]["Nudge"] = json!({
            "length":1, "timestep":0.1, "lanes":[
                {"uuid":17,"target":0,"merge_mode":"Additive","keyframes":[{"frame":0,"value":0.75}]}
            ]
        });
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[10, 20, 30, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        let mut doc = Document::new(model);
        doc.set_inx_sections(
            doc.sections_with_textures(vec![TextureBlob { tag: 0, data: png }])
                .unwrap(),
        );
        let actor = Performer {
            session: Session::from_document(doc, 0, None, None),
            cache: Default::default(),
            posed: None,
            props: Default::default(),
        };
        let draw = json!({"op":"render","width":48,"height":48,"bounds":[0,0,6,6],
                          "values":{"17":[0.5,-0.5],"18":[0.75,0.0]}});
        (actor, draw)
    }

    #[test]
    fn iki_performer_replaces_cached_geometry_and_obeys_live_values() {
        let (mut actor, draw) = animated_actor();
        actor.render(&draw).unwrap();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/eye.iki");
        let (opened, _) = actor.run(&json!({"op":"import.iki","path":path}));
        assert_eq!(opened["succeeded"], true, "{opened}");
        assert!(actor.posed.is_none());
        let param = &opened["result"]["model"]["param"][0];
        assert_eq!(param["name"], "ParamEyeLOpen");
        let id = param["uuid"].to_string();
        let mut coverage = |value| {
            let request = json!({"op":"render","width":128,"height":128,"bounds":[-64,-64,64,64],
                "values":{(id.clone()):[value,0]}});
            actor.render(&request).unwrap().1.chunks_exact(4).filter(|p|p[3]>127).count()
        };
        let open = coverage(1.0);
        assert!(open > 1000);
        assert!(coverage(0.25) < open/2);
        assert_eq!(coverage(1.0),open);
    }

    #[test]
    fn iki_layers_blend_expressions_and_motion_fades_over_the_incoming_pose() {
        let mut source: Value = serde_json::from_str(include_str!("../tests/fixtures/eye.iki")).unwrap();
        source["expressions"] = json!([{"id":"half", "description":"Half open",
            "parameters":[{"parameter":"ParamEyeLOpen", "value":0.5, "blend":"multiply"}]}]);
        source["motions"] = json!({"Close":[{"description":"Close eyes", "duration":1, "fadeIn":0.2,
            "curves":[{"parameter":"ParamEyeLOpen","keys":[[0,0],[1,0]]}]}]});
        let model = crate::iki::import_iki(&serde_json::to_vec(&source).unwrap()).unwrap().model;
        let id = model["param"][0]["uuid"].as_u64().unwrap() as u32;
        let render = |layers| mix::sample(&model, [(id, [0.75, 0.0])].into(), &layers).unwrap().values[&id][0];
        let mut half = json!({"clip":"Expression / half", "frame":0, "weight":1, "mode":"replace",
            "targets":[format!("{id}:0")]});
        let mut close = half.clone();
        close["clip"] = json!("Close");
        close["frame"] = json!(0.1 / model["animations"]["Close"]["timestep"].as_f64().unwrap());
        assert_eq!(render(json!([half])), 0.375);
        assert_eq!(render(json!([close])), 0.375);
        assert_eq!(render(json!([half, close])), 0.1875);
        half["weight"] = json!(0.5);
        assert_eq!(render(json!([half])), 0.5625);
        half["mode"] = json!("add");
        assert_eq!(render(json!([half])), 0.5);
    }

    #[test]
    fn iki_dynamics_travel_with_the_frame_and_respect_keyed_take_outputs() {
        let mut source: Value = serde_json::from_str(include_str!("../tests/fixtures/eye.iki")).unwrap();
        source["parameters"].as_array_mut().unwrap().push(json!({"id":"Hair","min":-10,"max":10,"default":0}));
        source["physics"] = json!([{"id":"hair", "input":{"parameter":"ParamEyeLOpen","weight":1,"mode":"lag"},
            "output":{"parameter":"Hair","scale":10},"mass":1,"stiffness":60,"damping":4}]);
        source["expressions"] = json!([{"id":"pin", "description":"Pin hair",
            "parameters":[{"parameter":"Hair","value":-2,"blend":"overwrite"}]}]);
        let model = crate::iki::import_iki(&serde_json::to_vec(&source).unwrap()).unwrap().model;
        let pose = |open, layers| mix::sample(&model, [(3, [open, 0.0]), (4, [0.0, 0.0])].into(), &layers).unwrap();
        let mut seed = pose(1.0, json!([]));
        let state = seed.advance(&model, &json!({"dt":0.0})).unwrap();
        assert_eq!(seed.values[&4][0], 0.0);
        let request = json!({"dt":1.0/60.0,"state":state});
        let mut moving = pose(0.0, json!([]));
        let next = moving.advance(&model, &request).unwrap();
        assert!((moving.values[&4][0] - 10.0 * 59.0 / 60.0).abs() < 1e-7);
        assert!(moving.targets.contains(&4));
        let mut pinned = pose(0.0, json!([{"clip":"Expression / pin","frame":0,
            "weight":1,"mode":"replace","targets":["4:0"]}]));
        assert_eq!(pinned.advance(&model, &request).unwrap(), next);
        assert_eq!(pinned.values[&4][0], -2.0);
        assert!(seed.advance(&model, &json!({"dt":-1})).is_err());
        assert!(seed.advance(&model, &json!({"dt":0,"state":false})).is_err());
    }

    #[test]
    fn visibility_and_rgba_attachments_are_local_to_the_requested_frame() {
        let (mut actor, draw) = animated_actor();
        let original = actor.render(&draw).unwrap().1;
        assert!(original.iter().any(|v| *v != 0));
        let mut hidden = draw.clone();
        hidden["visibility"] = json!({"9":false});
        assert!(actor.render(&hidden).unwrap().1.iter().all(|v| *v == 0));
        let header = json!({"width":1,"height":1,"slot":0});
        assert_eq!(
            upload(&mut actor, &header, &mut &[8, 60, 190, 255][..]).unwrap()["succeeded"],
            true
        );
        hidden["props"] = json!([{"slot":0,"x":0.0,"y":0.0,"size":0.5,"angle":0,"node":null,
            "opacity":1.0,"behind":true}]);
        hidden["zoom"] = json!(1);
        let painted = actor.render(&hidden).unwrap().1;
        let offset = 4 * (24 * 48 + 24);
        assert_eq!(&painted[offset..offset + 4], &[8, 60, 190, 255]);
        assert_eq!(actor.render(&draw).unwrap().1, original);
        hidden["visibility"] = json!({"90000":true});
        assert!(actor.render(&hidden).is_err());
        assert!(upload(&mut actor, &header, &mut &[0; 3][..]).is_err());
        assert!(upload(
            &mut actor,
            &json!({"slot":0,"width":1025,"height":64}),
            &mut io::empty()
        )
        .is_err());
    }

    #[test]
    fn mix_records_only_selected_changes_and_renders_the_same_pose() {
        let (mut actor, base) = animated_actor();
        let mut draw = base.clone();
        let mut replace = json!({"clip":"Wave","frame":0,"weight":1,"mode":"replace","targets":["17:0"]});
        let mut expected = base.clone();
        for (frame, value) in [(-1.0, 0.0), (1.5, 0.375), (20.0, 1.0)] {
            replace["frame"] = json!(frame);
            draw["layers"] = json!([replace]);
            expected["values"]["17"][0] = json!(value);
            let (reply, pixels) = actor.run(&draw);
            assert_eq!(reply["result"]["values"], expected["values"], "{reply}");
            assert_eq!(reply["result"]["bytes"], 48 * 48 * 4);
            assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] != 0));
            assert_eq!(pixels, actor.run(&expected).1);
        }

        let half = json!({"clip":"Wave","frame":0,"weight":0.5,"mode":"replace","targets":["17:0"]});
        let add = json!({"clip":"Nudge","frame":0,"weight":0.5,"mode":"add","targets":["17:0"]});
        let down = json!({"clip":"Wave","frame":0,"weight":1,"mode":"add","targets":["17:0"]});
        for (layers, value) in [
            (json!([]), 0.5), (json!([half,add]), 0.625), (json!([add,half]), 0.4375),
            (json!([add,add,half,half]), 0.25), (json!([down,down,down]), 0.0),
        ] {
            draw["layers"] = layers;
            assert_eq!(actor.run(&draw).0["result"]["values"]["17"], json!([value, -0.5]));
        }
    }

    #[test]
    fn a_form_cue_does_not_add_unmapped_parameters_to_the_take() {
        let (mut actor, mut draw) = animated_actor();
        draw["values"] = json!({});
        draw["layers"] = json!([{"clip":"Wave","frame":4,"weight":1,"mode":"replace","nodes":[9]}]);
        let (reply, posed) = actor.run(&draw);
        assert_eq!(reply["result"]["values"], json!({}), "{reply}");
        assert!(!posed.is_empty());
        draw["layers"][0]["targets"] = json!(["17:0"]);
        let (reply, _) = actor.run(&draw);
        assert_eq!(reply["result"]["values"].as_object().unwrap().len(), 1);
        assert_eq!(reply["result"]["values"]["17"][0], 1.0);
        draw["values"] = json!({"18":[0.75,0.0]});
        let (reply, _) = actor.run(&draw);
        assert_eq!(reply["result"]["values"]["17"][0], 1.0);
        assert_eq!(reply["result"]["values"]["18"], draw["values"]["18"]);
    }

    #[test]
    fn local_and_world_forms_mix_at_the_remapped_time_without_changing_the_preview() {
        let (mut actor, base) = animated_actor();
        let seek = json!({"op":"animation.seek","name":"Wave","frame":4});
        assert_eq!(actor.run(&seek).0["succeeded"], true);
        let before = actor.session.snapshot();
        let mut legacy = base.clone();
        legacy.as_object_mut().unwrap().remove("values");
        let preview = actor.run(&legacy);
        assert!(preview.0["result"].get("values").is_none());

        let mut draw = base.clone();
        let full = json!({"clip":"Wave","frame":4,"weight":1,"mode":"replace","nodes":[9]});
        let half = json!({"clip":"Wave","frame":0,"weight":0.5,"mode":"replace","nodes":[9]});
        let add = json!({"clip":"Wave","frame":4,"weight":0.5,"mode":"add","nodes":[9]});
        draw["layers"] = json!([full,half,add]);
        let (reply, pixels) = actor.run(&draw);
        assert_eq!(reply["result"]["values"], base["values"], "{reply}");
        assert_ne!(pixels, actor.run(&base).1);
        // At form frame 2, the local X offset scales by two and the world Y offset stays at 0.5.
        let mut expected = base.clone();
        expected["deformations"] = json!({"9":[[0.25,0.25],[0.25,0.25],[0.25,0.25]]});
        assert_eq!(pixels, actor.run(&expected).1);

        draw["layers"] = json!([full]);
        draw["layers"][0]["targets"] = json!(["17:0","17:1"]);
        assert_eq!(actor.run(&draw).1, preview.1);
        draw["layers"][0]["weight"] = json!(0);
        assert_eq!(actor.run(&draw).1, actor.run(&base).1);
        assert_eq!(actor.session.snapshot(), before);
        assert_eq!(actor.run(&legacy), preview);
    }

    #[test]
    fn bad_mix_rejects_the_whole_frame_and_leaves_the_actor_ready() {
        let (mut actor, base) = animated_actor();
        let before = actor.session.snapshot();
        let original = actor.run(&base);
        let mut draw = base.clone();
        let valid = json!({"clip":"Wave","frame":4,"weight":1,"mode":"add","targets":["17:0"]});
        for (field, bad) in [
            ("clip",json!("absent")), ("weight",json!(-0.1)), ("weight",json!(1.1)), ("mode",json!("mix")),
            ("frame",json!("4")), ("targets",json!([])), ("targets",json!(["18:0"])), ("targets",json!(["17:2"])),
            ("nodes",json!([1])), ("nodes",json!([9,123])), ("mode",json!({"add":null})),
        ] {
            let mut invalid = valid.clone();
            invalid[field] = bad;
            draw["layers"] = json!([valid, invalid]);
            let (reply, pixels) = actor.run(&draw);
            assert_eq!(reply["succeeded"], false, "{draw}");
            assert!(pixels.is_empty());
        }
        draw["layers"] = json!(vec![valid.clone(); 5]);
        assert_eq!(actor.run(&draw).0["succeeded"], false);
        draw["layers"] = json!([valid]);
        draw.as_object_mut().unwrap().remove("values");
        assert_eq!(actor.run(&draw).0["succeeded"], false);
        assert_eq!(actor.session.snapshot(), before);
        assert_eq!(actor.run(&base), original);
    }

    #[test]
    fn reject_writes_and_recover_at_the_next_header() {
        let mut result = Vec::new();
        serve(&b"{\"op\":\"save\"}\n!\n{\"op\":\"render\",\"width\":4096}\n"[..], &mut result).unwrap();
        let responses: Vec<Value> = result.as_slice().lines().map(|s| serde_json::from_str(&s.unwrap()).unwrap()).collect();
        assert_eq!(responses.len(), 3);
        assert!(responses.iter().all(|r| r["succeeded"] == false));
        assert!(serve(vec![0; MAX_LINE as usize].as_slice(), io::sink()).is_err());
    }
}
