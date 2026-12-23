//! Review part assignments in the Outline before generating any deformers.
use super::tr;
use eframe::egui;
use serde_json::{json, Value};
use soul2d_core::editor_controller::EditorController;

/// The parts of `proposal` that keep a name.
fn assignments(proposal: &Value) -> Vec<Value> {
    proposal["items"].as_array().into_iter().flatten().filter(|part| part["name"].is_string())
        .map(|part| json!({"node":part["node"],"name":part["name"]})).collect()
}

#[derive(Default)]
pub(super) struct Panel {
    full: bool,
    geometry: bool,
    draft: Option<Value>,
    controls: bool,
    rename: bool,
    feedback: String,
}

impl Panel {
    pub(super) fn has_draft(&self) -> bool {
        self.draft.is_some()
    }

    /// The proposal as it was reviewed so far.
    pub(super) fn content(&self) -> String {
        format!("{:?}", (&self.draft, self.rename, self.controls))
    }

    pub(super) fn discard(&mut self) {
        self.draft = None;
        self.feedback.clear();
    }

    pub(super) fn apply(&mut self, controller: &mut EditorController) -> Result<(), String> {
        let Some(proposal) = &self.draft else { return Ok(()) };
        let result = controller.core_request(&json!({
            "op":"deformer.accept_recognition","provider":"local-v1","expectedRevision":proposal["revision"],
            "reviewed":true,"assignments":assignments(proposal),"rename":self.rename,"controls":self.controls
        }));
        if result["succeeded"] != true {
            self.feedback = result["message"].as_str().unwrap_or_default().to_owned();
            return Err(self.feedback.clone());
        }
        self.draft = None;
        self.feedback = tr("Created fitted deformers. Inspect the new grids in the node tree.");
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, controller: &mut EditorController) -> bool {
        let revision = controller.snapshot()["revision"].clone();
        let mut enabled = controller.with_session(|s| s.local_illustration_enabled());
        if ui.checkbox(&mut enabled, tr("Allow local-v1 for this session")).changed() {
            controller.with_session(|s| s.set_local_illustration_provider(enabled));
        }
        ui.weak(tr("Offline processing only. No uploads or charges."));
        let Some(proposal) = self.draft.as_mut() else {
            ui.checkbox(&mut self.full, tr("Full body"));
            ui.checkbox(&mut self.geometry, tr("Ignore existing part names"));
            if ui.add_enabled(enabled, egui::Button::new(tr("Propose part roles"))).clicked() {
                let result = controller.with_session(|s| {
                    s.handle_request(&json!({
                        "op":"deformer.recognize","provider":"local-v1",
                        "layout":if self.full {"full"}else{"bust"},"useNames":!self.geometry
                    }))
                });
                if result["succeeded"] == true {
                    self.feedback.clear();
                    self.draft = Some(result["result"].clone());
                } else {
                    self.feedback = result["message"].as_str().unwrap_or_default().to_owned();
                }
            }
            if !self.feedback.is_empty() {
                ui.label(&self.feedback);
            }
            return false;
        };
        let stale = proposal["revision"] != revision;
        if stale {
            ui.colored_label(
                egui::Color32::YELLOW,
                tr("Document changed. Discard the proposed roles and inspect again."),
            );
        }
        ui.label(tr("Check each part. Left and right refer to the image. Skip anything uncertain."));
        let choices = proposal["choices"].clone();
        for item in proposal["items"].as_array_mut().into_iter().flatten() {
            let id = item["node"].as_u64().unwrap_or_default();
            let label = item["original"].as_str().unwrap_or_default().to_owned();
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("#{id} {label}"));
                let current = item["name"].as_str().map(str::to_owned).unwrap_or_else(|| tr("Skip part"));
                egui::ComboBox::from_id_salt(("recognized-part", id)).selected_text(current).show_ui(ui, |ui| {
                    ui.selectable_value(&mut item["name"], Value::Null, tr("Skip part"));
                    for name in choices.as_array().into_iter().flatten() {
                        ui.selectable_value(&mut item["name"], name.clone(), name.as_str().unwrap_or_default());
                    }
                });
            });
        }
        ui.checkbox(&mut self.rename, tr("Rename parts to match the skeleton"));
        ui.checkbox(&mut self.controls, tr("Add face turn and hair sway controls"));
        let assigned = !assignments(proposal).is_empty();
        if ui.add_enabled(enabled && !stale && assigned, egui::Button::new(tr("Apply reviewed roles"))).clicked()
            && self.apply(controller).is_ok()
        {
            return true;
        }
        if ui.button(tr("Discard proposed roles")).clicked() {
            self.discard();
        }
        if !self.feedback.is_empty() {
            ui.label(&self.feedback);
        }
        false
    }
}
