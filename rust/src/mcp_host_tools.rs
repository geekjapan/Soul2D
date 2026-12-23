//! Tools about the host rather than the document: `wait_for_change`, `host_shutdown`, `recovery_list` and
//! `recovery_restore`. A host answers `wait_for_change` before it reaches a session and closes after it answered
//! `host_shutdown`; what is here answers them for a session without a host.

use crate::caller::Surface;
use crate::mcp::{closed_schema, string_schema, tool, ModuleTool};
use crate::{autosave, Session};
use serde_json::{json, Value};
use std::path::Path;
use std::time::UNIX_EPOCH;

const fn row(name: &'static str, op: &'static str, effect: &'static str) -> ModuleTool {
    ModuleTool { name, op, effect, native: true, animation: true, pending_deform: true }
}

pub(crate) const TOOLS: &[ModuleTool] = &[
    row("wait_for_change", "host.wait", "-"),
    row("host_shutdown", "host.shutdown", "application-lifecycle"),
    row("recovery_list", "recovery.list", "-"),
    ModuleTool { pending_deform: false, ..row("recovery_restore", "recovery.restore", "project-reset") },
];

pub(crate) fn tools() -> Vec<Value> {
    let described = |mut schema: Value, text: &str| {
        schema["description"] = json!(text);
        schema
    };
    let discard = || described(json!({"type": "boolean"}),
        "Throw away unsaved changes of the open document. Needs expectedRevision. Default false.");
    let revision = || described(json!({"type": "integer", "minimum": 0}),
        "Refuse the call if the document revision is another one.");
    vec![
        tool("wait_for_change",
            "Wait until something changes in this host: an edit by a person or another client, a preview value, the \
             selection, playback, a dialog, a draft, a background job or the Studio. Answers {seq, events, reset, \
             timedOut} as soon as there is an event. Pass seq as sinceSeq of the next call to miss nothing. reset \
             means that events were lost: read the state again.",
            closed_schema(&[
                ("sinceSeq", described(json!({"type": "integer", "minimum": 0}),
                    "Number of the last event you know. Without it only events from now on count.")),
                ("types", described(json!({"type": "array", "items": {"type": "string", "enum": crate::events::EVENT_TYPES}}),
                    "Wait for these types of event only. Default: all.")),
                ("timeoutMs", described(json!({"type": "integer", "minimum": 0, "maximum": crate::http_front::MAX_WAIT_MS}),
                    "Longest wait in milliseconds. Default 10000.")),
            ], &[])),
        tool("host_shutdown",
            "Close this soul2d-core host after its answer. Refused while the document has unsaved changes, unless \
             discardUnsaved is true. The editor closes with editor_quit.",
            closed_schema(&[("discardUnsaved", discard()), ("expectedRevision", revision())], &[])),
        tool("recovery_list",
            "List the snapshots of unsaved work that soul2d-core hosts and editors left behind, newest first: \
             {snapshots: [{id, format, savedAt (Unix seconds), bytes}]}. A running host also has one while its \
             document has unsaved changes.",
            closed_schema(&[], &[])),
        tool("recovery_restore",
            "Open a snapshot from recovery_list as an untitled document with unsaved changes. Save it under a new path \
             to keep it.",
            closed_schema(&[
                ("id", described(string_schema(), "id of an entry of recovery_list.")),
                ("discardUnsaved", discard()),
                ("expectedRevision", revision()),
            ], &["id"])),
    ]
}

pub(crate) fn dispatch(session: &mut Session, op: &str, request: &Value) -> Option<Result<Value, String>> {
    Some(match op {
        // No host: nothing can change while this session answers.
        "host.wait" => Ok(json!({"seq": 0, "events": [], "reset": false, "timedOut": true})),
        "host.shutdown" => check_revision(session, request).and_then(|()| {
            if session.caller.headless && matches!(session.caller.surface, Surface::Mcp | Surface::Api) {
                Ok(json!({"closing": true}))
            } else {
                Err("host_shutdown closes a soul2d-core host; in the editor use editor_quit".into())
            }
        }),
        "recovery.list" => config_dir(session).and_then(list),
        "recovery.restore" => check_revision(session, request).and_then(|()| restore(session, request)),
        _ => return None,
    })
}

fn check_revision(session: &mut Session, request: &Value) -> Result<(), String> {
    match request.get("expectedRevision").and_then(Value::as_u64) {
        Some(expected) if expected != session.revision => Err(session.fail("revision_conflict", "model edit revision conflict",
            json!({"expected": expected, "actual": session.revision}))),
        _ => Ok(()),
    }
}

/// The editor offers the snapshots itself and keeps track of the one it restored.
fn config_dir(session: &Session) -> Result<&Path, String> {
    if !session.caller.headless {
        return Err("in the editor use editor_recovery_list and editor_recovery_restore".into());
    }
    session.config_dir.as_deref().ok_or_else(|| "this host has no settings directory".into())
}

fn list(config_dir: &Path) -> Result<Value, String> {
    let snapshots: Vec<Value> = autosave::list_recovery(config_dir)?.iter().filter_map(|path| {
        let facts = path.metadata().ok()?;
        let saved = facts.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(json!({"id": path.file_name()?.to_str()?, "format": path.extension()?.to_str()?, "savedAt": saved.as_secs(),
            "bytes": facts.len()}))
    }).collect();
    Ok(json!({"snapshots": snapshots}))
}

fn restore(session: &mut Session, request: &Value) -> Result<Value, String> {
    let id = request["id"].as_str().ok_or("id must be a string")?;
    let snapshots = autosave::list_recovery(config_dir(session)?)?;
    let Ok(path) = autosave::recovery_named(&snapshots, id) else {
        return Err(session.fail("not_found", "there is no such recovery snapshot", json!({})));
    };
    // Some errors name the file; the caller only knows the id.
    session.op_open(&autosave::recovery_open_request(path)?).map_err(|error| error.replace(&*path.to_string_lossy(), id))
}
