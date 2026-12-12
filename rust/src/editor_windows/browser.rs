//! Retained Browser operations use the same palette, tickets and typed native actions.
//! A prepared MCP tool goes directly to the original transport with its own authority.
use super::{
    action_entries, filter_entries, flip_content, validate_arguments, BrowserAction, BrowserLocalView,
    BrowserReplyTarget, BrowserTimeline, CapturedBrowserAction, CapturedBrowserOperation, EntryKind, FlipContentPage,
    InputRefusal, NativeBrowserRequest, ObjectDiscardDocument, Palette, PaletteList, Windows,
};
use eframe::egui;
use serde_json::{json, Value};
use soul2d_core::editor_controller::{
    browser::{self, Operation},
    EditorController,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BrowserTarget {
    pub(crate) identity: String,
    pub(crate) operation: Operation,
    action: Option<CapturedBrowserAction>,
}

impl BrowserTarget {
    pub(crate) fn review(&self) -> &'static str {
        match &self.operation {
            Operation::Read{..} => "Read one explicit page from the selected Browser section. Text, arguments and results can contain private project data.",
            Operation::Refresh => "Refresh the retained tool catalogue.",
            Operation::Close => "Close the captured Command Browser and discard its search, arguments and result.",
            Operation::Search(_) => "Replace Search. Changing the filter can select another row and replace its arguments.",
            Operation::Select(_) => "Select a visible row. Changing selection replaces its arguments and result.",
            Operation::Arguments(_) => "Replace the selected tool's literal argument draft, including empty or invalid JSON.",
            Operation::Run(_) => match &self.action {
                Some(CapturedBrowserAction::Save(_)) => "Save the current project to the captured file.",
                Some(CapturedBrowserAction::New) => "Request a new project. Unsaved changes retain the native confirmation step.",
                Some(CapturedBrowserAction::OpenPrompt | CapturedBrowserAction::SaveAsPrompt) => "Open a path dialog. Choosing the file is separate.",
                Some(CapturedBrowserAction::Node(_)) => "Operate on the captured node selection and clipboard.",
                Some(CapturedBrowserAction::KeyAll{..} | CapturedBrowserAction::UnkeyAll(_)) => "Edit keys in the captured timeline at the captured frame.",
                Some(CapturedBrowserAction::Undo(_) | CapturedBrowserAction::Redo(_)) => "Move to the adjacent captured history state.",
                _ => "Run the requested native command if still available.",
            },
        }
    }

    pub(crate) fn destination(&self) -> Option<&str> {
        if let Some(CapturedBrowserAction::Save(path)) = &self.action {
            Some(path)
        } else {
            None
        }
    }
}

impl Palette {
    fn entries(&self) -> Vec<super::Entry> {
        let mut entries = action_entries();
        entries.extend(self.tools.iter().cloned());
        entries
    }

    fn visible(&self, id: &str) -> bool {
        filter_entries(&self.entries(), &self.query).into_iter().any(|entry| entry.id == id)
    }

    /// A remote edit retires the field's IME owner. Keep its text undo history and clamp the old cursor.
    fn replace_text(&mut self, ctx: &egui::Context, search: bool, text: &str) {
        let (field, view) =
            if search { (&mut self.query, &mut self.search_view) } else { (&mut self.args, &mut self.args_view) };
        let before = std::mem::replace(field, text.to_owned());
        super::replace_text_view(ctx, view, before, text);
        if search {
            self.focus = false;
            let entries = self.entries();
            let found = filter_entries(&entries, &self.query);
            if !found.iter().any(|e| Some(&e.id) == self.chosen.as_ref()) {
                if let Some(entry) = found.first() {
                    self.choose(entry);
                }
            }
        } else {
            self.args_error = None;
        }
    }
}

impl Windows {
    pub(crate) fn browser_identity(&self) -> Option<String> {
        if matches!(self.browser_view, BrowserLocalView::Exhausted) || self.palette.as_ref()?.owner.is_none() {
            return None;
        }
        self.browser_requests.identity("browser", &[self.current_browser_view(), self.browser_content])
    }

    pub(crate) fn browser_view_state(&self) -> Value {
        let mut state = json!({"identity":self.browser_identity(),"open":self.palette.is_some()});
        if let Some(p) = &self.palette {
            state["catalogue"] = json!(match p.listing {
                PaletteList::Needed => "needed",
                PaletteList::Pending { .. } => "loading",
                PaletteList::Ready => "ready",
                PaletteList::Failed(_) => "failed",
            });
            state["running"] = json!(p.running());
        }
        state
    }

    fn require_browser(&self, identity: &str) -> Result<&Palette, InputRefusal> {
        let palette = self.palette.as_ref().ok_or(InputRefusal::Unavailable)?;
        if self.browser_identity().ok_or(InputRefusal::IdentityUnavailable)? != identity {
            return Err(InputRefusal::StaleInput);
        }
        Ok(palette)
    }

    pub(crate) fn check_browser_target(&self, target: &BrowserTarget) -> Result<(), InputRefusal> {
        self.require_browser(&target.identity).map(|_| ())
    }

    pub(crate) fn capture_browser_target(
        &self,
        request: browser::Request,
        controller: &EditorController,
        keys: &[Option<BrowserTimeline>; 2],
    ) -> Result<BrowserTarget, InputRefusal> {
        self.require_browser(&request.identity)?;
        // Keep disabled or privately invalid targets indistinguishable until original-call approval.
        let action = if let Operation::Run(id) = &request.operation {
            BrowserAction::from_id(id).and_then(|action| {
                CapturedBrowserAction::capture_from(
                    action,
                    controller.snapshot(),
                    controller.project_path(),
                    &|node| controller.prepare_node_clipboard(node),
                    keys,
                    &|| controller.capture_key_values(),
                )
                .ok()
            })
        } else {
            None
        };
        Ok(BrowserTarget { identity: request.identity, operation: request.operation, action })
    }

    pub(crate) fn browser_page(&self, target: &BrowserTarget, revision: u64) -> Result<FlipContentPage, String> {
        let Operation::Read { section, offset, max_bytes } = &target.operation else {
            return Err("expected Browser read".into());
        };
        let p = self.require_browser(&target.identity).map_err(|e| e.state())?;
        let page = |value: &Value| {
            flip_content::slice(value, *offset, *max_bytes)
                .map_err(|_| "invalid Browser page offset or length".to_owned())
        };
        match section.as_str() {
            "search" => page(&json!({"text":p.query})),
            "arguments" => page(&json!({"id":p.chosen,"text":p.args,"error":p.args_error})),
            "result" => {
                let result = p.outcome().map(|r| json!({"ok":r.ok,"text":r.text}));
                page(
                    &json!({"id":p.chosen,"result":result,"argumentError":p.args_error,"catalogueError":p.list_error()}),
                )
            }
            "catalogue" => {
                let entries = p.entries();
                let rows = filter_entries(&entries, &p.query)
                    .into_iter()
                    .map(|entry| {
                        json!({"id":entry.id,"label":entry.label,"category":entry.category,
                        "kind":if matches!(&entry.kind,EntryKind::Action){"command"}else{"tool"}})
                    })
                    .collect::<Vec<_>>();
                page(&json!({"items":rows}))
            }
            "selection" => {
                let selected = self.browser_input().and_then(|input| input.entry).map(|entry| {
                    let visible = p.visible(&entry.id);
                    let (kind, schema) = match entry.kind {
                        EntryKind::Action => ("command", Value::Null),
                        EntryKind::Tool(schema) => ("tool", schema),
                    };
                    json!({"id":entry.id,"label":entry.label,"description":entry.description,
                        "kind":kind,"schema":schema,"visible":visible})
                });
                page(&json!({"selected":selected}))
            }
            "prepared" => {
                if p.running() {
                    return Err("Browser is busy".into());
                }
                let input = self.browser_input().ok_or("Browser is closed")?;
                let entry = input.entry.filter(|e| p.visible(&e.id)).ok_or("select a visible Browser entry")?;
                let value = match entry.kind {
                    EntryKind::Action => {
                        let (name, effect) = browser::route(&entry.id).ok_or("unknown Browser command")?;
                        json!({"name":name,"effect":effect,"arguments":{"id":entry.id,
                            "expectedRevision":revision,"expectedViewIdentity":target.identity}})
                    }
                    EntryKind::Tool(schema) => {
                        let args = validate_arguments(&input.args, &schema)?;
                        browser::prepare_tool(&entry.id, args)?
                    }
                };
                page(&value)
            }
            _ => Err("unknown Browser content".into()),
        }
    }

    /// Only captured native actions enter the native dispatcher. There is deliberately no
    /// arbitrary nested tools/call here. A prepared tool is sent by the client in its own call.
    pub(crate) fn browser_command(
        &mut self,
        ctx: &egui::Context,
        target: &BrowserTarget,
        document: &ObjectDiscardDocument,
    ) -> Result<Option<NativeBrowserRequest>, InputRefusal> {
        let p = self.require_browser(&target.identity)?;
        if p.running() || matches!(p.listing, PaletteList::Pending { .. }) {
            return Err(InputRefusal::Unavailable);
        }
        let request = match &target.operation {
            Operation::Read { .. } => return Err(InputRefusal::Unavailable),
            Operation::Refresh => {
                let ticket = self.begin_browser_list().ok_or(InputRefusal::IdentityUnavailable)?;
                (BrowserReplyTarget::List(ticket), CapturedBrowserOperation::List, None)
            }
            Operation::Run(id) => {
                if p.chosen.as_deref() != Some(id) || !p.visible(id) {
                    return Err(InputRefusal::Unavailable);
                }
                let Some(action) = target.action.clone() else {
                    return Err(InputRefusal::Unavailable);
                };
                let input = self.browser_input().ok_or(InputRefusal::StaleInput)?;
                let ticket = self.begin_browser_call().ok_or(InputRefusal::IdentityUnavailable)?;
                (BrowserReplyTarget::Call(ticket), CapturedBrowserOperation::Action(action), Some(input))
            }
            Operation::Close => {
                let ticket = self.begin_browser_call().ok_or(InputRefusal::IdentityUnavailable)?;
                (BrowserReplyTarget::Call(ticket), CapturedBrowserOperation::Close, None)
            }
            edit => {
                let p = self.palette.as_mut().ok_or(InputRefusal::Unavailable)?;
                match edit {
                    Operation::Search(text) => p.replace_text(ctx, true, text),
                    Operation::Select(id) => {
                        let entries = p.entries();
                        let entry = filter_entries(&entries, &p.query)
                            .into_iter()
                            .find(|e| &e.id == id)
                            .ok_or(InputRefusal::Unavailable)?;
                        p.choose(entry);
                    }
                    Operation::Arguments(text) => {
                        if !p.chosen.as_ref().is_some_and(|id| p.visible(id) && p.tools.iter().any(|e| &e.id == id)) {
                            return Err(InputRefusal::Unavailable);
                        }
                        p.replace_text(ctx, false, text);
                    }
                    _ => return Err(InputRefusal::Unavailable),
                }
                p.changed = false;
                self.advance_browser_content();
                return Ok(None);
            }
        };
        let view = self.current_browser_view().ok_or(InputRefusal::IdentityUnavailable)?;
        Ok(Some(NativeBrowserRequest {
            target: request.0,
            view,
            document: document.clone(),
            input: request.2,
            operation: request.1,
        }))
    }

    pub(super) fn advance_browser_content(&mut self) {
        self.browser_content = self.browser_requests.try_next();
    }
}
