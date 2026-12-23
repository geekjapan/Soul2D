//! The open drafts of the panels as one list, so that `editor_state.drafts`, `editor_draft_resolve` and every
//! refusal over an open draft say the same (part C3).
#![allow(dead_code)] // part C3 implements the trait for each panel

use serde_json::{json, Value};
use soul2d_core::editor_controller::EditorController;

pub(crate) const PANELS: [&str; 18] = [
    "nodeName", "bindingValues", "meshEdit", "depthEdit", "can3Value", "can3Scene", "can3Track", "can3Curve", "can3Key",
    "motion3", "liveForms", "objects", "mediaTracks", "strokes", "recognition", "sequence", "physicsGroups", "windows",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DraftAction {
    Apply,
    Discard,
    Undo,
    Redo,
}

impl DraftAction {
    pub(crate) const ALL: [Self; 4] = [Self::Apply, Self::Discard, Self::Undo, Self::Redo];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Apply => "apply",
            Self::Discard => "discard",
            Self::Undo => "undo",
            Self::Redo => "redo",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.as_str() == text)
    }
}

pub(crate) trait Draft {
    /// One of [`PANELS`].
    fn panel(&self) -> &'static str;
    /// Changes with every input, from `InputEpochs`.
    fn identity(&self) -> String;
    fn dirty(&self) -> bool;
    fn actions(&self) -> Vec<DraftAction>;
    fn summary(&self) -> String;
    /// Runs the function of the panel's own button.
    fn resolve(&mut self, controller: &mut EditorController, action: DraftAction) -> Result<(), String>;
}

/// The entry of `editor_state.drafts`.
pub(crate) fn describe(draft: &dyn Draft) -> Value {
    json!({
        "panel": draft.panel(),
        "identity": draft.identity(),
        "dirty": draft.dirty(),
        "actions": draft.actions().into_iter().map(DraftAction::as_str).collect::<Vec<_>>(),
        "summary": draft.summary(),
    })
}
