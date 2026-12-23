use super::tr;
use eframe::egui;
use serde_json::{json, Value};

#[derive(Clone, Default, PartialEq)]
struct Fields {
    value: String,
    interpolation: String,
    tension: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_test_support::Harness;
    use egui::accesskit::Role;
    use soul2d_core::Session;

    fn draw<'a>(panel: &'a mut Panel, session: &'a mut Session, frame: i64) -> impl FnMut(&egui::Context) + 'a {
        move |ctx| {
            let mut requests = Vec::new();
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.show(ui, &session.snapshot(), "Idle", frame, &mut requests);
            });
            for request in requests {
                let response = session.handle_request(&request);
                assert_eq!(response["succeeded"], true, "{request} {response}");
                panel.applied(&request);
            }
        }
    }

    #[test]
    fn media_tracks_edit_two_keys_delete_and_restore_an_image_guide_and_sound() {
        let dir = std::env::temp_dir().join(format!("soul2d-media-panel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("guide.png");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([100, 60, 175, 255])).save(&image).unwrap();
        let wav = dir.join("sound.wav");
        std::fs::write(&wav, b"RIFF$\0\0\0WAVEfmt ").unwrap();
        let mut session = Session::new();
        for command in [json!({"op":"new"}), json!({"op":"animation.create","name":"Idle"})] {
            assert_eq!(session.handle_request(&command)["succeeded"], true);
        }
        let mut panel = Panel::default();
        let mut harness = Harness::new();
        let clip = |session: &Session| session.snapshot()["model"]["animations"]["Idle"].clone();
        for (add, path, field, key) in [
            ("Add image", &image, "Image key value", "Set image key"),
            ("Add guide", &image, "Image key value", "Set image key"),
            ("Add WAV", &wav, "Volume (dB)", "Set volume key"),
        ] {
            let audio = path == &wav;
            harness.text("Local media file", path.to_str().unwrap(), draw(&mut panel, &mut session, 0));
            harness.click(Role::Button, add, draw(&mut panel, &mut session, 0));
            let track = if audio { "audio" } else { "images" };
            if add == "Add guide" {
                assert_eq!(clip(&session)[track][0]["guide"], true);
            }
            for (frame, db) in [(0, "-20"), (10, "-10")] {
                harness.text(field, db, draw(&mut panel, &mut session, frame));
                assert!(panel.has_draft());
                if frame == 0 {
                    let before = session.snapshot();
                    let out = harness.frame(Vec::new(), draw(&mut panel, &mut session, 4));
                    assert!(crate::editor_test_support::has(&out, Role::Button, "Reset media fields"));
                    assert_eq!(panel.fields.value, db);
                    assert_eq!(session.snapshot(), before);
                }
                harness.click(Role::Button, key, draw(&mut panel, &mut session, frame));
                assert!(!panel.has_draft());
            }
            let sample = session.handle_request(&json!({"op":"animation.sample","name":"Idle","frame":5}));
            let actual = &sample["result"][track][0];
            assert_eq!(if audio { &actual["volumeDb"] } else { &actual["values"]["x"] }, -15.0);
            let edited = clip(&session);
            harness.click(Role::Button, "Delete media key", draw(&mut panel, &mut session, 10));
            let removed = clip(&session);
            assert_ne!(removed, edited);
            session.handle_request(&json!({"op":"undo"}));
            assert_eq!(clip(&session), edited);
            session.handle_request(&json!({"op":"redo"}));
            assert_eq!(clip(&session), removed);
            harness.click(Role::Button, "Delete media track", draw(&mut panel, &mut session, 10));
            assert!(clip(&session).get(track).is_none());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[derive(Default)]
pub(super) struct Panel {
    path: String,
    audio: bool,
    index: usize,
    channel: usize,
    at: Option<(u64, String, i64, bool, usize, usize)>,
    fields: Fields,
    original: Fields,
}

impl Panel {
    pub(super) fn has_draft(&self) -> bool {
        self.fields != self.original
    }

    pub(super) fn reset(&mut self) {
        self.at = None;
        self.fields = self.original.clone();
    }

    /// What is typed and for which key.
    pub(super) fn content(&self) -> String {
        format!("{:?}", (&self.at, &self.fields.value, &self.fields.interpolation, self.fields.tension))
    }

    /// The clip, the frame and the request of the Set button; the key is the one the fields were read from.
    pub(super) fn key_request(&self, snapshot: &Value) -> Option<(String, i64, Value)> {
        let (revision, name, frame, audio, index, channel) = self.at.as_ref()?;
        let clip = &snapshot["model"]["animations"][name];
        let local = if *audio { frame - clip["audio"][*index]["frame"].as_i64()? } else { *frame };
        let typed = self.fields.value.trim().parse::<f64>().ok().filter(|value| value.is_finite())?;
        let mut request = self.set_request(*audio, soul2d_core::IMAGE_CHANNELS[*channel], local, typed);
        request["op"] = json!(if *audio { "animation.audio.set" } else { "animation.image.set" });
        request["index"] = json!(index);
        request["name"] = json!(name);
        request["expectedRevision"] = json!(revision);
        (local >= 0).then(|| (name.clone(), *frame, request))
    }

    fn set_request(&self, audio: bool, channel: &str, frame: i64, value: f64) -> Value {
        let mode = &self.fields.interpolation;
        if audio {
            return json!({"volumeKey":{"frame":frame,"value":value,"type":mode}});
        }
        let mut key = json!({"id":channel,"frame":frame,"value":value,"interpolation":mode});
        if mode == "Bezier" {
            key["tension"] = json!(self.fields.tension);
        }
        json!({"motionKey":key})
    }

    pub(super) fn applied(&mut self, request: &Value) {
        if (request["op"] == "animation.image.set" && request["motionKey"]["value"].is_number())
            || (request["op"] == "animation.audio.set"
                && (request["volumeKey"]["value"].is_number() || request["volumeDb"].is_number()))
        {
            self.reset();
        }
    }

    fn stale(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.has_draft() {
            return false;
        }
        ui.label(tr("The document, track or frame changed. Return to the original target or reset the media fields."));
        if ui.button(tr("Reset media fields")).clicked() {
            self.reset();
        }
        true
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &Value,
        name: &str,
        frame: i64,
        requests: &mut Vec<Value>,
    ) {
        let revision = snapshot["revision"].as_u64().unwrap_or_default();
        let clip = &snapshot["model"]["animations"][name];
        let mut send = |mut request: Value| {
            request["name"] = json!(name);
            request["expectedRevision"] = json!(revision);
            requests.push(request);
        };
        ui.label(format!("Clip frame {frame}"));
        let label = ui.label(tr("Local media file"));
        ui.text_edit_singleline(&mut self.path).labelled_by(label.id);
        ui.add_enabled_ui(!self.path.trim().is_empty(), |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, audio, guide) in
                    [(tr("Add image"), false, false), (tr("Add guide"), false, true), (tr("Add WAV"), true, false)]
                {
                    if ui.button(label).clicked() {
                        let path = self.path.trim();
                        let list = if audio { "audio" } else { "images" };
                        self.audio = audio;
                        self.index = clip[list].as_array().map_or(0, Vec::len);
                        if audio {
                            send(json!({"op":"animation.audio.add","path":path,"frame":frame}));
                        } else {
                            send(json!({"op":"animation.image.add","path":path,"guide":guide,"front":guide}));
                        }
                    }
                }
            });
        });
        ui.label(tr("Guides appear in preview only. WAV starts at this frame. Listen in the exported video."));
        ui.separator();
        ui.horizontal(|ui| {
            let images = ui.selectable_value(&mut self.audio, false, tr("Images and guides"));
            let audio = ui.selectable_value(&mut self.audio, true, tr("Sound"));
            if images.changed() || audio.changed() {
                self.index = 0;
            }
        });
        let list = if self.audio { "audio" } else { "images" };
        let Some(tracks) = clip[list].as_array().filter(|tracks| !tracks.is_empty()) else {
            if !self.stale(ui) {
                self.reset();
            }
            return;
        };
        self.index = self.index.min(tracks.len() - 1);
        let label = |index: usize| {
            let track = &tracks[index];
            let path = std::path::Path::new(track["path"].as_str().unwrap_or_default());
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            let mode = if track["guide"] == true { " · guide" } else { "" };
            format!("{} · {file}{mode}", index + 1)
        };
        egui::ComboBox::from_label(tr("Media track")).selected_text(label(self.index)).show_ui(ui, |ui| {
            for index in 0..tracks.len() {
                ui.selectable_value(&mut self.index, index, label(index));
            }
        });
        let index = self.index;
        let track = &tracks[index];
        let audio = self.audio;
        let set = |mut changes: Value| {
            changes["op"] = json!(if audio { "animation.audio.set" } else { "animation.image.set" });
            changes["index"] = json!(index);
            changes
        };
        let channels = soul2d_core::IMAGE_CHANNELS;
        if !self.audio {
            egui::ComboBox::from_label(tr("Image channel")).selected_text(channels[self.channel]).show_ui(ui, |ui| {
                for (i, id) in channels.iter().enumerate() {
                    ui.selectable_value(&mut self.channel, i, *id);
                }
            });
        }
        let id = channels[self.channel];
        let local = if self.audio { frame - track["frame"].as_i64().unwrap_or_default() } else { frame };
        let curve = &track["motion"][id];
        let keys = if self.audio { &track["volumeKeys"] } else { &curve["keyframes"] };
        let keys = keys.as_array().map(Vec::as_slice).unwrap_or_default();
        let current = keys.iter().find(|key| key["frame"] == local);
        let value = if self.audio {
            match soul2d_core::sample_audio_levels(clip, frame as f64) {
                Ok(samples) => samples[index]["volumeDb"].as_f64().unwrap_or_default(),
                Err(error) => {
                    ui.label(error);
                    return;
                }
            }
        } else {
            let length = clip["length"].as_u64().unwrap_or_default() as usize;
            match soul2d_core::sample_image_pose(track, length, frame as f64) {
                Ok(pose) => json!(pose)[id].as_f64().unwrap_or_default(),
                Err(error) => {
                    ui.label(error);
                    return;
                }
            }
        };
        let at = (revision, name.to_owned(), frame, self.audio, index, self.channel);
        if self.at.as_ref() != Some(&at) {
            if self.stale(ui) {
                return;
            }
            self.at = Some(at);
            let mode = if self.audio {
                current.and_then(|k| k["type"].as_str()).unwrap_or("LINEAR")
            } else {
                curve["interpolation"].as_str().unwrap_or("Linear")
            };
            self.fields = Fields {
                value: value.to_string(),
                interpolation: mode.into(),
                tension: current.and_then(|k| k["tension"].as_f64()).unwrap_or(0.5),
            };
            self.original = self.fields.clone();
        }
        if self.audio {
            let base = track["volumeDb"].as_f64().unwrap_or_default();
            ui.label(format!("Starts at {} · local frame {local} · fixed {base:.2} dB", track["frame"]));
            ui.add(egui::ProgressBar::new(((value + 48.0) / 54.0) as f32).text(format!("{value:.2} dB")));
        }
        let label = ui.label(if self.audio { tr("Volume (dB)") } else { tr("Image key value") });
        ui.text_edit_singleline(&mut self.fields.value).labelled_by(label.id);
        let modes: &[&str] =
            if self.audio { &["LINEAR", "STEP"] } else { &["Linear", "Stepped", "Nearest", "Cubic", "Bezier"] };
        egui::ComboBox::from_label(tr("Interpolation")).selected_text(&self.fields.interpolation).show_ui(ui, |ui| {
            for mode in modes {
                ui.selectable_value(&mut self.fields.interpolation, mode.to_string(), *mode);
            }
        });
        if self.fields.interpolation == "Bezier" {
            ui.add(egui::Slider::new(&mut self.fields.tension, 0.0..=1.0).text(tr("Tension")));
        }
        let typed = self.fields.value.trim().parse::<f64>().ok().filter(|v| v.is_finite());
        let label = if self.audio { tr("Set volume key") } else { tr("Set image key") };
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(local >= 0 && typed.is_some(), egui::Button::new(label)).clicked() {
                send(set(self.set_request(self.audio, id, local, typed.unwrap_or_default())));
            }
            if ui.add_enabled(current.is_some(), egui::Button::new(tr("Delete media key"))).clicked() {
                send(set(if self.audio {
                    json!({"deleteVolumeKey":local})
                } else {
                    json!({"motionKey":{"id":id,"frame":local,"value":null}})
                }));
            }
            if ui.add_enabled(self.has_draft(), egui::Button::new(tr("Reset media fields"))).clicked() {
                self.fields = self.original.clone();
            }
        });
        if !keys.is_empty() {
            let frames: Vec<_> = keys.iter().map(|key| key["frame"].to_string()).collect();
            ui.label(format!("Key frames · {}", frames.join(", ")));
        }
        ui.horizontal_wrapped(|ui| {
            if self.audio {
                if ui.add_enabled(typed.is_some(), egui::Button::new(tr("Set fixed volume"))).clicked() {
                    send(set(json!({"volumeDb":typed})));
                }
                let mute = track["mute"] == true;
                if ui.button(if mute { tr("Unmute sound") } else { tr("Mute sound") }).clicked() {
                    send(set(json!({"mute":!mute})));
                }
                if ui.button(tr("Start here")).clicked() {
                    send(set(json!({"frame":frame})));
                }
            } else {
                if ui.add_enabled(!keys.is_empty(), egui::Button::new(tr("Delete image channel"))).clicked() {
                    send(set(json!({"deleteMotionChannel":id})));
                }
                let front = track["front"] == true;
                if ui.button(if front { tr("Behind model") } else { tr("In front of model") }).clicked() {
                    send(set(json!({"front":!front})));
                }
                let guide = track["guide"] == true;
                if ui.button(if guide { tr("Include in export") } else { tr("Use as guide") }).clicked() {
                    send(set(json!({"guide":!guide})));
                }
            }
            if ui.button(tr("Delete media track")).clicked() {
                let op = if self.audio { "animation.audio.delete" } else { "animation.image.delete" };
                send(json!({"op":op,"index":index}));
            }
        });
    }
}
