//! Editor tools whose schema and request checks live here instead of `mcp.rs` (parts C2 to C4). The window runs
//! the `editor.*` request that [`request`] makes; a host without a window refuses the tool.

use crate::mcp::{closed_schema, string_schema, tool};
use serde_json::{json, Value};

/// Name and manifest `effect` of each tool of [`tools`].
pub(crate) const TOOLS: &[(&str, &str)] = &[
    ("editor_state", "-"),
    ("editor_dialog_answer", "project-reset"),
    ("editor_autosave_list", "-"),
    ("editor_autosave_restore", "project-reset"),
    ("editor_recovery_delete", "file-write"),
    ("editor_draft_resolve", "document-edit"),
    ("editor_window_set", "editor-state"),
    ("editor_coding_agent_read", "-"),
];

/// The parts of the editor state that `include` of `editor_state` names, and the keys each one stands for.
/// `editor` and `dialog` are always there.
const STATE_PARTS: &[(&str, &[&str])] = &[
    ("document", &["document"]),
    ("selection", &["selection", "armed"]),
    ("view", &["camera", "viewCameras", "tool", "viewport", "grid", "guides", "solo", "animationOverlays", "playback",
        "timeline", "nodeTree", "formEdit", "transport", "parameterPanel", "nativeParameterPanel", "physicsPreview"]),
    ("windows", &["windows", "panels", "workspaces", "recentProjects", "quit", "commandBrowserView", "commandBrowserOperation"]),
    ("drafts", &["drafts", "live2dObjectInputs", "live2dObjectDiscard", "live2dFormInputs", "live2dFormDiscard",
        "motion3Inputs", "motion3Discard", "flipPairingInputs", "flipPairingCancel", "flipPairingView", "flipPairingOperation"]),
    ("agent", &["codingAgent", "codingAgentCancel", "codingAgentStop", "codingAgentSet", "codingAgentStart",
        "codingAgentNewSession", "codingAgentDraft", "codingAgentDraftEdit", "codingAgentSend"]),
    ("mcp", &["mcp"]),
    ("studio", &["studio"]),
    ("performance", &["performance"]),
];

/// Every answer of a dialog; the open dialog names those it takes.
const ANSWERS: &[&str] = &["save", "discard", "cancel", "restore", "confirm", "accept"];

/// The panels that hold drafts (`drafts` in `editor_ui/drafts.rs`).
const DRAFT_PANELS: &[&str] = &["mediaTracks", "strokes", "recognition", "can3Key", "can3Curve", "can3Track", "can3Scene",
    "motion3", "liveForms", "objects", "nodeName", "can3Value", "bindingValues", "sequence", "physicsGroups", "windows",
    "meshEdit", "depthEdit", "animation", "timeline", "parameters", "merge"];
const DRAFT_ACTIONS: &[&str] = &["discard", "apply", "undo", "redo"];
const SETTINGS_PAGES: &[&str] = &["look", "files", "shortcuts", "integration"];

/// Definitions, made with `mcp::tool` and `mcp::closed_schema`.
pub(crate) fn tools() -> Vec<Value> {
    let parts: Vec<&str> = STATE_PARTS.iter().map(|(part, _)| *part).collect();
    let revision = || json!({"type": "integer", "minimum": 0});
    vec![
        tool("editor_state", "Read: the editor state of resource://soul2d/editor/state, for clients that only use tools. \
             include picks parts of it; without include everything but performance is returned. dialog is the dialog that waits for an \
             answer (editor_dialog_answer), or null. Without a window it has editor false and document only.",
            closed_schema(&[("include", json!({"type": "array", "uniqueItems": true,
                "items": {"type": "string", "enum": parts}}))], &[])),
        tool("editor_dialog_answer", "Action: answer the dialog in editor_state.dialog as its buttons do. \
             expectedDialogIdentity is dialog.identity and answer one of dialog.answers. path is needed for save when \
             dialog.needsPath is true, and for accept. discard of unsaved changes and confirm need expectedRevision, \
             the current document revision. Returns the dialog that follows, or null. Not for the \
             built-in coding agent: there the person answers. Editor only.",
            closed_schema(&[("expectedDialogIdentity", string_schema()),
                ("answer", json!({"type": "string", "enum": ANSWERS})),
                ("path", string_schema()), ("expectedRevision", revision())], &["expectedDialogIdentity", "answer"])),
        tool("editor_autosave_list", "Read: the autosaves of saved projects, newest first. Each item has id, project (its \
             path), savedAt and bytes. editor_recovery_list has those of documents that were never saved. Editor only.",
            closed_schema(&[], &[])),
        tool("editor_autosave_restore", "Action: open the autosave with this id (from editor_autosave_list) as its \
             project. The project file stays as it is until save. Unsaved changes of the open document refuse this unless \
             discardUnsaved is true and expectedRevision is the current revision. Editor only.",
            closed_schema(&[("id", string_schema()), ("discardUnsaved", json!({"type": "boolean"})),
                ("expectedRevision", revision())], &["id"])),
        tool("editor_recovery_delete", "Action: delete the recovery snapshot with this id and identity (both from \
             editor_recovery_list). This cannot be undone. The snapshot of an editor that still runs is refused. \
             Editor only.",
            closed_schema(&[("id", string_schema()), ("expectedIdentity", string_schema())], &["id", "expectedIdentity"])),
        tool("editor_draft_resolve", "Edit: resolve an open draft of editor_state.drafts as the panel's own button does. \
             panel and expectedIdentity are those of the draft, action one of its actions: apply writes the input to the \
             document, discard drops it, undo and redo step through unapplied mesh or depth edits. Returns the drafts \
             that are still open. The built-in coding agent needs approval, and may only discard recognition. \
             Editor only.",
            closed_schema(&[("panel", json!({"type": "string", "enum": DRAFT_PANELS})),
                ("action", json!({"type": "string", "enum": DRAFT_ACTIONS})),
                ("expectedIdentity", string_schema()), ("expectedRevision", revision())],
                &["panel", "action", "expectedIdentity"])),
        tool("editor_window_set", "Action: set the parts of the editor window that have no tool of their own, and return \
             the new state of each part named. Give at least one. mode opens Edit Mesh or Edit Depth for target (a node \
             UUID, by default the selected node), or leaves it; unapplied edits refuse that. mode, tool and toolOptions \
             are set in this order, so one call can enter a mode and prepare its tool; when one is refused, those \
             before it and settings closed stay set. toolOptions takes the keys that editor_state.tool.options lists. welcome done also marks the quick setup as done. Editor only. Not a \
             document edit.",
            closed_schema(&[("settings", json!({"type": "string", "enum": ["open", "closed"]})),
                ("settingsPage", json!({"type": "string", "enum": SETTINGS_PAGES})),
                ("welcome", json!({"type": "string", "enum": ["open", "done"]})),
                ("nodeTree", closed_schema(&[("filter", string_schema()), ("reverse", json!({"type": "boolean"})),
                    ("follow", json!({"type": "boolean"}))], &[])),
                ("mode", json!({"type": "string", "enum": ["model", "mesh", "depth"]})),
                ("target", json!({"type": "integer", "minimum": 0})),
                ("tool", string_schema()), ("toolOptions", json!({"type": "object"})),
                ("formEdit", json!({"type": "boolean"}))], &[])),
        tool("editor_coding_agent_read", "Read: the conversation of the built-in coding agent. items has the entries from \
             index since on (default 0), at most limit (1 to 200, default 50); text is cut at 4,000 characters. next is \
             the since of the next call; while the agent still writes it names the last entry again. plan, status, error \
             and pendingPermission are the present ones. Only a person can answer a permission request. Editor only.",
            closed_schema(&[("since", json!({"type": "integer", "minimum": 0})),
                ("limit", json!({"type": "integer", "minimum": 1, "maximum": 200}))], &[])),
    ]
}

/// The `editor.*` request of a call to a tool of [`TOOLS`], or why its arguments are wrong; `None` for other tools.
/// The arguments the schema requires are there and none is undeclared.
pub(crate) fn request(name: &str, arguments: &Value) -> Option<Result<Value, String>> {
    let op = match name {
        "editor_state" => "editor.state",
        "editor_dialog_answer" => "editor.dialog.answer",
        "editor_autosave_list" => "editor.autosave.list",
        "editor_autosave_restore" => "editor.autosave.restore",
        "editor_recovery_delete" => "editor.recovery.delete",
        "editor_draft_resolve" => "editor.draft.resolve",
        "editor_window_set" => "editor.window.set",
        "editor_coding_agent_read" => "editor.coding_agent.read",
        // `mcp.rs` defines these two; the discard fields are checked by `host_guard::replacement`.
        "editor_quit" => "editor.quit",
        "editor_recovery_restore" => "editor.recovery.restore",
        _ => return None,
    };
    Some(checked(name, arguments).map(|()| {
        let mut request = arguments.clone();
        request["op"] = json!(op);
        request
    }))
}

fn checked(name: &str, arguments: &Value) -> Result<(), String> {
    match name {
        "editor_draft_resolve" => return checked_draft(arguments),
        "editor_window_set" => return checked_window(arguments),
        "editor_coding_agent_read" => {
            if arguments.get("since").is_some_and(|since| !since.is_u64()) {
                return Err("since must be a nonnegative integer".into());
            }
            if arguments.get("limit").is_some_and(|limit| !limit.as_u64().is_some_and(|limit| (1..=200).contains(&limit))) {
                return Err("limit must be an integer from 1 to 200".into());
            }
            return Ok(());
        }
        _ => {}
    }
    let (listed, longest) = if name == "editor_autosave_restore" { ("an autosave id (editor_autosave_list)", 512) }
        else { ("a recovery snapshot id (editor_recovery_list)", 255) };
    for (key, what) in [("id", listed), ("expectedIdentity", "the identity in editor_recovery_list"),
        ("expectedDialogIdentity", "dialog.identity of the editor state")] {
        if arguments.get(key).is_some_and(|value| value.as_str().is_none_or(|text| text.is_empty() || text.len() > longest)) {
            return Err(format!("{key} must be {what}"));
        }
    }
    if arguments.get("answer").is_some_and(|answer| !answer.as_str().is_some_and(|answer| ANSWERS.contains(&answer))) {
        return Err(format!("answer must be one of {}", ANSWERS.join(", ")));
    }
    if arguments.get("path").is_some_and(|path| path.as_str().is_none_or(|path| path.trim().is_empty())) {
        return Err("path must be a nonempty string".into());
    }
    if let Some(include) = arguments.get("include") {
        let known = |part: &Value| part.as_str().is_some_and(|part| STATE_PARTS.iter().any(|(name, _)| *name == part));
        if !include.as_array().is_some_and(|parts| parts.iter().all(known)) {
            let parts: Vec<&str> = STATE_PARTS.iter().map(|(part, _)| *part).collect();
            return Err(format!("include must list parts out of {}", parts.join(", ")));
        }
    }
    Ok(())
}

fn one_of(arguments: &Value, key: &str, allowed: &[&str]) -> Result<(), String> {
    if arguments.get(key).is_some_and(|value| !value.as_str().is_some_and(|value| allowed.contains(&value))) {
        return Err(format!("{key} must be one of {}", allowed.join(", ")));
    }
    Ok(())
}

fn checked_draft(arguments: &Value) -> Result<(), String> {
    one_of(arguments, "panel", DRAFT_PANELS)?;
    one_of(arguments, "action", DRAFT_ACTIONS)?;
    if arguments["expectedIdentity"].as_str().is_none_or(|text| text.is_empty() || text.len() > 255) {
        return Err("expectedIdentity must be the identity of the draft in editor_state.drafts".into());
    }
    if arguments.get("expectedRevision").is_some_and(|revision| !revision.is_u64()) {
        return Err("expectedRevision must be a nonnegative integer".into());
    }
    Ok(())
}

fn checked_window(arguments: &Value) -> Result<(), String> {
    if arguments.as_object().is_none_or(serde_json::Map::is_empty) {
        return Err("give at least one part of the window to set".into());
    }
    one_of(arguments, "settings", &["open", "closed"])?;
    one_of(arguments, "settingsPage", SETTINGS_PAGES)?;
    one_of(arguments, "welcome", &["open", "done"])?;
    one_of(arguments, "mode", &["model", "mesh", "depth"])?;
    if arguments["settings"] == "closed" && arguments.get("settingsPage").is_some() {
        return Err("settingsPage needs the Settings window; leave out settings or give open".into());
    }
    if let Some(tree) = arguments.get("nodeTree") {
        let tree = tree.as_object().filter(|tree| !tree.is_empty()).ok_or("nodeTree must have filter, reverse or follow")?;
        for (key, value) in tree {
            match key.as_str() {
                "filter" if value.as_str().is_some_and(|text| text.len() <= 255) => {}
                "filter" => return Err("nodeTree.filter must be a string of at most 255 bytes".into()),
                "reverse" | "follow" if value.is_boolean() => {}
                "reverse" | "follow" => return Err(format!("nodeTree.{key} must be a boolean")),
                _ => return Err(format!("unknown argument(s) for nodeTree: {}", crate::mcp::echoed([key.as_str()]))),
            }
        }
    }
    if arguments.get("target").is_some() && !matches!(arguments["mode"].as_str(), Some("mesh" | "depth")) {
        return Err("target goes with mode mesh or depth".into());
    }
    if arguments.get("target").is_some_and(|target| target.as_u64().is_none_or(|id| u32::try_from(id).is_err())) {
        return Err("target must be an integer UUID".into());
    }
    if arguments.get("tool").is_some_and(|tool| tool.as_str().is_none_or(str::is_empty)) {
        return Err("tool must be a nonempty string".into());
    }
    if arguments.get("toolOptions").is_some_and(|options| options.as_object().is_none_or(serde_json::Map::is_empty)) {
        return Err("toolOptions must be an object of tool options".into());
    }
    if arguments.get("formEdit").is_some_and(|on| !on.is_boolean()) {
        return Err("formEdit must be a boolean".into());
    }
    Ok(())
}

/// Leaves out of an editor state what `include` does not name. Without `include` only `performance` goes: it changes
/// with every frame, and clients compare states.
pub(crate) fn keep_included(state: &mut Value, include: &Value) {
    let include = include.as_array();
    let named = |key: &str| STATE_PARTS.iter().find(|(_, keys)| keys.contains(&key))
        .is_none_or(|(part, _)| include.map_or(*part != "performance", |include| include.iter().any(|name| name == part)));
    if let Some(state) = state.as_object_mut() {
        state.retain(|key, _| named(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_keeps_its_parts_and_the_dialog() {
        let mut state = json!({"editor": true, "dialog": null, "document": {}, "camera": {}, "drafts": {}});
        keep_included(&mut state, &json!(["view"]));
        assert_eq!(state, json!({"editor": true, "dialog": null, "camera": {}}));
    }

    #[test]
    fn wrong_argument_types_are_named() {
        let refused = |name, arguments: Value| request(name, &arguments).unwrap().unwrap_err();
        assert!(refused("editor_state", json!({"include": ["camera"]})).starts_with("include"));
        assert!(refused("editor_dialog_answer", json!({"expectedDialogIdentity": "a", "answer": "yes"})).starts_with("answer"));
        assert!(refused("editor_autosave_restore", json!({"id": 1})).starts_with("id"));
        assert!(refused("editor_draft_resolve", json!({"panel": "all", "action": "apply", "expectedIdentity": "a"})).starts_with("panel"));
        assert!(refused("editor_draft_resolve", json!({"panel": "merge", "action": "save", "expectedIdentity": "a"})).starts_with("action"));
        assert!(refused("editor_draft_resolve", json!({"panel": "merge", "action": "apply", "expectedIdentity": ""})).starts_with("expectedIdentity"));
        for (arguments, start) in [(json!({}), "give at least one"), (json!({"nodeTree": {"sort": true}}), "unknown argument(s) for nodeTree: sort"),
            (json!({"target": 2}), "target goes with"), (json!({"settings": "closed", "settingsPage": "look"}), "settingsPage"),
            (json!({"mode": "draw"}), "mode"), (json!({"toolOptions": []}), "toolOptions")] {
            assert!(refused("editor_window_set", arguments.clone()).starts_with(start), "{arguments}");
        }
        assert!(refused("editor_coding_agent_read", json!({"limit": 201})).starts_with("limit"));
        assert!(refused("editor_dialog_answer", json!({"expectedDialogIdentity": "a", "answer": "save", "path": " "})).starts_with("path"));
    }
}
