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
/// Pose changes closer together than this become one event.
const POSE_INTERVAL: Duration = Duration::from_millis(100);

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
            pose_revision: session.pose_revision,
            format: session.document.format().to_string(),
            project_path: session.file_path.clone(),
            modified: session.is_modified(),
            op: session.history_op.clone(),
            client: session.caller.client.clone(),
            studio: studio_state(session),
            ..Self::default()
        }
    }

    /// Brings what changes without a request up to date: the background jobs, by their ids `video:N` and
    /// `motionsync:N`, and the Studio. Cheap enough for every tick of a host; continue from the last observed state.
    pub fn poll(&mut self, session: &mut Session) {
        self.studio = studio_state(session);
        type Status = fn(&mut Session, &Value) -> Result<Value, String>;
        for (kind, status) in [
            ("video", Session::op_export_video_status as Status),
            ("motionsync", Session::op_motionsync_status),
        ] {
            let mut state = |number: u64| Some(status(session, &json!({"job": number})).ok()?["state"].as_str()?.to_owned());
            let mut newest = 0;
            for (id, known) in &mut self.jobs {
                let Some(number) = id.strip_prefix(kind).and_then(|rest| rest.strip_prefix(':')?.parse().ok()) else { continue };
                newest = number;
                if known == "running" {
                    *known = state(number).unwrap_or_else(|| "cancelled".into());
                }
            }
            // Both hosts of jobs count up from 1.
            while let Some(found) = state(newest + 1) {
                newest += 1;
                self.jobs.push((format!("{kind}:{newest}"), found));
            }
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

fn studio_state(session: &Session) -> Option<String> {
    session.studio().running().then(|| "running".into())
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
    /// When the last pose event was made, and the operation and client of a later change that waits for its turn.
    pose_sent: Option<Instant>,
    pose_waits: Option<(String, String)>,
}

impl Ring {
    fn push(&mut self, kind: &str, fields: Value) {
        let Some(now) = &self.state else { return };
        self.seq += 1;
        let mut event = json!({"seq": self.seq, "type": kind, "revision": now.revision,
            "poseRevision": now.pose_revision, "op": now.op, "client": now.client});
        event.as_object_mut().unwrap().extend(fields.as_object().cloned().unwrap_or_default());
        if self.events.len() == RING {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    /// Makes the event of a waiting pose change when it is due, and otherwise says how long that takes.
    fn release_pose(&mut self) -> Option<Duration> {
        self.pose_waits.as_ref()?;
        let left = self.pose_sent.map_or(Duration::ZERO, |sent| POSE_INTERVAL.saturating_sub(sent.elapsed()));
        if !left.is_zero() {
            return Some(left);
        }
        self.send_pose();
        None
    }

    fn send_pose(&mut self) {
        if let Some((op, client)) = self.pose_waits.take() {
            self.pose_sent = Some(Instant::now());
            self.push("pose", json!({"op": op, "client": client}));
        }
    }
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
        let author = (now.op.clone(), now.client.clone());
        ring.state = Some(now);
        if changes.is_empty() {
            return;
        }
        for (kind, fields) in changes {
            match kind {
                "pose" => ring.pose_waits = Some(author.clone()),
                _ => ring.push(kind, fields),
            }
            // The document event carries the newest pose revision.
            if kind == "document" {
                ring.pose_waits = None;
            }
        }
        ring.release_pose();
        self.changed.notify_all();
    }

    /// The last observed state; `None` before the first [`EventHub::observe`].
    pub fn latest(&self) -> Option<HostState> {
        self.ring().state.clone()
    }

    /// The number of the last event; 0 before the first. A pose change that still waits gets its event now, so that a
    /// reader who starts here is not told of it.
    pub fn seq(&self) -> u64 {
        let mut ring = self.ring();
        ring.send_pose();
        ring.seq
    }

    /// Blocks until an event after `since` is of one of `types` (none given: any type), or `timeout` passes.
    pub fn wait(&self, since: u64, types: &[String], timeout: Duration) -> Waited {
        let deadline = Instant::now() + timeout;
        let mut ring = self.ring();
        loop {
            let pose_due = ring.release_pose();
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
            let pause = pose_due.map_or(left, |due| due.min(left));
            ring = self.changed.wait_timeout(ring, pause).unwrap_or_else(PoisonError::into_inner).0;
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
    fn pose_changes_in_quick_succession_become_two_events_and_the_last_one_is_not_lost() {
        let hub = EventHub::default();
        for pose_revision in 0..=50 {
            hub.observe(HostState { pose_revision, ..HostState::default() });
        }
        let first = hub.wait(0, &[], Duration::ZERO);
        assert_eq!((first.events.len(), &first.events[0]["poseRevision"]), (1, &json!(1)));
        let last = hub.wait(first.seq, &[], Duration::from_secs(10));
        assert_eq!((last.events.len(), &last.events[0]["poseRevision"]), (1, &json!(50)));
        assert!(hub.wait(last.seq, &[], POSE_INTERVAL * 2).timed_out);
        // An edit says what a waiting pose change would.
        for (revision, pose_revision) in [(0, 51), (0, 52), (1, 53)] {
            hub.observe(HostState { revision, pose_revision, ..HostState::default() });
        }
        std::thread::sleep(POSE_INTERVAL);
        let kinds: Vec<Value> = hub.wait(last.seq, &[], Duration::ZERO).events.iter().map(|event| event["type"].clone()).collect();
        assert_eq!(kinds, [json!("pose"), json!("document")]);
    }

    #[test]
    fn a_waiting_pose_change_keeps_its_author_and_is_no_news_to_a_later_reader() {
        let hub = EventHub::default();
        let now = |pose_revision, client: &str| HostState { pose_revision, client: client.into(), ..HostState::default() };
        for (pose_revision, client) in [(0, "a"), (1, "a"), (2, "a"), (2, "b")] {
            hub.observe(now(pose_revision, client));
        }
        let found = hub.wait(1, &[], Duration::from_secs(10));
        assert_eq!((&found.events[0]["poseRevision"], &found.events[0]["client"]), (&json!(2), &json!("a")));
        hub.observe(now(3, "a"));
        hub.observe(now(4, "a"));
        assert!(hub.wait(hub.seq(), &[], POSE_INTERVAL * 2).timed_out, "it happened before the reader came");
    }

    /// One silent 16-bit sample at 8 kHz.
    const WAV: &[u8] = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";

    #[test]
    fn a_background_job_is_announced_when_it_starts_and_when_it_ends() {
        let directory = std::env::temp_dir().join(format!("soul2d-event-jobs-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let sound = directory.join("sound.wav");
        std::fs::write(&sound, WAV).unwrap();
        let mut session = Session::new();
        session.set_motion_sync_analyzer("/no/such/analyzer");
        let hub = EventHub::default();
        hub.observe(HostState::of(&session));
        let started = session.handle_request(&json!({"op": "animation.motionsync.start", "path": sound}));
        assert_eq!(started["succeeded"], true, "{started}");
        let mut seen = Vec::new();
        for _ in 0..500 {
            let mut now = hub.latest().unwrap();
            now.poll(&mut session);
            hub.observe(now);
            seen = hub.wait(0, &["job".into()], Duration::ZERO).events;
            if seen.last().is_some_and(|event| event["state"] != "running") {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let last = seen.last().unwrap();
        assert_eq!((&last["job"], last["state"] == "running"), (&json!("motionsync:1"), false), "{seen:?}");
        assert!(seen.len() <= 2, "{seen:?}");
        std::fs::remove_dir_all(&directory).unwrap();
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
