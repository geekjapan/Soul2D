//! What changed in a host, for `GET /api/events` and `wait_for_change`.
//!
//! The owner of the session reports the state after each request; the hub turns differences into events. Waiting
//! happens on the reader's own thread and never holds the owner.

use crate::studio_host::DocumentInfo;
use crate::Session;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The `type` of every event but `reset`.
pub const EVENT_TYPES: [&str; 8] = ["document", "pose", "selection", "playback", "dialog", "draft", "job", "studio"];
const RING: usize = 512;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HostState {
    pub revision: u64,
    pub pose_revision: u64,
    pub format: String,
    pub project_path: Option<PathBuf>,
    pub modified: bool,
    /// Hash of the selection.
    pub selection: u64,
    pub playing: bool,
    /// Identity of the open dialog.
    pub dialog: Option<String>,
    /// Identities of the open drafts.
    pub drafts: Vec<String>,
    /// Id and state of the background jobs.
    pub jobs: Vec<(String, String)>,
    pub studio: Option<String>,
    /// The operation and the client that led to this state.
    pub op: String,
    pub client: String,
}

impl HostState {
    /// The document fields of `session`, its last operation and its caller, so ask inside `with_caller`. The host
    /// fills in the rest. It compares the document with its saved state: once per request, not once per frame.
    pub fn of(session: &Session) -> Self {
        Self {
            revision: session.revision,
            format: session.document.format().to_string(),
            project_path: session.file_path.clone(),
            modified: session.is_modified(),
            op: session.history_op.clone(),
            client: session.caller.client.clone(),
            ..Self::default()
        }
    }

    pub fn document(&self) -> Option<DocumentInfo> {
        Some(DocumentInfo { path: self.project_path.clone()?, modified: self.modified })
    }

    /// The type and the extra fields of each event that leads from `before` to `self`.
    fn changes(&self, before: &Self) -> Vec<(&'static str, Value)> {
        let mut changes = Vec::new();
        let document = |state: &Self| (state.revision, state.format.clone(), state.project_path.clone(), state.modified);
        if document(self) != document(before) {
            changes.push(("document", json!({"modified": self.modified})));
        }
        // Every edit moves the pose revision too; the document event already says so.
        if self.pose_revision != before.pose_revision && self.revision == before.revision {
            changes.push(("pose", json!({})));
        }
        if self.selection != before.selection {
            changes.push(("selection", json!({})));
        }
        if self.playing != before.playing {
            changes.push(("playback", json!({"playing": self.playing})));
        }
        if self.dialog != before.dialog {
            changes.push(("dialog", json!({"dialog": self.dialog})));
        }
        if self.drafts != before.drafts {
            changes.push(("draft", json!({"drafts": self.drafts})));
        }
        for (id, state) in self.jobs.iter().filter(|job| !before.jobs.contains(job)) {
            changes.push(("job", json!({"job": id, "state": state})));
        }
        if self.studio != before.studio {
            changes.push(("studio", json!({"studio": self.studio})));
        }
        changes
    }
}

/// What [`EventHub::wait`] found. `seq` is where the next wait continues.
#[derive(Clone, Debug, PartialEq)]
pub struct Waited {
    pub seq: u64,
    pub events: Vec<Value>,
    /// Events between the asked position and the first one here are lost: read the state again.
    pub reset: bool,
    pub timed_out: bool,
}

#[derive(Default)]
struct Ring {
    state: Option<HostState>,
    seq: u64,
    events: VecDeque<Value>,
}

#[derive(Default)]
pub struct EventHub {
    ring: Mutex<Ring>,
    changed: Condvar,
}

impl EventHub {
    fn ring(&self) -> MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The owner calls this after each request and, in the editor, once per frame. The first call sets the state
    /// that later ones are compared with.
    pub fn observe(&self, now: HostState) {
        let mut ring = self.ring();
        let changes = ring.state.as_ref().map(|before| now.changes(before)).unwrap_or_default();
        for (kind, fields) in changes {
            ring.seq += 1;
            let mut event = json!({"seq": ring.seq, "type": kind, "revision": now.revision,
                "poseRevision": now.pose_revision, "op": now.op, "client": now.client});
            event.as_object_mut().unwrap().extend(fields.as_object().cloned().unwrap_or_default());
            if ring.events.len() == RING {
                ring.events.pop_front();
            }
            ring.events.push_back(event);
            self.changed.notify_all();
        }
        ring.state = Some(now);
    }

    /// The last observed state; `None` before the first [`EventHub::observe`].
    pub fn latest(&self) -> Option<HostState> {
        self.ring().state.clone()
    }

    /// The number of the last event; 0 before the first.
    pub fn seq(&self) -> u64 {
        self.ring().seq
    }

    /// Blocks until an event after `since` is of one of `types` (none given: any type), or `timeout` passes.
    pub fn wait(&self, since: u64, types: &[String], timeout: Duration) -> Waited {
        let deadline = Instant::now() + timeout;
        let mut ring = self.ring();
        loop {
            // Also a position from an earlier run of the host.
            let reset = since > ring.seq || ring.seq - since > ring.events.len() as u64;
            let events: Vec<Value> = ring.events.iter()
                .filter(|event| reset || event["seq"].as_u64() > Some(since))
                .filter(|event| types.is_empty() || types.iter().any(|kind| event["type"] == *kind))
                .cloned()
                .collect();
            let left = deadline.saturating_duration_since(Instant::now());
            if reset || !events.is_empty() || left.is_zero() {
                return Waited { seq: ring.seq, timed_out: !reset && events.is_empty(), events, reset };
            }
            ring = self.changed.wait_timeout(ring, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_waiting_reader_gets_the_edit_and_not_the_types_it_left_out() {
        let hub = Arc::new(EventHub::default());
        let mut session = Session::new();
        hub.observe(HostState::of(&session));
        assert_eq!(hub.latest().unwrap().document(), None);
        let reader = hub.clone();
        let worker = std::thread::spawn(move || reader.wait(0, &["document".into()], Duration::from_secs(10)));
        hub.observe(HostState { playing: true, ..HostState::of(&session) });
        assert_eq!(session.handle_request(&json!({"op": "node.create", "className": "Node"}))["succeeded"], true);
        hub.observe(HostState { playing: true, ..HostState::of(&session) });
        let found = worker.join().unwrap();
        assert!(!found.reset && !found.timed_out);
        assert_eq!(found.events.len(), 1);
        assert_eq!((&found.events[0]["seq"], &found.events[0]["op"]), (&json!(2), &json!("node.create")));
        assert_eq!(hub.wait(1, &[], Duration::ZERO).events, found.events);
        assert!(hub.wait(found.seq, &[], Duration::from_millis(1)).timed_out);
    }

    #[test]
    fn a_reader_that_fell_behind_is_told_to_read_again() {
        let hub = EventHub::default();
        for revision in 0..RING as u64 + 3 {
            hub.observe(HostState { revision, ..HostState::default() });
        }
        assert_eq!(hub.seq(), RING as u64 + 2);
        assert!(hub.wait(1, &[], Duration::ZERO).reset);
        let kept = hub.wait(2, &[], Duration::ZERO);
        assert_eq!((kept.reset, kept.events.len()), (false, RING));
        assert!(hub.wait(9999, &[], Duration::from_secs(10)).reset, "a position from another run");
    }
}
