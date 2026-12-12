use super::{
    tr, Can3KeyDraft, Can3PointDraft, Can3ScalarAction, CurveDeleteConfirmation, EditorApp, TrackDeleteConfirmation,
    TrackDeleteDetails,
};
use eframe::egui;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Instant;

pub(super) enum Action {
    Key(Can3ScalarAction),
    DeleteTrack(TrackDeleteConfirmation),
    DeleteChannel(CurveDeleteConfirmation),
    Volume(String, String),
}

#[derive(Default)]
pub(super) struct Can3Media {
    path: String,
    images: HashMap<String, egui::TextureHandle>,
    scene: String,
    frame: f64,
    playing: Option<Instant>,
}

pub(super) fn resources(model: &Value) -> Vec<Value> {
    let mut choices = Vec::new();
    for (field, family) in
        [("resources", "Model"), ("imageResources", "Image"), ("guideResources", "Guide"), ("soundResources", "Sound")]
    {
        for resource in model[field].as_array().into_iter().flatten() {
            let name = match resource["name"].as_str() {
                Some(name) if family == "Model" => name.to_owned(),
                Some(name) => format!("{family} · {name}"),
                None => format!("{family} · {}", resource["guid"].as_str().unwrap_or_default()),
            };
            choices.push(json!({"name":name, "guid":resource["guid"], "sourceFile":resource["sourceFile"]}));
        }
    }
    choices
}

struct Track<'a> {
    scene: &'a str,
    guid: &'a str,
    revision: u64,
    editable: bool,
    can_add: bool,
    can_automate: bool,
}

impl Track<'_> {
    fn point_keys(&self, ui: &mut egui::Ui, curve: &Value) -> Option<Action> {
        let id = curve["id"].as_str()?;
        let mut action = None;
        let draft = |point: Option<&Value>| {
            let at = point.unwrap_or(&Value::Null);
            Action::Key(Can3ScalarAction::New(Can3KeyDraft {
                scene_guid: self.scene.to_owned(),
                track_guid: self.guid.to_owned(),
                curve_id: id.to_owned(),
                map_key: None,
                expected_revision: self.revision,
                frame: at["frame"].as_i64().unwrap_or(0) as i32,
                value: at["x"].as_f64().unwrap_or_default(),
                curve_type: "LINEAR",
                point: Some(Can3PointDraft {
                    y: at["y"].as_f64().unwrap_or_default(),
                    corner: at["corner"].as_bool().unwrap_or(true),
                    editing: point.is_some(),
                }),
            }))
        };
        let editable = self.editable && self.can_add;
        if ui.add_enabled(editable, egui::Button::new(format!("New point \"{id}\"..."))).clicked() {
            action = Some(draft(None));
        }
        for point in curve["points"].as_array().into_iter().flatten() {
            let Some(frame) = point["frame"].as_i64() else { continue };
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Frame {frame} ({}, {})", point["x"], point["y"]));
                if ui.add_enabled(editable, egui::Button::new(format!("Edit point {frame} in \"{id}\""))).clicked() {
                    action = Some(draft(Some(point)));
                }
                if ui.add_enabled(editable, egui::Button::new(format!("Delete point {frame} in \"{id}\""))).clicked() {
                    action = Some(Action::Key(Can3ScalarAction::Command(json!({
                        "op":"live2d.animation.point.delete", "sceneGuid":self.scene, "trackGuid":self.guid,
                        "curveId":id, "anchorFrame":frame, "expectedRevision":self.revision,
                    }))));
                }
            });
        }
        action
    }

    fn channel(&self, ui: &mut egui::Ui, curve: &Value, field: &'static str, can_delete: bool) -> Option<Action> {
        let id = curve["id"].as_str()?;
        let mut action = None;
        egui::CollapsingHeader::new(id).id_salt((self.scene, self.guid, id)).show(ui, |ui| {
            if can_delete
                && ui.add_enabled(self.editable, egui::Button::new(format!("Delete channel \"{id}\"..."))).clicked()
            {
                action = Some(Action::DeleteChannel(CurveDeleteConfirmation {
                    scene_guid: self.scene.to_owned(),
                    track_guid: self.guid.to_owned(),
                    curve_id: id.to_owned(),
                    map_key: None,
                    family: field,
                    keys: curve["points"].as_array().map_or(0, Vec::len),
                    expected_revision: self.revision,
                }));
            }
            let edit = if field == "pointChannels" {
                self.point_keys(ui, curve)
            } else {
                EditorApp::can3_scalar_keys(
                    ui,
                    self.scene,
                    self.guid,
                    curve,
                    self.revision,
                    self.editable,
                    self.can_add,
                )
                .map(Action::Key)
            };
            if edit.is_some() {
                action = edit;
            }
        });
        action
    }

    fn controls(&self, ui: &mut egui::Ui, track: &Value, field: &'static str, kind: &'static str) -> Option<Action> {
        let name = track["name"].as_str().unwrap_or(self.guid);
        let resource = track["resourceGuid"].as_str().unwrap_or_default();
        let mut action = None;
        ui.label(format!("Track GUID: {}", self.guid));
        ui.label(format!("{kind} resource GUID: {resource}"));
        ui.label(format!(
            "Start {}, offset {}, duration {}",
            track["start"], track["internalOffset"], track["duration"]
        ));
        if ui.add_enabled(self.editable, egui::Button::new(format!("Duplicate {kind} track"))).clicked() {
            action = Some(Action::Key(Can3ScalarAction::Command(json!({
                "op":"live2d.animation.track.duplicate", "sceneGuid":self.scene, "trackGuid":self.guid,
                "name":format!("{name} copy"), "expectedRevision":self.revision,
            }))));
        }
        let button = format!("Delete {} track \"{name}\"...", kind.to_lowercase());
        if ui.add_enabled(self.editable, egui::Button::new(button)).clicked() {
            action = Some(Action::DeleteTrack(TrackDeleteConfirmation {
                scene_guid: self.scene.to_owned(),
                track_guid: self.guid.to_owned(),
                track_name: name.to_owned(),
                resource_guid: resource.to_owned(),
                details: TrackDeleteDetails::Linked { field, kind },
                expected_revision: self.revision,
            }));
        }
        let add = |id: &str| {
            Action::Key(Can3ScalarAction::Command(json!({
                "op":"live2d.animation.channel.add", "sceneGuid":self.scene, "trackGuid":self.guid,
                "curveId":id, "expectedRevision":self.revision,
            })))
        };
        if kind == "Sound" {
            if let Some(volume) = track["fixedVolumeDb"].as_f64() {
                ui.label(format!("Fixed volume: {volume} dB"));
                if ui.add_enabled(self.editable, egui::Button::new(tr("Edit fixed volume..."))).clicked() {
                    action = Some(Action::Volume(self.scene.to_owned(), self.guid.to_owned()));
                }
                if self.can_automate
                    && track.get("soundCurves").is_none()
                    && ui.add_enabled(self.editable, egui::Button::new(tr("Add volume channel"))).clicked()
                {
                    action = Some(add("volume"));
                }
            } else {
                ui.label(tr("Fixed volume unavailable"));
            }
        } else if kind == "Image" {
            let mut missing = soul2d_core::animation_image_channel_ids()
                .filter(|id| {
                    !["pointChannels", "visualCurves"].into_iter().any(|field| {
                        track[field].as_array().is_some_and(|curves| curves.iter().any(|curve| curve["id"] == *id))
                    })
                })
                .peekable();
            if missing.peek().is_some() {
                ui.collapsing(tr("Add image channel"), |ui| {
                    for id in missing {
                        if ui.add_enabled(self.editable, egui::Button::new(format!("Add {id} channel"))).clicked() {
                            action = Some(add(id));
                        }
                    }
                });
            }
        }
        for family in ["visualCurves", "pointChannels", "soundCurves"] {
            for curve in track[family].as_array().into_iter().flatten() {
                if let Some(edit) = self.channel(ui, curve, family, kind != "Guide") {
                    action = Some(edit);
                }
            }
        }
        action
    }
}

pub(super) fn track_controls(
    ui: &mut egui::Ui,
    scene: &Value,
    revision: u64,
    editable: bool,
    can_add: bool,
    can_automate: bool,
) -> Option<Action> {
    let scene_guid = scene["guid"].as_str()?;
    let mut action = None;
    for (field, kind) in [("imageTracks", "Image"), ("guideTracks", "Guide"), ("soundTracks", "Sound")] {
        for track in scene[field].as_array().into_iter().flatten() {
            let Some(guid) = track["guid"].as_str() else { continue };
            let name = track["name"].as_str().unwrap_or(guid);
            egui::CollapsingHeader::new(format!("{kind}: {name}")).id_salt((scene_guid, field, guid)).show(ui, |ui| {
                let target = Track { scene: scene_guid, guid, revision, editable, can_add, can_automate };
                if let Some(edit) = target.controls(ui, track, field, kind) {
                    action = Some(edit);
                }
            });
        }
    }
    action
}

impl EditorApp {
    pub(super) fn can3_linked_controls(&mut self, ui: &mut egui::Ui, enabled: bool) {
        ui.collapsing(tr("Link files"), |ui| {
            let owned = self.controller.snapshot()["model"]["soul2dAnimationVersion"] == 1;
            if owned {
                ui.label(tr("Link a model3.json or CMO3 model, PNG or JPEG image or guide, or WAV sound."));
            } else {
                ui.label(tr("Link another CMO3 model or PNG/JPEG image using an existing resource as a template."));
            }
            let label = ui.label(tr("Resource path"));
            ui.text_edit_singleline(&mut self.can3_media.path).labelled_by(label.id);
            let enabled = enabled && !self.can3_creation_dirty() && !self.can3_media.path.trim().is_empty();
            ui.horizontal_wrapped(|ui| {
                for (kind, op, path_key) in [
                    ("Model", "live2d.animation.resource.add", "modelPath"),
                    ("Image", "live2d.animation.image_resource.add", "imagePath"),
                    ("Guide", "live2d.animation.guide_resource.add", "imagePath"),
                    ("Sound", "live2d.animation.sound_resource.add", "audioPath"),
                ] {
                    if !owned && matches!(kind, "Guide" | "Sound") {
                        continue;
                    }
                    if ui.add_enabled(enabled, egui::Button::new(format!("Link {kind}"))).clicked() {
                        let mut request = json!({"op":op, "expectedRevision":self.controller.snapshot()["revision"]});
                        request[path_key] = json!(self.can3_media.path.trim());
                        self.command(request);
                    }
                }
            });
        });
        if self.controller.snapshot()["nativePlayback"]["resourceGuid"].is_string() {
            ui.collapsing(tr("Linked preview"), |ui| self.linked_preview(ui, 168.0));
        }
    }

    pub(super) fn linked_preview(&mut self, ui: &mut egui::Ui, height: f32) {
        let model = &self.controller.snapshot()["model"];
        if let Err(message) = self.can3_media.preview(ui, model, &self.native_scene_guid, height) {
            ui.label(message);
        }
    }
}

impl Can3Media {
    fn bind(&mut self, ctx: &egui::Context, guid: &str) -> Result<(), String> {
        if self.images.len() >= 8 && !self.images.contains_key(guid) {
            return Err("The preview holds up to eight local images. Clear images to load more.".into());
        }
        let (_, mut image) = soul2d_core::linked_image(self.path.trim())?;
        let longest = image.width().max(image.height());
        if longest > 2048 {
            let scaled = |axis: u32| (axis as f32 * 2048.0 / longest as f32).round().max(1.0) as u32;
            image = image::imageops::thumbnail(&image, scaled(image.width()), scaled(image.height()));
        }
        let size = [image.width() as usize, image.height() as usize];
        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
        let texture = ctx.load_texture("can3-preview", pixels, egui::TextureOptions::LINEAR);
        self.images.insert(guid.to_owned(), texture);
        Ok(())
    }

    fn preview(&mut self, ui: &mut egui::Ui, model: &Value, selected: &str, height: f32) -> Result<(), String> {
        let scenes = model["scenes"].as_array().ok_or("No linked scenes.")?;
        let settings = scenes
            .iter()
            .find(|row| row["guid"] == selected)
            .or_else(|| scenes.first())
            .ok_or("Add a scene in CAN3 source / edit anchors to preview linked media.")?;
        let scene = settings["guid"].as_str().ok_or("Missing scene GUID.")?;
        if self.scene != scene {
            self.frame = 0.0;
            self.playing = None;
            self.scene = scene.to_owned();
        }
        let last = (settings["durationFrames"].as_f64().unwrap_or_default() - 1.0).max(0.0);
        let fps = settings["fps"].as_f64().unwrap_or_default();
        if let Some(tick) = self.playing {
            self.frame = (self.frame + tick.elapsed().as_secs_f64() * fps).min(last);
            self.playing = (self.frame < last).then(Instant::now);
            ui.ctx().request_repaint();
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(if self.playing.is_some() { tr("Pause preview") } else { tr("Play preview") }).clicked() {
                if self.playing.is_some() {
                    self.playing = None;
                } else {
                    if self.frame >= last {
                        self.frame = 0.0;
                    }
                    self.playing = Some(Instant::now());
                }
            }
            if ui.add(egui::Slider::new(&mut self.frame, 0.0..=last).text(tr("Scene frame"))).changed() {
                self.playing = None;
            }
        });
        let sample = soul2d_core::sample_linked_tracks(model, scene, self.frame)?;
        let rows = sample["tracks"].as_array().ok_or("No linked tracks.")?;
        if rows.is_empty() {
            ui.label(tr("In CAN3 source / edit anchors, open Link files, link an image, guide or sound and add a track."));
            return Ok(());
        }
        ui.label(tr("Preview an explicit local image or use the colored guides. Sound shows its level in dB."));
        let label = ui.label(tr("Preview file"));
        ui.text_edit_singleline(&mut self.path).labelled_by(label.id);
        if !self.images.is_empty() && ui.button(tr("Clear preview images")).clicked() {
            self.images.clear();
        }
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width().max(40.0), height), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 3.0, egui::Color32::from_rgb(26, 31, 41));
        for row in rows {
            let name = row["name"].as_str().unwrap_or_default();
            let guid = row["resourceGuid"].as_str().unwrap_or_default();
            if row["family"] != "Sound" {
                let button = egui::Button::new(format!("Use file for {name}"));
                if ui.add_enabled(!self.path.trim().is_empty(), button).clicked() {
                    self.bind(ui.ctx(), guid)?;
                }
            }
            if row["active"] != true {
                continue;
            }
            if row["family"] == "Sound" {
                if let Some(db) = row["values"]["volume"].as_f64() {
                    ui.add(egui::ProgressBar::new(((db + 48.0) / 54.0) as f32).text(format!("{name}  {db:.2} dB")));
                }
            } else {
                paint_track(&painter, rect, row, self.images.get(guid));
                ui.label(format!("{name}  {}", row["values"]));
            }
        }
        Ok(())
    }
}

fn paint_track(painter: &egui::Painter, rect: egui::Rect, row: &Value, texture: Option<&egui::TextureHandle>) {
    let values = &row["values"];
    let pair = |key: &str| std::array::from_fn::<_, 2, _>(|axis| values[key][axis].as_f64().unwrap_or_default());
    let [x, y] = pair("xy");
    let [anchor_x, anchor_y] = pair("anchor");
    let (sine, cosine) = values["rotate"].as_f64().unwrap_or_default().to_radians().sin_cos();
    let shear = values["shear"].as_f64().unwrap_or_default();
    let opacity = values["opacity"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
    let size = texture.map(egui::TextureHandle::size_vec2).unwrap_or(egui::vec2(96.0, 64.0));
    let fit = (rect.width() / size.x).min(rect.height() / size.y).min(1.0) * 0.8;
    let color = if texture.is_some() {
        egui::Color32::WHITE
    } else if row["family"] == "Guide" {
        egui::Color32::from_rgb(245, 180, 86)
    } else {
        egui::Color32::from_rgb(65, 161, 214)
    }
    .gamma_multiply(opacity);
    let mut mesh = egui::Mesh::default();
    if let Some(texture) = texture {
        mesh.texture_id = texture.id();
    }
    for (u, v) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
        let px = ((u - 0.5) * f64::from(size.x) - anchor_x) * values["scalex"].as_f64().unwrap_or(1.0);
        let py = ((v - 0.5) * f64::from(size.y) - anchor_y) * values["scaley"].as_f64().unwrap_or(1.0);
        let px = px + shear * py;
        let dx = x + cosine * px - sine * py;
        let dy = y + sine * px + cosine * py;
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let position = rect.center() + egui::vec2(dx.clamp(-1e6, 1e6) as f32, dy.clamp(-1e6, 1e6) as f32) * fit;
        let uv = if texture.is_some() { egui::pos2(u as f32, v as f32) } else { egui::epaint::WHITE_UV };
        mesh.vertices.push(egui::epaint::Vertex { pos: position, uv, color });
    }
    mesh.indices.extend([0, 1, 2, 0, 2, 3]);
    painter.add(mesh);
}
