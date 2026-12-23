//! The open drafts of the panels as one list. The editor state, `editor_draft_resolve` and every refusal over an open
//! draft read it, so they cannot disagree.

use super::*;
use soul2d_core::api_error::ApiError;
use std::hash::{DefaultHasher, Hash, Hasher};

/// The built-in coding agent may only discard this draft.
pub(super) const RECOGNITION_IS_PERSONAL: &str =
    "Recognition needs human review. Use Apply reviewed roles in Part recognition.";

/// One open draft.
pub(super) struct Draft {
    pub(super) panel: &'static str,
    /// It holds input the document does not have. An editing mode without edits is open, but not dirty.
    pub(super) dirty: bool,
    /// It holds up a save and the closing of the window. Every dirty draft holds up a replacement of the document.
    pub(super) holds_save: bool,
    /// What a save answers while the draft is open.
    pub(super) refusal: &'static str,
}

impl EditorView<'_> {
    /// The open drafts, the one a refusal names first.
    pub(super) fn drafts(&self, controller: &EditorController) -> Vec<Draft> {
        let mut drafts = Vec::new();
        let mut add = |panel, dirty: bool, open: bool, holds_save, refusal| {
            if open || dirty {
                drafts.push(Draft { panel, dirty, holds_save, refusal });
            }
        };
        let own = match controller.draft_view() { Some(DraftView::NodeName { .. }) | None => "nodeName", _ => "can3Value" };
        for (panel, dirty, refusal) in [
            ("mediaTracks", self.media_tracks.has_draft(), "Set or reset the media fields before saving."),
            ("strokes", self.strokes.has_draft(), "Apply or discard the stroke draft before saving."),
            ("recognition", self.recognition.has_draft(), "Apply or discard the proposed part roles before saving."),
            ("can3Key", self.can3_key_draft.is_some(), CAN3_KEY_DRAFT_MESSAGE),
            ("can3Curve", self.can3_curve_draft.as_ref().is_some_and(Can3CurveDraft::is_dirty), CAN3_CURVE_DRAFT_MESSAGE),
            ("can3Track", self.can3_track_draft.as_ref().is_some_and(Can3TrackDraft::is_dirty), CAN3_TRACK_DRAFT_MESSAGE),
            ("can3Scene", self.can3_scene_draft.is_dirty(), CAN3_SCENE_DRAFT_MESSAGE),
            ("motion3", self.motion3.has_draft(), MOTION3_DRAFT_MESSAGE),
            ("liveForms", self.forms.has_draft(), FORM_DRAFT_MESSAGE),
            ("objects", self.objects.has_draft(), OBJECT_DRAFT_MESSAGE),
            (own, controller.draft_dirty(), soul2d_core::editor_controller::FILE_OP_BLOCKED_MESSAGE),
            ("bindingValues", self.parameters.values.has_draft() || self.parameters.values.editing_trs(), VALUE_DRAFT_MESSAGE),
            ("sequence", self.sequence_panel.has_draft(), "Set or reset the image sequence fields before saving"),
            ("physicsGroups", self.physics_groups.has_draft(), "Finish the open field in Physics groups before saving"),
            ("windows", self.windows.has_document_draft(), "Save or cancel the flip pairs before saving"),
        ] {
            add(panel, dirty, false, true, refusal);
        }
        add("meshEdit", self.mesh_tools.can_undo_edit(), self.mesh_tools.editing(), true, TOOL_EDITS_MESSAGE);
        add("depthEdit", self.depth_tools.can_undo_edit(), self.depth_tools.editing(), true, TOOL_EDITS_MESSAGE);
        let timeline = self.timeline_value_draft.is_some() || self.timeline_tension_draft.is_some()
            || self.timeline_weight_draft.is_some() || self.form_time_draft.is_some() || self.marker_dirty(controller.snapshot());
        for (panel, dirty) in [("animation", self.animation_draft.has_draft()), ("timeline", timeline),
            ("parameters", self.parameters.has_draft()),
            ("merge", self.tools.merge.planned.is_some() || !self.tools.merge.rows.is_empty())] {
            add(panel, dirty, false, false, DRAFT_BLOCKS_MESSAGE);
        }
        drafts
    }

    fn marker_dirty(&self, snapshot: &Value) -> bool {
        self.marker_at.as_ref().is_some_and(|(name, frame)| {
            let markers = timeline_markers(snapshot, name);
            *self.marker_to != *frame || self.marker_text.as_str() != markers.iter()
                .find(|marker| marker.frame == *frame).map_or("", |marker| marker.text.as_str())
        })
    }

    /// The first draft that holds input.
    pub(super) fn dirty_draft(&self, controller: &EditorController) -> Option<Draft> {
        self.drafts(controller).into_iter().find(|draft| draft.dirty)
    }

    /// `drafts` of the editor state. Typed text stays in the window, except the name of a node: the other panels hold
    /// input that a client reads back from the document once it is applied.
    pub(super) fn draft_state(&self, controller: &EditorController) -> Vec<Value> {
        self.drafts(controller).iter().map(|draft| {
            let (content, actions, summary) = match draft.panel {
                "nodeName" | "can3Value" => (format!("{:?}", controller.draft_view()), vec!["apply", "discard"], match controller.draft_view() {
                    Some(DraftView::NodeName { original, value, .. }) => format!("{} -> {}", short(original), short(value)),
                    Some(DraftView::Can3SoundVolume { .. }) => "Fixed volume of a CAN3 sound track".into(),
                    _ => "Value of a CAN3 key".into(),
                }),
                "bindingValues" => {
                    let values = &self.parameters.values;
                    let actions = if values.apply_request().is_ok() { vec!["apply", "discard"] } else { vec!["discard"] };
                    (values.content(), actions, "Values of a binding at the armed keypoint".into())
                }
                "meshEdit" => {
                    let tools = &self.mesh_tools;
                    let mut actions = if draft.dirty { vec!["apply", "discard", "undo"] } else { vec!["discard"] };
                    if tools.can_redo_edit() { actions.push("redo"); }
                    (tools.content(), actions, format!("{} unapplied mesh edits", tools.edits()))
                }
                "depthEdit" => {
                    let tools = &self.depth_tools;
                    let mut actions = if draft.dirty { vec!["apply", "discard", "undo"] } else { vec!["discard"] };
                    if tools.can_redo_edit() { actions.push("redo"); }
                    (tools.content(), actions, format!("{} unapplied depth edits", tools.edits()))
                }
                "can3Scene" => (format!("{:?}", self.can3_scene_draft), vec!["apply", "discard"], "New CAN3 scene".into()),
                "can3Track" => (format!("{:?}", self.can3_track_draft), vec!["apply", "discard"], "New CAN3 track".into()),
                "can3Curve" => (format!("{:?}", self.can3_curve_draft), vec!["apply", "discard"], "New CAN3 curve".into()),
                "can3Key" => (format!("{:?}", self.can3_key_draft), vec!["apply", "discard"], "New CAN3 key".into()),
                "motion3" => (self.motion3.content(), vec!["apply", "discard"], "Point or parameter bindings of a Motion3 motion".into()),
                "liveForms" => (self.forms.content(), vec!["apply", "discard"], "Values and settings of a Live2D form".into()),
                "objects" => (self.objects.content(), vec!["apply", "discard"], "Fields of a Live2D object".into()),
                "mediaTracks" => (self.media_tracks.content(), vec!["apply", "discard"], "Key of an image or sound track".into()),
                "strokes" => (self.strokes.content(), vec!["apply", "discard"], "Stroke".into()),
                "recognition" => (self.recognition.content(), vec!["apply", "discard"], "Proposed part roles".into()),
                "sequence" => (self.sequence_panel.content(), vec!["apply", "discard"], "Image placement, timing or frame step".into()),
                "physicsGroups" => {
                    let names = self.physics_groups.names_only();
                    (self.physics_groups.content(), if names { vec!["apply", "discard"] } else { vec!["discard"] },
                        if names { "Names of physics groups" } else { "A physics value being changed" }.into())
                }
                "windows" => (self.windows.flip_view_identity().unwrap_or_default(), vec!["apply", "discard"], "Flip pairs".into()),
                "animation" => (self.animation_draft.request().to_string(), vec!["apply", "discard"], "Animation settings".into()),
                "timeline" => (format!("{:?}", (&self.timeline_value_draft, &self.timeline_tension_draft, &self.timeline_weight_draft,
                    &self.form_time_draft, &self.marker_text, &self.marker_to)), vec!["discard"], "Typed value or marker on the timeline".into()),
                "parameters" => (format!("{:?}", (&self.parameters.edit, &self.parameters.split)), vec!["discard"], "Name, axes or split of a parameter".into()),
                _ => (format!("{:?}", self.tools.merge), vec!["discard"], "PSD merge plan (merge_psd_apply applies one)".into()),
            };
            let mut identity = DefaultHasher::new();
            content.hash(&mut identity);
            json!({"panel": draft.panel, "identity": format!("{}:{:016x}", draft.panel, identity.finish()), "dirty": draft.dirty,
                "actions": actions, "summary": summary})
        }).collect()
    }

    /// `editor_draft_resolve`: does what the panel's own button does.
    pub(super) fn resolve_draft(&mut self, controller: &mut EditorController, call: &Value) -> Result<Value, String> {
        self.refuse_under_a_dialog()?;
        let revision = &controller.snapshot()["revision"];
        let expected = &call["expectedRevision"];
        if !expected.is_null() && expected != revision {
            let details = json!({"expected": expected, "actual": revision});
            return Err(controller.refuse(ApiError::with_details("revision_conflict", "The document changed since the draft was read", details)));
        }
        let drafts = self.draft_state(controller);
        let (panel, action) = (call["panel"].as_str().unwrap_or_default(), call["action"].as_str().unwrap_or_default());
        let refusal = match drafts.iter().find(|draft| draft["panel"] == panel) {
            None => Some(("not_found", NOTHING_OPEN.to_owned())),
            Some(draft) if draft["identity"] != call["expectedIdentity"] =>
                Some(("identity_conflict", "The draft changed since it was read".to_owned())),
            Some(draft) if !draft["actions"].as_array().is_some_and(|actions| actions.iter().any(|offered| offered == action)) =>
                Some(("invalid_argument", format!("This draft takes {}", draft["actions"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")))),
            Some(_) => None,
        };
        if let Some((code, message)) = refusal {
            return Err(controller.refuse(ApiError::with_details(code, message, json!({"drafts": drafts}))));
        }
        // The tools let go of their edits before the request that writes them runs.
        if action == "apply" && controller.snapshot()["deformPending"] == true {
            return Err(controller.refuse(ApiError::new("busy", "The document still finishes an earlier edit; apply the draft again")));
        }
        match (action, panel) {
            ("apply", _) => self.apply_draft(controller, panel)?,
            ("discard", _) => self.discard_draft(controller, panel)?,
            ("undo", "meshEdit") => self.mesh_tools.undo_edit(),
            ("undo", _) => self.depth_tools.undo_edit(),
            (_, "meshEdit") => self.mesh_tools.redo_edit(),
            _ => self.depth_tools.redo_edit(),
        }
        self.notice.clear();
        *self.preview_dirty = true;
        Ok(json!({"drafts": self.draft_state(controller)}))
    }

    fn apply_draft(&mut self, controller: &mut EditorController, panel: &str) -> Result<(), String> {
        match panel {
            "bindingValues" => {
                run(controller, &self.parameters.values.apply_request()?)?;
                self.parameters.values = Default::default();
            }
            "meshEdit" => match self.mesh_tools.apply() {
                Some(request) => run(controller, &request)?,
                None => return Err(self.mesh_tools.notice.clone()),
            },
            "depthEdit" => for request in self.depth_tools.apply() { run(controller, &request)?; },
            "can3Scene" => {
                let revision = controller.snapshot()["revision"].as_u64().unwrap_or_default();
                run(controller, &self.can3_scene_draft.request(revision))?;
                *self.can3_scene_draft = Can3SceneDraft::default();
                *self.native_scene_guid = newest_scene(controller.snapshot());
                *self.seek_frame = 0.0;
            }
            "can3Track" => {
                run(controller, &self.can3_track_draft.as_ref().ok_or(NOTHING_OPEN)?.request())?;
                *self.can3_track_draft = None;
            }
            "can3Curve" => {
                run(controller, &self.can3_curve_draft.as_ref().ok_or(NOTHING_OPEN)?.request())?;
                *self.can3_curve_draft = None;
            }
            "can3Key" => {
                run(controller, &self.can3_key_draft.as_ref().ok_or(NOTHING_OPEN)?.request())?;
                *self.can3_key_draft = None;
            }
            "mediaTracks" => {
                let (name, frame, request) = self.media_tracks.key_request(controller.snapshot())
                    .ok_or("The media fields hold no key that can be set")?;
                run_on_the_timeline(controller, &name, frame, &[request])?;
                self.media_tracks.reset();
            }
            "sequence" => {
                let (name, frame, requests) = self.sequence_panel.requests(controller.snapshot()).ok_or(NOTHING_OPEN)?;
                run_on_the_timeline(controller, &name, frame, &requests)?;
                self.sequence_panel.reset();
            }
            "animation" => {
                controller.pause();
                run(controller, &self.animation_draft.request())?;
                *self.animation_draft = AnimationDraft::default();
            }
            "motion3" => self.motion3.resolve_draft(controller, true)?,
            "liveForms" => self.forms.resolve_draft(controller, true)?,
            "objects" => self.objects.resolve_draft(controller, true)?,
            "strokes" => self.strokes.apply(controller)?,
            "recognition" => self.recognition.apply(controller)?,
            "physicsGroups" => self.physics_groups.apply_names(controller)?,
            "windows" => self.save_flip_draft(controller)?,
            _ => answered(&controller.apply_draft())?,
        }
        Ok(())
    }

    fn discard_draft(&mut self, controller: &mut EditorController, panel: &str) -> Result<(), String> {
        match panel {
            "bindingValues" => self.parameters.values = Default::default(),
            "meshEdit" => self.mesh_tools.cancel(),
            "depthEdit" => self.depth_tools.cancel(),
            "can3Scene" => *self.can3_scene_draft = Can3SceneDraft::default(),
            "can3Track" => *self.can3_track_draft = None,
            "can3Curve" => *self.can3_curve_draft = None,
            "can3Key" => *self.can3_key_draft = None,
            "mediaTracks" => self.media_tracks.reset(),
            "sequence" => self.sequence_panel.reset(),
            "animation" => *self.animation_draft = AnimationDraft::default(),
            "motion3" => self.motion3.resolve_draft(controller, false)?,
            "liveForms" => self.forms.resolve_draft(controller, false)?,
            "objects" => self.objects.resolve_draft(controller, false)?,
            "strokes" => *self.strokes = strokes::Panel::default(),
            "recognition" => self.recognition.discard(),
            "physicsGroups" => self.physics_groups.discard_fields(),
            "windows" => self.windows.cancel_flip_owner(),
            "timeline" => {
                *self.timeline_value_draft = None;
                *self.timeline_tension_draft = None;
                *self.timeline_weight_draft = None;
                *self.form_time_draft = None;
                *self.marker_at = None;
            }
            "parameters" => {
                self.parameters.edit = None;
                self.parameters.split = None;
            }
            "merge" => self.tools.merge.clear_plan(),
            _ => controller.discard_draft(),
        }
        Ok(())
    }

    /// The Save button of the flip pairs.
    fn save_flip_draft(&mut self, controller: &mut EditorController) -> Result<(), String> {
        use crate::editor_windows::FlipSaveResult;
        if let Some(refusal) = self.flip_save_refusal(controller) {
            return Err(refusal);
        }
        let request = self.windows.begin_flip_save(controller.snapshot(), controller.project_path())
            .map_err(|refusal| format!("Flip save refused: {}", refusal.state()))?;
        let before = browser_document(controller);
        let answer = self.write_flip_pairs(controller, &request);
        let after = browser_document(controller);
        match self.windows.finish_flip_save(request.completed(before, after.clone(), answer), &after, true) {
            FlipSaveResult::Saved => Ok(()),
            _ => Err("The flip pairs were not saved; the window says why".into()),
        }
    }

    /// Stores the flip pairs of `request` in the document.
    pub(super) fn write_flip_pairs(&mut self, controller: &mut EditorController, request: &crate::editor_windows::FlipSaveRequest)
        -> crate::editor_windows::FlipWriteAnswer {
        let before = browser_document(controller);
        let payload = request.payload();
        let response = controller.core_request(&json!({"op":"extdata.set", "key":crate::editor_windows::FLIP_CONFIG_KEY,
            "base64":payload.map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes))}));
        let answer = flip_save_answer(&response, payload, browser_document(controller) == before);
        if matches!(answer, crate::editor_windows::FlipWriteAnswer::Saved { .. }) { *self.preview_dirty = true; }
        answer
    }
}

const NOTHING_OPEN: &str = "That panel has no open draft";

fn answered(response: &Value) -> Result<(), String> {
    if response["succeeded"] == true { Ok(()) }
        else { Err(response["message"].as_str().unwrap_or("The draft could not be applied").to_owned()) }
}

fn run(controller: &mut EditorController, request: &Value) -> Result<(), String> {
    answered(&controller.core_request(request))
}

/// An edit drops the preview of the animation, so the playhead is put back as the timeline does.
fn run_on_the_timeline(controller: &mut EditorController, name: &str, frame: i64, requests: &[Value]) -> Result<(), String> {
    controller.pause();
    let outcome = requests.iter().try_for_each(|request| run(controller, request));
    controller.core_request(&timeline_seek_request(name, frame as f64));
    outcome
}
