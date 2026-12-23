//! Export a separate INX using the current CAN3 resource and the already loaded model.
use super::tr;
use eframe::egui;
use serde_json::{json, Value};

pub(super) struct Panel {
    pub(super) path: String,
    subdivisions: u8,
    pub(super) report: Value,
}

impl Default for Panel {
    fn default() -> Self {
        Self { path: String::new(), subdivisions: 2, report: Value::Null }
    }
}

impl Panel {
    pub(super) fn draw(&mut self, ui: &mut egui::Ui, snapshot: &Value) -> Option<Value> {
        let link = &snapshot["nativePlayback"];
        let mut request = None;
        ui.collapsing(tr("Animated INX copy"), |ui| {
            ui.label(tr("Uses the attached model and current scenes. Keeps the animation open and the source files unchanged."));
            ui.label(link["modelPath"].as_str().unwrap_or_default());
            ui.label(tr("Model curves are sampled per frame. Physics, controllers, events and media are skipped."));
            ui.label(tr("Two-axis poses"));
            let previous = self.subdivisions;
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut self.subdivisions, 0, tr("Independent axes"));
                ui.radio_value(&mut self.subdivisions, 1, tr("Original keys"));
                ui.radio_value(&mut self.subdivisions, 2, tr("Add midpoints"));
                ui.radio_value(&mut self.subdivisions, 4, tr("Add quarter steps"));
            });
            if self.subdivisions != previous || self.report["revision"] != snapshot["revision"]
                || self.report["attachmentId"] != link["attachmentId"]
            {
                self.report = Value::Null;
            }
            ui.label(tr("Choose an unused .inx path"));
            ui.horizontal(|ui| {
                if ui.button(tr("Browse...")).clicked() {
                    assert!(!cfg!(test), "nobody closes a real file chooser in a test");
                    if let Some(path) = rfd::FileDialog::new().add_filter("INX", &["inx"])
                        .set_file_name("animated.inx").save_file()
                    {
                        self.path = path.display().to_string();
                    }
                }
                ui.text_edit_singleline(&mut self.path);
            });
            ui.horizontal_wrapped(|ui| {
                let check = ui.button(tr("Check conversion")).clicked();
                let path = self.path.trim();
                let write = ui.add_enabled(path.to_ascii_lowercase().ends_with(".inx"),
                    egui::Button::new(tr("Export animated INX"))).clicked();
                if check || write {
                    let mut call = json!({"op":"live2d.convert.inx", "resourceGuid":link["resourceGuid"],
                        "expectedAttachmentId":link["attachmentId"], "expectedRevision":snapshot["revision"],
                        "combineAxes":self.subdivisions != 0});
                    if self.subdivisions != 0 { call["gridSubdivisions"] = json!(self.subdivisions); }
                    if write { call["path"] = json!(path); }
                    self.report = Value::Null;
                    request = Some(call);
                }
            });
            if self.report.is_null() { return; }
            let clips = &self.report["animations"];
            if let Some(path) = self.report["path"].as_str() {
                ui.label(tr("INX copy written"));
                ui.label(path);
            }
            ui.label(format!("{} {}    {} {}    {} {}", tr("Scenes"), clips["scenes"],
                tr("Lanes"), clips["lanes"], tr("Skipped scenes"), clips["skippedScenes"].as_array().map_or(0, Vec::len)));
            if clips["lanes"] == 0 {
                ui.colored_label(ui.visuals().warn_fg_color, tr("This copy has no animated lanes."));
            }
            ui.collapsing(tr("Conversion details"), |ui| {
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    ui.monospace(serde_json::to_string_pretty(&self.report).unwrap_or_default());
                });
            });
        });
        request
    }
}
