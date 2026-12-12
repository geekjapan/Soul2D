use crate::editor_ui::tr;
use eframe::egui;
use serde_json::{json, Value};
use soul2d_core::editor_controller::EditorController;

/// A successfully rendered review state: mutations are armed only while the document and draft
/// still match and at least one real frame has passed since this view was drawn.
#[derive(Clone, Copy)]
struct Presented {
    document_revision: u64,
    draft_revision: u64,
    frame: u64,
}

/// The INX Outline "Part split review" section: a read-only cached view of the split draft plus
/// reorder/remove/apply mutations. All heavy plan/overlay data comes from the Session; the GUI
/// owns only the selected part name, user feedback and the decoded preview texture.
#[derive(Default)]
pub(crate) struct PartSplitReview {
    source_path: String,
    extend_under: u32,
    add_marker: bool,
    automesh: bool,
    /// `split.plan` result keyed by the draft revision it was read at; the Err variant is cached too.
    read: Option<(u64, Result<Value, String>)>,
    /// Preview texture for the selected part name (`None` = all parts), refreshed when either changes.
    overlay: Option<(Option<String>, egui::TextureHandle)>,
    selected: Option<String>,
    feedback: String,
    presented: Option<Presented>,
}

// Reconstruct only a complete, single partition. A hand-authored plan can also contain
// raster masks, post-processing or different padding. Never discard those steps implicitly.
fn editable_points<'a>(plan: &'a Value, selected: &str) -> Option<&'a [Value]> {
    let parts = plan["parts"].as_array()?;
    let first = parts.first()?;
    let seeds = first["steps"][0]["seeds"].as_array()?;
    if seeds.len() != parts.len() { return None; }
    let mut seen = std::collections::HashSet::new();
    let mut points = None;
    for part in parts {
        let step = &part["steps"][0];
        if part["steps"].as_array()?.len() != 1 || step["op"] != "regionV1" || step["mode"] != "add"
            || part["padding"] != first["padding"] || part["extendUnder"] != first["extendUnder"]
            || step["seeds"].as_array()? != seeds {
            return None;
        }
        let label = usize::try_from(step["label"].as_u64()?).ok()?;
        if !seen.insert(label) { return None; }
        let group = seeds.get(label)?.as_array()?;
        if part["name"] == selected {
            points = Some(group.as_slice());
        }
    }
    points
}

fn marker_request(plan: &Value, selected: &str, point: [u32; 2], add: bool) -> Option<Value> {
    editable_points(plan, selected)?;
    let parts = plan["parts"].as_array()?;
    let first = parts.first()?;
    let mut markers = Vec::new();
    for part in parts {
        let step = &part["steps"][0];
        let label = usize::try_from(step["label"].as_u64()?).ok()?;
        let mut points: Vec<[u32; 2]> = serde_json::from_value(step["seeds"][label].clone()).ok()?;
        if part["name"] == selected {
            if add {
                points.push(point);
            } else {
                let nearest = points.iter_mut().min_by_key(|[x,y]| {
                    u64::from(x.abs_diff(point[0])).pow(2) + u64::from(y.abs_diff(point[1])).pow(2)
                })?;
                *nearest = point;
            }
        }
        markers.push(json!({"name":part["name"],"points":points}));
    }
    Some(json!({"op":"split.propose","provider":"local-v1","markers":markers,
        "padding":first["padding"].as_u64().unwrap_or(0),"extendUnder":first["extendUnder"].as_u64().unwrap_or(0)}))
}

impl PartSplitReview {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Draw the review. Returns true only when the document changed (`split.apply`).
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, controller: &mut EditorController) -> bool {
        let snapshot = controller.snapshot();
        let draft = &snapshot["partSplit"];
        let draft_revision = draft["revision"].as_u64().unwrap_or(0);
        let document_revision = snapshot["revision"].as_u64().unwrap_or(0);
        let applied = draft["applied"].as_bool().unwrap_or(false);
        let open = draft["open"] == true;
        let frame = ui.ctx().cumulative_frame_nr();
        if snapshot["documentFormat"] != "inx" {
            self.reset();
            return false;
        }
        let mut enabled = controller.with_session(|session| session.local_illustration_enabled());
        if ui.checkbox(&mut enabled, tr("Allow local-v1 for this session")).changed() {
            controller.with_session(|session| session.set_local_illustration_provider(enabled));
        }
        ui.weak(tr("Offline processing only. No uploads or charges."));
        if !open {
            self.presented = None;
            self.read = None;
            self.overlay = None;
            ui.label(tr("Illustration path"));
            ui.text_edit_singleline(&mut self.source_path);
            if ui.button(tr("Open split source")).clicked() {
                let reply = controller.core_request(&json!({"op":"split.open","path":self.source_path.trim()}));
                if reply["succeeded"] == true {
                    self.source_path.clear();
                    self.feedback.clear();
                } else {
                    self.feedback = reply["message"].as_str().unwrap_or("split.open failed").into();
                }
            }
            if !self.feedback.is_empty() { ui.label(&self.feedback); }
            return false;
        }

        if self.read.as_ref().map(|read| read.0) != Some(draft_revision) {
            self.overlay = None;
            self.feedback.clear();
            let result = controller.with_session(|session| {
                let response = session.handle_request(&json!({"op": "split.plan"}));
                if response["succeeded"].as_bool().unwrap_or(false) {
                    Ok(response["result"].clone())
                } else {
                    Err(response["message"].as_str().unwrap_or("split.plan failed").to_owned())
                }
            });
            self.read = Some((draft_revision, result));
        }
        let read = match &self.read {
            Some((_, read)) => read,
            None => unreachable!(),
        };

        // Give every mutation, including closing an unreadable or empty draft, the same
        // one-frame guard against a click left over from a different document or revision.
        let armed = self.presented.is_some_and(|p| p.document_revision == document_revision
            && p.draft_revision == draft_revision && p.frame < frame);
        self.presented = Some(Presented { document_revision, draft_revision, frame });
        if !armed {
            ui.ctx().request_repaint();
        }
        let plan = match read {
            Ok(plan) => plan.clone(),
            Err(message) => {
                ui.label(format!("Split draft: {message}"));
                self.close_draft(ui, controller, armed);
                return false;
            }
        };
        let parts = plan["parts"].as_array().cloned().unwrap_or_default();
        if let Some(selected) = &self.selected {
            if !parts.iter().any(|part| part["name"] == selected.as_str()) {
                self.selected = None;
                self.overlay = None;
            }
        }
        let source = &plan["plan"]["source"];
        ui.label(format!(
            "Source {}x{} — {} parts, {} unclaimed, {} multiply claimed",
            source["width"].as_u64().unwrap_or(0),
            source["height"].as_u64().unwrap_or(0),
            parts.len(),
            plan["unclaimedPixels"].as_u64().unwrap_or(0),
            plan["multiplyClaimedPixels"].as_u64().unwrap_or(0),
        ));
        if parts.is_empty() {
            ui.label("The draft has no parts yet.");
            if enabled {
                ui.add(egui::Slider::new(&mut self.extend_under, 0..=32).text(tr("Extend behind opaque parts")));
                let layout = if ui.button(tr("Propose bust parts")).clicked() {
                    Some("bust")
                } else if ui.button(tr("Propose full body parts")).clicked() {
                    Some("full")
                } else {
                    None
                };
                if let Some(layout) = layout {
                    let response = controller.core_request(&json!({
                        "op":"split.propose","provider":"local-v1","draftRevision":draft_revision,"expectedRevision":document_revision,
                        "layout":layout,"padding":2,"extendUnder":self.extend_under
                    }));
                    self.feedback = response["message"].as_str().unwrap_or_default().to_owned();
                }
            }
            if !self.feedback.is_empty() { ui.label(&self.feedback); }
            self.close_draft(ui, controller, armed);
            return false;
        }
        let review = plan["reviewRequired"] == true;
        if review {
            ui.label(tr("Preview all parts before applying. Magenta marks generated pixels."));
        }
        for part in &parts {
            let name = part["name"].as_str().unwrap_or("?");
            let pixels = part["pixels"].as_u64().unwrap_or(0);
            let bbox = &part["bbox"];
            let mut row = format!("{name}: {pixels} px at {bbox}");
            if let Some(count) = part["generatedPixels"].as_u64().filter(|&v| v > 0) {
                row.push_str(&format!(" (+{count} {})", tr("generated")));
            }
            if ui
                .selectable_label(self.selected.as_deref() == Some(name), row)
                .clicked()
            {
                self.selected = Some(name.to_owned());
                if self.overlay.as_ref().is_some_and(|(which, _)| which.is_some()) {
                    self.overlay = None;
                }
            }
        }
        let mut correction = None;
        if let Some((_, texture)) = &self.overlay {
            let size = texture.size_vec2();
            let fit = 220.0_f32.min(ui.available_width()).max(1.0);
            let scale = fit / size.x.max(size.y).max(1.0);
            let edit = self.selected.as_deref().filter(|_| review && enabled && !applied)
                .and_then(|name| editable_points(&plan["plan"], name).map(|points| (name, points)));
            let sense = if edit.is_some() { egui::Sense::click() } else { egui::Sense::hover() };
            let image = ui.add(egui::Image::new((texture.id(), size * scale)).sense(sense)
                .alt_text(tr("Split overlay")));
            if let Some((name, points)) = edit {
                let source = &plan["plan"]["source"];
                let dims = egui::vec2(source["width"].as_f64().unwrap_or(1.) as f32,
                    source["height"].as_f64().unwrap_or(1.) as f32);
                for point in points {
                    let pixel = egui::vec2(point[0].as_f64().unwrap_or(0.) as f32, point[1].as_f64().unwrap_or(0.) as f32);
                    let pos = image.rect.min + (pixel + egui::Vec2::splat(0.5)) / dims * image.rect.size();
                    ui.painter().circle(pos, 3., egui::Color32::WHITE, (1., egui::Color32::BLACK));
                }
                ui.checkbox(&mut self.add_marker, tr("Add a marker"));
                ui.weak(format!("{} {name}", if self.add_marker { tr("Click to add a marker for") }
                    else { tr("Click to move the nearest marker for") }));
                if image.clicked() {
                    if let Some(pos) = image.interact_pointer_pos() {
                        let p = (pos - image.rect.min) / image.rect.size() * dims;
                        let point = [p.x.clamp(0.,dims.x - 1.) as u32, p.y.clamp(0.,dims.y - 1.) as u32];
                        correction = marker_request(&plan["plan"], name, point, self.add_marker);
                    }
                }
            }
        }
        if !self.feedback.is_empty() {
            ui.label(self.feedback.clone());
        }

        let mut action = correction.filter(|_| armed).map(|mut request| {
            request["draftRevision"] = json!(draft_revision);
            request["expectedRevision"] = json!(document_revision);
            request
        });
        let mut preview: Option<Option<String>> = None;
        ui.horizontal(|ui| {
            if ui.button("Preview all parts").clicked() {
                preview = Some(None);
            }
            if let Some(name) = &self.selected {
                if ui.button(format!("Preview {name}")).clicked() {
                    preview = Some(Some(name.clone()));
                }
            }
        });
        if let Some(name) = self.selected.clone() {
            let index = parts.iter().position(|part| part["name"] == name).unwrap_or(0);
            ui.horizontal(|ui| {
                let mut names: Vec<Value> = parts.iter().map(|part| part["name"].clone()).collect();
                if ui.add_enabled(armed && index > 0, egui::Button::new("Move part forward")).clicked() {
                    names.swap(index, index - 1);
                    action = Some(json!({"op": "split.part.order", "names": names}));
                }
                if ui
                    .add_enabled(armed && index + 1 < parts.len(), egui::Button::new("Move part backward"))
                    .clicked()
                {
                    names.swap(index, index + 1);
                    action = Some(json!({"op": "split.part.order", "names": names}));
                }
                if ui
                    .add_enabled(armed, egui::Button::new("Remove proposed part"))
                    .clicked()
                {
                    action = Some(json!({"op": "split.part.remove", "name": name}));
                }
            });
        }
        let previewed = self.overlay.as_ref().is_some_and(|(which, _)| which.is_none());
        ui.checkbox(&mut self.automesh, tr("Mesh each new part"));
        if review && self.automesh {
            ui.weak(tr("Grids preserve the edges of reviewed regions."));
        }
        if applied {
            ui.label("This plan is already applied — its Parts are in the document (Undo restores the state before it).");
        } else if ui
            .add_enabled(armed && (!review || previewed) && parts.iter().all(|part| part["pixels"].as_u64().unwrap_or(0) > 0),
                egui::Button::new("Apply reviewed split"))
            .on_hover_text("Adds the reviewed Parts to the document in one undo step")
            .clicked()
        {
            action = Some(json!({"op":"split.apply", "expectedRevision":document_revision,
                "draftRevision":draft_revision, "reviewed":true, "automesh":self.automesh}));
        }
        if self.close_draft(ui, controller, armed) {
            return false;
        }

        if let Some(which) = preview {
            let name = which.clone();
            let response = controller.with_session(|session| {
                session.handle_request(&json!({"op": "split.overlay", "part": name}))
            });
            if response["succeeded"].as_bool().unwrap_or(false) {
                match self.decode_overlay(ui.ctx(), &response["result"]) {
                    Ok(texture) => self.overlay = Some((which, texture)),
                    Err(message) => self.feedback = message,
                }
            } else {
                self.feedback = response["message"].as_str().unwrap_or("overlay failed").to_owned();
            }
        }
        if let Some(request) = action {
            let document_step = request["op"] == "split.apply";
            let response = controller.core_request(&request);
            if response["succeeded"].as_bool().unwrap_or(false) {
                self.feedback.clear();
                if !document_step {
                    self.read = None;
                    self.overlay = None;
                }
                self.presented = None;
                return document_step;
            }
            self.feedback = response["message"].as_str().unwrap_or("request failed").to_owned();
            self.presented = None;
        }
        false
    }

    fn close_draft(&mut self, ui: &mut egui::Ui, controller: &mut EditorController, armed: bool) -> bool {
        if !ui.add_enabled(armed, egui::Button::new(tr("Close split draft"))).clicked() {
            return false;
        }
        let response = controller.core_request(&json!({"op":"split.close"}));
        if response["succeeded"] == true {
            self.reset();
        } else {
            self.feedback = response["message"].as_str().unwrap_or("split.close failed").to_owned();
        }
        true
    }

    fn decode_overlay(&mut self, ctx: &egui::Context, result: &Value) -> Result<egui::TextureHandle, String> {
        let base64 = result["png"].as_str().ok_or("overlay returned no png")?;
        let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, base64)
            .map_err(|error| format!("overlay png: {error}"))?;
        let rgba = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .map_err(|error| format!("overlay png: {error}"))?
            .to_rgba8();
        let max = ctx.input(|input| input.max_texture_side) as u32;
        let (width, height) = rgba.dimensions();
        let image = if width > max || height > max {
            let scale = max as f32 / width.max(height) as f32;
            let (w, h) = ((width as f32 * scale).max(1.0) as u32, (height as f32 * scale).max(1.0) as u32);
            image::DynamicImage::ImageRgba8(rgba)
                .resize_exact(w, h, image::imageops::FilterType::Nearest)
                .to_rgba8()
        } else {
            rgba
        };
        let (w, h) = image.dimensions();
        let color = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], image.as_raw());
        Ok(ctx.load_texture("split-review", color, egui::TextureOptions::LINEAR))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_test_support::{center, find, temp_dir, texts, Harness};
    use egui::accesskit::Role;

    struct Rig {
        controller: EditorController,
        panel: PartSplitReview,
        harness: Harness,
    }

    impl Rig {
        fn new(name: &str) -> Self {
            let dir = temp_dir(name);
            let mut image = image::RgbaImage::new(8, 8);
            for (x, _, px) in image.enumerate_pixels_mut() {
                *px = image::Rgba(if x < 4 { [255, 0, 0, 255] } else { [0, 0, 255, 255] });
            }
            let path = dir.join("source.png");
            image::DynamicImage::ImageRgba8(image).save(&path).unwrap();
            let mut controller = EditorController::new();
            let opened = controller.core_request(
                &json!({"op": "split.open", "path": path.to_str().unwrap()}));
            assert_eq!(opened["succeeded"], true, "{opened}");
            Self { controller, panel: PartSplitReview::default(), harness: Harness::new() }
        }

        fn draw(&mut self) -> crate::editor_test_support::Out {
            let (panel, controller) = (&mut self.panel, &mut self.controller);
            self.harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    panel.show(ui, controller);
                });
            });
            let (panel, controller) = (&mut self.panel, &mut self.controller);
            self.harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    panel.show(ui, controller);
                });
            })
        }

        fn click(&mut self, role: Role, label: &str) -> crate::editor_test_support::Out {
            let (panel, controller) = (&mut self.panel, &mut self.controller);
            self.harness.click(role, label, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    panel.show(ui, controller);
                });
            })
        }

        fn set(&mut self, name: &str, rect: [u32; 4]) {
            let response = self.controller.core_request(&json!({
                "op": "split.part.set", "name": name,
                "steps": [{"op": "box", "rect": rect}],
            }));
            assert_eq!(response["succeeded"], true, "{response}");
        }

        fn draft_revision(&self) -> u64 {
            self.controller.snapshot()["partSplit"]["revision"].as_u64().unwrap()
        }
    }

    fn left_right(rig: &mut Rig) {
        rig.set("Left", [0, 0, 4, 8]);
        rig.set("Right", [4, 0, 4, 8]);
    }

    #[test]
    fn empty_and_unreadable_split_drafts_can_be_closed() {
        for unreadable in [false, true] {
            let mut rig = Rig::new("split-close");
            if unreadable {
                rig.panel.read = Some((rig.draft_revision(), Err("split work limit reached".into())));
            }
            let document = rig.controller.snapshot()["model"].clone();
            rig.draw();
            rig.click(Role::Button, "Close split draft");
            assert_eq!(rig.controller.snapshot()["partSplit"]["open"], false);
            assert_eq!(rig.controller.snapshot()["model"], document);
        }
    }

    #[test]
    fn local_proposal_needs_opt_in_and_a_preview_of_the_current_draft() {
        let mut rig = Rig::new("split-provider");
        assert!(find(&rig.draw(), Role::Button, "Propose bust parts").is_none());
        rig.click(Role::CheckBox, "Allow local-v1 for this session");
        rig.click(Role::Button, "Propose bust parts");
        assert_eq!(rig.controller.snapshot()["partSplit"]["parts"], 7);
        let rev = rig.controller.snapshot()["revision"].clone();
        rig.draw();
        rig.click(Role::Button, "Apply reviewed split");
        assert_eq!(rig.controller.snapshot()["revision"], rev);
        rig.click(Role::Button, "Preview all parts");
        rig.draw();
        rig.click(Role::Button, "Apply reviewed split");
        assert_eq!(rig.controller.snapshot()["partSplit"]["applied"], true);
        rig.click(Role::CheckBox, "Allow local-v1 for this session");
        assert!(!rig.controller.with_session(|s| s.local_illustration_enabled()));
    }

    #[test]
    fn overlay_click_corrects_only_the_selected_region_and_requires_review_again() {
        let mut rig = Rig::new("split-marker-correction");
        rig.controller.with_session(|s| s.set_local_illustration_provider(true));
        let proposal = json!({"op":"split.propose","provider":"local-v1","draftRevision":rig.draft_revision(),
            "expectedRevision":rig.controller.snapshot()["revision"],"padding":2,
            "markers":[{"name":"Left","points":[[1,2]]},{"name":"Right","points":[[6,2]]}]});
        let result = rig.controller.core_request(&proposal);
        assert_eq!(result["succeeded"], true, "{result}");
        rig.draw();
        rig.click(Role::Button, "Preview all parts");
        rig.click(Role::Button, "Right: 32 px at [4,0,4,8]");
        rig.click(Role::CheckBox, "Add a marker");
        let revision = rig.draft_revision();
        rig.draw();
        rig.click(Role::Image, "Split overlay");
        assert_eq!(rig.draft_revision(), revision + 1, "{}", rig.panel.feedback);
        assert!(rig.panel.overlay.is_none());
        rig.draw();
        rig.click(Role::Button, "Apply reviewed split");
        assert_ne!(rig.controller.snapshot()["partSplit"]["applied"], true);
        let mut plan = rig.controller.with_session(|s| s.handle_request(&json!({"op":"split.plan"})))
            ["result"]["plan"].clone();
        assert_eq!(editable_points(&plan, "Left").unwrap(), &[json!([1,2])]);
        assert_eq!(editable_points(&plan, "Right").unwrap(), &[json!([6,2]),json!([4,4])]);
        plan["parts"].as_array_mut().unwrap().swap(0,1);
        let moved = marker_request(&plan, "Right", [4,6], false).unwrap();
        assert_eq!(moved["markers"][0],json!({"name":"Right","points":[[6,2],[4,6]]}));
        assert_eq!(moved["padding"],2);
        plan["parts"][1]["steps"].as_array_mut().unwrap().push(json!({"op":"alpha"}));
        assert!(marker_request(&plan,"Right",[6,0],false).is_none());
    }

    #[test]
    fn the_review_shows_stats_reorders_removes_and_applies() {
        let mut rig = Rig::new("split-review");
        left_right(&mut rig);
        let output = rig.draw();
        let all = texts(&output);
        assert!(all.iter().any(|t| t.contains("8x8") && t.contains("0 unclaimed")), "{all:?}");
        assert!(all.iter().any(|t| t.contains("Left") && t.contains("32")), "{all:?}");
        rig.click(Role::Button, "Preview all parts");
        rig.click(Role::Button, "Right: 32 px at [4,0,4,8]");
        let draft = rig.draft_revision();
        rig.click(Role::Button, "Move part forward");
        let output = rig.draw();
        let names: Vec<String> = texts(&output).into_iter()
            .filter_map(|t| t.split(": ").next().map(str::to_owned)).filter(|n| ["Left", "Right"].contains(&n.as_str())).collect();
        assert_eq!(rig.controller.with_session(|s| s.handle_request(&json!({"op":"split.plan"})))["result"]["plan"]["parts"][0]["name"], "Right");
        assert_eq!(names.len(), 2, "{:?}", texts(&output));
        assert_eq!(rig.draft_revision(), draft + 1);
        let revision = rig.controller.snapshot()["revision"].as_u64().unwrap();
        rig.click(Role::Button, "Move part backward");
        let output = rig.draw();
        let names: Vec<String> = texts(&output).into_iter()
            .filter_map(|t| t.split(": ").next().map(str::to_owned)).filter(|n| ["Left", "Right"].contains(&n.as_str())).collect();
        assert_eq!(names.len(), 2);
        assert_eq!(rig.controller.with_session(|s| s.handle_request(&json!({"op":"split.plan"})))["result"]["plan"]["parts"][0]["name"], "Left");
        assert_eq!(rig.controller.snapshot()["revision"].as_u64().unwrap(), revision, "draft edits are not document steps");
        rig.click(Role::Button, "Right: 32 px at [4,0,4,8]");
        rig.click(Role::Button, "Remove proposed part");
        let output = rig.draw();
        let all = texts(&output);
        assert!(!all.iter().any(|t| t.starts_with("Right: ")), "{all:?}");
        rig.set("Right", [4, 0, 4, 8]);
        rig.draw();
        let revision = rig.controller.snapshot()["revision"].as_u64().unwrap();
        rig.click(Role::Button, "Apply reviewed split");
        let after = rig.controller.snapshot();
        assert_eq!(after["revision"].as_u64().unwrap(), revision + 1, "one document step");
        assert_eq!(after["partSplit"]["applied"], json!(true));
        let children = after["model"]["nodes"]["children"].as_array().unwrap();
        assert_eq!(children.len(), 2);
        let left = children[0]["uuid"].clone();
        let response = rig.controller.core_request(&json!({"op":"node.rename", "id":left, "name":"Renamed Left"}));
        assert_eq!(response["succeeded"], true);
        let response = rig.controller.core_request(&json!({"op":"parameter.create", "name":"Unrelated", "dimensions":1}));
        assert_eq!(response["succeeded"], true);
        rig.draw();
        let output = rig.draw();
        assert!(texts(&output).iter().any(|t| t.contains("already applied")), "{:?}", texts(&output));
        assert!(find(&output, Role::Button, "Apply reviewed split").is_none());
        rig.controller.core_request(&json!({"op": "undo"}));
        rig.controller.core_request(&json!({"op": "undo"}));
        rig.controller.core_request(&json!({"op": "undo"}));
        rig.draw();
        assert_eq!(rig.controller.snapshot()["partSplit"]["applied"], json!(false));
        rig.controller.core_request(&json!({"op": "redo"}));
        rig.draw();
        assert_eq!(rig.controller.snapshot()["partSplit"]["applied"], json!(true));
        assert!(find(&rig.draw(), Role::Button, "Apply reviewed split").is_none());
    }

    #[test]
    fn a_stale_click_is_disarmed_by_one_frame() {
        let mut rig = Rig::new("split-stale");
        left_right(&mut rig);
        let laid_out = rig.draw();
        let at = center(&laid_out, Role::Button, "Apply reviewed split");
        rig.set("Left", [0, 0, 2, 8]);
        let revision = rig.controller.snapshot()["revision"].as_u64().unwrap();
        let press = |pressed| egui::Event::PointerButton {
            pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        let frame = rig.harness.ctx.cumulative_frame_nr();
        let (panel, controller) = (&mut rig.panel, &mut rig.controller);
        let mut passes = 0;
        let output = rig.harness.frame(vec![egui::Event::PointerMoved(at), press(true), press(false)], |ctx| {
            passes += 1;
            egui::CentralPanel::default().show(ctx, |ui| { panel.show(ui, controller); });
            if passes == 1 { ctx.request_discard("test same-frame draft freshness"); }
            assert_eq!(ctx.cumulative_frame_nr(), frame);
        });
        assert!(passes >= 2);
        assert!(texts(&output).iter().any(|t| t.contains("Left") && t.contains("16")), "{:?}", texts(&output));
        assert_eq!(rig.controller.snapshot()["revision"].as_u64().unwrap(), revision,
            "no document edit from a stale click");
        rig.draw();
        rig.click(Role::Button, "Apply reviewed split");
        assert_eq!(rig.controller.snapshot()["partSplit"]["applied"], json!(true));
    }

    #[test]
    fn a_different_plan_can_append_after_review() {
        let mut rig = Rig::new("split-append");
        left_right(&mut rig);
        rig.draw();
        rig.click(Role::Button, "Apply reviewed split");
        rig.set("Left", [0, 0, 2, 8]);
        rig.draw();
        rig.click(Role::Button, "Apply reviewed split");
        let children = rig.controller.snapshot()["model"]["nodes"]["children"].as_array().unwrap();
        assert_eq!(children.len(), 4, "the different plan appends even with identical names");
        assert_eq!(children[0]["name"], children[2]["name"]);
    }

    #[test]
    fn referenced_removal_is_refused_and_empty_masks_cannot_apply() {
        let mut rig = Rig::new("split-refusal");
        left_right(&mut rig);
        let response = rig.controller.core_request(&json!({"op":"split.part.set", "name":"Right",
            "steps":[{"op":"part", "name":"Left"}]}));
        assert_eq!(response["succeeded"], true, "{response}");
        rig.draw();
        rig.click(Role::Button, "Left: 32 px at [0,0,4,8]");
        let before = rig.controller.snapshot().clone();
        rig.click(Role::Button, "Remove proposed part");
        assert_eq!(rig.controller.snapshot(), &before);
        assert!(!rig.panel.feedback.is_empty());
        rig.set("Right", [0, 0, 1, 1]);
        let response = rig.controller.core_request(&json!({"op":"split.part.set", "name":"Left",
            "steps":[{"op":"box", "rect":[0,0,4,8]}, {"op":"box", "rect":[4,0,4,8], "mode":"intersect"}]}));
        assert_eq!(response["succeeded"], true, "{response}");
        rig.draw();
        let before = rig.controller.snapshot().clone();
        rig.click(Role::Button, "Apply reviewed split");
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn oversized_source_downsamples_for_display_only() {
        let mut rig = Rig::new("split-bigtex2");
        left_right(&mut rig);
        rig.draw();
        let result = rig.controller.with_session(|s| s.handle_request(&json!({"op":"split.overlay"})));
        rig.harness.frame(Vec::new(), |ctx| {
            let previous = ctx.input(|input| input.max_texture_side);
            ctx.input_mut(|input| input.max_texture_side = 4);
            let texture = rig.panel.decode_overlay(ctx, &result["result"]).unwrap();
            ctx.input_mut(|input| input.max_texture_side = previous);
            rig.panel.overlay = Some((None, texture));
        });
        assert!(rig.panel.overlay.is_some());
        let (_, texture) = rig.panel.overlay.as_ref().unwrap();
        assert_eq!(texture.size(), [4, 4]);
        let plan = rig.controller.with_session(|s| s.handle_request(&json!({"op":"split.plan"})));
        assert_eq!(plan["result"]["parts"][0]["pixels"], 32);
        assert_eq!(rig.controller.snapshot()["partSplit"]["width"], 8);
        rig.panel.reset();
        assert!(rig.panel.overlay.is_none(), "reset drops the texture handle");
    }
}
