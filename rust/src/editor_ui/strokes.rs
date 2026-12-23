//! INX center-line editing. A pending draft owns the original revision until Apply or Discard.
use super::tr;
use eframe::egui;
use serde_json::{json, Value};
use soul2d_core::editor_controller::EditorController;

#[derive(Default)]
pub(super) struct Panel {
    draft: Option<Draft>,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum ImageSource {
    Solid,
    Embedded,
    Local,
}

struct Draft {
    revision: u64,
    node: Option<u64>,
    name: String,
    stroke: Value,
    key: Option<usize>,
    value: f64,
    point: usize,
    dragging: bool,
    zoom: f32,
    source: ImageSource,
    slot: usize,
    path: String,
    tracing: bool,
    trace_slot: usize,
    samples: usize,
}

fn revision(controller: &EditorController) -> u64 {
    controller.snapshot()["revision"].as_u64().unwrap_or_default()
}

fn selected(controller: &EditorController) -> Option<u64> {
    let id = *controller.selected_nodes().first()?;
    let node = crate::editor_windows::find_node(&controller.snapshot()["model"]["nodes"], id)?;
    node.get("soul2dStroke").map(|_| id)
}

impl Panel {
    pub(super) fn has_draft(&self) -> bool {
        self.draft.is_some()
    }

    /// What the draft would write.
    pub(super) fn content(&self) -> String {
        self.draft.as_ref().map(|draft| draft.request().to_string()).unwrap_or_default()
    }

    pub(super) fn apply(&mut self, controller: &mut EditorController) -> Result<(), String> {
        let Some(draft) = &self.draft else { return Ok(()) };
        let reply = controller.core_request(&draft.request());
        if reply["succeeded"] != true {
            let message = reply["message"].as_str().unwrap_or_default().to_owned();
            self.error = Some(message.clone());
            return Err(message);
        }
        if let Some(id) = reply["result"]["node"].as_u64() {
            let _ = controller.select_node_target(id);
        }
        *self = Self::default();
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, controller: &mut EditorController) -> bool {
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let Some(draft) = self.draft.as_mut() else {
            if ui.button(tr("New stroke")).clicked() {
                self.draft = Some(Draft::new(revision(controller)));
                self.error = None;
            }
            if let Some(id) = selected(controller) {
                if ui.button(tr("Edit selected stroke")).clicked() {
                    let reply = controller.core_request(&json!({"op":"stroke.read","node":id}));
                    if reply["succeeded"] == true {
                        let result = &reply["result"];
                        let mut draft = Draft::new(revision(controller));
                        draft.node = Some(id);
                        draft.stroke = result["stroke"].clone();
                        draft.source = ImageSource::Embedded;
                        draft.slot = result["texture"].as_u64().unwrap_or_default() as usize;
                        self.draft = Some(draft);
                        self.error = None;
                    } else {
                        self.error = Some(reply["message"].to_string());
                    }
                }
            } else {
                ui.label(tr("Select a stroke Part in Nodes to edit it."));
            }
            return false;
        };
        let stale = draft.revision != revision(controller);
        if stale {
            ui.label(tr("The document changed. Discard this draft and select the stroke again."));
        }
        let mut apply = false;
        ui.add_enabled_ui(!stale, |ui| {
            draft.show(ui, &controller.snapshot()["model"]);
            let label = if draft.node.is_some() { tr("Apply stroke") } else { tr("Create stroke") };
            apply = ui.button(label).clicked();
        });
        let discard = ui.button(tr("Discard stroke draft")).clicked();
        if apply && !stale {
            return self.apply(controller).is_ok();
        } else if discard {
            *self = Self::default();
        }
        false
    }
}

fn scalar(ui: &mut egui::Ui, label: String, target: &mut Value, min: f64, max: f64, speed: f64) {
    let mut value = target.as_f64().unwrap_or_default();
    let text = ui.label(label);
    if ui.add(egui::DragValue::new(&mut value).range(min..=max).speed(speed)).labelled_by(text.id).changed() {
        *target = json!(value);
    }
}

fn text_field(ui: &mut egui::Ui, label: String, text: &mut String) {
    let label = ui.label(label);
    ui.text_edit_singleline(text).labelled_by(label.id);
}

fn point_at(point: &Value) -> egui::Vec2 {
    egui::vec2(
        point["position"][0].as_f64().unwrap_or_default() as f32,
        point["position"][1].as_f64().unwrap_or_default() as f32,
    )
}

fn scalar_parameters(list: &Value, out: &mut Vec<(u64, String)>) {
    for item in list.as_array().into_iter().flatten() {
        if item["children"].is_array() {
            scalar_parameters(&item["children"], out);
        } else if item["is_vec2"] != true {
            if let Some(id) = item["uuid"].as_u64() {
                out.push((id, item["name"].as_str().unwrap_or_default().to_owned()));
            }
        }
    }
}

impl Draft {
    fn new(revision: u64) -> Self {
        let point = |x: i32| json!({"position":[x,0],"width":8,"opacity":1,"color":[0.12,0.22,0.45]});
        Self {
            revision,
            node: None,
            name: format!("Stroke {}", revision.saturating_add(1)),
            stroke: json!({"points":[point(-60),point(60)], "keys":[], "parameter":null,
                "interpolation":"Linear","brush":{"name":"Ink","widthScale":1,"imageScale":[1,1],
                    "roundCaps":true,"smooth":false}}),
            point: 0,
            dragging: false,
            zoom: 1.0,
            key: None,
            value: 1.0,
            source: ImageSource::Solid,
            slot: 0,
            path: String::new(),
            tracing: false,
            trace_slot: 0,
            samples: 8,
        }
    }

    fn request(&self) -> Value {
        let mut request = json!({"expectedRevision":self.revision,"brush":self.stroke["brush"],
            "parameter":self.stroke["parameter"],"keys":self.stroke["keys"],
            "interpolation":self.stroke["interpolation"]});
        if let Some(id) = self.node {
            request["op"] = json!("stroke.edit");
            request["node"] = json!(id);
        } else {
            request["op"] = json!("stroke.create");
            request["name"] = json!(self.name);
        }
        if self.tracing {
            request["trace"] = json!({"slot":self.trace_slot,"samples":self.samples});
        } else {
            request["points"] = self.stroke["points"].clone();
        }
        match self.source {
            ImageSource::Solid => request["texture"] = Value::Null,
            ImageSource::Embedded => request["texture"] = json!(self.slot),
            ImageSource::Local => request["imagePath"] = json!(self.path.trim()),
        }
        request
    }

    fn show(&mut self, ui: &mut egui::Ui, model: &Value) {
        if let Some(id) = self.node {
            ui.label(format!("Part #{id}"));
        } else {
            text_field(ui, tr("Stroke name"), &mut self.name);
        }
        ui.collapsing(tr("Brush and image"), |ui| {
            let brush = &mut self.stroke["brush"];
            let mut name = brush["name"].as_str().unwrap_or_default().to_owned();
            text_field(ui, tr("Brush name"), &mut name);
            brush["name"] = json!(name);
            for (field, label) in [("smooth", tr("Smooth path")), ("roundCaps", tr("Round caps"))] {
                let mut checked = brush[field] == true;
                if ui.checkbox(&mut checked, label).changed() {
                    brush[field] = json!(checked);
                }
            }
            ui.horizontal_wrapped(|ui| {
                scalar(ui, tr("Width scale"), &mut brush["widthScale"], 0.001, 100.0, 0.01);
                scalar(ui, tr("Image scale X"), &mut brush["imageScale"][0], 0.001, 100.0, 0.01);
                scalar(ui, tr("Image scale Y"), &mut brush["imageScale"][1], 0.001, 100.0, 0.01);
            });
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.source, ImageSource::Solid, tr("Solid brush"));
                ui.selectable_value(&mut self.source, ImageSource::Embedded, tr("Embedded texture"));
                ui.selectable_value(&mut self.source, ImageSource::Local, tr("Local image"));
            });
            match self.source {
                ImageSource::Solid => {}
                ImageSource::Embedded => {
                    let label = ui.label(tr("Brush texture slot"));
                    ui.add(egui::DragValue::new(&mut self.slot)).labelled_by(label.id);
                }
                ImageSource::Local => text_field(ui, tr("Brush image path"), &mut self.path),
            }
        });
        let unkeyed = self.stroke["keys"].as_array().is_none_or(Vec::is_empty);
        if unkeyed {
            ui.checkbox(&mut self.tracing, tr("Trace texture alpha"));
        }
        if self.tracing {
            let label = ui.label(tr("Trace texture slot"));
            ui.add(egui::DragValue::new(&mut self.trace_slot)).labelled_by(label.id);
            let label = ui.label(tr("Trace samples"));
            ui.add(egui::DragValue::new(&mut self.samples).range(2..=512)).labelled_by(label.id);
            return;
        }
        self.keys(ui, model);
        let unkeyed = self.stroke["keys"].as_array().is_none_or(Vec::is_empty);
        let points =
            if let Some(i) = self.key { &mut self.stroke["keys"][i]["points"] } else { &mut self.stroke["points"] };
        let Some(points) = points.as_array_mut().filter(|v| !v.is_empty()) else { return };
        self.point = self.point.min(points.len() - 1);
        ui.label(tr("Drag a point to move it. Click the canvas to extend the base path."));
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width().max(64.0), 144.0), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 3.0, egui::Color32::from_rgb(30, 35, 45));
        let center = rect.center();
        let screen = |p: &Value| center + point_at(p) * self.zoom;
        if let Some(cursor) = response.interact_pointer_pos() {
            let local = (cursor - center) / self.zoom;
            if response.clicked() || response.drag_started() {
                self.dragging = false;
                let start = ui.input(|input| input.pointer.press_origin()).unwrap_or(cursor);
                let nearest = points
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| screen(a).distance(start).total_cmp(&screen(b).distance(start)));
                if let Some((i, _)) = nearest.filter(|(_, p)| screen(p).distance(start) <= 10.0) {
                    self.point = i;
                    self.dragging = response.drag_started();
                } else if unkeyed && response.clicked() && points.len() < 512 {
                    let mut added = points[self.point].clone();
                    added["position"] = json!([local.x, local.y]);
                    self.point = points.len();
                    points.push(added);
                }
            }
            if response.dragged() && self.dragging {
                points[self.point]["position"] = json!([local.x, local.y]);
            }
        }
        if response.drag_stopped() {
            self.dragging = false;
        }
        for pair in points.windows(2) {
            let width = pair[0]["width"].as_f64().unwrap_or(1.0) as f32 * self.zoom;
            painter.line_segment(
                [screen(&pair[0]), screen(&pair[1])],
                egui::Stroke::new(width.clamp(1.0, 24.0), egui::Color32::from_rgb(90, 146, 213)),
            );
        }
        for (i, p) in points.iter().enumerate() {
            painter.circle_filled(
                screen(p),
                4.0,
                if i == self.point { egui::Color32::YELLOW } else { egui::Color32::WHITE },
            );
        }
        ui.add(egui::Slider::new(&mut self.zoom, 0.01..=10.0).logarithmic(true).text(tr("Path zoom")));
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(tr("Stroke point"));
            ui.add(egui::DragValue::new(&mut self.point).range(0..=points.len() - 1)).labelled_by(label.id);
            if ui.add_enabled(unkeyed && points.len() < 512, egui::Button::new(tr("Insert point"))).clicked() {
                let i = self.point.min(points.len() - 2);
                let midpoint = (point_at(&points[i]) + point_at(&points[i + 1])) * 0.5;
                let mut added = points[i].clone();
                added["position"] = json!([midpoint.x, midpoint.y]);
                self.point = i + 1;
                points.insert(self.point, added);
            }
            if ui.add_enabled(unkeyed && points.len() > 2, egui::Button::new(tr("Remove point"))).clicked() {
                points.remove(self.point);
                self.point = self.point.min(points.len() - 1);
            }
        });
        let p = &mut points[self.point];
        ui.horizontal_wrapped(|ui| {
            scalar(ui, "X".into(), &mut p["position"][0], -1e6, 1e6, 0.2);
            scalar(ui, "Y".into(), &mut p["position"][1], -1e6, 1e6, 0.2);
            scalar(ui, tr("Point width"), &mut p["width"], 0.001, 1e5, 0.1);
            scalar(ui, tr("Point opacity"), &mut p["opacity"], 0.0, 1.0, 0.01);
            let label = ui.label(tr("Point color"));
            let mut rgb = std::array::from_fn(|i| p["color"][i].as_f64().unwrap_or(1.0) as f32);
            if ui.color_edit_button_rgb(&mut rgb).labelled_by(label.id).changed() {
                p["color"] = json!(rgb);
            }
        });
    }

    fn keys(&mut self, ui: &mut egui::Ui, model: &Value) {
        ui.collapsing(tr("Stroke keys"), |ui| {
            let mut parameters = Vec::new();
            scalar_parameters(&model["param"], &mut parameters);
            let id = self.stroke["parameter"].as_u64();
            let label = parameters
                .iter()
                .find(|(p, _)| Some(*p) == id)
                .map(|(_, s)| s.clone())
                .unwrap_or_else(|| tr("Unbound"));
            let empty = self.stroke["keys"].as_array().is_none_or(Vec::is_empty);
            ui.add_enabled_ui(empty, |ui| {
                egui::ComboBox::from_label(tr("Stroke parameter")).selected_text(label).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.stroke["parameter"], Value::Null, tr("Unbound"));
                    for (id, name) in parameters {
                        ui.selectable_value(&mut self.stroke["parameter"], json!(id), name);
                    }
                });
            });
            if self.stroke["parameter"].is_null() {
                return;
            }
            egui::ComboBox::from_label(tr("Interpolation"))
                .selected_text(self.stroke["interpolation"].as_str().unwrap_or("Linear"))
                .show_ui(ui, |ui| {
                    for mode in ["Linear", "Smooth", "Stepped", "Nearest"] {
                        ui.selectable_value(&mut self.stroke["interpolation"], json!(mode), mode);
                    }
                });
            let base = self.stroke["points"].clone();
            let Some(keys) = self.stroke["keys"].as_array_mut() else { return };
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.key, None, tr("Base stroke"));
                for (i, key) in keys.iter().enumerate() {
                    ui.selectable_value(&mut self.key, Some(i), key["value"].to_string());
                }
            });
            let label = ui.label(tr("Stroke key value"));
            ui.add(egui::DragValue::new(&mut self.value).speed(0.01)).labelled_by(label.id);
            if ui.add_enabled(keys.len() < 64, egui::Button::new(tr("Add stroke key"))).clicked() {
                let i = keys.partition_point(|k| k["value"].as_f64().unwrap_or_default() < self.value);
                if keys.get(i).is_none_or(|k| k["value"].as_f64() != Some(self.value)) {
                    keys.insert(i, json!({"value":self.value,"points":base}));
                }
                self.key = Some(i);
            }
            if let Some(i) = self.key {
                if ui.button(tr("Remove stroke key")).clicked() {
                    keys.remove(i);
                    self.key = None;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_test_support::{has, Harness};
    use egui::accesskit::Role;

    fn draw<'a>(panel: &'a mut Panel, controller: &'a mut EditorController) -> impl FnMut(&egui::Context) + 'a {
        move |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.show(ui, controller);
            });
        }
    }

    #[test]
    fn stroke_panel_creates_edits_and_protects_a_stale_draft() {
        let mut controller = EditorController::new();
        let mut panel = Panel::default();
        let mut harness = Harness::new();
        let before = controller.snapshot()["model"].clone();
        harness.click(Role::Button, "New stroke", draw(&mut panel, &mut controller));
        harness.text("Stroke name", "Brow", draw(&mut panel, &mut controller));
        harness.click(Role::Button, "Insert point", draw(&mut panel, &mut controller));
        harness.click(Role::Button, "Create stroke", draw(&mut panel, &mut controller));
        assert!(!panel.has_draft(), "{:?}", panel.error);
        let id = selected(&controller).unwrap();
        let read = json!({"op":"stroke.read","node":id});
        assert_eq!(controller.core_request(&read)["result"]["sample"].as_array().unwrap().len(), 3);
        harness.click(Role::Button, "Edit selected stroke", draw(&mut panel, &mut controller));
        harness.click(Role::Button, "Remove point", draw(&mut panel, &mut controller));
        harness.click(Role::Button, "Apply stroke", draw(&mut panel, &mut controller));
        assert_eq!(controller.core_request(&read)["result"]["sample"].as_array().unwrap().len(), 2);
        harness.click(Role::Button, "Edit selected stroke", draw(&mut panel, &mut controller));
        controller.core_request(&json!({"op":"undo"}));
        let current = controller.snapshot().clone();
        let out = harness.frame(vec![], draw(&mut panel, &mut controller));
        assert!(has(&out, Role::Button, "Discard stroke draft"));
        assert!(panel.has_draft());
        assert_eq!(controller.snapshot(), &current);
        harness.click(Role::Button, "Discard stroke draft", draw(&mut panel, &mut controller));
        assert!(!panel.has_draft());
        controller.core_request(&json!({"op":"undo"}));
        assert_eq!(controller.snapshot()["model"], before);
    }
}
