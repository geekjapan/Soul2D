use std::sync::Arc;

use serde_json::{json, Value};

use crate::api_error::{classify, ApiError};
use crate::caller::Caller;
use crate::Session;

pub mod browser;

pub const FILE_OP_BLOCKED_MESSAGE: &str = "Apply or discard the draft before file operations";
pub const UNSAVED_REPLACEMENT_MESSAGE: &str =
    "The document has unsaved changes. Save it, or pass discardUnsaved:true with expectedRevision";
pub const RESELECT_BLOCKED_MESSAGE: &str =
    "Apply or discard the draft before selecting another edit";
pub const NODE_ACTION_BLOCKED_MESSAGE: &str =
    "Apply or discard the draft before editing nodes";
pub const NODE_SELECT_REQUIRED_MESSAGE: &str = "Select a node first";
pub const NODE_CONVERT_MIXED_MESSAGE: &str = "Select nodes of one class to convert";
pub const NODE_CREATE_CLASSES: &[&str] = crate::nodes::SUPPORTED_CREATE_TYPES;
pub const NODE_INSERT_CLASSES: &[&str] = &[
    "Node",
    "Composite",
    "MeshGroup",
    "DynamicComposite",
    "Camera",
    "PathDeformer",
    "GridDeformer",
];

pub use crate::nodes::{DropSite, ParameterUse};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlipTextField { Filter, LeftPattern, RightPattern }

impl FlipTextField {
    pub fn index(self) -> usize { match self {Self::Filter=>0, Self::LeftPattern=>1, Self::RightPattern=>2} }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlipSlot { Part1, Part2 }

impl FlipSlot {
    pub fn index(self) -> usize { match self {Self::Part1=>0, Self::Part2=>1} }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlipEdit {
    ReplaceText { field: FlipTextField, text: String },
    Pick { uuid: u32 },
    Add,
    Assign { row: usize, slot: FlipSlot },
    Remove { row: usize },
    Pair,
}

pub const FLIP_CONTENT_MAX_BYTES: usize = 16_384;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlipOperation {
    Open,
    Read { offset: usize, max_bytes: usize },
    Edit(FlipEdit),
    Save,
}

impl FlipOperation {
    pub fn name(&self) -> &'static str {
        match self {Self::Open=>"open", Self::Read {..}=>"read", Self::Edit(edit)=>edit.name(), Self::Save=>"save"}
    }
}

pub struct FlipOperationRequest {
    pub expected_revision: u64,
    pub expected_view_identity: String,
    pub operation: FlipOperation,
}

impl FlipOperationRequest {
    pub fn parse(operation: &str, arguments: &Value) -> Result<Self, String> {
        let args = arguments.as_object().ok_or("Flip arguments must be an object")?;
        let expected_revision = args.get("expectedRevision").and_then(Value::as_u64)
            .ok_or("expectedRevision must be an unsigned 64-bit integer")?;
        let expected_view_identity = args.get("expectedViewIdentity").and_then(Value::as_str).filter(|text|!text.is_empty())
            .ok_or("expectedViewIdentity must be a nonempty string")?.to_owned();
        let index = |name: &str|args.get(name).and_then(Value::as_u64).and_then(|n|usize::try_from(n).ok())
            .ok_or_else(||format!("{name} must be a nonnegative machine-representable integer"));
        let mut allowed = vec!["expectedRevision", "expectedViewIdentity"];
        let operation = match operation {
            "open" => FlipOperation::Open,
            "save" => FlipOperation::Save,
            "read" => {
                allowed.extend(["offset", "maxBytes"]);
                let offset = index("offset")?;
                let max_bytes = index("maxBytes")?;
                if !(1..=FLIP_CONTENT_MAX_BYTES).contains(&max_bytes) {
                    return Err("maxBytes must be between 1 and 16384".into());
                }
                FlipOperation::Read {offset, max_bytes}
            },
            "edit" => {
                allowed.push("action");
                let edit = match args.get("action").and_then(Value::as_str).ok_or("action must be a string")? {
                    action @ ("filter" | "left_pattern" | "right_pattern") => {
                        allowed.push("text");
                        let text = args.get("text").and_then(Value::as_str).ok_or("text must be a string")?.to_owned();
                        let field = match action {"filter"=>FlipTextField::Filter, "left_pattern"=>FlipTextField::LeftPattern,
                            _=>FlipTextField::RightPattern};
                        FlipEdit::ReplaceText {field, text}
                    },
                    "pick" => {
                        allowed.push("uuid");
                        let uuid = args.get("uuid").and_then(Value::as_u64).and_then(|n|u32::try_from(n).ok())
                            .ok_or("uuid must be an unsigned 32-bit integer")?;
                        FlipEdit::Pick {uuid}
                    },
                    "add" => FlipEdit::Add,
                    "pair" => FlipEdit::Pair,
                    "assign" => {
                        allowed.extend(["row", "slot"]);
                        let row = index("row")?;
                        let slot = match args.get("slot").and_then(Value::as_u64) {
                            Some(1)=>FlipSlot::Part1, Some(2)=>FlipSlot::Part2, _=>return Err("slot must be 1 or 2".into()),
                        };
                        FlipEdit::Assign {row, slot}
                    },
                    "remove" => {allowed.push("row"); FlipEdit::Remove {row:index("row")?}},
                    _ => return Err("Unknown Flip edit action".into()),
                };
                FlipOperation::Edit(edit)
            },
            _ => return Err("Unknown Flip operation".into()),
        };
        if args.keys().any(|key|!allowed.contains(&key.as_str())) {
            return Err("Unexpected argument for this Flip operation or action".into());
        }
        Ok(Self {expected_revision, expected_view_identity, operation})
    }
}

impl FlipEdit {
    pub fn name(&self) -> &'static str {
        match self {
            Self::ReplaceText {field:FlipTextField::Filter, ..}=>"filter",
            Self::ReplaceText {field:FlipTextField::LeftPattern, ..}=>"left_pattern",
            Self::ReplaceText {field:FlipTextField::RightPattern, ..}=>"right_pattern",
            Self::Pick {..}=>"pick", Self::Add=>"add", Self::Assign {..}=>"assign",
            Self::Remove {..}=>"remove", Self::Pair=>"pair",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormsInputAction {
    DiscardMain,
    ReloadForm,
    ReloadForms,
}

impl FormsInputAction {
    pub const ALL: [Self; 3] = [Self::DiscardMain, Self::ReloadForm, Self::ReloadForms];

    pub fn name(self) -> &'static str {
        match self {
            Self::DiscardMain => "discard_main",
            Self::ReloadForm => "reload_form",
            Self::ReloadForms => "reload_forms",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion3InputAction {
    DiscardPoint,
    ReloadPoint,
    DiscardBindings,
    ReloadBindings,
    ReloadMotion,
}

impl Motion3InputAction {
    pub const ALL: [Self; 5] = [Self::DiscardPoint, Self::ReloadPoint, Self::DiscardBindings,
        Self::ReloadBindings, Self::ReloadMotion];

    pub fn name(self) -> &'static str {
        match self {
            Self::DiscardPoint => "discard_point", Self::ReloadPoint => "reload_point",
            Self::DiscardBindings => "discard_bindings", Self::ReloadBindings => "reload_bindings",
            Self::ReloadMotion => "reload_motion",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.name() == name)
    }
}

pub fn node_convert_classes(current_type: &str) -> &'static [&'static str] {
    match current_type {
        "Node" => &["MeshGroup", "DynamicComposite", "GridDeformer"],
        "DynamicComposite" => &["MeshGroup", "Node", "Part", "Composite"],
        "MeshGroup" => &["DynamicComposite", "Node", "GridDeformer"],
        "Composite" => &["DynamicComposite", "Node"],
        "GridDeformer" => &["MeshGroup", "Node"],
        _ => &[],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeClipboardAction { Copy, Cut, Paste }

#[derive(Clone, Debug, PartialEq)]
pub struct PreparedKeyValues(std::collections::BTreeMap<u32,[f64;2]>);

#[derive(Clone, Debug, PartialEq)]
pub struct PreparedNodeClipboard {
    action: NodeClipboardAction,
    root: Option<u64>,
    selection: Vec<u64>,
    request: Value,
    clipboard: Option<Vec<crate::nodes::ClipboardEntry>>,
}

fn node_clipboard_request(action: NodeClipboardAction, selected: &[u64], root: Option<u64>, target: u64) -> Value {
    match action {
        NodeClipboardAction::Copy => json!({"op":"node.copy","nodes":selected}),
        NodeClipboardAction::Cut => {
            let nodes: Vec<_> = selected.iter().copied().filter(|id| selected.len() == 1 || Some(*id) != root).collect();
            json!({"op":"node.cut","nodes":nodes})
        }
        NodeClipboardAction::Paste => json!({"op":"node.paste","parent":target}),
    }
}

pub enum NodeAction<'a> {
    Create {
        class_name: &'a str,
        name: Option<&'a str>,
    },
    Copy,
    Cut,
    Paste,
    Delete,
    Reparent {
        parent: u64,
    },
    Insert {
        class_name: &'a str,
        suffix: Option<&'a str>,
    },
    Convert {
        class_name: &'a str,
    },
    ToggleVisibility,
    /// D "Add" with a suffix: a child under every selected node (the root when nothing is
    /// selected), named after its parent plus `suffix`.
    Add {
        class_name: &'a str,
        suffix: Option<&'a str>,
    },
    /// Hide or show `nodes` (the selection when empty) as one undo step. `enabled: None` toggles
    /// from the first node. `recursive` carries each node's subtree along.
    SetVisibility {
        nodes: &'a [u64],
        enabled: Option<bool>,
        recursive: bool,
    },
    /// Lock or unlock `nodes` as one undo step. `recursive` carries each node's subtree along.
    SetLock {
        nodes: &'a [u64],
        locked: bool,
        recursive: bool,
    },
    /// Move the selection to a drop site of the tree, in tree order, as one undo step.
    Drop {
        site: DropSite,
    },
}

/// Check draft and unsaved-document gates for new, open, recovery, import, save and project exports.
pub fn file_op_gate(dirty_draft: bool, modified: bool, request: &Value) -> Result<(), String> {
    let replaces = replaces_document(request) || matches!(request["op"].as_str(), Some("editor.recovery.restore" | "editor.autosave.restore"));
    let writes_inx = request["op"] == "live2d.convert.inx" && request.get("path").is_some();
    if !replaces && !writes_inx && !matches!(request["op"].as_str(), Some("save" | "export.inp" | "export.iki")) {
        return Ok(());
    }
    if dirty_draft {
        return Err(FILE_OP_BLOCKED_MESSAGE.to_owned());
    }
    if modified && replaces {
        return Err(UNSAVED_REPLACEMENT_MESSAGE.to_owned());
    }
    Ok(())
}

/// [`file_op_gate`] for a client's request, which may give up the unsaved changes of the `revision` it names but
/// never a draft.
pub fn client_file_op_gate(dirty_draft: bool, modified: bool, revision: u64, request: &Value) -> Result<(), ApiError> {
    file_op_gate(dirty_draft, false, request).map_err(classify)?;
    if request["op"] == "editor.autosave.restore" {
        // An autosave is opened in place of the document.
        let mut open = request.clone();
        open["op"] = json!("open");
        return crate::host_guard::replacement(modified, revision, &open);
    }
    crate::host_guard::replacement(modified, revision, request)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Can3KeyTarget {
    pub scene_guid: String,
    pub track_guid: String,
    pub curve_id: String,
    pub part_opacity_map_key: Option<String>,
    pub frame: i64,
}

impl Can3KeyTarget {
    fn request(&self) -> Value {
        let mut request = json!({"sceneGuid":self.scene_guid, "trackGuid":self.track_guid,
            "curveId":self.curve_id, "anchorFrame":self.frame});
        if let Some(key) = &self.part_opacity_map_key { request["partOpacityMapKey"] = json!(key); }
        request
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Can3HandleSide { Previous, Next }

impl Can3HandleSide {
    pub fn as_str(self) -> &'static str {
        match self { Self::Previous => "previous", Self::Next => "next" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Can3HandlePoint { pub frame: f64, pub value: f64 }

impl Can3HandlePoint {
    pub fn is_finite(self) -> bool { self.frame.is_finite() && self.value.is_finite() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Can3CurveType(&'static str);

impl Can3CurveType {
    pub fn parse(value: &str) -> Option<Self> { Self::values().find(|kind| kind.as_str() == value) }
    pub fn values() -> impl Iterator<Item = Self> { crate::animation_source::CURVE_TYPES.into_iter().map(Self) }
    pub fn as_str(self) -> &'static str { self.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Can3ScalarKind { Anchor, Handle(Can3HandleSide), CurveType }

enum Can3ScalarDraft {
    Anchor { original: f64, value: f64 },
    Handle { side: Can3HandleSide, original: Can3HandlePoint, value: Can3HandlePoint },
    CurveType { original: Can3CurveType, value: Can3CurveType },
}

impl Can3ScalarDraft {
    fn dirty(&self) -> bool {
        match self {
            Self::Anchor { original, value } => original != value,
            Self::Handle { original, value, .. } => original != value,
            Self::CurveType { original, value } => original != value,
        }
    }
}

enum EditDraft {
    NodeName {
        id: u64,
        revision: u64,
        original: String,
        value: String,
    },
    Can3 {
        target: Can3KeyTarget,
        revision: u64,
        edit: Can3ScalarDraft,
    },
    Can3SoundVolume {
        scene_guid: String,
        track_guid: String,
        revision: u64,
        original: f64,
        value: f64,
    },
}

impl EditDraft {
    fn revision(&self) -> u64 {
        match self {
            Self::NodeName { revision, .. } | Self::Can3 { revision, .. }
                | Self::Can3SoundVolume { revision, .. } => *revision,
        }
    }

    fn validate(&self) -> Result<(), String> {
        match self {
            Self::Can3 { edit: Can3ScalarDraft::Anchor { value, .. }, .. } if !value.is_finite() =>
                Err("animation anchor value must be finite".into()),
            Self::Can3 { edit: Can3ScalarDraft::Handle { value, .. }, .. } if !value.is_finite() =>
                Err("animation handle frame and value must be finite".into()),
            Self::Can3SoundVolume { value, .. } =>
                crate::animation_source::SoundVolumeDb::parse(*value).map(|_| ()),
            _ => Ok(()),
        }
    }
}

#[derive(Debug)]
pub enum DraftView<'a> {
    NodeName {
        id: u64,
        original: &'a str,
        value: &'a str,
    },
    Can3Anchor {
        scene_guid: &'a str,
        track_guid: &'a str,
        curve_id: &'a str,
        part_opacity_map_key: Option<&'a str>,
        frame: i64,
        original: f64,
        value: f64,
    },
    Can3Handle {
        target: &'a Can3KeyTarget,
        side: Can3HandleSide,
        original: Can3HandlePoint,
        value: Can3HandlePoint,
    },
    Can3CurveType {
        target: &'a Can3KeyTarget,
        original: Can3CurveType,
        value: Can3CurveType,
    },
    Can3SoundVolume {
        scene_guid: &'a str,
        track_guid: &'a str,
        original: f64,
        value: f64,
    },
}

pub struct EditorController {
    session: Session,
    snapshot: Arc<Value>,
    draft: Option<EditDraft>,
    status: String,
    playing: Option<PlaybackTarget>,
    selection: NodeSelection,
    /// The user answered "Don't save": the next document-replacing request may discard unsaved changes.
    discard_unsaved: bool,
    /// An MCP request replaced the document; the window takes this to drop what it held for the old one.
    document_replaced: bool,
    /// Unapplied drafts held by editor panels outside the controller; they block remote file operations too.
    pub panel_drafts: bool,
    /// Why the window refuses a document replacement now (a dialog waits for the user's answer); the window
    /// sets it before each MCP message.
    pub replacement_refusal: Option<String>,
    /// The last playback tick stepped INX physics itself; the viewport's per-frame step is then skipped.
    physics_stepped_in_tick: bool,
    /// The viewport's "Enable physics": whether a Motion3 tick steps INX physics.
    pub playback_physics: bool,
}

/// Longest dt one playback tick may advance a Motion3 clip by, so a stalled frame does not jump the clip
/// (D capped it at 0.1 s). A `motion3.advance {dt}` request outside the tick honours the dt it is given.
const MOTION3_MAX_TICK_DT: f64 = 0.1;

/// True when the node tree holds a SimplePhysics driver that is assigned to a parameter.
fn has_assigned_physics(node: &Value) -> bool {
    let assigned = node["type"] == "SimplePhysics"
        && node["param"].as_u64() != Some(u64::from(crate::physics::UNASSIGNED_PARAM));
    assigned || node["children"].as_array().is_some_and(|children| children.iter().any(has_assigned_physics))
}

/// Requests that replace the open document (`new`, `open` and the imports). The editor asks the user about
/// unsaved changes before sending one; `mcp_request` and a plain `core_request` still refuse them.
pub fn replaces_document(request: &Value) -> bool {
    matches!(
        request.get("op").and_then(Value::as_str),
        Some("new" | "live2d.animation.create" | "open" | "import.psd" | "import.kra" | "import.iki" | "import.model3" | "import.inp" | "import.folder")
    )
}

/// The selected nodes in selection order; the first is the primary (D `selectedNodes[0]`).
#[derive(Default)]
struct NodeSelection {
    ids: Vec<u64>,
    /// Shift-click anchor (D `lastClick`).
    anchor: Option<u64>,
    /// Rows the last Shift-click added, taken back out by the next one (D `rangeSelectNodes`).
    range: Vec<u64>,
}

impl NodeSelection {
    fn set(&mut self, ids: Vec<u64>) {
        self.anchor = ids.first().copied();
        self.ids = ids;
        self.range.clear();
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

enum PlaybackTarget {
    Inx(String),
    NativeScene(String),
    Motion3(String),
}

impl EditorController {
    pub fn new() -> Self {
        let session = Session::new();
        let snapshot = Arc::new(session.snapshot());
        Self {
            session,
            snapshot,
            draft: None,
            status: String::new(),
            playing: None,
            selection: NodeSelection::default(),
            discard_unsaved: false,
            document_replaced: false,
            panel_drafts: false,
            replacement_refusal: None,
            physics_stepped_in_tick: false,
            playback_physics: true,
        }
    }

    /// Lets the next document-replacing `core_request` discard unsaved changes (the user chose "Don't save").
    /// Cleared by that request, or by `allow_replace_unsaved(false)`.
    pub fn allow_replace_unsaved(&mut self, allowed: bool) {
        self.discard_unsaved = allowed;
    }

    pub fn snapshot(&self) -> &Value {
        &self.snapshot
    }

    /// Panels may dispatch an edit while still displaying the original values for this frame.
    pub fn shared_snapshot(&self) -> Arc<Value> {
        Arc::clone(&self.snapshot)
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn set_status(&mut self, status: String) {
        self.status = status;
    }

    pub fn playing(&self) -> bool {
        self.playing.is_some()
    }

    pub fn pause(&mut self) {
        self.playing = None;
    }

    pub fn playback_state(&self, looping: bool) -> Value {
        let target = match &self.playing {
            Some(PlaybackTarget::Inx(name)) => json!({"animation": name}),
            Some(PlaybackTarget::NativeScene(guid)) => json!({"sceneGuid": guid}),
            Some(PlaybackTarget::Motion3(name)) => json!({"motion3": name}),
            None => Value::Null,
        };
        json!({"playing":self.playing(), "loop":looping, "target":target})
    }

    pub fn play(&mut self, name: &str) -> Value {
        self.play_inx(name, false)
    }

    pub fn play_inx(&mut self, name: &str, snap_to_framerate: bool) -> Value {
        let active = &self.snapshot["animation"];
        let length = self.snapshot["model"]["animations"][name]["length"].as_f64();
        let frame = active["frame"]
            .as_f64()
            .map(|frame| if snap_to_framerate { frame.floor() } else { frame })
            .filter(|frame| {
                active["name"].as_str() == Some(name)
                    && length.is_some_and(|length| frame.round() + 1.0 < length)
            })
            .unwrap_or(0.0);
        let response =
            self.core_request(&json!({"op":"animation.seek", "name":name, "frame":frame}));
        if response["succeeded"].as_bool() == Some(true) {
            self.playing = Some(PlaybackTarget::Inx(name.to_owned()));
        }
        response
    }

    /// True once after a tick that stepped INX physics, so the same frame does not step it a second time.
    pub fn take_physics_stepped(&mut self) -> bool {
        std::mem::take(&mut self.physics_stepped_in_tick)
    }

    pub fn tick(&mut self, dt: f64, looping: bool) -> Option<Value> {
        self.tick_inner(dt, looping, false)
    }

    /// The window already holds a snapshot and only checks success while advancing the playhead.
    pub fn tick_viewport(&mut self, mut dt: f64, looping: bool) -> Option<Value> {
        // If every repaint takes an entire loop, advancing by elapsed time always lands on
        // the first frame. Show one frame per repaint in that case. Explicit steps keep their dt.
        if let (true, Some(PlaybackTarget::Inx(name))) = (looping, &self.playing) {
            let clip = &self.snapshot["model"]["animations"][name];
            if let (Some(length), Some(step)) = (clip["length"].as_f64(), clip["timestep"].as_f64()) {
                let (start, end) = crate::animation::loop_markers(clip, length as f32);
                let frame = self.snapshot["animation"]["frame"].as_f64().unwrap_or(0.0);
                if dt.is_finite() && step > 0.0 && end > start && frame >= f64::from(start)
                    && (dt as f32) / (step as f32) >= end - start
                {
                    dt = step;
                }
            }
        }
        self.tick_inner(dt, looping, true)
    }

    fn tick_inner(&mut self, dt: f64, looping: bool, compact: bool) -> Option<Value> {
        self.physics_stepped_in_tick = false;
        let (op, valid) = match self.playing.as_ref()? {
            PlaybackTarget::Inx(name) => (
                "animation.advance",
                self.snapshot["documentFormat"] == "inx"
                    && self.snapshot["animation"]["name"].as_str() == Some(name),
            ),
            PlaybackTarget::NativeScene(guid) => (
                "live2d.animation.advance",
                self.snapshot["nativePlayback"]["active"]["sceneGuid"].as_str() == Some(guid),
            ),
            PlaybackTarget::Motion3(name) => (
                "motion3.advance",
                matches!(self.snapshot["documentFormat"].as_str(), Some("inx" | "live2d.cmo3"))
                    && self.snapshot["motion3"]["name"].as_str() == Some(name),
            ),
        };
        if !valid {
            self.pause();
            return None;
        }
        let motion3 = matches!(self.playing, Some(PlaybackTarget::Motion3(_)));
        let dt = if motion3 && dt.is_finite() { dt.min(MOTION3_MAX_TICK_DT) } else { dt };
        // `motion3.advance` on INX drops the physics result, so assigned SimplePhysics drivers are stepped by the
        // same dt. A native document steps its attached physics inside `motion3.advance` already.
        let restep = motion3
            && self.playback_physics
            && self.snapshot["documentFormat"] == "inx"
            && has_assigned_physics(&self.snapshot["model"]["nodes"]);
        let mut request = json!({"op":op, "dt":dt, "loop":looping});
        if compact && op == "animation.advance" {
            request["compact"] = Value::Bool(true);
        }
        let mut response = self.session.handle_request(&request);
        if restep && response["succeeded"].as_bool() == Some(true) {
            let stepped = self.session.handle_request(&json!({"op":"physics.step", "dt":dt}));
            self.physics_stepped_in_tick = stepped["succeeded"].as_bool() == Some(true);
            if !self.physics_stepped_in_tick {
                response = stepped;
            }
        }
        self.refresh_preview();
        let ended = match self.playing.as_ref() {
            Some(PlaybackTarget::Inx(name)) => {
                self.snapshot["animation"]["frame"].as_f64().unwrap_or(0.0).round() + 1.0
                    >= self.snapshot["model"]["animations"][name]["length"].as_f64().unwrap_or(0.0)
            }
            Some(PlaybackTarget::NativeScene(_)) => {
                let active = &self.snapshot["nativePlayback"]["active"];
                active["clockFrame"].as_f64().unwrap_or(0.0)
                    >= active["durationFrames"].as_f64().unwrap_or(0.0)
            }
            Some(PlaybackTarget::Motion3(_)) => {
                let active = &self.snapshot["motion3"];
                active["time"].as_f64().unwrap_or(0.0) >= active["clipEnd"].as_f64().unwrap_or(0.0)
            }
            None => true,
        };
        if response["succeeded"].as_bool() != Some(true) || (!looping && ended) {
            self.pause();
        }
        self.note(&response);
        Some(response)
    }

    pub fn play_native(&mut self, scene_guid: &str) -> Value {
        let active = &self.snapshot["nativePlayback"]["active"];
        let frame = active["clockFrame"]
            .as_f64()
            .filter(|frame| {
                active["sceneGuid"].as_str() == Some(scene_guid)
                    && *frame < active["durationFrames"].as_f64().unwrap_or(0.0)
            })
            .unwrap_or(0.0);
        let response = self.core_request(&json!({
            "op":"live2d.animation.seek", "sceneGuid":scene_guid, "frame":frame,
        }));
        if response["succeeded"].as_bool() == Some(true) {
            self.playing = Some(PlaybackTarget::NativeScene(scene_guid.to_owned()));
        }
        response
    }

    pub fn play_motion3(&mut self, name: &str) -> Value {
        let active = &self.snapshot["motion3"];
        let time = active["time"]
            .as_f64()
            .filter(|time| {
                active["name"].as_str() == Some(name)
                    && *time < active["clipEnd"].as_f64().unwrap_or(0.0)
            })
            .unwrap_or(0.0);
        let response = self.core_request(&json!({"op":"motion3.seek", "name":name, "time":time}));
        if response["succeeded"].as_bool() == Some(true) {
            self.playing = Some(PlaybackTarget::Motion3(name.to_owned()));
        }
        response
    }

    fn require_selectable(&self, id: u64) -> Result<(), String> {
        if self.snapshot["documentFormat"].as_str() != Some("inx") {
            return Err("node selection requires an INX document".into());
        }
        if find_node(&self.snapshot["model"]["nodes"], id).is_none() {
            return Err(format!("node {id} was not found"));
        }
        Ok(())
    }

    /// Plain click: the selection becomes exactly this node, and it anchors the next range.
    pub fn select_node_target(&mut self, id: u64) -> Result<(), String> {
        self.require_selectable(id)?;
        self.selection.set(vec![id]);
        Ok(())
    }

    /// The whole selection at once, in the order given (MCP `editor_selection_set`); none clears it.
    pub fn select_nodes(&mut self, ids: &[u64]) -> Result<(), String> {
        for id in ids {
            self.require_selectable(*id)?;
        }
        self.selection.set(ids.to_vec());
        Ok(())
    }

    /// Ctrl/Cmd-click: toggles one node in the selection. The node anchors the next range.
    pub fn toggle_node_selection(&mut self, id: u64) -> Result<(), String> {
        self.require_selectable(id)?;
        match self.selection.ids.iter().position(|selected| *selected == id) {
            Some(at) => {
                self.selection.ids.remove(at);
            }
            None => self.selection.ids.push(id),
        }
        self.selection.anchor = Some(id);
        self.selection.range.clear();
        Ok(())
    }

    /// Shift-click over the visible rows in display order (`rows`). The rows between the anchor and
    /// `to` join the selection; the rows the previous Shift-click added are taken back out first.
    /// Without a visible anchor this is a plain click.
    pub fn select_node_range(&mut self, to: u64, rows: &[u64]) -> Result<(), String> {
        self.require_selectable(to)?;
        let anchor = self.selection.anchor.filter(|anchor| rows.contains(anchor));
        let (Some(anchor), Some(end)) = (anchor, rows.iter().position(|row| *row == to)) else {
            return self.select_node_target(to);
        };
        let start = rows.iter().position(|row| *row == anchor).unwrap_or(end);
        let previous = std::mem::take(&mut self.selection.range);
        self.selection.ids.retain(|id| !previous.contains(id));
        for id in &rows[start.min(end)..=start.max(end)] {
            if !self.selection.ids.contains(id) {
                self.selection.ids.push(*id);
                if *id != anchor {
                    self.selection.range.push(*id);
                }
            }
        }
        Ok(())
    }

    /// Ctrl+A: every node under the root (D `incSelectAll`).
    pub fn select_all_nodes(&mut self) -> Result<(), String> {
        let root = self.snapshot["model"]["nodes"]["uuid"].as_u64().unwrap_or(0);
        self.require_selectable(root)?;
        let mut order = Vec::new();
        preorder_ids(&self.snapshot["model"]["nodes"], &mut order);
        order.retain(|id| *id != root);
        self.selection.set(order);
        self.selection.anchor = None;
        Ok(())
    }

    /// Click on empty space (D `incSelectNode(null)`).
    pub fn clear_node_selection(&mut self) {
        self.selection.clear();
    }

    /// The primary node: the first one selected. The inspector, viewport and mesh tools follow it.
    pub fn selected_node(&self) -> Option<u64> {
        self.selection.ids.first().copied()
    }

    /// Every selected node, in selection order.
    pub fn selected_nodes(&self) -> &[u64] {
        &self.selection.ids
    }

    /// Every selected node, in tree order: the order actions apply to a multi-selection.
    pub fn selected_nodes_in_tree_order(&self) -> Vec<u64> {
        let mut order = Vec::new();
        preorder_ids(&self.snapshot["model"]["nodes"], &mut order);
        order.retain(|id| self.selection.ids.contains(id));
        order
    }

    /// Class shared by all `ids`, or `None` when they differ or one is missing (D `ngGetCommonNodeType`).
    pub fn common_node_type(&self, ids: &[u64]) -> Option<String> {
        common_node_type(&self.snapshot["model"], ids)
    }

    /// Parameters with a binding on node `id`, from the current snapshot.
    pub fn parameter_usage(&self, id: u64) -> Vec<ParameterUse> {
        parameter_usage(&self.snapshot["model"], id)
    }

    /// Parent and index a drop of the selection at `site` would use; `Ok(None)` is a no-op drop.
    pub fn resolve_drop(&self, site: DropSite) -> Result<Option<(u64, usize)>, String> {
        resolve_node_drop(&self.snapshot["model"], &self.selected_nodes_in_tree_order(), site)
    }

    pub fn capture_key_values(&self) -> Result<PreparedKeyValues,String> {
        self.session.key_values().map(PreparedKeyValues)
    }

    pub fn key_values_are_current(&self, target: &PreparedKeyValues) -> bool {
        self.session.key_values().is_ok_and(|values|values == target.0)
    }

    fn node_clipboard_basis(&self, action: NodeClipboardAction) -> Result<(Option<u64>, Value), String> {
        if self.snapshot["documentFormat"] != "inx" { return Err("node authoring requires an INX document".into()); }
        if self.draft_dirty() && action != NodeClipboardAction::Copy { return Err(NODE_ACTION_BLOCKED_MESSAGE.into()); }
        if self.selection.ids.is_empty() && action != NodeClipboardAction::Paste {
            return Err(NODE_SELECT_REQUIRED_MESSAGE.into());
        }
        let root = self.snapshot["model"]["nodes"]["uuid"].as_u64();
        let target = self.selected_node().or(root).ok_or("no target node is available")?;
        Ok((root,node_clipboard_request(action,&self.selected_nodes_in_tree_order(),root,target)))
    }

    pub fn prepare_node_clipboard(&self, action: NodeClipboardAction) -> Result<PreparedNodeClipboard, String> {
        let (root,request)=self.node_clipboard_basis(action)?;
        Ok(PreparedNodeClipboard {
            action, root, selection:self.selection.ids.clone(),
            request,
            clipboard:(action == NodeClipboardAction::Paste).then(||self.session.clipboard.clone()),
        })
    }

    pub fn node_clipboard_is_current(&self, target: &PreparedNodeClipboard) -> bool {
        self.selection.ids == target.selection
            && self.node_clipboard_basis(target.action).is_ok_and(|(root,request)|root == target.root && request == target.request)
            && target.clipboard.as_ref().is_none_or(|clipboard|&self.session.clipboard == clipboard)
    }

    pub fn apply_prepared_node_clipboard(&mut self, target: PreparedNodeClipboard) -> Value {
        if !self.node_clipboard_is_current(&target) {
            self.status = "node clipboard target is stale".into();
            return failure(&self.status);
        }
        self.node_action(match target.action {
            NodeClipboardAction::Copy => NodeAction::Copy,
            NodeClipboardAction::Cut => NodeAction::Cut,
            NodeClipboardAction::Paste => NodeAction::Paste,
        })
    }

    pub fn node_action(&mut self, action: NodeAction<'_>) -> Value {
        if self.snapshot["documentFormat"].as_str() != Some("inx") {
            return failure("node authoring requires an INX document");
        }
        if self.draft_dirty() && !matches!(action, NodeAction::Copy) {
            self.status = NODE_ACTION_BLOCKED_MESSAGE.to_owned();
            return failure(NODE_ACTION_BLOCKED_MESSAGE);
        }
        let explicit_visibility = matches!(&action, NodeAction::SetVisibility { nodes, .. } if !nodes.is_empty())
            || matches!(action, NodeAction::SetLock { .. });
        let needs_selection = !matches!(
            action,
            NodeAction::Create { .. } | NodeAction::Add { .. } | NodeAction::Paste
        ) && !explicit_visibility;
        if needs_selection && self.selection.ids.is_empty() {
            self.status = NODE_SELECT_REQUIRED_MESSAGE.to_owned();
            return failure(NODE_SELECT_REQUIRED_MESSAGE);
        }
        let root = self.snapshot["model"]["nodes"]["uuid"].as_u64();
        let target = self.selected_node().or(root);
        let Some(target) = target else {
            return failure("no target node is available");
        };
        // The selection in tree order, or the root when nothing is selected (creation targets).
        let selected = self.selected_nodes_in_tree_order();
        let parents = if selected.is_empty() { vec![target] } else { selected.clone() };
        // D skips the root when a selection holds it next to other nodes.
        let without_root = if selected.len() > 1 {
            selected.iter().copied().filter(|id| Some(*id) != root).collect()
        } else {
            selected.clone()
        };
        let request = match &action {
            NodeAction::Create { class_name, name } => {
                let mut request = json!({
                    "op": "node.create",
                    "className": class_name,
                    "parents": parents,
                });
                if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
                    request["name"] = json!(name);
                }
                request
            }
            NodeAction::Add { class_name, suffix } => {
                let mut request = json!({
                    "op": "node.create",
                    "className": class_name,
                    "parents": parents,
                });
                if let Some(suffix) = suffix.filter(|value| !value.is_empty()) {
                    request["_suffix"] = json!(suffix);
                }
                request
            }
            NodeAction::Copy => node_clipboard_request(NodeClipboardAction::Copy, &selected, root, target),
            NodeAction::Cut => node_clipboard_request(NodeClipboardAction::Cut, &selected, root, target),
            NodeAction::Paste => node_clipboard_request(NodeClipboardAction::Paste, &selected, root, target),
            NodeAction::Delete => json!({"op": "node.delete", "nodes": without_root}),
            NodeAction::Reparent { parent } => {
                json!({"op": "node.move", "nodes": without_root, "parent": parent})
            }
            NodeAction::Insert { class_name, suffix } => {
                let mut request = json!({
                    "op": "node.insert",
                    "className": class_name,
                    "nodes": without_root,
                });
                if let Some(suffix) = suffix.filter(|value| !value.is_empty()) {
                    request["_suffix"] = json!(suffix);
                }
                request
            }
            NodeAction::Convert { class_name } => {
                if self.common_node_type(&without_root).is_none() {
                    self.status = NODE_CONVERT_MIXED_MESSAGE.to_owned();
                    return failure(NODE_CONVERT_MIXED_MESSAGE);
                }
                json!({"op": "node.convert", "className": class_name, "nodes": without_root})
            }
            NodeAction::ToggleVisibility if selected.len() <= 1 => {
                json!({"op": "node.enabled.toggle", "id": target})
            }
            NodeAction::ToggleVisibility => {
                json!({"op": "node.visibility.set", "nodes": selected})
            }
            NodeAction::SetLock { nodes, locked, recursive } => {
                json!({"op": "node.lock.set", "nodes": nodes, "locked": locked, "recursive": recursive})
            }
            NodeAction::SetVisibility { nodes, enabled, recursive } => {
                let nodes: Vec<u64> = if nodes.is_empty() { selected.clone() } else { nodes.to_vec() };
                let mut request = json!({"op": "node.visibility.set", "nodes": nodes});
                if let Some(enabled) = enabled {
                    request["enabled"] = json!(enabled);
                }
                if *recursive {
                    request["recursive"] = json!(true);
                }
                request
            }
            NodeAction::Drop { site } => {
                match resolve_node_drop(&self.snapshot["model"], &selected, *site) {
                    Err(message) => {
                        self.status = message.clone();
                        return failure(&message);
                    }
                    Ok(None) => {
                        return json!({"succeeded": true, "status": "ok", "result": {"moved": []}});
                    }
                    Ok(Some((parent, index))) => {
                        json!({"op": "node.move", "nodes": selected, "parent": parent, "index": index})
                    }
                }
            }
        };
        let response = if request["op"] == "node.visibility.set" {
            self.visibility_request(&request)
        } else {
            self.core_request(&request)
        };
        if response["succeeded"].as_bool() == Some(true) {
            let uuids = |list: &Value| -> Vec<u64> {
                list.as_array().into_iter().flatten().filter_map(|node| node["uuid"].as_u64()).collect()
            };
            match action {
                NodeAction::Create { .. }
                | NodeAction::Add { .. }
                | NodeAction::Paste
                | NodeAction::Insert { .. } => {
                    self.selection.set(uuids(&response["result"]["created"]));
                }
                NodeAction::Convert { .. } => {
                    self.selection.set(uuids(&response["result"]["converted"]));
                }
                NodeAction::Cut | NodeAction::Delete => self.selection.clear(),
                NodeAction::Copy
                | NodeAction::Reparent { .. }
                | NodeAction::ToggleVisibility
                | NodeAction::SetVisibility { .. }
                | NodeAction::SetLock { .. }
                | NodeAction::Drop { .. } => {}
            }
        }
        response
    }

    fn visibility_request(&mut self, request: &Value) -> Value {
        let response = self.session.handle_node_visibility(request);
        self.reconcile_playback(request, response["succeeded"].as_bool() == Some(true));
        self.refresh();
        self.note(&response);
        response
    }

    pub fn select_node(&mut self, id: u64) -> Result<(), String> {
        if self.draft_dirty() {
            return Err(RESELECT_BLOCKED_MESSAGE.to_owned());
        }
        if self.snapshot["documentFormat"].as_str() != Some("inx") {
            return Err("node rename drafts require an INX document".into());
        }
        let name = find_node(&self.snapshot["model"]["nodes"], id)
            .and_then(|node| node["name"].as_str())
            .ok_or_else(|| format!("node {id} was not found"))?
            .to_owned();
        self.draft = Some(EditDraft::NodeName {
            id,
            revision: self.revision(),
            original: name.clone(),
            value: name,
        });
        Ok(())
    }

    pub fn select_can3_anchor(
        &mut self,
        scene: &str,
        track: &str,
        curve: &str,
        frame: i64,
        part_opacity_map_key: Option<&str>,
    ) -> Result<(), String> {
        self.select_can3_scalar(Can3KeyTarget {
            scene_guid: scene.to_owned(), track_guid: track.to_owned(), curve_id: curve.to_owned(),
            part_opacity_map_key: part_opacity_map_key.map(str::to_owned), frame,
        }, Can3ScalarKind::Anchor)
    }

    pub fn select_can3_scalar(&mut self, target: Can3KeyTarget, kind: Can3ScalarKind) -> Result<(), String> {
        if self.draft_dirty() {
            return Err(RESELECT_BLOCKED_MESSAGE.to_owned());
        }
        if self.snapshot["documentFormat"].as_str() != Some("live2d.can3") {
            return Err("scalar drafts require a CAN3 document".into());
        }
        let scenes = self.snapshot["model"]["scenes"]
            .as_array()
            .ok_or("CAN3 model lacks scenes")?;
        let mut matches = scenes.iter().filter(|scene| scene["guid"].as_str() == Some(&target.scene_guid));
        let scene_value = matches.next().ok_or("animation sceneGuid was not found")?;
        if matches.next().is_some() { return Err("animation sceneGuid is ambiguous".into()); }
        let curve = crate::animation_source::scalar_curve(scene_value, &target.request())?;
        let points = curve["points"].as_array().ok_or("animation curve lacks points")?;
        let index = points.iter().position(|point| point["anchor"]["frame"].as_i64() == Some(target.frame))
            .ok_or("animation anchor frame was not found")?;
        let point = &points[index];
        let edit = match kind {
            Can3ScalarKind::Anchor => {
                let original = point["anchor"]["value"].as_f64().ok_or("animation anchor value is unreadable")?;
                Can3ScalarDraft::Anchor { original, value: original }
            }
            Can3ScalarKind::Handle(side) => {
                let handle = &point[side.as_str()];
                let original = Can3HandlePoint {
                    frame: handle["frame"].as_f64().ok_or("animation handle frame is unreadable")?,
                    value: handle["value"].as_f64().ok_or("animation handle value is unreadable")?,
                };
                Can3ScalarDraft::Handle { side, original, value: original }
            }
            Can3ScalarKind::CurveType => {
                let original = curve["curveTypes"][index].as_str().and_then(Can3CurveType::parse)
                    .ok_or("animation curve type is unreadable")?;
                Can3ScalarDraft::CurveType { original, value: original }
            }
        };
        self.draft = Some(EditDraft::Can3 { target, revision: self.revision(), edit });
        Ok(())
    }

    pub fn select_can3_sound_volume(&mut self, scene_guid: &str, track_guid: &str) -> Result<(), String> {
        if self.draft_dirty() { return Err(RESELECT_BLOCKED_MESSAGE.to_owned()); }
        if self.snapshot["documentFormat"].as_str() != Some("live2d.can3") {
            return Err("Sound volume drafts require a CAN3 document".into());
        }
        let scenes = self.snapshot["model"]["scenes"].as_array().ok_or("CAN3 model lacks scenes")?;
        let mut scenes = scenes.iter().filter(|scene| scene["guid"].as_str() == Some(scene_guid));
        let scene = scenes.next().ok_or("animation sceneGuid was not found")?;
        if scenes.next().is_some() { return Err("animation sceneGuid is ambiguous".into()); }
        let tracks = scene["soundTracks"].as_array().ok_or("CAN3 scene lacks Sound tracks")?;
        let mut tracks = tracks.iter().filter(|track| track["guid"].as_str() == Some(track_guid));
        let track = tracks.next().ok_or("animation trackGuid was not found")?;
        if tracks.next().is_some() { return Err("animation trackGuid is ambiguous".into()); }
        let value = track["fixedVolumeDb"].as_f64().ok_or("Sound fixed volume is unsupported")?;
        crate::animation_source::SoundVolumeDb::parse(value)?;
        self.draft = Some(EditDraft::Can3SoundVolume {
            scene_guid: scene_guid.to_owned(), track_guid: track_guid.to_owned(),
            revision: self.revision(), original: value, value,
        });
        Ok(())
    }

    pub fn set_draft_sound_volume(&mut self, value: f64) {
        if let Some(EditDraft::Can3SoundVolume { value: current, .. }) = &mut self.draft { *current = value; }
    }

    pub fn set_draft_name(&mut self, value: String) {
        if let Some(EditDraft::NodeName { value: current, .. }) = &mut self.draft {
            *current = value;
        }
    }

    pub fn set_draft_value(&mut self, value: f64) {
        if let Some(EditDraft::Can3 { edit: Can3ScalarDraft::Anchor { value: current, .. }, .. }) = &mut self.draft {
            *current = value;
        }
    }

    pub fn set_draft_handle(&mut self, value: Can3HandlePoint) {
        if let Some(EditDraft::Can3 { edit: Can3ScalarDraft::Handle { value: current, .. }, .. }) = &mut self.draft {
            *current = value;
        }
    }

    pub fn set_draft_curve_type(&mut self, value: Can3CurveType) {
        if let Some(EditDraft::Can3 { edit: Can3ScalarDraft::CurveType { value: current, .. }, .. }) = &mut self.draft {
            *current = value;
        }
    }

    pub fn draft_view(&self) -> Option<DraftView<'_>> {
        match &self.draft {
            Some(EditDraft::NodeName {
                id,
                original,
                value,
                ..
            }) => Some(DraftView::NodeName {
                id: *id,
                original,
                value,
            }),
            Some(EditDraft::Can3 { target, edit, .. }) => Some(match edit {
                Can3ScalarDraft::Anchor { original, value } => DraftView::Can3Anchor {
                    scene_guid: &target.scene_guid, track_guid: &target.track_guid, curve_id: &target.curve_id,
                    part_opacity_map_key: target.part_opacity_map_key.as_deref(), frame: target.frame,
                    original: *original, value: *value,
                },
                Can3ScalarDraft::Handle { side, original, value } => DraftView::Can3Handle {
                    target, side: *side, original: *original, value: *value,
                },
                Can3ScalarDraft::CurveType { original, value } => DraftView::Can3CurveType {
                    target, original: *original, value: *value,
                },
            }),
            Some(EditDraft::Can3SoundVolume { scene_guid, track_guid, original, value, .. }) =>
                Some(DraftView::Can3SoundVolume {
                    scene_guid, track_guid, original: *original, value: *value,
                }),
            None => None,
        }
    }

    pub fn draft_dirty(&self) -> bool {
        match &self.draft {
            Some(EditDraft::NodeName {
                original, value, ..
            }) => original != value,
            Some(EditDraft::Can3 { edit, .. }) => edit.dirty(),
            Some(EditDraft::Can3SoundVolume { original, value, .. }) => original != value,
            None => false,
        }
    }

    pub fn draft_stale(&self) -> bool {
        match &self.draft {
            Some(draft) => draft.revision() != self.revision(),
            None => false,
        }
    }

    pub fn draft_valid(&self) -> bool {
        self.draft.as_ref().is_some_and(|draft| draft.validate().is_ok())
    }

    pub fn discard_draft(&mut self) {
        self.draft = None;
    }

    pub fn apply_draft(&mut self) -> Value {
        let Some(draft) = &self.draft else {
            return failure("no draft is selected");
        };
        if draft.revision() != self.revision() {
            self.status = "draft is stale; discard it and reselect".into();
            return failure("draft is stale; discard it and reselect");
        }
        if let Err(message) = draft.validate() {
            self.status = message.clone();
            return failure(&message);
        }
        let request = match draft {
            EditDraft::NodeName { id, value, .. } => {
                json!({"op":"node.rename", "id":id, "name":value})
            }
            EditDraft::Can3 { target, revision, edit } => {
                let mut request = target.request();
                request["expectedRevision"] = json!(revision);
                match edit {
                    Can3ScalarDraft::Anchor { value, .. } => {
                        request["op"] = json!("live2d.animation.key.set");
                        request["value"] = json!(value);
                    }
                    Can3ScalarDraft::Handle { side, value, .. } => {
                        request["op"] = json!("live2d.animation.handle.set");
                        request["side"] = json!(side.as_str());
                        request["frame"] = json!(value.frame);
                        request["value"] = json!(value.value);
                    }
                    Can3ScalarDraft::CurveType { value, .. } => {
                        request["op"] = json!("live2d.animation.curve_type.set");
                        request["type"] = json!(value.as_str());
                    }
                }
                request
            }
            EditDraft::Can3SoundVolume { scene_guid, track_guid, revision, value, .. } =>
                json!({"op":"live2d.animation.sound_volume.set","sceneGuid":scene_guid,
                    "trackGuid":track_guid,"value":value,"expectedRevision":revision}),
        };
        let response = self.session.handle_request(&request);
        if response["succeeded"].as_bool() == Some(true) {
            self.draft = None;
            self.refresh();
            self.pause();
            self.status = "applied".into();
        } else {
            self.status = response["message"]
                .as_str()
                .unwrap_or("apply failed")
                .to_owned();
        }
        response
    }

    pub fn core_request(&mut self, request: &Value) -> Value {
        self.core_prepared(request, None)
    }

    fn core_prepared(&mut self, request: &Value, rig: Option<crate::portrait::iki::Rig>) -> Value {
        let discard = replaces_document(request) && std::mem::take(&mut self.discard_unsaved);
        if let Err(message) = file_op_gate(self.draft_dirty(), self.modified() && !discard, request) {
            self.status = message.clone();
            return failure(&message);
        }
        let replaced = replaces_document(request);
        let response = self.session.handle_ready_request(request, None, rig);
        self.reconcile_playback(request, response["succeeded"].as_bool() == Some(true));
        if replaced && response["succeeded"].as_bool() == Some(true) {
            // The old target is gone; only clean drafts can reach this point.
            self.draft = None;
            self.selection.clear();
        }
        self.refresh_after(request);
        self.note(&response);
        response
    }

    /// Use the exact result the user approved, even if the source changed during confirmation.
    pub fn import_iki(&mut self, rig: crate::portrait::iki::Rig, discard: bool) -> Result<(), String> {
        self.allow_replace_unsaved(discard);
        let result = self.core_prepared(&json!({"op":"import.inp"}), Some(rig));
        if result["succeeded"] == true { Ok(()) }
        else { Err(result["message"].as_str().unwrap_or("Iki import failed").to_owned()) }
    }

    /// Runs `run` for `caller`, as `Session::with_caller` does.
    pub fn with_caller<R>(&mut self, caller: Caller, run: impl FnOnce(&mut Self) -> R) -> R {
        crate::caller::scoped(self, caller, |controller| &mut controller.session.caller, run)
    }

    /// Whose requests the session runs from now on. Returns the caller before.
    pub fn set_caller(&mut self, caller: Caller) -> Caller {
        std::mem::replace(&mut self.session.caller, caller)
    }

    /// The Studio link of the session, for the threads that serve this editor's clients.
    pub fn studio(&self) -> &Arc<crate::studio_host::StudioLink> {
        self.session.studio()
    }

    /// The document fields of the state the event hub observes, from the last snapshot: cheap enough for every frame.
    /// The window fills in the rest, `op` and `client` included.
    pub fn host_state(&self) -> crate::events::HostState {
        crate::events::HostState {
            revision: self.revision(),
            format: self.snapshot["documentFormat"].as_str().unwrap_or_default().to_owned(),
            project_path: self.session.file_path.clone(),
            modified: self.modified(),
            pose_revision: self.session.pose_revision,
            ..Default::default()
        }
    }

    pub fn mcp_request(&mut self, request: &Value) -> Option<Value> {
        self.mcp_request_guarded(request, &mut |_| Ok(()))
    }

    fn mcp_request_guarded(
        &mut self,
        request: &Value,
        guard: &mut dyn FnMut(&Value) -> Result<(), String>,
    ) -> Option<Value> {
        self.mcp_request_guarded_with_prepared(request, false, &mut |call, _| guard(call))
    }

    fn mcp_request_guarded_with_prepared(
        &mut self, request: &Value, prepare_exports: bool,
        guard: &mut dyn FnMut(&Value, Result<Option<crate::export::ExportConsent<'_>>, String>) -> Result<(), String>,
    ) -> Option<Value> {
        let dirty = self.draft_dirty() || self.panel_drafts;
        let (modified, revision) = (self.modified(), self.revision());
        let mut replaced = false;
        let mut command = None;
        let refusal = self.replacement_refusal.clone();
        let response = crate::mcp::handle_mcp(&mut self.session, request, |session, core| {
            let prepared = if prepare_exports && (core["op"] == "export.gltf" || request.get("id").is_some_and(|id| !id.is_null())) {
                match core["op"].as_str() {
                    Some("export.video.start") => session.prepare_video_export(core).and_then(|mut video| {
                        video.resolve_program()?; Ok(Some(crate::export_ops::PreparedExport::Video(video)))
                    }),
                    Some("export.collect") => session.prepare_collection(core).map(|plan| Some(crate::export_ops::PreparedExport::Collection(plan))),
                    Some("export.gltf") => session.prepare_gltf_export(core).map(|plan| Some(crate::export_ops::PreparedExport::Gltf(plan))),
                    Some("depth.draw.export_png") => session.prepare_depth_png_export(core).map(|plan| Some(crate::export_ops::PreparedExport::DepthPng(plan))),
                    Some("automesh.preset.save" | "automesh.preset.delete" | "physics.preset.save" | "physics.preset.delete"
                        | "live2d.physics3.preset.save" | "live2d.physics3.preset.delete"
                        | "animation.template.save" | "animation.template.delete") => session.prepare_store_write(core).map(|plan| Some(crate::export_ops::PreparedExport::Store(plan))),
                    _ => Ok(None),
                }
            } else { Ok(None) };
            guard(core, prepared.as_ref().map(|plan| plan.as_ref().map(|plan| plan.consent())).map_err(Clone::clone))?;
            let prepared = prepared?;
            if replaces_document(core) {
                if let Some(refusal) = &refusal {
                    return Err(refusal.clone());
                }
            }
            client_file_op_gate(dirty, modified, revision, core)
                .map_err(|error| session.fail(error.code, error.message, error.details))?;
            command = Some(core.clone());
            Ok(prepared)
        }, |core, succeeded| {
            replaced |= succeeded && replaces_document(core);
        });
        if let Some(command) = command {
            // Notifications have no result; state changes still invalidate play intent.
            let succeeded = response
                .as_ref()
                .is_some_and(|response| response["result"]["isError"].as_bool() == Some(false));
            self.reconcile_playback(&command, succeeded || response.is_none());
            self.refresh_after(&command);
        } else {
            self.refresh();
        }
        if replaced {
            self.draft = None;
            self.selection.clear();
            self.document_replaced = true;
        }
        if let Some(response) = &response {
            if let Some(result) = response.get("result") {
                if result["isError"].as_bool() == Some(true) {
                    self.status = result["content"][0]["text"]
                        .as_str()
                        .unwrap_or("tool failed")
                        .to_owned();
                }
            }
        }
        response
    }

    /// `mcp_request` for a host with a window. `window` answers the `editor.*` requests (the editor state
    /// resource and the editor tools) with their result: the state, read through `editor_state`, for those
    /// that answer with it. `mcp_request` alone answers them as a host without a window does.
    /// `guard` may refuse a normalized operation before dispatch, after envelope and argument validation.
    pub fn mcp_request_with(
        &mut self,
        request: &Value,
        guard: &mut dyn FnMut(&Value) -> Result<(), String>,
        window: &mut dyn FnMut(&mut Self, &Value) -> Result<Value, String>,
    ) -> Option<Value> {
        self.mcp_request_with_prepared(request, false, &mut |call, _| guard(call), window)
    }

    pub fn mcp_request_with_prepared(
        &mut self, request: &Value, prepare_exports: bool,
        guard: &mut dyn FnMut(&Value, Result<Option<crate::export::ExportConsent<'_>>, String>) -> Result<(), String>,
        window: &mut dyn FnMut(&mut Self, &Value) -> Result<Value, String>,
    ) -> Option<Value> {
        let Some(call) = crate::mcp::editor_request(request) else {
            return self.mcp_request_guarded_with_prepared(request, prepare_exports, guard);
        };
        // What the window itself asks the session is not for the client, so it is answered in full.
        let caller = self.set_caller(Caller::default());
        let outcome = match call {
            Ok(call) => guard(&call, Ok(None)).and_then(|()| window(self, &call)),
            // Nothing ran yet, so only the arguments can be wrong.
            Err(message) => {
                let error = classify(message);
                let code = if error.code == "operation_failed" { "invalid_argument" } else { error.code };
                Err(self.refuse(ApiError { code, ..error }))
            }
        };
        self.set_caller(caller);
        if let Err(message) = &outcome {
            self.status = message.clone();
        }
        crate::mcp::editor_reply(request, outcome)
    }

    /// The editor state resource: the session's document facts plus `window`, what only the window holds.
    /// `include` is the list of parts `editor_state` was asked for, or null for all of them.
    pub fn editor_state(&self, window: Value, include: &Value) -> Value {
        let mut state = crate::mcp::editor_state(&self.session, Some(window));
        crate::mcp_editor_tools::keep_included(&mut state, include);
        state
    }

    /// The `editor.*` request of a call to an editor tool, or of a read of the editor state; `None` for the rest.
    pub fn editor_call(message: &Value) -> Option<Result<Value, String>> {
        crate::mcp::editor_request(message)
    }

    /// The answer to the message that [`Self::editor_call`] took apart.
    pub fn editor_reply(message: &Value, outcome: Result<Value, String>) -> Option<Value> {
        crate::mcp::editor_reply(message, outcome)
    }

    /// Keeps the code and the details of a refusal whose message is all that an operation returns.
    pub fn refuse(&mut self, error: ApiError) -> String {
        self.session.fail(error.code, error.message, error.details)
    }

    /// The error that [`Self::refuse`] kept, if `message` is all that came back of it.
    pub fn refused(&mut self, message: &str) -> Option<ApiError> {
        self.session.failure.take().filter(|error| error.message == message)
    }

    /// The whole error behind the message of the last refusal.
    pub fn failure(&mut self, message: String) -> ApiError {
        self.session.failure(message)
    }

    /// A document replacement an editor tool asks for, under the gate `mcp_request` puts on `open`: an open
    /// draft refuses it, and so do unsaved changes that `call` does not give up. The tool runs the window's
    /// post-replacement step itself, at the point its own order needs, so this does not raise
    /// `take_document_replaced`.
    pub fn replace_document(&mut self, request: &Value, call: &Value) -> Result<(), String> {
        client_file_op_gate(self.draft_dirty() || self.panel_drafts, self.modified(), self.revision(), call)
            .map_err(|error| self.refuse(error))?;
        self.discard_unsaved = call["discardUnsaved"] == true;
        let response = self.core_request(request);
        if response["succeeded"].as_bool() != Some(true) {
            return Err(response["message"].as_str().unwrap_or("request failed").to_owned());
        }
        Ok(())
    }

    /// Whether an MCP request to the core (`new`, `open`, an import) replaced the document since the last call.
    pub fn take_document_replaced(&mut self) -> bool {
        std::mem::take(&mut self.document_replaced)
    }

    /// Path the open document saves to; `None` for a new document.
    pub fn project_path(&self) -> Option<&std::path::Path> {
        self.session.file_path.as_deref()
    }

    /// Reads shared video host state without rebuilding the document snapshot.
    pub fn video_reads(&mut self) -> (Value, Value) {
        (self.session.op_export_video_probe_status(), self.session.video_command_preview().clone())
    }

    /// Runs a backend that drives the session directly (export, autosave) and refreshes the snapshot.
    /// Callers that move the animation preview should `pause` first.
    pub fn with_session<T>(&mut self, run: impl FnOnce(&mut Session) -> T) -> T {
        let output = run(&mut self.session);
        self.refresh();
        output
    }

    pub fn can_close(&self) -> bool {
        !self.draft_dirty() && !self.panel_drafts && self.snapshot["modified"].as_bool() != Some(true)
    }

    pub fn has_background_work(&self) -> bool {
        self.session.has_background_work()
    }

    fn revision(&self) -> u64 {
        self.snapshot["revision"].as_u64().unwrap_or(0)
    }

    fn modified(&self) -> bool {
        self.snapshot["modified"].as_bool() == Some(true)
    }

    fn refresh_after(&mut self, request: &Value) {
        match request["op"].as_str() {
            Some("render" | "bounds" | "scene.geometry" | "scene.evaluate" | "animation.seek" | "animation.advance"
                | "value.set" | "values.set" | "live2d.parameter.set" | "physics.step") => self.refresh_preview(),
            Some(op) if crate::operation_effect(op) == Some("-") => self.refresh_preview(),
            _ => self.refresh(),
        }
    }

    /// A playback tick or read-only preview leaves the document and selection intact.
    /// Never reuse an old model across edits, document replacement or a borrowed panel snapshot.
    fn refresh_preview(&mut self) {
        if let Some(current) = Arc::get_mut(&mut self.snapshot) {
            let mut fresh = self.session.with_caller(Caller::default(), |session| session.snapshot_state());
            fresh["model"] = current["model"].take();
            *current = fresh;
        } else {
            self.refresh();
        }
    }

    fn refresh(&mut self) {
        // The window reads this, whatever the caller of the moment asked for.
        self.snapshot = Arc::new(self.session.with_caller(Caller::default(), |session| session.snapshot()));
        if self.snapshot["documentFormat"].as_str() != Some("inx") {
            self.selection.clear();
        } else {
            let model = &self.snapshot["model"]["nodes"];
            self.selection.ids.retain(|id| find_node(model, *id).is_some());
            self.selection.range.retain(|id| find_node(model, *id).is_some());
            if self.selection.anchor.is_some_and(|id| find_node(model, id).is_none()) {
                self.selection.anchor = None;
            }
        }
    }

    fn reconcile_playback(&mut self, request: &Value, succeeded: bool) {
        if !self.playing() {
            return;
        }
        let current = self.session.snapshot_state();
        let changed = [
            "revision",
            "animation",
            "motion3",
            "nativePlayback",
            "values",
            "physics",
            "nativePose",
            "nativePhysics",
            "previewDeformation",
        ]
        .iter()
        .any(|key| current[key] != self.snapshot[key]);
        let runtime_preview = matches!(
            request["op"].as_str(),
            Some(
                "animation.seek"
                    | "animation.advance"
                    | "animation.reset"
                    | "value.set"
                    | "motion3.seek"
                    | "motion3.advance"
                    | "motion3.reset"
                    | "live2d.animation.seek"
                    | "live2d.animation.advance"
                    | "live2d.animation.reset"
                    | "live2d.parameter.set"
                    | "live2d.expression.apply"
                    | "live2d.expression.reset"
                    | "live2d.pose.attach" | "live2d.pose.reset" | "live2d.pose.step"
                    | "live2d.physics.attach" | "live2d.physics.reset" | "live2d.physics.step"
                    | "live2d.physics.options.set" | "live2d.physics.stabilize"
                    | "physics.step"
                    | "physics.reset"
                    | "rig.preview_deform"
            )
        );
        if changed || (succeeded && runtime_preview) {
            self.pause();
        }
    }

    fn note(&mut self, response: &Value) {
        self.status = if response["succeeded"].as_bool() == Some(true) {
            "ok".into()
        } else {
            response["message"]
                .as_str()
                .unwrap_or("operation failed")
                .to_owned()
        };
    }
}

fn preorder_ids(node: &Value, out: &mut Vec<u64>) {
    if let Some(id) = node["uuid"].as_u64() {
        out.push(id);
    }
    for child in node["children"].as_array().into_iter().flatten() {
        preorder_ids(child, out);
    }
}

/// Class shared by all `ids` of `model`, or `None` when they differ, one is missing or `ids` is empty.
pub fn common_node_type(model: &Value, ids: &[u64]) -> Option<String> {
    let mut common: Option<&str> = None;
    for id in ids {
        let kind = find_node(&model["nodes"], *id)?["type"].as_str().unwrap_or("Node");
        match common {
            None => common = Some(kind),
            Some(seen) if seen == kind => {}
            Some(_) => return None,
        }
    }
    common.map(str::to_owned)
}

/// Parameters of `model` with a binding on node `id`, in model order.
pub fn parameter_usage(model: &Value, id: u64) -> Vec<ParameterUse> {
    u32::try_from(id)
        .map(|id| crate::nodes::parameter_usage(model, id))
        .unwrap_or_default()
}

/// Parent and child index for dropping `moving` at `site` (see [`DropSite`]); `Ok(None)` when the
/// drop would leave the tree as it is, `Err` with the reason when it is not allowed.
pub fn resolve_node_drop(model: &Value, moving: &[u64], site: DropSite) -> Result<Option<(u64, usize)>, String> {
    let moving = moving
        .iter()
        .map(|id| u32::try_from(*id).map_err(|_| format!("node {id} was not found")))
        .collect::<Result<Vec<_>, _>>()?;
    crate::nodes::resolve_drop(model, &moving, site)
        .map(|drop| drop.map(|(parent, index)| (u64::from(parent), index)))
}

fn failure(message: &str) -> Value {
    json!({
        "succeeded": false,
        "status": "error",
        "message": message,
        "result": null,
    })
}

fn find_node(value: &Value, id: u64) -> Option<&Value> {
    if value.get("uuid").and_then(Value::as_u64) == Some(id) {
        return Some(value);
    }
    value
        .get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_viewport_keeps_a_short_inx_loop_moving_without_changing_explicit_steps() {
        let mut editor = EditorController::new();
        for request in [
            json!({"op":"animation.create", "name":"Turn"}),
            json!({"op":"animation.set", "name":"Turn", "length":17, "timestep":1.0 / 24.0}),
        ] {
            assert_eq!(editor.core_request(&request)["succeeded"], true);
        }
        assert_eq!(editor.play("Turn")["succeeded"], true);
        let initial = editor.snapshot()["history"].clone();
        for (elapsed, expected) in [(1.1, 1.0), (1.6, 2.0), (1.3, 3.0), (1.1, 4.0), (0.125, 7.0)] {
            let response = editor.tick_viewport(elapsed, true).unwrap();
            let frame = response["result"]["animation"]["frame"].as_f64().unwrap();
            assert!((frame - expected).abs() < 1e-5, "{frame} vs {expected}");
            assert_eq!(editor.snapshot()["history"], initial);
        }
        assert_eq!(editor.tick(1.1, true).unwrap()["result"]["animation"]["frame"], 0.0);
        let end = editor.tick_viewport(1.1, false).unwrap();
        assert_eq!(end["result"]["animation"]["frame"], 16.0);
        assert!(!editor.playing());
        let edited = editor.core_request(&json!({"op":"animation.set", "name":"Turn",
            "length":10, "timestep":0.125, "leadIn":2, "leadOut":6}));
        assert_eq!(edited["succeeded"], true);
        assert_eq!(editor.play("Turn")["succeeded"], true);
        for (elapsed, expected) in [(0.25, 2.0), (0.5, 3.0), (0.7, 4.0), (0.5, 5.0), (0.5, 2.0)] {
            let response = editor.tick_viewport(elapsed, true).unwrap();
            assert_eq!(response["result"]["animation"]["frame"], expected);
        }
    }

    #[test]
    fn setting_values_keeps_the_model_that_the_window_has_read() {
        let mut controller = EditorController::new();
        let model = |controller: &EditorController| controller.snapshot()["model"]["nodes"]["name"].as_str().unwrap().as_ptr();
        for (op, kept) in [("value.set", true), ("values.set", true), ("node.rename", false)] {
            let before = model(&controller);
            controller.refresh_after(&json!({"op": op}));
            assert_eq!(model(&controller) == before, kept, "{op}");
        }
    }

    #[test]
    fn panels_keep_their_snapshot_while_playback_reuses_only_the_unchanged_model() {
        let mut controller = EditorController::new();
        let panel = controller.shared_snapshot();
        assert!(Arc::ptr_eq(&panel, &controller.shared_snapshot()));
        let created = controller.core_request(&json!({"op":"animation.create","name":"Turn"}));
        assert_eq!(created["succeeded"], true);
        assert!(panel["model"]["animations"]["Turn"].is_null());
        let before = controller.shared_snapshot();
        assert!(before["model"]["animations"]["Turn"].is_object());
        assert!(!Arc::ptr_eq(&panel, &before));
        assert_eq!(controller.play("Turn")["succeeded"], true);
        assert!(before["animation"].is_null());
        assert_eq!(controller.snapshot(), &controller.session.snapshot());
        let model = &controller.snapshot()["model"]["nodes"] as *const Value;
        let full = controller.tick(0.01, true).unwrap();
        assert_eq!(full["succeeded"], true);
        assert_eq!(&full["result"], controller.snapshot());
        assert_eq!(model, &controller.snapshot()["model"]["nodes"] as *const Value);
        assert_eq!(controller.snapshot(), &controller.session.snapshot());
        let playing = controller.shared_snapshot();
        let previous = playing["animation"].clone();
        let compact = controller.tick_viewport(0.02, true).unwrap();
        assert_eq!(compact["succeeded"], true);
        assert_eq!(compact["result"]["animation"], controller.snapshot()["animation"]);
        assert!(compact["result"].get("model").is_none());
        assert_ne!(controller.snapshot()["animation"], previous);
        assert_eq!(playing["animation"], previous);
        assert_eq!(controller.snapshot(), &controller.session.snapshot());
        let seek = json!({"jsonrpc":"2.0", "id":1, "method":"tools/call", "params":{
            "name":"animation_seek", "arguments":{"name":"Turn", "frame":3, "compact":true}
        }});
        let response = controller.mcp_request(&seek).unwrap();
        assert_eq!(response["result"]["isError"], false, "{response}");
        assert_eq!(controller.snapshot(), &controller.session.snapshot());
        assert_eq!(controller.snapshot()["animation"]["frame"], 3.0);
        let mut advance = json!({"jsonrpc":"2.0", "id":2, "method":"tools/call", "params":{
            "name":"animation_advance", "arguments":{"dt":0.01, "compact":true}
        }});
        let response = controller.mcp_request(&advance).unwrap();
        assert_eq!(response["result"]["isError"], false, "{response}");
        let state = &response["result"]["structuredContent"];
        assert!(state.get("model").is_none());
        assert_eq!(state["animation"], controller.snapshot()["animation"]);
        assert!(state["animation"]["frame"].as_f64().unwrap() > 3.0);
        assert_eq!(controller.snapshot(), &controller.session.snapshot());
        let paused = controller.shared_snapshot();
        advance["params"]["arguments"]["compact"] = json!("true");
        assert_eq!(controller.mcp_request(&advance).unwrap()["result"]["isError"], true);
        assert_eq!(controller.snapshot(), paused.as_ref());
        assert_eq!(controller.core_request(&json!({"op":"undo"}))["succeeded"], true);
        assert_eq!(controller.snapshot(), &controller.session.snapshot());
        assert!(controller.snapshot()["model"]["animations"]["Turn"].is_null());
    }

    fn replacement_controller(revision: u64) -> EditorController {
        let mut controller = EditorController::new();
        let mut model = crate::empty_model();
        model["nodes"]["name"] = json!("Old root");
        assert_eq!(controller.core_request(&json!({"op":"new", "model":model}))["succeeded"], true);
        controller.with_session(|session| session.revision = revision);
        let root = controller.snapshot()["model"]["nodes"]["uuid"].as_u64().unwrap();
        controller.select_nodes(&[root]).unwrap();
        controller.select_node(root).unwrap();
        assert!(!controller.draft_dirty());
        controller
    }

    fn replacement_call(id: Option<Value>, name: &str, arguments: Value) -> Value {
        let mut call = json!({"jsonrpc":"2.0", "method":"tools/call", "params":{"name":name, "arguments":arguments}});
        if let Some(id) = id {
            call["id"] = id;
        }
        call
    }

    fn assert_success_reply(id: &Option<Value>, response: &Option<Value>) {
        if let Some(id) = id {
            let response = response.as_ref().unwrap();
            assert_eq!(&response["id"], id);
            assert_eq!(response["result"]["isError"], false);
        } else {
            assert!(response.is_none());
        }
    }

    fn node_draft(controller: &EditorController) -> (u64, String, String) {
        match controller.draft_view() {
            Some(DraftView::NodeName { id, original, value }) => (id, original.to_owned(), value.to_owned()),
            _ => panic!("expected the retained node draft"),
        }
    }

    #[test]
    fn prepared_clipboard_actions_reject_selection_and_clipboard_changes_without_revision_change() {
        let mut controller = EditorController::new();
        let root = controller.snapshot()["model"]["nodes"]["uuid"].as_u64().unwrap();
        let mut children = Vec::new();
        for name in ["First", "Second"] {
            let created = controller.core_request(&json!({"op":"node.create","className":"Node","parents":[root],"name":name}));
            assert_eq!(created["succeeded"], true, "{created}");
            children.push(created["result"]["created"][0]["uuid"].as_u64().unwrap());
        }
        controller.select_nodes(&[children[0]]).unwrap();
        let copy = controller.prepare_node_clipboard(NodeClipboardAction::Copy).unwrap();
        let revision = controller.snapshot()["revision"].clone();
        controller.select_nodes(&[children[1]]).unwrap();
        assert!(!controller.node_clipboard_is_current(&copy));
        assert_eq!(controller.apply_prepared_node_clipboard(copy)["succeeded"], false);
        controller.select_nodes(&[children[0]]).unwrap();
        assert_eq!(controller.node_action(NodeAction::Copy)["succeeded"], true);
        controller.select_nodes(&[root]).unwrap();
        let paste = controller.prepare_node_clipboard(NodeClipboardAction::Paste).unwrap();
        controller.select_nodes(&[children[1]]).unwrap();
        assert_eq!(controller.node_action(NodeAction::Copy)["succeeded"], true);
        controller.select_nodes(&[root]).unwrap();
        assert_eq!(controller.snapshot()["revision"], revision);
        assert!(!controller.node_clipboard_is_current(&paste));
        let before = controller.snapshot().clone();
        assert_eq!(controller.apply_prepared_node_clipboard(paste)["succeeded"], false);
        assert_eq!(controller.snapshot(), &before);
    }

    #[test]
    fn prepared_paste_compares_full_clipboard_and_preserves_shared_selection_reconciliation() {
        let mut controller = EditorController::new();
        let root = controller.snapshot()["model"]["nodes"]["uuid"].as_u64().unwrap();
        let created = controller.core_request(&json!({"op":"node.create","className":"Node","parents":[root],"name":"Source"}));
        assert_eq!(created["succeeded"], true, "{created}");
        let node = created["result"]["created"][0]["uuid"].as_u64().unwrap();
        controller.select_nodes(&[node]).unwrap();
        assert_eq!(controller.node_action(NodeAction::Copy)["succeeded"], true);
        controller.select_nodes(&[root]).unwrap();
        let stale = controller.prepare_node_clipboard(NodeClipboardAction::Paste).unwrap();
        let summary = controller.snapshot()["clipboard"].clone();
        controller.with_session(|session| session.clipboard[0].node["opacity"] = json!(0.25));
        assert_eq!(controller.snapshot()["clipboard"], summary);
        assert!(!controller.node_clipboard_is_current(&stale), "clipboard summaries are not the captured payload");
        let paste = controller.prepare_node_clipboard(NodeClipboardAction::Paste).unwrap();
        let response = controller.apply_prepared_node_clipboard(paste);
        assert_eq!(response["succeeded"], true, "{response}");
        let pasted = response["result"]["created"][0]["uuid"].as_u64().unwrap();
        assert_eq!(controller.selected_nodes(), &[pasted]);
        let cut = controller.prepare_node_clipboard(NodeClipboardAction::Cut).unwrap();
        assert_eq!(controller.apply_prepared_node_clipboard(cut)["succeeded"], true);
        assert!(controller.selected_nodes().is_empty());
    }

    #[test]
    fn prepared_paste_rejects_hidden_world_and_absolute_z_changes_after_actual_copy() {
        for field in ["translation","zsort"] {
            let mut controller=EditorController::new();
            let root=controller.snapshot()["model"]["nodes"]["uuid"].as_u64().unwrap();
            let mut create=|parent,name| {
                let result=controller.core_request(&json!({"op":"node.create","className":"Node","parents":[parent],"name":name}));
                assert_eq!(result["succeeded"],true,"{result}");
                result["result"]["created"][0]["uuid"].as_u64().unwrap()
            };
            let parent=create(root,"Parent");let child=create(parent,"Child");
            assert_eq!(controller.core_request(&json!({"op":"node.copy","nodes":[child]}))["succeeded"],true);
            controller.select_nodes(&[root]).unwrap();
            let before=controller.prepare_node_clipboard(NodeClipboardAction::Paste).unwrap();
            let summary=controller.snapshot()["clipboard"].clone();
            let mut change=json!({"op":"node.transform","id":parent});
            change[field]=if field == "translation" {json!([7.0,0.0,0.0])} else {json!(7.0)};
            assert_eq!(controller.core_request(&change)["succeeded"],true);
            assert!(controller.node_clipboard_is_current(&before),"the model edit alone must not impersonate a Copy");
            let revision=controller.snapshot()["revision"].clone();
            assert_eq!(controller.core_request(&json!({"op":"node.copy","nodes":[child]}))["succeeded"],true);
            let after=controller.prepare_node_clipboard(NodeClipboardAction::Paste).unwrap();
            assert_eq!(controller.snapshot()["revision"],revision,"Copy must not change document revision");
            assert_eq!(controller.snapshot()["clipboard"],summary);
            assert_eq!(before.clipboard.as_ref().unwrap()[0].node,after.clipboard.as_ref().unwrap()[0].node);
            assert_ne!(before.clipboard,after.clipboard,"hidden captured field: {field}");
            assert!(!controller.node_clipboard_is_current(&before));
            let model=controller.snapshot()["model"].clone();
            assert_eq!(controller.apply_prepared_node_clipboard(before)["succeeded"],false);
            assert_eq!(controller.snapshot()["model"],model);
            let pasted=controller.apply_prepared_node_clipboard(after);
            assert_eq!(pasted["succeeded"],true,"{field}: {pasted}");
            let id=pasted["result"]["created"][0]["uuid"].as_u64().unwrap();
            let node=controller.snapshot()["model"]["nodes"]["children"].as_array().unwrap().iter().find(|node|node["uuid"] == id).unwrap();
            if field == "translation" {assert_eq!(node["transform"]["trans"][0],7.0);} else {assert_eq!(node["zsort"],7.0);}
        }
    }

    #[test]
    fn mcp_document_replacement_at_saturated_revision_clears_old_targets() {
        for id in [None, Some(Value::Null), Some(json!(7)), Some(json!("new-request"))] {
            let mut controller = replacement_controller(u64::MAX);
            let response = controller.mcp_request(&replacement_call(id.clone(), "new", json!({})));
            assert_success_reply(&id, &response);
            assert_eq!(controller.snapshot()["revision"], u64::MAX);
            assert_eq!(controller.snapshot()["model"]["nodes"]["name"], "Root");
            assert!(controller.draft_view().is_none(), "successful replacement retained an old draft for {id:?}");
            assert!(controller.selected_nodes().is_empty());
            assert!(controller.take_document_replaced());
            assert!(!controller.take_document_replaced());
        }
    }

    #[test]
    fn mcp_same_path_reopen_at_saturated_revision_still_replaces_document() {
        let directory = crate::test_scratch::scratch(std::env::temp_dir().join(format!(
            "soul2d-mcp-replacement-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
        )));
        std::fs::create_dir_all(&directory).unwrap();
        for (name, field) in [("open", "path"), ("FileCommand_OpenFile", "file")] {
            for (case, id) in [None, Some(Value::Null), Some(json!(8)), Some(json!("open-request"))].into_iter().enumerate() {
                let path = directory.join(format!("{name}-{case}.inx"));
                let mut controller = replacement_controller(u64::MAX);
                assert_eq!(controller.core_request(&json!({"op":"save", "path":path}))["succeeded"], true);
                let before = controller.snapshot().clone();
                let before_path = controller.project_path().unwrap().to_owned();
                let mut arguments = json!({});
                arguments[field] = json!(path);
                let response = controller.mcp_request(&replacement_call(id.clone(), name, arguments));
                assert_success_reply(&id, &response);
                assert_eq!(controller.snapshot(), &before);
                assert_eq!(controller.project_path(), Some(before_path.as_path()));
                assert!(controller.draft_view().is_none(), "same-state reopen retained an old draft for {id:?}");
                assert!(controller.selected_nodes().is_empty());
                assert!(controller.take_document_replaced());
                assert!(!controller.take_document_replaced());
            }
        }
    }

    #[test]
    fn mcp_failed_or_refused_replacements_keep_document_targets_and_pending_notice() {
        let missing = std::env::temp_dir().join(format!(
            "soul2d-mcp-missing-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
        ));
        assert!(!missing.exists());
        for id in [None, Some(Value::Null), Some(json!(9)), Some(json!("refused-request"))] {
            for reason in ["invalid-model", "missing-file", "guard", "draft", "panel", "replacement", "unsaved"] {
                let mut controller = replacement_controller(u64::MAX);
                let mut request = replacement_call(id.clone(), "new", json!({}));
                match reason {
                    "invalid-model" => request["params"]["arguments"] = json!({"model":null}),
                    "missing-file" => request = replacement_call(id.clone(), "open", json!({"path":missing})),
                    "draft" => controller.set_draft_name("Unsaved draft".into()),
                    "panel" => controller.panel_drafts = true,
                    "replacement" => controller.replacement_refusal = Some("Pending dialog".into()),
                    "unsaved" => {
                        assert_eq!(controller.core_request(&json!({"op":"node.create", "className":"Node", "name":"Changed"}))["succeeded"], true);
                    }
                    _ => {}
                }
                let before = controller.snapshot().clone();
                let selected = controller.selected_nodes().to_vec();
                let draft = node_draft(&controller);
                let response = controller.mcp_request_guarded(&request, &mut |_| {
                    if reason == "guard" { Err("Denied by guard".into()) } else { Ok(()) }
                });
                if id.is_some() {
                    let response = response.unwrap();
                    assert_eq!(response["id"], id.as_ref().unwrap().clone());
                    assert_eq!(response["result"]["isError"], true, "{reason}");
                } else {
                    assert!(response.is_none(), "{reason}");
                }
                assert_eq!(controller.snapshot(), &before, "{reason}");
                assert_eq!(controller.selected_nodes(), &selected, "{reason}");
                assert_eq!(node_draft(&controller), draft, "{reason}");
                assert!(!controller.take_document_replaced(), "{reason}");
            }
        }
        let mut controller = replacement_controller(0);
        let response = controller.mcp_request(&replacement_call(None, "new", json!({})));
        assert!(response.is_none());
        let response = controller.mcp_request(&replacement_call(None, "open", json!({"path":missing})));
        assert!(response.is_none());
        let response = controller.mcp_request(&replacement_call(None, "history_summary", json!({})));
        assert!(response.is_none());
        assert!(controller.take_document_replaced());
        assert!(!controller.take_document_replaced());
    }

    #[test]
    fn mcp_successful_non_replacement_does_not_retire_document_targets() {
        for id in [None, Some(Value::Null), Some(json!(10)), Some(json!("read-request"))] {
            let mut controller = replacement_controller(u64::MAX);
            let before = controller.snapshot().clone();
            let selected = controller.selected_nodes().to_vec();
            let draft = node_draft(&controller);
            let response = controller.mcp_request(&replacement_call(id.clone(), "history_summary", json!({})));
            assert_success_reply(&id, &response);
            assert_eq!(controller.snapshot(), &before);
            assert_eq!(controller.selected_nodes(), &selected);
            assert_eq!(node_draft(&controller), draft);
            assert!(!controller.take_document_replaced());
        }
    }
}
