//! What a client of the running editor needs beyond the `editor.*` requests of `EditorView::handle`: the dialog
//! that waits for an answer, the code behind each refusal, and the listener.

use super::*;
use crate::editor_host::{self, EditorHost, Launch};
use crate::editor_stdio::Aside;
use soul2d_core::api_error::ApiError;
use soul2d_core::caller::Caller;
use soul2d_core::events::HostState;
use soul2d_core::http_front::Incoming;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Write};
use std::sync::Arc;

/// Client requests may use this much of a frame.
pub(super) const FRAME_BUDGET: Duration = Duration::from_millis(12);
/// How long the exit waits for the answer that caused it to reach its client.
const LAST_REPLY: Duration = Duration::from_secs(2);

/// Gives every dialog that opens its own identity.
#[derive(Default)]
pub(super) struct DialogWatch {
    open: Option<String>,
    opened: u64,
}

impl DialogWatch {
    fn identity(&mut self, key: Option<&str>) -> u64 {
        if key.is_some() && self.open.as_deref() != key {
            self.opened += 1;
        }
        self.open = key.map(str::to_owned);
        self.opened
    }
}

/// How the window is reached. One value per editor, set up before the first frame.
pub(super) struct Hosting {
    pub(super) launch: Launch,
    pub(super) aside: Aside,
    /// Makes the window run a frame.
    pub(super) wake: Arc<dyn Fn() + Send + Sync>,
    /// Delivery of the answer that closed the editor.
    last_reply: Option<Receiver<Result<(), String>>>,
}

impl Hosting {
    pub(super) fn new(launch: Launch, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self { launch, aside: Aside::default(), wake, last_reply: None }
    }
}

impl EditorView<'_> {
    /// `dialog` of the editor state: the dialog that waits for an answer, or null.
    pub(super) fn dialog(&mut self, controller: &EditorController) -> Value {
        let (kind, key, mut dialog) = if crate::editor_windows::chooser_open(self.ctx) {
            ("system", String::new(), json!({"message": "A file chooser of the operating system is open", "answers": [],
                "needsPath": false, "action": "choose"}))
        } else if let Some(state) = self.unsaved {
            let action = pending_action_kind(&state.action);
            let message = if state.dialog.message.is_empty() {
                "The document has unsaved changes. Save them, discard them, or cancel the action."
            } else {
                &state.dialog.message
            };
            ("unsaved", action.to_owned(), json!({"message": message, "answers": ["save", "discard", "cancel"],
                "needsPath": controller.project_path().is_none(), "action": action}))
        } else if let Some(prompt) = &self.tools.prompt {
            let name = Path::new(&prompt.project).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            ("restorePrompt", prompt.project.clone(), json!({"message": format!("Soul2D closed unexpectedly while editing {name}. \
                Restore the newest of {} autosaves, or cancel. Only the person at the editor can discard them.", prompt.backups),
                "answers": ["restore", "cancel"], "needsPath": false, "action": "open"}))
        } else if let Some(confirmation) = self.can3_delete.as_ref() {
            let (what, name) = match confirmation {
                Can3DeleteConfirmation::Scene(pending) => ("scene", &pending.scene_name),
                Can3DeleteConfirmation::Track(pending) => ("track", &pending.track_name),
                Can3DeleteConfirmation::Curve(pending) => ("curve", &pending.curve_id),
            };
            ("can3Delete", confirmation.request().to_string(), json!({"message": format!("Delete the CAN3 {what} {name}? Undo is available."),
                "answers": ["confirm", "cancel"], "needsPath": false, "action": what}))
        } else if let Some(prompt) = self.windows.path_prompt() {
            let (purpose, message) = prompt.describe();
            ("path", message.to_owned(), json!({"message": message, "answers": ["accept", "cancel"], "needsPath": true,
                "action": purpose, "purpose": purpose}))
        } else {
            self.dialogs.identity(None);
            return Value::Null;
        };
        let opened = self.dialogs.identity(Some(&format!("{kind} {key}")));
        dialog["identity"] = json!(format!("{kind}:{opened}"));
        dialog["kind"] = json!(kind);
        dialog
    }

    /// The code and the details behind a refusal of the window, which its message stands for.
    fn window_error(&mut self, controller: &EditorController, message: &str) -> Option<ApiError> {
        let code = match message {
            DIALOG_PENDING_MESSAGE => {
                let dialog = self.dialog(controller);
                if !dialog.is_null() {
                    return Some(ApiError::with_details("dialog_open", message, json!({"dialog": dialog})));
                }
                // A shortcut is being recorded, or typed MCP settings are not applied yet.
                "draft_open"
            }
            DRAFT_BLOCKS_MESSAGE => "draft_open",
            CLOSING_MESSAGE | VIEWPORT_DRAG_MESSAGE => "busy",
            ANSWER_IS_PERSONAL => "person_only",
            "The host denied protected changes for this prompt" | "The destination or document changed; request the operation again" =>
                "approval_denied",
            _ if message.starts_with("ACP protected operations ") => "approval_required",
            _ if message.contains("needs human review") => "person_only",
            _ if message.starts_with("there is no recovery snapshot ") => "not_found",
            _ if message.starts_with("tool ") && message.contains(" is not offered in ") => "invalid_argument",
            _ if message.contains("already pending") || message.contains("request is pending")
                || message == "The host is reviewing another operation" => "busy",
            _ if message.starts_with("Quit refused: stop ") || message.ends_with(" still runs") => "busy",
            _ if message.starts_with("Quit refused: ") => "draft_open",
            _ if message.ends_with("document revision changed") || message.ends_with("stale_document") => "revision_conflict",
            _ if ["stale_input", "stale_target", "stale_draft"].iter().any(|end| message.ends_with(end)) => "identity_conflict",
            _ if self.drafts(controller).iter().any(|draft| draft.dirty && draft.refusal == message) => "draft_open",
            _ => return None,
        };
        Some(ApiError::new(code, message))
    }

    /// Gives a refused `tools/call` its `structuredContent.error`. `refusal` is what the window refused it with.
    pub(super) fn explain(&mut self, controller: &mut EditorController, response: &mut Option<Value>, refusal: Option<ApiError>) {
        let Some(result) = response.as_mut().and_then(|response| response.get_mut("result"))
            .filter(|result| result["isError"] == true) else { return };
        let Some(message) = result["content"][0]["text"].as_str().map(str::to_owned) else { return };
        let error = refusal.filter(|error| error.message == message).or_else(|| controller.refused(&message))
            .or_else(|| self.window_error(controller, &message));
        let known = result.get("structuredContent").is_some_and(|content| content["error"].is_object());
        if error.is_some() || !known {
            *result = error.unwrap_or_else(|| controller.failure(message)).tool_result();
        }
        if result["structuredContent"]["error"]["code"] == "draft_open" {
            result["structuredContent"]["error"]["details"] = json!({"drafts": self.draft_state(controller)});
        }
    }

    /// What the menus do after `call` opened or saved a document, and what a client learns that a person sees in a
    /// dialog.
    pub(super) fn after_file_call(&mut self, controller: &EditorController, call: &Value, response: Option<&mut Value>) {
        let store_path = self.tools.store_path.as_deref();
        crate::editor_windows::note_saved(call, controller.project_path(), &mut self.tools.store, store_path);
        let Some(project) = controller.project_path().filter(|_| call["op"] == "open") else { return };
        if let Some(path) = project.to_str() {
            crate::editor_windows::note_opened(path, &mut self.tools.store, store_path);
        }
        let newer = self.tools.config_dir.as_deref().map(|dir| autosave::newer_than_project(dir, project)).unwrap_or_default();
        let Some(result) = response.map(|response| &mut response["result"]).filter(|_| !newer.is_empty()) else { return };
        if result["structuredContent"].is_object() {
            result["structuredContent"]["backups"] = newer.iter()
                .map(|item| json!({"id": item.id, "savedAt": autosave::saved_at(item.stamp)})).collect();
            // The text of a long answer only says where the JSON is.
            if result["content"][0]["text"].as_str().is_some_and(|text| text.starts_with('{')) {
                result["content"][0]["text"] = json!(result["structuredContent"].to_string());
            }
        }
    }

    /// The keys of the editor state that a client needs to reach this window and to answer it.
    pub(super) fn host_state(&mut self, controller: &EditorController, state: &mut Value) {
        state["dialog"] = self.dialog(controller);
        state["nodeTree"] = self.node_tree_state();
        state["formEdit"] = json!(*self.form_edit);
        state["windows"]["settings"] = self.windows.settings_state();
        state["recentProjects"] = json!(crate::editor_windows::recent_state(&self.tools.store));
        state["mcp"] = self.mcp_server.as_ref().map_or_else(|| json!({"running": false, "url": null, "auth": null,
            "hostFile": null, "error": self.mcp_error}), EditorHost::state);
        state["studio"] = json!({"running": controller.studio().running()});
        let frame = f64::from(self.ctx.input(|input| input.stable_dt));
        state["performance"] = json!({"frameMs": frame * 1000.0, "fps": 1.0 / frame.max(f64::EPSILON)});
    }

    pub(super) fn autosave_list(&self) -> Result<Value, String> {
        let dir = self.tools.config_dir.as_deref().ok_or("autosaves are unavailable: no settings directory")?;
        let items: Vec<Value> = autosave::list_all(dir)?.iter().map(|item| json!({"id": item.id, "project": item.project,
            "savedAt": autosave::saved_at(item.stamp), "bytes": item.bytes})).collect();
        Ok(json!({"items": items}))
    }

    pub(super) fn restore_autosave(&mut self, controller: &mut EditorController, call: &Value,
        browser_scope: &mut BrowserDispatchScope) -> Result<(), String> {
        if let Some(reason) = self.replacement_refusal(controller) { return Err(reason); }
        let item = autosave_named(self.tools.config_dir.as_deref(), call["id"].as_str().unwrap_or_default())?;
        let backup = item.path.to_str().ok_or("backup path is not valid UTF-8")?;
        controller.replace_document(&json!({"op": "open", "path": backup, "as": item.project}), call)?;
        self.after_document_replaced(&browser_document(controller), browser_scope);
        crate::editor_windows::note_opened(&item.project, &mut self.tools.store, self.tools.store_path.as_deref());
        *self.file_path = item.project;
        Ok(())
    }

    pub(super) fn delete_recovery(&mut self, call: &Value) -> Result<Value, String> {
        self.refuse_under_a_dialog()?;
        let dir = self.tools.config_dir.clone().ok_or("recovery snapshots are unavailable: no settings directory")?;
        let snapshots = self.recovery_snapshots()?;
        let path = autosave::recovery_named(&snapshots, call["id"].as_str().unwrap_or_default())?;
        if autosave::recovery_identity(path).as_deref() != call["expectedIdentity"].as_str() {
            return Err("Recovery delete refused: stale_target".into());
        }
        if autosave::recovery_in_use(path) {
            return Err("Recovery delete refused: the editor that writes this snapshot still runs".into());
        }
        autosave::delete_recovery(&dir, path).map_err(|_| "the recovery snapshot could not be deleted")?;
        self.recovery_offer.retain(|offered| offered != path);
        Ok(json!({"deleted": call["id"]}))
    }
}

pub(super) fn autosave_named(config_dir: Option<&Path>, id: &str) -> Result<autosave::Listed, String> {
    let dir = config_dir.ok_or("autosaves are unavailable: no settings directory")?;
    // An id is only compared with the listing, so no caller text becomes a path.
    autosave::list_all(dir)?.into_iter().find(|item| item.id == id).ok_or_else(|| "the autosave was not found".to_owned())
}

pub(super) const ANSWER_IS_PERSONAL: &str =
    "A dialog of the editor is answered by the person at the editor, not by its coding agent";

impl EditorApp {
    /// One message of an external client. A dialog's answer runs what the dialog's button runs, which needs the
    /// whole editor; the view answers everything else.
    pub(super) fn answer_client(&mut self, ctx: &egui::Context, message: &Value) -> RpcReply {
        self.sync_panel_drafts();
        let call = EditorController::editor_call(message).and_then(Result::ok);
        if let Some(call) = call.as_ref().filter(|call| call["op"] == "editor.coding_agent.read") {
            return RpcReply::plain(EditorController::editor_reply(message, Ok(self.agent.read(call))));
        }
        let Some(call) = call.filter(|call| call["op"] == "editor.dialog.answer") else {
            return editor_view!(self, ctx).mcp(&mut self.controller, message, McpOrigin::Client);
        };
        self.remote_quit.cancel("new_operation");
        let caller = self.controller.set_caller(Caller::default());
        let outcome = self.answer_dialog(ctx, &call);
        self.controller.set_caller(caller);
        let mut refusal = None;
        let outcome = outcome.map_err(|error| {
            let message = error.message.clone();
            // `operation_failed` is a refusal of what the button ran, which `explain` may know better.
            refusal = Some(error).filter(|error| error.code != "operation_failed");
            message
        });
        let mut response = EditorController::editor_reply(message, outcome);
        editor_view!(self, ctx).explain(&mut self.controller, &mut response, refusal);
        if self.closing {
            let (sender, receipt) = sync_channel(1);
            self.hosting.last_reply = Some(receipt);
            return RpcReply::tracked(message, response, sender);
        }
        RpcReply::plain(response)
    }

    fn answer_dialog(&mut self, ctx: &egui::Context, call: &Value) -> Result<Value, ApiError> {
        let dialog = editor_view!(self, ctx).dialog(&self.controller);
        let invalid = |message: String| Err(ApiError::new("invalid_argument", message));
        if dialog["identity"] != call["expectedDialogIdentity"] {
            return Err(ApiError::with_details("identity_conflict", "That dialog is not open", json!({"dialog": dialog})));
        }
        let (kind, answer) = (dialog["kind"].as_str().unwrap_or_default(), call["answer"].as_str().unwrap_or_default());
        let answers: Vec<&str> = dialog["answers"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if answers.is_empty() {
            return Err(ApiError::new("person_only", "Only the person at the editor can close this dialog"));
        }
        if (kind, answer) == ("restorePrompt", "discard") {
            return Err(ApiError::new("person_only", "Only the person at the editor can discard autosaves. cancel keeps them."));
        }
        if !answers.contains(&answer) {
            return invalid(format!("This dialog takes {}", answers.join(", ")));
        }
        let revision = &self.controller.snapshot()["revision"];
        match &call["expectedRevision"] {
            Value::Null if matches!((kind, answer), ("unsaved", "discard") | (_, "confirm")) =>
                return invalid(format!("{answer} needs expectedRevision")),
            Value::Null => {}
            expected if !expected.is_u64() => return invalid("expectedRevision must be an unsigned integer".into()),
            expected if expected != revision => return Err(ApiError::with_details("revision_conflict",
                "The document changed since the dialog was read", json!({"expected": expected, "actual": revision}))),
            _ => {}
        }
        let path = call["path"].as_str();
        if path.is_none() && (answer == "accept" || answer == "save" && dialog["needsPath"] == true) {
            return invalid(format!("{answer} needs path"));
        }
        self.notice.clear();
        let outcome = match (kind, answer) {
            ("unsaved", _) => {
                if let (Some(path), Some(state)) = (path, self.unsaved.as_mut()) {
                    state.dialog.path = path.to_owned();
                }
                self.resolve_unsaved(match answer { "save" => Choice::Save, "discard" => Choice::DontSave, _ => Choice::Cancel })
            }
            ("restorePrompt", _) =>
                self.resolve_prompt(if answer == "restore" { PromptChoice::Restore } else { PromptChoice::Cancel }),
            ("can3Delete", "confirm") => {
                let stale = self.can3_delete.as_ref().is_some_and(|pending| pending.expected_revision() != revision.as_u64());
                if stale {
                    return Err(ApiError::new("revision_conflict", "CAN3 changed; cancel and review the deletion again"));
                }
                if self.controller.draft_dirty() {
                    return Err(ApiError::new("draft_open", "Apply or discard the open anchor draft before deleting."));
                }
                self.can3_delete.take().map_or(BrowserActionResult::Succeeded, |pending| self.command_in(pending.request(), None))
            }
            ("can3Delete", _) => { self.can3_delete = None; BrowserActionResult::Succeeded }
            _ => {
                let selected = self.controller.selected_node();
                match self.windows.answer_path_prompt(path.filter(|_| answer == "accept"), &self.tools.store, selected) {
                    Some(request) => self.accept_path(ctx, request),
                    None => BrowserActionResult::Succeeded,
                }
            }
        };
        if outcome != BrowserActionResult::Succeeded && outcome != BrowserActionResult::PromptOpened {
            let kept = self.unsaved.as_ref().map(|state| &state.dialog.message).filter(|_| answer == "save");
            let message = match kept {
                Some(message) => message.clone(),
                None if self.notice.is_empty() => self.controller.status().to_owned(),
                None => self.notice.clone(),
            };
            return Err(ApiError::new("operation_failed", message));
        }
        Ok(json!({"answered": true, "dialog": editor_view!(self, ctx).dialog(&self.controller)}))
    }

    /// Runs what the path prompt asks for, as `apply_window_request` does, and says how it went.
    fn accept_path(&mut self, ctx: &egui::Context, request: crate::editor_windows::Request) -> BrowserActionResult {
        use crate::editor_windows::Request;
        match request {
            Request::Open(path) => self.guard_replace_in(PendingAction::Open(path), None),
            Request::SaveAs(path) => {
                self.file_path = path.clone();
                self.command_in(json!({"op": "save", "path": path}), None)
            }
            Request::Core(request) => self.command_in(request, None),
            Request::Mcp(_, call) => {
                let response = editor_view!(self, ctx).mcp(&mut self.controller, &call, McpOrigin::Internal).into_message();
                let result = response.unwrap_or_default()["result"].take();
                self.notice = result["content"][0]["text"].as_str().filter(|_| result["isError"] == true)
                    .unwrap_or_default().to_owned();
                if result["isError"] == false { BrowserActionResult::Succeeded } else { BrowserActionResult::TargetFailed }
            }
            request => {
                self.apply_window_request(ctx, request);
                if self.notice.is_empty() { BrowserActionResult::Succeeded } else { BrowserActionResult::TargetFailed }
            }
        }
    }

    /// Runs `message` for `caller` and reports the state it leads to.
    pub(super) fn serve_client(&mut self, ctx: &egui::Context, message: &Value, caller: Caller) -> RpcReply {
        let caller = editor_host::with_profile(caller, self.hosting.launch.tools);
        let client = caller.client.clone();
        let revision = self.controller.snapshot()["revision"].clone();
        let previous = self.controller.set_caller(caller);
        let reply = self.answer_client(ctx, message);
        self.controller.set_caller(previous);
        if self.controller.snapshot()["revision"] != revision {
            self.notice.clear();
        }
        let op = message["params"]["name"].as_str().filter(|_| message["method"] == "tools/call").unwrap_or_default();
        self.observe(ctx, op, &client);
        reply
    }

    /// Answers the HTTP clients that wait, for as long as the frame allows.
    pub(super) fn serve_mcp(&mut self, ctx: &egui::Context) {
        let started = Instant::now();
        while let Some(Incoming { message, caller, reply }) = self.mcp_server.as_ref().and_then(EditorHost::next) {
            if !reply.cancelled() {
                reply.send(self.serve_client(ctx, &message, caller));
            }
            if started.elapsed() >= FRAME_BUDGET {
                ctx.request_repaint();
                return;
            }
        }
    }

    /// Tells the clients that wait for a change what this frame or `op` of `client` left behind.
    pub(super) fn observe(&mut self, ctx: &egui::Context, op: &str, client: &str) {
        let dialog = editor_view!(self, ctx).dialog(&self.controller);
        let mut selection = DefaultHasher::new();
        self.controller.selected_nodes().hash(&mut selection);
        self.parameters.armed.hash(&mut selection);
        self.mesh_tools.selection().hash(&mut selection);
        let drafts = self.drafts().iter().filter(|draft| draft.dirty).map(|draft| draft.panel.to_owned()).collect();
        let running = |running: bool| if running { "running" } else { "idle" }.to_owned();
        self.hosting.aside.events.observe(HostState {
            selection: selection.finish(),
            playing: self.controller.playing(),
            dialog: dialog["identity"].as_str().map(str::to_owned),
            drafts,
            jobs: vec![("video".into(), running(self.tools.video_job.is_some())),
                ("deform".into(), running(self.controller.snapshot()["deformPending"] == true))],
            studio: self.controller.studio().running().then(|| "running".into()),
            op: op.to_owned(),
            client: client.to_owned(),
            ..self.controller.host_state()
        });
        if let Some(host) = &mut self.mcp_server {
            let title = self.controller.project_path().and_then(Path::file_name).and_then(|name| name.to_str());
            host.set_title(title.unwrap_or_default());
        }
    }

    /// Starts, restarts or stops the listener: from the command line of this run, else from the `MCP.*` settings.
    pub(super) fn apply_mcp(&mut self) {
        self.mcp_server = None;
        self.mcp_error = None;
        let settings = self.hosting.launch.listen.clone().unwrap_or_else(|| McpSettings::load(&self.tools.store));
        if !settings.enabled {
            return;
        }
        let configured = std::env::var(mcp_listener::ENV_BEARER).ok();
        let Hosting { launch, aside, wake, .. } = &self.hosting;
        match EditorHost::start(&settings, configured, launch, aside.events.clone(), aside.studio.clone(), wake.clone()) {
            Ok(server) => self.mcp_server = Some(server),
            Err(error) => {
                let _ = writeln!(io::stderr(), "soul2d-editor: {error}");
                self.mcp_error = Some(error);
            }
        }
    }

    /// Why the listener is not running although it should.
    pub fn mcp_error(&self) -> Option<&str> {
        self.mcp_error.as_deref()
    }

    /// The exit: the answer that closed the editor leaves first, then nobody finds or reaches this host any more.
    pub(super) fn close_hosts(&mut self) {
        if let Some(receipt) = self.hosting.last_reply.take() {
            let _ = receipt.recv_timeout(LAST_REPLY);
        }
        self.mcp_server = None;
    }
}
