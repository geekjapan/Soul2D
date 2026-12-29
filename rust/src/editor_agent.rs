//! Agent panel of the editor: the chat UI of D `panels/agent.d` on top of the finished [`acp`] client.
//!
//! Opt-in: nothing is spawned and no socket is bound until the user enables the panel and presses Start.
//! While an agent runs, a loopback-only MCP HTTP endpoint serves the editor's own [`Session`] to it. The
//! session lives on the UI thread, so the listener is non-blocking and [`AgentPanel::serve_mcp`] serves the
//! connections that are waiting once per frame. A stalled client can hold the UI for at most [`MCP_BUDGET`]
//! per connection and [`MAX_CONNECTIONS_PER_FRAME`] connections per frame. Every endpoint requires a random
//! bearer token that is generated at Start and handed to the agent in the MCP server entry's headers.
//!
//! The pure functions (button states, block lines, permission choices, URL and token shape) are tested
//! without egui; the panel logic is generic over the agent's writer so tests can drive it over pipes.

use eframe::egui::{self, TextBuffer};
use serde_json::{json, Map, Value};
use soul2d_core::acp::{Block, Client, Incoming, LaunchSpec, McpHttp, Plan, PermissionRequest, PromptAttemptStamp, PromptId, PromptOutcome, RoleKind};
use soul2d_core::editor_controller::FlipOperation;
use crate::editor_stdio::Aside;
use soul2d_core::http_front::{is_aside, refusal};
use soul2d_core::mcp_discovery::canonical_call;
use soul2d_core::mcp_http::{handle_connection_deferred, HttpDispatch, PendingReply, RpcReply};
use soul2d_core::settings::Settings;
use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ChildStdin;
use std::time::{Duration, Instant};

/// Bound for every I/O phase of one MCP connection (see the module doc).
pub const MCP_BUDGET: Duration = Duration::from_millis(500);
pub const MAX_CONNECTIONS_PER_FRAME: usize = 4;
const REPAINT_EVERY: Duration = Duration::from_millis(50);
/// Longest line drawn; longer lines are cut (D `kMaxDrawCharsPerLine`).
const MAX_DRAW_CHARS: usize = 4000;
const LABEL_MAX_CHARS: usize = 15;
const STDERR_TAIL_LINES: usize = 12;
/// The longest text of one entry of `editor_coding_agent_read`.
const READ_MAX_CHARS: usize = 4_000;
const TOOL_FOCUS_KEYS: [&str; 4] = ["rawInput", "rawOutput", "content", "contents"];
const ALLOW_ONCE: &str = "allow-once";
const HOST_APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
/// `Client` appends the agent's stderr to its error strings after this marker.
const STDERR_MARKER: &str = " | stderr: ";

mod prompt_draft;
use prompt_draft::PromptDraft;

// ---------------------------------------------------------------------------------------------
// Pure functions

/// `http://host:port/mcp`, with IPv6 hosts in brackets.
pub fn mcp_url(addr: SocketAddr) -> String {
    match addr {
        SocketAddr::V4(v4) => format!("http://{}:{}/mcp", v4.ip(), v4.port()),
        SocketAddr::V6(v6) => format!("http://[{}]:{}/mcp", v6.ip(), v6.port()),
    }
}

#[cfg(test)]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub use soul2d_core::mcp_http::random_token;

/// `headers` (the `MCP.Headers` array of `{name, value}`) with any `Authorization` entry replaced by ours.
pub fn authorized_headers(headers: &Value, token: &str) -> Value {
    let mut list: Vec<Value> = headers
        .as_array()
        .into_iter()
        .flatten()
        .filter(|header| !header["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case("authorization")))
        .cloned()
        .collect();
    list.push(json!({"name": "Authorization", "value": format!("Bearer {token}")}));
    Value::Array(list)
}

/// What decides which controls are usable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelState {
    pub enabled: bool,
    pub has_client: bool,
    /// The agent's stream has closed.
    pub closed: bool,
    /// `initialize` was accepted and the stream is open.
    pub ready: bool,
    pub turn_active: bool,
    pub cancelling: bool,
    pub awaiting_permission: bool,
    pub prompt_present: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Controls {
    pub start: bool,
    pub stop: bool,
    pub new_session: bool,
    pub send: bool,
    pub cancel: bool,
}

pub fn controls(state: &PanelState) -> Controls {
    let busy = state.turn_active || state.awaiting_permission || state.cancelling;
    Controls {
        start: state.enabled && (!state.has_client || state.closed),
        stop: state.has_client,
        new_session: state.enabled,
        send: state.ready && !busy && state.prompt_present,
        cancel: state.ready && state.turn_active && !state.cancelling,
    }
}

/// Cut a line to [`MAX_DRAW_CHARS`] characters.
pub fn clip_line(line: &str) -> String {
    match line.char_indices().nth(MAX_DRAW_CHARS) {
        Some((end, _)) => format!("{} ... (display truncated)", &line[..end]),
        None => line.to_string(),
    }
}

/// `lines` without leading and trailing blank lines.
pub fn trim_blank_edges(lines: &[String]) -> &[String] {
    let blank = |line: &String| line.trim().is_empty();
    let start = lines.iter().position(|line| !blank(line)).unwrap_or(lines.len());
    let end = lines.iter().rposition(|line| !blank(line)).map_or(start, |last| last + 1);
    &lines[start..end]
}

/// What to draw for one conversation block.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockView {
    pub kind: RoleKind,
    pub header: String,
    pub status: String,
    pub body: Vec<String>,
    /// Drawn as a collapsing section (tool calls, thinking, errors, other roles) instead of plain text.
    pub collapsible: bool,
    pub open: bool,
}

pub fn block_view(block: &Block, is_last: bool) -> BlockView {
    let clipped = |lines: &[String]| trim_blank_edges(lines).iter().map(|line| clip_line(line)).collect::<Vec<_>>();
    let mut view = BlockView {
        kind: block.kind,
        header: block.role.clone(),
        status: String::new(),
        body: Vec::new(),
        collapsible: true,
        open: is_last,
    };
    match block.kind {
        RoleKind::You | RoleKind::AssistantFinal => {
            view.collapsible = false;
            view.body = clipped(&block.lines);
        }
        RoleKind::AssistantThinking => {
            // The first non-blank line is the summary; the rest is folded away.
            let first = block.lines.iter().position(|line| !line.trim().is_empty());
            if let Some(index) = first {
                view.header = format!("{}: {}", block.role, clip_line(&block.lines[index]));
                view.body = clipped(&block.lines[index + 1..]);
            }
            view.open = false;
        }
        RoleKind::Tool => {
            let title = if block.title.is_empty() { block.role.as_str() } else { block.title.as_str() };
            view.header = format!("tool: {}", short_title(title));
            view.status = block.status.clone();
            view.body = match &block.payload_merged {
                Some(payload) => tool_detail_lines(payload),
                None => clipped(&block.lines),
            };
        }
        RoleKind::Error | RoleKind::Other => view.body = clipped(&block.lines),
    }
    view
}

fn short_title(title: &str) -> String {
    match title.split_once('\n') {
        Some((first, _)) => format!("{first} ..."),
        None => title.to_string(),
    }
}

/// Pretty JSON lines of the parts of a tool payload worth reading (`rawInput`, `rawOutput`, `content`,
/// `contents`, and whatever is below them); the whole payload when it has none of them.
pub fn tool_detail_lines(payload: &Value) -> Vec<String> {
    let entries: Vec<(String, &Value)> = match payload {
        Value::Object(map) => map.iter().map(|(key, value)| (key.clone(), value)).collect(),
        Value::Array(items) => items.iter().enumerate().map(|(index, value)| (format!("[{index}]"), value)).collect(),
        _ => Vec::new(),
    };
    let mut focused = Map::new();
    for (label, value) in entries {
        if let Some(kept) = prune(value, &label, false) {
            focused.insert(label, kept);
        }
    }
    let shown = if focused.is_empty() { payload.clone() } else { Value::Object(focused) };
    serde_json::to_string_pretty(&shown)
        .unwrap_or_default()
        .lines()
        .map(clip_line)
        .collect()
}

fn contains_focus_key(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, child)| TOOL_FOCUS_KEYS.contains(&key.as_str()) || contains_focus_key(child)),
        Value::Array(items) => items.iter().any(contains_focus_key),
        _ => false,
    }
}

/// Keep the branches of `value` that lead to a focus key, and everything below such a key.
fn prune(value: &Value, label: &str, below_focus: bool) -> Option<Value> {
    match value {
        Value::Object(map) => {
            let matched = TOOL_FOCUS_KEYS.contains(&label);
            if !below_focus && !matched && !contains_focus_key(value) {
                return None;
            }
            let mut out = Map::new();
            for (key, child) in map {
                let child_matched = TOOL_FOCUS_KEYS.contains(&key.as_str());
                let allow = below_focus || matched || child_matched;
                if allow || contains_focus_key(child) {
                    if let Some(kept) = prune(child, key, allow) {
                        out.insert(key.clone(), kept);
                    }
                }
            }
            Some(Value::Object(out))
        }
        Value::Array(items) => {
            if !below_focus && !contains_focus_key(value) {
                return None;
            }
            let kept = items
                .iter()
                .enumerate()
                .filter(|(_, item)| below_focus || contains_focus_key(item))
                .filter_map(|(index, item)| prune(item, &format!("[{index}]"), below_focus))
                .collect();
            Some(Value::Array(kept))
        }
        scalar => (below_focus || TOOL_FOCUS_KEYS.contains(&label)).then(|| scalar.clone()),
    }
}

/// Plan lines as drawn: `1. [high] Do it (pending)`.
pub fn plan_lines(plan: &Plan) -> Vec<String> {
    plan.lines.iter().enumerate().map(|(index, line)| format!("{}. {}", index + 1, clip_line(line))).collect()
}

pub fn status_color(status: &str) -> egui::Color32 {
    match status {
        "in_progress" => egui::Color32::from_rgb(0, 102, 204),
        "completed" => egui::Color32::from_rgb(0, 191, 0),
        "failed" => egui::Color32::from_rgb(230, 0, 0),
        "queued" => egui::Color32::from_rgb(230, 128, 0),
        "cancelled" => egui::Color32::from_rgb(128, 128, 128),
        _ => egui::Color32::from_rgb(153, 153, 153),
    }
}

/// Shorten a button label to `max` characters, adding "..." when cut.
pub fn ellipsize(label: &str, max: usize) -> String {
    match label.char_indices().nth(max) {
        Some((end, _)) => format!("{}...", &label[..end]),
        None => label.to_string(),
    }
}

/// One button of the permission prompt. `option_id: None` answers "denied".
#[derive(Clone, Debug, PartialEq)]
pub struct PermissionChoice {
    pub label: String,
    pub shown: String,
    pub option_id: Option<String>,
    /// False for an option the agent sent without an id: it cannot be selected.
    pub selectable: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PermissionView {
    pub heading: String,
    /// False when the agent sent no request id: the answer would have nowhere to go.
    pub answerable: bool,
    pub choices: Vec<PermissionChoice>,
}

pub fn permission_view(request: &PermissionRequest) -> PermissionView {
    let reason = if request.reason.is_empty() { "(no reason)" } else { request.reason.as_str() };
    let text = |option: &Value, key: &str| option[key].as_str().filter(|text| !text.is_empty()).map(str::to_string);
    let mut choices = Vec::new();
    let options = request.params["options"].as_array().filter(|options| !options.is_empty());
    for option in options.into_iter().flatten() {
        let id = text(option, "optionId").or_else(|| text(option, "id"));
        let label = ["name", "label", "title", "kind", "action", "optionId", "id"]
            .iter()
            .find_map(|key| text(option, key))
            .unwrap_or_else(|| "Option".to_string());
        choices.push(PermissionChoice {
            shown: ellipsize(&label, LABEL_MAX_CHARS),
            label,
            selectable: id.is_some(),
            option_id: id,
        });
    }
    if options.is_none() {
        choices.push(PermissionChoice {
            label: "Allow".into(),
            shown: "Allow".into(),
            option_id: Some(ALLOW_ONCE.into()),
            selectable: true,
        });
    }
    choices.push(PermissionChoice { label: "Deny".into(), shown: "Deny".into(), option_id: None, selectable: true });
    PermissionView { heading: format!("Permission requested: {reason}"), answerable: !request.id.is_null(), choices }
}

/// The last `max_lines` non-empty lines of the agent's stderr.
pub fn stderr_tail(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(max_lines)..].join("\n")
}

/// An error string without the stderr dump `Client` appends to it.
pub fn error_head(error: &str) -> &str {
    error.split_once(STDERR_MARKER).map_or(error, |(head, _)| head)
}

// ---------------------------------------------------------------------------------------------
// MCP endpoint

/// The loopback listener offered to the agent, and the token it must present.
pub struct McpEndpoint {
    listener: TcpListener,
    token: String,
    url: String,
    #[cfg(test)]
    arrived: std::cell::RefCell<Vec<TcpStream>>,
}

impl McpEndpoint {
    /// Bind `127.0.0.1:0` (or `[::1]:0` when IPv4 loopback is unavailable) and generate a token.
    pub fn bind() -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .or_else(|_| TcpListener::bind("[::1]:0"))
            .map_err(|error| format!("cannot bind the MCP listener: {error}"))?;
        listener.set_nonblocking(true).map_err(|error| format!("cannot configure the MCP listener: {error}"))?;
        let addr = listener.local_addr().map_err(|error| format!("cannot read the MCP address: {error}"))?;
        Ok(Self {
            listener,
            token: random_token()?,
            url: mcp_url(addr),
            #[cfg(test)]
            arrived: Default::default(),
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    #[cfg(test)]
    pub(crate) fn token_for_test(&self) -> &str {
        &self.token
    }

    /// A client can finish `connect` before `accept` shows its connection, most often on a busy computer. The editor
    /// serves it on a later frame; a test that serves only once waits here first. Nothing is read or answered.
    #[cfg(test)]
    pub(crate) fn wait_for_connection_for_test(&self, client: &TcpStream) {
        let client = client.local_addr().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let waiting = self.accept_pending(usize::MAX);
            let arrived = waiting.iter().any(|stream| stream.peer_addr().is_ok_and(|peer| peer == client));
            self.arrived.replace(waiting);
            if arrived { return; }
            assert!(Instant::now() < deadline, "the connection from {client} did not reach the MCP listener");
            std::thread::yield_now();
        }
    }

    /// Connections that are waiting right now; never blocks.
    fn accept_pending(&self, max: usize) -> Vec<TcpStream> {
        let mut streams = Vec::new();
        #[cfg(test)]
        {
            let mut arrived = self.arrived.borrow_mut();
            let ready = arrived.len().min(max);
            streams.extend(arrived.drain(..ready));
        }
        while streams.len() < max {
            match self.listener.accept() {
                // Some platforms hand out accepted sockets in the listener's non-blocking mode.
                Ok((stream, _)) => match stream.set_nonblocking(false) {
                    Ok(()) => streams.push(stream),
                    Err(_) => continue,
                },
                Err(_) => break,
            }
        }
        streams
    }
}

// ---------------------------------------------------------------------------------------------
// Panel state

enum ApprovalDecision {
    Pending,
    AllowedOnce,
    Denied,
    Stale,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ApprovalDocument {
    pub revision: u64,
    pub draft_dirty: bool,
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ApprovalTarget {
    Quit(AcpInvocation),
    Stop(StopTarget),
    CodingAgentSet(AgentSetTarget),
    CodingAgentNewSession(NewSessionReviewTarget),
    CodingAgentDraft(DraftReviewTarget),
    ObjectDiscard(ObjectDiscardReviewTarget),
    PanelDiscard(PanelDiscardTarget),
    Settings(Option<PathBuf>),
    Output(PathBuf),
    AnimatedInx {
        output: PathBuf,
        animation: Option<PathBuf>,
        attachment: Option<(String, String, u64)>,
    },
    Outputs(Vec<PathBuf>),
    ExternalProcess(soul2d_core::export::VideoConsent),
    Collection(soul2d_core::export::CollectionPlan),
    Gltf(soul2d_core::export::GltfPlan),
    DepthPng(soul2d_core::export::DepthPngPlan),
    Store(soul2d_core::StoreWritePlan),
    NewDocument,
    SourceFile(PathBuf),
    SourceDirectory(PathBuf),
    Recovery(PathBuf),
    /// `studio_start` or `studio_quit`; the call says the rest.
    Studio,
    /// `editor_draft_resolve`; the call says the panel, the action and the identity of the draft.
    Draft,
}

struct ApprovalRequest {
    call: Value,
    target: ApprovalTarget,
    document: Option<ApprovalDocument>,
    effect: &'static str,
    decision: ApprovalDecision,
    created: std::time::Instant,
}

#[derive(Default)]
pub(crate) struct HostApproval {
    active: bool,
    request: Option<ApprovalRequest>,
    defer_current: bool,
    /// The call may run, but on another thread: it waits for the Studio.
    pub(crate) answer_aside: bool,
    invocation: Option<AcpInvocation>,
    input_context: Option<(u64, PromptId, u64)>,
    input_occurrences: Vec<AcpInvocation>,
}

/// Assigned only inside authenticated hosting; equal wire IDs do not identify the same invocation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AcpInvocation {
    run: u64,
    prompt: PromptId,
    call: u64,
    permissions: u64,
}

pub(crate) enum QuitRelease {
    Waiting,
    Released,
    Invalid(String),
}

impl AcpInvocation {
    pub(crate) fn owner(&self) -> u64 { self.run }
}

impl HostApproval {
    pub(crate) fn covers(call: &Value) -> bool {
        if let Some(op) = call["op"].as_str().filter(|op| op.starts_with("editor.command.browser.")) {
            return soul2d_core::editor_controller::browser::effect(&op.replace('.', "_")).is_some();
        }
        if matches!(call["op"].as_str(), Some("editor.live2d.forms.discard" | "editor.motion3.discard" | "editor.flip_pairing.cancel"
            | "editor.flip_pairing.open" | "editor.flip_pairing.read" | "editor.flip_pairing.edit" | "editor.flip_pairing.save")) { return true; }
        matches!(call["op"].as_str(), Some("editor.quit" | "editor.coding_agent.stop" | "editor.coding_agent.set" | "editor.coding_agent.new_session" | "editor.coding_agent.prompt.set" | "editor.live2d.objects.discard" | "editor.panel.set" | "editor.settings.set" | "editor.shortcut.set" |
            "editor.workspace.save" | "editor.workspace.apply" | "editor.workspace.delete" | "editor.layout.reset" | "save" |
            "export.inp" | "export.iki" | "export.image" | "export.frames" | "export.video.start" | "export.collect" | "export.gltf" | "depth.draw.export_png" | "export.gif" | "view.screenshot" | "object.export_csv" | "model.template.export" | "motion3.export" | "texture.export" | "portrait.generate"))
            || matches!(call["op"].as_str(), Some("automesh.preset.save" | "automesh.preset.delete" | "physics.preset.save" |
                "physics.preset.delete" | "live2d.physics3.preset.save" | "live2d.physics3.preset.delete" |
                "animation.template.save" | "animation.template.delete"))
            || (matches!(call["op"].as_str(), Some("render" | "depth.render" | "animation.onion" | "live2d.cdi3.export" |
                "live2d.physics3.export" | "live2d.userdata3.export" | "live2d.convert.inx")) && call["path"].as_str().is_some())
            || soul2d_core::editor_controller::replaces_document(call)
            || matches!(call["op"].as_str(), Some("editor.recovery.restore" | "editor.autosave.restore" | "editor.recovery.delete"
                | "editor.draft.resolve"))
            || (call["op"] == "editor.window.set" && call["welcome"] == "done")
            || (call["op"] == "studio.call" && matches!(call["tool"].as_str(), Some("studio_start" | "studio_quit")))
    }

    /// The tool of `call`, for the review and the manifest.
    fn tool(call: &Value) -> String {
        call["tool"].as_str().filter(|_| call["op"] == "studio.call")
            .map_or_else(|| call["op"].as_str().unwrap_or_default().replace('.', "_"), str::to_owned)
    }

    pub(crate) fn quit_target(&self) -> Result<AcpInvocation, String> {
        self.invocation.clone().filter(|_| self.active).ok_or_else(||
            "ACP Quit needs an authenticated request during a transmitted uncancelled prompt".into())
    }

    pub(crate) fn quit_review(&self) -> Option<AcpInvocation> {
        match &self.request.as_ref()?.target { ApprovalTarget::Quit(target) => Some(target.clone()), _ => None }
    }

    pub(crate) fn stop_target(&self, owner: StopOwner) -> Result<StopTarget, String> {
        let invocation = self.invocation.clone().filter(|call| self.active && call.run == owner.run)
            .ok_or("ACP Stop needs its original authenticated transmitted uncancelled prompt")?;
        Ok(StopTarget::Acp { owner, invocation })
    }

    pub(crate) fn stop_review(&self) -> Option<StopTarget> {
        let request = self.request.as_ref()?;
        if !matches!(request.decision, ApprovalDecision::Pending | ApprovalDecision::AllowedOnce) { return None; }
        match &request.target { ApprovalTarget::Stop(target) => Some(target.clone()), _ => None }
    }

    pub(crate) fn set_review(&self) -> Option<AgentSetTarget> {
        let request = self.request.as_ref()?;
        if !matches!(request.decision, ApprovalDecision::Pending | ApprovalDecision::AllowedOnce) { return None; }
        match &request.target { ApprovalTarget::CodingAgentSet(target) => Some(target.clone()), _ => None }
    }

    pub(crate) fn draft_review(&self) -> Option<DraftTarget> {
        let request = self.request.as_ref()?;
        if !matches!(request.decision, ApprovalDecision::Pending | ApprovalDecision::AllowedOnce) { return None; }
        let ApprovalTarget::CodingAgentDraft(review) = &request.target else { return None };
        Some(DraftTarget { before:review.before.clone(), invocation:Some(review.invocation.clone()),
            text:request.call["text"].as_str()?.to_owned() })
    }

    pub(crate) fn object_discard_review(&self) -> Option<ObjectDiscardTarget> {
        let request = self.request.as_ref()?;
        if !matches!(request.decision, ApprovalDecision::Pending | ApprovalDecision::AllowedOnce) { return None; }
        let ApprovalTarget::ObjectDiscard(review) = &request.target else { return None };
        Some(ObjectDiscardTarget { input:review.input.clone(), document:review.document.clone(), invocation:Some(review.invocation.clone()) })
    }

    pub(crate) fn panel_discard_review(&self) -> Option<PanelDiscardTarget> {
        let request = self.request.as_ref()?;
        if !matches!(request.decision, ApprovalDecision::Pending | ApprovalDecision::AllowedOnce) { return None; }
        match &request.target { ApprovalTarget::PanelDiscard(target) => Some(target.clone()), _ => None }
    }

    fn input_invocation(&self) -> Result<AcpInvocation, String> {
        self.invocation.clone().filter(|call| self.active && call.permissions != u64::MAX
            && self.input_context == Some((call.run, call.prompt, call.permissions)))
            .ok_or_else(|| "Input discard needs its original authenticated transmitted uncancelled prompt".into())
    }

    pub(crate) fn reserve_input_discard(&mut self, target: &PanelDiscardTarget, continuing: bool) -> Result<(), String> {
        let invocation = self.input_invocation()?;
        if target.invocation() != Some(&invocation) { return Err("Input discard refused: consent_invalid".into()); }
        self.input_occurrences.retain(|old| old.run == invocation.run && old.prompt == invocation.prompt);
        let reserved = self.input_occurrences.iter().any(|old| old.run == invocation.run
            && old.prompt == invocation.prompt && old.call == invocation.call);
        if continuing && reserved && self.panel_discard_review().as_ref() == Some(target) { return Ok(()); }
        if reserved { return Err("Input discard refused: occurrence_consumed".into()); }
        if self.input_occurrences.len() >= 256 { return Err("Input discard refused: occurrence_capacity".into()); }
        self.input_occurrences.push(invocation);
        Ok(())
    }

    pub(crate) fn new_session_review(&self) -> Option<NewSessionReviewTarget> {
        let request = self.request.as_ref()?;
        if !matches!(request.decision, ApprovalDecision::Pending | ApprovalDecision::AllowedOnce) { return None; }
        match &request.target { ApprovalTarget::CodingAgentNewSession(target) => Some(target.clone()), _ => None }
    }

    fn redact_finished_draft(&mut self) {
        if let Some(request) = &mut self.request {
            if matches!(request.target, ApprovalTarget::CodingAgentDraft(_))
                && matches!(request.decision, ApprovalDecision::Denied | ApprovalDecision::Stale) {
                request.call = Value::Null;
            }
        }
    }

    pub(crate) fn invalidate_quit(&mut self, target: &AcpInvocation) {
        if self.quit_review().as_ref() == Some(target) {
            if let Some(request) = &mut self.request {
                if !matches!(request.decision, ApprovalDecision::Denied) { request.decision = ApprovalDecision::Stale; }
            }
        }
    }

    pub(crate) fn set_active(&mut self, active: bool) {
        self.active = active;
        if !active {
            self.request = None;
            self.defer_current = false;
            self.input_context = None;
        }
    }

    pub(crate) fn guard(&mut self, call: &Value, target: Result<ApprovalTarget, String>, document: Option<ApprovalDocument>) -> Result<(), String> {
        if !Self::covers(call) {
            return Ok(());
        }
        if !self.active {
            return Err("ACP protected operations need an active, uncancelled prompt".into());
        }
        if self.request.as_ref().is_some_and(|request| matches!(request.decision, ApprovalDecision::Denied)) {
            return Err("The host denied protected changes for this prompt".into());
        }
        if self.request.as_ref().is_some_and(|request| matches!(request.decision, ApprovalDecision::Stale)) {
            return Err("The destination or document changed; request the operation again".into());
        }
        if self.request.as_ref().is_some_and(|request| request.call != *call) {
            return Err("The host is reviewing another operation".into());
        }
        let (target, document) = match target.and_then(|target| {
            let document = if matches!(target, ApprovalTarget::Settings(_) | ApprovalTarget::Store(_) | ApprovalTarget::Stop(_) | ApprovalTarget::CodingAgentSet(_) | ApprovalTarget::CodingAgentNewSession(_) | ApprovalTarget::CodingAgentDraft(_) | ApprovalTarget::ObjectDiscard(_) | ApprovalTarget::PanelDiscard(_) | ApprovalTarget::Studio) { None }
                else { Some(document.ok_or("The operation needs the current document state")?) };
            Ok((target, document))
        }) {
            Ok(value) => value,
            Err(error) => {
                if let Some(request) = &mut self.request { request.decision = ApprovalDecision::Stale; }
                self.redact_finished_draft();
                return Err(error);
            }
        };
        if let Some(request) = &mut self.request {
            if request.target != target || request.document != document {
                request.decision = ApprovalDecision::Stale;
                self.redact_finished_draft();
                return Err("The destination or document changed; request the operation again".into());
            }
        }
        if matches!(call["op"].as_str(), Some("save" | "live2d.convert.inx"))
            && document.as_ref().is_some_and(|document| document.draft_dirty) {
            return Err(soul2d_core::editor_controller::FILE_OP_BLOCKED_MESSAGE.into());
        }
        if matches!(target, ApprovalTarget::Settings(None)) { return Ok(()) }
        let tool = Self::tool(call);
        let effect = soul2d_core::manifest::effect_of(&tool).filter(|effect| {
            if let ApprovalTarget::PanelDiscard(PanelDiscardTarget { input: PanelDiscardInput::Browser(input), .. }) = &target {
                return input.operation.effect() == *effect
                    && soul2d_core::editor_controller::browser::effect(&tool) == Some(*effect);
            }
            matches!(*effect, "file-write" | "project-reset" | "import" | "application-lifecycle")
            || matches!(target, ApprovalTarget::Studio | ApprovalTarget::Draft | ApprovalTarget::Settings(_))
            || (*effect == "editor-state" && matches!(target, ApprovalTarget::CodingAgentDraft(_) | ApprovalTarget::ObjectDiscard(_) | ApprovalTarget::PanelDiscard(_)))
            || matches!(&target, ApprovalTarget::PanelDiscard(target) if matches!(&target.input,
                PanelDiscardInput::FlipOperation(input) if matches!((&input.operation,*effect),
                    (FlipOperation::Read {..},"-") | (FlipOperation::Save,"document-edit"))))
        })
            .ok_or("The operation effect is missing from the command manifest")?;
        if let Some(request) = &self.request {
            if matches!(request.decision, ApprovalDecision::AllowedOnce) {
                self.request = None;
                return Ok(());
            }
        } else {
            self.request = Some(ApprovalRequest { call: call.clone(), target, document, effect, decision: ApprovalDecision::Pending,
                created: std::time::Instant::now() });
            self.defer_current = true;
        }
        Err(format!("Waiting for host approval of {}", Self::tool(call)))
    }

    fn resolved(&self) -> bool {
        self.request.as_ref().is_none_or(|request| !matches!(request.decision, ApprovalDecision::Pending))
    }

    fn refresh_destination(&mut self, path: Option<&Path>) {
        if let Some(request) = &mut self.request {
            if let ApprovalTarget::Settings(destination) = &request.target {
                if !matches!(request.decision, ApprovalDecision::Denied) && destination.as_deref() != path {
                    request.decision = ApprovalDecision::Stale;
                }
            }
        }
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context, path: Option<&Path>) {
        self.refresh_destination(path);
        let Some(request) = &mut self.request else { return };
        if matches!(request.decision, ApprovalDecision::Denied | ApprovalDecision::Stale) {
            return;
        }
        egui::Window::new("Coding agent operation approval").collapsible(false).resizable(false).show(ctx, |ui| {
            ui.label(format!("Tool: {}", Self::tool(&request.call)));
            ui.label(format!("Effect: {}", request.effect));
            let discards = request.call["discardUnsaved"] == true;
            if discards { ui.label("Unsaved changes of the open document will be lost."); }
            match request.call["op"].as_str() {
                Some("editor.settings.set") => {
                    ui.label(format!("Setting: {}   Value: {}", request.call["key"].as_str().unwrap_or_default(), request.call["value"]));
                }
                Some("editor.shortcut.set") => {
                    ui.label(format!("Command: {}   Shortcut: {}", request.call["command"].as_str().unwrap_or_default(), request.call["shortcut"]));
                }
                Some("editor.panel.set") => {
                    ui.label(format!("Panel: {}   Visible: {}", request.call["panel"].as_str().unwrap_or_default(), request.call["visible"]));
                }
                Some("editor.draft.resolve") => {
                    ui.label(format!("Panel: {}   Action: {}", request.call["panel"].as_str().unwrap_or_default(),
                        request.call["action"].as_str().unwrap_or_default()));
                }
                Some("editor.window.set") => { ui.label("Marks the quick setup as done, so the start page skips it."); }
                Some("editor.layout.reset") => {
                    ui.label("Layout: Reset Layout (panel visibility, panel sizes and window positions)");
                }
                Some("editor.workspace.save" | "editor.workspace.apply" | "editor.workspace.delete") => {
                    ui.label(format!("Workspace: {}", request.call["name"].as_str().unwrap_or_default()));
                }
                _ => {},
            }
            match &request.target {
                ApprovalTarget::Quit(_) => {
                    ui.label("Target: this Soul2D editor window and this initiating ACP prompt");
                    ui.label("Allow this original request once. After its reply is written and this prompt finishes successfully, Soul2D stops this agent and rechecks whether it can close safely.");
                    if !discards { ui.label("This does not save or discard work."); }
                    ui.label("Failed delivery or new work cancels Quit. The agent may be stopped while the editor stays open if the final check refuses.");
                },
                ApprovalTarget::Stop(_) => {
                    ui.label("Target: this owned coding-agent run and its conversation");
                    ui.label("Allow this original request once. After its reply is delivered locally, Soul2D stops this agent without waiting for a successful turn. Shutdown may kill and reap the owned child.");
                    ui.label("Successful Stop discards this conversation, while preserving unsent text, document, drafts, undo and settings. Failure can retain a closed client after its endpoint was removed; no automatic retry.");
                    ui.label("Stop consent follows the owner-observed prompt. A queued completion may not yet be observed; new permissions or disconnection invalidate consent before intake is sealed.");
                },
                ApprovalTarget::CodingAgentSet(_) => {
                    ui.label("Target: disable this coding-agent panel and stop its owned run");
                    ui.label("After this original reply is delivered locally, Soul2D stops the agent without waiting for a successful turn. Shutdown may kill and reap the owned child and discard its conversation.");
                    ui.label("The checkbox becomes disabled even if shutdown fails and retains the closed client. Its endpoint is removed; no automatic retry. Enabling later does not launch or retry it.");
                    ui.label("Unsent text, document, drafts, undo and settings are preserved. New permissions, disconnection or an owner-observed prompt change invalidate consent before intake is sealed.");
                },
                ApprovalTarget::CodingAgentNewSession(_) => {
                    ui.label("Target: restart the configured coding agent, preserving the unsent User message");
                    ui.label("Allow this original request once. After local reply delivery, Soul2D stops the old agent, possibly killing and reaping it, discards its conversation, and launches the configured replacement without waiting for a successful turn.");
                    ui.label("Shutdown failure retains the closed old owner and prevents launch. After successful shutdown, configuration or launch failure can leave no replacement. Initialization failure can retain the new owner. No automatic retry.");
                    ui.label("Only initialization is requested: this does not Send, create an ACP session, grant permissions or save settings. New permissions, disconnection, or a changed owner or configuration invalidate consent before execution.");
                },
                ApprovalTarget::CodingAgentDraft(_) => {
                    ui.label("Target: the unsent User message field only");
                    ui.label("Allow this original request once, including an identical replacement. After local reply delivery, Soul2D rechecks the draft and this ACP invocation. It never sends, launches, saves settings or grants permissions.");
                    ui.label("Exact replacement as a JSON string (escapes preserve whitespace):");
                    let quoted = serde_json::to_string(&request.call["text"]).unwrap_or_default();
                    let mut shown = quoted.as_str();
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(&mut shown).font(egui::TextStyle::Monospace)
                            .desired_width(400.0).interactive(false));
                    });
                    if request.call["text"] == "" { ui.label("This clears the unsent message."); }
                    ui.label("Native edits or opt-in changes invalidate this request. Prompt expiry is owner-observed; permissions/disconnection visible at the final check invalidate consent. The reader stays open.");
                },
                ApprovalTarget::ObjectDiscard(review) => {
                    ui.label("Target: all retained Live2D Object inputs, including Name, ID, Parent Part, Deformer destination and parameter range");
                    ui.label(format!("Document: {}   Revision: {}", review.document.path.as_ref().map(|path|path.display().to_string())
                        .unwrap_or_else(|| "Unsaved".into()), review.document.revision));
                    ui.label("Allow this original request once, even when inputs are clean. After local reply delivery and final input, document and invocation checks, Reload rebuilds the same object or the first available object, or clears the buffer when none remain.");
                    ui.label("Native edits or document changes invalidate this request. This does not apply edits, save, change undo, answer dialogs or discard other panels' drafts. Input contents are not disclosed.");
                },
                ApprovalTarget::PanelDiscard(target) => {
                    ui.label(format!("Action: {}   Target: {}", target.input.action(), target.input.review_label()));
                    ui.label(format!("Document: {}   Revision: {}", target.document.path.as_ref().map(|path|path.display().to_string())
                        .unwrap_or_else(|| "Unsaved".into()), target.document.revision));
                    ui.label(match &target.input {
                        PanelDiscardInput::Browser(input) => input.review(),
                        PanelDiscardInput::Forms(input) => match input.action() {
                            soul2d_core::editor_controller::FormsInputAction::DiscardMain => "Discard the retained main form inputs only.",
                            soul2d_core::editor_controller::FormsInputAction::ReloadForm => "Reload the current form, replacing its retained main, form and source settings inputs.",
                            soul2d_core::editor_controller::FormsInputAction::ReloadForms => "Reset the Forms panel and all its retained inputs.",
                        },
                        PanelDiscardInput::Motion3(input) => match input.action() {
                            soul2d_core::editor_controller::Motion3InputAction::DiscardPoint
                            | soul2d_core::editor_controller::Motion3InputAction::ReloadPoint => "Discard or reload the retained point inputs only.",
                            soul2d_core::editor_controller::Motion3InputAction::DiscardBindings
                            | soul2d_core::editor_controller::Motion3InputAction::ReloadBindings => "Discard or reload retained parameter bindings and reset their chooser.",
                            soul2d_core::editor_controller::Motion3InputAction::ReloadMotion => "Reload the selected motion, including its retained point and bindings inputs.",
                        },
                        PanelDiscardInput::Flip(_) => "Cancel the captured Flip Pairing window, losing its pair draft, node filter and selection, patterns and message, including clean inputs. An independent pending read remains and may later create another window.",
                        PanelDiscardInput::FlipOperation(input) => match &input.operation {
                            soul2d_core::editor_controller::FlipOperation::Open =>
                                "Open or reopen Flip Pairing. A matching stored-data read replaces the entire retained owner, including rows, filter, pick, patterns and message. A failed or malformed read can open an empty explanatory owner.",
                            soul2d_core::editor_controller::FlipOperation::Read {..} =>
                                "Read one explicit page containing the current filter, pick, patterns, message, captured node catalogue, raw rows with native display labels and control facts. No original baseline, undo history, config, credentials or unrelated inputs.",
                            soul2d_core::editor_controller::FlipOperation::Edit(_) =>
                                "Execute the caller-proposed native Flip command. Text is literal whole-field UTF-8, including empty or identical replacements. Native Pair can normalize rows and update its message even on a handled error.",
                            soul2d_core::editor_controller::FlipOperation::Save =>
                                "Normalize a cloned proposal and store FlipConfig in this Session. If the proposal is empty, Save removes the stored key, including after a malformed read. Changed bytes add one undo entry; identical bytes do not. This does not save the source file.",
                        },
                    });
                    if matches!(&target.input, PanelDiscardInput::FlipOperation(_) | PanelDiscardInput::Browser(_)) {
                        ui.label("Caller-proposed arguments only (JSON string escapes preserve literal text):");
                        let mut proposed = request.call.clone();
                        for key in ["op", "expectedRevision", "expectedViewIdentity"] {
                            proposed.as_object_mut().expect("validated editor call").remove(key);
                        }
                        let quoted = serde_json::to_string(&proposed).unwrap_or_default();
                        let mut shown = quoted.as_str();
                        egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                            ui.add(egui::TextEdit::multiline(&mut shown).font(egui::TextStyle::Monospace)
                                .desired_width(400.0).interactive(false));
                        });
                        ui.label("Allow this original call once, even for empty, identical, disabled or invalid private targets. Each Read page needs its own approval and returns its snapshot on this continuation; snapshot_ready means produced locally, not received by the peer.");
                        if let PanelDiscardInput::Browser(input) = &target.input {
                            if let Some(path) = input.destination() { ui.label(format!("Save to {path}")); }
                            ui.label("Changes require successful local reply delivery and final checks of the same view, project and active request. A prepared tool needs its own direct call and permissions.");
                        } else {
                            ui.label("Mutations follow exact successful local reply delivery and final view, document, invocation and Close/Quit checks. Save releases only the confirmed current owner; refusal or unknown outcome keeps inputs. No automatic retry, dialog answers, other-panel discard or permission changes.");
                        }
                    } else {
                        ui.label(if matches!(&target.input, PanelDiscardInput::Flip(_)) {
                            "Allow this original request once. Execution follows local reply delivery and final input, document and invocation checks. Only this captured owner is cancelled. No automatic retry."
                        } else {
                            "Allow this original request once, including clean inputs. Execution follows local reply delivery and final input, document and invocation checks. Native failure can leave partial effects, reported in editor state. No automatic retry."
                        });
                        ui.label("This does not apply edits, save, change undo, answer dialogs or discard other panels' inputs. Retained input contents are not disclosed.");
                    }
                },
                ApprovalTarget::Settings(Some(path)) => { ui.label(format!("Settings file: {}", path.display())); },
                ApprovalTarget::Output(path) => {
                    let portrait = request.call["op"] == "portrait.generate";
                    if portrait {
                        ui.label(format!("Illustration: {}", request.call["path"].as_str().unwrap_or_default()));
                        ui.label(format!("Guide: {}", request.call["guidePath"].as_str().unwrap_or_default()));
                    }
                    let kind = if portrait || path.is_dir() { "Output folder" } else { "Output file" };
                    ui.label(format!("{kind}: {}", path.display()));
                },
                ApprovalTarget::AnimatedInx { output, animation, attachment } => {
                    ui.label(crate::editor_ui::tr("Create an editable INX copy"));
                    ui.label(output.display().to_string());
                    if let Some(path) = animation {
                        ui.label(crate::editor_ui::tr("Animation input"));
                        ui.label(path.display().to_string());
                    }
                    if let Some((path, guid, id)) = attachment {
                        ui.label(crate::editor_ui::tr("Attached model"));
                        ui.label(path);
                        ui.label(format!("{guid} (#{id})"));
                    }
                },
                ApprovalTarget::Outputs(paths) => {
                    ui.label(format!("Output files: {}", paths.len()));
                    egui::ScrollArea::vertical().max_height(180.0).show_rows(ui, ui.text_style_height(&egui::TextStyle::Body), paths.len(), |ui, rows| {
                        for row in rows { ui.label(paths[row].display().to_string()); }
                    });
                },
                ApprovalTarget::ExternalProcess(video) => {
                    ui.label(format!("Executable: {}", video.command.program));
                    ui.label(format!("Working directory: {}", video.directory.display()));
                    ui.label(format!("Animation: {}   Frames: {}   Size: {} x {}", video.plan.animation,
                        video.plan.frames(), video.plan.camera.width, video.plan.camera.height));
                    ui.label(format!("Frame rate: {}   Camera: {}", video.plan.plan.fps, video.plan.camera.name));
                    ui.label(format!("Primary output or pattern: {}", video.command.args.last().map(String::as_str).unwrap_or_default()));
                    ui.label(format!("Overwrite: {}", video.overwrite));
                    ui.label("This external encoder may create additional outputs. Failure or cancellation may leave partial files.");
                    egui::ScrollArea::vertical().id_salt("video-command-arguments").max_height(180.0)
                        .show(ui, |ui| { for argument in &video.command.args { ui.label(format!("{argument:?}")); } });
                    for warning in &video.audio_left_out { ui.label(warning); }
                },
                ApprovalTarget::Collection(plan) => {
                    ui.label(format!("Collection directory: {}", plan.directory.display()));
                    ui.label(format!("Document output: {}", plan.document.display()));
                    ui.label(format!("Overwrite: {}", plan.overwrite));
                    ui.label("Source files are read when the export runs. Failure can leave folders and already replaced files.");
                    egui::ScrollArea::vertical().id_salt("collection-copies").max_height(180.0)
                        .show_rows(ui, ui.text_style_height(&egui::TextStyle::Body), plan.copies.len(), |ui, rows| {
                            for row in rows {
                                let file = &plan.copies[row];
                                ui.label(format!("{} -> {}", file.source.display(), file.destination.display()));
                            }
                        });
                },
                ApprovalTarget::Gltf(plan) => {
                    ui.label(format!("Output file: {}", plan.target.display()));
                    ui.label(format!("Output bytes: {}   Overwrite: {}", plan.byte_len(), plan.overwrite));
                    ui.collapsing("Conversion report", |ui| {
                        egui::ScrollArea::vertical().id_salt("gltf-conversion-report").max_height(180.0).show(ui, |ui| {
                            ui.label(serde_json::to_string_pretty(&plan.report).unwrap_or_default());
                        });
                    });
                },
                ApprovalTarget::DepthPng(plan) => {
                    ui.label(format!("Depth PNG directory: {}", plan.directory.display()));
                    ui.label(format!("Overwrite: {}", plan.overwrite));
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        for path in &plan.layers { ui.label(format!("PNG: {}", path.display())); }
                        ui.label(format!("Manifest: {}", plan.manifest.display()));
                    });
                    ui.label("A failed export removes new files; folders and files already replaced may remain.");
                },
                ApprovalTarget::Store(plan) => {
                    ui.label(format!("Preset store: {}", plan.target.display()));
                    ui.label(format!("{} entry: {}", if plan.deleting { "Delete" } else { "Save" }, plan.name));
                    if plan.replaced { ui.label("An existing entry will be replaced."); }
                },
                ApprovalTarget::NewDocument => { ui.label("Target: New document (replaces the current document)"); },
                ApprovalTarget::SourceFile(path) => {
                    ui.label(format!("Input file: {}", path.display()));
                    if request.call["op"] == "import.model3" {
                        ui.label("Also reads the referenced .moc3 and PNG files within this folder and its subfolders.");
                    }
                },
                ApprovalTarget::SourceDirectory(path) => { ui.label(format!("Input folder: {}", path.display())); },
                ApprovalTarget::Recovery(path) => {
                    ui.label(format!("Recovery snapshot: {}", request.call["id"].as_str().unwrap_or_default()));
                    let deletes = request.call["op"] == "editor.recovery.delete";
                    ui.label(format!("{}: {}", if deletes { "Delete this file for good" } else { "Input file" }, path.display()));
                }
                ApprovalTarget::Studio => {
                    ui.label(if request.call["tool"] == "studio_start" {
                        "Starts the VTuber Studio, or joins the one that runs. It works outside this window and may use the devices and outputs that you allow there."
                    } else {
                        "Ends the VTuber Studio. A recording is finished first; a broadcast stops."
                    });
                    let arguments = request.call["arguments"].to_string();
                    let mut shown = arguments.as_str();
                    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(&mut shown).font(egui::TextStyle::Monospace)
                            .desired_width(400.0).interactive(false));
                    });
                }
                ApprovalTarget::Draft => {
                    ui.label("The draft holds input that was typed or drawn in this window and is not in the document yet.");
                }
                ApprovalTarget::Settings(None) => {},
            }
            if let Some(document) = &request.document {
                ui.label(format!("Source document: {}", document.path.as_ref()
                    .map(|path| path.display().to_string()).unwrap_or_else(|| "Untitled".into())));
                ui.label(format!("Document revision: {}", document.revision));
                if request.call["op"] == "render" { ui.label("Captures the current preview when this call runs."); }
            }
            if soul2d_core::editor_controller::replaces_document(&request.call)
                || matches!(request.call["op"].as_str(), Some("editor.recovery.restore" | "editor.autosave.restore")) {
                ui.label("Replaces the current document. Source paths are read when this call runs.");
            }
            ui.label("The original call waits here. Allow applies this exact change once.");
            ui.label("Expires after two minutes or when this ACP turn ends. Deny blocks covered changes, including message replacement and Object input discard, for this turn.");
            if ui.add_enabled(matches!(request.decision, ApprovalDecision::Pending), egui::Button::new("Allow once")).clicked() {
                request.decision = ApprovalDecision::AllowedOnce;
            }
            if ui.button("Deny changes this turn").clicked() {
                request.decision = ApprovalDecision::Denied;
            }
        });
        self.redact_finished_draft();
    }
}

struct Run<W: Write> {
    id: u64,
    stop_epoch: u64,
    client: Client<W>,
    /// When each entry of the conversation appeared.
    block_times: Vec<String>,
    endpoint: Option<McpEndpoint>,
    /// The briefing went with the first prompt of this run.
    briefed: bool,
    closed: bool,
    host_approval: HostApproval,
    pending_reply: Option<(u64, PendingReply)>,
    next_call: u64,
}

impl<W: Write> Run<W> {
    fn clear_approval(&mut self, reason: &str) -> bool {
        self.host_approval.set_active(false);
        if let Some((_, pending)) = self.pending_reply.take() {
            if let Err(error) = pending.finish(&mut |message| RpcReply::plain(Some(json!({"jsonrpc":"2.0", "id":message["id"],
                "result":soul2d_core::api_error::ApiError::new("approval_denied", reason).tool_result()})))) {
                eprintln!("acp-mcp: response failed: {error}");
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CancelTarget {
    run: u64,
    prompt: PromptId,
}

pub(crate) enum CancelResult {
    Unavailable,
    Requested { approval_reply_failed: bool },
    WriteFailed { approval_reply_failed: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StopOwner {
    run: u64,
    epoch: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum StopTarget {
    External(StopOwner),
    Acp { owner: StopOwner, invocation: AcpInvocation },
}

impl StopTarget {
    fn owner(&self) -> StopOwner {
        match self { Self::External(owner) | Self::Acp { owner, .. } => *owner }
    }
}

pub(crate) enum StopResult {
    Stopped { approval_reply_failed: bool },
    FailedRetained { approval_reply_failed: bool },
}

pub(crate) enum StopRefusal {
    StaleTarget,
    ConsentInvalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentRestartPhase {
    Disabled,
    ShutdownFailedRetained,
    StartFailed,
    InitializeWriteFailedRetained,
    InitializationRequested,
}

pub(crate) struct AgentRestartResult {
    pub(crate) phase: AgentRestartPhase,
    pub(crate) stop: Option<StopResult>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AgentSetSnapshot {
    enabled: bool,
    epoch: u64,
    next_run: u64,
    owner: Option<StopOwner>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AgentSetTarget {
    before: AgentSetSnapshot,
    pub(crate) enabled: bool,
    stop: Option<StopTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentLaunchAction { Start, NewSession }

impl AgentLaunchAction {
    pub(crate) fn label(self) -> &'static str {
        match self { Self::Start => "Start", Self::NewSession => "New session" }
    }
}

impl AgentSetSnapshot {
    pub(crate) fn launch_target(self, action: AgentLaunchAction, settings: &Settings, approval: Option<&HostApproval>) -> Result<AgentLaunchTarget, String> {
        if !self.enabled { return Err(format!("Enable the coding-agent panel before requesting {}", action.label())); }
        if self.next_run == u64::MAX { return Err("Coding-agent run identity unavailable".into()); }
        if action == AgentLaunchAction::Start && approval.is_some() {
            return Err("ACP Start is unavailable for an owned invocation".into());
        }
        let invocation = match approval {
            Some(approval) => Some(approval.invocation.clone().filter(|call| approval.active && call.permissions != u64::MAX
                && self.owner.is_some_and(|owner| owner.run == call.run))
                .ok_or("ACP New session needs its original authenticated transmitted uncancelled prompt")?),
            None => None,
        };
        Ok(AgentLaunchTarget { action, before:self, config:LaunchConfigSnapshot::capture(settings), invocation })
    }

    pub(crate) fn target(self, enabled: bool, approval: Option<&HostApproval>) -> Result<AgentSetTarget, String> {
        let stop = if self.enabled && !enabled {
            self.owner.map(|owner| match approval {
                Some(approval) => approval.stop_target(owner),
                None => Ok(StopTarget::External(owner)),
            }).transpose()?
        } else { None };
        Ok(AgentSetTarget { before: self, enabled, stop })
    }
}

impl AgentSetTarget {
    pub(crate) fn needs_approval(&self) -> bool { matches!(self.stop, Some(StopTarget::Acp { .. })) }
}

pub(crate) enum AgentSetResult {
    NoOp,
    Enabled,
    Disabled { stop: Option<StopResult> },
}

const LAUNCH_CONFIG_KEYS: [&str; 5] = ["ACP.Command", "ACP.Workdir", "ACP.Workingdir", "MCP.Name", "MCP.Headers"];

#[derive(Clone, PartialEq)]
struct LaunchConfigSnapshot([Option<Value>; 5]);

impl LaunchConfigSnapshot {
    fn capture(settings: &Settings) -> Self { Self(LAUNCH_CONFIG_KEYS.map(|key| settings.raw(key).cloned())) }
    fn matches(&self, settings: &Settings) -> bool {
        self.0.iter().zip(LAUNCH_CONFIG_KEYS).all(|(value, key)| value.as_ref() == settings.raw(key))
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct AgentLaunchTarget {
    action: AgentLaunchAction,
    before: AgentSetSnapshot,
    config: LaunchConfigSnapshot,
    invocation: Option<AcpInvocation>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NewSessionReviewTarget {
    before: AgentSetSnapshot,
    invocation: AcpInvocation,
}

impl AgentLaunchTarget {
    pub(crate) fn action(&self) -> AgentLaunchAction { self.action }
    pub(crate) fn invocation(&self) -> Option<&AcpInvocation> { self.invocation.as_ref() }
    pub(crate) fn review(&self) -> Option<NewSessionReviewTarget> {
        if self.action != AgentLaunchAction::NewSession { return None; }
        Some(NewSessionReviewTarget { before:self.before, invocation:self.invocation.clone()? })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentLaunchRefusal { Disabled, StartUnavailable, IdentityUnavailable, StaleTarget, ConfigurationChanged, ConsentInvalid }

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DraftSnapshot {
    identity: Option<String>,
    enabled: bool,
    opt_in_epoch: u64,
}

impl DraftSnapshot {
    pub(crate) fn identity(&self) -> Option<&str> { self.identity.as_deref() }
    pub(crate) fn editable(&self) -> bool { self.enabled && self.identity.is_some() }

    pub(crate) fn target(&self, expected: &str, text: String, approval: Option<&HostApproval>) -> Result<DraftTarget, String> {
        if !self.enabled { return Err("Enable the coding-agent panel before editing its message".into()); }
        let identity = self.identity.as_ref().ok_or("Coding-agent draft identity unavailable")?;
        if identity != expected { return Err("Coding-agent draft changed; read its current identity".into()); }
        let invocation = match approval {
            Some(approval) => Some(approval.invocation.clone().filter(|call| approval.active && call.permissions != u64::MAX)
                .ok_or("ACP draft editing needs its original authenticated transmitted uncancelled prompt")?),
            None => None,
        };
        Ok(DraftTarget { before:self.clone(), text, invocation })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DraftReviewTarget {
    before: DraftSnapshot,
    invocation: AcpInvocation,
}

#[derive(Clone, PartialEq)]
pub(crate) struct DraftTarget {
    before: DraftSnapshot,
    text: String,
    invocation: Option<AcpInvocation>,
}

impl DraftTarget {
    pub(crate) fn invocation(&self) -> Option<&AcpInvocation> { self.invocation.as_ref() }
    pub(crate) fn review(&self) -> Option<DraftReviewTarget> {
        Some(DraftReviewTarget { before:self.before.clone(), invocation:self.invocation.clone()? })
    }
}

pub(crate) enum DraftEditResult { Applied, NoOp }
pub(crate) enum DraftRefusal { Disabled, StaleDraft, IdentityUnavailable, ConsentInvalid }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ObjectDiscardDocument {
    pub(crate) revision: u64,
    pub(crate) path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ObjectDiscardReviewTarget {
    input: crate::editor_live2d_objects::ObjectInputIdentity,
    document: ObjectDiscardDocument,
    invocation: AcpInvocation,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ObjectDiscardTarget {
    pub(crate) input: crate::editor_live2d_objects::ObjectInputIdentity,
    pub(crate) document: ObjectDiscardDocument,
    invocation: Option<AcpInvocation>,
}

impl ObjectDiscardTarget {
    pub(crate) fn new(input: crate::editor_live2d_objects::ObjectInputIdentity, document: ObjectDiscardDocument,
        approval: Option<&HostApproval>) -> Result<Self, String> {
        let invocation = match approval {
            Some(approval) => Some(approval.invocation.clone().filter(|call|approval.active && call.permissions != u64::MAX)
                .ok_or("Object discard needs its original authenticated transmitted uncancelled prompt")?),
            None => None,
        };
        Ok(Self { input, document, invocation })
    }
    pub(crate) fn invocation(&self) -> Option<&AcpInvocation> { self.invocation.as_ref() }
    pub(crate) fn review(&self) -> Option<ObjectDiscardReviewTarget> {
        Some(ObjectDiscardReviewTarget { input:self.input.clone(), document:self.document.clone(), invocation:self.invocation.clone()? })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PanelDiscardInput {
    Forms(crate::editor_live2d_forms::FormsDiscardTarget),
    Motion3(crate::editor_motion3::Motion3DiscardTarget),
    Flip(crate::editor_windows::FlipCancelTarget),
    FlipOperation(crate::editor_windows::FlipOperationTarget),
    Browser(crate::editor_windows::BrowserTarget),
}

impl PanelDiscardInput {
    pub(crate) fn action(&self) -> &'static str {
        match self { Self::Forms(input) => input.action().name(), Self::Motion3(input) => input.action().name(),
            Self::Browser(input) => input.operation.action(),
            Self::Flip(_) => "cancel", Self::FlipOperation(input) => input.operation.name() }
    }
    fn review_label(&self) -> &str {
        match self { Self::Forms(input) => input.review_label(), Self::Motion3(input) => input.review_label(),
            Self::Browser(_) => "the captured Command Browser view",
            Self::Flip(_) => "the captured retained Flip Pairing window", Self::FlipOperation(_) => "the captured Flip Pairing view" }
    }
    pub(crate) fn result_key(&self) -> &'static str {
        match self { Self::Forms(_) => "live2dFormDiscard", Self::Motion3(_) => "motion3Discard",
            Self::Browser(_) => "commandBrowserOperation",
            Self::Flip(_) => "flipPairingCancel", Self::FlipOperation(_) => "flipPairingOperation" }
    }
    pub(crate) fn lane_name(&self) -> &'static str {
        match self {
            Self::Forms(_) => "forms", Self::Flip(_) | Self::FlipOperation(_) => "flip",
            Self::Browser(_) => "browser",
            Self::Motion3(input) => match input.action() {
                soul2d_core::editor_controller::Motion3InputAction::DiscardPoint
                | soul2d_core::editor_controller::Motion3InputAction::ReloadPoint => "point",
                soul2d_core::editor_controller::Motion3InputAction::DiscardBindings
                | soul2d_core::editor_controller::Motion3InputAction::ReloadBindings => "bindings",
                soul2d_core::editor_controller::Motion3InputAction::ReloadMotion => "reload",
            },
        }
    }
    pub(crate) fn lane(&self) -> usize {
        match self {
            Self::Forms(_) => 0,
            Self::Flip(_) => 4,
            Self::FlipOperation(_) => 5,
            Self::Browser(_) => 6,
            Self::Motion3(input) => match input.action() {
                soul2d_core::editor_controller::Motion3InputAction::DiscardPoint
                | soul2d_core::editor_controller::Motion3InputAction::ReloadPoint => 1,
                soul2d_core::editor_controller::Motion3InputAction::DiscardBindings
                | soul2d_core::editor_controller::Motion3InputAction::ReloadBindings => 2,
                soul2d_core::editor_controller::Motion3InputAction::ReloadMotion => 3,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PanelDiscardTarget {
    pub(crate) input: PanelDiscardInput,
    pub(crate) document: ObjectDiscardDocument,
    invocation: Option<AcpInvocation>,
}

impl PanelDiscardTarget {
    pub(crate) fn new(input:PanelDiscardInput, document:ObjectDiscardDocument, approval:Option<&HostApproval>) -> Result<Self, String> {
        let invocation = approval.map(HostApproval::input_invocation).transpose()?;
        Ok(Self { input, document, invocation })
    }
    pub(crate) fn invocation(&self) -> Option<&AcpInvocation> { self.invocation.as_ref() }
}

#[derive(Clone, PartialEq)]
pub(crate) struct SendSnapshot {
    owner: StopOwner,
    draft: DraftSnapshot,
    prompt_attempt: PromptAttemptStamp,
}

#[derive(Clone)]
pub(crate) struct SendTarget { before: SendSnapshot }

#[derive(Clone)]
pub(crate) enum SendRefusal { Disabled, Closed, Unavailable, IdentityUnavailable, StaleTarget }

impl SendRefusal {
    pub(crate) fn state(&self) -> &'static str {
        match self { Self::Disabled => "disabled", Self::Closed => "closed", Self::Unavailable => "unavailable",
            Self::IdentityUnavailable => "identity_unavailable", Self::StaleTarget => "stale_target" }
    }
}

pub(crate) enum SendResult { Unavailable, LocalOk, ImmediateError }

impl SendSnapshot {
    pub(crate) fn target(&self, identity: &str) -> Result<SendTarget, SendRefusal> {
        if self.draft.identity() != Some(identity) { return Err(SendRefusal::StaleTarget); }
        Ok(SendTarget { before:self.clone() })
    }
}

pub struct AgentPanel<W: Write = ChildStdin> {
    /// What answers the calls that wait, without the UI thread.
    pub(crate) aside: Aside,
    enabled: bool,
    opt_in_epoch: u64,
    status: String,
    error: Option<String>,
    prompt: PromptDraft,
    /// A settings field changed and was not yet reported to the caller.
    settings_dirty: bool,
    launch: fn(&LaunchSpec) -> Result<Client<W>, String>,
    run: Option<Run<W>>,
    next_run: u64,
    #[cfg(test)]
    before_tick_for_test: Option<Box<dyn FnOnce() + Send>>,
}

impl AgentPanel<ChildStdin> {
    pub fn new() -> Self {
        Self::with_launcher(Client::spawn)
    }
}

impl Default for AgentPanel<ChildStdin> {
    fn default() -> Self {
        Self::new()
    }
}

/// Gives `message` to `handler`, or marks it to be answered on another thread.
fn respond(message: &Value, approval: &mut HostApproval, handler: &mut dyn FnMut(&Value, &mut HostApproval) -> RpcReply) -> RpcReply {
    let mut message = message.clone();
    if let Err(error) = canonical_call(&mut message) {
        return RpcReply::plain(Some(refusal(&message, &error)));
    }
    let name = message["params"]["name"].as_str().unwrap_or_default();
    // The Studio's calls pass the approval in `handler` first.
    if is_aside(&message) && !soul2d_core::studio_host::route(name) {
        approval.answer_aside = true;
        return RpcReply::plain(None);
    }
    handler(&message, approval)
}

fn mcp_entry(settings: &Settings, endpoint: &McpEndpoint) -> Result<McpHttp, String> {
    let mut mcp = McpHttp::from_settings(settings, endpoint.url())?;
    mcp.headers = authorized_headers(&mcp.headers, &endpoint.token);
    Ok(mcp)
}

impl<W: Write> AgentPanel<W> {
    /// A panel that starts agents with `launch` (the editor uses [`Client::spawn`]).
    pub fn with_launcher(launch: fn(&LaunchSpec) -> Result<Client<W>, String>) -> Self {
        Self {
            enabled: false,
            opt_in_epoch: 0,
            status: "Idle".to_string(),
            error: None,
            prompt: PromptDraft::new(),
            settings_dirty: false,
            launch,
            run: None,
            next_run: 0,
            aside: Aside::default(),
            #[cfg(test)]
            before_tick_for_test: None,
        }
    }

    /// Bind the MCP endpoint, launch the agent from `ACP.Command` / `ACP.Workdir`, and send `initialize`.
    /// Does not launch while the panel is disabled.
    pub(crate) fn start(&mut self, settings: &Settings) -> AgentRestartResult {
        self.start_with(settings, Client::shutdown)
    }

    fn start_with(&mut self, settings: &Settings,
        shutdown: impl FnOnce(&mut Client<W>) -> Result<Option<std::process::ExitStatus>, String>) -> AgentRestartResult {
        let stop = self.stop_with(shutdown);
        if self.run.is_some() {
            return AgentRestartResult { phase:AgentRestartPhase::ShutdownFailedRetained, stop };
        }
        if !self.enabled {
            return AgentRestartResult { phase:AgentRestartPhase::Disabled, stop };
        }
        let launched = (|| {
            let spec = LaunchSpec::from_settings(settings)?;
            let endpoint = McpEndpoint::bind()?;
            let mcp = mcp_entry(settings, &endpoint)?;
            let client = (self.launch)(&spec)?;
            Ok::<_, String>((client, mcp, endpoint))
        })();
        let phase = match launched {
            Ok((client, mcp, endpoint)) => {
                if self.attach(client, Some(mcp), Some(endpoint)) { AgentRestartPhase::InitializationRequested }
                else if self.run.is_some() { AgentRestartPhase::InitializeWriteFailedRetained }
                else { AgentRestartPhase::StartFailed }
            }
            Err(error) => { self.fail("Start failed", error); AgentRestartPhase::StartFailed }
        };
        AgentRestartResult { phase, stop }
    }

    /// Restart the agent with an empty conversation.
    pub(crate) fn new_session(&mut self, settings: &Settings) -> AgentRestartResult {
        self.start(settings)
    }

    /// Take over a connected client (the real launch path and the tests both end here) and initialize it.
    /// Returns whether initialize was written; a failed write still retains the client.
    pub fn attach(&mut self, mut client: Client<W>, mcp: Option<McpHttp>, endpoint: Option<McpEndpoint>) -> bool {
        self.stop();
        if self.run.is_some() { return false; }
        let Some(next) = self.next_run.checked_add(1) else {
            self.fail("Start failed", "ACP run identity exhausted".into());
            return false;
        };
        let id = self.next_run;
        self.next_run = next;
        client.set_mcp_http(mcp);
        self.error = None;
        let initialized = match client.initialize() {
            Ok(()) => { self.status = "Initializing...".to_string(); true }
            Err(error) => { self.fail("Initialize failed", error); false }
        };
        self.run = Some(Run { id, stop_epoch: 0, client, block_times: Vec::new(), endpoint, briefed: false, closed: false,
            host_approval: HostApproval::default(), pending_reply: None, next_call: 0 });
        initialized
    }

    #[cfg(test)]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        let _ = self.set_enabled_with(enabled, Client::shutdown);
    }

    fn set_enabled_with(&mut self, enabled: bool,
        shutdown: impl FnOnce(&mut Client<W>) -> Result<Option<std::process::ExitStatus>, String>) -> AgentSetResult {
        if self.enabled == enabled { return AgentSetResult::NoOp; }
        self.opt_in_epoch = self.opt_in_epoch.saturating_add(1);
        let result = if !enabled {
            let stop = self.stop_with(shutdown);
            if self.run.is_none() { self.status = "Idle".to_string(); }
            AgentSetResult::Disabled { stop }
        } else { AgentSetResult::Enabled };
        self.enabled = enabled;
        result
    }

    pub(crate) fn set_snapshot(&self) -> Result<AgentSetSnapshot, String> {
        if self.opt_in_epoch == u64::MAX || (self.run.is_some() && self.stop_owner().is_none()) {
            return Err("Coding agent Set identity exhausted".into());
        }
        Ok(AgentSetSnapshot { enabled: self.enabled, epoch: self.opt_in_epoch,
            next_run: self.next_run, owner: self.stop_owner() })
    }

    pub(crate) fn set_status(&self, target: &AgentSetTarget, admitted: bool) -> Result<(), StopRefusal> {
        if self.set_snapshot().ok() != Some(target.before) { return Err(StopRefusal::StaleTarget); }
        if let Some(stop) = &target.stop { self.stop_status(stop, true)?; }
        if target.needs_approval() && !admitted {
            let approval = &self.run.as_ref().unwrap().host_approval;
            if approval.set_review().as_ref() != Some(target) || approval.request.as_ref().is_none_or(|request|
                request.created.elapsed() >= HOST_APPROVAL_TIMEOUT) { return Err(StopRefusal::ConsentInvalid); }
        }
        Ok(())
    }

    pub(crate) fn invalidate_set(&mut self, target: &AgentSetTarget) {
        if let Some(run) = &mut self.run {
            if run.host_approval.set_review().as_ref() == Some(target) {
                if let Some(request) = &mut run.host_approval.request { request.decision = ApprovalDecision::Stale; }
            }
        }
    }

    pub(crate) fn set_if_current(&mut self, target: &AgentSetTarget) -> Result<AgentSetResult, StopRefusal> {
        self.set_status(target, true)?;
        if let Some(stop) = &target.stop { self.seal_stop(stop)?; }
        Ok(self.set_enabled_with(target.enabled, Client::shutdown))
    }

    pub(crate) fn launch_status(&self, target: &AgentLaunchTarget, settings: &Settings, admitted: bool) -> Result<(), AgentLaunchRefusal> {
        if !self.enabled { return Err(AgentLaunchRefusal::Disabled); }
        let current = self.set_snapshot().map_err(|_| AgentLaunchRefusal::IdentityUnavailable)?;
        if current.next_run == u64::MAX { return Err(AgentLaunchRefusal::IdentityUnavailable); }
        if current != target.before { return Err(AgentLaunchRefusal::StaleTarget); }
        if !target.config.matches(settings) { return Err(AgentLaunchRefusal::ConfigurationChanged); }
        if target.action == AgentLaunchAction::Start && !self.controls().start {
            return Err(AgentLaunchRefusal::StartUnavailable);
        }
        if let Some(invocation) = &target.invocation {
            let run = self.run.as_ref().ok_or(AgentLaunchRefusal::ConsentInvalid)?;
            if run.id != invocation.run || run.closed || run.client.active_prompt() != Some(invocation.prompt)
                || invocation.permissions == u64::MAX || run.client.permission_epoch() != invocation.permissions {
                return Err(AgentLaunchRefusal::ConsentInvalid);
            }
            if !admitted && (run.host_approval.new_session_review() != target.review()
                || run.host_approval.request.as_ref().is_none_or(|request| request.created.elapsed() >= HOST_APPROVAL_TIMEOUT)) {
                return Err(AgentLaunchRefusal::ConsentInvalid);
            }
        }
        Ok(())
    }

    pub(crate) fn invalidate_new_session_review(&mut self, target: &NewSessionReviewTarget) {
        if let Some(run) = &mut self.run {
            if let Some(request) = &mut run.host_approval.request {
                if matches!(&request.target, ApprovalTarget::CodingAgentNewSession(review) if review == target)
                    && !matches!(request.decision, ApprovalDecision::Denied) {
                    request.decision = ApprovalDecision::Stale;
                }
            }
        }
    }

    pub(crate) fn close_new_session_review(&mut self, target: &NewSessionReviewTarget) {
        if let Some(run) = &mut self.run {
            if run.host_approval.request.as_ref().is_some_and(|request|
                matches!(&request.target, ApprovalTarget::CodingAgentNewSession(review) if review == target)) {
                run.clear_approval("The editor is closing; the coding agent was not restarted");
            }
        }
    }

    pub(crate) fn launch_if_current(&mut self, target: &AgentLaunchTarget, settings: &Settings) -> Result<AgentRestartResult, AgentLaunchRefusal> {
        self.launch_status(target, settings, true)?;
        if let Some(invocation) = &target.invocation {
            if !self.run.as_mut().unwrap().client.seal_permission_intake(invocation.permissions) {
                return Err(AgentLaunchRefusal::ConsentInvalid);
            }
        }
        Ok(match target.action {
            AgentLaunchAction::Start => self.start(settings),
            AgentLaunchAction::NewSession => self.new_session(settings),
        })
    }

    pub(crate) fn draft_snapshot(&self) -> DraftSnapshot {
        DraftSnapshot { identity:self.prompt.identity().filter(|_| self.opt_in_epoch != u64::MAX)
                .map(|identity| format!("{identity}:{}", self.opt_in_epoch)),
            enabled:self.enabled, opt_in_epoch:self.opt_in_epoch }
    }

    pub(crate) fn draft_status(&self, target: &DraftTarget, admitted: bool) -> Result<(), DraftRefusal> {
        let current = self.draft_snapshot();
        if !current.enabled { return Err(DraftRefusal::Disabled); }
        if current.identity.is_none() { return Err(DraftRefusal::IdentityUnavailable); }
        if current != target.before { return Err(DraftRefusal::StaleDraft); }
        if let Some(invocation) = &target.invocation {
            let run = self.run.as_ref().ok_or(DraftRefusal::ConsentInvalid)?;
            if run.id != invocation.run || run.closed || run.client.active_prompt() != Some(invocation.prompt)
                || invocation.permissions == u64::MAX || run.client.permission_epoch() != invocation.permissions {
                return Err(DraftRefusal::ConsentInvalid);
            }
            if !admitted && (run.host_approval.draft_review().as_ref() != Some(target)
                || run.host_approval.request.as_ref().is_none_or(|request| request.created.elapsed() >= HOST_APPROVAL_TIMEOUT)) {
                return Err(DraftRefusal::ConsentInvalid);
            }
        }
        Ok(())
    }

    pub(crate) fn invalidate_draft_review(&mut self, target: &DraftReviewTarget) {
        if let Some(run) = &mut self.run {
            if let Some(request) = &mut run.host_approval.request {
                if matches!(&request.target, ApprovalTarget::CodingAgentDraft(review) if review == target)
                    && !matches!(request.decision, ApprovalDecision::Denied) {
                    request.decision = ApprovalDecision::Stale;
                }
            }
            run.host_approval.redact_finished_draft();
        }
    }

    pub(crate) fn close_draft_review(&mut self, target: &DraftReviewTarget) {
        if let Some(run) = &mut self.run {
            if run.host_approval.request.as_ref().is_some_and(|request|
                matches!(&request.target, ApprovalTarget::CodingAgentDraft(review) if review == target)) {
                run.clear_approval("The editor is closing; the draft was not replaced");
            }
        }
    }

    pub(crate) fn replace_draft_if_current(&mut self, target: DraftTarget) -> Result<DraftEditResult, DraftRefusal> {
        self.draft_status(&target, true)?;
        Ok(if self.prompt.replace(target.text) { DraftEditResult::Applied } else { DraftEditResult::NoOp })
    }

    pub(crate) fn object_discard_status(&self, target: &ObjectDiscardTarget, admitted: bool) -> bool {
        let Some(invocation) = target.invocation() else { return true };
        let Some(run) = &self.run else { return false };
        self.input_invocation_live(invocation)
            && (admitted || (run.host_approval.object_discard_review().as_ref() == Some(target)
                && run.host_approval.request.as_ref().is_some_and(|request|request.created.elapsed() < HOST_APPROVAL_TIMEOUT)))
    }

    fn input_invocation_live(&self, invocation:&AcpInvocation) -> bool {
        self.run.as_ref().is_some_and(|run| run.id == invocation.run && !run.closed
            && run.client.prompt_active() && !run.client.conversation.cancelling()
            && run.client.active_prompt() == Some(invocation.prompt) && invocation.permissions != u64::MAX
            && run.client.permission_epoch() == invocation.permissions)
    }

    pub(crate) fn panel_discard_status(&self, target:&PanelDiscardTarget, admitted:bool) -> bool {
        let Some(invocation) = target.invocation() else { return true };
        self.input_invocation_live(invocation) && (admitted || self.run.as_ref().is_some_and(|run|
            run.host_approval.panel_discard_review().as_ref() == Some(target)
                && run.host_approval.request.as_ref().is_some_and(|request|request.created.elapsed() < HOST_APPROVAL_TIMEOUT)))
    }

    pub(crate) fn invalidate_panel_discard(&mut self, target:&PanelDiscardTarget, closing:bool) {
        let Some(run) = &mut self.run else { return };
        if run.host_approval.request.as_ref().is_some_and(|request|
            matches!(&request.target, ApprovalTarget::PanelDiscard(review) if review == target)) {
            if closing { run.clear_approval("The editor is closing; panel inputs were not discarded"); }
            else if let Some(request) = &mut run.host_approval.request {
                if !matches!(request.decision, ApprovalDecision::Denied) { request.decision = ApprovalDecision::Stale; }
            }
        }
    }

    pub(crate) fn invalidate_object_discard_review(&mut self, target: &ObjectDiscardReviewTarget) {
        if let Some(run) = &mut self.run {
            if let Some(request) = &mut run.host_approval.request {
                if matches!(&request.target, ApprovalTarget::ObjectDiscard(review) if review == target)
                    && !matches!(request.decision, ApprovalDecision::Denied) { request.decision = ApprovalDecision::Stale; }
            }
        }
    }

    pub(crate) fn close_object_discard_review(&mut self, target: &ObjectDiscardReviewTarget) {
        if let Some(run) = &mut self.run {
            if run.host_approval.request.as_ref().is_some_and(|request|
                matches!(&request.target, ApprovalTarget::ObjectDiscard(review) if review == target)) {
                run.clear_approval("The editor is closing; Object inputs were not discarded");
            }
        }
    }

    #[cfg(test)]
    pub fn status(&self) -> &str {
        &self.status
    }

    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn set_prompt_for_test(&mut self, text: String) {
        self.prompt.replace(text);
    }

    #[cfg(test)]
    pub(crate) fn prompt_text_for_test(&self) -> &str {
        &self.prompt
    }

    #[cfg(test)]
    pub(crate) fn retains_draft_review_text_for_test(&self) -> bool {
        self.run.as_ref().and_then(|run| run.host_approval.request.as_ref())
            .is_some_and(|request| matches!(request.target, ApprovalTarget::CodingAgentDraft(_)) && request.call.get("text").is_some())
    }

    #[cfg(test)]
    pub(crate) fn mcp_endpoint_for_test(&self) -> &McpEndpoint {
        self.run.as_ref().unwrap().endpoint.as_ref().unwrap()
    }

    #[cfg(test)]
    pub(crate) fn before_next_tick_for_test(&mut self, hook: impl FnOnce() + Send + 'static) {
        assert!(self.before_tick_for_test.is_none());
        self.before_tick_for_test = Some(Box::new(hook));
    }

    #[cfg(test)]
    pub(crate) fn expire_host_approval_for_test(&mut self) {
        self.run.as_mut().unwrap().host_approval.request.as_mut().unwrap().created = Instant::now() - HOST_APPROVAL_TIMEOUT;
    }

    /// The URL offered to the running agent (the token is never exposed).
    pub fn mcp_url(&self) -> Option<&str> {
        self.run.as_ref()?.endpoint.as_ref().map(McpEndpoint::url)
    }

    #[cfg(test)]
    pub(crate) fn mcp_token_for_test(&self) -> Option<&str> {
        self.run.as_ref()?.endpoint.as_ref().map(McpEndpoint::token_for_test)
    }

    pub fn state(&self) -> PanelState {
        let client = self.run.as_ref().map(|run| &run.client);
        PanelState {
            enabled: self.enabled,
            has_client: client.is_some(),
            closed: self.run.as_ref().is_some_and(|run| run.closed),
            ready: client.is_some_and(Client::is_initialized),
            turn_active: client.is_some_and(Client::prompt_active),
            cancelling: client.is_some_and(|client| client.conversation.cancelling()),
            awaiting_permission: client.is_some_and(|client| !client.conversation.permissions.is_empty()),
            prompt_present: !self.prompt.trim().is_empty(),
        }
    }

    /// `editor_coding_agent_read`.
    pub(crate) fn read(&self, call: &Value) -> Value {
        let run = self.run.as_ref();
        let blocks = run.map_or(&[][..], |run| &run.client.conversation.blocks);
        let since = call["since"].as_u64().map_or(0, |since| (since as usize).min(blocks.len()));
        let end = blocks.len().min(since + call["limit"].as_u64().unwrap_or(50) as usize);
        let items: Vec<Value> = (since..end).map(|index| {
            let block = &blocks[index];
            let text = if block.kind == RoleKind::Tool {
                let view = block_view(block, false);
                format!("{} {}\n{}", view.header, view.status, view.body.join("\n"))
            } else { block.lines.join("\n") };
            json!({"index": index, "role": block.role, "text": text.chars().take(READ_MAX_CHARS).collect::<String>(),
                "time": run.and_then(|run| run.block_times.get(index))})
        }).collect();
        // The last entry grows while the agent writes, so it is read again.
        let grows = end == blocks.len() && run.is_some_and(|run| run.client.prompt_active());
        json!({"items": items, "plan": run.and_then(|run| run.client.conversation.plan.as_ref()).map_or_else(Vec::new, plan_lines),
            "status": self.status, "error": self.error, "next": if grows { end.saturating_sub(1).max(since) } else { end },
            "pendingPermission": self.permission().map(|request| json!({
                "summary": ellipsize(&request.reason, LABEL_MAX_CHARS * 4), "tool": request.params["toolCall"]["title"]}))})
    }

    pub fn controls(&self) -> Controls {
        controls(&self.state())
    }

    fn fail(&mut self, status: &str, error: String) {
        self.status = status.to_string();
        self.error = Some(error_head(&error).to_string());
    }

    /// Stop the agent (waits briefly for it to exit, then kills it) and close the MCP endpoint.
    pub fn stop(&mut self) {
        let _ = self.stop_with(Client::shutdown);
    }

    fn stop_with(&mut self, shutdown: impl FnOnce(&mut Client<W>) -> Result<Option<std::process::ExitStatus>, String>) -> Option<StopResult> {
        let mut result = None;
        if let Some(run) = self.run.as_mut() {
            run.stop_epoch = run.stop_epoch.saturating_add(1);
            run.closed = true;
            let approval_reply_failed = !run.clear_approval("The ACP session stopped before the operation was approved");
            run.endpoint = None;
            if let Err(error) = shutdown(&mut run.client) {
                self.fail("Stop failed; client ownership retained", error);
                return Some(StopResult::FailedRetained { approval_reply_failed });
            }
            self.run = None;
            self.status = "Stopped".into();
            result = Some(StopResult::Stopped { approval_reply_failed });
        }
        self.error = None;
        result
    }

    pub(crate) fn stop_owner(&self) -> Option<StopOwner> {
        let run = self.run.as_ref().filter(|run| run.stop_epoch != u64::MAX)?;
        Some(StopOwner { run: run.id, epoch: run.stop_epoch })
    }

    pub(crate) fn invalidate_stop(&mut self, target: &StopTarget) {
        if let Some(run) = self.run.as_mut().filter(|run| run.id == target.owner().run) {
            if run.host_approval.stop_review().as_ref() == Some(target) {
                if let Some(request) = &mut run.host_approval.request {
                    if !matches!(request.decision, ApprovalDecision::Denied) { request.decision = ApprovalDecision::Stale; }
                }
            }
        }
    }

    pub(crate) fn stop_status(&self, target: &StopTarget, admitted: bool) -> Result<(), StopRefusal> {
        if self.stop_owner() != Some(target.owner()) { return Err(StopRefusal::StaleTarget); }
        let run = self.run.as_ref().unwrap();
        if let StopTarget::Acp { invocation, .. } = target {
            if run.id != invocation.run || run.closed || run.client.active_prompt() != Some(invocation.prompt)
                || run.client.permission_epoch() != invocation.permissions {
                return Err(StopRefusal::ConsentInvalid);
            }
            if !admitted && (run.host_approval.stop_review().as_ref() != Some(target)
                || run.host_approval.request.as_ref().is_none_or(|request|
                    !matches!(request.decision, ApprovalDecision::Pending | ApprovalDecision::AllowedOnce)
                        || request.created.elapsed() >= HOST_APPROVAL_TIMEOUT)) {
                return Err(StopRefusal::ConsentInvalid);
            }
        }
        Ok(())
    }

    pub(crate) fn stop_if_current(&mut self, target: &StopTarget) -> Result<StopResult, StopRefusal> {
        self.stop_status(target, true)?;
        self.seal_stop(target)?;
        self.stop_with(Client::shutdown).ok_or(StopRefusal::StaleTarget)
    }

    fn seal_stop(&mut self, target: &StopTarget) -> Result<(), StopRefusal> {
        if let StopTarget::Acp { invocation, .. } = target {
            if !self.run.as_mut().unwrap().client.seal_permission_intake(invocation.permissions) {
                return Err(StopRefusal::ConsentInvalid);
            }
        }
        Ok(())
    }

    pub(crate) fn owner(&self) -> Option<u64> {
        self.run.as_ref().map(|run| run.id)
    }

    pub(crate) fn invalidate_quit(&mut self, target: &AcpInvocation) {
        if let Some(run) = self.run.as_mut().filter(|run| run.id == target.run) {
            run.host_approval.invalidate_quit(target);
        }
    }

    pub(crate) fn quit_status(&self, target: &AcpInvocation, admitted_at: Option<Instant>) -> Result<bool, String> {
        let run = self.run.as_ref().filter(|run| run.id == target.run).ok_or("ACP client changed or stopped")?;
        if run.closed || run.client.permission_epoch() != target.permissions {
            return Err("ACP disconnected or received a new permission request".into());
        }
        if admitted_at.is_none() && (run.host_approval.quit_review().as_ref() != Some(target)
            || run.host_approval.request.as_ref().is_none_or(|request|
                !matches!(request.decision, ApprovalDecision::Pending | ApprovalDecision::AllowedOnce))) {
            return Err("Lifecycle review expired, was denied or was invalidated".into());
        }
        if run.client.active_prompt() == Some(target.prompt) { return Ok(false); }
        match (admitted_at, run.client.prompt_completion()) {
            (Some(admitted), Some(done)) if done.id == target.prompt && done.outcome == PromptOutcome::Completed
                && done.received_at > admitted => Ok(true),
            _ => Err("Initiating ACP prompt ended, changed or was cancelled".into()),
        }
    }

    pub(crate) fn release_for_quit(&mut self, target: &AcpInvocation, admitted_at: Instant) -> QuitRelease {
        self.pump();
        match self.quit_status(target, Some(admitted_at)) {
            Ok(false) => QuitRelease::Waiting,
            Err(reason) => QuitRelease::Invalid(reason),
            Ok(true) => {
                if !self.run.as_mut().unwrap().client.seal_permission_intake(target.permissions) {
                    return QuitRelease::Invalid("ACP permission or disconnection raced with release".into());
                }
                self.stop();
                if self.run.is_none() { QuitRelease::Released }
                else { QuitRelease::Invalid(self.error.clone().unwrap_or_else(|| "ACP shutdown was not confirmed".into())) }
            }
        }
    }

    pub(crate) fn send_snapshot(&self) -> Result<SendSnapshot, SendRefusal> {
        if !self.enabled { return Err(SendRefusal::Disabled); }
        let run = self.run.as_ref().ok_or(SendRefusal::Unavailable)?;
        if run.closed { return Err(SendRefusal::Closed); }
        if !self.controls().send { return Err(SendRefusal::Unavailable); }
        let draft = self.draft_snapshot();
        if draft.identity().is_none() { return Err(SendRefusal::IdentityUnavailable); }
        Ok(SendSnapshot { owner:self.stop_owner().ok_or(SendRefusal::IdentityUnavailable)?, draft,
            prompt_attempt:run.client.prompt_attempt_stamp().ok_or(SendRefusal::IdentityUnavailable)? })
    }

    pub(crate) fn send_if_current(&mut self, target: &SendTarget, briefing: Option<&str>) -> Result<SendResult, SendRefusal> {
        if self.send_snapshot()? != target.before { return Err(SendRefusal::StaleTarget); }
        Ok(self.send(briefing))
    }

    /// Send the prompt box to the agent, with the briefing once per run.
    pub(crate) fn send(&mut self, briefing: Option<&str>) -> SendResult {
        if !self.controls().send {
            return SendResult::Unavailable;
        }
        let Some(run) = self.run.as_mut() else { return SendResult::Unavailable };
        let briefing = if run.briefed { None } else { briefing };
        match run.client.send_prompt_with(&self.prompt, briefing) {
            Ok(_) => {
                run.briefed |= briefing.is_some();
                run.clear_approval("A new ACP prompt invalidated the pending settings change");
                self.prompt.clear();
                self.status = "Waiting for the agent".to_string();
                self.error = None;
                SendResult::LocalOk
            }
            Err(error) => { self.fail("Send failed", error); SendResult::ImmediateError }
        }
    }

    pub(crate) fn cancel_target(&self) -> Option<CancelTarget> {
        if !self.controls().cancel { return None; }
        let run = self.run.as_ref()?;
        Some(CancelTarget { run: run.id, prompt: run.client.cancellable_prompt()? })
    }

    pub(crate) fn cancel_if_current(&mut self, expected: CancelTarget) -> Option<CancelResult> {
        if self.cancel_target() != Some(expected) { return None; }
        Some(self.cancel())
    }

    pub(crate) fn cancel(&mut self) -> CancelResult {
        if !self.controls().cancel {
            return CancelResult::Unavailable;
        }
        let Some(run) = self.run.as_mut() else { return CancelResult::Unavailable };
        let approval_reply_failed = !run.clear_approval("The ACP prompt was cancelled before the operation was approved");
        match run.client.cancel() {
            Ok(()) => {
                self.status = "Cancelling".to_string();
                CancelResult::Requested { approval_reply_failed }
            }
            Err(error) => {
                self.fail("Cancel failed", error);
                CancelResult::WriteFailed { approval_reply_failed }
            }
        }
    }

    /// The permission request shown to the user: the oldest one that is waiting.
    pub fn permission(&self) -> Option<PermissionRequest> {
        self.run.as_ref()?.client.conversation.permissions.first().cloned()
    }

    /// Press button `choice` of [`permission_view`] for the current request.
    pub fn answer_permission(&mut self, choice: usize) {
        let Some(request) = self.permission() else { return };
        let view = permission_view(&request);
        let Some(chosen) = view.choices.get(choice).filter(|chosen| chosen.selectable && view.answerable) else {
            return;
        };
        let Some(run) = self.run.as_mut() else { return };
        match run.client.answer_permission(&request.id, request.generation, chosen.option_id.as_deref()) {
            Ok(true) => self.status = "Permission answered".to_string(),
            Ok(false) => self.status = "Permission request expired".to_string(),
            Err(error) => self.fail("Permission answer failed", error),
        }
    }

    /// Fold everything the agent has sent into the panel. Never blocks.
    pub fn pump(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        let items = run.client.poll();
        for item in items {
            match item {
                Incoming::Initialized => self.status = "Initialized".to_string(),
                Incoming::InitFailed(error) => self.fail("Initialize failed", error),
                Incoming::SessionReady(_) => self.status = "Session ready".to_string(),
                Incoming::SessionFailed(error) => self.fail("Session failed", error),
                Incoming::PromptFinished(done) => match done.outcome {
                    PromptOutcome::Failed(error) => self.fail("Prompt failed", error),
                    PromptOutcome::Completed => self.status = "Done (end_turn)".into(),
                    PromptOutcome::Cancelled => self.status = "Done (cancelled)".into(),
                    PromptOutcome::Stopped(reason) => self.status = reason.map(|reason| format!("Done ({reason})")).unwrap_or_else(|| "Done".into()),
                },
                Incoming::Error(error) | Incoming::Malformed(error) => self.error = Some(error_head(&error).to_string()),
                Incoming::Disconnected(_) => {
                    self.status = "Agent stream closed".to_string();
                    if let Some(run) = self.run.as_mut() {
                        run.closed = true;
                        run.endpoint = None;
                    }
                }
                Incoming::Update(_) | Incoming::Permission(_) | Incoming::PermissionCancelled(_) | Incoming::Ping(_)
                | Incoming::Other(_) => {}
            }
        }
        if let Some(run) = self.run.as_mut() {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_secs());
            run.block_times.resize_with(run.client.conversation.blocks.len(), || soul2d_core::autosave::saved_at(now));
        }
        self.sync_approval();
    }

    fn sync_approval(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        let active = run.client.prompt_active() && !run.client.conversation.cancelling() && !run.closed;
        if !active {
            run.clear_approval("The ACP prompt ended before the operation was approved");
        } else if run.pending_reply.is_some() && run.host_approval.request.as_ref().is_some_and(|request|
            matches!(request.decision, ApprovalDecision::Pending | ApprovalDecision::AllowedOnce)
                && request.created.elapsed() >= HOST_APPROVAL_TIMEOUT) {
            run.clear_approval("Host approval expired; the operation was not applied");
        }
        run.host_approval.set_active(active);
        run.host_approval.input_context = if active { run.client.active_prompt().map(|prompt|
            (run.id, prompt, run.client.permission_epoch())) } else { None };
    }

    pub fn host_approval_window(&mut self, ctx: &egui::Context, path: Option<&Path>) {
        if let Some(run) = self.run.as_mut() {
            run.host_approval.show(ctx, path);
        }
    }

    /// Serve the MCP connections that are waiting. Each JSON-RPC message goes to `handler`, which the editor
    /// routes through its controller so the agent meets the same file-operation gates as other clients.
    /// `handler` is only called when a request arrives. Returns how many connections were served.
    pub(crate) fn serve_mcp(&mut self, path: Option<&Path>, handler: &mut dyn FnMut(&Value, &mut HostApproval) -> RpcReply) -> usize {
        self.sync_approval();
        let Some(run) = self.run.as_mut() else { return 0 };
        let Some(endpoint) = run.endpoint.as_ref() else { return 0 };
        run.host_approval.refresh_destination(path);
        let mut served = 0;
        if run.host_approval.resolved() {
            if let Some((call, pending)) = run.pending_reply.take() {
                // A Studio call depends on nothing here that could have changed since the review.
                if run.host_approval.request.as_ref().is_some_and(|request|
                    request.target == ApprovalTarget::Studio && matches!(request.decision, ApprovalDecision::AllowedOnce)) {
                    self.aside.answer(pending);
                } else if let Err(error) = pending.finish(&mut |message| {
                    run.host_approval.defer_current = false;
                    run.host_approval.invocation = run.client.active_prompt().map(|prompt| AcpInvocation {
                        run: run.id, prompt, call, permissions: run.client.permission_epoch() });
                    respond(message, &mut run.host_approval, handler)
                }) {
                    eprintln!("acp-mcp: response failed: {error}");
                }
                if run.host_approval.request.as_ref().is_some_and(|request|
                    matches!(request.decision, ApprovalDecision::Stale | ApprovalDecision::AllowedOnce)) {
                    run.host_approval.request = None;
                }
                served += 1;
            }
        }
        let mut streams = endpoint.accept_pending(MAX_CONNECTIONS_PER_FRAME);
        if streams.is_empty() {
            return served;
        }
        served += streams.len();
        let token = endpoint.token.clone();
        for stream in streams.drain(..) {
            let mut staged = None;
            let mut occurrence = 0;
            let pending = handle_connection_deferred(stream, Some(&token), MCP_BUDGET, &mut |message| {
                run.host_approval.defer_current = false;
                occurrence = run.next_call;
                run.host_approval.invocation = run.next_call.checked_add(1).and_then(|next| {
                    run.next_call = next;
                    run.client.active_prompt().map(|prompt| AcpInvocation {
                        run: run.id, prompt, call: occurrence, permissions: run.client.permission_epoch() })
                });
                let response = respond(message, &mut run.host_approval, handler);
                if run.host_approval.answer_aside {
                    HttpDispatch::Defer
                } else if run.host_approval.defer_current {
                    staged = run.host_approval.request.take();
                    HttpDispatch::Defer
                } else {
                    HttpDispatch::Reply(response)
                }
            });
            if let Err(error) = &pending { eprintln!("acp-mcp: response failed: {error}"); }
            if std::mem::take(&mut run.host_approval.answer_aside) {
                if let Ok(Some(pending)) = pending { self.aside.answer(pending); }
            } else if let (Ok(Some(pending)), Some(request)) = (pending, staged) {
                run.host_approval.request = Some(request);
                run.pending_reply = Some((occurrence, pending));
            } else if run.host_approval.defer_current {
                run.host_approval.request = None;
            }
            run.host_approval.defer_current = false;
            run.host_approval.invocation = None;
        }
        served
    }

    /// Process lifecycle events before constructing the view used to serve MCP, drawn or not.
    pub(crate) fn tick(&mut self, ctx: &egui::Context) {
        #[cfg(test)]
        if let Some(hook) = self.before_tick_for_test.take() { hook(); }
        self.pump();
        if self.run.as_ref().is_some_and(|run| !run.closed) {
            ctx.request_repaint_after(REPAINT_EVERY);
        }
    }

    // -- drawing --------------------------------------------------------------------------------

    /// Draw the panel. The caller must also tick and serve MCP every frame, drawn or not.
    /// Returns true when a settings field was edited and the caller should write the settings file.
    pub fn show(&mut self, ui: &mut egui::Ui, settings: &mut Settings, snapshot: &Value, briefing: Option<&str>) -> bool {
        let mut enabled = self.enabled;
        ui.checkbox(&mut enabled, "Enable coding agent (ACP)")
            .on_hover_text("Runs the configured program and offers it a local, token-protected MCP endpoint.");
        if enabled != self.enabled {
            self.set_enabled(enabled);
        }
        if !self.enabled {
            if self.run.is_some() {
                ui.weak("Off. An ACP client is still owned because shutdown failed; enable the panel to retry Stop.");
            } else {
                ui.weak("Off: no agent is started and no port is opened.");
            }
            return false;
        }
        let saved = self.settings_fields(ui, settings);
        self.buttons(ui, settings);
        self.status_line(ui);
        self.error_view(ui);
        ui.separator();
        self.conversation_view(ui);
        self.plan_view(ui);
        self.permission_prompt(ui);
        self.split_prompt(ui, snapshot);
        self.prompt_row(ui, briefing);
        saved
    }

    fn split_prompt(&mut self, ui: &mut egui::Ui, snapshot: &Value) {
        if snapshot["documentFormat"] != "inx" || snapshot["partSplit"]["open"] != true {
            return;
        }
        let http = self.run.as_ref().is_some_and(|run|
            run.client.is_initialized() && run.client.agent_supports_mcp_http());
        let state = self.state();
        let available = http && self.prompt.trim().is_empty()
            && !state.turn_active && !state.cancelling && !state.awaiting_permission;
        if ui.add_enabled(available, egui::Button::new("Split this image")).clicked() {
            self.prompt.replace(format!(
                "Split the illustration currently loaded in this editor into proposed Parts.\n\
                 Use only the existing Soul2D MCP server offered to this ACP session; skip the Skill's host setup.\n\
                 First read resource://soul2d/part-split/plan and note its documentRevision and draftRevision.\n\
                 Inspect resource://soul2d/part-split/source and the overlays, propose masks, and review coverage.\n\
                 Leave the result as a draft: do not call split_apply. Ask the person to inspect Part split review\n\
                 and press Apply reviewed split. This replaces the Skill's raw apply step for ACP.\n\
                 Check illustration_providers. Only use local-v1 if already enabled. Read current revisions before each proposal.\n\
                 Do not invoke external segmentation or inpainting providers. Never log image bytes.\n\
                 Leave role acceptance to the person in Part recognition.\n\
                 Follow this Skill for the taxonomy, mask operations and failure cases:\n\n{}",
                include_str!("../../.cursor/skills/split-illustration/SKILL.md")
            ));
        }
        if !http {
            ui.weak("Start an ACP agent with HTTP MCP support to prepare a split request.");
        }
        ui.weak("Prepares text only. Review it before Send; apply the result in Part split review.");
    }

    fn settings_fields(&mut self, ui: &mut egui::Ui, settings: &mut Settings) -> bool {
        let mut saved = false;
        let command = settings.get_or("ACP.Command", String::new()).unwrap_or_default();
        let fallback = settings.get::<String>("ACP.Workingdir").unwrap_or_default();
        let workdir = settings.get_or("ACP.Workdir", fallback).unwrap_or_default();
        for (label, key, mut value) in [
            ("Command", "ACP.Command", command),
            ("Working Dir (optional)", "ACP.Workdir", workdir),
        ] {
            let caption = ui.label(label);
            let response = ui.text_edit_singleline(&mut value).labelled_by(caption.id);
            if response.changed() {
                match settings.set(key, value) {
                    Ok(()) => self.settings_dirty = true,
                    Err(error) => self.error = Some(error),
                }
            }
            if response.lost_focus() && self.settings_dirty {
                self.settings_dirty = false;
                saved = true;
            }
        }
        saved
    }

    fn buttons(&mut self, ui: &mut egui::Ui, settings: &Settings) {
        let controls = self.controls();
        ui.horizontal(|ui| {
            if ui.add_enabled(controls.start, egui::Button::new("Start")).clicked() {
                self.start(settings);
            }
            if ui.add_enabled(controls.stop, egui::Button::new("Stop")).clicked() {
                self.stop();
            }
            if ui
                .add_enabled(controls.new_session, egui::Button::new("New session"))
                .on_hover_text("Restart the agent with an empty conversation")
                .clicked()
            {
                self.new_session(settings);
            }
        });
    }

    fn status_line(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Status: {}", self.status));
            let usage = self.run.as_ref().map(|run| run.client.conversation.usage_text.as_str()).unwrap_or("");
            if !usage.is_empty() {
                ui.weak(format!("Usage: {usage}"));
            }
            if let Some(url) = self.mcp_url() {
                ui.weak(format!("MCP: {url}"));
            }
        });
    }

    fn error_view(&self, ui: &mut egui::Ui) {
        let Some(error) = &self.error else { return };
        ui.colored_label(egui::Color32::LIGHT_RED, format!("Error: {error}"));
        let stderr = self.run.as_ref().map(|run| run.client.stderr_text()).unwrap_or_default();
        let tail = stderr_tail(&stderr, STDERR_TAIL_LINES);
        if !tail.is_empty() {
            egui::CollapsingHeader::new("Agent stderr").default_open(true).show(ui, |ui| {
                ui.add(egui::Label::new(egui::RichText::new(tail).monospace()).wrap());
            });
        }
    }

    fn conversation_view(&self, ui: &mut egui::Ui) {
        let Some(run) = &self.run else { return };
        egui::ScrollArea::vertical().id_salt("agent_log").max_height(320.0).stick_to_bottom(true).show(ui, |ui| {
            let blocks = &run.client.conversation.blocks;
            for (index, block) in blocks.iter().enumerate() {
                let view = block_view(block, index + 1 == blocks.len());
                draw_block(ui, index, &view);
            }
        });
    }

    fn plan_view(&self, ui: &mut egui::Ui) {
        let Some(plan) = self.run.as_ref().and_then(|run| run.client.conversation.plan.as_ref()) else { return };
        let lines = plan_lines(plan);
        if lines.is_empty() {
            return;
        }
        ui.separator();
        ui.strong("Plan");
        let color = status_color(if plan.status.is_empty() { "in_progress" } else { &plan.status });
        for line in lines {
            ui.colored_label(color, line);
        }
    }

    fn permission_prompt(&mut self, ui: &mut egui::Ui) {
        let Some(request) = self.permission() else { return };
        let view = permission_view(&request);
        ui.separator();
        ui.label(&view.heading);
        if !view.answerable {
            ui.colored_label(egui::Color32::LIGHT_RED, "Cannot respond: missing request id");
        }
        let mut pressed = None;
        for (index, choice) in view.choices.iter().enumerate() {
            let button = egui::Button::new(&choice.shown);
            let enabled = choice.selectable && view.answerable;
            let mut response = ui.add_enabled(enabled, button);
            if choice.shown != choice.label {
                response = response.on_hover_text(&choice.label).on_disabled_hover_text(&choice.label);
            }
            if enabled && response.clicked() {
                pressed = Some(index);
            }
        }
        if let Some(index) = pressed {
            self.answer_permission(index);
        }
    }

    fn prompt_row(&mut self, ui: &mut egui::Ui, briefing: Option<&str>) {
        ui.separator();
        let caption = ui.label("User message:");
        let mut submit = false;
        let controls = self.controls();
        ui.horizontal(|ui| {
            let response = ui.text_edit_singleline(&mut self.prompt).labelled_by(caption.id);
            submit = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if ui.add_enabled(controls.send, egui::Button::new("Send")).clicked() {
                submit = true;
            }
            if ui.add_enabled(controls.cancel, egui::Button::new("Cancel")).clicked() {
                self.cancel();
            }
        });
        if submit {
            self.send(briefing);
        }
    }
}

fn draw_block(ui: &mut egui::Ui, index: usize, view: &BlockView) {
    let body = |ui: &mut egui::Ui| {
        for line in &view.body {
            let text = egui::RichText::new(line);
            let text = if view.kind == RoleKind::Error { text.color(egui::Color32::LIGHT_RED) } else { text };
            ui.add(egui::Label::new(text).wrap());
        }
    };
    if !view.collapsible {
        ui.strong(&view.header);
        body(ui);
        return;
    }
    let mut title = egui::RichText::new(if view.status.is_empty() {
        view.header.clone()
    } else {
        format!("{} ({})", view.header, view.status)
    });
    if view.kind == RoleKind::Tool {
        title = title.color(status_color(&view.status));
    }
    if view.kind == RoleKind::Error {
        title = title.color(egui::Color32::LIGHT_RED);
    }
    egui::CollapsingHeader::new(title).id_salt(("agent_block", index)).default_open(view.open).show(ui, body);
}

// ---------------------------------------------------------------------------------------------
// Tests

#[cfg(test)]
mod tests {
    use super::*;
    use soul2d_core::Session;
    use std::io::{pipe, BufRead, BufReader, Read, PipeWriter};
    use std::sync::mpsc::{channel, Receiver};
    use std::time::Instant;

    const WAIT: Duration = Duration::from_secs(10);

    // -------------------------------------------------------------------- pure functions

    #[test]
    fn mcp_urls_bracket_ipv6_hosts_only() {
        assert_eq!(mcp_url("127.0.0.1:8088".parse().unwrap()), "http://127.0.0.1:8088/mcp");
        assert_eq!(mcp_url("[::1]:4000".parse().unwrap()), "http://[::1]:4000/mcp");
        assert_eq!(mcp_url("[fe80::1]:1".parse().unwrap()), "http://[fe80::1]:1/mcp");
    }

    #[test]
    fn tokens_are_64_lowercase_hex_characters_and_differ() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        let first = random_token().unwrap();
        let second = random_token().unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')), "{first}");
        assert_ne!(first, second);
        assert_ne!(first, "0".repeat(64));
    }

    #[test]
    fn our_authorization_header_replaces_a_configured_one() {
        let configured = json!([{"name": "X", "value": "1"}, {"name": "authorization", "value": "Bearer old"}]);
        assert_eq!(
            authorized_headers(&configured, "tok"),
            json!([{"name": "X", "value": "1"}, {"name": "Authorization", "value": "Bearer tok"}])
        );
        assert_eq!(
            authorized_headers(&json!("not an array"), "t"),
            json!([{"name": "Authorization", "value": "Bearer t"}])
        );
    }

    fn ready() -> PanelState {
        PanelState { enabled: true, has_client: true, ready: true, prompt_present: true, ..PanelState::default() }
    }

    #[test]
    fn control_states_follow_the_client_state() {
        let off = controls(&PanelState::default());
        assert_eq!(off, Controls::default(), "a disabled panel offers nothing");

        let idle = controls(&PanelState { enabled: true, ..PanelState::default() });
        assert_eq!(idle, Controls { start: true, new_session: true, ..Controls::default() });

        let initializing = controls(&PanelState { enabled: true, has_client: true, prompt_present: true, ..PanelState::default() });
        assert_eq!(initializing, Controls { stop: true, new_session: true, ..Controls::default() });

        assert_eq!(controls(&ready()), Controls { stop: true, new_session: true, send: true, ..Controls::default() });
        let empty_prompt = PanelState { prompt_present: false, ..ready() };
        assert!(!controls(&empty_prompt).send);

        let running = controls(&PanelState { turn_active: true, ..ready() });
        assert_eq!(running, Controls { stop: true, new_session: true, cancel: true, ..Controls::default() });
        let cancelling = controls(&PanelState { turn_active: true, cancelling: true, ..ready() });
        assert!(!cancelling.cancel && !cancelling.send);
        let awaiting = controls(&PanelState { turn_active: true, awaiting_permission: true, ..ready() });
        assert!(awaiting.cancel && !awaiting.send);

        let closed = controls(&PanelState { closed: true, ready: false, ..ready() });
        assert!(closed.start && closed.stop && !closed.send, "a dead agent can be restarted or cleared");
    }

    fn block(kind: RoleKind, role: &str, lines: &[&str]) -> Block {
        Block { kind, role: role.into(), lines: lines.iter().map(|line| line.to_string()).collect(), ..Block::default() }
    }

    #[test]
    fn blank_edges_and_long_lines_are_trimmed() {
        let lines: Vec<String> = ["", "  ", "a", "", "b", " "].iter().map(|line| line.to_string()).collect();
        assert_eq!(trim_blank_edges(&lines), ["a", "", "b"]);
        assert!(trim_blank_edges(&["".to_string()]).is_empty());
        let long = "é".repeat(MAX_DRAW_CHARS + 5);
        let clipped = clip_line(&long);
        assert_eq!(clipped, format!("{} ... (display truncated)", "é".repeat(MAX_DRAW_CHARS)));
        assert_eq!(clip_line("short"), "short");
    }

    #[test]
    fn plain_roles_show_their_trimmed_lines_under_the_role() {
        let you = block_view(&block(RoleKind::You, "You", &["", "hello", "world", ""]), true);
        assert_eq!(
            (you.header.as_str(), you.body.as_slice(), you.collapsible),
            ("You", ["hello".to_string(), "world".to_string()].as_slice(), false)
        );
        let assistant = block_view(&block(RoleKind::AssistantFinal, "Assistant", &["done"]), false);
        assert_eq!((assistant.header.as_str(), assistant.collapsible), ("Assistant", false));
        let error = block_view(&block(RoleKind::Error, "Error", &["boom"]), true);
        assert_eq!((error.collapsible, error.open, error.body), (true, true, vec!["boom".to_string()]));
        let older = block_view(&block(RoleKind::Other, "Mode", &["code"]), false);
        assert_eq!((older.header.as_str(), older.open), ("Mode", false));
    }

    #[test]
    fn thinking_is_folded_under_its_first_line() {
        let view = block_view(
            &block(RoleKind::AssistantThinking, "Assistant (thinking)", &["", "Plan the edit", "", "step one", ""]),
            true,
        );
        assert_eq!(view.header, "Assistant (thinking): Plan the edit");
        assert_eq!(view.body, ["step one"]);
        assert!(view.collapsible && !view.open);
    }

    #[test]
    fn tool_blocks_show_title_status_and_the_focused_payload() {
        let tool = Block {
            kind: RoleKind::Tool,
            role: "Tool#t1".into(),
            title: "Read file\nextra".into(),
            lines: vec!["[t1] Read file (status: completed)".into()],
            status: "completed".into(),
            tool_id: "t1".into(),
            payload_merged: Some(json!({
                "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Read file",
                "rawInput": {"path": "a.txt"},
                "other": {"deep": {"content": "kept"}, "dropped": 1},
            })),
        };
        let view = block_view(&tool, true);
        assert_eq!(view.header, "tool: Read file ...");
        assert_eq!(view.status, "completed");
        assert_eq!(
            view.body,
            [
                "{",
                "  \"other\": {",
                "    \"deep\": {",
                "      \"content\": \"kept\"",
                "    }",
                "  },",
                "  \"rawInput\": {",
                "    \"path\": \"a.txt\"",
                "  }",
                "}"
            ]
        );
        // Without any focus key the whole payload is shown; without a payload the text lines are.
        assert_eq!(tool_detail_lines(&json!({"a": 1})), ["{", "  \"a\": 1", "}"]);
        let no_payload = Block { payload_merged: None, ..tool };
        assert_eq!(block_view(&no_payload, false).body, ["[t1] Read file (status: completed)"]);
    }

    #[test]
    fn plan_lines_are_numbered_and_status_colours_differ() {
        let plan = Plan { lines: vec!["[high] Inspect (pending)".into(), "[low] Save (completed)".into()], ..Plan::default() };
        assert_eq!(plan_lines(&plan), ["1. [high] Inspect (pending)", "2. [low] Save (completed)"]);
        let colours: Vec<_> = ["in_progress", "completed", "failed", "queued", "cancelled", ""]
            .iter()
            .map(|status| status_color(status))
            .collect();
        for (index, colour) in colours.iter().enumerate() {
            assert!(colours[index + 1..].iter().all(|other| other != colour), "{index}");
        }
    }

    fn request(id: Value, params: Value) -> PermissionRequest {
        PermissionRequest { id, reason: "Run rm".into(), params, generation: 1 }
    }

    #[test]
    fn permission_choices_come_from_the_options_plus_deny() {
        let view = permission_view(&request(
            json!(7),
            json!({"options": [
                {"optionId": "allow:once", "name": "Allow just this one time please"},
                {"id": "reject", "kind": "reject_once"},
                {"name": "No id"},
                "not an object",
            ]}),
        ));
        assert_eq!(view.heading, "Permission requested: Run rm");
        assert!(view.answerable);
        let summary: Vec<_> = view
            .choices
            .iter()
            .map(|choice| (choice.shown.as_str(), choice.option_id.as_deref(), choice.selectable))
            .collect();
        assert_eq!(
            summary,
            [
                ("Allow just this...", Some("allow:once"), true),
                ("reject_once", Some("reject"), true),
                ("No id", None, false),
                ("Option", None, false),
                ("Deny", None, true),
            ]
        );
        assert_eq!(view.choices[0].label, "Allow just this one time please");
    }

    #[test]
    fn a_request_without_options_offers_allow_and_deny_and_without_id_cannot_be_answered() {
        let mut no_options = request(json!("abc"), json!({"reason": "x"}));
        no_options.reason.clear();
        let view = permission_view(&no_options);
        assert_eq!(view.heading, "Permission requested: (no reason)");
        let choices: Vec<_> = view.choices.iter().map(|c| (c.label.as_str(), c.option_id.as_deref())).collect();
        assert_eq!(choices, [("Allow", Some("allow-once")), ("Deny", None)]);
        assert!(!permission_view(&request(Value::Null, json!({}))).answerable);
        assert_eq!(permission_view(&request(json!(1), json!({"options": []}))).choices.len(), 2);
    }

    #[test]
    fn stderr_tail_keeps_the_newest_non_empty_lines_and_errors_lose_the_dump() {
        assert_eq!(stderr_tail("a\n\nb\nc\nd\n", 2), "c\nd");
        assert_eq!(stderr_tail("", 3), "");
        assert_eq!(error_head("initialize error: nope | stderr: line1\nline2"), "initialize error: nope");
        assert_eq!(error_head("plain"), "plain");
        assert_eq!(ellipsize("exactly15chars!", 15), "exactly15chars!");
        assert_eq!(ellipsize("日本語のラベルです", 3), "日本語...");
    }

    // -------------------------------------------------------------------- panel over pipes

    struct Agent {
        to_client: PipeWriter,
        lines: Receiver<String>,
    }

    impl Agent {
        fn send(&mut self, message: Value) {
            writeln!(self.to_client, "{message}").unwrap();
            self.to_client.flush().unwrap();
        }

        fn recv(&self) -> Value {
            serde_json::from_str(&self.lines.recv_timeout(WAIT).expect("the panel wrote nothing")).unwrap()
        }
    }

    fn connect() -> (Client<PipeWriter>, Agent) {
        let (agent_stdin, client_writer) = pipe().unwrap();
        let (client_reader, agent_stdout) = pipe().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(agent_stdin).lines() {
                if line.is_err() || tx.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        (Client::new(client_reader, client_writer), Agent { to_client: agent_stdout, lines })
    }

    fn no_launch_panel() -> AgentPanel<PipeWriter> {
        let mut panel = AgentPanel::with_launcher(|_| Err("no launcher in this test".to_string()));
        panel.set_enabled(true);
        panel
    }

    fn pump_until<W:Write>(panel: &mut AgentPanel<W>, done: impl Fn(&AgentPanel<W>) -> bool) {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            panel.pump();
            if done(panel) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out; status {:?}, error {:?}, state {:?}", panel.status(), panel.error(), panel.state());
    }

    fn panel_over_pipes() -> (AgentPanel<PipeWriter>, Agent) {
        panel_over_pipes_with_http(false)
    }

    fn panel_over_pipes_with_http(http: bool) -> (AgentPanel<PipeWriter>, Agent) {
        let (client, mut agent) = connect();
        let mut panel = no_launch_panel();
        panel.attach(client, None, None);
        assert_eq!(panel.status(), "Initializing...");
        let init = agent.recv();
        assert_eq!(init["method"], "initialize");
        agent.send(json!({"jsonrpc": "2.0", "id": init["id"], "result": {
            "protocolVersion": 1, "agentCapabilities": {"mcpCapabilities": {"http": http}}
        }}));
        pump_until(&mut panel, |panel| panel.state().ready);
        assert_eq!(panel.status(), "Initialized");
        (panel, agent)
    }

    #[test]
    fn coding_agent_tick_keeps_repainting_without_drawing_and_stops_after_disconnect() {
        let (mut panel, agent) = panel_over_pipes();
        let ctx = egui::Context::default();
        let mut delay = Duration::MAX;
        for _ in 0..8 {
            let output = ctx.run(Default::default(), |ctx| panel.tick(ctx));
            delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            assert!(delay <= REPAINT_EVERY);
        }
        assert!(delay > Duration::ZERO && delay <= REPAINT_EVERY);
        drop(agent);
        pump_until(&mut panel, |panel| panel.state().closed);
        assert!(panel.state().has_client);
        for _ in 0..8 {
            let output = ctx.run(Default::default(), |ctx| panel.tick(ctx));
            delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        assert_eq!(delay, Duration::MAX);
        panel.stop();
    }

    #[test]
    fn remote_quit_disconnected_acp_retains_its_client_until_explicit_stop() {
        let (mut panel, agent) = panel_over_pipes();
        drop(agent);
        pump_until(&mut panel, |panel| panel.state().closed);
        assert!(panel.state().has_client, "stream EOF does not release owned client/process state");
        panel.stop();
        assert!(!panel.state().has_client);
    }

    #[test]
    fn split_entry_prepares_a_skill_prompt_without_sending_or_overwriting_text() {
        use crate::editor_test_support::{has, Harness};
        use base64::Engine;
        use egui::accesskit::Role;
        let (mut panel, mut agent) = panel_over_pipes_with_http(true);
        let mut settings = Settings::empty();
        let endpoint = McpEndpoint::bind().unwrap();
        let entry = mcp_entry(&settings, &endpoint).unwrap();
        let port = endpoint.url().rsplit(':').next().unwrap().trim_end_matches("/mcp").parse().unwrap();
        let token = endpoint.token.clone();
        panel.run.as_mut().unwrap().client.set_mcp_http(Some(entry));
        panel.run.as_mut().unwrap().endpoint = Some(endpoint);
        let dir = crate::editor_test_support::temp_dir("acp-split-entry");
        let path = dir.join("source.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([9, 8, 7, 255])).save(&path).unwrap();
        let mut session = Session::new();
        assert_eq!(session.handle_request(&json!({"op":"split.open", "path":path}))["succeeded"], true);
        let snapshot = session.snapshot();
        let mut harness = Harness::new();
        harness.screen = egui::vec2(900.0, 1800.0);
        let draft_before = panel.draft_snapshot();
        let held = draft_before.target(draft_before.identity().unwrap(), "stale replacement".into(), None).unwrap();
        let output = harness.click(Role::Button, "Split this image", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { panel.show(ui, &mut settings, &snapshot, None); });
        });
        assert!(has(&output, Role::Button, "Split this image"));
        assert!(matches!(panel.draft_status(&held, true), Err(DraftRefusal::StaleDraft)));
        assert!(panel.prompt.contains("resource://soul2d/part-split/source"));
        assert!(panel.prompt.contains("resource://soul2d/part-split/plan"));
        assert!(panel.prompt.contains("do not call split_apply"));
        assert!(panel.prompt.contains("HairBack") && panel.prompt.contains("Eyewhite.L"));
        assert!(!panel.prompt.contains("data:image/") && !panel.prompt.contains("\"blob\":"));
        assert!(!panel.state().turn_active);
        assert!(agent.lines.try_recv().is_err(), "preparing sends no ACP request");
        let prepared = panel.prompt.to_string();
        panel.prompt.replace("Keep my existing text".to_owned());
        harness.click(Role::Button, "Split this image", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { panel.show(ui, &mut settings, &snapshot, None); });
        });
        assert_eq!(panel.prompt_text_for_test(), "Keep my existing text");
        panel.prompt.replace(prepared.clone());
        panel.send(None);
        let new_session = agent.recv();
        assert_eq!(new_session["method"], "session/new");
        assert_eq!(new_session["params"]["mcpServers"][0]["type"], "http");
        assert_eq!(new_session["params"]["mcpServers"][0]["url"], panel.mcp_url().unwrap());
        assert_eq!(new_session["params"]["mcpServers"][0]["headers"][0]["name"], "Authorization");
        assert!(new_session["params"]["mcpServers"][0]["headers"][0]["value"]
            .as_str().unwrap().starts_with("Bearer "));
        agent.send(json!({"jsonrpc":"2.0", "id":new_session["id"], "result":{"sessionId":"split"}}));
        pump_until(&mut panel, |panel| panel.status() == "Session ready");
        let sent = agent.recv();
        assert_eq!(sent["method"], "session/prompt");
        assert_eq!(sent["params"]["prompt"][0]["text"], prepared);
        for suffix in ["source", "plan"] {
            let call = json!({"jsonrpc":"2.0", "id":2, "method":"resources/read",
                "params":{"uri":format!("resource://soul2d/part-split/{suffix}")}}).to_string();
            let auth = token.clone();
            let reply = serve_while(&mut panel, &mut session, move || http_post(port, Some(&auth), &call));
            assert!(reply.starts_with("HTTP/1.1 200 OK"));
            let response: Value = serde_json::from_str(reply.split_once("\r\n\r\n").unwrap().1).unwrap();
            let content = &response["result"]["contents"][0];
            if suffix == "source" {
                assert_eq!(content["mimeType"], "image/png");
                let bytes = base64::engine::general_purpose::STANDARD.decode(content["blob"].as_str().unwrap()).unwrap();
                let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
                assert_eq!(image.dimensions(), (8, 8));
                assert_eq!(image.into_raw(), [9, 8, 7, 255].repeat(64));
            } else {
                let plan: Value = serde_json::from_str(content["text"].as_str().unwrap()).unwrap();
                assert_eq!(plan["unclaimedPixels"], 64);
                assert_eq!(plan["draftRevision"], 1);
            }
            assert_eq!(session.snapshot(), snapshot);
        }
    }

    #[test]
    fn split_entry_needs_an_open_inx_source_and_an_http_capable_agent() {
        use crate::editor_test_support::{has, Harness};
        use egui::accesskit::Role;
        let (mut panel, agent) = panel_over_pipes();
        let mut settings = Settings::empty();
        let mut harness = Harness::new();
        harness.click(Role::Button, "Split this image", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.show(ui, &mut settings, &json!({"documentFormat":"inx", "partSplit":{"open":true}}), None);
            });
        });
        assert!(panel.prompt.is_empty());
        assert!(agent.lines.try_recv().is_err());
        for snapshot in [json!({"documentFormat":"inx", "partSplit":{"open":false}}),
                         json!({"documentFormat":"live2d.cmo3", "partSplit":{"open":true}})] {
            let output = harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| { panel.show(ui, &mut settings, &snapshot, None); });
            });
            assert!(!has(&output, Role::Button, "Split this image"));
        }
    }

    #[test]
    fn the_first_prompt_of_a_run_carries_the_briefing_once() {
        let (mut panel, mut agent) = panel_over_pipes();

        panel.set_prompt_for_test("fix the nose".to_string());
        panel.send(Some("Soul2D briefing: read resource://soul2d/editor/state"));
        let new_session = agent.recv();
        assert_eq!(new_session["method"], "session/new");
        agent.send(json!({"jsonrpc": "2.0", "id": new_session["id"], "result": {"sessionId": "s1"}}));
        pump_until(&mut panel, |panel| panel.status() == "Session ready");
        let prompt = agent.recv();
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(prompt["params"]["prompt"], json!([
            {"type": "text", "text": "fix the nose"},
            {"type": "text", "text": "Soul2D briefing: read resource://soul2d/editor/state"}]));
        let roles: Vec<String> = panel.run.as_ref().unwrap().client.conversation.blocks.iter().map(|block| block.role.clone()).collect();
        assert_eq!(roles, ["You", "Soul2D"], "the user sees what was sent on their behalf");
        agent.send(json!({"jsonrpc": "2.0", "id": prompt["id"], "result": {"stopReason": "end_turn"}}));
        pump_until(&mut panel, |panel| !panel.state().turn_active);
        panel.set_prompt_for_test("second".to_string());
        panel.send(Some("Soul2D briefing: read resource://soul2d/editor/state"));
        assert_eq!(agent.recv()["params"]["prompt"], json!([{"type": "text", "text": "second"}]), "once per run");
        // A new run (restart) is briefed again; a run without a briefing sends one block.
        let (client, mut agent) = connect();
        panel.attach(client, None, None);
        let init = agent.recv();
        agent.send(json!({"jsonrpc": "2.0", "id": init["id"], "result": {
            "protocolVersion": 1, "agentCapabilities": {"mcpCapabilities": {"http": false}}}}));
        pump_until(&mut panel, |panel| panel.state().ready);
        panel.set_prompt_for_test("third".to_string());
        panel.send(Some("Soul2D briefing: read resource://soul2d/editor/state"));
        let new_session = agent.recv();
        agent.send(json!({"jsonrpc": "2.0", "id": new_session["id"], "result": {"sessionId": "s2"}}));
        pump_until(&mut panel, |panel| panel.status() == "Session ready");
        assert_eq!(agent.recv()["params"]["prompt"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_turn_with_a_permission_request_and_a_cancel() {
        let (mut panel, mut agent) = panel_over_pipes();
        assert!(!panel.controls().send, "an empty prompt box cannot be sent");

        panel.set_prompt_for_test("fix the nose".to_string());
        assert!(panel.controls().send);
        panel.send(None);
        assert_eq!(panel.prompt_text_for_test(), "", "a sent prompt leaves the box");
        assert_eq!(panel.status(), "Waiting for the agent");
        let new_session = agent.recv();
        assert_eq!(new_session["method"], "session/new");
        agent.send(json!({"jsonrpc": "2.0", "id": new_session["id"], "result": {"sessionId": "s1"}}));
        pump_until(&mut panel, |panel| panel.status() == "Session ready");
        let prompt = agent.recv();
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(prompt["params"]["prompt"][0]["text"], "fix the nose");

        // While the turn runs, nothing can be sent but it can be cancelled.
        panel.set_prompt_for_test("second".to_string());
        assert_eq!(panel.controls(), Controls { stop: true, new_session: true, cancel: true, ..Controls::default() });

        agent.send(json!({"jsonrpc": "2.0", "method": "session/update", "params": {"update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Looking"}}}}));
        agent.send(json!({"jsonrpc": "2.0", "id": 41, "method": "session/request_permission", "params": {
            "reason": "Edit mesh",
            "toolCall": {"toolCallId": "t1", "title": "Edit mesh"},
            "options": [{"optionId": "allow:once", "name": "Allow once"}, {"optionId": "reject:once", "name": "Reject"}]}}));
        pump_until(&mut panel, |panel| panel.permission().is_some());

        let blocks = &panel.run.as_ref().unwrap().client.conversation.blocks;
        let roles: Vec<_> = blocks.iter().map(|block| block.role.as_str()).collect();
        assert_eq!(roles, ["You", "Assistant", "Tool#t1"]);
        let shown = permission_view(&panel.permission().unwrap());
        assert_eq!(shown.choices.len(), 3, "two options and Deny");
        assert!(!panel.controls().send, "a pending permission blocks sending");

        panel.answer_permission(0);
        assert_eq!(panel.status(), "Permission answered");
        let answer = agent.recv();
        assert_eq!(answer["id"], 41);
        assert_eq!(answer["result"]["outcome"], json!({"outcome": "selected", "optionId": "allow:once"}));
        assert!(panel.permission().is_none());

        // A second request is denied from the Deny button (last choice).
        agent.send(json!({"jsonrpc": "2.0", "id": "p2", "method": "session/request_permission", "params": {}}));
        pump_until(&mut panel, |panel| panel.permission().is_some());
        let deny = permission_view(&panel.permission().unwrap()).choices.len() - 1;
        panel.answer_permission(deny);
        let denied = agent.recv();
        assert_eq!((denied["id"].clone(), denied["result"]["outcome"].clone()), (json!("p2"), json!({"outcome": "cancelled"})));

        panel.cancel();
        assert_eq!(panel.status(), "Cancelling");
        let cancel = agent.recv();
        assert_eq!((cancel["method"].clone(), cancel["params"]["sessionId"].clone()), (json!("session/cancel"), json!("s1")));
        assert!(!panel.controls().cancel, "cancelling once is enough");
        agent.send(json!({"jsonrpc": "2.0", "id": prompt["id"], "result": {"stopReason": "cancelled"}}));
        pump_until(&mut panel, |panel| !panel.state().turn_active);
        assert_eq!(panel.status(), "Done (cancelled)");
        assert!(panel.controls().send, "the second prompt can go out after the turn");
        panel.stop();
        assert_eq!((panel.status(), panel.state().has_client), ("Stopped", false));
    }

    #[test]
    fn an_agent_that_hangs_up_is_reported_and_can_be_restarted() {
        let (mut panel, agent) = panel_over_pipes();
        drop(agent);
        pump_until(&mut panel, |panel| panel.state().closed);
        assert_eq!(panel.status(), "Agent stream closed");
        let controls = panel.controls();
        assert!(controls.start && controls.stop && !controls.send);
        assert!(panel.run.as_ref().unwrap().endpoint.is_none());
    }

    #[test]
    fn a_failed_initialize_shows_the_error_without_the_stderr_dump() {
        let (client, mut agent) = connect();
        let mut panel = no_launch_panel();
        panel.attach(client, None, None);
        let init = agent.recv();
        agent.send(json!({"jsonrpc": "2.0", "id": init["id"], "error": {"code": -1, "message": "no thanks"}}));
        pump_until(&mut panel, |panel| panel.error().is_some());
        assert_eq!(panel.status(), "Initialize failed");
        assert_eq!(panel.error(), Some("initialize error: no thanks (code -1)"));
        assert!(!panel.controls().send);
    }

    #[test]
    fn coding_agent_start_config_snapshot_keeps_raw_presence_types_and_ignores_unrelated_settings() {
        let panel = no_launch_panel();
        let settings = Settings::empty();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::Start, &settings, None).unwrap();
        for key in LAUNCH_CONFIG_KEYS {
            let changed = Settings::parse(serde_json::to_vec(&json!({key:Value::Null})).unwrap().as_slice()).unwrap();
            assert_eq!(panel.launch_status(&target, &changed, true), Err(AgentLaunchRefusal::ConfigurationChanged));
        }
        let mut unrelated = settings.clone();
        unrelated.set("ViewportZoomSpeed", 9.0).unwrap();
        assert_eq!(panel.launch_status(&target, &unrelated, true), Ok(()));
        let mut malformed = Settings::empty();
        malformed.set("MCP.Headers", "owned malformed first".to_owned()).unwrap();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::Start, &malformed, None).unwrap();
        malformed.set("MCP.Headers", "owned malformed second".to_owned()).unwrap();
        assert_eq!(panel.launch_status(&target, &malformed, true), Err(AgentLaunchRefusal::ConfigurationChanged));
    }

    #[test]
    fn coding_agent_start_snapshot_stales_on_opt_in_and_ownerless_lifecycle_cycles() {
        let mut panel = no_launch_panel();
        let settings = Settings::empty();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::Start, &settings, None).unwrap();
        panel.set_enabled(false);
        assert_eq!(panel.launch_status(&target, &settings, true), Err(AgentLaunchRefusal::Disabled));
        panel.set_enabled(true);
        assert_eq!(panel.launch_status(&target, &settings, true), Err(AgentLaunchRefusal::StaleTarget));
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::Start, &settings, None).unwrap();
        let (client, _agent) = connect();
        panel.attach(client, None, None);
        panel.stop();
        assert!(panel.owner().is_none());
        assert_eq!(panel.launch_status(&target, &settings, true), Err(AgentLaunchRefusal::StaleTarget));
    }

    #[test]
    fn coding_agent_start_distinguishes_initialize_write_from_handshake_and_write_failure() {
        let mut settings = Settings::empty();
        settings.set("ACP.Command", "owned-unused-launch-spec".to_owned()).unwrap();
        let mut panel = AgentPanel::with_launcher(|_| {
            let (mut reader, writer) = pipe().unwrap();
            std::thread::spawn(move || { let _ = reader.read_to_end(&mut Vec::new()); });
            Ok(Client::new(std::io::empty(), writer))
        });
        panel.set_enabled(true);
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::Start, &settings, None).unwrap();
        let result = panel.launch_if_current(&target, &settings).unwrap();
        assert_eq!(result.phase, AgentRestartPhase::InitializationRequested);
        assert!(result.stop.is_none());
        assert!(panel.state().has_client && !panel.state().ready);
        panel.stop();
        let mut panel = AgentPanel::with_launcher(|_| {
            let (reader, writer) = pipe().unwrap();
            drop(reader);
            Ok(Client::new(std::io::empty(), writer))
        });
        panel.set_enabled(true);
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::Start, &settings, None).unwrap();
        let result = panel.launch_if_current(&target, &settings).unwrap();
        assert_eq!(result.phase, AgentRestartPhase::InitializeWriteFailedRetained);
        assert!(panel.state().has_client && !panel.state().ready);
        assert!(panel.error().is_some());
    }

    #[test]
    fn coding_agent_start_reports_stop_before_invalid_configuration_and_preserves_unsent_identity() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        panel.run.as_mut().unwrap().closed = true;
        panel.set_prompt_for_test("  unsent 日本語  ".into());

        let draft = panel.draft_snapshot();
        let opt_in = panel.opt_in_epoch;
        let before = panel.next_run;
        let settings = Settings::empty();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::Start, &settings, None).unwrap();
        let result = panel.launch_if_current(&target, &settings).unwrap();
        assert_eq!(result.phase, AgentRestartPhase::StartFailed);
        assert!(matches!(result.stop, Some(StopResult::Stopped { .. })));
        assert!(panel.run.is_none());
        assert_eq!(panel.next_run, before);
        assert_eq!(panel.draft_snapshot(), draft);
        assert_eq!(panel.prompt_text_for_test(), "  unsent 日本語  ");

        assert_eq!(panel.opt_in_epoch, opt_in);
        assert!(panel.is_enabled());
        assert_eq!(panel.status(), "Start failed");
    }


    #[test]
    fn coding_agent_start_refuses_a_live_owner_and_releases_only_the_same_closed_owner() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let settings = Settings::empty();
        let before = panel.set_snapshot().unwrap();
        let target = before.launch_target(AgentLaunchAction::Start, &settings, None).unwrap();
        assert_eq!(target.action(), AgentLaunchAction::Start);
        assert!(target.review().is_none());
        assert_eq!(panel.launch_status(&target, &settings, true), Err(AgentLaunchRefusal::StartUnavailable));
        assert!(matches!(panel.launch_if_current(&target, &settings), Err(AgentLaunchRefusal::StartUnavailable)));
        assert_eq!(panel.set_snapshot().unwrap(), before);
        let restart = before.launch_target(AgentLaunchAction::NewSession, &settings, None).unwrap();
        assert!(target != restart);
        assert_eq!(panel.launch_status(&restart, &settings, true), Ok(()));
        panel.run.as_mut().unwrap().closed = true;
        assert!(panel.controls().start);
        assert_eq!(panel.launch_status(&target, &settings, true), Ok(()));
        let result = panel.launch_if_current(&target, &settings).unwrap();
        assert_eq!(result.phase, AgentRestartPhase::StartFailed);
        assert!(matches!(result.stop, Some(StopResult::Stopped { .. })));
        assert!(panel.owner().is_none());
    }

    #[test]
    fn coding_agent_start_never_reinterprets_an_owned_acp_invocation_as_external() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let settings = Settings::empty();
        for closed in [false, true] {
            panel.run.as_mut().unwrap().closed = closed;
            let before = panel.set_snapshot().unwrap();
            let approval = &panel.run.as_ref().unwrap().host_approval;
            let error = before.launch_target(AgentLaunchAction::Start, &settings, Some(approval)).err().unwrap();
            assert!(error.contains("ACP Start"), "{error}");
            assert!(panel.run.as_ref().unwrap().host_approval.request.is_none());
            assert_eq!(panel.set_snapshot().unwrap(), before);
        }
    }

    #[test]
    fn coding_agent_start_binds_current_state_not_ownerless_failed_attempt_history() {
        let mut panel = no_launch_panel();
        let settings = Settings::empty();
        panel.set_prompt_for_test("Owned unsent Start message".into());
        let draft = panel.draft_snapshot();
        let before = panel.set_snapshot().unwrap();
        let target = before.launch_target(AgentLaunchAction::Start, &settings, None).unwrap();
        assert_eq!(panel.start(&settings).phase, AgentRestartPhase::StartFailed);
        assert_eq!(panel.set_snapshot().unwrap(), before);
        assert_eq!(panel.launch_status(&target, &settings, true), Ok(()));
        let result = panel.launch_if_current(&target, &settings).unwrap();
        assert_eq!(result.phase, AgentRestartPhase::StartFailed);
        assert!(result.stop.is_none() && panel.owner().is_none());
        assert_eq!(panel.draft_snapshot(), draft);
        assert_eq!(panel.prompt_text_for_test(), "Owned unsent Start message");
    }

    #[test]
    fn coding_agent_new_session_config_snapshot_keeps_raw_presence_types_and_ignores_unrelated_settings() {
        let panel = no_launch_panel();
        let settings = Settings::empty();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::NewSession, &settings, None).unwrap();
        for key in LAUNCH_CONFIG_KEYS {
            let changed = Settings::parse(serde_json::to_vec(&json!({key:Value::Null})).unwrap().as_slice()).unwrap();
            assert_eq!(panel.launch_status(&target, &changed, true), Err(AgentLaunchRefusal::ConfigurationChanged));
        }
        let mut unrelated = settings.clone();
        unrelated.set("ViewportZoomSpeed", 9.0).unwrap();
        assert_eq!(panel.launch_status(&target, &unrelated, true), Ok(()));
        let mut malformed = Settings::empty();
        malformed.set("MCP.Headers", "owned malformed first".to_owned()).unwrap();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::NewSession, &malformed, None).unwrap();
        malformed.set("MCP.Headers", "owned malformed second".to_owned()).unwrap();
        assert_eq!(panel.launch_status(&target, &malformed, true), Err(AgentLaunchRefusal::ConfigurationChanged));
    }

    #[test]
    fn coding_agent_new_session_snapshot_stales_on_opt_in_and_ownerless_lifecycle_cycles() {
        let mut panel = no_launch_panel();
        let settings = Settings::empty();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::NewSession, &settings, None).unwrap();
        panel.set_enabled(false);
        assert_eq!(panel.launch_status(&target, &settings, true), Err(AgentLaunchRefusal::Disabled));
        panel.set_enabled(true);
        assert_eq!(panel.launch_status(&target, &settings, true), Err(AgentLaunchRefusal::StaleTarget));
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::NewSession, &settings, None).unwrap();
        let (client, _agent) = connect();
        panel.attach(client, None, None);
        panel.stop();
        assert!(panel.owner().is_none());
        assert_eq!(panel.launch_status(&target, &settings, true), Err(AgentLaunchRefusal::StaleTarget));
    }

    #[test]
    fn coding_agent_new_session_identity_exhaustion_never_releases_an_existing_owner() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let settings = Settings::empty();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::NewSession, &settings, None).unwrap();
        let owner = panel.owner();
        panel.next_run = u64::MAX;
        assert!(panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::NewSession, &settings, None).is_err());
        assert!(matches!(panel.launch_if_current(&target, &settings), Err(AgentLaunchRefusal::IdentityUnavailable)));
        assert_eq!(panel.owner(), owner);
        assert!(!panel.state().closed);
        assert!(panel.mcp_url().is_some());
    }

    #[test]
    fn coding_agent_new_session_review_has_no_launch_values_and_tracks_original_consent() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let mut settings = Settings::empty();
        settings.set("ACP.Command", "owned-private-command".to_owned()).unwrap();
        settings.set("MCP.Headers", "owned-private-headers".to_owned()).unwrap();
        let before = panel.set_snapshot().unwrap();
        let run = panel.run.as_mut().unwrap();
        let invocation = AcpInvocation { run:run.id, prompt:run.client.active_prompt().unwrap(), call:17,
            permissions:run.client.permission_epoch() };
        run.host_approval.set_active(true);
        run.host_approval.invocation = Some(invocation.clone());
        let target = before.launch_target(AgentLaunchAction::NewSession, &settings, Some(&run.host_approval)).unwrap();
        assert_eq!(target.invocation(), Some(&invocation));
        let review = target.review().unwrap();
        let approval_target = ApprovalTarget::CodingAgentNewSession(review.clone());
        let debug = format!("{approval_target:?}");
        assert!(!debug.contains("owned-private"));
        let call = json!({"op":"editor.coding_agent.new_session"});
        assert!(run.host_approval.guard(&call, Ok(approval_target), None).unwrap_err().starts_with("Waiting for host approval"));
        assert_eq!(panel.launch_status(&target, &settings, false), Ok(()));
        panel.run.as_mut().unwrap().host_approval.request.as_mut().unwrap().decision = ApprovalDecision::Denied;
        panel.invalidate_new_session_review(&review);
        assert_eq!(panel.launch_status(&target, &settings, false), Err(AgentLaunchRefusal::ConsentInvalid));
        assert!(matches!(panel.run.as_ref().unwrap().host_approval.request.as_ref().unwrap().decision, ApprovalDecision::Denied));
        panel.close_new_session_review(&review);
        assert!(panel.run.as_ref().unwrap().host_approval.request.is_none());
    }

    #[test]
    fn coding_agent_new_session_distinguishes_initialize_write_from_handshake_and_write_failure() {
        let mut settings = Settings::empty();
        settings.set("ACP.Command", "owned-unused-launch-spec".to_owned()).unwrap();
        let mut panel = AgentPanel::with_launcher(|_| {
            let (mut reader, writer) = pipe().unwrap();
            std::thread::spawn(move || { let _ = reader.read_to_end(&mut Vec::new()); });
            Ok(Client::new(std::io::empty(), writer))
        });
        panel.set_enabled(true);
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::NewSession, &settings, None).unwrap();
        let result = panel.launch_if_current(&target, &settings).unwrap();
        assert_eq!(result.phase, AgentRestartPhase::InitializationRequested);
        assert!(result.stop.is_none());
        assert!(panel.state().has_client && !panel.state().ready);
        panel.stop();
        let mut panel = AgentPanel::with_launcher(|_| {
            let (reader, writer) = pipe().unwrap();
            drop(reader);
            Ok(Client::new(std::io::empty(), writer))
        });
        panel.set_enabled(true);
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::NewSession, &settings, None).unwrap();
        let result = panel.launch_if_current(&target, &settings).unwrap();
        assert_eq!(result.phase, AgentRestartPhase::InitializeWriteFailedRetained);
        assert!(panel.state().has_client && !panel.state().ready);
        assert!(panel.error().is_some());
    }

    #[test]
    fn coding_agent_start_identity_exhaustion_keeps_the_closed_retained_owner() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        panel.run.as_mut().unwrap().closed = true;
        let settings = Settings::empty();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::Start, &settings, None).unwrap();
        let owner = panel.owner();
        panel.next_run = u64::MAX;
        assert!(panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::Start, &settings, None).is_err());
        assert!(matches!(panel.launch_if_current(&target, &settings), Err(AgentLaunchRefusal::IdentityUnavailable)));
        assert_eq!(panel.owner(), owner);
        assert!(panel.state().has_client && panel.state().closed && panel.mcp_url().is_some());
    }

    #[test]
    fn coding_agent_new_session_reports_stop_before_invalid_configuration_and_preserves_unsent_identity() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        panel.set_prompt_for_test("  unsent 日本語  ".into());

        let draft = panel.draft_snapshot();
        let opt_in = panel.opt_in_epoch;
        let before = panel.next_run;
        let settings = Settings::empty();
        let target = panel.set_snapshot().unwrap().launch_target(AgentLaunchAction::NewSession, &settings, None).unwrap();
        let result = panel.launch_if_current(&target, &settings).unwrap();
        assert_eq!(result.phase, AgentRestartPhase::StartFailed);
        assert!(matches!(result.stop, Some(StopResult::Stopped { .. })));
        assert!(panel.run.is_none());
        assert_eq!(panel.next_run, before);
        assert_eq!(panel.draft_snapshot(), draft);
        assert_eq!(panel.prompt_text_for_test(), "  unsent 日本語  ");

        assert_eq!(panel.opt_in_epoch, opt_in);
        assert!(panel.is_enabled());
        assert_eq!(panel.status(), "Start failed");
    }

    #[test]
    fn coding_agent_new_session_shutdown_failure_retains_owner_and_never_resolves_or_launches() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let owner = panel.owner();
        let before = panel.next_run;
        let result = panel.start_with(&Settings::empty(), |_| Err("owned shutdown unconfirmed".into()));
        assert_eq!(result.phase, AgentRestartPhase::ShutdownFailedRetained);
        assert!(matches!(result.stop, Some(StopResult::FailedRetained { .. })));
        assert_eq!(panel.owner(), owner);
        assert_eq!(panel.next_run, before);
        assert!(panel.state().closed);
        assert!(panel.mcp_url().is_none());
        assert_eq!(panel.status(), "Stop failed; client ownership retained");
        assert_eq!(panel.error(), Some("owned shutdown unconfirmed"));
    }

    #[test]
    fn coding_agent_new_session_reports_disabled_without_launch_and_enabled_ownerless_start_failure() {
        let mut panel = no_launch_panel();
        panel.set_enabled(false);
        let result = panel.new_session(&Settings::empty());
        assert_eq!(result.phase, AgentRestartPhase::Disabled);
        assert!(result.stop.is_none() && panel.run.is_none());
        panel.set_enabled(true);
        let result = panel.new_session(&Settings::empty());
        assert_eq!(result.phase, AgentRestartPhase::StartFailed);
        assert!(result.stop.is_none() && panel.run.is_none());
    }

    #[test]
    fn nothing_is_spawned_or_bound_until_the_user_enables_and_starts() {
        let mut panel = AgentPanel::new();
        let mut settings = Settings::empty();
        settings.set("ACP.Command", "definitely-not-a-program-xyz".to_string()).unwrap();
        assert!(!panel.is_enabled());
        panel.start(&settings);
        assert!(panel.run.is_none() && panel.error().is_none(), "start is a no-op while disabled");

        panel.set_enabled(true);
        assert!(panel.run.is_none(), "enabling alone starts nothing");
        panel.start(&settings);
        assert_eq!(panel.status(), "Start failed");
        assert!(panel.error().is_some_and(|error| error.starts_with("spawn failed")), "{:?}", panel.error());
        assert!(panel.run.is_none(), "a failed launch leaves nothing bound");
    }

    #[cfg(unix)]
    #[test]
    fn start_binds_a_loopback_endpoint_and_stop_releases_it() {
        let mut panel = AgentPanel::new();
        let mut settings = Settings::empty();
        settings.set("ACP.Command", "cat".to_string()).unwrap();
        panel.set_enabled(true);
        panel.start(&settings);
        assert_eq!(panel.status(), "Initializing...", "{:?}", panel.error());
        let url = panel.mcp_url().expect("endpoint url").to_string();
        let port: u16 = url.strip_prefix("http://127.0.0.1:").and_then(|rest| rest.strip_suffix("/mcp")).unwrap().parse().unwrap();
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
        assert!(panel.controls().stop && !panel.controls().start);
        panel.set_enabled(false);
        assert_eq!((panel.status(), panel.state().has_client), ("Idle", false));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "the port is closed after disabling");
    }

    // -------------------------------------------------------------------- MCP over the non-blocking listener

    #[test]
    fn coding_agent_draft_external_edit_preserves_live_reader_permission_and_emits_no_frames() {
        let (mut panel, mut agent, _) = active_panel_endpoint();
        let old = panel.draft_snapshot();
        let text = "  private 日本語 👁️\t\r\n";
        let target = old.target(old.identity().unwrap(), text.into(), None).unwrap();
        let owner = panel.owner();
        assert!(matches!(panel.replace_draft_if_current(target), Ok(DraftEditResult::Applied)));
        assert_eq!(panel.prompt_text_for_test(), text);
        assert_eq!(panel.owner(), owner);
        assert!(panel.state().turn_active);
        assert!(agent.lines.recv_timeout(Duration::from_millis(40)).is_err(), "draft editing must emit no ACP frame");
        agent.send(json!({"jsonrpc":"2.0", "id":"draft-permission", "method":"session/request_permission",
            "params":{"sessionId":"panel-test", "toolCall":{"title":"owned permission"}}}));
        pump_until(&mut panel, |panel| panel.permission().is_some());
        let permission = panel.permission().unwrap();
        let snapshot = panel.draft_snapshot();
        let target = snapshot.target(snapshot.identity().unwrap(), String::new(), None).unwrap();
        assert!(matches!(panel.replace_draft_if_current(target), Ok(DraftEditResult::Applied)));
        assert_eq!(panel.permission().unwrap().generation, permission.generation);
        assert!(panel.state().turn_active && panel.prompt_text_for_test().is_empty());
        assert!(agent.lines.recv_timeout(Duration::from_millis(40)).is_err());
        panel.stop();
    }

    #[test]
    fn coding_agent_draft_native_same_frame_aba_stales_held_edit() {
        use crate::editor_test_support::Harness;
        use egui::accesskit::Role;
        let mut panel = no_launch_panel(); panel.set_enabled(true);
        panel.set_prompt_for_test("A".into());
        let before = panel.draft_snapshot();
        let target = before.target(before.identity().unwrap(), "old remote replacement".into(), None).unwrap();
        let mut harness = Harness::new();
        let mut draw = |ctx:&egui::Context| { egui::CentralPanel::default().show(ctx, |ui| panel.prompt_row(ui, None)); };
        harness.click(Role::TextInput, "User message:", &mut draw);
        harness.frame(vec![egui::Event::Text("x".into()), egui::Event::Key { key:egui::Key::Backspace,
            physical_key:None, pressed:true, repeat:false, modifiers:egui::Modifiers::NONE }], &mut draw);
        assert_eq!(panel.prompt_text_for_test(), "A");
        assert!(matches!(panel.replace_draft_if_current(target), Err(DraftRefusal::StaleDraft)));
        harness.frame(vec![egui::Event::Text("z".into())], |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| panel.prompt_row(ui, None));
        });
        let typed = panel.draft_snapshot();
        harness.next_input = Some(Box::new(|input| input.modifiers = egui::Modifiers::COMMAND));
        harness.frame(vec![egui::Event::Key { key:egui::Key::Z, physical_key:None,
            pressed:true, repeat:false, modifiers:egui::Modifiers::COMMAND }], |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| panel.prompt_row(ui, None));
        });
        assert_eq!(panel.prompt_text_for_test(), "A");
        assert_ne!(panel.draft_snapshot().identity(), typed.identity());
    }

    #[test]
    fn coding_agent_draft_external_identity_survives_stop_but_not_optin_or_other_instance() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let before = panel.draft_snapshot();
        let target = before.target(before.identity().unwrap(), "surviving draft".into(), None).unwrap();
        panel.stop();
        assert!(matches!(panel.replace_draft_if_current(target), Ok(DraftEditResult::Applied)));
        let old = panel.draft_snapshot();
        panel.set_enabled(false); panel.set_enabled(true);
        assert!(panel.draft_snapshot().target(old.identity().unwrap(), "stale".into(), None).is_err());
        let mut other = no_launch_panel(); other.set_enabled(true);
        assert!(other.draft_snapshot().target(old.identity().unwrap(), "wrong editor".into(), None).is_err());
        panel.prompt.version_for_test(Some("max-case".into()), u64::MAX - 1);
        let last = panel.draft_snapshot();
        assert!(matches!(panel.replace_draft_if_current(last.target(last.identity().unwrap(), "final".into(), None).unwrap()), Ok(DraftEditResult::Applied)));
        assert!(!panel.draft_snapshot().editable());
        panel.set_prompt_for_test("native remains editable".into());
        assert_eq!(panel.prompt_text_for_test(), "native remains editable");
    }

    #[test]
    fn coding_agent_send_failed_native_attempt_stales_target_even_after_writer_recovers() {
        use std::sync::{Arc, Mutex};
        #[derive(Default)]
        struct Wire { bytes:Vec<u8>, remaining:Option<usize>, flush_error:bool }
        struct SwitchWriter(Arc<Mutex<Wire>>);
        impl Write for SwitchWriter {
            fn write(&mut self, bytes:&[u8]) -> std::io::Result<usize> {
                let mut wire = self.0.lock().unwrap();
                let count = wire.remaining.map_or(bytes.len(), |left| left.min(bytes.len()));
                if count == 0 { return Err(std::io::ErrorKind::BrokenPipe.into()); }
                wire.bytes.extend_from_slice(&bytes[..count]);
                if let Some(left) = &mut wire.remaining { *left -= count; }
                Ok(count)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                if self.0.lock().unwrap().flush_error { Err(std::io::ErrorKind::BrokenPipe.into()) } else { Ok(()) }
            }
        }
        for session in [false, true] {
            for flush_error in [false, true] {
                let wire = Arc::new(Mutex::new(Wire::default()));
                let (reader, mut peer) = std::io::pipe().unwrap();
                let mut panel = AgentPanel::with_launcher(|_| Err("never launches".into()));
                panel.set_enabled(true);
                panel.attach(Client::new(reader, SwitchWriter(wire.clone())), None, None);
                writeln!(peer,"{}",json!({"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1,"agentCapabilities":{}}})).unwrap();
                pump_until(&mut panel, |panel| panel.state().ready);
                if session {
                    panel.set_prompt_for_test("warm session".into()); panel.send(None);
                    writeln!(peer,"{}",json!({"jsonrpc":"2.0","id":1,"result":{"sessionId":"owned"}})).unwrap();
                    pump_until(&mut panel, |panel| panel.status()=="Session ready");
                    writeln!(peer,"{}",json!({"jsonrpc":"2.0","id":2,"result":{"stopReason":"end_turn"}})).unwrap();
                    pump_until(&mut panel, |panel| !panel.state().turn_active);
                }
                panel.set_prompt_for_test("  Owned 日本語\nmessage  ".into());
                let draft = panel.draft_snapshot();
                let target = panel.send_snapshot().ok().unwrap().target(draft.identity().unwrap()).ok().unwrap();
                { let mut state=wire.lock().unwrap(); state.flush_error=flush_error; state.remaining=(!flush_error).then_some(5); }
                assert!(matches!(panel.send(Some("private first briefing")), SendResult::ImmediateError));
                assert_eq!(panel.draft_snapshot(), draft);
                assert!(panel.controls().send);
                let blocks=panel.run.as_ref().unwrap().client.conversation.blocks.len();
                let bytes={ let mut state=wire.lock().unwrap(); state.remaining=None; state.flush_error=false; state.bytes.clone() };
                assert!(matches!(panel.send_if_current(&target, None), Err(SendRefusal::StaleTarget)));
                assert_eq!(wire.lock().unwrap().bytes, bytes);
                assert_eq!(panel.run.as_ref().unwrap().client.conversation.blocks.len(), blocks);
                let fresh=panel.send_snapshot().ok().unwrap().target(draft.identity().unwrap()).ok().unwrap();
                assert!(matches!(panel.send_if_current(&fresh,None), Ok(SendResult::LocalOk)));
                assert!(wire.lock().unwrap().bytes.len()>bytes.len(), "restored writer must really accept a fresh explicit send");
                assert_eq!(panel.prompt_text_for_test(), "");
            }
        }
    }

    #[test]
    fn coding_agent_send_snapshot_refuses_draft_aba_and_disabled_without_editing() {
        let (mut panel, _peer) = panel_over_pipes();
        panel.set_prompt_for_test("original".into());
        let identity=panel.draft_snapshot().identity().unwrap().to_owned();
        let snapshot=panel.send_snapshot().ok().unwrap();
        assert!(matches!(snapshot.target("wrong"),Err(SendRefusal::StaleTarget)));
        let target=snapshot.target(&identity).ok().unwrap();
        panel.set_prompt_for_test("changed".into()); panel.set_prompt_for_test("original".into());
        assert!(matches!(panel.send_if_current(&target,None),Err(SendRefusal::StaleTarget)));
        panel.set_enabled(false);
        assert!(matches!(panel.send_snapshot(),Err(SendRefusal::Disabled)));
        assert_eq!(panel.prompt_text_for_test(),"original");
    }

    #[test]
    fn coding_agent_send_held_targets_refuse_opt_in_aba_ready_replacement_and_failed_retained_stop() {
        for case in ["opt_in", "replacement", "failed_stop"] {
            let (mut panel, peer) = panel_over_pipes();
            panel.set_prompt_for_test("owned unchanged held message".into());
            let draft = panel.draft_snapshot();
            let owner = panel.stop_owner();
            let cursor = panel.run.as_ref().unwrap().client.prompt_attempt_stamp();
            let target = panel.send_snapshot().ok().unwrap().target(draft.identity().unwrap()).ok().unwrap();
            let mut replacement = None;
            if case == "failed_stop" {
                assert!(matches!(panel.stop_with(|_| Err("owned unconfirmed shutdown".into())),
                    Some(StopResult::FailedRetained { .. })));
                assert!(panel.state().closed && panel.state().has_client);
            } else {
                if case == "opt_in" { panel.set_enabled(false); panel.set_enabled(true); }
                let (client, mut next_peer) = connect();
                assert!(panel.attach(client, None, None));
                let init = next_peer.recv();
                next_peer.send(json!({"jsonrpc":"2.0", "id":init["id"],
                    "result":{"protocolVersion":1, "agentCapabilities":{}}}));
                pump_until(&mut panel, |panel| panel.state().ready);
                assert!(panel.controls().send);
                assert!(panel.run.as_ref().unwrap().client.prompt_attempt_stamp() == cursor);
                if case == "replacement" { assert_eq!(panel.draft_snapshot(), draft); }
                else { assert_ne!(panel.draft_snapshot().identity(), draft.identity()); }
                replacement = Some(next_peer);
            }
            assert_ne!(panel.stop_owner(), owner);
            let blocks = panel.run.as_ref().unwrap().client.conversation.blocks.clone();
            let current_draft = panel.draft_snapshot();
            let result = panel.send_if_current(&target, Some("must not send this briefing"));
            if case == "failed_stop" { assert!(matches!(result, Err(SendRefusal::Closed))); }
            else { assert!(matches!(result, Err(SendRefusal::StaleTarget))); }
            assert_eq!(panel.draft_snapshot(), current_draft);
            assert_eq!(panel.prompt_text_for_test(), "owned unchanged held message");
            assert_eq!(panel.run.as_ref().unwrap().client.conversation.blocks, blocks);
            let current_peer = replacement.as_ref().unwrap_or(&peer);
            assert!(matches!(current_peer.lines.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        }
    }

    #[test]
    fn coding_agent_draft_send_clears_only_on_local_success() {
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        struct SwitchWriter(Arc<AtomicBool>);
        impl Write for SwitchWriter {
            fn write(&mut self, bytes:&[u8]) -> std::io::Result<usize> {
                if self.0.load(Ordering::SeqCst) { Err(std::io::ErrorKind::BrokenPipe.into()) } else { Ok(bytes.len()) }
            }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        for fails in [false,true] {
            let (reader, mut writer) = std::io::pipe().unwrap();
            let fail = Arc::new(AtomicBool::new(false));
            let client = Client::new(reader, SwitchWriter(fail.clone()));
            let mut panel = AgentPanel::with_launcher(|_| Err("test never launches".into()));
            panel.set_enabled(true); panel.attach(client, None, None);
            writeln!(writer, "{}", json!({"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1,"agentCapabilities":{}}})).unwrap();
            let deadline = Instant::now() + WAIT;
            while !panel.state().ready { assert!(Instant::now() < deadline); panel.pump(); std::thread::yield_now(); }
            panel.set_prompt_for_test("native Send text".into());
            let before = panel.draft_snapshot(); fail.store(fails, Ordering::SeqCst);
            panel.send(None);
            if fails {
                assert_eq!(panel.prompt_text_for_test(), "native Send text");
                assert_eq!(panel.draft_snapshot().identity(), before.identity());
                assert_eq!(panel.status(), "Send failed");
            } else {
                assert_eq!(panel.prompt_text_for_test(), "");
                assert_ne!(panel.draft_snapshot().identity(), before.identity());
            }
        }
    }

    #[test]
    fn coding_agent_set_canonical_transitions_never_launch_or_retry_retained_failure() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let owner = panel.owner();
        panel.set_prompt_for_test("Retained opt-in prompt".into());
        let mut attempts = 0;
        assert!(matches!(panel.set_enabled_with(false, |_| {
            attempts += 1;
            Err("owned shutdown unconfirmed".into())
        }), AgentSetResult::Disabled { stop:Some(StopResult::FailedRetained { approval_reply_failed:false }) }));
        assert_eq!(attempts, 1);
        assert!(!panel.is_enabled() && panel.state().closed && panel.mcp_url().is_none());
        assert_eq!(panel.owner(), owner);
        let error = panel.error().unwrap().to_owned();
        let status = panel.status().to_owned();
        let snapshot = panel.set_snapshot().unwrap();
        assert!(matches!(panel.set_enabled_with(false, |_| panic!("no automatic retry")), AgentSetResult::NoOp));
        assert_eq!(panel.set_snapshot().unwrap(), snapshot);
        assert!(matches!(panel.set_enabled_with(true, |_| panic!("enable cannot shut down")), AgentSetResult::Enabled));
        assert_eq!((panel.error(), panel.status()), (Some(error.as_str()), status.as_str()));
        assert_eq!(panel.owner(), owner);
        assert!(panel.mcp_url().is_none());
        assert!(matches!(panel.set_enabled_with(true, |_| panic!("same-value cannot shut down")), AgentSetResult::NoOp));
        let result = panel.set_enabled_with(false, |client| { attempts += 1; client.shutdown() });
        assert!(matches!(result, AgentSetResult::Disabled { stop:Some(StopResult::Stopped { approval_reply_failed:false }) }));
        assert_eq!(attempts, 2);
        assert_eq!((panel.status(), panel.error(), panel.owner()), ("Idle", None, None));
        assert_eq!(panel.prompt_text_for_test(), "Retained opt-in prompt");

        let mut empty = no_launch_panel();
        empty.fail("Old failure", "preserved until disable".into());
        empty.set_enabled(true);
        assert_eq!(empty.error(), Some("preserved until disable"));
        assert!(empty.run.is_none() && empty.mcp_url().is_none());
        assert!(matches!(empty.set_enabled_with(false, |_| panic!("no owner")), AgentSetResult::Disabled { stop:None }));
        assert_eq!((empty.status(), empty.error()), ("Idle", None));
    }

    #[test]
    fn coding_agent_set_snapshot_catches_flag_owner_and_failed_stop_cycles() {
        let mut panel = no_launch_panel();
        let target = panel.set_snapshot().unwrap().target(true, None).unwrap();
        panel.set_enabled(true);
        panel.set_enabled(false);
        assert!(matches!(panel.set_if_current(&target), Err(StopRefusal::StaleTarget)));

        let target = panel.set_snapshot().unwrap().target(true, None).unwrap();
        let (client, _agent) = connect();
        panel.attach(client, None, None);
        panel.stop();
        assert!(matches!(panel.set_if_current(&target), Err(StopRefusal::StaleTarget)));

        let (mut panel, _agent, _) = active_panel_endpoint();
        let target = panel.set_snapshot().unwrap().target(false, None).unwrap();
        let _ = panel.stop_with(|_| Err("unconfirmed shutdown".into()));
        assert!(matches!(panel.set_if_current(&target), Err(StopRefusal::StaleTarget)));
        assert_eq!(panel.run.as_ref().unwrap().stop_epoch, 1);
        assert!(panel.is_enabled());
        panel.stop();
    }

    #[test]
    fn coding_agent_set_exhaustion_never_converts_retained_owner_to_no_owner() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        panel.run.as_mut().unwrap().stop_epoch = u64::MAX;
        assert!(panel.set_snapshot().is_err() && panel.owner().is_some());
        panel.set_enabled(false);
        assert!(!panel.is_enabled() && panel.owner().is_none());
        panel.opt_in_epoch = u64::MAX - 1;
        let target = panel.set_snapshot().unwrap().target(true, None).unwrap();
        panel.set_enabled(true);
        assert!(panel.set_snapshot().is_err());
        assert!(matches!(panel.set_if_current(&target), Err(StopRefusal::StaleTarget)));
        panel.set_enabled(false);
        assert!(!panel.is_enabled());
    }

    #[test]
    fn coding_agent_set_failed_winner_invalidates_the_other_captured_lifecycle_action() {
        for set_first in [false,true] {
            let (mut panel, _agent, _) = active_panel_endpoint();
            let stop = StopTarget::External(panel.stop_owner().unwrap());
            let set = panel.set_snapshot().unwrap().target(false, None).unwrap();
            let owner = panel.owner();
            let mut attempts = 0;
            if set_first {
                assert!(matches!(panel.set_enabled_with(false, |_| {
                    attempts += 1; Err("owned shutdown unconfirmed".into())
                }), AgentSetResult::Disabled { stop:Some(StopResult::FailedRetained { .. }) }));
                assert!(matches!(panel.stop_if_current(&stop), Err(StopRefusal::StaleTarget)));
                assert!(!panel.is_enabled());
            } else {
                let _ = panel.stop_with(|_| { attempts += 1; Err("owned shutdown unconfirmed".into()) });
                assert!(matches!(panel.set_if_current(&set), Err(StopRefusal::StaleTarget)));
                assert!(panel.is_enabled());
            }
            assert_eq!(attempts, 1);
            assert_eq!(panel.owner(), owner);
            assert_eq!(panel.run.as_ref().unwrap().stop_epoch, 1);
            assert!(panel.state().closed && panel.mcp_url().is_none());
            panel.stop();
        }
    }

    #[test]
    fn coding_agent_set_native_checkbox_uses_canonical_owned_disable() {
        use crate::editor_test_support::Harness;
        use egui::accesskit::Role;
        let (mut panel, _agent, _) = active_panel_endpoint();
        panel.set_prompt_for_test("Retained checkbox prompt".into());
        let mut settings = Settings::empty();
        Harness::new().click(Role::CheckBox, "Enable coding agent (ACP)", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(!panel.show(ui, &mut settings, &Value::Null, None));
            });
        });
        assert!(!panel.is_enabled() && panel.owner().is_none());
        assert_eq!(panel.status(), "Idle");
        assert_eq!(panel.prompt_text_for_test(), "Retained checkbox prompt");
    }

    fn http_post(port: u16, token: Option<&str>, body: &str) -> String {
        let auth = token.map(|token| format!("Authorization: Bearer {token}\r\n")).unwrap_or_default();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    /// Run `request` on a thread while this one serves the panel's endpoint, as a frame loop would.
    fn serve_while(panel: &mut AgentPanel<PipeWriter>, session: &mut Session, request: impl FnOnce() -> String + Send + 'static) -> String {
        let client = std::thread::spawn(request);
        let deadline = Instant::now() + WAIT;
        while !client.is_finished() && Instant::now() < deadline {
            panel.serve_mcp(None, &mut |message, _| RpcReply::plain(session.handle_mcp(message)));
            std::thread::sleep(Duration::from_millis(5));
        }
        client.join().unwrap()
    }

    #[test]
    fn panel_discard_occurrences_survive_cleanup_and_permission_changes_and_fail_closed_at_capacity() {
        use soul2d_core::editor_controller::{EditorController, FormsInputAction, Motion3InputAction};
        use crate::editor_test_support::{Harness, temp_dir};
        let path = temp_dir("panel-discard-reservations").join("source.cmo3");
        std::fs::write(&path, crate::editor_test_support::cmo3_bytes()).unwrap();
        let mut controller = EditorController::new();
        assert_eq!(controller.core_request(&json!({"op":"open", "path":path}))["succeeded"], true);
        let mut forms = crate::editor_live2d_forms::FormEditor::default();
        Harness::new().frame(Vec::new(), |ctx| { egui::CentralPanel::default().show(ctx, |ui| { forms.show(ui, &mut controller); }); });
        let inputs = forms.input_snapshot(controller.snapshot());
        let identity = inputs["actions"].as_array().unwrap().iter().find(|entry|entry["action"] == "reload_form").unwrap()["identity"].as_str().unwrap();
        let input = PanelDiscardInput::Forms(forms.capture_discard_target(FormsInputAction::ReloadForm, identity, controller.snapshot()).unwrap());
        let document = ObjectDiscardDocument { revision:controller.snapshot()["revision"].as_u64().unwrap(), path:Some(path) };
        let mut windows = crate::editor_windows::Windows::new();
        let mut store = Settings::empty();
        store.set("firstrun_complete", true).unwrap();
        store.set("hasDoneQuickSetup", true).unwrap();
        let mut shortcuts = soul2d_core::settings::ShortcutRegistry::with_defaults();
        let status = crate::editor_windows::McpStatus::default();
        let mut harness = Harness::new();
        {
            let browser_node_capture = |_|Err("No Browser operation in this approval fixture".into());
            let browser_key_values = ||Err("No Browser operation in this approval fixture".into());
            let browser_keys = [None,None];
            let mut draw = |ctx:&egui::Context| {windows.show(ctx, crate::editor_windows::Host {
                all_keys:[false;2], browser_node_capture:&browser_node_capture, browser_key_values:&browser_key_values, browser_keys:&browser_keys,
                snapshot:controller.snapshot(), selected_node:None, project_path:None,
                store:&mut store, store_path:None, shortcuts:&mut shortcuts, locales:&[], lang:"en", tr:&str::to_owned, mcp:&status,
            });};
            harness.click(egui::accesskit::Role::Button, "Tools", &mut draw);
            harness.click(egui::accesskit::Role::Button, "Flip Pairing", &mut draw);
        }
        let flip_identity = windows.flip_input_state().identity.unwrap();
        let flip = PanelDiscardInput::Flip(windows.capture_flip_cancel_target(&flip_identity).unwrap());
        assert_eq!((flip.lane(), flip.lane_name(), flip.result_key(), flip.action()), (4, "flip", "flipPairingCancel", "cancel"));
        let mut motion_controller = EditorController::new();
        let motion_path = temp_dir("panel-discard-mixed-capacity").join("wave.motion3.json");
        std::fs::write(&motion_path, json!({"Version":3, "Meta":{"Duration":2,"Fps":30,"Loop":true,
            "AreBeziersRestricted":false,"CurveCount":1,"TotalSegmentCount":1,"TotalPointCount":2},
            "Curves":[{"Target":"Parameter","Id":"Linear","Segments":[0,2,0,1,6]}]}).to_string()).unwrap();
        assert_eq!(motion_controller.core_request(&json!({"op":"motion3.import", "name":"Wave", "path":motion_path}))["succeeded"], true);
        let mut motion = crate::editor_motion3::Motion3Panel::default();
        motion.select_for_test("Wave");
        Harness::new().frame(Vec::new(), |ctx| {egui::CentralPanel::default().show(ctx, |ui| {
            motion.show(ui, &mut motion_controller, &mut false);
        });});
        let motion_inputs = motion.input_snapshot(motion_controller.snapshot());
        let motion_identity = motion_inputs["actions"].as_array().unwrap().iter().find(|entry|entry["action"] == "reload_point")
            .unwrap()["identity"].as_str().unwrap();
        let motion_input = PanelDiscardInput::Motion3(motion.capture_discard_target(Motion3InputAction::ReloadPoint,
            motion_identity, motion_controller.snapshot()).unwrap());
        let mut variants = vec![(input.clone(), document.clone()), (flip, document.clone()), (motion_input, ObjectDiscardDocument {
            revision:motion_controller.snapshot()["revision"].as_u64().unwrap(), path:None})];
        for operation in [FlipOperation::Open,FlipOperation::Read {offset:0,max_bytes:1},
            FlipOperation::Edit(soul2d_core::editor_controller::FlipEdit::Pair),FlipOperation::Save] {
            let expected=windows.flip_view_identity().unwrap();
            let capture=windows.capture_flip_operation(&expected,operation).unwrap();
            let value=PanelDiscardInput::FlipOperation(capture);
            assert_eq!((value.lane(),value.lane_name(),value.result_key()),(5,"flip","flipPairingOperation"));
            variants.push((value,document.clone()));
        }
        let (mut panel, _agent, _) = active_panel_endpoint();
        panel.sync_approval();
        let run = panel.run.as_mut().unwrap();
        let prompt = run.client.active_prompt().unwrap();
        let permissions = run.client.permission_epoch();
        let approval = &mut run.host_approval;
        approval.invocation = Some(AcpInvocation { run:run.id, prompt, permissions, call:1 });
        let first = PanelDiscardTarget::new(input.clone(), document.clone(), Some(approval)).unwrap();
        approval.reserve_input_discard(&first, false).unwrap();
        assert!(approval.reserve_input_discard(&first, true).unwrap_err().contains("occurrence_consumed"));
        let call = json!({"op":"editor.live2d.forms.discard", "action":"reload_form", "expectedInputIdentity":identity});
        assert!(approval.guard(&call, Ok(ApprovalTarget::PanelDiscard(first.clone())), None).is_err());
        approval.reserve_input_discard(&first, true).unwrap();
        approval.request.as_mut().unwrap().decision = ApprovalDecision::AllowedOnce;
        approval.guard(&call, Ok(ApprovalTarget::PanelDiscard(first.clone())), None).unwrap();
        assert!(approval.reserve_input_discard(&first, true).unwrap_err().contains("occurrence_consumed"));
        let switched_family = PanelDiscardTarget::new(variants[1].0.clone(), variants[1].1.clone(), Some(approval)).unwrap();
        assert!(approval.reserve_input_discard(&switched_family, false).unwrap_err().contains("occurrence_consumed"));
        for occurrence in 2..=256 {
            approval.invocation.as_mut().unwrap().call = occurrence;
            let (input, document) = &variants[occurrence as usize % variants.len()];
            let target = PanelDiscardTarget::new(input.clone(), document.clone(), Some(approval)).unwrap();
            approval.reserve_input_discard(&target, false).unwrap();
        }
        approval.set_active(false);
        assert!(PanelDiscardTarget::new(input.clone(), document.clone(), Some(approval)).is_err());
        assert_eq!(approval.input_occurrences.len(), 256);
        approval.set_active(true);
        approval.input_context = Some((run.id, prompt, permissions + 1));
        approval.invocation = Some(AcpInvocation { run:run.id, prompt, permissions:permissions + 1, call:1 });
        let changed_permissions = PanelDiscardTarget::new(variants[1].0.clone(), variants[1].1.clone(), Some(approval)).unwrap();
        assert!(approval.reserve_input_discard(&changed_permissions, false).unwrap_err().contains("occurrence_consumed"));
        for (index,(input,document)) in variants.iter().enumerate() {
            approval.invocation.as_mut().unwrap().call = 257 + index as u64;
            let overflow = PanelDiscardTarget::new(input.clone(),document.clone(),Some(approval)).unwrap();
            assert!(approval.reserve_input_discard(&overflow,false).unwrap_err().contains("occurrence_capacity"));
        }
        assert_eq!(approval.input_occurrences.len(), 256);
        assert_eq!(approval.input_occurrences[0].call, 1);
        approval.input_context = None;
        assert!(PanelDiscardTarget::new(input, document, Some(approval)).is_err());
    }

    fn active_panel_endpoint() -> (AgentPanel<PipeWriter>, Agent, Value) {
        let (mut panel, mut agent) = panel_over_pipes();
        panel.set_enabled(true);
        panel.set_prompt_for_test("panel approval".into());
        panel.send(None);
        let session = agent.recv();
        agent.send(json!({"jsonrpc":"2.0", "id":session["id"], "result":{"sessionId":"panel-test"}}));
        pump_until(&mut panel, |panel| panel.status() == "Session ready");
        let prompt = agent.recv();
        assert_eq!(prompt["method"], "session/prompt");
        panel.run.as_mut().unwrap().endpoint = Some(McpEndpoint::bind().unwrap());
        (panel, agent, prompt)
    }

    #[test]
    fn failed_shutdown_retains_the_same_run_and_does_not_report_stopped() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let owner = panel.owner();
        let _ = panel.stop_with(|_| Err("owned reaping could not be confirmed".into()));
        assert_eq!(panel.owner(), owner);
        assert!(panel.state().has_client);
        assert!(panel.mcp_url().is_none());
        assert!(panel.status().contains("ownership retained"));
        assert!(panel.error().unwrap().contains("could not be confirmed"));
        panel.enabled = false;
        let output = crate::editor_test_support::Harness::new().frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { panel.show(ui, &mut Settings::empty(), &Value::Null, None); });
        });
        assert!(crate::editor_test_support::has(&output, egui::accesskit::Role::Label,
            "Off. An ACP client is still owned because shutdown failed; enable the panel to retry Stop."));
        panel.stop();
        assert!(!panel.state().has_client);
    }

    #[test]
    fn coding_agent_stop_stales_held_admission_after_failed_native_attempt_and_keeps_retry_explicit() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let target = StopTarget::External(panel.stop_owner().unwrap());
        let owner = panel.owner();
        assert!(matches!(panel.stop_with(|_| Err("unconfirmed owned shutdown".into())),
            Some(StopResult::FailedRetained { approval_reply_failed:false })));
        assert_eq!(panel.owner(), owner);
        assert_eq!(panel.run.as_ref().unwrap().stop_epoch, 1);
        assert!(matches!(panel.stop_if_current(&target), Err(StopRefusal::StaleTarget)));
        assert_eq!(panel.run.as_ref().unwrap().stop_epoch, 1, "an old admission must not attempt shutdown twice");
        panel.enabled = false;
        panel.set_prompt_for_test("Retained retry text".into());
        let retry = StopTarget::External(panel.stop_owner().unwrap());
        assert!(matches!(panel.stop_if_current(&retry), Ok(StopResult::Stopped { approval_reply_failed:false })));
        assert!(panel.owner().is_none() && !panel.is_enabled());
        assert_eq!(panel.prompt_text_for_test(), "Retained retry text");
    }

    #[test]
    fn coding_agent_stop_epoch_exhaustion_refuses_remote_but_keeps_native_stop_available() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        panel.run.as_mut().unwrap().stop_epoch = u64::MAX - 1;
        let target = StopTarget::External(panel.stop_owner().unwrap());
        assert!(matches!(panel.stop_with(|_| Err("unconfirmed owned shutdown".into())),
            Some(StopResult::FailedRetained { .. })));
        assert!(panel.stop_owner().is_none());
        assert!(matches!(panel.stop_if_current(&target), Err(StopRefusal::StaleTarget)));
        assert!(panel.controls().stop);
        panel.stop();
        assert!(panel.owner().is_none());
    }

    #[test]
    fn coding_agent_set_preserves_both_refusal_write_and_shutdown_failure_dimensions() {
        for shutdown_fails in [false, true] {
            let (mut panel, _agent, _) = active_panel_endpoint();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (stream, _) = listener.accept().unwrap();
            let control = stream.try_clone().unwrap();
            let body = json!({"jsonrpc":"2.0", "id":7, "method":"ping"}).to_string();
            write!(peer, "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            let pending = handle_connection_deferred(stream, None, WAIT, &mut |_| HttpDispatch::Defer).unwrap().unwrap();
            control.shutdown(std::net::Shutdown::Write).unwrap();
            panel.run.as_mut().unwrap().pending_reply = Some((7, pending));
            let owner = panel.owner();
            let mut attempts = 0;
            let AgentSetResult::Disabled { stop:result } = panel.set_enabled_with(false, |_| {
                attempts += 1;
                if shutdown_fails { Err("owned reaping not confirmed".into()) } else { Ok(None) }
            }) else { panic!("canonical disable result") };
            assert!(!panel.is_enabled());
            assert_eq!(attempts, 1);
            if shutdown_fails {
                assert!(matches!(result, Some(StopResult::FailedRetained { approval_reply_failed:true })));
                assert_eq!(panel.owner(), owner);
                let run = panel.run.as_ref().unwrap();
                assert!(run.closed && run.endpoint.is_none() && run.pending_reply.is_none());
                assert!(!run.host_approval.active && run.host_approval.request.is_none());
                assert!(panel.error().unwrap().contains("owned reaping not confirmed"));
            } else {
                assert!(matches!(result, Some(StopResult::Stopped { approval_reply_failed:true })));
                assert!(panel.owner().is_none());
            }
        }
    }

    #[test]
    fn coding_agent_stop_preserves_both_refusal_write_and_shutdown_failure_dimensions() {
        for shutdown_fails in [false, true] {
            let (mut panel, _agent, _) = active_panel_endpoint();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (stream, _) = listener.accept().unwrap();
            let control = stream.try_clone().unwrap();
            let body = json!({"jsonrpc":"2.0", "id":7, "method":"ping"}).to_string();
            write!(peer, "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            let pending = handle_connection_deferred(stream, None, WAIT, &mut |_| HttpDispatch::Defer).unwrap().unwrap();
            control.shutdown(std::net::Shutdown::Write).unwrap();
            panel.run.as_mut().unwrap().pending_reply = Some((7, pending));
            let owner = panel.owner();
            let mut attempts = 0;
            let result = panel.stop_with(|_| {
                attempts += 1;
                if shutdown_fails { Err("owned reaping not confirmed".into()) } else { Ok(None) }
            });
            assert_eq!(attempts, 1);
            if shutdown_fails {
                assert!(matches!(result, Some(StopResult::FailedRetained { approval_reply_failed:true })));
                assert_eq!(panel.owner(), owner);
                let run = panel.run.as_ref().unwrap();
                assert!(run.closed && run.endpoint.is_none() && run.pending_reply.is_none());
                assert!(!run.host_approval.active && run.host_approval.request.is_none());
                assert!(panel.error().unwrap().contains("owned reaping not confirmed"));
            } else {
                assert!(matches!(result, Some(StopResult::Stopped { approval_reply_failed:true })));
                assert!(panel.owner().is_none());
            }
        }
    }

    #[test]
    fn coding_agent_stop_native_button_uses_the_same_owned_release_and_preserves_unsent_text() {
        use crate::editor_test_support::Harness;
        use egui::accesskit::Role;
        let (mut panel, _agent, _) = active_panel_endpoint();
        panel.set_prompt_for_test("Retained native Stop prompt".into());
        Harness::new().click(Role::Button, "Stop", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { panel.buttons(ui, &Settings::empty()); });
        });
        assert!(panel.owner().is_none());
        assert_eq!(panel.status(), "Stopped");
        assert_eq!(panel.prompt_text_for_test(), "Retained native Stop prompt");
    }

    #[test]
    fn coding_agent_cancel_reports_broken_acp_writer_and_preserves_the_owned_run() {
        let (agent_stdin, client_writer) = pipe().unwrap();
        let (client_reader, mut agent_stdout) = pipe().unwrap();
        let mut outgoing = BufReader::new(agent_stdin);
        let mut panel = no_launch_panel();
        panel.attach(Client::new(client_reader, client_writer), None, None);
        let mut line = String::new();
        outgoing.read_line(&mut line).unwrap();
        let init: Value = serde_json::from_str(&line).unwrap();
        writeln!(agent_stdout, "{}", json!({"jsonrpc":"2.0", "id":init["id"], "result":{"protocolVersion":1}})).unwrap();
        pump_until(&mut panel, |panel| panel.state().ready);
        panel.set_prompt_for_test("Owned test prompt".into());
        panel.send(None);
        line.clear();
        outgoing.read_line(&mut line).unwrap();
        let session: Value = serde_json::from_str(&line).unwrap();
        writeln!(agent_stdout, "{}", json!({"jsonrpc":"2.0", "id":session["id"], "result":{"sessionId":"broken-writer"}})).unwrap();
        pump_until(&mut panel, |panel| panel.status() == "Session ready");
        line.clear();
        outgoing.read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["method"], "session/prompt");
        let owner = panel.owner();
        panel.set_prompt_for_test("Retained unsent prompt".into());
        drop(outgoing);
        assert!(matches!(panel.cancel(), CancelResult::WriteFailed { approval_reply_failed:false }));
        assert_eq!(panel.status(), "Cancel failed");
        assert!(panel.error().is_some());
        assert_eq!(panel.owner(), owner);
        assert!(panel.state().has_client && panel.state().cancelling);
        assert!(!panel.controls().cancel);
        assert_eq!(panel.prompt_text_for_test(), "Retained unsent prompt");
        assert!(matches!(panel.cancel(), CancelResult::Unavailable));
    }

    #[test]
    fn coding_agent_cancel_sends_once_even_when_parked_http_refusal_write_fails() {
        let (mut panel, agent, _) = active_panel_endpoint();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let control = stream.try_clone().unwrap();
        let body = json!({"jsonrpc":"2.0", "id":7, "method":"ping"}).to_string();
        write!(peer, "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let pending = handle_connection_deferred(stream, None, WAIT, &mut |_| HttpDispatch::Defer)
            .unwrap().expect("the owned request is parked");
        control.shutdown(std::net::Shutdown::Write).unwrap();
        panel.run.as_mut().unwrap().pending_reply = Some((7, pending));
        let owner = panel.owner();
        assert!(matches!(panel.cancel(), CancelResult::Requested { approval_reply_failed:true }));
        let cancel = agent.recv();
        assert_eq!(cancel["method"], "session/cancel");
        assert_eq!(cancel["params"]["sessionId"], "panel-test");
        assert_eq!(panel.status(), "Cancelling");
        assert_eq!(panel.owner(), owner);
        let run = panel.run.as_ref().unwrap();
        assert!(run.pending_reply.is_none());
        assert!(!run.host_approval.active && run.host_approval.request.is_none());
        assert!(matches!(panel.cancel(), CancelResult::Unavailable));
        assert!(agent.lines.try_recv().is_err(), "a duplicate must not emit another cancellation");
    }

    #[test]
    fn coding_agent_cancel_native_button_denies_permissions_and_preserves_unsent_text() {
        use crate::editor_test_support::Harness;
        use egui::accesskit::Role;
        let (mut panel, mut agent, _) = active_panel_endpoint();
        let owner = panel.owner();
        panel.set_prompt_for_test("Retained next prompt".into());
        agent.send(json!({"jsonrpc":"2.0", "id":"pending", "method":"session/request_permission", "params":{}}));
        pump_until(&mut panel, |panel| panel.permission().is_some());
        Harness::new().click(Role::Button, "Cancel", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| panel.prompt_row(ui, None));
        });
        assert_eq!(agent.recv()["method"], "session/cancel");
        assert_eq!(agent.recv()["result"]["outcome"]["outcome"], "cancelled");
        agent.send(json!({"jsonrpc":"2.0", "id":"late", "method":"session/request_permission", "params":{}}));
        let deadline = Instant::now() + WAIT;
        let late = loop {
            panel.pump();
            if let Ok(line) = agent.lines.try_recv() { break serde_json::from_str::<Value>(&line).unwrap(); }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        };
        assert_eq!(late["id"], "late");
        assert_eq!(late["result"]["outcome"]["outcome"], "cancelled");
        assert!(panel.permission().is_none());
        assert_eq!(panel.prompt_text_for_test(), "Retained next prompt");
        assert_eq!(panel.owner(), owner);
    }

    #[test]
    fn quit_evidence_requires_post_admission_completion_and_unchanged_permission_history() {
        for case in ["early", "late", "permission", "replacement", "failed_stop"] {
            let (mut panel, mut agent, prompt) = active_panel_endpoint();
            let run = panel.run.as_ref().unwrap();
            let target = AcpInvocation { run: run.id, prompt: run.client.active_prompt().unwrap(), call: 1,
                permissions: run.client.permission_epoch() };
            let before = Instant::now();
            if case == "permission" {
                agent.send(json!({"jsonrpc":"2.0","id":null,"method":"session/request_permission","params":{}}));
            }
            agent.send(json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn"}}));
            pump_until(&mut panel, |panel| !panel.state().turn_active);
            let admitted = if case == "early" { Instant::now() } else { before };
            let mut replacement_agent = None;
            if case == "replacement" {
                let (client, agent) = connect();
                replacement_agent = Some(agent);
                panel.attach(client, None, Some(McpEndpoint::bind().unwrap()));
                assert_ne!(panel.owner(), Some(target.run));
            }
            if case == "failed_stop" { let _ = panel.stop_with(|_| Err("unconfirmed shutdown".into())); }
            if case == "late" {
                assert_eq!(panel.quit_status(&target, Some(admitted)), Ok(true));
                assert!(matches!(panel.release_for_quit(&target, admitted), QuitRelease::Released));
                assert!(!panel.state().has_client);
            } else {
                assert!(panel.quit_status(&target, Some(admitted)).is_err(), "{case}");
                assert!(matches!(panel.release_for_quit(&target, admitted), QuitRelease::Invalid(_)), "{case}");
                assert!(panel.state().has_client);
            }
            panel.stop();
            drop(replacement_agent);
        }
    }

    #[test]
    fn authenticated_http_preserves_writer_receipts_for_immediate_and_deferred_replies() {
        use crate::editor_test_support::Harness;
        use egui::accesskit::Role;
        for deferred in [false, true] {
            let (mut panel, _agent, _) = active_panel_endpoint();
            let client = panel_http(&panel, 1, Some("outline"));
            let (sender, receipt) = std::sync::mpsc::sync_channel(1);
            let mut sender = Some(sender);
            let path = Some(Path::new("owned-receipt-settings.json"));
            let mut handler = |message: &Value, approval: &mut HostApproval| {
                if deferred {
                    if let Err(error) = approval.guard(&json!({"op":"editor.panel.set","panel":"outline","visible":false}),
                        Ok(ApprovalTarget::Settings(path.map(Path::to_owned))), None) {
                        return RpcReply::plain(Some(json!({"jsonrpc":"2.0","id":message["id"],"result":{
                            "isError":true,"content":[{"type":"text","text":error}]}})));
                    }
                }
                RpcReply::tracked(message, Some(json!({"jsonrpc":"2.0","id":message["id"],"result":{
                    "isError":false,"structuredContent":{"accepted":true}}})), sender.take().unwrap())
            };
            let deadline = Instant::now() + WAIT;
            if deferred {
                while panel.run.as_ref().unwrap().pending_reply.is_none() && Instant::now() < deadline {
                    panel.serve_mcp(path, &mut handler);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(panel.run.as_ref().unwrap().pending_reply.is_some());
                assert!(!client.is_finished() && receipt.try_recv().is_err());
                Harness::new().click(Role::Button, "Allow once", |ctx| panel.host_approval_window(ctx, path));
            }
            while !client.is_finished() && Instant::now() < deadline {
                panel.serve_mcp(path, &mut handler);
                std::thread::sleep(Duration::from_millis(5));
            }
            panel.stop();
            assert!(client.is_finished());
            assert_eq!(receipt.recv_timeout(WAIT).unwrap(), Ok(()));
            let response = http_json(client.join().unwrap());
            assert_eq!(response["id"], 1);
            assert_eq!(response["result"]["structuredContent"]["accepted"], true);
        }
    }

    fn panel_http(panel: &AgentPanel<PipeWriter>, id: u64, panel_name: Option<&str>) -> std::thread::JoinHandle<String> {
        let message = match panel_name {
            Some(panel) => json!({"jsonrpc":"2.0", "id":id, "method":"tools/call",
                "params":{"name":"editor_panel_set", "arguments":{"panel":panel,"visible":false}}}),
            None => json!({"jsonrpc":"2.0", "id":id, "method":"ping"}),
        };
        approval_http(panel, message)
    }

    fn approval_http(panel: &AgentPanel<PipeWriter>, message: Value) -> std::thread::JoinHandle<String> {
        let endpoint = panel.run.as_ref().unwrap().endpoint.as_ref().unwrap();
        let token = endpoint.token.clone();
        let port = endpoint.url().rsplit(':').next().unwrap().trim_end_matches("/mcp").parse().unwrap();
        std::thread::spawn(move || http_post(port, Some(&token), &message.to_string()))
    }

    fn panel_frame(panel: &mut AgentPanel<PipeWriter>, path: Option<&Path>, executed: &mut Vec<Value>) {
        panel.serve_mcp(path, &mut |message, approval| {
            let mut call = message["params"]["arguments"].clone();
            let is_write = message["method"] == "tools/call";
            if is_write { call["op"] = json!(message["params"]["name"].as_str().unwrap().replace('_', ".")); }
            let outcome = approval.guard(&call, Ok(ApprovalTarget::Settings(path.map(Path::to_owned))), None);
            let result = match outcome {
                Ok(()) => {
                    if is_write { executed.push(message["id"].clone()); }
                    json!({"isError":false})
                }
                Err(error) => json!({"isError":true,"content":[{"type":"text","text":error}]}),
            };
            RpcReply::plain(Some(json!({"jsonrpc":"2.0", "id":message["id"], "result":result})))
        });
    }

    fn park_panel(panel: &mut AgentPanel<PipeWriter>, executed: &mut Vec<Value>) -> std::thread::JoinHandle<String> {
        park_settings(panel, executed, "editor_panel_set")
    }

    fn park_settings(panel: &mut AgentPanel<PipeWriter>, executed: &mut Vec<Value>, tool: &str) -> std::thread::JoinHandle<String> {
        let arguments = match tool {
            "editor_panel_set" => json!({"panel":"outline", "visible":false}),
            "editor_layout_reset" => json!({}),
            _ => json!({"name":"Modeling"}),
        };
        let client = approval_http(panel, json!({"jsonrpc":"2.0", "id":1, "method":"tools/call",
            "params":{"name":tool, "arguments":arguments}}));
        let deadline = Instant::now() + WAIT;
        while panel.run.as_ref().unwrap().pending_reply.is_none() && Instant::now() < deadline {
            panel_frame(panel, Some(Path::new("owned-settings.json")), executed);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(panel.run.as_ref().unwrap().pending_reply.is_some());
        assert!(!client.is_finished());
        client
    }

    fn http_json(response: String) -> Value {
        serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    #[test]
    fn host_panel_approval_keeps_one_call_waiting_and_completes_it_after_a_gui_choice() {
        use crate::editor_test_support::Harness;
        use egui::accesskit::Role;
        let (mut panel, _agent, _) = active_panel_endpoint();
        let mut executed = Vec::new();
        let first = park_panel(&mut panel, &mut executed);
        let mut agent = _agent;
        agent.send(json!({"jsonrpc":"2.0", "id":99, "method":"session/request_permission", "params":{
            "reason":"Agent-supplied permission does not approve the host file write"}}));
        pump_until(&mut panel, |panel| panel.permission().is_some());
        panel.answer_permission(0);
        assert_eq!(agent.recv()["id"], 99);
        assert!(matches!(panel.run.as_ref().unwrap().host_approval.request.as_ref().unwrap().decision, ApprovalDecision::Pending));
        assert!(panel.run.as_ref().unwrap().pending_reply.is_some() && executed.is_empty());
        for (id, target) in [(2, Some("timeline")), (3, None)] {
            let client = panel_http(&panel, id, target);
            let deadline = Instant::now() + WAIT;
            while !client.is_finished() && Instant::now() < deadline {
                panel_frame(&mut panel, Some(Path::new("owned-settings.json")), &mut executed);
                std::thread::sleep(Duration::from_millis(5));
            }
            let answer = http_json(client.join().unwrap());
            assert_eq!(answer["id"], id);
            assert_eq!(answer["result"]["isError"], target.is_some());
            assert!(panel.run.as_ref().unwrap().pending_reply.is_some());
        }
        assert!(executed.is_empty());
        let mut harness = Harness::new();
        harness.click(Role::Button, "Allow once", |ctx|
            panel.host_approval_window(ctx, Some(Path::new("owned-settings.json"))));
        panel_frame(&mut panel, Some(Path::new("owned-settings.json")), &mut executed);
        let answer = http_json(first.join().unwrap());
        assert_eq!(answer["id"], 1);
        assert_eq!(answer["result"]["isError"], false);
        assert_eq!(executed, [json!(1)]);
        let again = park_panel(&mut panel, &mut executed);
        harness.click(Role::Button, "Deny changes this turn", |ctx|
            panel.host_approval_window(ctx, Some(Path::new("owned-settings.json"))));
        panel_frame(&mut panel, Some(Path::new("owned-settings.json")), &mut executed);
        assert_eq!(http_json(again.join().unwrap())["result"]["isError"], true);
        let veto = panel_http(&panel, 4, Some("timeline"));
        let deadline = Instant::now() + WAIT;
        while !veto.is_finished() && Instant::now() < deadline {
            panel_frame(&mut panel, Some(Path::new("changed-settings.json")), &mut executed);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(http_json(veto.join().unwrap())["result"]["isError"], true, "denial survives a destination change");
        assert_eq!(executed, [json!(1)]);
    }

    #[test]
    fn parked_host_approval_calls_are_refused_when_the_prompt_or_destination_expires() {
        for (tool, event) in ["editor_panel_set", "editor_workspace_save", "editor_workspace_apply", "editor_workspace_delete", "editor_layout_reset"]
            .into_iter().flat_map(|tool| ["cancel", "done", "disconnect", "stop", "timeout", "no-path", "other-path"]
                .into_iter().map(move |event| (tool, event))) {
            let (mut panel, agent, prompt) = active_panel_endpoint();
            let mut agent = Some(agent);
            let mut executed = Vec::new();
            let client = park_settings(&mut panel, &mut executed, tool);
            match event {
                "cancel" => { panel.cancel(); },
                "done" => {
                    agent.as_mut().unwrap().send(json!({"jsonrpc":"2.0", "id":prompt["id"], "result":{"stopReason":"end_turn"}}));
                    pump_until(&mut panel, |panel| !panel.state().turn_active);
                }
                "disconnect" => {
                    drop(agent.take());
                    pump_until(&mut panel, |panel| panel.state().closed);
                }
                "stop" => panel.stop(),
                "timeout" => {
                    panel.run.as_mut().unwrap().host_approval.request.as_mut().unwrap().created =
                        Instant::now() - HOST_APPROVAL_TIMEOUT;
                    panel_frame(&mut panel, Some(Path::new("owned-settings.json")), &mut executed);
                }
                "no-path" => panel_frame(&mut panel, None, &mut executed),
                "other-path" => panel_frame(&mut panel, Some(Path::new("changed-settings.json")), &mut executed),
                _ => unreachable!(),
            }
            let answer = http_json(client.join().unwrap());
            assert_eq!(answer["id"], 1, "{event}");
            assert_eq!(answer["result"]["isError"], true, "{event}");
            assert!(executed.is_empty(), "{tool}: {event}");
            assert!(panel.run.as_ref().is_none_or(|run| run.pending_reply.is_none()), "{event}");
        }
    }

    #[test]
    fn host_workspace_and_layout_approval_complete_only_the_original_http_call() {
        use crate::editor_test_support::{has, Harness};
        use egui::accesskit::Role;
        let path = Some(Path::new("owned-settings.json"));
        for tool in ["editor_workspace_save", "editor_workspace_apply", "editor_workspace_delete", "editor_layout_reset"] {
            let (mut panel, _agent, _) = active_panel_endpoint();
            let mut executed = Vec::new();
            let client = park_settings(&mut panel, &mut executed, tool);
            let mut harness = Harness::new();
            let output = harness.frame(Vec::new(), |ctx| panel.host_approval_window(ctx, path));
            assert!(has(&output, Role::Label, &format!("Tool: {tool}")));
            assert!(has(&output, Role::Label, if tool == "editor_layout_reset" {
                "Layout: Reset Layout (panel visibility, panel sizes and window positions)"
            } else { "Workspace: Modeling" }));
            for (id, target) in [(2, Some("timeline")), (3, None)] {
                let other = panel_http(&panel, id, target);
                let deadline = Instant::now() + WAIT;
                while !other.is_finished() && Instant::now() < deadline {
                    panel_frame(&mut panel, path, &mut executed);
                    std::thread::sleep(Duration::from_millis(5));
                }
                let answer = http_json(other.join().unwrap());
                assert_eq!(answer["id"], id);
                assert_eq!(answer["result"]["isError"], target.is_some());
                assert!(!client.is_finished());
                assert!(executed.is_empty());
            }
            harness.click(Role::Button, "Allow once", |ctx| panel.host_approval_window(ctx, path));
            panel_frame(&mut panel, path, &mut executed);
            let answer = http_json(client.join().unwrap());
            assert_eq!(answer["id"], 1);
            assert_eq!(answer["result"]["isError"], false);
            assert_eq!(executed, [json!(1)]);
            let second = park_settings(&mut panel, &mut executed, tool);
            harness.click(Role::Button, "Deny changes this turn", |ctx| panel.host_approval_window(ctx, path));
            panel_frame(&mut panel, path, &mut executed);
            assert_eq!(http_json(second.join().unwrap())["result"]["isError"], true);
            assert_eq!(executed, [json!(1)]);
        }
    }

    #[test]
    fn a_stale_panel_approval_cannot_be_reused_by_a_queued_second_call() {
        for path in [None, Some(Path::new("changed-settings.json"))] {
            let (mut panel, _agent, _) = active_panel_endpoint();
            let mut executed = Vec::new();
            let first = park_panel(&mut panel, &mut executed);
            let second = panel_http(&panel, 2, Some("timeline"));
            let deadline = Instant::now() + WAIT;
            while Instant::now() < deadline {
                panel_frame(&mut panel, path, &mut executed);
                if first.is_finished() && (second.is_finished() || panel.run.as_ref().unwrap().pending_reply.is_some()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(http_json(first.join().unwrap())["result"]["isError"], true);
            if path.is_some() {
                assert!(panel.run.as_ref().unwrap().pending_reply.is_some(), "the new destination needs its own decision");
                panel.cancel();
            }
            assert_eq!(http_json(second.join().unwrap())["result"]["isError"], path.is_some());
            assert_eq!(executed, if path.is_none() { vec![json!(2)] } else { Vec::new() });
        }
    }

    #[test]
    fn parked_document_file_calls_expire_without_executing() {
        for (tool, event) in ["save", "render", "depth.render", "new", "live2d.animation.create", "open", "import.psd", "import.kra", "import.iki", "import.model3", "import.inp", "import.folder", "editor.recovery.restore",
            "export.inp", "export.iki", "export.image", "export.frames", "export.video.start", "export.collect", "export.gltf", "depth.draw.export_png", "export.gif", "view.screenshot", "object.export_csv", "model.template.export", "motion3.export",
            "animation.onion", "live2d.cdi3.export", "live2d.physics3.export", "live2d.userdata3.export",
            "live2d.convert.inx", "texture.export", "portrait.generate"]
            .into_iter().flat_map(|tool|
            ["cancel", "done", "disconnect", "stop", "timeout", "edit", "draft", "replace"]
                .into_iter().map(move |event| (tool, event))) {
            let (mut panel, agent, prompt) = active_panel_endpoint();
            let mut agent = Some(agent);
            let mut document = ApprovalDocument { revision: 1, draft_dirty: false, path: None };
            let path = std::env::temp_dir().join("soul2d-host-approval-test-output");
            let (call, target) = match tool {
                "live2d.convert.inx" => (json!({"op":tool,"path":path}), ApprovalTarget::AnimatedInx {
                    output: path, animation: None, attachment: Some(("model.model3.json".into(), "asset".into(), 1)),
                }),
                "export.collect" | "depth.draw.export_png" => (json!({"op":tool,"dir":path}), ApprovalTarget::Output(path.clone())),
                "texture.export" => (json!({"op":tool,"directory":path}), ApprovalTarget::Output(path.clone())),
                "portrait.generate" => (json!({"op":tool,"output":path}), ApprovalTarget::Output(path.clone())),
                "export.frames" => (json!({"op":tool,"path":path}), ApprovalTarget::Outputs(vec![soul2d_core::normalize_target_path(&path).unwrap()])),
                "new" | "live2d.animation.create" => (json!({"op":tool}), ApprovalTarget::NewDocument),
                "editor.recovery.restore" => (json!({"op":tool,"id":"rust-recovery-test.inx"}), ApprovalTarget::Recovery(path)),
                "import.folder" => (json!({"op":tool,"path":std::env::temp_dir()}), ApprovalTarget::SourceDirectory(std::env::temp_dir())),
                "save" | "render" | "depth.render" | "export.inp" | "export.iki" | "export.image" | "export.video.start" | "export.gltf" | "export.gif" | "view.screenshot" |
                "object.export_csv" | "model.template.export" | "motion3.export" | "animation.onion" | "live2d.cdi3.export" |
                "live2d.physics3.export" | "live2d.userdata3.export" => (json!({"op":tool,"path":path}), ApprovalTarget::Output(soul2d_core::normalize_target_path(&path).unwrap())),
                _ => (json!({"op":tool,"path":path}), ApprovalTarget::SourceFile(path)),
            };
            let mut arguments = call.clone();arguments.as_object_mut().unwrap().remove("op");
            let client = approval_http(&panel, json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":tool.replace('.',"_"),"arguments":arguments}}));
            let mut executed = false;
            let mut frame = |panel: &mut AgentPanel<PipeWriter>, document: &ApprovalDocument| {
                panel.serve_mcp(None, &mut |message, approval| {
                    let result = match approval.guard(&call, Ok(target.clone()), Some(document.clone())) {
                        Ok(()) => { executed = true; json!({"isError":false}) },
                        Err(error) => json!({"isError":true,"content":[{"type":"text","text":error}]}),
                    };
                    RpcReply::plain(Some(json!({"jsonrpc":"2.0","id":message["id"],"result":result})))
                });
            };
            let deadline = Instant::now() + WAIT;
            while panel.run.as_ref().unwrap().pending_reply.is_none() && Instant::now() < deadline {
                frame(&mut panel, &document);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(panel.run.as_ref().unwrap().pending_reply.is_some(), "{tool}/{event}");
            match event {
                "cancel" => { panel.cancel(); },
                "done" => {
                    agent.as_mut().unwrap().send(json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn"}}));
                    pump_until(&mut panel, |panel| !panel.state().turn_active);
                }
                "disconnect" => { drop(agent.take());pump_until(&mut panel, |panel| panel.state().closed); }
                "stop" => panel.stop(),
                _ => {
                    let request = panel.run.as_mut().unwrap().host_approval.request.as_mut().unwrap();
                    request.decision = ApprovalDecision::AllowedOnce;
                    match event {
                        "timeout" => request.created = Instant::now() - HOST_APPROVAL_TIMEOUT,
                        "edit" => document.revision += 1,
                        "draft" => document.draft_dirty = true,
                        "replace" => document.path = Some(PathBuf::from("replacement.inx")),
                        _ => unreachable!(),
                    }
                    frame(&mut panel, &document);
                }
            }
            assert_eq!(http_json(client.join().unwrap())["result"]["isError"], true, "{tool}/{event}");
            assert!(!executed, "{tool}/{event}");
            assert!(panel.run.as_ref().is_none_or(|run| run.pending_reply.is_none()), "{tool}/{event}");
        }
    }

    #[test]
    fn a_recomputed_call_cannot_leave_an_unused_one_time_grant() {
        use crate::editor_test_support::Harness;
        use egui::accesskit::Role;
        let (mut panel, _agent, _) = active_panel_endpoint();
        let mut executed = Vec::new();
        let client = park_panel(&mut panel, &mut executed);
        let path = Some(Path::new("owned-settings.json"));
        Harness::new().click(Role::Button, "Allow once", |ctx| panel.host_approval_window(ctx, path));
        panel.serve_mcp(path, &mut |message, approval| {
            let error = approval.guard(&json!({"op":"editor.panel.set","panel":"timeline","visible":false}), Ok(ApprovalTarget::Settings(path.map(Path::to_owned))), None)
                .expect_err("a normalized target that changed cannot consume the grant");
            RpcReply::plain(Some(json!({"jsonrpc":"2.0","id":message["id"],"result":{"isError":true,"content":[{"type":"text","text":error}]}})))
        });
        assert_eq!(http_json(client.join().unwrap())["result"]["isError"], true);
        let run = panel.run.as_ref().unwrap();
        assert!(run.pending_reply.is_none() && run.host_approval.request.is_none());
        let again = park_panel(&mut panel, &mut executed);
        assert!(executed.is_empty());
        panel.cancel();
        assert_eq!(http_json(again.join().unwrap())["result"]["isError"], true);
    }

    #[test]
    fn an_approval_candidate_from_a_panicking_handler_is_not_installed() {
        let (mut panel, _agent, _) = active_panel_endpoint();
        let client = panel_http(&panel, 1, Some("outline"));
        let deadline = Instant::now() + WAIT;
        while !client.is_finished() && Instant::now() < deadline {
            panel.serve_mcp(Some(Path::new("owned-settings.json")), &mut |_, approval| {
                assert!(approval.guard(&json!({"op":"editor.panel.set","panel":"outline","visible":false}),
                    Ok(ApprovalTarget::Settings(Some(PathBuf::from("owned-settings.json")))), None).is_err());
                panic!("an error after staging must not leave a prompt or parked reply");
            });
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(client.join().unwrap().starts_with("HTTP/1.1 500"));
        let run = panel.run.as_ref().unwrap();
        assert!(run.pending_reply.is_none() && run.host_approval.request.is_none() && !run.host_approval.defer_current);
    }

    #[test]
    fn the_endpoint_rejects_a_wrong_token_and_serves_the_session_for_the_right_one() {
        let (client, _agent) = connect();
        let endpoint = McpEndpoint::bind().unwrap();
        let token = endpoint.token.clone();
        let port: u16 = endpoint.url().rsplit(':').next().unwrap().trim_end_matches("/mcp").parse().unwrap();
        let mut panel = no_launch_panel();
        panel.attach(client, None, Some(endpoint));
        let mut session = Session::new();
        let call = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ParamCommand_Add1DParameter","arguments":{"name":"Blink","min":0,"max":1}}}"#;

        let nothing_waiting = panel.serve_mcp(None, &mut |_, _| panic!("the session must not be touched without a connection"));
        assert_eq!(nothing_waiting, 0);

        for bad in [None, Some("wrong"), Some(token.to_ascii_uppercase().as_str().to_owned().as_str())] {
            let bad = bad.map(str::to_owned);
            let reply = serve_while(&mut panel, &mut session, move || http_post(port, bad.as_deref(), call));
            assert!(reply.starts_with("HTTP/1.1 401 Unauthorized"), "{reply}");
        }
        assert!(session.snapshot()["model"]["param"].as_array().is_none_or(|params| params.is_empty()), "a rejected call changed nothing");

        let right = token.clone();
        let reply = serve_while(&mut panel, &mut session, move || http_post(port, Some(&right), call));
        assert!(reply.starts_with("HTTP/1.1 200 OK"), "{reply}");
        assert!(reply.contains(r#""isError":false"#), "{reply}");
        assert_eq!(session.snapshot()["model"]["param"][0]["name"], "Blink");
    }

    // -------------------------------------------------------------------- headless egui frames

    fn frame(
        ctx: &egui::Context,
        panel: &mut AgentPanel<PipeWriter>,
        settings: &mut Settings,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 1600.0))),
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.show(ui, settings, &json!({}), None);
            });
        })
    }

    fn nodes(output: &egui::FullOutput) -> Vec<(egui::accesskit::NodeId, egui::accesskit::Node)> {
        output.platform_output.accesskit_update.clone().expect("accesskit is enabled").nodes
    }

    fn named(node: &egui::accesskit::Node) -> bool {
        node.label().is_some_and(|label| !label.is_empty()) || !node.labelled_by().is_empty()
    }

    fn texts(output: &egui::FullOutput) -> Vec<String> {
        nodes(output).iter().flat_map(|(_, node)| [node.label(), node.value()]).flatten().map(str::to_owned).collect()
    }

    #[test]
    fn a_disabled_panel_draws_only_the_opt_in_checkbox() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut panel = AgentPanel::new();
        let mut settings = Settings::empty();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 400.0))),
            ..Default::default()
        };
        let mut saved = true;
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| saved = panel.show(ui, &mut settings, &json!({}), None));
        });
        assert!(!saved);
        let controls: Vec<_> = nodes(&output)
            .into_iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::CheckBox)
            .collect();
        assert_eq!(controls.len(), 1);
        assert_eq!(controls[0].1.label(), Some("Enable coding agent (ACP)"));
        assert!(!texts(&output).iter().any(|text| text == "Start"), "no Start button while disabled");
        assert!(panel.run.is_none());
    }

    #[test]
    fn every_control_of_a_busy_panel_has_an_accessibility_name() {
        let (mut panel, mut agent) = panel_over_pipes();
        panel.set_prompt_for_test("go".to_string());
        panel.send(None);
        let session_new = agent.recv();
        agent.send(json!({"jsonrpc": "2.0", "id": session_new["id"], "result": {"sessionId": "s1"}}));
        pump_until(&mut panel, |panel| panel.status() == "Session ready");
        let _prompt = agent.recv();
        {
            let conversation = &mut panel.run.as_mut().unwrap().client.conversation;
            for update in [
                json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Thinking hard\nmore"}}),
                json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Answer text"}}),
                json!({"sessionUpdate": "tool_call", "toolCallId": "t9", "title": "Probe", "status": "in_progress",
                       "rawInput": {"q": 1}}),
                json!({"sessionUpdate": "error", "content": {"type": "text", "text": "it broke"}}),
                json!({"sessionUpdate": "plan", "entries": [{"content": "Do", "priority": "high", "status": "pending"}]}),
                json!({"sessionUpdate": "usage_update", "inputTokens": 3, "outputTokens": 4}),
            ] {
                conversation.apply_update(&update);
            }
            conversation.apply_permission_request(&json!({"jsonrpc": "2.0", "id": 5, "method": "session/request_permission",
                "params": {"reason": "Edit", "options": [{"optionId": "a", "name": "A very long option label here"}]}}));
        }
        panel.error = Some("something failed".to_string());

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut settings = Settings::empty();
        let output = frame(&ctx, &mut panel, &mut settings, Vec::new());
        use egui::accesskit::Role;
        let mut controls = 0;
        for (_, node) in nodes(&output) {
            if matches!(node.role(), Role::Button | Role::CheckBox | Role::ComboBox | Role::SpinButton | Role::TextInput) {
                controls += 1;
                assert!(named(&node), "unlabelled {:?} control {:?}", node.role(), node.value());
            }
        }
        assert!(controls >= 9, "only {controls} controls drawn");
        let texts = texts(&output);
        for expected in [
            "Enable coding agent (ACP)", "Command", "Working Dir (optional)", "Start", "Stop", "New session",
            "Status: Session ready", "Usage: in 3, out 4", "Error: something failed", "Plan", "1. [high] Do (pending)",
            "Permission requested: Edit", "A very long opt...", "Deny", "User message:", "Send", "Cancel", "Answer text",
            "tool: Probe (in_progress)",
        ] {
            assert!(texts.iter().any(|text| text.contains(expected)), "missing {expected:?} in {texts:?}");
        }
    }

    #[test]
    fn editing_a_settings_field_reports_a_save_when_the_field_loses_focus() {
        let (mut panel, _agent) = panel_over_pipes();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut settings = Settings::empty();
        settings.set("ACP.Command", "agent".to_string()).unwrap();
        let laid_out = frame(&ctx, &mut panel, &mut settings, Vec::new());
        let (_, field) = nodes(&laid_out)
            .into_iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::TextInput && node.value() == Some("agent"))
            .expect("the command field");
        let bounds = field.bounds().expect("bounds");
        let at = egui::pos2(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32);
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut panel, &mut settings, vec![egui::Event::PointerMoved(at), click(true), click(false)]);
        frame(&ctx, &mut panel, &mut settings, vec![egui::Event::Text("x".into())]);
        assert_eq!(settings.get::<String>("ACP.Command").unwrap(), "agentx");
        assert!(panel.settings_dirty);
        let away = egui::pos2(at.x, 1500.0);
        let mut saved = false;
        for events in [vec![egui::Event::PointerMoved(away)], vec![
            egui::Event::PointerButton { pos: away, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
            egui::Event::PointerButton { pos: away, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
        ]] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 1600.0))),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| saved |= panel.show(ui, &mut settings, &json!({}), None));
            });
        }
        assert!(saved, "leaving the field must ask the caller to save");
        assert!(!panel.settings_dirty);
    }
}
