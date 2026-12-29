//! The small editor windows and the top menu bar: settings, welcome, about, command palette, texture
//! viewer, flip pair configuration and a path prompt for the menu's Open / Save As / Import entries.
//!
//! Port of source/soul2d/windows/{settings,welcome,about,texviewer,flipconfig,command_browser}.d,
//! widgets/mainmenu.d and commands/viewport/palette.d. The module sits beside `editor_ui` and cannot see
//! its private state, so [`Windows::show`] gets what it needs in a [`Host`] and answers with
//! [`Request`]s that `editor_ui` carries out. MCP calls travel the same way: the window emits
//! `Request::Mcp` and the answer comes back through [`Windows::deliver`].

use eframe::egui;
use serde_json::{json, Value};
use soul2d_core::api_error::ApiError;
use soul2d_core::autosave;
use soul2d_core::editor_controller::{FlipEdit, FlipOperation, FlipSlot, FlipTextField, NodeClipboardAction, PreparedKeyValues, PreparedNodeClipboard};
use soul2d_core::i18n::LocaleEntry;
use soul2d_core::mcp_listener::McpSettings;
use soul2d_core::settings::{Chord, Platform, Settings, ShortcutRegistry};
use soul2d_core::window_shell::{self, AddressDialogOperation, AddressDialogTarget, CloseSetting};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use crate::editor_input_epoch::{InputEpoch, InputEpochs, InputRefusal};
use crate::editor_number_input::{new_input_view, try_new_input_view};
use crate::editor_agent::ObjectDiscardDocument;

mod browser;
pub(crate) use browser::BrowserTarget;

// ------------------------------------------------------------------------------------------ constants

// source/soul2d/config.d
const BANNER_ARTIST_NAME: &str = "Soul2D contributors";
const BANNER_ARTIST_PAGE: &str = "https://github.com/geekjapan/Soul2D";
const BUG_REPORT_URI: &str = "https://github.com/geekjapan/Soul2D/issues/new?template=bug-report.yml";
const FEATURE_REQ_URI: &str = "https://github.com/geekjapan/Soul2D/issues/new?template=feature_request.yml";
const WEBSITE_URI: &str = "https://github.com/geekjapan/Soul2D";
const DOCS_URI: &str = "https://github.com/geekjapan/Soul2D/blob/main/README.md";

const RECENT_KEY: &str = "prev_projects";
const RECENT_LIMIT: usize = 10;
const WELCOME_RECENT: usize = 4;
const KEY_FIRST_RUN: &str = "firstrun_complete";
const KEY_QUICK_SETUP: &str = "hasDoneQuickSetup";

const PALETTE_ID: &str = "PaletteCommand.ListCommand";

fn opens_command_browser(id: &str) -> bool {
    matches!(id, "EditCommand.ShowCommandBrowserWindow" | PALETTE_ID)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrowserAction { New, Open, Save, SaveAs, Undo, Redo, Settings, Browser, Cut, Copy, Paste, KeyAll, UnkeyAll, Palette }

impl BrowserAction {
    fn from_id(id: &str) -> Option<Self> { COMMANDS.iter().find(|row|row.0 == id).map(|row|row.4) }
}

const COMMANDS: &[(&str, &str, &str, &str, BrowserAction)] = &[
    ("FileCommand.NewFile", "File", "New", "Create new project.", BrowserAction::New),
    ("FileCommand.ShowOpenFileDialog", "File", "Open", "Show \"Open\" dialog.", BrowserAction::Open),
    ("FileCommand.ShowSaveFileDialog", "File", "Save", "Show \"Save\" dialog.", BrowserAction::Save),
    ("FileCommand.ShowSaveFileAsDialog", "File", "Save As...", "Show \"Save as\" dialog.", BrowserAction::SaveAs),
    ("EditCommand.Undo", "Edit", "Undo", "Undo last action", BrowserAction::Undo),
    ("EditCommand.Redo", "Edit", "Redo", "Redo previously undone action", BrowserAction::Redo),
    ("EditCommand.ShowSettingsWindow", "Edit", "Settings", "Show settings window", BrowserAction::Settings),
    (
        "EditCommand.ShowCommandBrowserWindow",
        "Edit",
        "Command Browser",
        "Inspect available commands and their inputs/outputs.",
        BrowserAction::Browser,
    ),
    ("NodeCommand.CutNode", "Nodes", "Cut", "Cut Node", BrowserAction::Cut),
    ("NodeCommand.CopyNode", "Nodes", "Copy", "Copy Node", BrowserAction::Copy),
    ("NodeCommand.PasteNode", "Nodes", "Paste", "Paste Node", BrowserAction::Paste),
    ("AnimationCommand.KeyAll", "Animation", "Key All", "Key every parameter on the timeline's frame", BrowserAction::KeyAll),
    ("AnimationCommand.UnkeyAll", "Animation", "Unkey All", "Delete every key on the timeline's frame", BrowserAction::UnkeyAll),
    (PALETTE_ID, "Palette", "Show Command Palette.", "Show Command Palette.", BrowserAction::Palette),
];

/// Shortcut ids this module dispatches itself; `editor_ui` handles the file and undo ones.
const OWN_SHORTCUTS: &[&str] = &[
    PALETTE_ID,
    "EditCommand.ShowSettingsWindow",
    "EditCommand.ShowCommandBrowserWindow",
    "NodeCommand.CutNode",
    "NodeCommand.CopyNode",
    "NodeCommand.PasteNode",
];

const KEEP_LAYER_FOLDER: [(&str, &str); 3] =
    [("Ask", "Always ask"), ("Preserve", "Preserve"), ("NotPreserve", "Don't preserve")];
const LAYER_GROUP_REPLACEMENT: [&str; 3] = ["Node", "MeshGroup", "DynamicComposite"];

/// CONTRIBUTORS.md as the D About window shows it, with the markdown links flattened to `name (url)`.
const CREDITS: &[(&str, &[&str])] = &[
    ("Project Managment", &["Project Creator and BDFL: seagetch (https://twitter.com/seagetch)"]),
    ("Designers", &["nijilive Logo: seagetch (https://twitter.com/seagetch)"]),
    (
        "Mascot",
        &[
            "Mascot Design: seagetch (https://twitter.com/seagetch)",
            "Mascot Model Art: DALL-E3 (https://chat.openai.com)",
            "Chibi UI Mascot: DALL-E3 (https://chat.openai.com)",
        ],
    ),
    ("Technology Used", &["Rust", "egui", "eframe", "glow", "OpenGL"]),
    ("Fonts Used", &["Noto", "Noto CJK", "OpenDyslexic", "Material Icons"]),
    ("Special Thanks", &["Inochi2D Project (https://inochi2d.com/)"]),
    (
        "Inochi2D Credits: Project Managment",
        &[
            "Project Creator and BDFL: Luna the Foxgirl (https://twitter.com/LunaFoxgirlVT)",
            "ImGui Binding Maintainer: Joshua T. Fisher (https://twitter.com/Timewatcher)",
            "UX Designer: Nethyr_UX (https://twitter.com/Nethyr_UX)",
        ],
    ),
    ("Inochi2D Credits: Designers", &["Inochi2D Logo: James Daniel (https://twitter.com/rakujira)"]),
    (
        "Inochi2D Credits: Code Contributors",
        &[
            "Asahi Lina (https://twitter.com/LinaAsahi)",
            "seagetch (https://twitter.com/seagetch)",
            "carbotaniuman (https://github.com/carbotaniuman)",
            "Grillo (https://vt.social/@grillo_delmal)",
            "Aki-nyan (https://twitter.com/lethalbit)",
            "PanzerKern (https://github.com/pankern)",
        ],
    ),
    (
        "Inochi2D Credits: Mascot",
        &[
            "Mascot Design: Kinu (https://twitter.com/Kinugitsune)",
            "Mascot Model Art: ku-ini (https://twitter.com/duckmastah)",
            "Chibi UI Mascot: いろは (https://twitter.com/iroha_matsurika)",
        ],
    ),
    ("Inochi2D Credits: Documentation", &["Luna the Foxgirl (https://twitter.com/LunaFoxgirlVT)"]),
];

// ------------------------------------------------------------------------------------------ requests

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrowserRequest {
    owner: egui::Id,
    sequence: InputEpoch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrowserReplyTarget { List(BrowserRequest), Call(BrowserRequest) }

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BrowserTimeline {
    pub name: String,
    pub fallback: Option<f64>,
    pub playhead: f64,
    pub from_preview: bool,
    pub request: Value,
}

#[derive(Debug, PartialEq)]
pub(crate) enum CapturedBrowserOperation {
    List,
    Tool(Value),
    Action(CapturedBrowserAction),
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CapturedBrowserAction {
    New, OpenPrompt, Save(String), SaveAsPrompt, Undo(Value), Redo(Value), Settings, OpenBrowser,
    Node(PreparedNodeClipboard),
    KeyAll {timeline:BrowserTimeline,values:PreparedKeyValues},
    UnkeyAll(BrowserTimeline),
}

impl CapturedBrowserAction {
    pub(crate) fn keeps_open(&self) -> bool { matches!(self,Self::OpenBrowser) }

    fn capture(action: BrowserAction, env: &Env) -> Result<Self, String> {
        Self::capture_from(action, env.snapshot, env.project, env.browser_node_capture, env.browser_keys,
            env.browser_key_values)
    }

    fn capture_from(action: BrowserAction, snapshot: &Value, project: Option<&Path>,
        node: &dyn Fn(NodeClipboardAction) -> Result<PreparedNodeClipboard,String>,
        keys: &[Option<BrowserTimeline>; 2], values: &dyn Fn() -> Result<PreparedKeyValues,String>) -> Result<Self, String> {
        Ok(match action {
            BrowserAction::New => Self::New,
            BrowserAction::Open => Self::OpenPrompt,
            BrowserAction::Save => match project {
                Some(path) => Self::Save(path.to_str().ok_or("The saved path is not UTF-8")?.to_owned()),
                None => Self::SaveAsPrompt,
            },
            BrowserAction::SaveAs => Self::SaveAsPrompt,
            BrowserAction::Undo | BrowserAction::Redo => {
                let history = snapshot["history"].as_object().ok_or("The history position is unavailable")?;
                if action == BrowserAction::Undo {Self::Undo(Value::Object(history.clone()))}
                else {Self::Redo(Value::Object(history.clone()))}
            }
            BrowserAction::Settings => Self::Settings,
            BrowserAction::Browser | BrowserAction::Palette => Self::OpenBrowser,
            BrowserAction::Cut => Self::Node(node(NodeClipboardAction::Cut)?),
            BrowserAction::Copy => Self::Node(node(NodeClipboardAction::Copy)?),
            BrowserAction::Paste => Self::Node(node(NodeClipboardAction::Paste)?),
            BrowserAction::KeyAll => Self::KeyAll {
                timeline:keys[0].clone().ok_or("The timeline target is unavailable")?,
                values:values()?,
            },
            BrowserAction::UnkeyAll => Self::UnkeyAll(keys[1].clone().ok_or("The timeline target is unavailable")?),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
struct BrowserInputCapture {
    query: String,
    chosen: Option<String>,
    args: String,
    entry: Option<Entry>,
}

#[derive(Debug, PartialEq)]
pub struct NativeBrowserRequest {
    target: BrowserReplyTarget,
    view: InputEpoch,
    document: crate::editor_agent::ObjectDiscardDocument,
    input: Option<BrowserInputCapture>,
    pub(crate) operation: CapturedBrowserOperation,
}

#[derive(Default)]
enum BrowserLocalView {
    #[default]
    Initial,
    Live(InputEpoch),
    Exhausted,
}

pub(crate) struct BrowserExecutionFrame {
    pub captured: CapturedBrowserOperation,
    pub context: BrowserExecutionContext,
}

pub(crate) struct BrowserExecutionContext {
    target: BrowserReplyTarget,
    delivery: Option<(InputEpoch, crate::editor_agent::ObjectDiscardDocument)>,
    pub transitions: usize,
    retained: BrowserRetainedResult,
}

enum BrowserRetainedResult { Publish, Keep(Option<Outcome>) }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CloseObservation { pub issued: bool }

impl CloseObservation {
    pub(crate) fn merge(&mut self, other: Self) { self.issued |= other.issued; }
}

pub struct WindowFrame { pub requests: Vec<Request>, pub close: CloseObservation }

/// Which pending MCP call an answer belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpTarget {
    AddressDialog,
    /// The `texture_get` answer for the albedo (0), emissive (1) or bump (2) slot of the viewer's Part.
    Texture(u8),
    /// An editor layout or window-visibility call from View.
    Layout,
    Viewport,
    ParameterPanel,
}

/// The File > Export entries. They run the Tools panel's exports with the panel's options and the typed path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    Image,
    Frames,
    Inp,
    Iki { prefer_keys: bool },
    /// Starts the Tools panel's background ffmpeg job with its codec and extra options.
    Video,
}

/// Settings key of the saved workspaces (Cubism "Workspace", UI01): name to the layout JSON (`editor_ui`).
pub const KEY_WORKSPACES: &str = "workspaces";

/// The saved workspaces. An error when the settings file holds the key in another shape, so that a save does not
/// write over workspaces it could not read.
pub fn saved_workspaces(store: &Settings) -> Result<BTreeMap<String, String>, String> {
    if !store.contains(KEY_WORKSPACES) {
        return Ok(BTreeMap::new());
    }
    store.get(KEY_WORKSPACES).map_err(|_| {
        format!("the {KEY_WORKSPACES:?} entry of the settings file is not a map of names to layouts; fix or remove it")
    })
}

/// The names View > Workspace and the editor state offer, sorted: only the ones the workspace tools accept (the
/// rule of `mcp.rs`), since a name edited into the settings file by hand could be neither applied nor deleted.
pub fn workspace_names(store: &Settings) -> Vec<String> {
    let usable = |name: &String| {
        !name.is_empty() && name.trim() == name && name.chars().count() <= 64 && !name.chars().any(char::is_control)
    };
    saved_workspaces(store).unwrap_or_default().into_keys().filter(usable).collect()
}

/// The panels View > Panels can hide, as (label, settings key). A missing key means shown.
pub const PANELS: [(&str, &str); 2] = [("Outline", "Outline.visible"), ("Timeline", "Timeline.visible")];

/// Whether the panel stored under `key` is shown.
pub fn panel_visible(store: &Settings, key: &str) -> bool {
    store.get_or(key, true).unwrap_or(true)
}

/// What `editor_ui` must do on behalf of a window.
#[derive(Debug, PartialEq)]
pub enum Request {
    Browser(NativeBrowserRequest),
    /// A D command id that `editor_ui` maps to its own editor action (new, save, undo, redo).
    Command(String),
    /// Open this path (goes through the autosave restore prompt).
    Open(String),
    /// File > Recent > Autosaves: open the backup under its project's path (D `incOpenProject(main, backup)`).
    OpenAutosave(autosave::AutosaveRecord),
    /// Save to this path and make it the document's path.
    SaveAs(String),
    /// A core session request, run like the toolbar's.
    Core(Value),
    /// A JSON-RPC request for the MCP endpoint; answer with [`Windows::deliver`].
    Mcp(McpTarget, Value),
    FlipRead(FlipReadRequest),
    FlipSave(FlipSaveRequest),
    SetLanguage(String),
    /// The autosave keys changed in the store.
    AutosaveChanged,
    /// `KeepLayerFolder` or `LayerGroupReplacement` changed in the store.
    ImportDefaultsChanged,
    /// The `MCP.*` keys were stored: start, restart or stop the editor's MCP server.
    McpApply,
    NodeCopy,
    NodeCut,
    NodePaste,
    /// File > Export: run this export to the typed path.
    Export(ExportKind, String),
    /// File > Import > Depth Map: open the PSD depth map window.
    OpenPsdDepth,
    /// A message for the status area.
    Notice(String),
}

/// What the editor's own MCP server is doing, for the Integration pane.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpStatus {
    /// The URL it listens on while running.
    pub url: Option<String>,
    /// The generated bearer token (never one taken from the environment).
    pub token: Option<String>,
    /// Why it is not running although enabled.
    pub error: Option<String>,
}

/// Everything a frame of the windows reads from the editor.
pub struct Host<'a> {
    /// Whether key all and unkey all can run on the timeline's frame, in that order.
    pub all_keys: [bool; 2],
    pub browser_node_capture: &'a dyn Fn(NodeClipboardAction) -> Result<PreparedNodeClipboard,String>,
    pub browser_key_values: &'a dyn Fn() -> Result<PreparedKeyValues,String>,
    pub browser_keys: &'a [Option<BrowserTimeline>; 2],
    pub snapshot: &'a Value,
    pub selected_node: Option<u64>,
    pub project_path: Option<&'a Path>,
    pub store: &'a mut Settings,
    pub store_path: Option<&'a Path>,
    pub shortcuts: &'a mut ShortcutRegistry,
    pub locales: &'a [LocaleEntry],
    pub lang: &'a str,
    pub tr: &'a dyn Fn(&str) -> String,
    pub mcp: &'a McpStatus,
}

// ------------------------------------------------------------------------------------------ recent files

/// D `incAddPrevProject`: the path goes to the front, its first earlier entry is dropped, 10 are kept.
pub fn add_recent(list: &[String], path: &str) -> Vec<String> {
    let mut rest = list.to_vec();
    if let Some(at) = rest.iter().position(|entry| entry == path) {
        rest.remove(at);
    }
    let mut out = vec![path.to_owned()];
    out.extend(rest);
    out.truncate(RECENT_LIMIT);
    out
}

pub fn recent_projects(store: &Settings) -> Vec<String> {
    store.get::<Vec<String>>(RECENT_KEY).unwrap_or_default()
}

/// The recent projects for the editor state.
pub fn recent_state(store: &Settings) -> Vec<Value> {
    recent_projects(store).iter().take(20).map(|path| json!({"path": path, "exists": Path::new(path).exists()})).collect()
}

fn remember(store: &mut Settings, store_path: Option<&Path>, path: &str) {
    // One spelling per file (`/tmp/x` and `/private/tmp/x` on macOS), when the file exists.
    let resolved = std::fs::canonicalize(path).ok().and_then(|p| p.to_str().map(str::to_owned));
    let list = add_recent(&recent_projects(store), resolved.as_deref().unwrap_or(path));
    // The recent list is a convenience: a store or disk failure must not disturb opening or saving.
    if store.set(RECENT_KEY, list).is_ok() {
        if let Some(file) = store_path {
            let _ = store.save(file);
        }
    }
}

/// Call after a document was opened from `path`.
pub fn note_opened(path: &str, store: &mut Settings, store_path: Option<&Path>) {
    remember(store, store_path, path);
}

/// Call after a core request succeeded: a `save` makes the document's path a recent project.
pub fn note_saved(request: &Value, project: Option<&Path>, store: &mut Settings, store_path: Option<&Path>) {
    if request["op"].as_str() != Some("save") {
        return;
    }
    if let Some(path) = project.and_then(Path::to_str) {
        remember(store, store_path, path);
    }
}

fn base_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_owned(), |name| name.to_string_lossy().into_owned())
}

// ------------------------------------------------------------------------------------------ settings logic

const KEY_NERD_STATS: &str = "NerdStats";
const KEY_OPEN_DYSLEXIC: &str = "useOpenDyslexic";

/// The stored `NerdStats` flag (D default off): whether the stats window is open.
pub fn nerd_stats(store: &Settings) -> bool {
    store.get_or(KEY_NERD_STATS, false).unwrap_or(false)
}

/// The stored `useOpenDyslexic` flag (D default off).
pub fn use_open_dyslexic(store: &Settings) -> bool {
    store.get_or(KEY_OPEN_DYSLEXIC, false).unwrap_or(false)
}

/// The rows of the stats window: (label, value). `dt` is the last frame's duration in seconds.
fn nerd_stats_rows(snapshot: &Value, dt: f32) -> Vec<(&'static str, String)> {
    let nodes = tree_nodes(&snapshot["model"]["nodes"]);
    let parts = nodes.iter().filter(|(_, _, kind)| kind == "Part").count();
    let animations = snapshot["model"]["animations"].as_object().map_or(0, serde_json::Map::len);
    let fps = if dt > 0.0 { format!("{:.0}", 1.0 / dt) } else { "-".to_owned() };
    vec![
        ("Frame time", format!("{:.1} ms", dt * 1000.0)),
        ("Frames per second", fps),
        ("Document revision", snapshot["revision"].as_u64().unwrap_or(0).to_string()),
        ("Nodes", nodes.len().to_string()),
        ("Parts", parts.to_string()),
        ("Animations", animations.to_string()),
    ]
}

/// Bounds of `history.limit.set`, which the stored `MaxUndoHistory` is clamped to.
const MAX_UNDO_HISTORY_RANGE: (u64, u64) = (2, 1000);

/// `MaxUndoHistory` (D default 100) clamped to the range the session accepts.
pub fn max_undo_history(store: &Settings) -> u64 {
    let (min, max) = MAX_UNDO_HISTORY_RANGE;
    store.get_or::<u64>("MaxUndoHistory", 100).unwrap_or(100).clamp(min, max)
}

/// The session request that applies the stored `MaxUndoHistory`.
pub fn history_limit_request(store: &Settings) -> Value {
    json!({"op": "history.limit.set", "limit": max_undo_history(store)})
}

/// `UIScale` as the whole percent D's input shows, clamped to 100..=200.
pub fn ui_scale_percent(store: &Settings) -> i64 {
    let scale = store.get_or::<f64>("UIScale", 1.0).unwrap_or(1.0);
    ((scale * 100.0).round() as i64).clamp(100, 200)
}

pub fn set_ui_scale_percent(store: &mut Settings, percent: i64) -> Result<(), String> {
    store.set("UIScale", percent.clamp(100, 200) as f64 / 100.0)
}

/// The zoom factor to apply: D ignores `UIScale` on macOS, which follows Retina scaling.
pub fn effective_zoom(store: &Settings, platform: Platform) -> f32 {
    if platform == Platform::MacOs {
        1.0
    } else {
        ui_scale_percent(store) as f32 / 100.0
    }
}

/// `DarkMode`, or `None` while the user never chose (the egui default stays).
pub fn dark_mode(store: &Settings) -> Option<bool> {
    store.contains("DarkMode").then(|| store.get_or("DarkMode", false).unwrap_or(false))
}

/// The stored string if it is one of `allowed`, else `default` (D falls back to its default).
fn choice(store: &Settings, key: &str, default: &str, allowed: &[&str]) -> String {
    let value = store.get_or::<String>(key, default.to_owned()).unwrap_or_else(|_| default.to_owned());
    if allowed.contains(&value.as_str()) {
        value
    } else {
        default.to_owned()
    }
}

/// The autosave keys as the form shows them, with D's clamps.
pub(crate) fn autosave_form(store: &Settings) -> autosave::Settings {
    let enabled = store.get_or("AutosaveEnabled", true).unwrap_or(true);
    let interval = store.get_or::<i64>("AutosaveInterval", 5).unwrap_or(5);
    let limit = store.get_or::<i64>("AutosaveFileLimit", 3).unwrap_or(3);
    autosave::Settings::new(
        enabled,
        u32::try_from(interval.max(0)).unwrap_or(u32::MAX),
        u32::try_from(limit.max(0)).unwrap_or(u32::MAX),
    )
}

fn store_autosave(store: &mut Settings, settings: &autosave::Settings) -> Result<(), String> {
    store.set("AutosaveEnabled", settings.enabled)?;
    store.set("AutosaveInterval", i64::from(settings.interval_minutes))?;
    store.set("AutosaveFileLimit", i64::from(settings.max_backups))
}

/// Stores `MaxUndoHistory` as the Look pane does and asks the session to follow.
pub fn set_max_undo_history(store: &mut Settings, limit: i64) -> Result<Request, String> {
    let (min, max) = MAX_UNDO_HISTORY_RANGE;
    store.set("MaxUndoHistory", limit.clamp(min as i64, max as i64))?;
    Ok(Request::Core(history_limit_request(store)))
}

/// Stores one of the import defaults of the Files pane and asks the editor to follow.
fn set_import_default(store: &mut Settings, key: &str, value: &str) -> Result<Request, String> {
    store.set(key, value.to_owned()).map(|()| Request::ImportDefaultsChanged)
}

// ------------------------------------------------------------------------------------------ settings over MCP

/// What a setting accepts, for the check before it is written.
enum Kind {
    Bool,
    Int(i64, i64),
    Choice(&'static [&'static str]),
}

struct SettingRow {
    key: &'static str,
    /// The label of the editor preference's GUI control.
    label: &'static str,
    kind: Kind,
    read: fn(&mut Settings) -> Value,
    /// Stores a value that passed `kind`. The request is what the editor must do afterwards.
    write: fn(&mut Settings, &Value) -> Result<Option<Request>, String>,
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// Editor preferences an MCP caller may read: Settings controls in window order, then View toggles.
/// `lang`, which is not a plain stored value, follows the colour theme. The built-in coding agent needs approval.
const SETTINGS: &[SettingRow] = &[
    SettingRow {
        key: "DarkMode",
        label: "Color Theme",
        kind: Kind::Bool,
        read: |store| dark_mode(store).map_or(Value::Null, Value::from),
        write: |store, value| store.set("DarkMode", value.as_bool() == Some(true)).map(|()| None),
    },
    SettingRow {
        key: "UIScale",
        label: "UI Scale",
        kind: Kind::Int(100, 200),
        read: |store| json!(ui_scale_percent(store)),
        write: |store, value| set_ui_scale_percent(store, value.as_i64().unwrap_or(100)).map(|()| None),
    },
    SettingRow {
        key: KEY_OPEN_DYSLEXIC,
        label: "Use OpenDyslexic Font",
        kind: Kind::Bool,
        read: |store| json!(use_open_dyslexic(store)),
        write: |store, value| store.set(KEY_OPEN_DYSLEXIC, value.as_bool() == Some(true)).map(|()| None),
    },
    SettingRow {
        key: "MaxUndoHistory",
        label: "Max Undo History",
        kind: Kind::Int(MAX_UNDO_HISTORY_RANGE.0 as i64, MAX_UNDO_HISTORY_RANGE.1 as i64),
        read: |store| json!(max_undo_history(store)),
        write: |store, value| set_max_undo_history(store, value.as_i64().unwrap_or(0)).map(Some),
    },
    SettingRow {
        key: "AutosaveEnabled",
        label: "Enable Autosaves",
        kind: Kind::Bool,
        read: |store| json!(autosave_form(store).enabled),
        write: |store, value| store.set("AutosaveEnabled", value.as_bool() == Some(true)).map(|()| None),
    },
    SettingRow {
        key: "AutosaveInterval",
        label: "Save Interval (Minutes)",
        kind: Kind::Int(1, 1440),
        read: |store| json!(autosave_form(store).interval_minutes),
        write: |store, value| store.set("AutosaveInterval", value.as_i64().unwrap_or(5)).map(|()| None),
    },
    SettingRow {
        key: "AutosaveFileLimit",
        label: "Maximum Autosaves",
        kind: Kind::Int(1, 1000),
        read: |store| json!(autosave_form(store).max_backups),
        write: |store, value| store.set("AutosaveFileLimit", value.as_i64().unwrap_or(3)).map(|()| None),
    },
    SettingRow {
        key: "SaveProjectOnClose",
        label: "Save project on close",
        kind: Kind::Choice(&["Ask", "dontSave"]),
        read: |store| json!(window_shell::close_setting(store).key()),
        write: |store, value| store.set("SaveProjectOnClose", text(value).to_owned()).map(|()| None),
    },
    SettingRow {
        key: "KeepLayerFolder",
        label: "Preserve structure",
        kind: Kind::Choice(&["Ask", "Preserve", "NotPreserve"]),
        read: |store| json!(choice(store, "KeepLayerFolder", "Ask", &["Ask", "Preserve", "NotPreserve"])),
        write: |store, value| set_import_default(store, "KeepLayerFolder", text(value)).map(Some),
    },
    SettingRow {
        key: "LayerGroupReplacement",
        label: "Replace LayerGroup with",
        kind: Kind::Choice(&LAYER_GROUP_REPLACEMENT),
        read: |store| json!(choice(store, "LayerGroupReplacement", "Node", &LAYER_GROUP_REPLACEMENT)),
        write: |store, value| set_import_default(store, "LayerGroupReplacement", text(value)).map(Some),
    },
    SettingRow {
        key: KEY_NERD_STATS,
        label: "Stats for Nerds",
        kind: Kind::Bool,
        read: |store| json!(nerd_stats(store)),
        write: |store, value| store.set(KEY_NERD_STATS, value.as_bool() == Some(true)).map(|()| None),
    },
];

/// The Integration pane's MCP endpoint settings: (key, label, type). Listed with their values, never written:
/// they choose the address the editor serves. See [`PRIVATE_SETTINGS`] for the pane's other settings.
const READ_ONLY_SETTINGS: &[(&str, &str, &str)] = &[
    ("MCP.Name", "Server name", "string"),
    ("MCP.Enabled", "Enable MCP server", "boolean"),
    ("MCP.Host", "MCP host", "string"),
    ("MCP.Port", "MCP port", "integer"),
    ("MCP.authEnabled", "Require a bearer token (MCP.authEnabled)", "boolean"),
];

/// Settings that can hold a secret or choose the program that runs as the coding agent, and the names under which
/// `editor_settings_get` says whether they are set.
const PRIVATE_SETTINGS: &[(&str, &str)] =
    &[("ACP.Command", "agentCommand"), ("ACP.Workdir", "agentWorkdir"), ("MCP.Headers", "mcpHeaders")];

fn private_value(store: &Settings, key: &str) -> &'static str {
    let text = store.get_or::<String>(key, String::new()).unwrap_or_default();
    if text.trim().is_empty() || (key == "MCP.Headers" && text.trim() == "[]") { "unset" } else { "set" }
}

/// `privateSettings` of `editor_settings_get`.
pub fn private_settings(store: &Settings) -> Value {
    PRIVATE_SETTINGS.iter().map(|(key, name)| ((*name).to_owned(), json!(private_value(store, key)))).collect::<serde_json::Map<_, _>>().into()
}

fn read_only_value(store: &Settings, key: &str) -> Value {
    let mcp = McpSettings::load(store);
    match key {
        "MCP.Enabled" => json!(mcp.enabled),
        "MCP.Host" => json!(mcp.host),
        "MCP.Port" => json!(mcp.port),
        "MCP.authEnabled" => json!(mcp.auth),
        _ => json!(store.get_or::<String>("MCP.Name", "soul2d".to_owned()).unwrap_or_default()),
    }
}

/// A setting as `editor_settings_get` reports it.
fn setting_entry(row: &SettingRow, store: &mut Settings) -> Value {
    let mut entry = json!({"key": row.key, "label": row.label, "value": (row.read)(store), "writable": true});
    match row.kind {
        Kind::Bool => entry["type"] = json!("boolean"),
        Kind::Int(min, max) => {
            entry["type"] = json!("integer");
            entry["min"] = json!(min);
            entry["max"] = json!(max);
        }
        Kind::Choice(allowed) => {
            entry["type"] = json!("string");
            entry["allowed"] = json!(allowed);
        }
    }
    entry
}

fn language_codes(locales: &[LocaleEntry]) -> Vec<&str> {
    std::iter::once("en").chain(locales.iter().map(|entry| entry.code.as_str())).collect()
}

fn language_entry(lang: &str, locales: &[LocaleEntry]) -> Value {
    json!({"key": "lang", "label": "Language", "type": "string", "allowed": language_codes(locales), "value": lang, "writable": true})
}

/// Whether the Settings window shows this row: it hides the scale on macOS, which follows Retina scaling.
fn shown(row: &SettingRow) -> bool {
    row.key != "UIScale" || Platform::current() != Platform::MacOs
}

/// Listed editor preferences, with their values, types and allowed values.
pub fn settings_list(store: &mut Settings, lang: &str, locales: &[LocaleEntry]) -> Vec<Value> {
    let mut list = Vec::new();
    for row in SETTINGS.iter().filter(|row| shown(row)) {
        list.push(setting_entry(row, store));
        if row.key == "DarkMode" {
            list.push(language_entry(lang, locales));
        }
    }
    for (key, label, kind) in READ_ONLY_SETTINGS {
        list.push(json!({"key": key, "label": label, "type": kind, "value": read_only_value(store, key), "writable": false}));
    }
    list
}

/// The shortcut bindings of the Shortcuts pane: command id, label and the chord as the window shows it.
pub fn shortcut_list(store: &Settings, shortcuts: &ShortcutRegistry) -> Vec<Value> {
    let swap = mac_swap(store);
    COMMANDS
        .iter()
        .map(|(id, _, label, _, _)| {
            let binding = shortcuts.binding_for(id);
            let chord = binding.map(|binding| chord_text(&binding.chord, Platform::current(), swap));
            json!({"command": id, "label": label, "shortcut": chord,
                "spec": binding.map(|binding| chord_spec(&binding.chord)), "repeat": binding.map(|binding| binding.repeat)})
        })
        .collect()
}

/// The machine-readable form of a chord, which `editor_shortcut_set` takes: plain modifier names and the key
/// joined by `+`, as in `Ctrl+Shift+S`, on every platform.
fn chord_spec(chord: &Chord) -> String {
    chord.format(Platform::Linux)
}

/// The `editor_settings_get` shortcut row of one command, after a change.
pub fn shortcut_listed(store: &Settings, shortcuts: &ShortcutRegistry, command: &str) -> Value {
    shortcut_list(store, shortcuts).into_iter().find(|row| row["command"] == command).unwrap_or(Value::Null)
}

/// Check before an ACP approval is staged; validation changes nothing. `None` means unbind.
pub(crate) fn validate_shortcut(command: &str, shortcut: &Value) -> Result<Option<Chord>, String> {
    if !COMMANDS.iter().any(|row| row.0 == command) {
        return Err(format!("{:?} is not a command; editor_settings_get lists them under shortcuts", short(command)));
    }
    match shortcut {
        Value::Null => Ok(None),
        Value::String(text) => Chord::parse(text, Platform::Linux).map(Some),
        _ => Err("shortcut must be a chord such as Ctrl+Shift+S, or null to unassign".into()),
    }
}

/// Binds `chord` to `command`, or unbinds the command for `None`, as the Shortcuts pane's capture does. `repeat`
/// defaults to the command's current flag (false for a command without a binding). Returns the command that
/// lost the chord, if another one held it.
pub fn set_shortcut(shortcuts: &mut ShortcutRegistry, command: &str, chord: Option<Chord>, repeat: Option<bool>) -> Option<String> {
    match chord {
        Some(chord) => {
            let repeat = repeat.unwrap_or_else(|| shortcuts.binding_for(command).is_some_and(|binding| binding.repeat));
            shortcuts.register(command, chord, repeat)
        }
        None => {
            shortcuts.clear(command);
            None
        }
    }
}

/// Check before an ACP approval is staged; validation never changes editor or stored state.
/// A name in a message: at most 48 characters.
pub(crate) fn short(name: &str) -> String {
    if name.chars().count() > 48 { name.chars().take(47).chain(['\u{2026}']).collect() } else { name.to_owned() }
}

/// Why `editor_settings_set` or `editor_shortcut_set` did not take its arguments.
pub(crate) fn settings_refusal(message: String) -> ApiError {
    ApiError::new(if message.ends_with(WINDOW_ONLY) { "person_only" } else { "invalid_argument" }, message)
}

const WINDOW_ONLY: &str = " can only be changed in the Settings window";

pub(crate) fn validate_setting(locales: &[LocaleEntry], key: &str, value: &Value) -> Result<(), String> {
    if key == "lang" {
        let code = value.as_str().filter(|code| *code == "en" || locales.iter().any(|entry| entry.code == *code));
        code.ok_or_else(|| format!("lang must be one of: {}", language_codes(locales).join(", ")))?;
        return Ok(());
    }
    if READ_ONLY_SETTINGS.iter().any(|(read_only, ..)| *read_only == key) {
        return Err(format!("{key}{WINDOW_ONLY}"));
    }
    let row = SETTINGS.iter().find(|row| row.key == key && shown(row));
    let row = row.ok_or_else(|| format!("{:?} is not a setting; editor_settings_get lists them", short(key)))?;
    check_kind(row, value)
}

/// [`validate_setting`] for a client, which may protect unsaved work better than `current` does but not less.
pub(crate) fn validate_client_setting(locales: &[LocaleEntry], current: &autosave::Settings, key: &str, value: &Value)
    -> Result<(), String> {
    validate_setting(locales, key, value)?;
    let number = value.as_i64();
    let weaker = match key {
        "AutosaveEnabled" => value == false,
        "AutosaveInterval" => number > Some(current.interval_minutes.into()),
        "AutosaveFileLimit" => number < Some(current.max_backups.into()),
        "SaveProjectOnClose" => value == "dontSave",
        _ => false,
    };
    if weaker { Err(format!("{key} = {value} protects unsaved work less than now, which{WINDOW_ONLY}")) } else { Ok(()) }
}

fn check_kind(row: &SettingRow, value: &Value) -> Result<(), String> {
    let key = row.key;
    match row.kind {
        Kind::Bool if value.is_boolean() => {}
        Kind::Bool => return Err(format!("{key} must be true or false")),
        Kind::Int(min, max) if value.as_i64().is_some_and(|n| (min..=max).contains(&n)) => {}
        Kind::Int(min, max) => return Err(format!("{key} must be an integer from {min} to {max}")),
        Kind::Choice(allowed) if allowed.contains(&text(value)) => {}
        Kind::Choice(allowed) => return Err(format!("{key} must be one of: {}", allowed.join(", "))),
    }
    Ok(())
}

/// Store a validated preference and return any follow-up the editor must apply.
/// Refusals change nothing. `Request::SetLanguage` stores the language after swapping its catalogue.
pub fn set_setting(
    store: &mut Settings,
    locales: &[LocaleEntry],
    key: &str,
    value: &Value,
) -> Result<Option<Request>, String> {
    validate_setting(locales, key, value)?;
    if key == "lang" {
        return Ok(Some(Request::SetLanguage(text(value).to_owned())));
    }
    let row = SETTINGS.iter().find(|row| row.key == key).unwrap();
    (row.write)(store, value)
}

/// The `editor_settings_get` entry of one setting, after a change.
pub fn setting_listed(store: &mut Settings, lang: &str, locales: &[LocaleEntry], key: &str) -> Value {
    settings_list(store, lang, locales).into_iter().find(|entry| entry["key"] == key).unwrap_or(Value::Null)
}

/// `soul2d-editor --settings`: `list`, `get KEY` or `set KEY VALUE`, for the settings file in `config_dir`. The person at
/// the terminal may also set what a client may not. A private value is only answered as set or unset.
pub fn settings_cli(config_dir: &Path, arguments: &[String]) -> Result<Value, String> {
    let _free = soul2d_core::settings::lock_for_command(config_dir)?;
    let path = soul2d_core::settings::settings_path(config_dir);
    // `Settings::load` moves an unreadable file aside. A command leaves it where it is.
    let mut store = match std::fs::read(&path) {
        Ok(bytes) => Settings::parse(&bytes).map_err(|error| format!("The settings file is unreadable: {error}"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Settings::new_user_defaults(),
        Err(error) => return Err(format!("The settings file cannot be read: {error}")),
    };
    let locales = crate::editor_ui::settings_locales(config_dir);
    let listed = |store: &mut Settings| {
        let lang = store.get_or::<String>("lang", "en".to_owned()).unwrap_or_else(|_| "en".to_owned());
        let mut list = settings_list(store, &lang, &locales);
        list.extend(PRIVATE_SETTINGS.iter().map(|(key, _)| json!({"key": key, "type": "string", "value": private_value(store, key)})));
        for entry in &mut list { entry["writable"] = json!(true); }
        list
    };
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let key = match arguments[..] {
        ["list"] => return Ok(json!({"settings": listed(&mut store)})),
        ["get", key] => key,
        ["set", key, value] => {
            let value = match value.strip_prefix('@') {
                Some(file) => std::fs::read_to_string(file).map_err(|error| format!("{file} cannot be read: {error}"))?
                    .trim_end_matches(['\r', '\n']).to_owned(),
                None => value.to_owned(),
            };
            set_from_command(&mut store, &locales, key, &value)?;
            store.save(&path)?;
            key
        }
        _ => return Err(SETTINGS_USAGE.into()),
    };
    listed(&mut store).into_iter().find(|entry| entry["key"] == key)
        .ok_or_else(|| format!("{key:?} is not a setting; --settings list has them"))
}

pub const SETTINGS_USAGE: &str = "usage: soul2d-editor --settings list | get KEY | set KEY VALUE | set KEY @FILE";

fn set_from_command(store: &mut Settings, locales: &[LocaleEntry], key: &str, value: &str) -> Result<(), String> {
    let parsed = || serde_json::from_str(value).unwrap_or(json!(value));
    let flag = || parsed().as_bool().ok_or_else(|| format!("{key} must be true or false"));
    match key {
        "MCP.Enabled" | "MCP.authEnabled" => store.set(key, flag()?),
        "MCP.Port" => {
            let port = value.parse::<u16>().ok().filter(|port| *port > 0).ok_or("MCP.Port must be an integer from 1 to 65535")?;
            store.set(key, i64::from(port))
        }
        "MCP.Host" | "MCP.Name" if value.trim().is_empty() => Err(format!("{key} must not be empty")),
        "MCP.Headers" => validate_headers(value).and_then(|()| store.set(key, value.to_owned())),
        "MCP.Host" | "MCP.Name" | "ACP.Command" | "ACP.Workdir" => store.set(key, value.to_owned()),
        "lang" => validate_setting(locales, key, &json!(value)).and_then(|()| store.set(key, value.to_owned())),
        _ => {
            let words = SETTINGS.iter().any(|row| row.key == key && matches!(row.kind, Kind::Choice(_)));
            let value = if words { json!(value) } else { parsed() };
            set_setting(store, locales, key, &value).map(|_| ())
        }
    }
}

/// `MCP.Headers` must be a JSON array of `{name, value}` strings; anything else is ignored by the agent.
pub fn validate_headers(text: &str) -> Result<(), String> {
    let value: Value = serde_json::from_str(text).map_err(|error| format!("Not valid JSON: {error}"))?;
    let items = value.as_array().ok_or("Headers must be a JSON array")?;
    for (index, item) in items.iter().enumerate() {
        if item["name"].as_str().is_none() || item["value"].as_str().is_none() {
            return Err(format!("Header {} needs string fields \"name\" and \"value\"", index + 1));
        }
    }
    Ok(())
}

/// A shortcut from a key press: `key` is the `egui::Key::name()`; `command` is Ctrl (Cmd on macOS).
/// Keys D cannot bind give `None`.
/// A press's `Ctrl` and `Super` in a chord's terms. On macOS `Ctrl` is the Cmd key and `Super` the physical
/// Control key, so `Ctrl-N` is Cmd+N; `MacSwapCmdCtrl` (`swap`) exchanges the two. Elsewhere `Ctrl` is Ctrl,
/// `Super` is never pressed and the setting does nothing.
pub fn chord_modifiers(modifiers: egui::Modifiers, swap: bool) -> (bool, bool) {
    let mac = cfg!(target_os = "macos");
    // egui sets `ctrl` beside `command` for events built the non-Mac way; only a Control press of its own counts.
    let control = mac && modifiers.ctrl && (modifiers.mac_cmd || !modifiers.command);
    let command = modifiers.command;
    if mac && swap { (control, command) } else { (command, control) }
}

/// The stored `MacSwapCmdCtrl` setting.
pub fn mac_swap(store: &Settings) -> bool {
    store.get_or("MacSwapCmdCtrl", false).unwrap_or(false)
}

pub fn chord_from_press(key: &str, command: bool, alt: bool, shift: bool) -> Option<Chord> {
    Chord::from_spec(key).ok()?;
    Some(Chord { ctrl: command, alt, shift, super_key: false, key: key.to_owned() })
}

/// A chord as the UI shows it. The stored text uses D's macOS glyphs, which no bundled font has; and the
/// `Ctrl` of a chord is the Command key on macOS, unless `MacSwapCmdCtrl` (`swap`) makes it `Super`.
pub fn chord_text(chord: &Chord, platform: Platform, swap: bool) -> String {
    modifier_labels(chord.format(Platform::Linux), platform, swap)
}

fn modifier_labels(text: String, platform: Platform, swap: bool) -> String {
    match (platform == Platform::MacOs, swap) {
        (true, false) => text.replace("Ctrl", "Cmd"),
        (true, true) => text.replace("Super", "Cmd"),
        _ => text,
    }
}

/// A key press as the shortcut matcher sees it.
#[derive(Debug, PartialEq)]
pub struct Press {
    pub key: &'static str,
    /// The chord's `Ctrl`, see [`chord_modifiers`].
    pub command: bool,
    pub super_key: bool,
    pub alt: bool,
    pub shift: bool,
    pub repeat: bool,
}

/// The press an input event stands for. egui-winit turns Ctrl+X, Ctrl+C and Ctrl+V into cut, copy and
/// paste events and sends no key event for them, so those count as the chord's key.
pub fn key_press(event: &egui::Event, swap: bool) -> Option<Press> {
    // The clipboard events come from the platform's command key, which the swap turns into Super.
    let (command, super_key) = chord_modifiers(egui::Modifiers::COMMAND, swap);
    let clipboard = |key| Some(Press { key, command, super_key, alt: false, shift: false, repeat: false });
    match event {
        egui::Event::Key { key, pressed: true, repeat, modifiers, .. } => Some(Press {
            key: key.name(),
            command: chord_modifiers(*modifiers, swap).0,
            super_key: chord_modifiers(*modifiers, swap).1,
            alt: modifiers.alt,
            shift: modifiers.shift,
            repeat: *repeat,
        }),
        egui::Event::Cut => clipboard("X"),
        egui::Event::Copy => clipboard("C"),
        egui::Event::Paste(_) => clipboard("V"),
        _ => None,
    }
}

/// Whether a key press is exactly this chord, for callers that have no Super state (a Super chord never matches).
pub fn chord_matches(chord: &Chord, key: &str, command: bool, alt: bool, shift: bool) -> bool {
    chord.key == key && chord.ctrl == command && chord.alt == alt && chord.shift == shift && !chord.super_key
}

// ------------------------------------------------------------------------------------------ palette logic

/// The English words D searches for a command: its class name split at lower-to-upper changes and at
/// non-alphanumeric to alphanumeric changes, lower-cased (`OpenFile` gives `open file`).
pub fn english_token(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (index, &ch) in chars.iter().enumerate() {
        if index > 0 {
            let before = chars[index - 1];
            if (ch.is_ascii_uppercase() && before.is_ascii_lowercase())
                || (ch.is_ascii_alphanumeric() && !before.is_ascii_alphanumeric())
            {
                out.push(' ');
            }
        }
        out.push(ch);
    }
    out.to_lowercase()
}

#[derive(Clone, Debug, PartialEq)]
pub enum EntryKind {
    /// An editor command, by D command id.
    Action,
    /// An MCP tool with its JSON input schema.
    Tool(Value),
}

/// One palette row.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub label: String,
    pub description: String,
    pub category: String,
    pub kind: EntryKind,
}

impl Entry {
    fn token(&self) -> String {
        match self.kind {
            // `FileCommand.NewFile` is the class `NewFileCommand`: D searches "new file".
            EntryKind::Action => english_token(self.id.rsplit('.').next().unwrap_or(&self.id)),
            // Tool names use underscores where D class names use capitals.
            EntryKind::Tool(_) => english_token(&self.id.replace('_', " "))
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
}

pub fn action_entries() -> Vec<Entry> {
    COMMANDS
        .iter()
        .map(|(id, category, label, description, _)| Entry {
            id: (*id).to_owned(),
            label: (*label).to_owned(),
            description: (*description).to_owned(),
            category: (*category).to_owned(),
            kind: EntryKind::Action,
        })
        .collect()
}

/// The tools of a `tools/list` response; the category is the part of the name before the first underscore.
pub fn parse_tools(response: &Value) -> Result<Vec<Entry>, String> {
    if let Some(error) = response["error"]["message"].as_str() {
        return Err(error.to_owned());
    }
    let tools = response["result"]["tools"].as_array().ok_or("tools/list answered without a tools array")?;
    tools
        .iter()
        .map(|tool| {
            let name = tool["name"].as_str().ok_or("a tool has no name")?;
            Ok(Entry {
                id: name.to_owned(),
                label: name.to_owned(),
                description: tool["description"].as_str().unwrap_or("").to_owned(),
                category: name.split('_').next().unwrap_or("").to_owned(),
                kind: EntryKind::Tool(tool["inputSchema"].clone()),
            })
        })
        .collect()
}

/// D `filterCommands`: a case-insensitive substring of the label, the English token or the category
/// (an empty query keeps all), then the command browser's order: lower-cased label, then id.
pub fn filter_entries<'a>(entries: &'a [Entry], query: &str) -> Vec<&'a Entry> {
    let query = query.to_lowercase();
    let mut found: Vec<&Entry> = entries
        .iter()
        .filter(|entry| {
            query.is_empty()
                || entry.label.to_lowercase().contains(&query)
                || entry.token().contains(&query)
                || (!entry.category.is_empty() && entry.category.to_lowercase().contains(&query))
        })
        .collect();
    found.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
    found
}

pub fn required_fields(schema: &Value) -> Vec<String> {
    schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// A starting argument object with a placeholder for each required field.
pub fn args_template(schema: &Value) -> String {
    let mut args = serde_json::Map::new();
    for key in required_fields(schema) {
        let placeholder = match schema["properties"][&key]["type"].as_str() {
            Some("integer" | "number") => json!(0),
            Some("boolean") => json!(false),
            Some("array") => json!([]),
            Some("object") => json!({}),
            _ => json!(""),
        };
        args.insert(key, placeholder);
    }
    serde_json::to_string_pretty(&Value::Object(args)).unwrap_or_else(|_| "{}".to_owned())
}

fn type_matches(kind: &str, value: &Value) -> bool {
    match kind {
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => true,
    }
}

/// Parses the typed arguments and checks them against the tool's schema: a JSON object, every required
/// field present and neither null nor an empty string (the template's placeholder), and each given field of
/// its declared simple type. Empty text means `{}`.
pub fn validate_arguments(text: &str, schema: &Value) -> Result<Value, String> {
    let value: Value = if text.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(text).map_err(|error| format!("Arguments are not valid JSON: {error}"))?
    };
    let args = value.as_object().ok_or("Arguments must be a JSON object")?;
    for key in required_fields(schema) {
        if args.get(&key).is_none_or(|given| given.is_null() || given.as_str() == Some("")) {
            return Err(format!("Missing required field `{key}`"));
        }
    }
    for (key, given) in args {
        if let Some(kind) = schema["properties"][key]["type"].as_str() {
            if !type_matches(kind, given) {
                return Err(format!("Field `{key}` must be of type {kind}"));
            }
        }
    }
    Ok(value)
}

pub fn list_request() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
}

pub fn call_request(name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
}

/// What a tool call shows the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub ok: bool,
    pub text: String,
}

const OUTCOME_LIMIT: usize = 20_000;

fn clip(text: &str) -> String {
    match text.char_indices().nth(OUTCOME_LIMIT) {
        Some((end, _)) => format!("{}... (clipped)", &text[..end]),
        None => text.to_owned(),
    }
}

pub fn call_outcome(response: Option<&Value>) -> Outcome {
    let Some(response) = response else {
        return Outcome { ok: false, text: "The endpoint sent no response".to_owned() };
    };
    if let Some(message) = response["error"]["message"].as_str() {
        return Outcome { ok: false, text: message.to_owned() };
    }
    let result = &response["result"];
    let text = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|item| item["text"].as_str())
        .map_or_else(|| result.to_string(), str::to_owned);
    Outcome { ok: result["isError"].as_bool() != Some(true), text: clip(&text) }
}

/// The `structuredContent` of a successful tool answer, or the failure text.
fn structured(response: Option<&Value>) -> Result<Value, String> {
    let outcome = call_outcome(response);
    if !outcome.ok {
        return Err(outcome.text);
    }
    response
        .map(|response| response["result"]["structuredContent"].clone())
        .filter(|content| !content.is_null())
        .ok_or_else(|| "the answer had no structured content".to_owned())
}

// ------------------------------------------------------------------------------------------ texture logic

/// One decoded texture of a Part.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotImage {
    pub slot: u64,
    pub width: usize,
    pub height: usize,
    pub premultiplied: bool,
    pub rgba: Vec<u8>,
}

/// The albedo, emissive and bump slots of a Part.
pub type PartSlots = [Option<SlotImage>; 3];

pub const SLOT_NAMES: [&str; 3] = ["Albedo", "Emissive", "Bump"];
const MAX_TEXTURE_BYTES: usize = 256 << 20;

/// The decoded texture of a `texture_get` answer (`{slot, width, height, format, base64}`). The pixels
/// are the stored ones, straight alpha, decoded from the PNG or TGA bytes.
pub fn slot_image(answer: &Value) -> Result<SlotImage, String> {
    use base64::Engine;
    let slot = answer["slot"].as_u64().ok_or("texture answer without a slot")?;
    let width = answer["width"].as_u64().ok_or("texture without a width")? as usize;
    let height = answer["height"].as_u64().ok_or("texture without a height")? as usize;
    width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|size| *size <= MAX_TEXTURE_BYTES)
        .ok_or_else(|| format!("Texture slot {slot} is too large"))?;
    let format = match answer["format"].as_str() {
        Some("png") => image::ImageFormat::Png,
        Some("tga") => image::ImageFormat::Tga,
        _ => return Err(format!("Texture slot {slot} has an unknown image format")),
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(answer["base64"].as_str().ok_or("texture without data")?)
        .map_err(|error| format!("Texture slot {slot} is not valid base64: {error}"))?;
    let decoded = image::load_from_memory_with_format(&bytes, format)
        .map_err(|error| format!("Texture slot {slot} could not be decoded: {error}"))?
        .into_rgba8();
    if decoded.dimensions() != (width as u32, height as u32) {
        let (w, h) = decoded.dimensions();
        return Err(format!("Texture slot {slot} is {w}x{h}, expected {width}x{height}"));
    }
    Ok(SlotImage { slot, width, height, premultiplied: false, rgba: decoded.into_raw() })
}

/// The node with this id in a snapshot's node tree (a single root object or a list of roots).
pub fn find_node(nodes: &Value, id: u64) -> Option<&Value> {
    if let Some(list) = nodes.as_array() {
        return list.iter().find_map(|node| find_node(node, id));
    }
    if nodes["uuid"].as_u64() == Some(id) {
        return Some(nodes);
    }
    nodes["children"].as_array()?.iter().find_map(|child| find_node(child, id))
}

/// The slot indices a Part's model lists (`None` for an empty slot), for when no pixels can be shown.
pub fn model_slots(node: &Value) -> [Option<u64>; 3] {
    let mut slots = [None; 3];
    for (position, raw) in node["textures"].as_array().into_iter().flatten().take(3).enumerate() {
        slots[position] = raw.as_u64().filter(|slot| *slot != u64::from(u32::MAX));
    }
    slots
}

pub fn zoom_clamped(zoom: f64) -> f32 {
    if zoom.is_finite() {
        zoom.clamp(0.1, 10.0) as f32
    } else {
        1.0
    }
}

// ------------------------------------------------------------------------------------------ flip pairs

/// D stores flip pairs in the puppet's extension data under this name.
pub const FLIP_CONFIG_KEY: &str = "com.inochi2d.creator.FlipConfig";
const INVALID_UUID: u32 = u32::MAX;

/// A pair of nodes that mirror each other; part 0 is filled whenever part 1 is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlipPair {
    pub parts: [Option<u32>; 2],
}

impl FlipPair {
    #[allow(dead_code)] // used by `add_pair`
    fn holds(&self, node: u32) -> bool {
        self.parts.contains(&Some(node))
    }
}

/// D `incReplaceFlipPairs`: drops pairs without nodes and moves a lone part 1 into part 0.
pub fn normalize(pairs: Vec<FlipPair>) -> Vec<FlipPair> {
    pairs
        .into_iter()
        .filter(|pair| pair.parts != [None, None])
        .map(|pair| match pair.parts {
            [None, second] => FlipPair { parts: [second, None] },
            _ => pair,
        })
        .collect()
}

/// The pair that has both parts and holds `node` (D `incGetFlipPairFor`).
#[allow(dead_code)]
pub fn pair_for(pairs: &[FlipPair], node: u32) -> Option<&FlipPair> {
    pairs.iter().find(|pair| pair.parts[0].is_some() && pair.parts[1].is_some() && pair.holds(node))
}

/// D `incAddFlipPair`: any pair that holds either node goes, then the new pair is appended.
#[allow(dead_code)]
pub fn add_pair(pairs: &[FlipPair], left: u32, right: u32) -> Result<Vec<FlipPair>, String> {
    if left == right {
        return Err("Cannot pair a node with itself".to_owned());
    }
    let mut kept: Vec<FlipPair> =
        pairs.iter().filter(|pair| !pair.holds(left) && !pair.holds(right)).cloned().collect();
    kept.push(FlipPair { parts: [Some(left), Some(right)] });
    Ok(normalize(kept))
}

/// D `incRemoveFlipPair`: removes the first pair that is exactly these two nodes, in either order.
#[allow(dead_code)]
pub fn remove_pair(pairs: &[FlipPair], left: u32, right: u32) -> Result<Vec<FlipPair>, String> {
    let at = pairs
        .iter()
        .position(|pair| pair.parts == [Some(left), Some(right)] || pair.parts == [Some(right), Some(left)])
        .ok_or("Flip pair not found")?;
    let mut rest = pairs.to_vec();
    rest.remove(at);
    Ok(normalize(rest))
}

/// D `incAutoAddFlipPairs`: every node whose name contains `left_pattern` is paired with the node named
/// like it with every occurrence replaced by `right_pattern`, when neither is paired yet.
/// `nodes` are (uuid, name) in tree order. Returns the new pairs and how many were added.
pub fn auto_add(
    pairs: &[FlipPair],
    nodes: &[(u32, String)],
    left_pattern: &str,
    right_pattern: &str,
) -> Result<(Vec<FlipPair>, usize), String> {
    if left_pattern.is_empty() || right_pattern.is_empty() {
        return Err("Both leftPattern and rightPattern are required".to_owned());
    }
    // D reads names as C strings, so a NUL ends a name.
    let name_of = |name: &str| name.split('\0').next().unwrap_or("").to_owned();
    let mut taken: HashSet<u32> = pairs.iter().flat_map(|pair| pair.parts.iter().flatten().copied()).collect();
    let mut out = pairs.to_vec();
    let mut added = 0;
    for (uuid, name) in nodes {
        let name = name_of(name);
        if taken.contains(uuid) || !name.contains(left_pattern) {
            continue;
        }
        let target = name.replace(left_pattern, right_pattern);
        let partner = nodes
            .iter()
            .find(|(other, other_name)| other != uuid && !taken.contains(other) && name_of(other_name) == target);
        if let Some((other, _)) = partner {
            out.push(FlipPair { parts: [Some(*uuid), Some(*other)] });
            taken.insert(*uuid);
            taken.insert(*other);
            added += 1;
        }
    }
    Ok((normalize(out), added))
}

/// D's drop of a node on a pair row: the node leaves every pair that held it and fills `slot` of row `row`.
/// (D leaves a copy behind when the node sat in the other slot of the same row; here it moves.)
pub fn assign(pairs: &mut [FlipPair], node: u32, row: usize, slot: usize) {
    if row >= pairs.len() || slot > 1 {
        return;
    }
    for pair in pairs.iter_mut() {
        for part in pair.parts.iter_mut().filter(|part| **part == Some(node)) {
            *part = None;
        }
    }
    pairs[row].parts[slot] = Some(node);
}

/// Reads the `FlipConfig` payload (a JSON array of `{uuid1, uuid2}`); uuids not in `known` become empty
/// parts, then pairs are normalized, as D does after resolving the nodes.
pub fn parse_flip_config(payload: &[u8], known: &HashSet<u32>) -> Result<Vec<FlipPair>, String> {
    if payload.is_empty() {
        return Ok(Vec::new());
    }
    let value: Value = serde_json::from_slice(payload).map_err(|error| format!("FlipConfig is not JSON: {error}"))?;
    let items = value.as_array().ok_or("FlipConfig is not an array")?;
    let mut pairs = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let mut parts = [None, None];
        for (slot, key) in ["uuid1", "uuid2"].into_iter().enumerate() {
            let uuid = item[key]
                .as_u64()
                .and_then(|uuid| u32::try_from(uuid).ok())
                .ok_or_else(|| format!("FlipConfig entry {index} has no valid {key}"))?;
            parts[slot] = known.contains(&uuid).then_some(uuid);
        }
        pairs.push(FlipPair { parts });
    }
    Ok(normalize(pairs))
}

/// The payload D stores for these pairs, or `None` when the key is to be removed (no pairs).
pub fn dump_flip_config(pairs: &[FlipPair]) -> Option<Vec<u8>> {
    if pairs.is_empty() {
        return None;
    }
    let items: Vec<Value> = pairs
        .iter()
        .map(|pair| {
            json!({
                "uuid1": pair.parts[0].unwrap_or(INVALID_UUID),
                "uuid2": pair.parts[1].unwrap_or(INVALID_UUID),
            })
        })
        .collect();
    serde_json::to_vec(&Value::Array(items)).ok()
}

/// The pairs and the message for a window that was opened from an `extdata_get` answer.
#[cfg(test)]
pub fn flip_from_answer(answer: &Value, known: &HashSet<u32>) -> (Vec<FlipPair>, String) {
    use base64::Engine;
    if answer["present"].as_bool() != Some(true) {
        return (Vec::new(), "The document has no flip pairs yet.".to_owned());
    }
    let parsed = answer["base64"]
        .as_str()
        .ok_or_else(|| "the stored data is missing".to_owned())
        .and_then(|text| {
            base64::engine::general_purpose::STANDARD.decode(text).map_err(|error| format!("not valid base64: {error}"))
        })
        .and_then(|payload| parse_flip_config(&payload, known));
    match parsed {
        Ok(pairs) => (pairs, "Read from the document.".to_owned()),
        Err(error) => (Vec::new(), format!("The stored flip pairs were not read: {error}")),
    }
}

/// The `extdata_set` arguments that store these pairs, or remove the key when there are none.
#[cfg(test)]
pub fn flip_store_arguments(pairs: &[FlipPair]) -> Value {
    use base64::Engine;
    json!({
        "key": FLIP_CONFIG_KEY,
        "base64": dump_flip_config(pairs).map(|payload| base64::engine::general_purpose::STANDARD.encode(payload)),
    })
}

/// (uuid, name, type) of every node in the snapshot's tree, parents before children.
pub fn tree_nodes(nodes: &Value) -> Vec<(u32, String, String)> {
    fn walk(node: &Value, out: &mut Vec<(u32, String, String)>) {
        if let Some(uuid) = node["uuid"].as_u64().and_then(|uuid| u32::try_from(uuid).ok()) {
            out.push((
                uuid,
                node["name"].as_str().unwrap_or("").to_owned(),
                node["type"].as_str().unwrap_or("Node").to_owned(),
            ));
        }
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    match nodes.as_array() {
        Some(list) => list.iter().for_each(|node| walk(node, &mut out)),
        None => walk(nodes, &mut out),
    }
    out
}

// ------------------------------------------------------------------------------------------ frame state

/// What the windows of one frame share: the host's data plus the requests collected so far.
struct Env<'a> {
    all_keys: [bool; 2],
    browser_node_capture: &'a dyn Fn(NodeClipboardAction) -> Result<PreparedNodeClipboard,String>,
    browser_key_values: &'a dyn Fn() -> Result<PreparedKeyValues,String>,
    browser_keys: &'a [Option<BrowserTimeline>; 2],
    ctx: &'a egui::Context,
    snapshot: &'a Value,
    selected: Option<u64>,
    project: Option<&'a Path>,
    store: &'a mut Settings,
    store_path: Option<&'a Path>,
    shortcuts: &'a mut ShortcutRegistry,
    locales: &'a [LocaleEntry],
    lang: &'a str,
    tr: &'a dyn Fn(&str) -> String,
    mcp: &'a McpStatus,
    out: Vec<Request>,
    close: CloseObservation,
}

impl Env<'_> {
    fn t(&self, msgid: &str) -> String {
        (self.tr)(msgid)
    }

    fn save_store(&mut self) {
        if let Some(path) = self.store_path {
            if let Err(error) = self.store.save(path) {
                self.out.push(Request::Notice(format!("Settings not saved: {error}")));
            }
        }
    }

    fn save_shortcuts(&mut self) {
        match self.shortcuts.save_to(self.store, Platform::current()) {
            Ok(()) => self.save_store(),
            Err(error) => self.out.push(Request::Notice(error)),
        }
    }

    fn is_inx(&self) -> bool {
        self.snapshot["documentFormat"].as_str() == Some("inx")
    }

    fn command_enabled(&self, id: &str) -> bool {
        let flag = |key: &str| self.snapshot[key].as_bool() == Some(true);
        match id {
            "EditCommand.Undo" => flag("canUndo"),
            "EditCommand.Redo" => flag("canRedo"),
            "NodeCommand.CutNode" | "NodeCommand.CopyNode" => self.is_inx() && self.selected.is_some(),
            "AnimationCommand.KeyAll" => self.all_keys[0],
            "AnimationCommand.UnkeyAll" => self.all_keys[1],
            "NodeCommand.PasteNode" => {
                self.is_inx() && self.snapshot["clipboard"].as_array().is_some_and(|clipboard| !clipboard.is_empty())
            }
            _ => true,
        }
    }

    fn shortcut_text(&self, id: &str) -> String {
        let swap = mac_swap(self.store);
        self.shortcuts.binding_for(id).map(|binding| chord_text(&binding.chord, Platform::current(), swap)).unwrap_or_default()
    }
}

fn labelled_text(ui: &mut egui::Ui, label: &str, text: &mut String) -> egui::Response {
    ui.horizontal(|ui| {
        let caption = ui.label(label);
        ui.text_edit_singleline(text).labelled_by(caption.id)
    })
    .inner
}

fn labelled_number<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    suffix: &str,
) -> egui::Response {
    ui.horizontal(|ui| {
        let caption = ui.label(label);
        ui.add(egui::DragValue::new(value).range(range).suffix(suffix)).labelled_by(caption.id)
    })
    .inner
}

/// A button whose accessibility name differs from its (short) text.
fn named_button(ui: &mut egui::Ui, text: &str, name: &str, enabled: bool) -> bool {
    let response = ui.add_enabled(enabled, egui::Button::new(text));
    let name = name.to_owned();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name.clone()));
    response.clicked()
}

/// A text link that screen readers see as a button (egui turns selectable link labels into plain labels).
fn link_button(ui: &mut egui::Ui, text: impl Into<String>) -> egui::Response {
    let color = ui.visuals().hyperlink_color;
    ui.add(egui::Button::new(egui::RichText::new(text.into()).color(color)).frame(false))
}

fn link_row(ui: &mut egui::Ui, label: &str, url: &str) {
    ui.horizontal(|ui| {
        ui.label(format!("{label}:"));
        ui.label(url);
    });
}

// ------------------------------------------------------------------------------------------ shared controls

fn language_combo(ui: &mut egui::Ui, env: &mut Env) {
    let locales = env.locales;
    let current = if env.lang == "en" {
        "English".to_owned()
    } else {
        locales.iter().find(|entry| entry.code == env.lang).map_or_else(|| env.lang.to_owned(), |e| e.name.clone())
    };
    egui::ComboBox::from_label(env.t("Language")).selected_text(current).show_ui(ui, |ui| {
        if ui.selectable_label(env.lang == "en", "English").clicked() {
            env.out.push(Request::SetLanguage("en".to_owned()));
        }
        for entry in locales {
            if ui.selectable_label(env.lang == entry.code, entry.name.as_str()).clicked() {
                env.out.push(Request::SetLanguage(entry.code.clone()));
            }
        }
    });
}

fn theme_combo(ui: &mut egui::Ui, env: &mut Env) -> bool {
    let dark = dark_mode(env.store).unwrap_or(ui.visuals().dark_mode);
    let mut changed = false;
    egui::ComboBox::from_label(env.t("Color Theme"))
        .selected_text(env.t(if dark { "Dark" } else { "Light" }))
        .show_ui(ui, |ui| {
            for (value, label) in [(true, "Dark"), (false, "Light")] {
                if ui.selectable_label(dark == value, env.t(label)).clicked() {
                    changed |= env.store.set("DarkMode", value).is_ok();
                }
            }
        });
    changed
}

fn scale_row(ui: &mut egui::Ui, env: &mut Env) -> bool {
    if Platform::current() == Platform::MacOs {
        return false;
    }
    let mut percent = ui_scale_percent(env.store);
    let label = env.t("UI Scale");
    let changed = labelled_number(ui, &label, &mut percent, 100..=200, "%").changed();
    changed && set_ui_scale_percent(env.store, percent).is_ok()
}

// ------------------------------------------------------------------------------------------ settings window

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pane {
    #[default]
    Look,
    Files,
    Shortcuts,
    Integration,
}

impl Pane {
    const ALL: [Self; 4] = [Self::Look, Self::Files, Self::Shortcuts, Self::Integration];

    fn id(self) -> &'static str {
        match self { Self::Look => "look", Self::Files => "files", Self::Shortcuts => "shortcuts", Self::Integration => "integration" }
    }
}

struct Capture {
    command: String,
    repeat: bool,
    preview: String,
}

#[derive(Default)]
struct SettingsWindow {
    pane: Pane,
    capture: Option<Capture>,
    filter: String,
    message: String,
    dirty: bool,
    headers: Option<String>,
    headers_error: Option<String>,
    /// The MCP fields as typed; stored and applied with the Apply button.
    mcp_draft: Option<McpSettings>,
}

fn modifier_preview(modifiers: egui::Modifiers, swap: bool) -> String {
    let mut parts = Vec::new();
    let (ctrl, super_key) = chord_modifiers(modifiers, swap);
    for (on, name) in [(ctrl, "Ctrl"), (super_key, "Super"), (modifiers.alt, "Alt"), (modifiers.shift, "Shift")] {
        if on {
            parts.push(name);
        }
    }
    modifier_labels(parts.join("+"), Platform::current(), swap)
}

impl SettingsWindow {
    /// Reads the key press that finishes a shortcut capture. Runs before anything else sees the events and
    /// removes the key events, so a press made for binding does not also fire the command it was bound from.
    fn capture_step(&mut self, env: &mut Env) {
        let Some(capture) = self.capture.as_mut() else { return };
        let events = env.ctx.input(|input| input.events.clone());
        let mut cancelled = false;
        let mut chord = None;
        for event in &events {
            if let egui::Event::Key { key, pressed: true, modifiers, .. } = event {
                if *key == egui::Key::Escape {
                    cancelled = true;
                } else {
                    let (ctrl, super_key) = chord_modifiers(*modifiers, mac_swap(env.store));
                    chord = chord_from_press(key.name(), ctrl, modifiers.alt, modifiers.shift)
                        .map(|found| Chord { super_key, ..found });
                }
                break;
            }
        }
        capture.preview = modifier_preview(env.ctx.input(|input| input.modifiers), mac_swap(env.store));
        env.ctx.input_mut(|input| input.events.retain(|event| !matches!(event, egui::Event::Key { .. })));
        if cancelled {
            self.capture = None;
        } else if let Some(chord) = chord {
            let text = chord_text(&chord, Platform::current(), mac_swap(env.store));
            let displaced = env.shortcuts.register(&capture.command, chord, capture.repeat);
            self.message = match displaced.and_then(|id| COMMANDS.iter().find(|row| row.0 == id)) {
                Some(row) => format!("{text} was used by {}; that shortcut is now unassigned", env.t(row.2)),
                None => format!("{text} assigned"),
            };
            self.capture = None;
            env.save_shortcuts();
        }
    }

    /// Returns false once the window is closed.
    fn show(&mut self, env: &mut Env) -> bool {
        let mut open = true;
        let mut done = false;
        let ctx = env.ctx;
        egui::Window::new(env.t("Settings"))
            .id(egui::Id::new("editor_windows_settings"))
            .open(&mut open)
            .default_size([640.0, 480.0])
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_min_width(130.0);
                        for (pane, label) in [
                            (Pane::Look, "Look and Feel"),
                            (Pane::Files, "File Handling"),
                            (Pane::Shortcuts, "Shortcuts"),
                            (Pane::Integration, "Integration"),
                        ] {
                            ui.selectable_value(&mut self.pane, pane, env.t(label));
                        }
                    });
                    ui.separator();
                    ui.vertical(|ui| match self.pane {
                        Pane::Look => self.look_pane(ui, env),
                        Pane::Files => self.files_pane(ui, env),
                        Pane::Shortcuts => self.shortcuts_pane(ui, env),
                        Pane::Integration => self.integration_pane(ui, env),
                    });
                });
                ui.separator();
                if ui.button(env.t("Done")).clicked() {
                    done = true;
                }
            });
        if !open || done {
            self.capture = None;
            env.save_shortcuts();
            return false;
        }
        true
    }

    fn look_pane(&mut self, ui: &mut egui::Ui, env: &mut Env) {
        ui.heading(env.t("Look and Feel"));
        let mut changed = theme_combo(ui, env);
        language_combo(ui, env);
        changed |= scale_row(ui, env);
        let mut dyslexic = use_open_dyslexic(env.store);
        if ui.checkbox(&mut dyslexic, env.t("Use OpenDyslexic Font")).changed()
            && env.store.set(KEY_OPEN_DYSLEXIC, dyslexic).is_ok()
        {
            changed = true;
        }
        ui.add_space(6.0);
        ui.heading(env.t("Undo History"));
        let mut limit = max_undo_history(env.store) as i64;
        let (min, max) = MAX_UNDO_HISTORY_RANGE;
        if labelled_number(ui, &env.t("Max Undo History"), &mut limit, min as i64..=max as i64, "").changed() {
            if let Ok(request) = set_max_undo_history(env.store, limit) {
                env.out.push(request);
                changed = true;
            }
        }
        if changed {
            env.save_store();
        }
    }

    fn files_pane(&mut self, ui: &mut egui::Ui, env: &mut Env) {
        ui.heading(env.t("Autosaves"));
        let mut form = autosave_form(env.store);
        let mut changed = ui.checkbox(&mut form.enabled, env.t("Enable Autosaves")).changed();
        let (mut interval, mut limit) = (i64::from(form.interval_minutes), i64::from(form.max_backups));
        changed |= labelled_number(ui, &env.t("Save Interval (Minutes)"), &mut interval, 1..=1440, "").changed();
        changed |= labelled_number(ui, &env.t("Maximum Autosaves"), &mut limit, 1..=1000, "").changed();
        if changed {
            let clamped = autosave::Settings::new(form.enabled, interval as u32, limit as u32);
            if store_autosave(env.store, &clamped).is_ok() {
                env.out.push(Request::AutosaveChanged);
                env.save_store();
            }
        }

        ui.add_space(6.0);
        ui.heading(env.t("Unsaved changes"));
        let current = window_shell::close_setting(env.store);
        let mut picked = None;
        egui::ComboBox::from_label(env.t("Save project on close"))
            .selected_text(env.t(if current == CloseSetting::Ask { "Always ask" } else { "Don't save" }))
            .show_ui(ui, |ui| {
                for (setting, label) in [(CloseSetting::Ask, "Always ask"), (CloseSetting::DontSave, "Don't save")] {
                    if ui.selectable_label(current == setting, env.t(label)).clicked() {
                        picked = Some(setting);
                    }
                }
            });
        if let Some(setting) = picked {
            if window_shell::set_close_setting(env.store, setting).is_ok() {
                env.save_store();
            }
        }
        ui.add_space(6.0);
        ui.heading(env.t("Import behaviour"));
        let keep = choice(env.store, "KeepLayerFolder", "Ask", &["Ask", "Preserve", "NotPreserve"]);
        let shown = KEEP_LAYER_FOLDER.iter().find(|(key, _)| *key == keep).map_or("", |(_, label)| *label);
        let mut picked = None;
        egui::ComboBox::from_label(env.t("Preserve structure")).selected_text(env.t(shown)).show_ui(ui, |ui| {
            for (key, label) in KEEP_LAYER_FOLDER {
                if ui.selectable_label(keep == key, env.t(label)).clicked() {
                    picked = Some(("KeepLayerFolder", key));
                }
            }
        });
        ui.add_space(6.0);
        ui.heading(env.t("Layer group replacement"));
        let group = choice(env.store, "LayerGroupReplacement", "Node", &LAYER_GROUP_REPLACEMENT);
        egui::ComboBox::from_label(env.t("Replace LayerGroup with")).selected_text(env.t(&group)).show_ui(ui, |ui| {
            for key in LAYER_GROUP_REPLACEMENT {
                if ui.selectable_label(group == key, env.t(key)).clicked() {
                    picked = Some(("LayerGroupReplacement", key));
                }
            }
        });
        ui.label(env.t("Node type to create for imported layer groups when preserving structure."));
        if group == "MeshGroup" {
            ui.weak("This editor imports a MeshGroup replacement as Node.");
        }
        if let Some((key, value)) = picked {
            if let Ok(request) = set_import_default(env.store, key, value) {
                env.out.push(request);
                env.save_store();
            }
        }
    }

    fn text_setting(&mut self, ui: &mut egui::Ui, env: &mut Env, label: &str, key: &str, default: &str) {
        let mut value = env.store.get_or::<String>(key, default.to_owned()).unwrap_or_else(|_| default.to_owned());
        let response = labelled_text(ui, label, &mut value);
        if response.changed() && env.store.set(key, value).is_ok() {
            self.dirty = true;
        }
        if response.lost_focus() && self.dirty {
            self.dirty = false;
            env.save_store();
        }
    }

    fn integration_pane(&mut self, ui: &mut egui::Ui, env: &mut Env) {
        ui.heading("Coding agent (ACP)");
        self.text_setting(ui, env, "Command", "ACP.Command", "");
        self.text_setting(ui, env, "Working Dir (optional)", "ACP.Workdir", "");
        ui.add_space(6.0);
        ui.heading("MCP endpoint offered to the agent");
        self.text_setting(ui, env, "Server name", "MCP.Name", "soul2d");
        let stored = env.store.get_or::<String>("MCP.Headers", "[]".to_owned()).unwrap_or_else(|_| "[]".to_owned());
        let draft = self.headers.get_or_insert(stored);
        let response = labelled_text(ui, "Extra headers (JSON array of name/value)", draft);
        if response.changed() {
            match validate_headers(draft) {
                Ok(()) => {
                    self.headers_error = None;
                    let text = draft.clone();
                    if env.store.set("MCP.Headers", text).is_ok() {
                        self.dirty = true;
                    }
                }
                Err(error) => self.headers_error = Some(error),
            }
        }
        if response.lost_focus() && self.dirty {
            self.dirty = false;
            env.save_store();
        }
        if let Some(error) = &self.headers_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error.as_str());
        }
        ui.add_space(6.0);
        self.mcp_server_section(ui, env);
    }

    /// The editor's own MCP server (D `MCP.Enabled`, `MCP.Host`, `MCP.Port`, `MCP.authEnabled`).
    fn mcp_server_section(&mut self, ui: &mut egui::Ui, env: &mut Env) {
        ui.heading("MCP server (this editor)");
        let stored = McpSettings::load(env.store);
        let draft = self.mcp_draft.get_or_insert(stored.clone());
        ui.checkbox(&mut draft.enabled, "Enable MCP server");
        labelled_text(ui, "MCP host", &mut draft.host);
        let mut port = i64::from(draft.port);
        labelled_number(ui, "MCP port", &mut port, 0..=65535, "");
        draft.port = port.clamp(0, 65535) as u16;
        ui.checkbox(&mut draft.auth, "Require a bearer token (MCP.authEnabled)");
        let changed = *draft != stored;
        if named_button(ui, "Apply MCP settings", "Apply MCP settings", changed || env.mcp.error.is_some()) {
            if draft.store(env.store).is_ok() {
                env.save_store();
                env.out.push(Request::McpApply);
            }
        }
        match (&env.mcp.url, &env.mcp.error) {
            (Some(url), _) => {
                ui.label(format!("Serving on {url}"));
            }
            (None, Some(error)) => {
                ui.colored_label(egui::Color32::LIGHT_RED, error.as_str());
            }
            (None, None) => {
                ui.weak("Off: no port is opened.");
            }
        }
        if let Some(token) = &env.mcp.token {
            let caption = ui.label("Bearer token (copy it into the client; it changes every run)");
            let mut shown = token.clone();
            ui.add(egui::TextEdit::singleline(&mut shown).desired_width(480.0)).labelled_by(caption.id);
        }
        ui.weak("SOUL2D_MCP_BEARER, when set, is the token instead and is never shown; a non-loopback host needs it.");
        ui.weak("D's OAuth flow, approval popup and SSE stream are replaced by this static bearer token.");
    }

    fn shortcuts_pane(&mut self, ui: &mut egui::Ui, env: &mut Env) {
        ui.heading(env.t("Shortcuts"));
        ui.label(env.t("Assign shortcuts to commands. Click Set and press keys. Use Clear to remove a binding."));
        if let Some(capture) = &mut self.capture {
            ui.horizontal(|ui| {
                ui.colored_label(egui::Color32::from_rgb(230, 180, 50), env.t("Capturing shortcut..."));
                ui.checkbox(&mut capture.repeat, env.t("Repeat"));
                let shown = if capture.preview.is_empty() { env.t("Press keys...") } else { capture.preview.clone() };
                ui.label(shown);
            });
            if ui.button(env.t("Cancel")).clicked() {
                self.capture = None;
            }
        }
        if !self.message.is_empty() {
            ui.label(self.message.as_str());
        }
        let caption = ui.label(env.t("Filter actions by name:"));
        ui.text_edit_singleline(&mut self.filter).labelled_by(caption.id);
        let filter = self.filter.to_lowercase();
        let mut start = None;
        let mut clear = None;
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            let mut categories: Vec<&str> = COMMANDS.iter().map(|row| row.1).collect();
            categories.dedup();
            for category in categories {
                let rows: Vec<_> = COMMANDS
                    .iter()
                    .filter(|row| row.1 == category && env.t(row.2).to_lowercase().contains(&filter))
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                egui::CollapsingHeader::new(env.t(category)).default_open(true).show(ui, |ui| {
                    egui::Grid::new(("shortcut_grid", category)).striped(true).show(ui, |ui| {
                        ui.strong(env.t("Action"));
                        ui.strong(env.t("Shortcut"));
                        ui.strong(env.t("Edit"));
                        ui.end_row();
                        for (id, _, label, _, _) in rows {
                            let label = env.t(label);
                            ui.label(label.as_str());
                            let capturing = self.capture.as_ref().is_some_and(|capture| capture.command == *id);
                            let current = env.shortcut_text(id);
                            ui.label(match (capturing, current.is_empty()) {
                                (true, _) => env.t("Press keys..."),
                                (false, true) => env.t("<none>"),
                                (false, false) => current,
                            });
                            ui.horizontal(|ui| {
                                if named_button(ui, "Set", &format!("Set shortcut for {label}"), true) {
                                    start = Some((*id).to_owned());
                                }
                                if named_button(ui, "Clear", &format!("Clear shortcut for {label}"), true) {
                                    clear = Some((*id).to_owned());
                                }
                            });
                            ui.end_row();
                        }
                    });
                });
            }
        });
        if let Some(command) = start {
            self.capture = Some(Capture { command, repeat: false, preview: String::new() });
            self.message.clear();
        }
        if let Some(command) = clear {
            env.shortcuts.clear(&command);
            env.save_shortcuts();
        }
    }
}

// ------------------------------------------------------------------------------------------ stats for nerds

/// The small stats window. Returns false when the user closed it. It repaints only when the editor does,
/// so the frame time is that of the last repaint, not a steady rate.
fn show_nerd_stats(env: &mut Env) -> bool {
    let rows = nerd_stats_rows(env.snapshot, env.ctx.input(|input| input.unstable_dt));
    let mut open = true;
    egui::Window::new(env.t("Stats for Nerds"))
        .id(egui::Id::new("editor_windows_nerd_stats"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .show(env.ctx, |ui| {
            egui::Grid::new("editor_windows_nerd_stats_grid").show(ui, |ui| {
                for (label, value) in &rows {
                    ui.label(env.t(label));
                    ui.label(value.as_str());
                    ui.end_row();
                }
            });
        });
    open
}

// ------------------------------------------------------------------------------------------ welcome and about

struct Welcome {
    step: u8,
}

/// What the user chose on the welcome page.
enum WelcomeChoice {
    New,
    Open,
    Import,
    Recent(String),
}

impl Welcome {
    /// Returns false once the window is closed.
    fn show(&mut self, env: &mut Env) -> (bool, Option<WelcomeChoice>) {
        let mut open = true;
        let mut choice = None;
        let ctx = env.ctx;
        egui::Window::new(env.t("soul2d Start"))
            .id(egui::Id::new("editor_windows_welcome"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.heading("Soul2D");
                ui.label(format!("{} {}", env!("CARGO_PKG_VERSION"), BANNER_ARTIST_NAME));
                ui.label(BANNER_ARTIST_PAGE);
                ui.separator();
                if self.step == 0 {
                    ui.strong(env.t("Quick Setup"));
                    let mut changed = theme_combo(ui, env);
                    language_combo(ui, env);
                    changed |= scale_row(ui, env);
                    if changed {
                        env.save_store();
                    }
                    if ui.button(env.t("Next")).clicked() {
                        if env.store.set(KEY_QUICK_SETUP, true).is_ok() {
                            env.save_store();
                        }
                        self.step = 1;
                    }
                } else {
                    ui.columns(2, |columns| {
                        columns[0].strong(env.t("Create Project"));
                        if link_button(&mut columns[0], env.t("New...")).clicked() {
                            choice = Some(WelcomeChoice::New);
                        }
                        if link_button(&mut columns[0], env.t("Open...")).clicked() {
                            choice = Some(WelcomeChoice::Open);
                        }
                        if link_button(&mut columns[0], env.t("Import...")).on_hover_text("Import PSD").clicked() {
                            choice = Some(WelcomeChoice::Import);
                        }
                        columns[0].add_space(6.0);
                        columns[0].strong(env.t("Recent Projects"));
                        let recent = recent_projects(env.store);
                        if recent.is_empty() {
                            columns[0].label(env.t("No recent projects..."));
                        }
                        for path in recent.iter().take(WELCOME_RECENT) {
                            if link_button(&mut columns[0], base_name(path)).on_hover_text(path.as_str()).clicked() {
                                choice = Some(WelcomeChoice::Recent(path.clone()));
                            }
                        }
                        columns[1].strong(env.t("On the Web"));
                        link_row(&mut columns[1], &env.t("Website"), WEBSITE_URI);
                        link_row(&mut columns[1], &env.t("Documentation"), DOCS_URI);
                    });
                }
            });
        if !open && self.step == 1 {
            // D marks the quick setup done when the window closes after its first page.
            let _ = env.store.set(KEY_QUICK_SETUP, true);
            env.save_store();
        }
        (open && choice.is_none(), choice)
    }
}

fn show_about(env: &mut Env) -> bool {
    let mut open = true;
    let ctx = env.ctx;
    egui::Window::new(env.t("About"))
        .id(egui::Id::new("editor_windows_about"))
        .open(&mut open)
        .default_size([520.0, 440.0])
        .show(ctx, |ui| {
            ui.heading("Soul2D (development)");
            // D prints its gitver string and the soul2d_live and ImGui versions here.
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.label("BSD 2-Clause License. Copyright (c) 2020-2023 Inochi2D Project, 2024 nijigenerate Project, 2026 Soul2D contributors");
            ui.separator();
            link_row(ui, "Website", WEBSITE_URI);
            link_row(ui, &env.t("Documentation"), DOCS_URI);
            link_row(ui, &env.t("Report a Bug"), BUG_REPORT_URI);
            link_row(ui, &env.t("Request a Feature"), FEATURE_REQ_URI);
            link_row(ui, "Banner artist", &format!("{BANNER_ARTIST_NAME} ({BANNER_ARTIST_PAGE})"));
            if let Some(dir) = env.store_path.and_then(Path::parent) {
                link_row(ui, "Configuration folder", &dir.display().to_string());
            }
            ui.separator();
            ui.strong(env.t("Credits"));
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for (heading, lines) in CREDITS {
                    ui.label(egui::RichText::new(*heading).strong());
                    for line in *lines {
                        ui.label(*line);
                    }
                    ui.add_space(4.0);
                }
            });
        });
    open
}

fn request_address_dialog(env: &mut Env, operation: AddressDialogOperation) {
    let arguments = match operation {
        AddressDialogOperation::Open(target) => json!({"action":"open", "target":target.id()}),
        AddressDialogOperation::Copy => json!({"action":"copy"}),
        AddressDialogOperation::Close => json!({"action":"close"}),
    };
    env.out.push(Request::Mcp(McpTarget::AddressDialog, call_request("editor_address_dialog", arguments)));
}

fn address_label(target: AddressDialogTarget) -> &'static str {
    match target {
        AddressDialogTarget::Configuration => "Open Configuration Folder",
        AddressDialogTarget::OnlineDocumentation => "Online Documentation",
        AddressDialogTarget::Soul2dLiveDocumentation => "Soul2DLive Documentation",
        AddressDialogTarget::BugReport => "Report a Bug",
        AddressDialogTarget::FeatureRequest => "Request a Feature",
    }
}

struct AddressDialog {
    target: AddressDialogTarget,
    title: String,
    address: String,
}

fn show_link(env: &mut Env, dialog: &AddressDialog) -> bool {
    let mut open = true;
    let ctx = env.ctx;
    egui::Window::new(&dialog.title)
        .id(egui::Id::new("editor_windows_link"))
        .open(&mut open)
        .collapsible(false)
        .show(ctx, |ui| {
            let mut shown = dialog.address.clone();
            let caption = ui.label("Address (not opened by the editor)");
            ui.add(egui::TextEdit::singleline(&mut shown).desired_width(420.0)).labelled_by(caption.id);
            if ui.button("Copy").clicked() {
                request_address_dialog(env, AddressDialogOperation::Copy);
            }
        });
    open
}

// ------------------------------------------------------------------------------------------ path prompt

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromptKind {
    Open,
    SaveAs,
    ImportPsd,
    ImportKra,
    ImportIki,
    ImportModel3,
    ImportInp,
    ImportFolder,
    Export(ExportKind),
    MergeInp,
    MergeImages,
    ImportSession,
    Screenshot,
    /// The name View > Workspace > Save Workspace gives the layout.
    Workspace,
    /// Tools > Export textures. The text is an existing directory.
    TextureExport,
    /// Tools > Replace textures. The text is the directory `texture.export` wrote.
    TextureReplace,
}

impl PromptKind {
    /// What the text is for, and the window's title, in the words of the editor state.
    pub(crate) fn describe(self) -> (&'static str, &'static str) {
        match self {
            Self::Open => ("open", "Open"),
            Self::SaveAs => ("saveAs", "Save As"),
            Self::ImportPsd => ("import", "Import PSD"),
            Self::ImportKra => ("import", "Import KRA"),
            Self::ImportIki => ("import", "Import Iki model"),
            Self::ImportModel3 => ("import", "Import Live2D model"),
            Self::ImportInp => ("import", "Import soul2d_live puppet"),
            Self::ImportFolder => ("import", "Import Image Folder"),
            Self::ImportSession => ("import", "Import Inochi Session Data"),
            Self::MergeInp => ("import", "Merge soul2d project"),
            Self::MergeImages => ("import", "Merge Image Files; several paths are separated by |"),
            Self::TextureReplace => ("import", "Replace textures; the path is a directory"),
            Self::Export(ExportKind::Image) => ("export", "Export Image"),
            Self::Export(ExportKind::Frames) => ("export", "Export Frames"),
            Self::Export(ExportKind::Inp) => ("export", "Export soul2d_live puppet"),
            Self::Export(ExportKind::Iki { .. }) => ("export", "Export Iki model"),
            Self::Export(ExportKind::Video) => ("export", "Export Video"),
            Self::Screenshot => ("export", "Save Screenshot"),
            Self::TextureExport => ("export", "Export textures; the path is a directory"),
            Self::Workspace => ("workspace", "Save Workspace; the path is the name of the workspace"),
        }
    }
}

struct PathPrompt {
    kind: PromptKind,
    text: String,
    focused: bool,
    model_subdivisions: u8,
}

fn import_request(store: &Settings, op: &str, path: &str) -> Value {
    let group = choice(store, "LayerGroupReplacement", "Node", &LAYER_GROUP_REPLACEMENT);
    let group = if ["Node", "Composite", "DynamicComposite"].contains(&group.as_str()) { group } else { "Node".to_owned() };
    let keep = choice(store, "KeepLayerFolder", "Ask", &["Ask", "Preserve", "NotPreserve"]);
    json!({"op": op, "path": path, "keepStructure": keep != "NotPreserve", "layerGroupNodeType": group})
}

impl PathPrompt {
    fn new(kind: PromptKind, text: String) -> Self {
        Self { kind, text, focused: false, model_subdivisions: 2 }
    }

    /// What accepting the typed text asks the editor to do.
    fn request(&self, store: &Settings, selected: Option<u64>) -> Request {
        let path = self.text.trim().to_owned();
        match self.kind {
            PromptKind::Open => Request::Open(path),
            PromptKind::SaveAs => Request::SaveAs(path),
            PromptKind::ImportPsd => Request::Core(import_request(store, "import.psd", &path)),
            PromptKind::ImportKra => Request::Core(import_request(store, "import.kra", &path)),
            PromptKind::ImportIki => Request::Core(json!({"op":"import.iki", "path":path})),
            PromptKind::ImportModel3 => {
                let mut request = json!({"op":"import.model3", "path":path});
                match self.model_subdivisions {
                    0 => request["combineAxes"] = json!(false),
                    2 => {}
                    count => request["gridSubdivisions"] = json!(count),
                }
                Request::Core(request)
            }
            PromptKind::Export(kind) => Request::Export(kind, path),
            PromptKind::ImportInp => Request::Core(json!({"op": "import.inp", "path": path})),
            PromptKind::ImportFolder => Request::Core(json!({"op": "import.folder", "path": path})),
            PromptKind::MergeInp => Request::Core(json!({"op": "merge.inp", "path": path})),
            PromptKind::MergeImages => {
                // Several files are separated by `|`; the Parts go under the selected node.
                let mut request = json!({"op": "merge.images", "paths": path});
                if let Some(node) = selected {
                    request["parent"] = json!(node);
                }
                Request::Core(request)
            }
            PromptKind::ImportSession => Request::Core(json!({"op": "tool.import_session_data", "path": path})),
            PromptKind::Screenshot => Request::Core(json!({"op": "view.screenshot", "path": path})),
            PromptKind::TextureExport => Request::Core(json!({"op": "texture.export", "directory": path})),
            PromptKind::TextureReplace => Request::Core(json!({"op": "texture.replace", "directory": path})),
            PromptKind::Workspace => Request::Mcp(
                McpTarget::Layout,
                call_request("editor_workspace_save", json!({"name": path})),
            ),
        }
    }

    /// Returns (still open, the request to send).
    fn show(&mut self, env: &mut Env) -> (bool, Option<Request>) {
        let mut open = true;
        let mut cancelled = false;
        let mut request = None;
        let (title, verb) = match self.kind {
            PromptKind::Open => (env.t("Open"), env.t("Open")),
            PromptKind::SaveAs => (env.t("Save As..."), env.t("Save")),
            PromptKind::ImportPsd => ("Import PSD".to_owned(), env.t("Import")),
            PromptKind::ImportKra => (env.t("Import KRA...").trim_end_matches('.').to_owned(), env.t("Import")),
            PromptKind::ImportIki => (env.t("Import Iki model"), env.t("Import")),
            PromptKind::ImportModel3 => (env.t("Import Live2D model"), env.t("Import")),
            PromptKind::Export(ExportKind::Image) => (env.t("Export Image...").trim_end_matches('.').to_owned(), env.t("Export")),
            PromptKind::Export(ExportKind::Frames) => (env.t("Export Frames"), env.t("Export")),
            PromptKind::Export(ExportKind::Inp) => (env.t("Export soul2d_live puppet"), env.t("Export")),
            PromptKind::Export(ExportKind::Iki { .. }) => (env.t("Export Iki model"), env.t("Export")),
            PromptKind::Export(ExportKind::Video) => (env.t("Export Video...").trim_end_matches('.').to_owned(), env.t("Export")),
            PromptKind::ImportInp => (env.t("Import soul2d_live puppet"), env.t("Import")),
            PromptKind::ImportFolder => (env.t("Import Image Folder"), env.t("Import")),
            PromptKind::MergeInp => (env.t("Merge soul2d project"), env.t("Merge")),
            PromptKind::MergeImages => (env.t("Merge Image Files"), env.t("Merge")),
            PromptKind::ImportSession => (env.t("Import Inochi Session Data"), env.t("Import")),
            PromptKind::Screenshot => (env.t("Save Screenshot"), env.t("Save")),
            PromptKind::Workspace => (env.t("Save Workspace"), env.t("Save")),
            PromptKind::TextureExport => (env.t("Export textures...").trim_end_matches('.').to_owned(), env.t("Export")),
            PromptKind::TextureReplace => (env.t("Replace textures...").trim_end_matches('.').to_owned(), env.t("Replace")),
        };
        let ctx = env.ctx;
        egui::Window::new(title)
            .id(egui::Id::new("editor_windows_path_prompt"))
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                if self.kind == PromptKind::ImportModel3 {
                    ui.label(env.t("Choose a .model3.json to make an editable INX project. The model and its PNGs must be in the same folder or subfolders."));
                    ui.label(env.t("Deformers are baked into parameter keys. Combined poses can change. Physics and motion files are skipped."));
                    ui.label(env.t("Two-axis poses"));
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(&mut self.model_subdivisions, 0, env.t("Independent axes"));
                        ui.radio_value(&mut self.model_subdivisions, 1, env.t("Original keys"));
                        ui.radio_value(&mut self.model_subdivisions, 2, env.t("Add midpoints"));
                        ui.radio_value(&mut self.model_subdivisions, 4, env.t("Add quarter steps"));
                    });
                    ui.label(env.t("More samples can improve intermediate poses and increase the INX file size."));
                }
                if let PromptKind::Export(ExportKind::Iki { prefer_keys }) = &mut self.kind {
                    ui.checkbox(prefer_keys, env.t("Prefer motion keys over Iki physics"));
                    if *prefer_keys {
                        ui.label(env.t("Conflicting springs and chains will be removed from the whole copy."));
                    }
                }
                let caption = ui.label(match self.kind {
                    PromptKind::Workspace => "Name",
                    PromptKind::TextureExport | PromptKind::TextureReplace => "Directory",
                    _ => "Path",
                });
                let field = ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(380.0));
                field.clone().labelled_by(caption.id);
                if !self.focused {
                    field.request_focus();
                    self.focused = true;
                }
                let path = self.text.trim().to_owned();
                let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    if self.kind != PromptKind::Workspace {
                        browse_button(ui, env.t("Browse..."), self.kind, &mut self.text);
                    }
                    if (ui.add_enabled(!path.is_empty(), egui::Button::new(verb)).clicked() || enter) && !path.is_empty() {
                        request = Some(self.request(env.store, env.selected));
                    }
                    if ui.button(env.t("Cancel")).clicked() {
                        cancelled = true;
                    }
                });
            });
        (open && !cancelled && request.is_none(), request)
    }
}

/// The file chooser of the operating system that is open, on a thread of its own: the window goes on drawing and
/// answering its clients meanwhile.
#[derive(Clone)]
struct Chooser {
    /// The button and the prompt that get the path.
    owner: (egui::Id, PromptKind),
    /// Dropped by the thread when the chooser has closed.
    running: std::sync::Weak<()>,
    chosen: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

fn chooser(ctx: &egui::Context) -> Option<Chooser> {
    ctx.data(|data| data.get_temp(egui::Id::new("system_file_chooser")))
}

/// A person has a file chooser of the operating system open.
pub(crate) fn chooser_open(ctx: &egui::Context) -> bool {
    chooser(ctx).is_some_and(|chooser| chooser.running.strong_count() > 0)
}

/// Opens the chooser that `ask` shows. Its path goes to `owner`.
pub(crate) fn open_chooser(ctx: &egui::Context, owner: (egui::Id, PromptKind), ask: impl FnOnce() -> Option<String> + Send + 'static) {
    let running = std::sync::Arc::new(());
    let chosen = std::sync::Arc::default();
    let chooser = Chooser { owner, running: std::sync::Arc::downgrade(&running), chosen: std::sync::Arc::clone(&chosen) };
    ctx.data_mut(|data| data.insert_temp(egui::Id::new("system_file_chooser"), chooser));
    let ctx = ctx.clone();
    let run = move || {
        let path = ask();
        *chosen.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = path;
        drop(running);
        ctx.request_repaint();
    };
    // macOS shows its chooser from the main thread only.
    if cfg!(target_os = "macos") { run() } else { std::thread::spawn(run); }
}

/// A "Browse..." button that fills `path` once the person has chosen (#87).
pub(crate) fn browse_button(ui: &mut egui::Ui, label: String, kind: PromptKind, path: &mut String) {
    let button = ui.button(label);
    let owner = (button.id, kind);
    if button.clicked() && !chooser_open(ui.ctx()) {
        let typed = path.clone();
        open_chooser(ui.ctx(), owner, move || browse(kind, &typed));
    }
    if let Some(chooser) = chooser(ui.ctx()).filter(|chooser| chooser.owner == owner && chooser.running.strong_count() == 0) {
        if let Some(chosen) = chooser.chosen.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
            *path = chosen;
        }
    }
}

/// The operating system's file dialog for a path prompt. It starts in the typed directory when there is one; `None`
/// when it is cancelled.
fn browse(kind: PromptKind, typed: &str) -> Option<String> {
    assert!(!cfg!(test), "nobody closes a real file chooser in a test");
    let mut dialog = rfd::FileDialog::new();
    let typed = std::path::Path::new(typed.trim());
    if let Some(directory) = std::iter::once(typed).chain(typed.parent()).find(|path| path.is_dir()) {
        dialog = dialog.set_directory(directory);
    }
    let chosen = match kind {
        PromptKind::Workspace => return None,
        PromptKind::ImportFolder | PromptKind::TextureExport | PromptKind::TextureReplace => dialog.pick_folder(),
        PromptKind::MergeImages => {
            let files = dialog.add_filter("Images", &["png", "tga", "jpg", "jpeg"]).pick_files()?;
            return Some(files.iter().map(|file| file.display().to_string()).collect::<Vec<_>>().join("|"));
        }
        PromptKind::Open => dialog.pick_file(),
        PromptKind::ImportSession => dialog.add_filter("Soul2D project", &["inx", "inp"]).pick_file(),
        // Save keeps a document's own format: INX, or CMO3/CAN3 for a native Live2D document.
        PromptKind::SaveAs => dialog.add_filter("Soul2D project", &["inx"]).add_filter("Live2D model", &["cmo3"])
            .add_filter("Live2D animation", &["can3"]).save_file(),
        PromptKind::ImportPsd => dialog.add_filter("Photoshop document", &["psd"]).pick_file(),
        PromptKind::ImportKra => dialog.add_filter("Krita document", &["kra"]).pick_file(),
        PromptKind::ImportIki => dialog.add_filter("Iki", &["iki"]).pick_file(),
        PromptKind::ImportModel3 => dialog.add_filter("Live2D model (.model3.json)", &["json"]).pick_file(),
        PromptKind::ImportInp => dialog.add_filter("soul2d_live puppet", &["inp"]).pick_file(),
        PromptKind::MergeInp => dialog.add_filter("Soul2D project", &["inx", "inp"]).pick_file(),
        PromptKind::Export(ExportKind::Inp) => dialog.add_filter("soul2d_live puppet", &["inp"]).save_file(),
        PromptKind::Export(ExportKind::Iki { .. }) => dialog.add_filter("Iki", &["iki"]).save_file(),
        PromptKind::Export(ExportKind::Image) => dialog.add_filter("Image", &["png", "tga", "jpg", "jpeg"]).save_file(),
        PromptKind::Export(ExportKind::Frames) => dialog.add_filter("Image", &["png", "tga"]).save_file(),
        PromptKind::Export(ExportKind::Video) => dialog.add_filter("Video", &["mp4", "webm", "mov"]).save_file(),
        PromptKind::Screenshot => dialog.add_filter("PNG image", &["png"]).save_file(),
    };
    chosen.map(|path| path.display().to_string())
}

// ------------------------------------------------------------------------------------------ command palette

enum PaletteAction {
    Run(String),
    Call { name: String, arguments: Value },
    Refresh,
}

enum PaletteActivation {
    Run,
    Enter,
    DoubleClick,
}

#[derive(Clone, Debug, PartialEq)]
enum PaletteList {
    Needed,
    Pending { request: BrowserRequest, previous: SettledPaletteList },
    Ready,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
enum SettledPaletteList { Needed, Ready, Failed(String) }

impl PaletteList {
    fn settled(&self) -> SettledPaletteList {
        match self {
            Self::Needed => SettledPaletteList::Needed,
            Self::Ready => SettledPaletteList::Ready,
            Self::Failed(error) => SettledPaletteList::Failed(error.clone()),
            Self::Pending { previous, .. } => previous.clone(),
        }
    }

    fn cancel(&mut self) {
        if let Self::Pending { previous, .. } = self {
            *self = match previous.clone() {
                SettledPaletteList::Needed => Self::Needed,
                SettledPaletteList::Ready => Self::Ready,
                SettledPaletteList::Failed(error) => Self::Failed(error),
            };
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum PaletteExecution {
    Idle(Option<Outcome>),
    Queued { request: BrowserRequest, previous: Option<Outcome> },
    Executing(BrowserRequest),
}

struct Palette {
    owner: Option<egui::Id>,
    search_view: egui::Id,
    args_view: egui::Id,
    result_view: egui::Id,
    changed: bool,
    tools: Vec<Entry>,
    query: String,
    chosen: Option<String>,
    args: String,
    args_error: Option<String>,
    listing: PaletteList,
    execution: PaletteExecution,
    focus: bool,
}

impl Palette {
    fn new() -> Self {
        Self {
            owner: try_new_input_view(),
            search_view: new_input_view(),
            args_view: new_input_view(),
            result_view: new_input_view(),
            changed: false,
            tools: Vec::new(),
            query: String::new(),
            chosen: None,
            args: String::new(),
            args_error: None,
            listing: PaletteList::Needed,
            execution: PaletteExecution::Idle(None),
            focus: true,
        }
    }

    fn choose(&mut self, entry: &Entry) {
        if self.chosen.as_deref() != Some(&entry.id) {
            self.changed = true;
            self.args_view = new_input_view();
            self.result_view = new_input_view();
            self.chosen = Some(entry.id.clone());
            self.args = match &entry.kind {
                EntryKind::Tool(schema) => args_template(schema),
                EntryKind::Action => String::new(),
            };
            self.args_error = None;
            if let PaletteExecution::Idle(outcome) = &mut self.execution { *outcome = None; }
        }
    }

    fn running(&self) -> bool { !matches!(self.execution, PaletteExecution::Idle(_)) }

    fn outcome(&self) -> Option<&Outcome> {
        match &self.execution { PaletteExecution::Idle(outcome) => outcome.as_ref(), _ => None }
    }

    fn retained_outcome(&self) -> Option<&Outcome> {
        match &self.execution {
            PaletteExecution::Idle(outcome) | PaletteExecution::Queued {previous:outcome,..} => outcome.as_ref(),
            PaletteExecution::Executing(_) => None,
        }
    }

    fn list_error(&self) -> Option<&str> {
        match &self.listing {
            PaletteList::Pending {previous:SettledPaletteList::Failed(error), ..} => Some(error),
            PaletteList::Failed(error) => Some(error),
            _ => None,
        }
    }

    /// Returns (still open, what to do).
    fn show(&mut self, env: &Env) -> (bool, Option<PaletteAction>) {
        let mut open = true;
        let mut action = None;
        let mut activate = None;
        let mut entries = action_entries();
        entries.extend(self.tools.iter().cloned());
        let ctx = env.ctx;
        egui::Window::new(env.t("Command Browser"))
            .id(egui::Id::new("editor_windows_palette"))
            .open(&mut open)
            .default_size([760.0, 480.0])
            .show(ctx, |ui| {
                let search_focused = ui.horizontal(|ui| {
                    let caption = ui.label(env.t("Search"));
                    let field = ui.add(egui::TextEdit::singleline(&mut self.query).id(self.search_view).desired_width(320.0));
                    self.changed |= field.changed();
                    field.clone().labelled_by(caption.id);
                    if self.focus {
                        field.request_focus();
                        self.focus = false;
                    }
                    if ui.button(env.t("Refresh")).clicked() {
                        action = Some(PaletteAction::Refresh);
                    }
                    if matches!(self.listing, PaletteList::Needed | PaletteList::Pending {..}) || self.running() {
                        ui.spinner();
                    }
                    if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                        field.request_focus();
                        activate = Some(PaletteActivation::Enter);
                    }
                    field.has_focus()
                }).inner;
                if let Some(error) = self.list_error() {
                    ui.colored_label(egui::Color32::LIGHT_RED, format!("Tools unavailable: {error}"));
                }
                let found = filter_entries(&entries, &self.query);
                let position = found.iter().position(|entry| Some(&entry.id) == self.chosen.as_ref());
                let step = ui.input(|input| {
                    i32::from(input.key_pressed(egui::Key::ArrowDown)) - i32::from(input.key_pressed(egui::Key::ArrowUp))
                });
                let navigation = (step != 0 && !found.is_empty()).then(|| {
                    position.map_or(0, |at| (at as i32 + step).clamp(0, found.len() as i32 - 1) as usize)
                });
                if position.is_none() && !found.is_empty() {
                    self.choose(found[0]);
                }
                ui.separator();
                ui.columns(2, |columns| {
                    let mut list_focused = false;
                    let mut selection_clicked = false;
                    let mut navigation_response = None;
                    egui::ScrollArea::vertical().id_salt("palette_list").show(&mut columns[0], |ui| {
                        if found.is_empty() {
                            ui.label(env.t("No commands match the filter."));
                        }
                        for (index, entry) in found.iter().enumerate() {
                            let text = if entry.category.is_empty() {
                                entry.label.clone()
                            } else {
                                format!("[{}] {}", entry.category, entry.label)
                            };
                            let selected = Some(&entry.id) == self.chosen.as_ref();
                            let response = ui.selectable_label(selected, text);
                            if response.clicked() {
                                self.choose(entry);
                                ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                                response.request_focus();
                                selection_clicked = true;
                            }
                            list_focused |= response.has_focus();
                            if navigation == Some(index) { navigation_response = Some(response.clone()); }
                            if response.double_clicked() {
                                activate = Some(PaletteActivation::DoubleClick);
                            }
                        }
                    });
                    if !selection_clicked && (search_focused || list_focused) {
                        if let Some(next) = navigation {
                            self.choose(found[next]);
                            if list_focused {
                                ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                                if let Some(response) = navigation_response { response.request_focus(); }
                            }
                        }
                    }
                    let selected = entries.iter().find(|entry| Some(&entry.id) == self.chosen.as_ref()).cloned();
                    egui::ScrollArea::vertical().id_salt("palette_detail").show(&mut columns[1], |ui| {
                        if let Some(entry) = selected {
                            if let Some(chosen) = self.detail(ui, &entry, env) {
                                action = Some(chosen);
                            }
                        }
                    });
                });
            });
        if action.is_none() {
            if let Some(gesture) = activate { action = self.activate(&entries, env, gesture); }
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        (open, action)
    }

    fn activation_allowed(&self, entry: &Entry, env: &Env, gesture: PaletteActivation) -> bool {
        if self.running() || Some(&entry.id) != self.chosen.as_ref()
            || filter_entries(std::slice::from_ref(entry), &self.query).is_empty() {
            return false;
        }
        match &entry.kind {
            EntryKind::Action => env.command_enabled(&entry.id),
            EntryKind::Tool(schema) => matches!(gesture, PaletteActivation::Run)
                || (required_fields(schema).is_empty()
                    && schema["properties"].as_object().is_none_or(|properties|
                        properties.keys().all(|key| matches!(key.as_str(), "reply" | "expectedRevision" | "discardUnsaved")))),
        }
    }

    fn activate(&mut self, entries: &[Entry], env: &Env, gesture: PaletteActivation) -> Option<PaletteAction> {
        let entry = entries.iter().find(|entry| Some(&entry.id) == self.chosen.as_ref())?;
        if !self.activation_allowed(entry, env, gesture) { return None; }
        self.changed = true;
        match &entry.kind {
            EntryKind::Action => Some(PaletteAction::Run(entry.id.clone())),
            EntryKind::Tool(schema) => match validate_arguments(&self.args, schema) {
                Ok(arguments) => {
                    self.args_error = None;
                    self.execution = PaletteExecution::Idle(None);
                    Some(PaletteAction::Call { name: entry.id.clone(), arguments })
                }
                Err(error) => {
                    self.args_error = Some(error);
                    None
                }
            },
        }
    }

    fn detail(&mut self, ui: &mut egui::Ui, entry: &Entry, env: &Env) -> Option<PaletteAction> {
        let mut action = None;
        ui.heading(entry.label.as_str());
        ui.weak(entry.id.as_str());
        if !entry.description.is_empty() {
            ui.label(entry.description.as_str());
        }
        match &entry.kind {
            EntryKind::Action => {
                let shortcut = env.shortcut_text(&entry.id);
                if !shortcut.is_empty() {
                    ui.label(format!("{}: {shortcut}", env.t("Shortcut")));
                }
                let enabled = self.activation_allowed(entry, env, PaletteActivation::Run);
                if ui.add_enabled(enabled, egui::Button::new(env.t("Run Command"))).clicked() {
                    action = self.activate(std::slice::from_ref(entry), env, PaletteActivation::Run);
                }
            }
            EntryKind::Tool(schema) => {
                let required = required_fields(schema);
                let caption = ui.label(format!("Arguments (JSON object); required: {}", required.join(", ")));
                self.changed |= ui.add(egui::TextEdit::multiline(&mut self.args).id(self.args_view)
                    .code_editor().desired_rows(6).desired_width(f32::INFINITY)).labelled_by(caption.id).changed();
                let enabled = self.activation_allowed(entry, env, PaletteActivation::Run);
                if ui.add_enabled(enabled, egui::Button::new(env.t("Run Command"))).clicked() {
                    action = self.activate(std::slice::from_ref(entry), env, PaletteActivation::Run);
                }
            }
        }
        if let Some(error) = &self.args_error {
            ui.colored_label(egui::Color32::LIGHT_RED,error.as_str());
        }
        if let Some(outcome) = self.outcome() {
            ui.separator();
            let color = if outcome.ok { egui::Color32::LIGHT_GREEN } else { egui::Color32::LIGHT_RED };
            ui.colored_label(color, if outcome.ok { "Succeeded" } else { "Failed" });
            let mut shown = outcome.text.clone();
            let caption = ui.label("Result");
            ui.add(egui::TextEdit::multiline(&mut shown).id(self.result_view).code_editor().desired_rows(6).desired_width(f32::INFINITY))
                .labelled_by(caption.id);
        }
        action
    }
}

// ------------------------------------------------------------------------------------------ texture viewer

struct Loaded {
    node: u64,
    revision: u64,
    slots: PartSlots,
    handles: [Option<egui::TextureHandle>; 3],
}

struct TextureViewerControls {
    slot: usize,
    zoom: f32,
}

impl TextureViewerControls {
    fn new() -> Self {
        Self { slot: 0, zoom: 1.0 }
    }

    fn apply(&mut self, slot: Option<usize>, zoom: Option<f64>) {
        if let Some(slot) = slot {
            self.slot = slot;
        }
        if let Some(zoom) = zoom {
            self.zoom = zoom_clamped(zoom);
        }
    }
}

struct TextureViewer {
    controls: TextureViewerControls,
    loaded: Option<Loaded>,
    error: Option<String>,
    loading: bool,
}

impl TextureViewer {
    fn new() -> Self {
        Self { controls: TextureViewerControls::new(), loaded: None, error: None, loading: false }
    }

    /// Stores the decoded textures that the `texture_get` calls made for `node` answered.
    fn deliver(&mut self, ctx: &egui::Context, node: u64, revision: u64, outcome: Result<PartSlots, String>) {
        self.loading = false;
        self.error = None;
        match outcome {
            Ok(slots) => {
                let limit = ctx.input(|input| input.max_texture_side);
                let mut handles = [None, None, None];
                for (position, image) in slots.iter().enumerate() {
                    let Some(image) = image else { continue };
                    if image.width > limit || image.height > limit {
                        self.error = Some(format!("Slot {} is {}x{}, larger than the {limit} px the GPU takes", image.slot, image.width, image.height));
                        continue;
                    }
                    let size = [image.width, image.height];
                    let color = if image.premultiplied {
                        egui::ColorImage::from_rgba_premultiplied(size, &image.rgba)
                    } else {
                        egui::ColorImage::from_rgba_unmultiplied(size, &image.rgba)
                    };
                    handles[position] = Some(ctx.load_texture(
                        format!("part-{node}-slot-{position}"),
                        color,
                        egui::TextureOptions::LINEAR,
                    ));
                }
                self.loaded = Some(Loaded { node, revision, slots, handles });
            }
            Err(error) => {
                self.loaded = None;
                self.error = Some(error);
            }
        }
    }

    /// Returns (still open, load requested for this node).
    fn show(&mut self, env: &Env, load_pending: bool) -> (bool, Option<u64>) {
        let mut open = true;
        let mut load = None;
        let part = env.selected.and_then(|id| find_node(&env.snapshot["model"]["nodes"], id).map(|node| (id, node)));
        let part = part.filter(|(_, node)| node["type"].as_str() == Some("Part"));
        let revision = env.snapshot["revision"].as_u64().unwrap_or(0);
        let ctx = env.ctx;
        egui::Window::new(env.t("Texture Viewer"))
            .id(egui::Id::new("editor_windows_textures"))
            .open(&mut open)
            .default_size([512.0, 512.0])
            .show(ctx, |ui| {
                let Some((id, node)) = part else {
                    ui.label("Select a Part in the node tree to see its textures.");
                    return;
                };
                ui.label(format!("{} (node {id})", node["name"].as_str().unwrap_or("")));
                let model = model_slots(node);
                let listed: Vec<String> = SLOT_NAMES
                    .iter()
                    .zip(model)
                    .map(|(name, slot)| format!("{name}: {}", slot.map_or("-".to_owned(), |slot| slot.to_string())))
                    .collect();
                ui.label(format!("Texture slots in the model: {}", listed.join(", ")));
                if ui.add_enabled(!self.loading && !load_pending, egui::Button::new("Load textures")).clicked() {
                    load = Some(id);
                }
                if let Some(error) = &self.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error.as_str());
                }
                let Some(loaded) = self.loaded.as_ref().filter(|loaded| loaded.node == id) else {
                    ui.weak("Textures are read on request from the session.");
                    return;
                };
                if loaded.revision != revision {
                    ui.colored_label(egui::Color32::YELLOW, "The document changed since these were loaded.");
                }
                let mut slot = self.controls.slot;
                let mut zoom = self.controls.zoom;
                let shown = SLOT_NAMES[slot.min(2)];
                egui::ComboBox::from_label("Slot").selected_text(shown).show_ui(ui, |ui| {
                    for (position, name) in SLOT_NAMES.iter().enumerate() {
                        let detail = loaded.slots[position]
                            .as_ref()
                            .map_or("empty".to_owned(), |image| format!("{}x{}", image.width, image.height));
                        ui.selectable_value(&mut slot, position, format!("{name} ({detail})"));
                    }
                });
                ui.horizontal(|ui| {
                    let caption = ui.label("Zoom");
                    ui.add(egui::Slider::new(&mut zoom, 0.1..=10.0).logarithmic(true).show_value(false))
                        .labelled_by(caption.id);
                    ui.label(format!("{zoom:.2}x"));
                });
                self.controls.apply(Some(slot), Some(f64::from(zoom)));
                match (&loaded.slots[self.controls.slot.min(2)], &loaded.handles[self.controls.slot.min(2)]) {
                    (Some(image), Some(handle)) => {
                        ui.label(format!("{} x {} px, texture slot {}", image.width, image.height, image.slot));
                        let size = egui::vec2(image.width as f32, image.height as f32) * self.controls.zoom;
                        egui::ScrollArea::both().show(ui, |ui| {
                            ui.add(egui::Image::new((handle.id(), size)));
                        });
                    }
                    _ => {
                        ui.label("This slot has no texture.");
                    }
                }
            });
        (open, load)
    }
}

// ------------------------------------------------------------------------------------------ flip pairs window

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FlipCancelTarget {
    identity: String,
}

pub(crate) struct FlipInputState {
    pub(crate) open: bool,
    pub(crate) dirty: bool,
    pub(crate) pending_read: bool,
    pub(crate) identity: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FlipViewTarget { identity: String }

impl FlipViewTarget {
    pub(crate) fn identity(&self) -> &str { &self.identity }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FlipOperationTarget {
    pub(crate) view: FlipViewTarget,
    pub(crate) operation: FlipOperation,
}

#[derive(Clone, Copy)]
pub(crate) enum FlipOpenOrigin { NativeIndependent, RemoteExact }

#[derive(Debug, PartialEq)]
enum FlipReadGuard { NativeIndependent, RemoteExact(FlipViewTarget) }

#[derive(Debug, PartialEq)]
pub struct FlipReadRequest {
    generation: InputEpoch,
    document: ObjectDiscardDocument,
    guard: FlipReadGuard,
}

pub(crate) enum FlipReadAnswer {
    Stored(Option<Vec<u8>>),
    Unreadable(String),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FlipOpenResult { Opened, StaleDocument, Input(InputRefusal), EditorClosing, ConsentInvalid }

struct FlipPendingRead {
    generation: InputEpoch,
    nodes: Vec<(u32, String, String)>,
}

#[derive(Debug, PartialEq)]
pub struct FlipSaveRequest {
    owner: egui::Id,
    input: InputEpoch,
    document: ObjectDiscardDocument,
    payload: Option<Vec<u8>>,
}

pub(crate) enum FlipWriteAnswer { Saved { changed: bool }, Refused(String), Unknown }

pub(crate) struct FlipSaveReceipt {
    request: FlipSaveRequest,
    before: ObjectDiscardDocument,
    after: ObjectDiscardDocument,
    answer: FlipWriteAnswer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FlipSaveResult { Saved, Refused, Unknown, SavedOwnerRetained }

impl FlipSaveRequest {
    pub(crate) fn document(&self) -> &ObjectDiscardDocument { &self.document }
    pub(crate) fn payload(&self) -> Option<&[u8]> { self.payload.as_deref() }

    pub(crate) fn completed(self, before: ObjectDiscardDocument, after: ObjectDiscardDocument,
        answer: FlipWriteAnswer) -> FlipSaveReceipt {
        FlipSaveReceipt {request:self, before, after, answer}
    }
}

#[derive(Default)]
struct FlipFields {
    pairs: Vec<FlipPair>,
    filter: String,
    picked: Option<u32>,
    left: String,
    right: String,
    message: String,
}

impl FlipFields {
    fn text(&self, field: FlipTextField) -> &str {
        match field {FlipTextField::Filter=>&self.filter, FlipTextField::LeftPattern=>&self.left,
            FlipTextField::RightPattern=>&self.right}
    }

    fn text_mut(&mut self, field: FlipTextField) -> &mut String {
        match field {FlipTextField::Filter=>&mut self.filter, FlipTextField::LeftPattern=>&mut self.left,
            FlipTextField::RightPattern=>&mut self.right}
    }

    fn add_enabled(&self) -> bool {
        self.picked.is_some_and(|picked|!self.pairs.iter().any(|pair|pair.parts.contains(&Some(picked))))
    }
}

struct FlipNodeFilter {
    text: String,
    taken: HashSet<u32>,
}

impl FlipNodeFilter {
    fn new(fields: &FlipFields) -> Self {
        Self {text:fields.filter.to_lowercase(),
            taken:fields.pairs.iter().flat_map(|pair|pair.parts.iter().flatten().copied()).collect()}
    }

    fn available(&self, node: &(u32, String, String)) -> bool {
        !self.taken.contains(&node.0) && node.1.to_lowercase().contains(&self.text)
    }
}

fn flip_available_nodes<'a>(fields: &FlipFields, nodes: &'a [(u32, String, String)])
    -> impl Iterator<Item=&'a (u32, String, String)> {
    let filter = FlipNodeFilter::new(fields);
    nodes.iter().filter(move |node|filter.available(node))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FlipRefusal { Input(InputRefusal), Disabled, InvalidTarget }

impl FlipRefusal {
    pub(crate) fn state(self) -> &'static str {
        match self {Self::Input(refusal)=>refusal.state(), Self::Disabled=>"disabled", Self::InvalidTarget=>"invalid_target"}
    }
}

fn execute_flip_edit(fields: &mut FlipFields, nodes: &[(u32, String, String)], edit: FlipEdit)
    -> Result<bool, FlipRefusal> {
    match edit {
        FlipEdit::ReplaceText {field, text} => {*fields.text_mut(field) = text; Ok(true)},
        FlipEdit::Pick {uuid} => {
            if !flip_available_nodes(fields, nodes).any(|node|node.0 == uuid) {return Err(FlipRefusal::InvalidTarget);}
            let changed = fields.picked != Some(uuid); fields.picked = Some(uuid); Ok(changed)
        },
        FlipEdit::Add => {
            if !fields.add_enabled() {return Err(FlipRefusal::Disabled);}
            fields.pairs.push(FlipPair {parts:[fields.picked.take(), None]}); Ok(true)
        },
        FlipEdit::Assign {row, slot} => {
            let picked = fields.picked.ok_or(FlipRefusal::Disabled)?;
            if row >= fields.pairs.len() {return Err(FlipRefusal::InvalidTarget);}
            assign(&mut fields.pairs, picked, row, slot.index()); fields.picked = None; Ok(true)
        },
        FlipEdit::Remove {row} => {
            if row >= fields.pairs.len() {return Err(FlipRefusal::InvalidTarget);}
            fields.pairs.remove(row); Ok(true)
        },
        FlipEdit::Pair => {
            let previous = (fields.pairs.clone(), fields.message.clone());
            let names: Vec<_> = nodes.iter().map(|node|(node.0, node.1.clone())).collect();
            let current = normalize(std::mem::take(&mut fields.pairs));
            match auto_add(&current, &names, &fields.left, &fields.right) {
                Ok((pairs, added)) => {fields.pairs = pairs; fields.message = format!("{added} pairs added");},
                Err(error) => {fields.pairs = current; fields.message = error;},
            }
            Ok(previous.0 != fields.pairs || previous.1 != fields.message)
        },
    }
}

struct FlipWindow {
    fields: FlipFields,
    original: Vec<FlipPair>,
    nodes: Vec<(u32, String, String)>,
    input_epoch: InputEpoch,
    input_view: egui::Id,
    text_views: [egui::Id; 3],
}

/// Returned by the flip window: the pairs to keep, or `None` to leave things as they were.
enum FlipOutcome {
    Open,
    Cancelled,
    Save,
}

impl FlipWindow {
    fn new(pairs: Vec<FlipPair>, nodes: Vec<(u32, String, String)>, message: String, input_epoch: InputEpoch) -> Self {
        let pairs = normalize(pairs);
        let input_view = new_input_view();
        Self {original:pairs.clone(), fields:FlipFields {pairs, message, ..Default::default()}, nodes, input_epoch, input_view,
            text_views:[input_view.with("filter"), input_view.with("left"), input_view.with("right")]}
    }

    fn edit(&mut self, edit: FlipEdit, epochs: &mut InputEpochs) -> Result<(), FlipRefusal> {
        if execute_flip_edit(&mut self.fields, &self.nodes, edit)? {self.input_epoch = epochs.next();}
        Ok(())
    }

    fn text_input(&mut self, ui: &mut egui::Ui, field: FlipTextField, label: &str, epochs: &mut InputEpochs) {
        let mut text = self.fields.text(field).to_owned();
        let caption = ui.label(label);
        if ui.add(egui::TextEdit::singleline(&mut text).id(self.text_views[field.index()])).labelled_by(caption.id).changed() {
            self.edit(FlipEdit::ReplaceText {field, text}, epochs).expect("typed text replacement is valid");
        }
    }

    fn name(&self, uuid: Option<u32>) -> String {
        uuid.map_or("<< Not assigned >>".to_owned(), |uuid| {
            self.nodes.iter().find(|node| node.0 == uuid).map_or(format!("(missing {uuid})"), |node| node.1.clone())
        })
    }

    fn show(&mut self, env: &Env, epochs: &mut InputEpochs) -> FlipOutcome {
        let mut outcome = FlipOutcome::Open;
        let mut open = true;
        let ctx = env.ctx;
        egui::Window::new(env.t("Flip Pairing"))
            .id(egui::Id::new("editor_windows_flip"))
            .open(&mut open)
            .default_size([760.0, 520.0])
            .show(ctx, |ui| {
                if !self.fields.message.is_empty() {
                    ui.weak(self.fields.message.as_str());
                }
                ui.scope_builder(egui::UiBuilder::new().id(self.input_view), |ui| {
                    ui.columns(2, |columns| {
                        self.node_column(&mut columns[0], env, epochs);
                        self.pair_column(&mut columns[1], env, epochs);
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(env.t("Cancel")).clicked() {
                        outcome = FlipOutcome::Cancelled;
                    }
                    if ui.button(env.t("Save")).clicked() {
                        outcome = FlipOutcome::Save;
                    }
                });
            });
        if !open {
            outcome = FlipOutcome::Cancelled;
        }
        outcome
    }

    fn node_column(&mut self, ui: &mut egui::Ui, env: &Env, epochs: &mut InputEpochs) {
        ui.strong("Nodes without a pair");
        self.text_input(ui, FlipTextField::Filter, "Filter nodes", epochs);
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("flip_nodes").max_height(300.0).show(ui, |ui| {
            for (uuid, name, kind) in flip_available_nodes(&self.fields, &self.nodes) {
                if ui.selectable_label(self.fields.picked == Some(*uuid), format!("{name} ({kind})")).clicked() {pick = Some(*uuid);}
            }
        });
        if let Some(uuid) = pick {self.edit(FlipEdit::Pick {uuid}, epochs).expect("displayed node is available");}
        if ui.add_enabled(self.fields.add_enabled(), egui::Button::new("Add as new row")).clicked() {
            self.edit(FlipEdit::Add, epochs).expect("enabled Add has an untaken pick");
        }
        let _ = env;
    }

    fn pair_column(&mut self, ui: &mut egui::Ui, env: &Env, epochs: &mut InputEpochs) {
        self.text_input(ui, FlipTextField::LeftPattern, &env.t("Part 1"), epochs);
        self.text_input(ui, FlipTextField::RightPattern, &env.t("Part 2"), epochs);
        if ui.button(env.t("Pair")).clicked() {
            self.edit(FlipEdit::Pair, epochs).expect("Pair always handles its native error message");
        }
        let mut remove = None;
        let mut put = None;
        egui::ScrollArea::vertical().id_salt("flip_pairs").max_height(300.0).show(ui, |ui| {
            egui::Grid::new("flip_grid").striped(true).show(ui, |ui| {
                for (row, pair) in self.fields.pairs.iter().enumerate() {
                    ui.label(self.name(pair.parts[0]));
                    ui.label(self.name(pair.parts[1]));
                    let has_pick = self.fields.picked.is_some();
                    ui.horizontal(|ui| {
                        let number = row + 1;
                        if named_button(ui, "1", &format!("Use selected node as Part 1 of row {number}"), has_pick) {
                            put = Some((row, 0));
                        }
                        if named_button(ui, "2", &format!("Use selected node as Part 2 of row {number}"), has_pick) {
                            put = Some((row, 1));
                        }
                        if named_button(ui, "x", &format!("Remove row {number}"), true) {
                            remove = Some(row);
                        }
                    });
                    ui.end_row();
                }
            });
        });
        if let Some((row, slot)) = put {
            self.edit(FlipEdit::Assign {row, slot:if slot == 0 {FlipSlot::Part1} else {FlipSlot::Part2}}, epochs)
                .expect("enabled row assignment has a pick and valid row");
        }
        if let Some(row) = remove {
            self.edit(FlipEdit::Remove {row}, epochs).expect("displayed row exists");
        }
    }
}

// ------------------------------------------------------------------------------------------ the windows

/// A viewer load in flight: one `texture_get` per slot the Part lists.
struct TextureLoad {
    node: u64,
    revision: u64,
    /// Positions whose answer has not come yet.
    waiting: [bool; 3],
    slots: PartSlots,
    error: Option<String>,
}

pub(crate) struct FlipContentPage {
    pub(crate) bytes: Vec<u8>,
    pub(crate) next_offset: usize,
    pub(crate) done: bool,
}

mod flip_content {
    use super::{FlipContentPage, FlipNodeFilter, FlipRefusal, FlipWindow};
    use serde::{ser::SerializeSeq, Serialize, Serializer};
    use std::io::{self, Write};

    #[derive(Serialize)]
    #[serde(rename_all="camelCase")]
    struct Projection<'a> {
        filter: &'a str,
        picked: Option<u32>,
        left_pattern: &'a str,
        right_pattern: &'a str,
        message: &'a str,
        nodes: Nodes<'a>,
        rows: Rows<'a>,
        controls: Controls,
    }

    #[derive(Serialize)]
    struct Controls { add: bool, pair: bool, save: bool, cancel: bool }

    struct Nodes<'a> { window: &'a FlipWindow, filter: FlipNodeFilter }

    impl Serialize for Nodes<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            #[derive(Serialize)]
            struct Node<'a> { uuid: u32, name: &'a str, kind: &'a str, available: bool, selected: bool, taken: bool }
            let mut seq = serializer.serialize_seq(Some(self.window.nodes.len()))?;
            for node in &self.window.nodes {
                seq.serialize_element(&Node {uuid:node.0, name:&node.1, kind:&node.2,
                    available:self.filter.available(node), selected:self.window.fields.picked == Some(node.0),
                    taken:self.filter.taken.contains(&node.0)})?;
            }
            seq.end()
        }
    }

    struct Rows<'a> { window: &'a FlipWindow }

    impl Serialize for Rows<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            #[derive(Serialize)]
            #[serde(rename_all="camelCase")]
            struct Row<'a> { index: usize, parts: &'a [Option<u32>; 2], labels: [String; 2], assign_enabled: bool, remove_enabled: bool }
            let mut seq = serializer.serialize_seq(Some(self.window.fields.pairs.len()))?;
            for (index, pair) in self.window.fields.pairs.iter().enumerate() {
                seq.serialize_element(&Row {index, parts:&pair.parts,
                    labels:[self.window.name(pair.parts[0]), self.window.name(pair.parts[1])],
                    assign_enabled:self.window.fields.picked.is_some(), remove_enabled:true})?;
            }
            seq.end()
        }
    }

    struct SliceWriter { offset: usize, limit: usize, position: usize, bytes: Vec<u8> }

    impl Write for SliceWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let next = self.position.checked_add(bytes.len()).ok_or_else(||
                io::Error::new(io::ErrorKind::InvalidInput, "Flip content length overflow"))?;
            let start = self.offset.saturating_sub(self.position).min(bytes.len());
            let end = self.offset.saturating_add(self.limit).saturating_sub(self.position).min(bytes.len());
            if start < end {self.bytes.extend_from_slice(&bytes[start..end]);}
            self.position = next;
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }

    pub(super) fn page(window: &FlipWindow, offset: usize, max_bytes: usize) -> Result<FlipContentPage, FlipRefusal> {
        if !(1..=soul2d_core::editor_controller::FLIP_CONTENT_MAX_BYTES).contains(&max_bytes) {
            return Err(FlipRefusal::InvalidTarget);
        }
        let fields = &window.fields;
        let projection = Projection {filter:&fields.filter, picked:fields.picked, left_pattern:&fields.left,
            right_pattern:&fields.right, message:&fields.message,
            nodes:Nodes {window, filter:FlipNodeFilter::new(fields)}, rows:Rows {window},
            controls:Controls {add:fields.add_enabled(), pair:true, save:true, cancel:true}};
        slice(&projection, offset, max_bytes)
    }

    pub(super) fn slice(projection: &impl Serialize, offset: usize, max_bytes: usize) -> Result<FlipContentPage, FlipRefusal> {
        if !(1..=soul2d_core::editor_controller::browser::PAGE_LIMIT).contains(&max_bytes) {
            return Err(FlipRefusal::InvalidTarget);
        }
        let mut writer = SliceWriter {offset, limit:max_bytes, position:0, bytes:Vec::with_capacity(max_bytes)};
        serde_json::to_writer(&mut writer, projection).map_err(|_|FlipRefusal::InvalidTarget)?;
        if offset > writer.position {return Err(FlipRefusal::InvalidTarget);}
        let next_offset = offset.checked_add(writer.bytes.len()).ok_or(FlipRefusal::InvalidTarget)?;
        Ok(FlipContentPage {bytes:writer.bytes, next_offset, done:next_offset == writer.position})
    }
}

#[derive(Default)]
pub struct Windows {
    ctx: Option<egui::Context>,
    started: bool,
    dark: Option<bool>,
    zoom: Option<f32>,
    /// The font choice last handed to egui.
    dyslexic: Option<bool>,
    welcome: Option<Welcome>,
    settings: Option<SettingsWindow>,
    about: bool,
    palette: Option<Palette>,
    browser_requests: InputEpochs,
    browser_view: BrowserLocalView,
    browser_content: Option<InputEpoch>,
    texture: Option<TextureViewer>,
    /// The texture answers a load of the viewer still waits for.
    texture_request: Option<TextureLoad>,
    flip: Option<FlipWindow>,
    flip_epochs: InputEpochs,
    flip_lifecycle: Option<InputEpoch>,
    /// The nodes of the document while its flip pairs are being read.
    flip_read: Option<FlipPendingRead>,
    /// Answers that need the editor's attention, handed over with the next frame's requests.
    notices: Vec<String>,
    prompt: Option<PathPrompt>,
    link: Option<AddressDialog>,
}

/// Transfer keyboard history while giving a replaced field a fresh IME and focus owner.
fn replace_text_view(ctx: &egui::Context, view: &mut egui::Id, before: String, after: &str) {
    use egui::text::{CCursor, CCursorRange};
    use egui::text_edit::TextEditState;
    let old = TextEditState::load(ctx, *view).unwrap_or_default();
    let count = before.chars().count();
    let mut cursor = old.cursor.char_range().unwrap_or(CCursorRange::one(CCursor::new(count)));
    cursor.primary.index = cursor.primary.index.min(count);
    cursor.secondary.index = cursor.secondary.index.min(count);
    let mut undoer = old.undoer();
    undoer.add_undo(&(cursor, before));
    let cursor = CCursorRange::one(CCursor::new(after.chars().count()));
    let next = (cursor, after.to_owned());
    undoer.feed_state(ctx.input(|input|input.time), &next);
    undoer.add_undo(&next);
    let next_id = new_input_view();
    let mut state = TextEditState::default();
    state.cursor.set_char_range(Some(cursor));
    state.set_undoer(undoer);
    state.store(ctx, next_id);
    ctx.data_mut(|data|data.remove::<TextEditState>(*view));
    ctx.memory_mut(|memory|memory.surrender_focus(*view));
    *view = next_id;
}

impl Windows {
    pub(crate) fn flip_view_identity(&self) -> Option<String> {
        self.flip_epochs.identity("flip_view", &[self.flip_lifecycle, self.flip.as_ref().map(|window|window.input_epoch),
            self.flip_read.as_ref().map(|read|read.generation)])
    }

    pub(crate) fn capture_flip_view(&self, expected: &str) -> Result<FlipViewTarget, InputRefusal> {
        let identity = self.flip_view_identity().ok_or(InputRefusal::IdentityUnavailable)?;
        if identity != expected { return Err(InputRefusal::StaleInput); }
        Ok(FlipViewTarget {identity})
    }

    pub(crate) fn check_flip_view(&self, target: &FlipViewTarget) -> Result<(), InputRefusal> {
        self.capture_flip_view(&target.identity).map(|_|())
    }

    pub(crate) fn capture_flip_operation(&self, expected: &str, operation: FlipOperation)
        -> Result<FlipOperationTarget, InputRefusal> {
        let view = self.capture_flip_view(expected)?;
        if !matches!(operation, FlipOperation::Open) && self.flip.is_none() {return Err(InputRefusal::Unavailable);}
        Ok(FlipOperationTarget {view, operation})
    }

    pub(crate) fn edit_flip_if_current(&mut self, ctx: &egui::Context, target: &FlipViewTarget, edit: FlipEdit)
        -> Result<(), FlipRefusal> {
        self.check_flip_view(target).map_err(FlipRefusal::Input)?;
        let window = self.flip.as_mut().ok_or(FlipRefusal::Input(InputRefusal::Unavailable))?;
        if let FlipEdit::ReplaceText {field, ..} = &edit {
            let field = *field;
            let before_text = window.fields.text(field).to_owned();
            window.edit(edit, &mut self.flip_epochs)?;
            replace_text_view(ctx, &mut window.text_views[field.index()], before_text, window.fields.text(field));
            Ok(())
        } else { window.edit(edit, &mut self.flip_epochs) }
    }

    pub(crate) fn flip_content_page(&self, target: &FlipViewTarget, offset: usize, max_bytes: usize)
        -> Result<FlipContentPage, FlipRefusal> {
        self.check_flip_view(target).map_err(FlipRefusal::Input)?;
        let window = self.flip.as_ref().ok_or(FlipRefusal::Input(InputRefusal::Unavailable))?;
        flip_content::page(window, offset, max_bytes)
    }

    pub(crate) fn begin_flip_open(&mut self, snapshot: &Value, path: Option<&Path>, origin: FlipOpenOrigin)
        -> Result<Option<FlipReadRequest>, InputRefusal> {
        self.flip_read = None;
        self.flip_lifecycle = Some(self.flip_epochs.next());
        if snapshot["documentFormat"] != "inx" {
            self.install_flip(Vec::new(), Vec::new(), "Flip pairs need an open INX document.".to_owned());
            return Ok(None);
        }
        let generation = self.flip_epochs.try_next().ok_or(InputRefusal::IdentityUnavailable)?;
        self.flip_read = Some(FlipPendingRead {generation, nodes:tree_nodes(&snapshot["model"]["nodes"])});
        self.flip_lifecycle = Some(generation);
        let guard = match origin {
            FlipOpenOrigin::NativeIndependent => FlipReadGuard::NativeIndependent,
            FlipOpenOrigin::RemoteExact => {
                let Some(identity) = self.flip_view_identity() else {
                    self.flip_read = None;
                    self.flip_lifecycle = Some(self.flip_epochs.next());
                    return Err(InputRefusal::IdentityUnavailable);
                };
                FlipReadGuard::RemoteExact(FlipViewTarget {identity})
            },
        };
        Ok(Some(FlipReadRequest {generation,
            document:ObjectDiscardDocument {revision:snapshot["revision"].as_u64().expect("host snapshot revision"),
                path:path.map(Path::to_owned)}, guard}))
    }

    pub(crate) fn check_flip_read(&self, request: &FlipReadRequest, document: &ObjectDiscardDocument)
        -> Result<(), FlipOpenResult> {
        if request.document != *document {return Err(FlipOpenResult::StaleDocument);}
        if !self.flip_read.as_ref().is_some_and(|read|read.generation == request.generation) {
            return Err(FlipOpenResult::Input(InputRefusal::StaleInput));
        }
        if let FlipReadGuard::RemoteExact(target) = &request.guard {
            self.check_flip_view(target).map_err(FlipOpenResult::Input)?;
        }
        Ok(())
    }

    pub(crate) fn abort_flip_read(&mut self, request: FlipReadRequest) {
        if self.flip_read.as_ref().is_some_and(|read|read.generation == request.generation) {
            self.flip_read = None;
            self.flip_lifecycle = Some(self.flip_epochs.next());
        }
    }

    pub(crate) fn finish_flip_read(&mut self, request: FlipReadRequest, document: &ObjectDiscardDocument,
        answer: FlipReadAnswer) -> FlipOpenResult {
        if let Err(result) = self.check_flip_read(&request, document) {
            self.abort_flip_read(request);
            return result;
        }
        let nodes = self.flip_read.take().expect("matching read checked").nodes;
        let known = nodes.iter().map(|node|node.0).collect();
        let (pairs, message) = match answer {
            FlipReadAnswer::Stored(None) => (Vec::new(), "The document has no flip pairs yet.".to_owned()),
            FlipReadAnswer::Stored(Some(bytes)) => match parse_flip_config(&bytes, &known) {
                Ok(pairs) => (pairs, "Read from the document.".to_owned()),
                Err(error) => (Vec::new(), format!("The stored flip pairs were not read: {error}")),
            },
            FlipReadAnswer::Unreadable(error) => (Vec::new(), format!("The stored flip pairs were not read: {error}")),
            FlipReadAnswer::Failed(error) => (Vec::new(), format!("The document's flip pairs could not be read: {error}")),
        };
        self.install_flip(pairs, nodes, message);
        FlipOpenResult::Opened
    }

    pub(crate) fn begin_flip_save(&mut self, snapshot: &Value, path: Option<&Path>) -> Result<FlipSaveRequest, InputRefusal> {
        let window = self.flip.as_mut().ok_or(InputRefusal::Unavailable)?;
        let input = self.flip_epochs.try_next().ok_or(InputRefusal::IdentityUnavailable)?;
        window.input_epoch = input;
        Ok(FlipSaveRequest {owner:window.input_view, input,
            document:ObjectDiscardDocument {revision:snapshot["revision"].as_u64().expect("host snapshot revision"),
                path:path.map(Path::to_owned)}, payload:dump_flip_config(&normalize(window.fields.pairs.clone()))})
    }

    pub(crate) fn check_flip_save(&self, request: &FlipSaveRequest) -> bool {
        self.flip.as_ref().is_some_and(|window|window.input_view == request.owner && window.input_epoch == request.input)
    }

    pub(crate) fn finish_flip_save(&mut self, receipt: FlipSaveReceipt, current: &ObjectDiscardDocument,
        disposal_allowed: bool) -> FlipSaveResult {
        match receipt.answer {
            FlipWriteAnswer::Saved {changed} => {
                let revision = receipt.before.revision.checked_add(u64::from(changed));
                if receipt.before != receipt.request.document || revision != Some(receipt.after.revision)
                    || receipt.before.path != receipt.after.path {
                    self.notices.push("Flip pair saving could not be confirmed; the current inputs were kept.".to_owned());
                    return FlipSaveResult::Unknown;
                }
                if disposal_allowed && *current == receipt.after && self.check_flip_save(&receipt.request) {
                    self.cancel_flip_owner(); FlipSaveResult::Saved
                } else { FlipSaveResult::SavedOwnerRetained }
            },
            FlipWriteAnswer::Refused(message) => {
                self.notices.push(format!("Flip pairs were not saved: {message}")); FlipSaveResult::Refused
            },
            FlipWriteAnswer::Unknown => {
                self.notices.push("Flip pair saving could not be confirmed; the current inputs were kept.".to_owned());
                FlipSaveResult::Unknown
            },
        }
    }

    fn flip_cancel_identity(&self) -> Result<String, InputRefusal> {
        let window = self.flip.as_ref().ok_or(InputRefusal::Unavailable)?;
        self.flip_epochs.identity("flip_cancel", &[Some(window.input_epoch)]).ok_or(InputRefusal::IdentityUnavailable)
    }

    pub(crate) fn flip_input_state(&self) -> FlipInputState {
        FlipInputState {
            open:self.flip.is_some(), dirty:self.has_document_draft(), pending_read:self.flip_read.is_some(),
            identity:self.flip_cancel_identity().ok(),
        }
    }

    pub(crate) fn capture_flip_cancel_target(&self, expected: &str) -> Result<FlipCancelTarget, InputRefusal> {
        let identity = self.flip_cancel_identity()?;
        if identity != expected { return Err(InputRefusal::StaleInput); }
        Ok(FlipCancelTarget { identity })
    }

    pub(crate) fn check_flip_cancel_target(&self, target: &FlipCancelTarget) -> Result<(), InputRefusal> {
        self.capture_flip_cancel_target(&target.identity).map(|_|())
    }

    pub(crate) fn cancel_flip_if_current(&mut self, target: &FlipCancelTarget) -> Result<(), InputRefusal> {
        self.check_flip_cancel_target(target)?;
        self.cancel_flip_owner();
        Ok(())
    }

    fn install_flip(&mut self, pairs: Vec<FlipPair>, nodes: Vec<(u32, String, String)>, message: String) {
        let input = self.flip_epochs.next();
        self.flip_lifecycle = Some(input);
        self.flip = Some(FlipWindow::new(pairs, nodes, message, input));
    }

    pub(crate) fn cancel_flip_owner(&mut self) {
        self.flip = None;
        self.flip_lifecycle = Some(self.flip_epochs.next());
    }

    pub fn has_document_draft(&self) -> bool {
        self.flip.as_ref().is_some_and(|flip| normalize(flip.fields.pairs.clone()) != flip.original)
    }

    /// The path prompt that is open.
    pub(crate) fn path_prompt(&self) -> Option<PromptKind> {
        self.prompt.as_ref().map(|prompt| prompt.kind)
    }

    #[cfg(test)]
    pub(crate) fn type_mcp_port_for_test(&mut self, store: &Settings, port: u16) {
        self.settings.as_mut().unwrap().mcp_draft = Some(McpSettings { port, ..McpSettings::load(store) });
    }

    #[cfg(test)]
    pub(crate) fn prompt_for_test(&mut self, kind: PromptKind) {
        self.prompt = Some(PathPrompt::new(kind, String::new()));
    }

    /// Closes the path prompt as its buttons do: `path` accepts it, `None` cancels it.
    pub(crate) fn answer_path_prompt(&mut self, path: Option<&str>, store: &Settings, selected: Option<u64>) -> Option<Request> {
        let mut prompt = self.prompt.take()?;
        prompt.text = path?.to_owned();
        Some(prompt.request(store, selected))
    }

    pub(crate) fn other_quit_pending(&self, store: &Settings) -> bool {
        self.prompt.is_some() || self.settings_pending(store)
    }

    fn settings_pending(&self, store: &Settings) -> bool {
        self.settings.as_ref().is_some_and(|settings| settings.capture.is_some()
            || settings.mcp_draft.as_ref().is_some_and(|draft| *draft != McpSettings::load(store)))
    }

    pub fn forget_document(&mut self) {
        self.cancel_flip_owner();
        self.flip_read = None;
        self.texture_request = None;
        if let Some(viewer) = self.texture.as_mut() {
            viewer.loaded = None;
            viewer.error = None;
            viewer.loading = false;
        }
    }

    pub fn about_open(&self) -> bool {
        self.about
    }

    pub fn set_about_open(&mut self, open: bool) {
        self.about = open;
    }

    pub fn command_browser_open(&self) -> bool {
        self.palette.is_some()
    }

    pub fn set_command_browser_open(&mut self, open: bool) {
        if self.palette.is_some() != open { self.advance_browser_content(); }
        if open {
            if matches!(self.browser_view, BrowserLocalView::Initial) { self.next_browser_view(); }
            self.palette.get_or_insert_with(Palette::new);
        } else {
            self.palette = None;
        }
    }

    fn next_browser_view(&mut self) -> Option<InputEpoch> {
        let next = self.browser_requests.try_next();
        self.browser_view = next.map_or(BrowserLocalView::Exhausted, BrowserLocalView::Live);
        next
    }

    fn current_browser_view(&self) -> Option<InputEpoch> {
        match self.browser_view { BrowserLocalView::Live(view) => Some(view), _ => None }
    }

    fn browser_input(&self) -> Option<BrowserInputCapture> {
        let palette = self.palette.as_ref()?;
        let entry = palette.chosen.as_ref().and_then(|id|
            palette.tools.iter().find(|entry|&entry.id == id).cloned()
                .or_else(||action_entries().into_iter().find(|entry|&entry.id == id)));
        Some(BrowserInputCapture {query:palette.query.clone(), chosen:palette.chosen.clone(), args:palette.args.clone(), entry})
    }

    fn propose_browser(&mut self, env: &Env, target: BrowserReplyTarget, operation: CapturedBrowserOperation) -> Option<NativeBrowserRequest> {
        let document = crate::editor_agent::ObjectDiscardDocument {
            revision:env.snapshot["revision"].as_u64()?, path:env.project.map(Path::to_owned),
        };
        let view = self.current_browser_view()?;
        if document.revision == u64::MAX { return None; }
        let input = (!matches!(&operation, CapturedBrowserOperation::List | CapturedBrowserOperation::Close))
            .then(||self.browser_input()).flatten();
        Some(NativeBrowserRequest {target, view, document, input, operation})
    }

    pub(crate) fn browser_request_is_current(&self, request: &NativeBrowserRequest,
        document: &crate::editor_agent::ObjectDiscardDocument) -> bool {
        document.revision != u64::MAX && &request.document == document
            && self.current_browser_view() == Some(request.view) && self.accepts_browser_target(request.target)
            && request.input.as_ref().is_none_or(|input|self.browser_input().as_ref() == Some(input))
    }

    pub(crate) fn activate_browser(&mut self, request: NativeBrowserRequest,
        document: &crate::editor_agent::ObjectDiscardDocument) -> Result<BrowserExecutionFrame, ()> {
        if !self.browser_request_is_current(&request, document) { return Err(()); }
        let previous = if let BrowserReplyTarget::Call(ticket) = request.target {
            let palette = self.palette.as_mut().ok_or(())?;
            let previous = match &mut palette.execution {
                PaletteExecution::Queued {request:pending,previous} if *pending == ticket => previous.take(),
                _ => return Err(()),
            };
            palette.execution = PaletteExecution::Executing(ticket);
            previous
        } else { None };
        let retained = if matches!(&request.operation,CapturedBrowserOperation::Action(action) if action.keeps_open()) {
            BrowserRetainedResult::Keep(previous)
        } else { BrowserRetainedResult::Publish };
        Ok(BrowserExecutionFrame {captured:request.operation,context:BrowserExecutionContext {
            target:request.target,delivery:Some((request.view,request.document)),transitions:0,retained,
        }})
    }

    pub(crate) fn observe_browser_document(&mut self, document: &crate::editor_agent::ObjectDiscardDocument,
        mut execution: Option<&mut BrowserExecutionContext>) {
        let old_view = self.current_browser_view();
        let own = execution.as_ref().filter(|frame|frame.delivery.as_ref().is_some_and(|(view,_)|Some(*view) == old_view))
            .filter(|frame|self.accepts_browser_target(frame.target)).map(|frame|frame.target);
        let next = self.next_browser_view();
        let own = own.filter(|_|next.is_some());
        if let Some(frame) = execution.as_deref_mut() {
            frame.transitions = frame.transitions.saturating_add(1);
            frame.delivery = (own == Some(frame.target)).then_some(next).flatten().map(|view|(view,document.clone()));
        }
        if let Some(palette) = self.palette.as_mut() {
            if !matches!(own,Some(BrowserReplyTarget::List(_))) { palette.listing.cancel(); }
            if !matches!(own,Some(BrowserReplyTarget::Call(_))) { palette.execution = PaletteExecution::Idle(None); }
        }
    }

    pub(crate) fn complete_browser(&mut self, mut frame: BrowserExecutionContext,
        document: &crate::editor_agent::ObjectDiscardDocument, response: Option<Value>, outcome: Outcome) -> bool {
        if let Some((_, anchor)) = frame.delivery.as_mut() {
            if anchor.path == document.path { anchor.revision = document.revision; }
            else { frame.delivery = None; }
        }
        let live = frame.delivery.as_ref().is_some_and(|(view,anchor)|self.current_browser_view() == Some(*view) && anchor == document)
            && self.accepts_browser_target(frame.target)
            && match frame.target {
                BrowserReplyTarget::Call(ticket) => self.palette.as_ref().is_some_and(|palette|palette.execution == PaletteExecution::Executing(ticket)),
                BrowserReplyTarget::List(_) => true,
            };
        if !live {
            if self.accepts_browser_target(frame.target) {
                if let Some(palette) = self.palette.as_mut() {
                    match frame.target {
                        BrowserReplyTarget::List(_) => palette.listing.cancel(),
                        BrowserReplyTarget::Call(ticket) if palette.execution == PaletteExecution::Executing(ticket) => {
                            palette.execution = PaletteExecution::Idle(None);
                        }
                        _ => {}
                    }
                }
            }
            return false;
        }
        let outcome = match frame.retained {BrowserRetainedResult::Publish=>Some(outcome),BrowserRetainedResult::Keep(previous)=>previous};
        self.store_browser_reply(frame.target, response, outcome);
        true
    }

    fn store_browser_reply(&mut self, target: BrowserReplyTarget, response: Option<Value>, outcome: Option<Outcome>) {
        if !self.accepts_browser_target(target) { return; }
        self.advance_browser_content();
        let Some(palette) = self.palette.as_mut() else { return; };
        match target {
            BrowserReplyTarget::List(_) => {
                let outcome = outcome.unwrap_or(Outcome {ok:false,text:"The catalogue result is unknown".into()});
                palette.listing = if outcome.ok {
                    match response.as_ref().map(parse_tools) {
                        Some(Ok(tools)) => { palette.tools = tools; PaletteList::Ready },
                        Some(Err(error)) => PaletteList::Failed(error),
                        None => PaletteList::Failed("the endpoint sent no response".into()),
                    }
                } else { PaletteList::Failed(outcome.text) };
            }
            BrowserReplyTarget::Call(_) => {
                palette.result_view = new_input_view();
                palette.execution = PaletteExecution::Idle(outcome);
            }
        }
    }

    #[cfg(test)]
    fn deliver_browser(&mut self, target: BrowserReplyTarget, response: Option<Value>) {
        let outcome = match target {
            BrowserReplyTarget::List(_) => Outcome {ok:response.as_ref().is_some_and(|reply|parse_tools(reply).is_ok()),
                text:response.as_ref().and_then(|reply|parse_tools(reply).err()).unwrap_or_else(||"the endpoint sent no response".into())},
            BrowserReplyTarget::Call(_) => call_outcome(response.as_ref()),
        };
        self.store_browser_reply(target, response, Some(outcome));
    }

    pub(crate) fn browser_action_window(&mut self, action: BrowserAction, project: Option<&Path>) {
        match action {
            BrowserAction::Open => self.prompt = Some(PathPrompt::new(PromptKind::Open, String::new())),
            BrowserAction::Save | BrowserAction::SaveAs => {
                self.prompt = Some(PathPrompt::new(PromptKind::SaveAs, project.map(|path|path.display().to_string()).unwrap_or_default()));
            }
            BrowserAction::Settings => { self.settings.get_or_insert_with(SettingsWindow::default); }
            BrowserAction::Browser | BrowserAction::Palette => self.set_command_browser_open(true),
            _ => {}
        }
    }

    fn allocate_browser_request(&mut self) -> Option<BrowserRequest> {
        let owner = self.palette.as_ref()?.owner?;
        self.advance_browser_content();
        match self.browser_requests.try_next() {
            Some(sequence) => Some(BrowserRequest {owner, sequence}),
            None => {
                self.browser_view = BrowserLocalView::Exhausted;
                if let Some(palette) = self.palette.as_mut() {
                    palette.listing.cancel();
                    palette.execution = PaletteExecution::Idle(None);
                }
                None
            }
        }
    }

    fn reject_browser_target(&mut self, target: BrowserReplyTarget, reason: &str) {
        if !self.accepts_browser_target(target) { return; }
        self.advance_browser_content();
        let Some(palette) = self.palette.as_mut() else { return; };
        match target {
            BrowserReplyTarget::List(_) => palette.listing.cancel(),
            BrowserReplyTarget::Call(ticket) => {
                if let PaletteExecution::Queued {request, previous} = &mut palette.execution {
                    if *request == ticket {
                        let previous = previous.take();
                        palette.execution = PaletteExecution::Idle(previous);
                        palette.args_error = Some(reason.into());
                    }
                }
            }
        }
    }

    pub(crate) fn reject_browser(&mut self, request: &NativeBrowserRequest, reason: &str) {
        self.reject_browser_target(request.target, reason);
    }

    fn begin_browser_list(&mut self) -> Option<BrowserRequest> {
        let request = self.allocate_browser_request();
        let palette = self.palette.as_mut()?;
        match request {
            Some(request) => {
                palette.listing = PaletteList::Pending {request, previous:palette.listing.settled()};
                Some(request)
            }
            None => {
                palette.listing = PaletteList::Failed("Command Browser request identity is unavailable".into());
                None
            }
        }
    }

    fn begin_browser_call(&mut self) -> Option<BrowserRequest> {
        if self.palette.as_ref()?.running() { return None; }
        let request = self.allocate_browser_request();
        let palette = self.palette.as_mut()?;
        match request {
            Some(request) => {
                let previous = palette.retained_outcome().cloned();
                palette.execution = PaletteExecution::Queued {request,previous};
                Some(request)
            }
            None => {
                palette.execution = PaletteExecution::Idle(Some(Outcome {
                    ok:false, text:"Command Browser request identity is unavailable".into(),
                }));
                None
            }
        }
    }

    fn accepts_browser_target(&self, target: BrowserReplyTarget) -> bool {
        match target {
            BrowserReplyTarget::List(request) => self.palette.as_ref().is_some_and(|palette|
                palette.owner == Some(request.owner) && matches!(palette.listing,
                    PaletteList::Pending {request:pending, ..} if pending == request)),
            BrowserReplyTarget::Call(request) => self.palette.as_ref().is_some_and(|palette|
                palette.owner == Some(request.owner) && matches!(palette.execution,
                    PaletteExecution::Queued {request:pending,..} | PaletteExecution::Executing(pending) if pending == request)),
        }
    }

    pub fn texture_viewer_open(&self) -> bool {
        self.texture.is_some()
    }

    pub(super) fn set_texture_viewer(&mut self, open: bool, slot: Option<usize>, zoom: Option<f64>) {
        if open {
            self.texture.get_or_insert_with(TextureViewer::new).controls.apply(slot, zoom);
        } else {
            self.texture = None;
        }
    }

    pub(super) fn texture_viewer_state(&self) -> Value {
        self.texture.as_ref().map_or(Value::Null, |viewer| {
            json!({"slot":viewer.controls.slot, "zoom":viewer.controls.zoom})
        })
    }

    pub(super) fn texture_viewer_load_state(&self) -> Value {
        self.texture.as_ref().map_or(Value::Null, |viewer| json!({
            "loading":viewer.loading,
            "pending":self.texture_request.as_ref().map(|load| json!({"node":load.node,"revision":load.revision})),
            "loaded":viewer.loaded.as_ref().map(|loaded| json!({
                "node":loaded.node,"revision":loaded.revision,
                "slots":loaded.slots.iter().zip(&loaded.handles).map(|(image, handle)| image.as_ref().map(|image| json!({
                    "slot":image.slot,"width":image.width,"height":image.height,"displayable":handle.is_some(),
                }))).collect::<Vec<_>>(),
            })),
            "hasError":viewer.error.is_some(),
        }))
    }

    pub(super) fn texture_viewer_load_error(&self) -> Option<&str> {
        self.texture.as_ref().and_then(|viewer| viewer.error.as_deref())
    }

    pub(super) fn begin_texture_viewer_load(
        &mut self, ctx: &egui::Context, snapshot: &Value, selected: Option<u64>,
    ) -> Result<Vec<(McpTarget, Value)>, String> {
        if self.texture.is_none() {
            return Err("Texture Viewer is closed".into());
        }
        if self.texture_request.is_some() {
            return Err("Texture Viewer load is already pending".into());
        }
        let (node, part) = selected.and_then(|id| find_node(&snapshot["model"]["nodes"], id).map(|part| (id, part)))
            .filter(|(_, part)| part["type"] == "Part").ok_or("Select a Part to load its textures")?;
        let revision = snapshot["revision"].as_u64().unwrap_or(0);
        let mut pending = TextureLoad { node, revision, waiting:[false; 3], slots:[None, None, None], error:None };
        let mut requests = Vec::new();
        for (position, slot) in model_slots(part).into_iter().enumerate() {
            let Some(slot) = slot else { continue };
            pending.waiting[position] = true;
            requests.push((McpTarget::Texture(position as u8), call_request("texture_get", json!({"slot":slot}))));
        }
        self.ctx = Some(ctx.clone());
        let viewer = self.texture.as_mut().unwrap();
        viewer.loading = true;
        if requests.is_empty() {
            viewer.deliver(ctx, node, revision, Ok(pending.slots));
        } else {
            self.texture_request = Some(pending);
        }
        Ok(requests)
    }

    pub fn welcome_open(&self) -> bool {
        self.welcome.is_some()
    }

    /// Help > Welcome and `editor_welcome_set`. Opening a closed window starts on Quick Setup until the quick
    /// setup is done; an open window keeps its page. Closing writes nothing, unlike the window's own close button.
    pub fn set_welcome_open(&mut self, open: bool, store: &Settings) {
        if !open {
            self.welcome = None;
        } else if self.welcome.is_none() {
            let done = store.get_or(KEY_QUICK_SETUP, false).unwrap_or(false);
            self.welcome = Some(Welcome { step: u8::from(done) });
        }
    }

    /// The window's own close button after its first page.
    pub fn finish_welcome(&mut self, store: &mut Settings) -> Result<(), String> {
        self.welcome = None;
        store.set(KEY_QUICK_SETUP, true)
    }

    pub fn settings_state(&self) -> Value {
        json!({"open": self.settings.is_some(), "page": self.settings.as_ref().map(|settings| settings.pane.id())})
    }

    /// `false` when it stays open over typed MCP fields that are not applied, or a shortcut being recorded.
    pub fn set_settings_open(&mut self, open: bool, page: Option<&str>, store: &Settings) -> bool {
        if !open {
            if self.settings_pending(store) { return false; }
            self.settings = None;
            return true;
        }
        let settings = self.settings.get_or_insert_with(SettingsWindow::default);
        if let Some(pane) = page.and_then(|page| Pane::ALL.into_iter().find(|pane| pane.id() == page)) {
            settings.pane = pane;
        }
        true
    }

    pub fn address_dialog_state(&self) -> Value {
        self.link.as_ref().map_or(Value::Null, |dialog| json!({
            "target":dialog.target.id(), "title":dialog.title, "address":dialog.address,
        }))
    }

    pub fn apply_address_dialog(
        &mut self, operation: AddressDialogOperation, store_path: Option<&Path>,
        ctx: &egui::Context, translate: &dyn Fn(&str) -> String,
    ) -> Result<(), String> {
        match operation {
            AddressDialogOperation::Open(target) => {
                let address = match target {
                    AddressDialogTarget::Configuration => store_path.and_then(Path::parent)
                        .ok_or("the configuration folder is unavailable")?.display().to_string(),
                    AddressDialogTarget::OnlineDocumentation | AddressDialogTarget::Soul2dLiveDocumentation => DOCS_URI.to_owned(),
                    AddressDialogTarget::BugReport => BUG_REPORT_URI.to_owned(),
                    AddressDialogTarget::FeatureRequest => FEATURE_REQ_URI.to_owned(),
                };
                self.link = Some(AddressDialog { target, title: translate(address_label(target)), address });
            }
            AddressDialogOperation::Copy => {
                let dialog = self.link.as_ref().ok_or("no address dialog is open")?;
                ctx.copy_text(dialog.address.clone());
            }
            AddressDialogOperation::Close => self.link = None,
        }
        Ok(())
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Draws the menu bar and every open window; call once at the top of the editor's `update`.
    pub fn show(&mut self, ctx: &egui::Context, host: Host<'_>) -> WindowFrame {
        let mut env = Env {
            all_keys: host.all_keys,
            browser_node_capture: host.browser_node_capture,
            browser_key_values: host.browser_key_values,
            browser_keys: host.browser_keys,
            ctx,
            snapshot: host.snapshot,
            selected: host.selected_node,
            project: host.project_path,
            store: host.store,
            store_path: host.store_path,
            shortcuts: host.shortcuts,
            locales: host.locales,
            lang: host.lang,
            tr: host.tr,
            mcp: host.mcp,
            out: Vec::new(),
            close: CloseObservation::default(),
        };
        self.ctx = Some(ctx.clone());
        self.apply_look(&env);
        self.start(&mut env);
        if let Some(settings) = self.settings.as_mut() {
            settings.capture_step(&mut env);
        }
        self.own_shortcuts(&mut env);
        self.menu_bar(&mut env);
        self.draw_windows(&mut env);
        env.out.extend(self.notices.drain(..).map(Request::Notice));
        WindowFrame {requests:env.out, close:env.close}
    }

    /// Hands back the endpoint's answer to an `Request::Mcp`.
    pub fn deliver(&mut self, target: McpTarget, response: Option<Value>) {
        match target {
            McpTarget::Texture(position) => self.texture_answer(usize::from(position).min(2), response),
            McpTarget::Viewport => {
                if let Err(error) = structured(response.as_ref()) {
                    self.notices.push(format!("Viewport: {error}"));
                }
            }
            McpTarget::ParameterPanel => {
                if let Err(error) = structured(response.as_ref()) {
                    self.notices.push(format!("Parameters: {error}"));
                }
            }
            McpTarget::AddressDialog => {
                if let Err(error) = structured(response.as_ref()) {
                    self.notices.push(format!("Address: {error}"));
                }
            }
            McpTarget::Layout => {
                if let Err(error) = structured(response.as_ref()) {
                    self.notices.push(format!("Layout: {error}"));
                }
            }
        }
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }

    /// One slot of a viewer load arrived; the viewer is filled when the last one has.
    fn texture_answer(&mut self, position: usize, response: Option<Value>) {
        let Some(load) = self.texture_request.as_mut() else { return };
        load.waiting[position] = false;
        match structured(response.as_ref()).and_then(|answer| slot_image(&answer)) {
            Ok(image) => load.slots[position] = Some(image),
            Err(error) => {
                load.error.get_or_insert(error);
            }
        }
        if load.waiting.contains(&true) {
            return;
        }
        let Some(load) = self.texture_request.take() else { return };
        if let (Some(viewer), Some(ctx)) = (self.texture.as_mut(), self.ctx.as_ref()) {
            let outcome = match load.error {
                Some(error) => Err(error),
                None => Ok(load.slots),
            };
            viewer.deliver(ctx, load.node, load.revision, outcome);
        }
    }

    fn apply_look(&mut self, env: &Env) {
        let dark = dark_mode(env.store);
        if dark != self.dark {
            if let Some(dark) = dark {
                env.ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
            }
            self.dark = dark;
        }
        let dyslexic = use_open_dyslexic(env.store);
        if self.dyslexic != Some(dyslexic) {
            // The first frame installs the fonts `EditorApp::new` set up, so only a change is applied.
            if self.dyslexic.is_some() {
                env.ctx.set_fonts(crate::editor_ui::fonts(dyslexic));
            }
            self.dyslexic = Some(dyslexic);
        }
        let zoom = effective_zoom(env.store, Platform::current());
        if self.zoom != Some(zoom) {
            if self.zoom.is_some() || (zoom - 1.0).abs() > f32::EPSILON {
                env.ctx.set_zoom_factor(zoom);
            }
            self.zoom = Some(zoom);
        }
    }

    /// First frame: D sets `firstrun_complete` and opens the welcome window until the quick setup is done.
    fn start(&mut self, env: &mut Env) {
        if self.started {
            return;
        }
        self.started = true;
        let quick_done = env.store.get_or(KEY_QUICK_SETUP, false).unwrap_or(false);
        let first_run = !env.store.contains(KEY_FIRST_RUN);
        if first_run && env.store.set(KEY_FIRST_RUN, true).is_ok() {
            env.save_store();
        }
        if first_run || !quick_done {
            self.welcome = Some(Welcome { step: u8::from(quick_done) });
        }
    }

    fn own_shortcuts(&mut self, env: &mut Env) {
        let capturing = self.settings.as_ref().is_some_and(|settings| settings.capture.is_some());
        if capturing || env.ctx.wants_keyboard_input() {
            return;
        }
        let events = env.ctx.input(|input| input.events.clone());
        let swap = mac_swap(env.store);
        let mut fired = Vec::new();
        for event in events {
            let Some(press) = key_press(&event, swap) else { continue };
            for id in OWN_SHORTCUTS {
                let Some(binding) = env.shortcuts.binding_for(id) else { continue };
                let chord = Chord { super_key: false, ..binding.chord.clone() };
                let hit = binding.chord.super_key == press.super_key
                    && chord_matches(&chord, press.key, press.command, press.alt, press.shift);
                if hit && (!press.repeat || binding.repeat) {
                    fired.push(*id);
                }
            }
        }
        for id in fired {
            self.run_command(id, env);
        }
    }

    fn prompt_for(&mut self, kind: PromptKind, env: &Env) {
        let text = match (kind, env.project) {
            (PromptKind::SaveAs, Some(path)) => path.display().to_string(),
            _ => String::new(),
        };
        self.prompt = Some(PathPrompt::new(kind, text));
    }

    /// One command by D id, whether it came from a menu, a shortcut or the palette.
    fn run_command(&mut self, id: &str, env: &mut Env) {
        if !env.command_enabled(id) {
            return;
        }
        match id {
            "FileCommand.NewFile"
            | "EditCommand.Undo"
            | "EditCommand.Redo"
            | "AnimationCommand.KeyAll"
            | "AnimationCommand.UnkeyAll" => env.out.push(Request::Command(id.to_owned())),
            "FileCommand.ShowOpenFileDialog" => self.prompt_for(PromptKind::Open, env),
            "FileCommand.ShowSaveFileDialog" if env.project.is_some() => env.out.push(Request::Command(id.to_owned())),
            "FileCommand.ShowSaveFileDialog" | "FileCommand.ShowSaveFileAsDialog" => {
                self.prompt_for(PromptKind::SaveAs, env)
            }
            "EditCommand.ShowSettingsWindow" => {
                self.settings.get_or_insert_with(SettingsWindow::default);
            }
            id if opens_command_browser(id) => env.out.push(Request::Mcp(McpTarget::Layout,
                call_request("editor_command_browser_set", json!({"open":true})))),
            "NodeCommand.CutNode" => env.out.push(Request::NodeCut),
            "NodeCommand.CopyNode" => env.out.push(Request::NodeCopy),
            "NodeCommand.PasteNode" => env.out.push(Request::NodePaste),
            _ => {}
        }
    }
}

/// One click in the menu bar, carried out after the bar is drawn.
enum MenuAction {
    Command(&'static str),
    Open(String),
    OpenAutosave(autosave::AutosaveRecord),
    Address(AddressDialogTarget),
    ImportPsd,
    Prompt(PromptKind),
    /// File > Import > Depth Map.
    PsdDepth,
    /// A boolean setting toggled from a menu check box.
    Stats(bool),
    Panel(&'static str, bool),
    /// View > Workspace: an `editor_workspace_*` tool and the workspace name.
    Workspace(&'static str, String),
    ResetLayout,
    Tool(&'static str),
    About,
    Welcome,
    Textures,
    FlipPairs,
    Quit,
}

fn menu_item(ui: &mut egui::Ui, env: &Env, label: String, id: &str) -> bool {
    let mut button = egui::Button::new(label);
    let shortcut = env.shortcut_text(id);
    if !shortcut.is_empty() {
        button = button.shortcut_text(shortcut);
    }
    let clicked = ui.add_enabled(env.command_enabled(id), button).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

fn plain_item(ui: &mut egui::Ui, label: String) -> bool {
    let clicked = ui.button(label).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

impl Windows {
    fn menu_bar(&mut self, env: &mut Env) {
        let mut action = None;
        let ctx = env.ctx;
        egui::TopBottomPanel::top("editor_windows_menu").show(ctx, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button(env.t("File"), |ui| {
                    for (id, label) in [("FileCommand.NewFile", "New"), ("FileCommand.ShowOpenFileDialog", "Open")] {
                        if menu_item(ui, env, env.t(label), id) {
                            action = Some(MenuAction::Command(id));
                        }
                    }
                    let recent = recent_projects(env.store);
                    let autosaves = autosave::prev_autosaves(env.store);
                    ui.add_enabled_ui(!recent.is_empty(), |ui| {
                        ui.menu_button(env.t("Recent"), |ui| {
                            ui.add_enabled_ui(!autosaves.is_empty(), |ui| {
                                ui.menu_button(env.t("Autosaves"), |ui| {
                                    for record in &autosaves {
                                        if ui.button(base_name(&record.autosave)).on_hover_text(record.autosave.as_str()).clicked() {
                                            action = Some(MenuAction::OpenAutosave(record.clone()));
                                            ui.close();
                                        }
                                    }
                                });
                            });
                            for path in &recent {
                                if ui.button(base_name(path)).on_hover_text(path.as_str()).clicked() {
                                    action = Some(MenuAction::Open(path.clone()));
                                    ui.close();
                                }
                            }
                        });
                    });
                    for (id, label) in [("FileCommand.ShowSaveFileDialog", "Save"), ("FileCommand.ShowSaveFileAsDialog", "Save As...")] {
                        if menu_item(ui, env, env.t(label), id) {
                            action = Some(MenuAction::Command(id));
                        }
                    }
                    ui.menu_button(env.t("Import"), |ui| {
                        if plain_item(ui, "Import PSD...".to_owned()) {
                            action = Some(MenuAction::ImportPsd);
                        }
                        if plain_item(ui, env.t("Import KRA...")) {
                            action = Some(MenuAction::Prompt(PromptKind::ImportKra));
                        }
                        for (kind, label) in [
                            (PromptKind::ImportIki, "Import Iki model"),
                            (PromptKind::ImportModel3, "Import Live2D model"),
                            (PromptKind::ImportInp, "Import soul2d_live puppet"),
                            (PromptKind::ImportFolder, "Import Image Folder"),
                        ] {
                            if plain_item(ui, format!("{}...", env.t(label))) {
                                action = Some(MenuAction::Prompt(kind));
                            }
                        }
                        // The depth import operations refuse native Live2D documents.
                        let depth = egui::Button::new(format!("{}...", env.t("Import Depth Map")));
                        if ui.add_enabled(env.is_inx(), depth).clicked() {
                            ui.close();
                            action = Some(MenuAction::PsdDepth);
                        }
                    });
                    ui.add_enabled_ui(env.is_inx(), |ui| {
                        ui.menu_button(env.t("Export"), |ui| {
                            // "Export Image..." and "Export Video..." are shipped catalog ids; the others are new, so
                            // they get the dots here.
                            for (kind, label) in [
                                (ExportKind::Image, env.t("Export Image...")),
                                (ExportKind::Frames, format!("{}...", env.t("Export Frames"))),
                                (ExportKind::Inp, format!("{}...", env.t("Export soul2d_live puppet"))),
                                (ExportKind::Iki { prefer_keys: false }, format!("{}...", env.t("Export Iki model"))),
                                (ExportKind::Video, env.t("Export Video...")),
                            ] {
                                if plain_item(ui, label) {
                                    action = Some(MenuAction::Prompt(PromptKind::Export(kind)));
                                }
                            }
                        });
                    });
                    ui.menu_button(env.t("Merge"), |ui| {
                        for (kind, label) in [
                            (PromptKind::MergeImages, "Merge Image Files"),
                            (PromptKind::MergeInp, "Merge soul2d project"),
                        ] {
                            if ui.add_enabled(env.is_inx(), egui::Button::new(format!("{}...", env.t(label)))).clicked() {
                                action = Some(MenuAction::Prompt(kind));
                                ui.close();
                            }
                        }
                    });
                    if plain_item(ui, env.t("Close Project")) {
                        // D closes by starting an empty project; unsaved changes are refused first.
                        action = Some(MenuAction::Command("FileCommand.NewFile"));
                    }
                    ui.separator();
                    if plain_item(ui, env.t("Quit")) {
                        action = Some(MenuAction::Quit);
                    }
                });
                ui.menu_button(env.t("Edit"), |ui| {
                    for (id, label) in [("EditCommand.Undo", "Undo"), ("EditCommand.Redo", "Redo")] {
                        if menu_item(ui, env, env.t(label), id) {
                            action = Some(MenuAction::Command(id));
                        }
                    }
                    ui.separator();
                    for (id, label) in [
                        ("NodeCommand.CutNode", "Cut"),
                        ("NodeCommand.CopyNode", "Copy"),
                        ("NodeCommand.PasteNode", "Paste"),
                    ] {
                        if menu_item(ui, env, env.t(label), id) {
                            action = Some(MenuAction::Command(id));
                        }
                    }
                    ui.separator();
                    for (id, label) in [
                        ("EditCommand.ShowSettingsWindow", "Settings"),
                        ("EditCommand.ShowCommandBrowserWindow", "Command Browser"),
                    ] {
                        if menu_item(ui, env, env.t(label), id) {
                            action = Some(MenuAction::Command(id));
                        }
                    }
                });
                ui.menu_button(env.t("View"), |ui| {
                    let folder = env.store_path.and_then(Path::parent);
                    let label = env.t("Open Configuration Folder");
                    if ui.add_enabled(folder.is_some(), egui::Button::new(label.as_str())).clicked() {
                        action = Some(MenuAction::Address(AddressDialogTarget::Configuration));
                        ui.close();
                    }
                    if ui.add_enabled(env.is_inx(), egui::Button::new(format!("{}...", env.t("Save Screenshot")))).clicked() {
                        action = Some(MenuAction::Prompt(PromptKind::Screenshot));
                        ui.close();
                    }
                    if ui.add_enabled(env.is_inx(), egui::Button::new(env.t("Save Snapshot as Guide Image"))).clicked() {
                        action = Some(MenuAction::Tool("sketch.snapshot"));
                        ui.close();
                    }
                    ui.separator();
                    ui.menu_button(env.t("Panels"), |ui| {
                        for (label, key) in PANELS {
                            let mut shown = panel_visible(env.store, key);
                            if ui.checkbox(&mut shown, env.t(label)).changed() {
                                action = Some(MenuAction::Panel(label, shown));
                            }
                        }
                    });
                    let mut stats = nerd_stats(env.store);
                    if ui.checkbox(&mut stats, env.t("Stats for Nerds")).changed() {
                        action = Some(MenuAction::Stats(stats));
                    }
                    if plain_item(ui, env.t("Reset Layout")) {
                        action = Some(MenuAction::ResetLayout);
                    }
                    ui.menu_button(env.t("Workspace"), |ui| {
                        let names = workspace_names(env.store);
                        for name in &names {
                            if plain_item(ui, name.clone()) {
                                action = Some(MenuAction::Workspace("editor_workspace_apply", name.clone()));
                            }
                        }
                        if !names.is_empty() {
                            ui.separator();
                        }
                        if plain_item(ui, format!("{}...", env.t("Save Workspace"))) {
                            action = Some(MenuAction::Prompt(PromptKind::Workspace));
                        }
                        ui.add_enabled_ui(!names.is_empty(), |ui| {
                            ui.menu_button(env.t("Delete Workspace"), |ui| {
                                for name in &names {
                                    if plain_item(ui, name.clone()) {
                                        action = Some(MenuAction::Workspace("editor_workspace_delete", name.clone()));
                                    }
                                }
                            });
                        });
                    });
                });
                ui.menu_button(env.t("Tools"), |ui| {
                    ui.add_enabled_ui(env.is_inx(), |ui| {
                        ui.label(env.t("Puppet Data"));
                        if plain_item(ui, format!("{}...", env.t("Import Inochi Session Data"))) {
                            action = Some(MenuAction::Prompt(PromptKind::ImportSession));
                        }
                        ui.separator();
                        ui.label(env.t("Puppet Texturing"));
                        for (op, label) in [
                            ("tool.premultiply_textures", "Premultiply textures"),
                            ("tool.rebleed_textures", "Bleed textures..."),
                            ("tool.generate_fake_layer_names", "Generate fake layer name info..."),
                        ] {
                            if plain_item(ui, env.t(label)) {
                                action = Some(MenuAction::Tool(op));
                            }
                        }
                        if plain_item(ui, format!("{}...", env.t("Export textures"))) {
                            action = Some(MenuAction::Prompt(PromptKind::TextureExport));
                        }
                        if plain_item(ui, format!("{}...", env.t("Replace textures"))) {
                            action = Some(MenuAction::Prompt(PromptKind::TextureReplace));
                        }
                        ui.separator();
                        ui.label(env.t("Puppet Recovery"));
                        for (op, label) in [
                            ("tool.repair", "Attempt full repair..."),
                            ("tool.regenerate_node_ids", "Regenerate Node IDs"),
                        ] {
                            if plain_item(ui, env.t(label)) {
                                action = Some(MenuAction::Tool(op));
                            }
                        }
                    });
                    ui.separator();
                    if plain_item(ui, env.t("Texture Viewer")) {
                        action = Some(MenuAction::Textures);
                    }
                    if plain_item(ui, env.t("Flip Pairing")) {
                        action = Some(MenuAction::FlipPairs);
                    }
                });
                ui.menu_button(env.t("Help"), |ui| {
                    for target in AddressDialogTarget::ALL.into_iter().skip(1) {
                        if plain_item(ui, env.t(address_label(target))) {
                            action = Some(MenuAction::Address(target));
                        }
                    }
                    ui.separator();
                    if plain_item(ui, env.t("About")) {
                        action = Some(MenuAction::About);
                    }
                    if plain_item(ui, "Welcome".to_owned()) {
                        action = Some(MenuAction::Welcome);
                    }
                });
            });
        });
        match action {
            Some(MenuAction::Command(id)) => self.run_command(id, env),
            Some(MenuAction::Open(path)) => env.out.push(Request::Open(path)),
            Some(MenuAction::OpenAutosave(record)) => env.out.push(Request::OpenAutosave(record)),
            Some(MenuAction::Address(target)) => request_address_dialog(env, AddressDialogOperation::Open(target)),
            Some(MenuAction::ImportPsd) => self.prompt_for(PromptKind::ImportPsd, env),
            Some(MenuAction::Prompt(kind)) => self.prompt_for(kind, env),
            Some(MenuAction::PsdDepth) => env.out.push(Request::OpenPsdDepth),
            Some(MenuAction::Stats(visible)) => env.out.push(Request::Mcp(McpTarget::Layout,
                call_request("editor_settings_set", json!({"key":KEY_NERD_STATS, "value":visible})))),
            Some(MenuAction::Panel(label, visible)) => {
                env.out.push(Request::Mcp(McpTarget::Layout,
                    call_request("editor_panel_set", json!({"panel":label.to_lowercase(), "visible":visible}))));
            }
            Some(MenuAction::Workspace(tool, name)) => {
                env.out.push(Request::Mcp(McpTarget::Layout, call_request(tool, json!({"name": name}))));
            }
            Some(MenuAction::ResetLayout) => {
                env.out.push(Request::Mcp(McpTarget::Layout, call_request("editor_layout_reset", json!({}))));
            }
            Some(MenuAction::Tool(op)) => env.out.push(Request::Core(json!({"op": op}))),
            Some(MenuAction::About) => env.out.push(Request::Mcp(McpTarget::Layout,
                call_request("editor_about_set", json!({"open":true})))),
            Some(MenuAction::Welcome) => env.out.push(Request::Mcp(McpTarget::Layout,
                call_request("editor_welcome_set", json!({"open":true})))),
            Some(MenuAction::Textures) => env.out.push(Request::Mcp(McpTarget::Layout,
                call_request("editor_texture_viewer_set", json!({"open":true})))),
            Some(MenuAction::FlipPairs) => self.open_flip(env),
            Some(MenuAction::Quit) => {
                env.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                env.close.issued = true;
            }
            None => {}
        }
    }

    fn open_flip(&mut self, env: &mut Env) {
        match self.begin_flip_open(env.snapshot, env.project, FlipOpenOrigin::NativeIndependent) {
            Ok(Some(request)) => env.out.push(Request::FlipRead(request)),
            Ok(None) => {},
            Err(_) => env.out.push(Request::Notice("Flip Pairing could not start a fresh read; the current inputs were kept.".into())),
        }
    }

    fn draw_windows(&mut self, env: &mut Env) {
        if let Some(mut welcome) = self.welcome.take() {
            let (keep, choice) = welcome.show(env);
            if keep {
                self.welcome = Some(welcome);
            }
            match choice {
                Some(WelcomeChoice::New) => env.out.push(Request::Command("FileCommand.NewFile".to_owned())),
                Some(WelcomeChoice::Open) => self.prompt_for(PromptKind::Open, env),
                Some(WelcomeChoice::Import) => self.prompt_for(PromptKind::ImportPsd, env),
                Some(WelcomeChoice::Recent(path)) => env.out.push(Request::Open(path)),
                None => {}
            }
        }
        if let Some(mut settings) = self.settings.take() {
            if settings.show(env) {
                self.settings = Some(settings);
            }
        }
        if self.about && !show_about(env) {
            env.out.push(Request::Mcp(McpTarget::Layout,
                call_request("editor_about_set", json!({"open":false}))));
        }
        if nerd_stats(env.store) && !show_nerd_stats(env) {
            env.out.push(Request::Mcp(McpTarget::Layout,
                call_request("editor_settings_set", json!({"key":KEY_NERD_STATS, "value":false}))));
        }
        let browser_frame = self.palette.as_mut().map(|palette| {
            let (keep, action) = palette.show(env);
            let refresh = keep && (matches!(palette.listing, PaletteList::Needed)
                || matches!(&action, Some(PaletteAction::Refresh)));
            (keep, action, refresh)
        });
        if self.palette.as_mut().is_some_and(|p| std::mem::take(&mut p.changed)) {
            self.advance_browser_content();
        }
        if let Some((keep, action, refresh)) = browser_frame {
            if !keep {
                if let Some(ticket) = self.allocate_browser_request() {
                    let palette = self.palette.as_mut().unwrap();
                    let previous = palette.retained_outcome().cloned();
                    palette.execution = PaletteExecution::Queued {request:ticket,previous};
                    let target = BrowserReplyTarget::Call(ticket);
                    if let Some(request) = self.propose_browser(env, target, CapturedBrowserOperation::Close) {
                        env.out.push(Request::Browser(request));
                    } else { self.reject_browser_target(target, "Command Browser lifetime is unavailable"); }
                }
            } else {
                match action {
                    Some(PaletteAction::Run(id)) => {
                        if env.command_enabled(&id) {
                            if let Some(action) = BrowserAction::from_id(&id) {
                                match CapturedBrowserAction::capture(action, env) {
                                    Err(error) => self.palette.as_mut().unwrap().args_error = Some(error),
                                    Ok(captured) => if let Some(ticket) = self.begin_browser_call() {
                                        let target = BrowserReplyTarget::Call(ticket);
                                        if let Some(request) = self.propose_browser(env, target, CapturedBrowserOperation::Action(captured)) {
                                            env.out.push(Request::Browser(request));
                                        } else { self.reject_browser_target(target, "Command Browser lifetime is unavailable"); }
                                    }
                                }
                            }
                        }
                    }
                    Some(PaletteAction::Call { name, arguments }) => {
                        if let Some(request) = self.begin_browser_call() {
                            let target = BrowserReplyTarget::Call(request);
                            if let Some(request) = self.propose_browser(env, target, CapturedBrowserOperation::Tool(call_request(&name, arguments))) {
                                env.out.push(Request::Browser(request));
                            } else { self.reject_browser_target(target, "Command Browser lifetime is unavailable"); }
                        }
                    }
                    Some(PaletteAction::Refresh) | None => {}
                }
                if refresh {
                    if let Some(request) = self.begin_browser_list() {
                        let target = BrowserReplyTarget::List(request);
                        if let Some(request) = self.propose_browser(env, target, CapturedBrowserOperation::List) {
                            env.out.push(Request::Browser(request));
                        } else { self.reject_browser_target(target, "Command Browser lifetime is unavailable"); }
                    }
                }
            }
        }
        let load_pending = self.texture_request.is_some();
        if let Some(viewer) = self.texture.as_mut() {
            let (keep, load) = viewer.show(env, load_pending);
            if !keep {
                env.out.push(Request::Mcp(McpTarget::Layout,
                    call_request("editor_texture_viewer_set", json!({"open":false}))));
            }
            if let Some(node) = load {
                match self.begin_texture_viewer_load(env.ctx, env.snapshot, Some(node)) {
                    Ok(requests) => env.out.extend(requests.into_iter().map(|(target, call)| Request::Mcp(target, call))),
                    Err(error) => env.out.push(Request::Notice(error)),
                }
            }
        }
        if let Some(outcome) = self.flip.as_mut().map(|window|window.show(env, &mut self.flip_epochs)) {
            match outcome {
                FlipOutcome::Open => {},
                FlipOutcome::Cancelled => self.cancel_flip_owner(),
                FlipOutcome::Save => match self.begin_flip_save(env.snapshot, env.project) {
                    Ok(request) => env.out.push(Request::FlipSave(request)),
                    Err(_) => env.out.push(Request::Notice("Flip pairs could not be saved; the current inputs were kept.".to_owned())),
                },
            }
        }
        if let Some(mut prompt) = self.prompt.take() {
            let (keep, request) = prompt.show(env);
            if keep {
                self.prompt = Some(prompt);
            }
            env.out.extend(request);
        }
        if let Some(dialog) = self.link.as_ref() {
            if !show_link(env, dialog) {
                request_address_dialog(env, AddressDialogOperation::Close);
            }
        }
    }
}

#[cfg(test)]
mod logic_tests {
    #[test]
    fn remote_quit_preserves_flip_pairs_path_decisions_and_unapplied_settings() {
        use super::*;
        let store = Settings::empty();
        let mut windows = Windows::default();
        let pending = |windows: &Windows| windows.other_quit_pending(&store) || windows.has_document_draft();
        windows.install_flip(vec![FlipPair { parts: [Some(1), Some(2)] }], Vec::new(), String::new());
        assert!(!pending(&windows));
        windows.flip.as_mut().unwrap().fields.pairs[0].parts[1] = Some(3);
        assert!(pending(&windows));
        windows.flip.as_mut().unwrap().fields.pairs[0].parts[1] = Some(2);
        assert!(!pending(&windows));
        windows.prompt = Some(PathPrompt::new(PromptKind::SaveAs, "pending.inx".into()));
        assert!(pending(&windows));
        windows.prompt = None;
        let mut draft = McpSettings::load(&store);
        draft.enabled = !draft.enabled;
        windows.settings = Some(SettingsWindow { mcp_draft: Some(draft), ..Default::default() });
        assert!(pending(&windows));
        windows.settings.as_mut().unwrap().mcp_draft = Some(McpSettings::load(&store));
        assert!(!pending(&windows));
        windows.forget_document();
        assert!(windows.flip.is_none() && windows.flip_read.is_none());
    }
    use super::*;
    use std::io::Cursor;

    fn temp_file(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("soul2d-windows-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::scratch::scratch(dir.clone());
        dir.join("settings.json")
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn recent_projects_move_to_the_front_and_stop_at_ten() {
        assert_eq!(add_recent(&strings(&["a", "b", "c"]), "b"), strings(&["b", "a", "c"]));
        assert_eq!(add_recent(&[], "x"), strings(&["x"]));
        let full: Vec<String> = (0..10).map(|n| format!("p{n}")).collect();
        let next = add_recent(&full, "new");
        assert_eq!(next.len(), 10);
        assert_eq!((next[0].as_str(), next[9].as_str()), ("new", "p8"));
        // D removes only the first earlier copy.
        assert_eq!(add_recent(&strings(&["a", "x", "a"]), "a"), strings(&["a", "x", "a"]));
    }

    #[cfg(unix)]
    #[test]
    fn two_spellings_of_one_file_share_a_recent_entry() {
        let dir = std::env::temp_dir().join(format!("soul2d-recent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.inx"), b"").unwrap();
        let _ = std::fs::remove_file(dir.with_extension("link"));
        std::os::unix::fs::symlink(&dir, dir.with_extension("link")).unwrap();
        let mut store = Settings::empty();
        remember(&mut store, None, dir.join("a.inx").to_str().unwrap());
        remember(&mut store, None, dir.with_extension("link").join("a.inx").to_str().unwrap());
        let recent = recent_projects(&store);
        std::fs::remove_file(dir.with_extension("link")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(recent.len(), 1);
    }

    #[test]
    fn opening_and_saving_keep_prev_projects_in_the_settings_file() {
        let file = temp_file("recent");
        let mut store = Settings::empty();
        note_opened("/work/a.inx", &mut store, Some(&file));
        // Only a successful `save` request counts, and it records the document's own path.
        note_saved(&json!({"op": "open", "path": "x"}), Some(Path::new("/work/x.inx")), &mut store, Some(&file));
        note_saved(&json!({"op": "save", "path": "ignored"}), Some(Path::new("/work/b.inx")), &mut store, Some(&file));
        note_saved(&json!({"op": "save"}), None, &mut store, Some(&file));
        let reread = Settings::load(&file).unwrap().settings;
        assert_eq!(reread.get::<Vec<String>>("prev_projects").unwrap(), strings(&["/work/b.inx", "/work/a.inx"]));
    }

    #[test]
    fn ui_scale_is_a_clamped_percent_and_ignored_on_macos() {
        let mut store = Settings::empty();
        assert_eq!(ui_scale_percent(&store), 100);
        set_ui_scale_percent(&mut store, 125).unwrap();
        assert_eq!(store.get::<f64>("UIScale").unwrap(), 1.25);
        assert_eq!(effective_zoom(&store, Platform::Linux), 1.25);
        assert_eq!(effective_zoom(&store, Platform::MacOs), 1.0);
        store.set("UIScale", 3.0).unwrap();
        assert_eq!(ui_scale_percent(&store), 200);
        store.set("UIScale", 0.2).unwrap();
        assert_eq!(ui_scale_percent(&store), 100);
    }

    #[test]
    fn dark_mode_is_unset_until_the_user_chooses() {
        let mut store = Settings::empty();
        assert_eq!(dark_mode(&store), None);
        store.set("DarkMode", false).unwrap();
        assert_eq!(dark_mode(&store), Some(false));
        store.set("DarkMode", true).unwrap();
        assert_eq!(dark_mode(&store), Some(true));
    }

    #[test]
    fn autosave_form_uses_d_defaults_and_clamps() {
        let mut store = Settings::empty();
        assert_eq!(autosave_form(&store), autosave::Settings::new(true, 5, 3));
        store.set("AutosaveInterval", 0i64).unwrap();
        store.set("AutosaveFileLimit", 5000i64).unwrap();
        store.set("AutosaveEnabled", false).unwrap();
        assert_eq!(autosave_form(&store), autosave::Settings::new(false, 1, 1000));
        store_autosave(&mut store, &autosave::Settings::new(true, 7, 9)).unwrap();
        assert_eq!(store.get::<i64>("AutosaveInterval").unwrap(), 7);
        assert_eq!(store.get::<i64>("AutosaveFileLimit").unwrap(), 9);
    }

    #[test]
    fn choice_falls_back_to_the_default_for_unknown_values() {
        let mut store = Settings::empty();
        assert_eq!(choice(&store, "KeepLayerFolder", "Ask", &["Ask", "Preserve"]), "Ask");
        store.set("KeepLayerFolder", "Preserve".to_owned()).unwrap();
        assert_eq!(choice(&store, "KeepLayerFolder", "Ask", &["Ask", "Preserve"]), "Preserve");
        store.set("KeepLayerFolder", "Bogus".to_owned()).unwrap();
        assert_eq!(choice(&store, "KeepLayerFolder", "Ask", &["Ask", "Preserve"]), "Ask");
    }

    #[test]
    fn settings_are_read_and_written_from_the_command_line_while_no_editor_is_open() {
        let dir = crate::editor_test_support::temp_dir("settings-cli");
        let run = |arguments: &[&str]| settings_cli(&dir, &arguments.iter().map(|text| text.to_string()).collect::<Vec<_>>());
        let stored = || Settings::load(&soul2d_core::settings::settings_path(&dir)).unwrap().settings;
        for (key, value, shown) in [("AutosaveInterval", "9", json!(9)), ("SaveProjectOnClose", "dontSave", json!("dontSave")),
            ("MCP.Enabled", "true", json!(true)), ("MCP.Port", "18099", json!(18099)), ("MCP.Host", "127.0.0.2", json!("127.0.0.2")),
            ("ACP.Command", "agent --key PLACEHOLDER", json!("set")), ("lang", "en", json!("en"))] {
            assert_eq!(run(&["set", key, value]).unwrap()["value"], shown, "{key}");
        }
        assert_eq!(stored().get::<String>("ACP.Command"), Ok("agent --key PLACEHOLDER".into()));
        assert_eq!(stored().get::<i64>("AutosaveInterval"), Ok(9));
        let headers = dir.join("headers.json");
        std::fs::write(&headers, "[{\"name\":\"X-A\",\"value\":\"PLACEHOLDER\"}]\n").unwrap();
        assert_eq!(run(&["set", "MCP.Headers", &format!("@{}", headers.display())]).unwrap()["value"], "set");
        assert_eq!(run(&["get", "ACP.Workdir"]).unwrap()["value"], "unset");
        let list = run(&["list"]).unwrap().to_string();
        assert!(list.contains("MCP.Headers") && !list.contains("PLACEHOLDER"), "{list}");
        let before = stored();
        for (arguments, start) in [(vec!["set", "MCP.Port", "0"], "MCP.Port must"), (vec!["set", "MCP.Enabled", "on"], "MCP.Enabled must"),
            (vec!["set", "MCP.Headers", "{}"], "Headers must"), (vec!["set", "AutosaveInterval", "0"], "AutosaveInterval must"),
            (vec!["set", "Bogus", "1"], "\"Bogus\" is not a setting"), (vec!["get", "Bogus"], "\"Bogus\" is not a setting"),
            (vec!["get"], "usage"), (vec!["set", "lang", "xx"], "lang must")] {
            assert!(run(&arguments).unwrap_err().starts_with(start), "{arguments:?}");
        }
        assert_eq!(stored(), before);

        let editors = [soul2d_core::settings::lock_for_editor(&dir).unwrap(), soul2d_core::settings::lock_for_editor(&dir).unwrap()];
        assert!(run(&["set", "MCP.Port", "18098"]).unwrap_err().contains("open editor"));
        drop(editors);
        run(&["set", "MCP.Port", "18098"]).unwrap();
        std::fs::write(soul2d_core::settings::settings_path(&dir), "broken").unwrap();
        assert!(run(&["list"]).unwrap_err().contains("unreadable"));
        assert_eq!(std::fs::read(soul2d_core::settings::settings_path(&dir)).unwrap(), b"broken", "it stays where it is");
    }

    #[test]
    fn headers_must_be_an_array_of_name_value_strings() {
        assert_eq!(validate_headers("[]"), Ok(()));
        assert_eq!(validate_headers(r#"[{"name":"X-A","value":"1"}]"#), Ok(()));
        assert_eq!(validate_headers(r#"{"name":"X"}"#), Err("Headers must be a JSON array".to_owned()));
        assert_eq!(
            validate_headers(r#"[{"name":"X"}]"#),
            Err("Header 1 needs string fields \"name\" and \"value\"".to_owned())
        );
        assert!(validate_headers("[").unwrap_err().starts_with("Not valid JSON"));
    }

    #[test]
    fn a_pressed_key_becomes_a_chord_only_for_keys_d_can_bind() {
        let chord = chord_from_press("S", true, false, true).unwrap();
        assert_eq!(chord.format(Platform::Linux), "Ctrl+Shift+S");
        assert_eq!(chord_from_press("F5", false, false, false).unwrap().format(Platform::Linux), "F5");
        assert_eq!(chord_from_press("Left", false, true, false).unwrap().format(Platform::Linux), "Alt+Left");
        assert_eq!(chord_from_press("Escape", false, false, false), None);
        assert_eq!(chord_from_press("-", true, false, false), None);
        assert!(chord_matches(&chord, "S", true, false, true));
        assert!(!chord_matches(&chord, "S", true, false, false));
        assert!(!chord_matches(&chord, "D", true, false, true));
    }

    #[test]
    fn english_tokens_split_names_like_d() {
        assert_eq!(english_token("OpenFile"), "open file");
        assert_eq!(english_token("ListCommand"), "list command");
        assert_eq!(english_token("Add1DParameter"), "add1dparameter");
        // D keeps the punctuation and adds a space after it, which is why tools swap underscores first.
        assert_eq!(english_token("save_as"), "save_ as");
    }

    fn matching(entries: &[Entry], query: &str) -> Vec<String> {
        filter_entries(entries, query).iter().map(|entry| entry.id.clone()).collect()
    }

    #[test]
    fn the_palette_filters_by_label_token_or_category_and_orders_by_label() {
        let entries = action_entries();
        let all = matching(&entries, "");
        assert_eq!(
            all,
            [
                "EditCommand.ShowCommandBrowserWindow",
                "NodeCommand.CopyNode",
                "NodeCommand.CutNode",
                "AnimationCommand.KeyAll",
                "FileCommand.NewFile",
                "FileCommand.ShowOpenFileDialog",
                "NodeCommand.PasteNode",
                "EditCommand.Redo",
                "FileCommand.ShowSaveFileDialog",
                "FileCommand.ShowSaveFileAsDialog",
                "EditCommand.ShowSettingsWindow",
                "PaletteCommand.ListCommand",
                "EditCommand.Undo",
                "AnimationCommand.UnkeyAll",
            ]
        );
        // The label alone ("New") does not contain "new file"; the English token of NewFile does.
        assert_eq!(matching(&entries, "new file"), ["FileCommand.NewFile"]);
        // Category match, case-insensitive: the "Nodes" group.
        assert_eq!(matching(&entries, "NODES"), ["NodeCommand.CopyNode", "NodeCommand.CutNode", "NodeCommand.PasteNode"]);
        assert_eq!(matching(&entries, "redo"), ["EditCommand.Redo"]);
        assert_eq!(matching(&entries, "zzz"), Vec::<String>::new());
        // "save" hits the label of both Save entries; shorter label first.
        assert_eq!(matching(&entries, "save"), ["FileCommand.ShowSaveFileDialog", "FileCommand.ShowSaveFileAsDialog"]);
    }

    fn live_tools() -> Vec<Entry> {
        let mut session = soul2d_core::Session::new();
        let response = session.handle_mcp(&list_request()).unwrap();
        parse_tools(&response).unwrap()
    }

    #[test]
    fn the_sessions_real_tool_list_feeds_the_palette() {
        let tools = live_tools();
        let open = tools.iter().find(|tool| tool.id == "open").expect("the open tool");
        assert_eq!(open.category, "open");
        assert!(open.description.starts_with("Open an INP"), "{}", open.description);
        let EntryKind::Tool(schema) = &open.kind else { panic!("not a tool") };
        assert_eq!(required_fields(schema), ["path"]);
        assert_eq!(args_template(schema), "{\n  \"path\": \"\"\n}");
        assert_eq!(validate_arguments("{}", schema), Err("Missing required field `path`".to_owned()));
        assert_eq!(validate_arguments(r#"{"path": null}"#, schema), Err("Missing required field `path`".to_owned()));
        assert_eq!(validate_arguments(r#"{"path": ""}"#, schema), Err("Missing required field `path`".to_owned()));
        assert_eq!(validate_arguments(r#"{"path": 5}"#, schema), Err("Field `path` must be of type string".to_owned()));
        assert_eq!(validate_arguments("[1]", schema), Err("Arguments must be a JSON object".to_owned()));
        assert!(validate_arguments("{oops", schema).unwrap_err().starts_with("Arguments are not valid JSON"));
        assert_eq!(validate_arguments(r#"{"path": "a.inx"}"#, schema), Ok(json!({"path": "a.inx"})));
        // A tool without required fields accepts empty text.
        let bounds = tools.iter().find(|tool| tool.id == "bounds").expect("the bounds tool");
        let EntryKind::Tool(schema) = &bounds.kind else { panic!("not a tool") };
        assert_eq!(validate_arguments("  ", schema), Ok(json!({})));
        assert_eq!(args_template(schema), "{}");
        // Underscores act as word breaks for the English token, categories come from the first word.
        let all: Vec<Entry> = action_entries().into_iter().chain(tools).collect();
        assert!(matching(&all, "parameter create").contains(&"parameter_create".to_owned()));
        assert!(matching(&all, "node rename").contains(&"node_rename".to_owned()));
    }

    #[test]
    fn a_tool_call_answer_is_summarised_for_the_user() {
        assert_eq!(call_outcome(None), Outcome { ok: false, text: "The endpoint sent no response".to_owned() });
        let rpc_error = json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32601, "message": "method not found"}});
        assert_eq!(call_outcome(Some(&rpc_error)), Outcome { ok: false, text: "method not found".to_owned() });
        let tool_error = json!({"result": {"isError": true, "content": [{"type": "text", "text": "no such file"}]}});
        assert_eq!(call_outcome(Some(&tool_error)), Outcome { ok: false, text: "no such file".to_owned() });
        let done = json!({"result": {"isError": false, "content": [{"type": "image", "data": "x"}, {"type": "text", "text": "{\"a\":1}"}]}});
        assert_eq!(call_outcome(Some(&done)), Outcome { ok: true, text: "{\"a\":1}".to_owned() });
        let long = json!({"result": {"isError": false, "content": [{"type": "text", "text": "é".repeat(OUTCOME_LIMIT + 5)}]}});
        let text = call_outcome(Some(&long)).text;
        assert!(text.ends_with("... (clipped)"));
        assert_eq!(text.chars().count(), OUTCOME_LIMIT + "... (clipped)".chars().count());
        assert_eq!(parse_tools(&rpc_error), Err("method not found".to_owned()));
        assert!(parse_tools(&json!({"result": {}})).is_err());
    }

    fn answer_of(width: u32, height: u32, format: image::ImageFormat, pixel: [u8; 4]) -> Value {
        use base64::Engine;
        let mut data = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(width, height, image::Rgba(pixel)))
            .write_to(&mut data, format)
            .unwrap();
        let name = if format == image::ImageFormat::Tga { "tga" } else { "png" };
        json!({"slot": 3, "width": width, "height": height, "format": name,
            "base64": base64::engine::general_purpose::STANDARD.encode(data.into_inner())})
    }

    #[test]
    fn slot_image_decodes_png_and_tga_answers_and_checks_them() {
        let png = slot_image(&answer_of(2, 1, image::ImageFormat::Png, [10, 20, 30, 40])).unwrap();
        assert_eq!((png.slot, png.width, png.height, png.premultiplied), (3, 2, 1, false));
        assert_eq!(png.rgba, [10, 20, 30, 40, 10, 20, 30, 40]);
        let tga = slot_image(&answer_of(1, 2, image::ImageFormat::Tga, [1, 2, 3, 255])).unwrap();
        assert_eq!((tga.width, tga.height, tga.rgba), (1, 2, vec![1, 2, 3, 255, 1, 2, 3, 255]));

        let mut wrong_size = answer_of(2, 1, image::ImageFormat::Png, [0; 4]);
        wrong_size["width"] = json!(3);
        assert_eq!(slot_image(&wrong_size).unwrap_err(), "Texture slot 3 is 2x1, expected 3x1");
        let mut huge = answer_of(1, 1, image::ImageFormat::Png, [0; 4]);
        huge["width"] = json!(100_000);
        huge["height"] = json!(100_000);
        assert_eq!(slot_image(&huge).unwrap_err(), "Texture slot 3 is too large");
        let mut garbled = answer_of(1, 1, image::ImageFormat::Png, [0; 4]);
        garbled["base64"] = json!("***");
        assert!(slot_image(&garbled).unwrap_err().contains("not valid base64"));
        let mut mislabelled = answer_of(1, 1, image::ImageFormat::Png, [0; 4]);
        mislabelled["format"] = json!("tga");
        assert!(slot_image(&mislabelled).unwrap_err().contains("could not be decoded"));
        let mut unknown = answer_of(1, 1, image::ImageFormat::Png, [0; 4]);
        unknown["format"] = json!("bmp");
        assert_eq!(slot_image(&unknown).unwrap_err(), "Texture slot 3 has an unknown image format");
        assert!(slot_image(&json!({})).is_err());
    }

    #[test]
    fn nodes_are_found_in_the_tree_and_their_model_slots_listed() {
        let tree = json!({"uuid": 1, "name": "Root", "type": "Node", "children": [
            {"uuid": 7, "name": "Left", "type": "Part", "textures": [2, 4294967295u64, null], "children": []},
            {"uuid": 8, "name": "Right", "type": "Node", "children": [{"uuid": 9, "name": "Deep", "type": "Part"}]},
        ]});
        assert_eq!(find_node(&tree, 9).unwrap()["name"], "Deep");
        assert!(find_node(&tree, 100).is_none());
        assert_eq!(model_slots(find_node(&tree, 7).unwrap()), [Some(2), None, None]);
        assert_eq!(
            tree_nodes(&tree),
            [
                (1, "Root".to_owned(), "Node".to_owned()),
                (7, "Left".to_owned(), "Part".to_owned()),
                (8, "Right".to_owned(), "Node".to_owned()),
                (9, "Deep".to_owned(), "Part".to_owned()),
            ]
        );
        assert_eq!(zoom_clamped(0.01), 0.1);
        assert_eq!(zoom_clamped(99.0), 10.0);
        assert_eq!(zoom_clamped(f64::NAN), 1.0);
    }

    fn pair(a: Option<u32>, b: Option<u32>) -> FlipPair {
        FlipPair { parts: [a, b] }
    }

    #[test]
    fn replacing_pairs_drops_empty_ones_and_shifts_a_lone_second_part() {
        let pairs = normalize(vec![pair(None, None), pair(None, Some(5)), pair(Some(1), None), pair(Some(2), Some(3))]);
        assert_eq!(pairs, [pair(Some(5), None), pair(Some(1), None), pair(Some(2), Some(3))]);
    }

    #[test]
    fn adding_a_pair_removes_older_pairs_that_hold_either_node() {
        let start = vec![pair(Some(1), Some(2)), pair(Some(3), Some(4)), pair(Some(5), Some(6))];
        assert_eq!(add_pair(&start, 2, 5), Ok(vec![pair(Some(3), Some(4)), pair(Some(2), Some(5))]));
        assert_eq!(add_pair(&start, 7, 8).unwrap().last(), Some(&pair(Some(7), Some(8))));
        assert_eq!(add_pair(&start, 3, 3), Err("Cannot pair a node with itself".to_owned()));
        assert_eq!(remove_pair(&start, 4, 3), Ok(vec![pair(Some(1), Some(2)), pair(Some(5), Some(6))]));
        assert_eq!(remove_pair(&start, 3, 5), Err("Flip pair not found".to_owned()));
        assert_eq!(pair_for(&start, 4), Some(&pair(Some(3), Some(4))));
        assert_eq!(pair_for(&[pair(Some(9), None)], 9), None);
    }

    fn named(items: &[(u32, &str)]) -> Vec<(u32, String)> {
        items.iter().map(|(id, name)| (*id, (*name).to_owned())).collect()
    }

    #[test]
    fn auto_pairing_matches_names_by_pattern_replacement() {
        let nodes = named(&[(1, "Root"), (2, "Eye_L"), (3, "Eye_R"), (4, "Arm_L_Upper"), (5, "Arm_R_Upper"), (6, "Hat_L")]);
        let (pairs, added) = auto_add(&[], &nodes, "_L", "_R").unwrap();
        assert_eq!(added, 2);
        assert_eq!(pairs, [pair(Some(2), Some(3)), pair(Some(4), Some(5))]);
        // Nodes already paired are skipped on both sides.
        let existing = vec![pair(Some(3), Some(9))];
        let (pairs, added) = auto_add(&existing, &nodes, "_L", "_R").unwrap();
        assert_eq!(added, 1);
        assert_eq!(pairs, [pair(Some(3), Some(9)), pair(Some(4), Some(5))]);
        // Every occurrence is replaced, and a NUL ends a name like in a C string.
        let tricky = named(&[(1, "a_L_a_L"), (2, "a_R_a_R"), (3, "x_L\0junk"), (4, "x_R")]);
        let (pairs, added) = auto_add(&[], &tricky, "_L", "_R").unwrap();
        assert_eq!((added, pairs), (2, vec![pair(Some(1), Some(2)), pair(Some(3), Some(4))]));
        assert_eq!(
            auto_add(&[], &nodes, "", "_R").unwrap_err(),
            "Both leftPattern and rightPattern are required"
        );
    }

    #[test]
    fn assigning_a_node_moves_it_out_of_its_old_pair() {
        let mut pairs = vec![pair(Some(1), Some(2)), pair(Some(3), None)];
        assign(&mut pairs, 2, 1, 1);
        assert_eq!(pairs, [pair(Some(1), None), pair(Some(3), Some(2))]);
        assign(&mut pairs, 3, 0, 1);
        assert_eq!(pairs, [pair(Some(1), Some(3)), pair(None, Some(2))]);
        assign(&mut pairs, 7, 5, 0);
        assert_eq!(pairs.len(), 2, "an unknown row changes nothing");
    }

    #[test]
    fn the_flip_config_payload_has_d_shape_and_resolves_against_known_nodes() {
        let known: HashSet<u32> = [1, 2, 3, 4].into_iter().collect();
        let payload = br#"[{"uuid1":1,"uuid2":2},{"uuid1":4294967295,"uuid2":3},{"uuid1":8,"uuid2":9},{"uuid1":4,"uuid2":77}]"#;
        let pairs = parse_flip_config(payload, &known).unwrap();
        assert_eq!(pairs, [pair(Some(1), Some(2)), pair(Some(3), None), pair(Some(4), None)]);
        assert_eq!(parse_flip_config(b"", &known), Ok(Vec::new()));
        assert!(parse_flip_config(b"{}", &known).unwrap_err().contains("not an array"));
        assert!(parse_flip_config(br#"[{"uuid1":1}]"#, &known).unwrap_err().contains("uuid2"));
        assert!(parse_flip_config(b"[", &known).is_err());
        assert_eq!(dump_flip_config(&[]), None);
        assert_eq!(
            dump_flip_config(&[pair(Some(1), Some(2)), pair(Some(3), None)]).unwrap(),
            br#"[{"uuid1":1,"uuid2":2},{"uuid1":3,"uuid2":4294967295}]"#
        );
    }

    /// A saved INX with one textured Part (node 9) and a flip config entry that pairs it with node 1.
    fn face_file(png: &[u8]) -> Vec<u8> {
        let session = soul2d_core::Session::new();
        let mut model = session.snapshot()["model"].clone();
        model["nodes"]["children"] = json!([{
            "uuid": 9, "name": "Face", "type": "Part", "enabled": true, "zsort": 0.0,
            "textures": [0, u32::MAX, u32::MAX],
            "transform": {"trans": [0.0, 0.0, 0.0], "rot": [0.0, 0.0, 0.0], "scale": [1.0, 1.0]},
            "mesh": {"verts": [0.0, 0.0, 1.0, 0.0, 0.0, 1.0], "uvs": [0.0, 0.0, 1.0, 0.0, 0.0, 1.0],
                     "indices": [0, 1, 2], "origin": [0.0, 0.0]},
        }]);
        let json = serde_json::to_vec(&model).unwrap();
        let mut bytes = b"TRNSRTS\0".to_vec();
        bytes.extend((json.len() as u32).to_be_bytes());
        bytes.extend(&json);
        bytes.extend(b"TEX_SECT");
        bytes.extend(1u32.to_be_bytes());
        bytes.extend((png.len() as u32).to_be_bytes());
        bytes.push(0);
        bytes.extend(png);
        let payload = br#"[{"uuid1":1,"uuid2":9}]"#;
        bytes.extend(b"EXT_SECT");
        bytes.extend(1u32.to_be_bytes());
        bytes.extend((FLIP_CONFIG_KEY.len() as u32).to_be_bytes());
        bytes.extend(FLIP_CONFIG_KEY.as_bytes());
        bytes.extend((payload.len() as u32).to_be_bytes());
        bytes.extend(payload);
        bytes
    }

    #[test]
    fn a_real_session_answers_the_texture_and_flip_calls_the_windows_make() {
        let mut png = Vec::new();
        image::RgbaImage::from_raw(1, 1, vec![10, 20, 30, 40])
            .unwrap()
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let path = temp_file("face").with_file_name("face.inx");
        std::fs::write(&path, face_file(&png)).unwrap();
        let mut session = soul2d_core::Session::new();
        let opened = session.handle_request(&json!({"op": "open", "path": path.to_string_lossy()}));
        assert_eq!(opened["succeeded"], true, "{opened}");

        let answer = session.handle_mcp(&call_request("texture_get", json!({"slot": 0}))).unwrap();
        let image = slot_image(&structured(Some(&answer)).unwrap()).unwrap();
        assert_eq!((image.slot, image.width, image.height, image.rgba), (0, 1, 1, vec![10, 20, 30, 40]));
        let missing = session.handle_mcp(&call_request("texture_get", json!({"slot": 1}))).unwrap();
        assert_eq!(structured(Some(&missing)).unwrap_err(), "texture slot 1 is out of range (1 textures)");

        // The stored pairs come back through `extdata_get` ...
        let known: HashSet<u32> = [1, 9].into_iter().collect();
        let read = session.handle_mcp(&call_request("extdata_get", json!({"key": FLIP_CONFIG_KEY}))).unwrap();
        let (pairs, message) = flip_from_answer(&structured(Some(&read)).unwrap(), &known);
        assert_eq!((pairs.clone(), message.as_str()), (vec![pair(Some(1), Some(9))], "Read from the document."));

        // ... and new ones are stored with `extdata_set`, removing the key when none are left.
        let wanted = vec![pair(Some(9), None)];
        let write = session.handle_mcp(&call_request("extdata_set", flip_store_arguments(&wanted))).unwrap();
        assert!(structured(Some(&write)).is_ok(), "{write}");
        let read = session.handle_mcp(&call_request("extdata_get", json!({"key": FLIP_CONFIG_KEY}))).unwrap();
        assert_eq!(flip_from_answer(&structured(Some(&read)).unwrap(), &known).0, [pair(Some(9), None)]);
        assert_eq!(session.snapshot()["modified"], true);
        let clear = session.handle_mcp(&call_request("extdata_set", flip_store_arguments(&[]))).unwrap();
        assert!(structured(Some(&clear)).is_ok());
        let read = session.handle_mcp(&call_request("extdata_get", json!({"key": FLIP_CONFIG_KEY}))).unwrap();
        let (pairs, message) = flip_from_answer(&structured(Some(&read)).unwrap(), &known);
        assert_eq!((pairs, message.as_str()), (Vec::new(), "The document has no flip pairs yet."));
    }

    #[test]
    fn stored_flip_data_that_cannot_be_read_is_reported_not_guessed() {
        let known: HashSet<u32> = [1].into_iter().collect();
        let bad = json!({"present": true, "base64": "e30="}); // "{}"
        let (pairs, message) = flip_from_answer(&bad, &known);
        assert_eq!((pairs, message.as_str()), (Vec::new(), "The stored flip pairs were not read: FlipConfig is not an array"));
        let garbled = json!({"present": true, "base64": "***"});
        assert!(flip_from_answer(&garbled, &known).1.contains("not valid base64"));
        assert_eq!(flip_store_arguments(&[]), json!({"key": FLIP_CONFIG_KEY, "base64": null}));
        assert_eq!(
            flip_store_arguments(&[pair(Some(1), Some(2))]),
            json!({"key": FLIP_CONFIG_KEY, "base64": "W3sidXVpZDEiOjEsInV1aWQyIjoyfV0="})
        );
    }
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    use egui::accesskit::Role;
    use std::collections::HashMap;

    fn unavailable_browser_node_capture(_:NodeClipboardAction) -> Result<PreparedNodeClipboard,String> {
        Err("No native node capture in this window-only fixture".into())
    }

    fn unavailable_browser_key_values() -> Result<PreparedKeyValues,String> {
        Err("No native key values in this window-only fixture".into())
    }

    /// Everything a frame needs, owned.
    struct Rig {
        project: Option<std::path::PathBuf>,
        browser_keys: [Option<BrowserTimeline>; 2],
        snapshot: Value,
        store: Settings,
        store_path: Option<std::path::PathBuf>,
        shortcuts: ShortcutRegistry,
        locales: Vec<LocaleEntry>,
        selected: Option<u64>,
        /// Key events still in the input after the windows ran: what `editor_ui` would see next.
        keys_left: usize,
        mcp: McpStatus,
    }

    impl Rig {
        fn new() -> Self {
            let part = json!({"uuid": 9, "name": "Face", "type": "Part", "textures": [0, 4294967295u64, null], "children": []});
            let eye = json!({"uuid": 12, "name": "Eye_L", "type": "Node", "children": []});
            let eye2 = json!({"uuid": 13, "name": "Eye_R", "type": "Node", "children": []});
            Self {
                project:None,
                browser_keys:[None,None],
                snapshot: json!({
                    "documentFormat": "inx", "revision": 3, "canUndo": true, "canRedo": false,
                    "history": {"position":1,"count":1},
                    "clipboard": [{"uuid": 1}],
                    "model": {"nodes": {"uuid": 1, "name": "Root", "type": "Node", "children": [part, eye, eye2]}},
                }),
                store: Settings::empty(),
                store_path: None,
                shortcuts: ShortcutRegistry::with_defaults(),
                locales: vec![LocaleEntry {
                    code: "ja".to_owned(),
                    name: "日本語".to_owned(),
                    file: "ja.mo".into(),
                    dir: ".".into(),
                }],
                selected: Some(9),
                keys_left: 0,
                mcp: McpStatus::default(),
            }
        }
    }

    /// The accessibility tree as the screen reader would see it: egui sends only changed nodes, so they
    /// are merged and only those reachable from the root count.
    type Out = Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>;

    #[derive(Default)]
    struct Tree {
        all: HashMap<egui::accesskit::NodeId, egui::accesskit::Node>,
        root: Option<egui::accesskit::NodeId>,
    }

    impl Tree {
        fn absorb(&mut self, output: &egui::FullOutput) -> Out {
            let update = output.platform_output.accesskit_update.clone().expect("accesskit is enabled");
            if let Some(tree) = &update.tree {
                self.root = Some(tree.root);
            }
            for (id, node) in update.nodes {
                self.all.insert(id, node);
            }
            let mut out = Vec::new();
            let mut stack = vec![self.root.expect("a root")];
            while let Some(id) = stack.pop() {
                if let Some(node) = self.all.get(&id) {
                    stack.extend(node.children().iter().copied());
                    out.push((id, node.clone()));
                }
            }
            out
        }
    }

    thread_local! {
        static TREE: std::cell::RefCell<Tree> = std::cell::RefCell::new(Tree::default());
        /// When set, the lookup in `frame` wraps every message id it translates in brackets.
        static MARK_TR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn frame(ctx: &egui::Context, windows: &mut Windows, rig: &mut Rig, events: Vec<egui::Event>) -> (Vec<Request>, Out) {
        frame_with_node_capture(ctx,windows,rig,events,&unavailable_browser_node_capture)
    }

    fn frame_with_node_capture(ctx: &egui::Context, windows: &mut Windows, rig: &mut Rig, events: Vec<egui::Event>,
        capture: &dyn Fn(NodeClipboardAction) -> Result<PreparedNodeClipboard,String>) -> (Vec<Request>, Out) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1100.0, 800.0))),
            events,
            ..Default::default()
        };
        let tr = |msgid: &str| if MARK_TR.get() { format!("[{msgid}]") } else { msgid.to_owned() };
        let browser_keys = [None, None];
        let mut requests = Vec::new();
        let output = ctx.run(input, |ctx| {
            requests = windows.show(
                ctx,
                Host {
                    all_keys: [false; 2],
                    browser_node_capture:capture, browser_key_values:&unavailable_browser_key_values,
                    browser_keys:&browser_keys,
                    snapshot: &rig.snapshot,
                    selected_node: rig.selected,
                    project_path: rig.project.as_deref(),
                    store: &mut rig.store,
                    store_path: rig.store_path.as_deref(),
                    shortcuts: &mut rig.shortcuts,
                    locales: &rig.locales,
                    lang: "en",
                    tr: &tr,
                    mcp: &rig.mcp,
                },
            ).requests;
            rig.keys_left = ctx.input(|input| input.events.iter().filter(|event| matches!(event, egui::Event::Key { .. })).count());
        });
        (requests, TREE.with(|tree| tree.borrow_mut().absorb(&output)))
    }

    fn nodes(output: &Out) -> Out {
        output.clone()
    }

    fn named(node: &egui::accesskit::Node) -> bool {
        node.label().is_some_and(|label| !label.is_empty()) || !node.labelled_by().is_empty()
    }

    fn texts(output: &Out) -> Vec<String> {
        nodes(output).iter().flat_map(|(_, node)| [node.label(), node.value()]).flatten().map(str::to_owned).collect()
    }

    fn has(output: &Out, expected: &str) -> bool {
        texts(output).iter().any(|text| text.contains(expected))
    }

    const CONTROLS: [Role; 7] = [
        Role::Button,
        Role::CheckBox,
        Role::ComboBox,
        Role::SpinButton,
        Role::TextInput,
        Role::MultilineTextInput,
        Role::Slider,
    ];

    /// Returns how many controls were checked.
    fn assert_all_named(output: &Out, context: &str) -> usize {
        let mut count = 0;
        for (_, node) in nodes(output) {
            if CONTROLS.contains(&node.role()) {
                count += 1;
                assert!(named(&node), "{context}: unlabelled {:?} control {:?}", node.role(), node.value());
            }
        }
        count
    }

    fn center(output: &Out, role: Role, label: &str) -> egui::Pos2 {
        let (_, node) = nodes(output)
            .into_iter()
            .find(|(_, node)| {
                // A menu entry's name carries its shortcut after a space.
                node.role() == role
                    && node.label().or_else(|| node.value()).is_some_and(|name| name == label || name.starts_with(&format!("{label} ")))
            })
            .unwrap_or_else(|| {
                let have: Vec<_> = output.iter().map(|(_, n)| (n.role(), n.label().map(str::to_owned))).collect();
                panic!("no {role:?} named {label:?}; have {have:?}")
            });
        let bounds = node.bounds().expect("bounds");
        egui::pos2(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32)
    }

    fn press(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
    }

    /// Lays out twice, clicks the control, and returns the requests of the click frame and the frame after it.
    fn click(ctx: &egui::Context, windows: &mut Windows, rig: &mut Rig, role: Role, label: &str) -> (Vec<Request>, Out) {
        frame(ctx, windows, rig, Vec::new());
        let (_, laid_out) = frame(ctx, windows, rig, Vec::new());
        let at = center(&laid_out, role, label);
        let (mut requests, _) = frame(ctx, windows, rig, vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
        let (later, output) = frame(ctx, windows, rig, Vec::new());
        requests.extend(later);
        (requests, output)
    }

    fn key(key: egui::Key, command: bool, shift: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers { command, ctrl: command, shift, ..Default::default() },
        }
    }

    fn context() -> egui::Context {
        // One tree per test thread; a new context starts a new tree.
        TREE.with(|tree| *tree.borrow_mut() = Tree::default());
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx
    }

    fn loaded_palette(windows: &mut Windows) {
        let mut session = soul2d_core::Session::new();
        windows.set_command_browser_open(true);
        let request = windows.begin_browser_list().unwrap();
        windows.deliver_browser(BrowserReplyTarget::List(request), session.handle_mcp(&list_request()));
    }

    fn choose(windows: &mut Windows, id: &str) {
        let palette = windows.palette.as_mut().unwrap();
        let entry = palette.tools.iter().find(|entry| entry.id == id).cloned().expect("a tool of that name");
        palette.choose(&entry);
    }

    #[test]
    fn every_control_of_every_window_has_an_accessibility_name() {
        let ctx = context();
        let mut rig = Rig::new();
        let mut windows = Windows::new();
        // First frame: first run, so the welcome window opens on its quick setup page.
        let (requests, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(requests.is_empty(), "drawing alone asks for nothing: {requests:?}");
        assert!(rig.store.get::<bool>("firstrun_complete").unwrap());
        assert!(has(&output, "Quick Setup") && has(&output, "Color Theme") && has(&output, "Next"));
        let mut checked = assert_all_named(&output, "welcome step 0");

        windows.welcome = Some(Welcome { step: 1 });
        rig.store.set("prev_projects", strings(&["/work/rig/a.inx", "/work/b.inx"])).unwrap();
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        for expected in ["Create Project", "New...", "Recent Projects", "a.inx", "On the Web", "https://github.com/geekjapan/Soul2D"] {
            assert!(has(&output, expected), "welcome: missing {expected:?} in {:?}", texts(&output));
        }
        checked += assert_all_named(&output, "welcome step 1");
        windows.welcome = None;

        for pane in [Pane::Look, Pane::Files, Pane::Shortcuts, Pane::Integration] {
            windows.settings = Some(SettingsWindow { pane, ..Default::default() });
            frame(&ctx, &mut windows, &mut rig, Vec::new());
            let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
            checked += assert_all_named(&output, &format!("settings {pane:?}"));
            let expected: &[&str] = match pane {
                Pane::Look => &["Color Theme", "Language", "UI Scale", "Max Undo History"],
                Pane::Files => &["Enable Autosaves", "Save Interval (Minutes)", "Maximum Autosaves", "Preserve structure", "Replace LayerGroup with"],
                Pane::Shortcuts => &[
                    "Set shortcut for New",
                    "Clear shortcut for Undo",
                    "Set shortcut for Unkey All",
                    "Shift+P",
                    "Filter actions by name:",
                ],
                Pane::Integration => &["Command", "Working Dir (optional)", "Server name", "Extra headers (JSON array of name/value)"],
            };
            for text in expected {
                if *text == "UI Scale" && Platform::current() == Platform::MacOs {
                    continue;
                }
                assert!(has(&output, text), "{pane:?}: missing {text:?} in {:?}", texts(&output));
            }
        }
        windows.settings = None;

        windows.about = true;
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
        for expected in ["Soul2D (development)", version.as_str(), "BSD 2-Clause License", "Credits", "seagetch", "issues/new?template=bug-report.yml"] {
            assert!(has(&output, expected), "about: missing {expected:?}");
        }
        windows.about = false;

        loaded_palette(&mut windows);
        windows.palette.as_mut().unwrap().query = "open".to_owned();
        choose(&mut windows, "open");
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        for expected in ["Search", "Refresh", "open", "Arguments (JSON object); required: path", "Run Command"] {
            assert!(has(&output, expected), "palette: missing {expected:?} in {:?}", texts(&output));
        }
        checked += assert_all_named(&output, "palette");
        windows.palette.as_mut().unwrap().execution = PaletteExecution::Idle(Some(Outcome { ok: false, text: "no such file".to_owned() }));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "Failed") && has(&output, "no such file") && has(&output, "Result"));
        checked += assert_all_named(&output, "palette result");
        windows.set_command_browser_open(false);

        windows.set_texture_viewer(true, None, None);
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        for expected in ["Face (node 9)", "Texture slots in the model: Albedo: 0, Emissive: -, Bump: -", "Load textures"] {
            assert!(has(&output, expected), "textures: missing {expected:?} in {:?}", texts(&output));
        }
        checked += assert_all_named(&output, "texture viewer");
        windows.set_texture_viewer(false, None, None);

        let nodes_list = tree_nodes(&rig.snapshot["model"]["nodes"]);
        windows.install_flip(vec![pair_of(12, 13)], nodes_list, "message".to_owned());
        windows.flip.as_mut().unwrap().fields.picked = Some(9);
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        for expected in ["Nodes without a pair", "Filter nodes", "Part 1", "Part 2", "Use selected node as Part 1 of row 1", "Remove row 1", "Eye_L", "Eye_R"] {
            assert!(has(&output, expected), "flip: missing {expected:?} in {:?}", texts(&output));
        }
        checked += assert_all_named(&output, "flip pairs");
        windows.flip = None;

        windows.prompt = Some(PathPrompt::new(PromptKind::SaveAs, "/tmp/a.inx".to_owned()));
        windows.apply_address_dialog(AddressDialogOperation::Open(AddressDialogTarget::BugReport), None, &ctx, &str::to_owned).unwrap();
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "Path") && has(&output, "Address (not opened by the editor)") && has(&output, "Copy"));
        checked += assert_all_named(&output, "prompt and link");
        assert!(checked >= 60, "only {checked} named controls checked");
    }

    fn pair_of(a: u32, b: u32) -> FlipPair {
        FlipPair { parts: [Some(a), Some(b)] }
    }

    #[test]
    fn every_menu_entry_has_a_name_and_the_expected_label() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        rig.store.set("prev_projects", strings(&["/work/a.inx"])).unwrap();
        let mut windows = Windows::new();
        let expected: [(&str, &[&str]); 5] = [
            ("File", &["New", "Open", "Recent", "Save", "Save As...", "Import", "Export", "Merge", "Close Project", "Quit"]),
            ("Edit", &["Undo", "Redo", "Cut", "Copy", "Paste", "Settings", "Command Browser"]),
            ("View", &[
                "Open Configuration Folder", "Save Screenshot...", "Save Snapshot as Guide Image", "Panels",
                "Stats for Nerds", "Reset Layout",
            ]),
            ("Tools", &[
                "Import Inochi Session Data...", "Premultiply textures", "Bleed textures...",
                "Generate fake layer name info...", "Export textures...", "Replace textures...",
                "Attempt full repair...", "Regenerate Node IDs",
                "Texture Viewer", "Flip Pairing",
            ]),
            ("Help", &["Online Documentation", "Soul2DLive Documentation", "Report a Bug", "Request a Feature", "About", "Welcome"]),
        ];
        let mut checked = 0;
        for (menu, entries) in expected {
            // The bar is laid out first; clicking the menu button opens its list for the next frames.
            frame(&ctx, &mut windows, &mut rig, Vec::new());
            let (_, laid_out) = frame(&ctx, &mut windows, &mut rig, Vec::new());
            let at = center(&laid_out, Role::Button, menu);
            frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
            frame(&ctx, &mut windows, &mut rig, Vec::new());
            let (_, open) = frame(&ctx, &mut windows, &mut rig, Vec::new());
            for entry in entries {
                assert!(has(&open, entry), "{menu}: missing {entry:?} in {:?}", texts(&open));
            }
            checked += assert_all_named(&open, menu);
            // Close the menu by clicking an empty spot before opening the next one.
            let away = egui::pos2(900.0, 700.0);
            frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(away), press(away, true), press(away, false)]);
            frame(&ctx, &mut windows, &mut rig, Vec::new());
        }
        assert!(checked >= 20, "only {checked} menu controls checked");
    }

    #[test]
    fn model3_import_samples_the_selected_density_and_resets_the_next_prompt() {
        let ctx = context();
        let mut rig = Rig::new();
        let mut windows = Windows::new();
        windows.started = true;
        for (label, count) in [
            ("Add quarter steps", 4), ("Original keys", 1), ("Independent axes", 0), ("Add midpoints", 2),
        ] {
            windows.prompt = Some(PathPrompt::new(PromptKind::ImportModel3, "test.model3.json".to_owned()));
            assert_eq!(windows.prompt.as_ref().unwrap().model_subdivisions, 2);
            let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::RadioButton, label);
            assert!(requests.is_empty());
            let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Import");
            let mut expected = json!({"op":"import.model3","path":"test.model3.json"});
            if count == 0 { expected["combineAxes"] = json!(false); }
            if count == 1 || count == 4 { expected["gridSubdivisions"] = json!(count); }
            assert_eq!(only(requests), Request::Core(expected));
        }
    }

    #[test]
    fn the_shell_prompts_send_the_import_merge_tool_and_screenshot_requests() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.selected = Some(7);
        for (kind, button, expected) in [
            (PromptKind::ImportKra, "Import", json!({"op": "import.kra", "path": "/p/a|b.inp",
                "keepStructure": true, "layerGroupNodeType": "Node"})),
            (PromptKind::ImportInp, "Import", json!({"op": "import.inp", "path": "/p/a|b.inp"})),
            (PromptKind::ImportIki, "Import", json!({"op": "import.iki", "path": "/p/a|b.inp"})),
            (PromptKind::ImportModel3, "Import", json!({"op": "import.model3", "path": "/p/a|b.inp"})),
            (PromptKind::ImportFolder, "Import", json!({"op": "import.folder", "path": "/p/a|b.inp"})),
            (PromptKind::MergeInp, "Merge", json!({"op": "merge.inp", "path": "/p/a|b.inp"})),
            (PromptKind::MergeImages, "Merge", json!({"op": "merge.images", "paths": "/p/a|b.inp", "parent": 7})),
            (PromptKind::ImportSession, "Import", json!({"op": "tool.import_session_data", "path": "/p/a|b.inp"})),
            (PromptKind::Screenshot, "Save", json!({"op": "view.screenshot", "path": "/p/a|b.inp"})),
            (PromptKind::TextureExport, "Export", json!({"op": "texture.export", "directory": "/p/a|b.inp"})),
            (PromptKind::TextureReplace, "Replace", json!({"op": "texture.replace", "directory": "/p/a|b.inp"})),
        ] {
            let mut windows = Windows::new();
            windows.started = true;
            windows.prompt = Some(PathPrompt::new(kind, " /p/a|b.inp ".to_owned()));
            let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, button);
            assert_eq!(only(requests), Request::Core(expected), "{kind:?}");
        }
    }

    #[test]
    fn export_prompts_send_the_typed_path_with_their_kind() {
        let ctx = context();
        let mut rig = Rig::new();
        let iki = ExportKind::Iki { prefer_keys: false };
        for kind in [ExportKind::Image, ExportKind::Frames, ExportKind::Inp, iki, ExportKind::Video] {
            let mut windows = Windows::new();
            windows.started = true;
            windows.prompt = Some(PathPrompt::new(PromptKind::Export(kind), " /p/out ".to_owned()));
            let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Export");
            assert_eq!(only(requests), Request::Export(kind, "/p/out".to_owned()), "{kind:?}");
        }
        let mut windows = Windows::new();
        windows.started = true;
        windows.prompt = Some(PathPrompt::new(PromptKind::Export(iki), " take.iki ".to_owned()));
        click(&ctx, &mut windows, &mut rig, Role::CheckBox, "Prefer motion keys over Iki physics");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Export");
        assert_eq!(only(requests), Request::Export(ExportKind::Iki { prefer_keys: true }, "take.iki".to_owned()));
    }

    /// Opens `menu`, then the submenu `sub`, and clicks `entry`.
    fn click_in_submenu(ctx: &egui::Context, windows: &mut Windows, rig: &mut Rig, path: [&str; 3], last: Role) -> Vec<Request> {
        click(ctx, windows, rig, Role::Button, path[0]);
        click(ctx, windows, rig, Role::Button, path[1]);
        click(ctx, windows, rig, last, path[2]).0
    }

    #[test]
    fn import_and_export_submenus_open_the_prompts_and_the_depth_window() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        for (path, kind) in [
            (["File", "Import", "Import KRA..."], Some(PromptKind::ImportKra)),
            (["File", "Import", "Import Iki model..."], Some(PromptKind::ImportIki)),
            (["File", "Import", "Import Live2D model..."], Some(PromptKind::ImportModel3)),
            (["File", "Export", "Export Image..."], Some(PromptKind::Export(ExportKind::Image))),
            (["File", "Export", "Export Frames..."], Some(PromptKind::Export(ExportKind::Frames))),
            (["File", "Export", "Export soul2d_live puppet..."], Some(PromptKind::Export(ExportKind::Inp))),
            (["File", "Export", "Export Iki model..."], Some(PromptKind::Export(ExportKind::Iki { prefer_keys: false }))),
            (["File", "Export", "Export Video..."], Some(PromptKind::Export(ExportKind::Video))),
            (["File", "Import", "Import Depth Map..."], None),
        ] {
            let mut windows = Windows::new();
            let requests = click_in_submenu(&ctx, &mut windows, &mut rig, path, Role::Button);
            match kind {
                Some(kind) => {
                    assert!(requests.is_empty(), "{path:?}: {requests:?}");
                    assert_eq!(windows.prompt.as_ref().map(|prompt| prompt.kind), Some(kind), "{path:?}");
                }
                None => {
                    assert_eq!(only(requests), Request::OpenPsdDepth);
                    assert!(windows.prompt.is_none());
                }
            }
        }
    }

    #[test]
    fn menu_labels_look_up_the_message_ids_the_shipped_catalogs_already_have() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        MARK_TR.set(true);
        let mut windows = Windows::new();
        click(&ctx, &mut windows, &mut rig, Role::Button, "[File]");
        let (_, imports) = click(&ctx, &mut windows, &mut rig, Role::Button, "[Import]");
        let (_, exports) = click(&ctx, &mut windows, &mut rig, Role::Button, "[Export]");
        MARK_TR.set(false);
        let catalog = include_str!("../../tl/ja.po");
        for (output, id) in [(&imports, "Import KRA..."), (&exports, "Export Image..."), (&exports, "Export Video...")] {
            assert!(has(output, &format!("[{id}]")), "the menu looks up {id:?}: {:?}", texts(output));
            assert!(catalog.contains(&format!("msgid \"{id}\"")), "{id:?} is a shipped message id");
        }
    }

    #[test]
    fn export_is_disabled_without_an_inx_document() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        rig.snapshot["documentFormat"] = json!("live2d.cmo3");
        let mut windows = Windows::new();
        click(&ctx, &mut windows, &mut rig, Role::Button, "File");
        let (_, output) = click(&ctx, &mut windows, &mut rig, Role::Button, "Export");
        assert!(!has(&output, "Export Image"), "a disabled menu does not open: {:?}", texts(&output));
    }

    #[test]
    fn view_workspace_saves_by_name_and_applies_or_deletes_a_saved_one() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        let path = ["View", "Workspace", "Save Workspace..."];
        let requests = click_in_submenu(&ctx, &mut windows, &mut rig, path, Role::Button);
        assert!(requests.is_empty());
        assert_eq!(windows.prompt.as_ref().map(|prompt| prompt.kind), Some(PromptKind::Workspace));
        let mut windows = Windows::new();
        windows.started = true;
        windows.prompt = Some(PathPrompt::new(PromptKind::Workspace, " Modeling ".to_owned()));
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Save");
        assert_eq!(only(requests),
            Request::Mcp(McpTarget::Layout, call_request("editor_workspace_save", json!({"name": "Modeling"}))));

        let saved: BTreeMap<String, String> = [("Animation", "{}"), ("Modeling", "{}"), (" Padded", "{}")]
            .map(|(name, layout)| (name.to_owned(), layout.to_owned())).into();
        rig.store.set("workspaces", saved).unwrap();
        let mut windows = Windows::new();
        let requests = click_in_submenu(&ctx, &mut windows, &mut rig, ["View", "Workspace", "Modeling"], Role::Button);
        assert_eq!(only(requests),
            Request::Mcp(McpTarget::Layout, call_request("editor_workspace_apply", json!({"name": "Modeling"}))));
        let mut windows = Windows::new();
        click(&ctx, &mut windows, &mut rig, Role::Button, "View");
        let (_, output) = click(&ctx, &mut windows, &mut rig, Role::Button, "Workspace");
        assert!(has(&output, "Modeling") && !has(&output, "Padded"), "a name the tools refuse is not offered");
        click(&ctx, &mut windows, &mut rig, Role::Button, "Delete Workspace");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Animation");
        assert_eq!(only(requests),
            Request::Mcp(McpTarget::Layout, call_request("editor_workspace_delete", json!({"name": "Animation"}))));
        // A refusal shows as a notice.
        windows.deliver(McpTarget::Layout, Some(json!({"jsonrpc": "2.0", "id": 1, "result": {"isError": true,
            "content": [{"type": "text", "text": "workspace \"Animation\" was not found"}]}})));
        let notice = "Layout: workspace \"Animation\" was not found";
        assert_eq!(windows.notices.last().map(String::as_str), Some(notice));
    }

    #[test]
    fn view_panels_and_reset_layout_dispatch_tools_without_mutating_settings() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        assert!(panel_visible(&rig.store, "Outline.visible") && panel_visible(&rig.store, "Timeline.visible"));
        for (label, key, visible) in [("Outline", "Outline.visible", false),
            ("Timeline", "Timeline.visible", false), ("Timeline", "Timeline.visible", true)]
        {
            rig.store.set(key, !visible).unwrap();
            let before = (panel_visible(&rig.store, "Outline.visible"), panel_visible(&rig.store, "Timeline.visible"));
            let mut windows = Windows::new();
            let requests = click_in_submenu(&ctx, &mut windows, &mut rig, ["View", "Panels", label], Role::CheckBox);
            assert_eq!(only(requests), Request::Mcp(McpTarget::Layout,
                call_request("editor_panel_set", json!({"panel":label.to_lowercase(),"visible":visible}))));
            assert_eq!((panel_visible(&rig.store, "Outline.visible"), panel_visible(&rig.store, "Timeline.visible")), before);
        }
        rig.store.set("Outline.visible", false).unwrap();
        rig.store.set("Timeline.visible", false).unwrap();
        let mut windows = Windows::new();
        click(&ctx, &mut windows, &mut rig, Role::Button, "View");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Reset Layout");
        assert_eq!(only(requests), Request::Mcp(McpTarget::Layout, call_request("editor_layout_reset", json!({}))));
        assert!(!panel_visible(&rig.store, "Outline.visible"), "the shared handler applies the reset");
        assert!(!panel_visible(&rig.store, "Timeline.visible"));
    }

    #[test]
    fn reset_layout_leaves_never_written_panel_keys_absent() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        click(&ctx, &mut windows, &mut rig, Role::Button, "View");
        click(&ctx, &mut windows, &mut rig, Role::Button, "Reset Layout");
        assert!(!rig.store.contains("Outline.visible") && !rig.store.contains("Timeline.visible"));
    }

    #[test]
    fn stats_for_nerds_follows_the_stored_flag_and_shows_the_document_numbers() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(!has(&output, "Document revision"), "off by default");

        // The View menu uses the same preference setter as MCP.
        click(&ctx, &mut windows, &mut rig, Role::Button, "View");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::CheckBox, "Stats for Nerds");
        assert_eq!(only(requests), Request::Mcp(McpTarget::Layout,
            call_request("editor_settings_set", json!({"key":"NerdStats", "value":true}))));
        assert!(!nerd_stats(&rig.store), "the request has not been applied yet");
        set_setting(&mut rig.store, &[], "NerdStats", &json!(true)).unwrap();
        assert_eq!(rig.store.get::<bool>("NerdStats"), Ok(true));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        for expected in ["Frame time", "Frames per second", "Document revision", "Nodes", "Parts", "Animations"] {
            assert!(has(&output, expected), "missing {expected:?} in {:?}", texts(&output));
        }

        // Closing the window clears the flag, so the menu and the window agree.
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let close = center(&output, Role::Button, "Close window");
        let (requests, _) = frame(&ctx, &mut windows, &mut rig,
            vec![egui::Event::PointerMoved(close), press(close, true), press(close, false)]);
        assert_eq!(only(requests), Request::Mcp(McpTarget::Layout,
            call_request("editor_settings_set", json!({"key":"NerdStats", "value":false}))));
        set_setting(&mut rig.store, &[], "NerdStats", &json!(false)).unwrap();
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert_eq!(rig.store.get::<bool>("NerdStats"), Ok(false));
    }

    #[test]
    fn stats_rows_count_the_snapshot_and_guard_a_zero_frame_time() {
        let rig = Rig::new();
        let rows = nerd_stats_rows(&rig.snapshot, 0.02);
        let value = |label: &str| rows.iter().find(|(name, _)| *name == label).map(|(_, value)| value.as_str()).unwrap();
        assert_eq!(value("Frame time"), "20.0 ms");
        assert_eq!(value("Frames per second"), "50");
        assert_eq!(value("Document revision"), "3");
        assert_eq!(value("Nodes"), "4");
        assert_eq!(value("Parts"), "1");
        assert_eq!(value("Animations"), "0");
        assert_eq!(nerd_stats_rows(&rig.snapshot, 0.0)[1].1, "-");
    }

    #[test]
    fn the_open_dyslexic_setting_is_off_by_default_and_the_look_pane_stores_it() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        assert!(!use_open_dyslexic(&rig.store));
        let mut windows = Windows::new();
        windows.settings = Some(SettingsWindow { pane: Pane::Look, ..Default::default() });
        click(&ctx, &mut windows, &mut rig, Role::CheckBox, "Use OpenDyslexic Font");
        assert_eq!(rig.store.get::<bool>("useOpenDyslexic"), Ok(true));
        assert!(use_open_dyslexic(&rig.store));
    }

    #[test]
    fn the_stored_open_dyslexic_flag_swaps_the_fonts_on_the_next_frame() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert_eq!(windows.dyslexic, Some(false));
        rig.store.set("useOpenDyslexic", true).unwrap();
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert_eq!(windows.dyslexic, Some(true));
        // egui takes new definitions at the start of the pass after `set_fonts`.
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let loaded = ctx.fonts_mut(|fonts| fonts.definitions().font_data.contains_key("open-dyslexic"));
        assert!(loaded, "the context received the OpenDyslexic definitions");
    }

    #[test]
    fn address_dialog_snapshots_resolved_configuration_and_translated_title() {
        let ctx = context();
        let mut windows = Windows::new();
        windows.apply_address_dialog(AddressDialogOperation::Open(AddressDialogTarget::Configuration),
            Some(Path::new("/missing/config/settings.json")), &ctx, &|title| format!("Translated {title}")).unwrap();
        let snapshot = windows.address_dialog_state();
        assert_eq!(snapshot, json!({"target":"configuration", "title":"Translated Open Configuration Folder", "address":"/missing/config"}));
        assert!(windows.apply_address_dialog(AddressDialogOperation::Open(AddressDialogTarget::Configuration), None, &ctx, &str::to_owned).is_err());
        assert_eq!(windows.address_dialog_state(), snapshot);
        windows.apply_address_dialog(AddressDialogOperation::Copy, Some(Path::new("/changed/settings.json")), &ctx, &str::to_owned).unwrap();
        assert_eq!(ctx.output(|output| output.commands.clone()), vec![egui::OutputCommand::CopyText("/missing/config".into())]);
        assert_eq!(windows.address_dialog_state(), snapshot);
    }

    #[test]
    fn welcome_menu_emits_the_shared_request_and_the_operation_opens_and_closes_it() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Help");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Welcome");
        assert_eq!(only(requests), Request::Mcp(McpTarget::Layout,
            call_request("editor_welcome_set", json!({"open":true}))));
        assert!(!windows.welcome_open());
        windows.set_welcome_open(true, &rig.store);
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(windows.welcome_open() && has(&output, "Create Project"), "the quick setup is done: the start page");
        // A second open keeps the window and its page; false closes it and writes nothing.
        windows.set_welcome_open(true, &rig.store);
        assert!(windows.welcome_open());
        windows.set_welcome_open(false, &rig.store);
        windows.set_welcome_open(false, &rig.store);
        assert!(!windows.welcome_open());
        // Until the quick setup is done the editor opens the window itself; closing through the operation
        // leaves the flag as it was.
        let mut fresh = Rig::new();
        fresh.store.set("firstrun_complete", true).unwrap();
        fresh.store.set("hasDoneQuickSetup", false).unwrap();
        let mut started = Windows::new();
        let (_, output) = frame(&ctx, &mut started, &mut fresh, Vec::new());
        assert!(started.welcome_open() && has(&output, "Quick Setup"));
        started.set_welcome_open(false, &fresh.store);
        assert!(!started.welcome_open());
        assert_eq!(fresh.store.get::<bool>("hasDoneQuickSetup"), Ok(false));
        started.set_welcome_open(true, &fresh.store);
        let (_, output) = frame(&ctx, &mut started, &mut fresh, Vec::new());
        assert!(has(&output, "Quick Setup") && !has(&output, "Create Project"));
    }

    #[test]
    fn about_menu_and_close_emit_shared_requests() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Help");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "About");
        assert_eq!(only(requests), Request::Mcp(McpTarget::Layout,
            call_request("editor_about_set", json!({"open":true}))));
        assert!(!windows.about_open());
        windows.set_about_open(true);
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Close window");
        assert_eq!(only(requests), Request::Mcp(McpTarget::Layout,
            call_request("editor_about_set", json!({"open":false}))));
        assert!(windows.about_open());
        windows.set_about_open(false);
        assert!(!windows.about_open());
    }

    #[test]
    fn address_dialog_help_copy_and_close_emit_shared_requests() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        rig.store_path = Some("/missing/config/settings.json".into());
        for target in AddressDialogTarget::ALL {
            let menu = if target == AddressDialogTarget::Configuration { "View" } else { "Help" };
            click(&ctx, &mut windows, &mut rig, Role::Button, menu);
            let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, address_label(target));
            assert_eq!(only(requests), Request::Mcp(McpTarget::AddressDialog,
                call_request("editor_address_dialog", json!({"action":"open", "target":target.id()}))));
            assert_eq!(windows.address_dialog_state(), Value::Null);
        }
        windows.apply_address_dialog(AddressDialogOperation::Open(AddressDialogTarget::BugReport), None, &ctx, &str::to_owned).unwrap();
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let original = windows.address_dialog_state()["address"].as_str().unwrap().to_owned();
        click(&ctx, &mut windows, &mut rig, Role::TextInput, &original);
        let (_, output) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Text(" edited".into())]);
        assert!(has(&output, "edited"));
        let (requests, output) = click(&ctx, &mut windows, &mut rig, Role::Button, "Copy");
        assert!(!has(&output, "edited"));
        assert_eq!(only(requests), Request::Mcp(McpTarget::AddressDialog, call_request("editor_address_dialog", json!({"action":"copy"}))));
        let snapshot = windows.address_dialog_state();
        windows.apply_address_dialog(AddressDialogOperation::Copy, rig.store_path.as_deref(), &ctx, &str::to_owned).unwrap();
        assert_eq!(ctx.output_mut(|output| std::mem::take(&mut output.commands)), vec![egui::OutputCommand::CopyText(original)]);
        assert_eq!(windows.address_dialog_state(), snapshot);
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Close window");
        assert_eq!(only(requests), Request::Mcp(McpTarget::AddressDialog, call_request("editor_address_dialog", json!({"action":"close"}))));
        assert_eq!(windows.address_dialog_state(), snapshot);
    }

    #[test]
    fn texture_export_and_replace_menu_entries_open_directory_prompts() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        for (label, kind) in [
            ("Export textures...", PromptKind::TextureExport),
            ("Replace textures...", PromptKind::TextureReplace),
        ] {
            let mut windows = Windows::new();
            click(&ctx, &mut windows, &mut rig, Role::Button, "Tools");
            let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, label);
            assert!(requests.is_empty(), "{label}: {requests:?}");
            assert_eq!(windows.prompt.as_ref().map(|prompt| prompt.kind), Some(kind), "{label}");
        }
    }

    #[test]
    fn tools_menu_entries_run_the_tool_operations() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        for (menu, label, op) in [
            ("Tools", "Regenerate Node IDs", "tool.regenerate_node_ids"),
            ("Tools", "Attempt full repair...", "tool.repair"),
            ("Tools", "Bleed textures...", "tool.rebleed_textures"),
            ("View", "Save Snapshot as Guide Image", "sketch.snapshot"),
        ] {
            let mut windows = Windows::new();
            click(&ctx, &mut windows, &mut rig, Role::Button, menu);
            let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, label);
            assert_eq!(only(requests), Request::Core(json!({"op": op})), "{label}");
        }
    }

    fn only(requests: Vec<Request>) -> Request {
        assert_eq!(requests.len(), 1, "{requests:?}");
        requests.into_iter().next().unwrap()
    }

    #[test]
    fn the_first_run_writes_the_key_once_and_the_quick_setup_ends_with_next() {
        let ctx = context();
        let mut rig = Rig::new();
        let mut windows = Windows::new();
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert_eq!(rig.store.get::<bool>("firstrun_complete"), Ok(true));
        assert_eq!(rig.store.get::<bool>("hasDoneQuickSetup"), Ok(false));
        let (_, output) = click(&ctx, &mut windows, &mut rig, Role::Button, "Next");
        assert_eq!(rig.store.get::<bool>("hasDoneQuickSetup"), Ok(true));
        assert!(has(&output, "Create Project"), "the welcome page follows the quick setup");
        // A later start with both keys set shows no welcome window.
        let mut again = Windows::new();
        let (_, output) = frame(&ctx, &mut again, &mut rig, Vec::new());
        assert!(!has(&output, "Create Project") && !has(&output, "Quick Setup"));
    }

    #[test]
    fn welcome_entries_ask_for_new_open_import_and_a_recent_file() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        rig.store.set("prev_projects", strings(&["/work/rig/a.inx"])).unwrap();
        let fresh = |windows: &mut Windows| windows.welcome = Some(Welcome { step: 1 });

        let mut windows = Windows::new();
        fresh(&mut windows);
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "New...");
        assert_eq!(requests, [Request::Command("FileCommand.NewFile".to_owned())]);
        assert!(windows.welcome.is_none(), "choosing closes the window");

        let mut windows = Windows::new();
        fresh(&mut windows);
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "a.inx");
        assert_eq!(requests, [Request::Open("/work/rig/a.inx".to_owned())]);

        let mut windows = Windows::new();
        fresh(&mut windows);
        let (requests, output) = click(&ctx, &mut windows, &mut rig, Role::Button, "Open...");
        assert!(requests.is_empty());
        assert!(has(&output, "Path"), "Open asks for a path");

        let mut windows = Windows::new();
        fresh(&mut windows);
        click(&ctx, &mut windows, &mut rig, Role::Button, "Import...");
        assert_eq!(windows.prompt.as_ref().map(|prompt| prompt.kind), Some(PromptKind::ImportPsd));
    }

    #[test]
    fn the_path_prompt_sends_open_save_as_and_import_requests() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("KeepLayerFolder", "NotPreserve".to_owned()).unwrap();
        rig.store.set("LayerGroupReplacement", "DynamicComposite".to_owned()).unwrap();
        for (kind, button, expected) in [
            (PromptKind::Open, "Open", Request::Open("/p/x.inx".to_owned())),
            (PromptKind::SaveAs, "Save", Request::SaveAs("/p/x.inx".to_owned())),
            (
                PromptKind::ImportPsd,
                "Import",
                Request::Core(json!({"op": "import.psd", "path": "/p/x.inx", "keepStructure": false, "layerGroupNodeType": "DynamicComposite"})),
            ),
        ] {
            let mut windows = Windows::new();
            windows.started = true;
            windows.prompt = Some(PathPrompt::new(kind, " /p/x.inx ".to_owned()));
            let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, button);
            assert_eq!(only(requests), expected);
            assert!(windows.prompt.is_none());
        }
        // An empty path cannot be sent.
        let mut windows = Windows::new();
        windows.started = true;
        windows.prompt = Some(PathPrompt::new(PromptKind::Open, String::new()));
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, laid_out) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, node) = nodes(&laid_out).into_iter().find(|(_, n)| n.role() == Role::Button && n.label() == Some("Open")).unwrap();
        assert!(node.is_disabled());
    }

    #[test]
    fn menu_commands_become_requests_and_respect_enabled_state() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.started = true;
        // File > New
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, laid_out) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let at = center(&laid_out, Role::Button, "File");
        frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, open) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let new = center(&open, Role::Button, "New");
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(new), press(new, true), press(new, false)]);
        assert_eq!(only(requests), Request::Command("FileCommand.NewFile".to_owned()));

        // The pure enabled rules the menu uses.
        let tr = |msgid: &str| msgid.to_owned();
        let env = |rig: &mut Rig, selected: Option<u64>| {
            let mut copy = Rig {
                project:None,
                browser_keys:[None,None],
                snapshot: rig.snapshot.clone(),
                store: Settings::empty(),
                store_path: None,
                shortcuts: ShortcutRegistry::new(),
                locales: Vec::new(),
                selected,
                keys_left: 0,
                mcp: McpStatus::default(),
            };
            let outcome = {
                let e = Env {
                    all_keys: [true, false],
                    browser_node_capture:&unavailable_browser_node_capture, browser_key_values:&unavailable_browser_key_values,
                    browser_keys:&copy.browser_keys,
                    close:CloseObservation::default(),
                    ctx: &ctx,
                    snapshot: &copy.snapshot,
                    selected: copy.selected,
                    project: None,
                    store: &mut copy.store,
                    store_path: None,
                    shortcuts: &mut copy.shortcuts,
                    locales: &[],
                    lang: "en",
                    tr: &tr,
                    mcp: &copy.mcp,
                    out: Vec::new(),
                };
                [
                    "EditCommand.Undo",
                    "EditCommand.Redo",
                    "NodeCommand.CopyNode",
                    "NodeCommand.PasteNode",
                    "FileCommand.NewFile",
                    "AnimationCommand.KeyAll",
                    "AnimationCommand.UnkeyAll",
                ]
                .map(|id| e.command_enabled(id))
            };
            outcome
        };
        // Key all and unkey all follow what the editor says the timeline can do.
        assert_eq!(env(&mut rig, Some(9)), [true, false, true, true, true, true, false]);
        assert_eq!(env(&mut rig, None), [true, false, false, true, true, true, false]);
        rig.snapshot["documentFormat"] = json!("live2d.can3");
        assert_eq!(env(&mut rig, Some(9)), [true, false, false, false, true, true, false]);
    }

    #[test]
    fn command_browser_remote_replacement_retires_ime_and_preserves_native_undo() {
        use soul2d_core::editor_controller::{browser::{Operation,Request}, EditorController};
        for search in [true, false] {
            let ctx = context();
            let mut rig = Rig::new();
            rig.store.set("firstrun_complete", true).unwrap();
            rig.store.set("hasDoneQuickSetup", true).unwrap();
            let mut windows = Windows::new();
            loaded_palette(&mut windows);
            choose(&mut windows, "node_rename");
            let field = |w:&Windows| {
                let p=w.palette.as_ref().unwrap();
                if search {(p.search_view, p.query.clone())} else {(p.args_view,p.args.clone())}
            };
            for _ in 0..3 { frame(&ctx,&mut windows,&mut rig,Vec::new()); }
            let old=field(&windows).0;
            ctx.memory_mut(|m|m.request_focus(old));
            let initial = windows.browser_identity().unwrap();
            frame(&ctx,&mut windows,&mut rig,vec![egui::Event::Ime(egui::ImeEvent::Enabled),
                egui::Event::Ime(egui::ImeEvent::Preedit("入力中".into()))]);
            let (id,before) = field(&windows);
            assert_eq!(id,old);
            assert!(before.contains("入力中"));
            let identity=windows.browser_identity().unwrap();
            assert_ne!(identity,initial);
            let replacement = if search {"node_rename"} else {"  🌠\r\n\0  "};
            let operation = if search {Operation::Search(replacement.into())} else {Operation::Arguments(replacement.into())};
            let target = windows.capture_browser_target(Request {revision:0,identity,operation},
                &EditorController::new(), &[None,None]).unwrap();
            windows.browser_command(&ctx,&target,&ObjectDiscardDocument {revision:0,path:None}).unwrap();
            let (next,after) = field(&windows);
            assert_ne!(next,old);
            assert_eq!(after,replacement);
            assert!(windows.check_browser_target(&target).is_err());
            assert!(!ctx.memory(|m|m.has_focus(old) || m.has_focus(next)));
            frame(&ctx,&mut windows,&mut rig,vec![egui::Event::Ime(egui::ImeEvent::Commit("retired".into())),
                egui::Event::Ime(egui::ImeEvent::Disabled)]);
            assert_eq!(field(&windows).1,replacement);
            ctx.memory_mut(|m|m.request_focus(next));
            frame(&ctx,&mut windows,&mut rig,vec![key(egui::Key::End,true,false)]);
            frame(&ctx,&mut windows,&mut rig,vec![key(egui::Key::Z,true,false)]);
            assert_eq!(field(&windows).1,before);
            frame(&ctx,&mut windows,&mut rig,vec![key(egui::Key::Z,true,true)]);
            assert_eq!(field(&windows).1,replacement);
        }
    }

    #[test]
    fn command_browser_native_protection_text_arrows_preserve_the_draft_and_selection() {
        fn focus(ctx: &egui::Context, windows: &mut Windows, rig: &mut Rig, value: &str, arrow: Option<egui::Key>) {
            frame(ctx, windows, rig, Vec::new());
            let (_, output) = frame(ctx, windows, rig, Vec::new());
            let (_, node) = nodes(&output).into_iter().find(|(_, node)|
                matches!(node.role(), Role::TextInput | Role::MultilineTextInput) && node.value() == Some(value)).unwrap();
            let b = node.bounds().unwrap();
            let at = egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
            let mut events = vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)];
            if let Some(arrow) = arrow { events.push(key(arrow, false, false)); }
            frame(ctx, windows, rig, events);
        }
        for result in [false, true] {
            let ctx = context();
            let mut rig = Rig::new();
            rig.store.set("firstrun_complete", true).unwrap();
            rig.store.set("hasDoneQuickSetup", true).unwrap();
            let mut windows = Windows::new();
            loaded_palette(&mut windows);
            let id = if result { "history_summary" } else { "open" };
            let query = if result { "history" } else { "open" };
            choose(&mut windows, id);
            windows.palette.as_mut().unwrap().query = query.into();
            if result {
                windows.palette.as_mut().unwrap().execution = PaletteExecution::Idle(Some(Outcome { ok: true, text: "Owned result\nSecond line".into() }));
            }
            let field = if result { "Owned result\nSecond line".into() } else { windows.palette.as_ref().unwrap().args.clone() };
            focus(&ctx, &mut windows, &mut rig, &field, None);
            let (_, typed) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Text("owned-widget-entry".into())]);
            assert!(texts(&typed).iter().any(|text| text.contains("owned-widget-entry")), "{result}");
            let arguments = windows.palette.as_ref().unwrap().args.clone();
            for arrow in [egui::Key::ArrowUp, egui::Key::ArrowDown] {
                let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![key(arrow, false, false)]);
                assert!(requests.is_empty());
                assert_eq!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some(id), "{result}: {arrow:?}");
                assert_eq!(windows.palette.as_ref().unwrap().args, arguments, "{result}: {arrow:?}");
            }
            focus(&ctx, &mut windows, &mut rig, query, None);
            let field = if result { "Owned result\nSecond line" } else { &arguments };
            focus(&ctx, &mut windows, &mut rig, field, Some(egui::Key::ArrowUp));
            assert_eq!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some(id), "Same-frame focus change: {result}");
            assert_eq!(windows.palette.as_ref().unwrap().args, arguments, "Same-frame focus change: {result}");
            focus(&ctx, &mut windows, &mut rig, query, None);
            frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::ArrowUp, false, false)]);
            assert_ne!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some(id), "Search still navigates: {result}");
            if result {
                let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
                let (_, row) = nodes(&output).into_iter().find(|(_, node)| node.label() == Some("[history] history_clear")).unwrap();
                let b = row.bounds().unwrap();
                let at = egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
                frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
                assert_eq!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some("history_clear"));
                let (_, after_navigation) = frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::ArrowDown, false, false)]);
                assert_eq!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some("history_goto"), "List still navigates");
                let (expected_focus, _) = nodes(&after_navigation).into_iter().find(|(_, node)|
                    node.label() == Some("[history] history_goto")).unwrap();
                let focused = ctx.memory(|memory| memory.focused()).unwrap().value();
                let args = windows.palette.as_ref().unwrap().args.clone();
                let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Enter, false, false)]);
                assert_eq!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some("history_goto"), "Enter after one list step");
                assert_eq!(windows.palette.as_ref().unwrap().args, args);
                assert!(requests.is_empty());
                assert_eq!(focused, expected_focus.0, "Keyboard focus matches the selected row");
                focus(&ctx, &mut windows, &mut rig, &args, Some(egui::Key::ArrowDown));
                assert_eq!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some("history_goto"), "List-to-arguments focus change");
                assert_eq!(windows.palette.as_ref().unwrap().args, args);
                for (id, arrow) in [("history_clear", false), ("history_goto", true)] {
                    let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
                    let label = format!("[history] {id}");
                    let (row_id, row) = nodes(&output).into_iter().find(|(_, node)| node.label() == Some(label.as_str())).unwrap();
                    let b = row.bounds().unwrap();
                    let at = egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
                    let mut events = vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)];
                    if arrow { events.push(key(egui::Key::ArrowDown, false, false)); }
                    frame(&ctx, &mut windows, &mut rig, events);
                    assert_eq!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some(id));
                    if arrow {
                        let args = windows.palette.as_ref().unwrap().args.clone();
                        frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Enter, false, false)]);
                        assert_eq!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some(id), "Pointer row wins after arrow and Enter");
                        assert_eq!(windows.palette.as_ref().unwrap().args, args);
                        assert_eq!(ctx.memory(|memory| memory.focused()).unwrap().value(), row_id.0);
                    }
                }
            }
        }
    }

    #[test]
    fn command_browser_native_protection_hidden_selection_cannot_run() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        loaded_palette(&mut windows);
        choose(&mut windows, "history_summary");
        windows.palette.as_mut().unwrap().query = "owned-no-matches-a63f".into();
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "No commands match the filter."));
        let (_, run) = nodes(&output).into_iter().find(|(_, node)| node.role() == Role::Button && node.label() == Some("Run Command")).unwrap();
        assert!(run.is_disabled());
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command");
        assert!(requests.is_empty());
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Enter, false, false)]);
        assert!(requests.is_empty());
        assert_eq!(windows.palette.as_ref().unwrap().chosen.as_deref(), Some("history_summary"));
        assert_eq!(windows.palette.as_ref().unwrap().args, "{}");
        assert!(!windows.palette.as_ref().unwrap().running());
    }

    #[test]
    fn command_browser_native_protection_busy_enter_cannot_dispatch_again() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        loaded_palette(&mut windows);
        choose(&mut windows, "history_summary");
        windows.palette.as_mut().unwrap().query = "history_summary".into();
        windows.begin_browser_call().unwrap();
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Enter, false, false)]);
        assert!(requests.is_empty());
        assert!(windows.palette.as_ref().unwrap().running());
    }

    #[test]
    fn command_browser_native_protection_double_click_respects_busy_and_runs_when_available() {
        for busy in [false, true] {
            let ctx = context();
            let mut rig = Rig::new();
            rig.store.set("firstrun_complete", true).unwrap();
            rig.store.set("hasDoneQuickSetup", true).unwrap();
            let mut windows = Windows::new();
            loaded_palette(&mut windows);
            choose(&mut windows, "history_summary");
            windows.palette.as_mut().unwrap().query = "history_summary".into();
            if busy { windows.begin_browser_call().unwrap(); }
            let mut sent = Vec::new();
            for _ in 0..2 {
                frame(&ctx, &mut windows, &mut rig, Vec::new());
                let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
                let (_, row) = nodes(&output).into_iter().find(|(_, node)| node.label() == Some("[history] history_summary")).unwrap();
                let b = row.bounds().unwrap();
                let at = egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
                let (requests, _) = frame(&ctx, &mut windows, &mut rig,
                    vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
                sent.extend(requests);
            }
            if busy { assert!(sent.is_empty()); }
            else { palette_call(sent, call_request("history_summary", json!({}))); }
            assert!(windows.palette.as_ref().unwrap().running());
        }
    }

    fn palette_mcp(requests: Vec<Request>) -> (BrowserReplyTarget, Value) {
        match only(requests) {
            Request::Browser(request) => {
                let message = match request.operation {
                    CapturedBrowserOperation::List => list_request(),
                    CapturedBrowserOperation::Tool(message) => message,
                    other => panic!("expected a Browser MCP operation, got {other:?}"),
                };
                (request.target, message)
            }
            request => panic!("expected a Browser request, got {request:?}"),
        }
    }

    fn palette_list(requests: Vec<Request>) -> BrowserReplyTarget {
        let (target, call) = palette_mcp(requests);
        assert!(matches!(target, BrowserReplyTarget::List(_)));
        assert_eq!(call, list_request());
        target
    }

    fn palette_call(requests: Vec<Request>, expected: Value) -> BrowserReplyTarget {
        let (target, call) = palette_mcp(requests);
        assert!(matches!(target, BrowserReplyTarget::Call(_)));
        assert_eq!(call, expected);
        target
    }

    fn owned_catalogue(name: &str) -> Option<Value> {
        Some(json!({"jsonrpc":"2.0","id":1,"result":{"tools":[{
            "name":name,"description":"Owned catalogue fixture","inputSchema":{"type":"object","properties":{}}
        }]}}))
    }

    #[test]
    fn command_browser_same_state_replacements_rotate_and_cancel_refresh_to_empty_ready() {
        let ctx=context();let mut rig=Rig::new();let mut windows=Windows::new();
        rig.store.set("firstrun_complete",true).unwrap();rig.store.set("hasDoneQuickSetup",true).unwrap();
        windows.set_command_browser_open(true);
        let initial=windows.begin_browser_list().unwrap();
        windows.deliver_browser(BrowserReplyTarget::List(initial),Some(json!({"jsonrpc":"2.0","id":1,"result":{"tools":[]}})));
        assert_eq!(windows.palette.as_ref().unwrap().listing,PaletteList::Ready);
        let pending=windows.begin_browser_list().unwrap();
        let document=crate::editor_agent::ObjectDiscardDocument {revision:3,path:None};
        let before=windows.current_browser_view();windows.observe_browser_document(&document,None);
        let middle=windows.current_browser_view();windows.observe_browser_document(&document,None);
        assert_ne!(before,middle);assert_ne!(middle,windows.current_browser_view());
        windows.deliver_browser(BrowserReplyTarget::List(pending),owned_catalogue("retired"));
        assert!(windows.palette.as_ref().unwrap().tools.is_empty());
        assert_eq!(windows.palette.as_ref().unwrap().listing,PaletteList::Ready);
        assert!(frame(&ctx,&mut windows,&mut rig,Vec::new()).0.is_empty(),"an empty Ready catalogue is not Needed");
    }

    #[test]
    fn command_browser_unavailable_owner_exhausted_requests_and_saturated_revision_cannot_propose() {
        for unavailable in ["owner","requests","revision"] {
            let ctx=context();let mut rig=Rig::new();let mut windows=Windows::new();
            rig.store.set("firstrun_complete",true).unwrap();rig.store.set("hasDoneQuickSetup",true).unwrap();
            loaded_palette(&mut windows);choose(&mut windows,"history_clear");
            windows.palette.as_mut().unwrap().query="history_clear".into();
            match unavailable {
                "owner" => windows.palette.as_mut().unwrap().owner=None,
                "requests" => windows.browser_requests.exhaust_for_test(),
                _ => rig.snapshot["revision"]=json!(u64::MAX),
            }
            let (requests,_)=click(&ctx,&mut windows,&mut rig,Role::Button,"Run Command");
            assert!(requests.is_empty(),"{unavailable}: {requests:?}");
            assert!(windows.command_browser_open());assert!(!windows.palette.as_ref().unwrap().running());
            if unavailable == "requests" {assert!(matches!(windows.browser_view,BrowserLocalView::Exhausted));}
        }
    }

    #[test]
    fn command_browser_consumed_list_cannot_release_newer_same_owner_or_reopened_slot() {
        for reopened in [false,true] {
            let ctx=context();let mut rig=Rig::new();let mut windows=Windows::new();
            rig.store.set("firstrun_complete",true).unwrap();rig.store.set("hasDoneQuickSetup",true).unwrap();
            windows.set_command_browser_open(true);
            let document=crate::editor_agent::ObjectDiscardDocument {revision:3,path:None};
            let Request::Browser(old)=only(frame(&ctx,&mut windows,&mut rig,Vec::new()).0) else {panic!("expected Browser list")};
            let old=windows.activate_browser(old,&document).unwrap();
            let requests=if reopened {
                windows.set_command_browser_open(false);windows.set_command_browser_open(true);
                frame(&ctx,&mut windows,&mut rig,Vec::new()).0
            } else {click(&ctx,&mut windows,&mut rig,Role::Button,"Refresh").0};
            let Request::Browser(current)=only(requests) else {panic!("expected fresh Browser list")};
            let current=windows.activate_browser(current,&document).unwrap();
            let mut session=soul2d_core::Session::new();
            let reply=session.handle_mcp(&list_request());
            assert!(!windows.complete_browser(old.context,&document,reply.clone(),Outcome {ok:true,text:"old".into()}));
            assert!(matches!(windows.palette.as_ref().unwrap().listing,PaletteList::Pending {..}));
            assert!(windows.complete_browser(current.context,&document,reply,Outcome {ok:true,text:"current".into()}));
            assert_eq!(windows.palette.as_ref().unwrap().listing,PaletteList::Ready);
        }
    }

    #[test]
    fn command_browser_consumed_call_cannot_retire_a_newer_executing_slot() {
        for reopened in [false,true] {
            let ctx=context();let mut session=soul2d_core::Session::new();let mut rig=Rig::new();let mut windows=Windows::new();
            rig.snapshot=session.snapshot();rig.store.set("firstrun_complete",true).unwrap();rig.store.set("hasDoneQuickSetup",true).unwrap();
            loaded_palette(&mut windows);choose(&mut windows,"history_summary");windows.palette.as_mut().unwrap().query="history_summary".into();
            let before=crate::editor_agent::ObjectDiscardDocument {revision:rig.snapshot["revision"].as_u64().unwrap(),path:None};
            let Request::Browser(request)=only(click(&ctx,&mut windows,&mut rig,Role::Button,"Run Command").0) else {panic!("expected first call")};
            let old=windows.activate_browser(request,&before).unwrap();
            let CapturedBrowserOperation::Tool(message)=old.captured else {panic!("expected tool")};let old_reply=session.handle_mcp(&message);
            assert_eq!(session.handle_request(&json!({"op":"new"}))["succeeded"],true);
            rig.snapshot=session.snapshot();
            let after=crate::editor_agent::ObjectDiscardDocument {revision:rig.snapshot["revision"].as_u64().unwrap(),path:None};
            windows.observe_browser_document(&after,None);
            if reopened {windows.set_command_browser_open(false);loaded_palette(&mut windows);choose(&mut windows,"history_summary");}
            windows.palette.as_mut().unwrap().query="history_summary".into();
            let Request::Browser(request)=only(click(&ctx,&mut windows,&mut rig,Role::Button,"Run Command").0) else {panic!("expected second call")};
            let current=windows.activate_browser(request,&after).unwrap();
            let CapturedBrowserOperation::Tool(message)=current.captured else {panic!("expected tool")};let reply=session.handle_mcp(&message);
            assert!(!windows.complete_browser(old.context,&after,old_reply,Outcome {ok:true,text:"old".into()}));
            assert!(windows.palette.as_ref().unwrap().running(),"late old completion must preserve newer execution: {reopened}");
            assert!(windows.complete_browser(current.context,&after,reply,Outcome {ok:true,text:"current".into()}));
            assert!(!windows.palette.as_ref().unwrap().running());assert_eq!(windows.palette.as_ref().unwrap().outcome().unwrap().text,"current");
        }
    }

    #[cfg(unix)]
    #[test]
    fn command_browser_native_capture_compares_exact_non_utf8_paths_without_lossy_aliasing() {
        use std::os::unix::ffi::OsStringExt;
        let first=std::path::PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/browser-\xff.inp".to_vec()));
        let second=std::path::PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/browser-\xfe.inp".to_vec()));
        assert_eq!(first.to_string_lossy(),second.to_string_lossy());assert_ne!(first,second);
        let ctx=context();let mut rig=Rig::new();let mut windows=Windows::new();
        rig.project=Some(first.clone());
        rig.store.set("firstrun_complete",true).unwrap();rig.store.set("hasDoneQuickSetup",true).unwrap();
        loaded_palette(&mut windows);choose(&mut windows,"history_summary");windows.palette.as_mut().unwrap().query="history_summary".into();
        let Request::Browser(request)=only(click(&ctx,&mut windows,&mut rig,Role::Button,"Run Command").0) else {panic!("expected Browser tool")};
        let mut document=crate::editor_agent::ObjectDiscardDocument {revision:3,path:Some(first)};
        assert!(windows.browser_request_is_current(&request,&document));
        document.path=Some(second);
        assert!(!windows.browser_request_is_current(&request,&document));
    }

    #[test]
    fn command_browser_exhausted_own_transition_keeps_actual_reply_but_retires_running_slot() {
        let ctx=context();let mut session=soul2d_core::Session::new();let mut rig=Rig::new();let mut windows=Windows::new();
        rig.snapshot=session.snapshot();
        rig.store.set("firstrun_complete",true).unwrap();rig.store.set("hasDoneQuickSetup",true).unwrap();
        loaded_palette(&mut windows);choose(&mut windows,"new");windows.palette.as_mut().unwrap().query="new".into();
        let document=crate::editor_agent::ObjectDiscardDocument {revision:rig.snapshot["revision"].as_u64().unwrap(),path:None};
        let Request::Browser(request)=only(click(&ctx,&mut windows,&mut rig,Role::Button,"Run Command").0) else {panic!("expected Browser tool")};
        let consumed=windows.activate_browser(request,&document).unwrap();
        let CapturedBrowserOperation::Tool(message)=consumed.captured else {panic!("expected captured tool")};
        let reply=session.handle_mcp(&message);
        assert_eq!(reply.as_ref().unwrap()["result"]["isError"],false);
        let post=crate::editor_agent::ObjectDiscardDocument {revision:session.snapshot()["revision"].as_u64().unwrap(),path:None};
        assert_eq!(post.revision,document.revision+1);
        let mut context=consumed.context;windows.browser_requests.exhaust_for_test();
        windows.observe_browser_document(&post,Some(&mut context));
        assert_eq!(context.transitions,1);assert!(matches!(windows.browser_view,BrowserLocalView::Exhausted));
        assert!(!windows.complete_browser(context,&post,reply,Outcome {ok:true,text:"actual success".into()}));
        assert!(!windows.palette.as_ref().unwrap().running(),"exhaustion must retire the protected executing slot");
    }

    #[test]
    fn command_browser_unobserved_path_adoption_refuses_delivery_and_retires_only_its_running_slot() {
        let ctx=context();let mut controller=soul2d_core::editor_controller::EditorController::new();
        let mut rig=Rig::new();let mut windows=Windows::new();rig.snapshot=controller.snapshot().clone();
        rig.store.set("firstrun_complete",true).unwrap();rig.store.set("hasDoneQuickSetup",true).unwrap();
        let dir=std::env::temp_dir().join(format!("soul2d-browser-unobserved-save-{}-{}",std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();crate::scratch::scratch(dir.clone());let path=dir.join("adopted.inp");
        loaded_palette(&mut windows);choose(&mut windows,"FileCommand_SaveFile");
        windows.palette.as_mut().unwrap().query="SaveFile".into();
        windows.palette.as_mut().unwrap().args=json!({"file":path}).to_string();
        let before=crate::editor_agent::ObjectDiscardDocument {revision:rig.snapshot["revision"].as_u64().unwrap(),path:None};
        let Request::Browser(request)=only(click(&ctx,&mut windows,&mut rig,Role::Button,"Run Command").0) else {panic!("expected Browser Save")};
        let consumed=windows.activate_browser(request,&before).unwrap();
        let CapturedBrowserOperation::Tool(message)=consumed.captured else {panic!("expected captured Save")};
        let reply=controller.mcp_request(&message);
        assert_eq!(reply.as_ref().unwrap()["result"]["isError"],false,"{reply:?}");
        assert!(path.is_file());assert_eq!(controller.project_path(),Some(path.canonicalize().unwrap().as_path()));
        let after=crate::editor_agent::ObjectDiscardDocument {revision:controller.snapshot()["revision"].as_u64().unwrap(),
            path:controller.project_path().map(Path::to_owned)};
        assert!(!windows.complete_browser(consumed.context,&after,reply,Outcome {ok:true,text:"Saved".into()}));
        let palette=windows.palette.as_ref().unwrap();
        assert!(!palette.running(),"a missing observation must not leave its old executing slot running");
        assert!(palette.retained_outcome().is_none());assert!(windows.command_browser_open());
    }

    #[test]
    fn command_browser_node_payload_is_captured_only_when_an_operation_is_proposed() {
        use soul2d_core::editor_controller::{EditorController,NodeAction};
        let ctx=context();let mut controller=EditorController::new();
        let root=controller.snapshot()["model"]["nodes"]["uuid"].as_u64().unwrap();
        let created=controller.core_request(&json!({"op":"node.create","className":"Node","parents":[root],"name":"Source"}));
        assert_eq!(created["succeeded"],true);
        controller.select_nodes(&[created["result"]["created"][0]["uuid"].as_u64().unwrap()]).unwrap();
        assert_eq!(controller.node_action(NodeAction::Copy)["succeeded"],true);controller.select_nodes(&[root]).unwrap();
        let mut rig=Rig::new();rig.snapshot=controller.snapshot().clone();rig.selected=Some(root);
        rig.store.set("firstrun_complete",true).unwrap();rig.store.set("hasDoneQuickSetup",true).unwrap();
        let calls=std::cell::Cell::new(0);let capture=|action| {
            calls.set(calls.get()+1);controller.prepare_node_clipboard(action)
        };
        let mut windows=Windows::new();
        frame_with_node_capture(&ctx,&mut windows,&mut rig,Vec::new(),&capture);
        loaded_palette(&mut windows);windows.palette.as_mut().unwrap().query="paste".into();
        windows.palette.as_mut().unwrap().chosen=Some("NodeCommand.PasteNode".into());
        frame_with_node_capture(&ctx,&mut windows,&mut rig,Vec::new(),&capture);
        let (_,output)=frame_with_node_capture(&ctx,&mut windows,&mut rig,Vec::new(),&capture);
        assert_eq!(calls.get(),0,"idle frames and a selected row do not own a clipboard copy");
        let at=center(&output,Role::Button,"Run Command");
        let (requests,_)=frame_with_node_capture(&ctx,&mut windows,&mut rig,
            vec![egui::Event::PointerMoved(at),press(at,true),press(at,false)],&capture);
        let Request::Browser(request)=only(requests) else {panic!("expected Browser Paste")};
        let CapturedBrowserOperation::Action(CapturedBrowserAction::Node(target))=request.operation else {panic!("expected captured Paste")};
        assert_eq!(calls.get(),1);assert!(controller.node_clipboard_is_current(&target));
    }

    #[test]
    fn command_browser_owner_reopened_ignores_old_catalogue_delivery() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.set_command_browser_open(true);
        let (old, _) = palette_mcp(frame(&ctx, &mut windows, &mut rig, Vec::new()).0);
        windows.set_command_browser_open(false);
        windows.deliver_browser(old, owned_catalogue("owned_closed"));
        assert!(!windows.command_browser_open());
        windows.set_command_browser_open(true);
        let (current, _) = palette_mcp(frame(&ctx, &mut windows, &mut rig, Vec::new()).0);
        windows.deliver_browser(old, owned_catalogue("owned_old"));
        assert!(windows.palette.as_ref().unwrap().tools.is_empty());
        windows.deliver_browser(current, owned_catalogue("owned_current"));
        assert_eq!(windows.palette.as_ref().unwrap().tools[0].id, "owned_current");
    }

    #[test]
    fn command_browser_owner_superseded_refresh_keeps_the_catalogue_and_error() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        loaded_palette(&mut windows);
        let before = windows.palette.as_ref().unwrap().tools.clone();
        let (old, _) = palette_mcp(click(&ctx, &mut windows, &mut rig, Role::Button, "Refresh").0);
        let (current, _) = palette_mcp(click(&ctx, &mut windows, &mut rig, Role::Button, "Refresh").0);
        windows.deliver_browser(old, owned_catalogue("owned_stale_refresh"));
        assert!(windows.palette.as_ref().unwrap().tools == before, "stale Refresh changed the catalogue");
        windows.deliver_browser(current, Some(json!({"jsonrpc":"2.0","id":1,
            "error":{"code":-32000,"message":"owned refresh failure"}})));
        assert!(windows.palette.as_ref().unwrap().tools == before, "failed Refresh changed the catalogue");
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(texts(&output).iter().any(|text| text.contains("owned refresh failure")));
        let (requests, pending) = click(&ctx, &mut windows, &mut rig, Role::Button, "Refresh");
        let current = palette_list(requests);
        assert!(texts(&pending).iter().any(|text| text.contains("owned refresh failure")));
        assert!(windows.palette.as_ref().unwrap().tools == before);
        windows.deliver_browser(current, owned_catalogue("owned_recovered"));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(!texts(&output).iter().any(|text| text.contains("owned refresh failure")));
        assert_eq!(windows.palette.as_ref().unwrap().tools[0].id, "owned_recovered");
    }

    #[test]
    fn command_browser_owner_duplicate_completion_does_not_release_a_new_call() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        loaded_palette(&mut windows);
        choose(&mut windows, "history_summary");
        windows.palette.as_mut().unwrap().query = "history_summary".into();
        let (old, _) = palette_mcp(click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command").0);
        windows.deliver_browser(old, Some(json!({"jsonrpc":"2.0","id":2,
            "result":{"isError":false,"content":[{"type":"text","text":"owned first result"}]}})));
        let (_, laid_out) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let at = center(&laid_out, Role::Button, "Run Command");
        let (requests, activated) = frame(&ctx, &mut windows, &mut rig,
            vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
        assert!(!texts(&activated).iter().any(|text| text.contains("owned first result")),
            "Run clears the previous result in its activation frame");
        let (current, _) = palette_mcp(requests);
        windows.deliver_browser(old, Some(json!({"jsonrpc":"2.0","id":2,
            "result":{"isError":false,"content":[{"type":"text","text":"owned duplicate result"}]}})));
        assert!(click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command").0.is_empty());
        windows.deliver_browser(current, Some(json!({"jsonrpc":"2.0","id":2,
            "result":{"isError":true,"content":[{"type":"text","text":"owned current failure"}]}})));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(texts(&output).iter().any(|text| text.contains("owned current failure")));
        assert!(has(&output, "Failed"));
    }

    #[test]
    fn command_browser_owner_reopened_ignores_old_tool_completion() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        loaded_palette(&mut windows);
        choose(&mut windows, "history_summary");
        windows.palette.as_mut().unwrap().query = "history_summary".into();
        let (old, _) = palette_mcp(click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command").0);
        windows.set_command_browser_open(false);
        windows.deliver_browser(old, Some(json!({"jsonrpc":"2.0","id":2,"result":{"isError":false}})));
        assert!(!windows.command_browser_open());
        loaded_palette(&mut windows);
        choose(&mut windows, "history_summary");
        windows.palette.as_mut().unwrap().query = "history_summary".into();
        let (current, _) = palette_mcp(click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command").0);
        windows.deliver_browser(old, Some(json!({"jsonrpc":"2.0","id":2,
            "result":{"isError":false,"content":[{"type":"text","text":"wrong owner result"}]}})));
        assert!(click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command").0.is_empty());
        windows.deliver_browser(current, Some(json!({"jsonrpc":"2.0","id":2,
            "result":{"isError":false,"content":[{"type":"text","text":"current owner result"}]}})));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(texts(&output).iter().any(|text| text.contains("current owner result")));
    }

    #[test]
    fn command_browser_owner_tickets_do_not_cross_window_instances() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut old_windows = Windows::new();
        loaded_palette(&mut old_windows);
        choose(&mut old_windows, "history_summary");
        old_windows.palette.as_mut().unwrap().query = "history_summary".into();
        let (old, _) = palette_mcp(click(&ctx, &mut old_windows, &mut rig, Role::Button, "Run Command").0);
        let mut current_windows = Windows::new();
        loaded_palette(&mut current_windows);
        choose(&mut current_windows, "history_summary");
        current_windows.palette.as_mut().unwrap().query = "history_summary".into();
        let (current, _) = palette_mcp(click(&ctx, &mut current_windows, &mut rig, Role::Button, "Run Command").0);
        assert_ne!(old, current);
        assert!(!current_windows.accepts_browser_target(old));
        assert!(current_windows.accepts_browser_target(current));
        current_windows.deliver_browser(old, Some(json!({"jsonrpc":"2.0","id":2,"result":{"isError":false}})));
        assert!(current_windows.palette.as_ref().unwrap().running());
        current_windows.deliver_browser(current, Some(json!({"jsonrpc":"2.0","id":2,
            "result":{"isError":false,"content":[{"type":"text","text":"current instance result"}]}})));
        assert!(!current_windows.palette.as_ref().unwrap().running());
        assert_eq!(current_windows.palette.as_ref().unwrap().outcome().unwrap().text, "current instance result");
    }

    #[test]
    fn command_browser_owner_checked_request_allocation_fails_closed_and_native_needs_no_instance_token() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        loaded_palette(&mut windows);
        choose(&mut windows, "history_summary");
        windows.palette.as_mut().unwrap().query = "history_summary".into();
        windows.browser_requests.fail_instance_for_test();
        let (current, _) = palette_mcp(click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command").0);
        windows.deliver_browser(current, Some(json!({"jsonrpc":"2.0","id":2,"result":{"isError":false}})));
        windows.browser_requests.exhaust_for_test();
        let (requests, output) = click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command");
        assert!(requests.is_empty());
        assert!(!windows.palette.as_ref().unwrap().running());
        assert!(texts(&output).iter().any(|text| text.contains("request identity is unavailable")));
        let before = windows.palette.as_ref().unwrap().tools.clone();
        let (requests, output) = click(&ctx, &mut windows, &mut rig, Role::Button, "Refresh");
        assert!(requests.is_empty());
        assert!(texts(&output).iter().any(|text| text.contains("request identity is unavailable")));
        assert!(windows.palette.as_ref().unwrap().tools == before);
        assert!(windows.command_browser_open());
    }

    #[test]
    fn the_palette_shortcut_opens_the_command_list_and_a_tool_runs_after_validation() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::P, true, true)]);
        assert_eq!(requests, [Request::Mcp(McpTarget::Layout,
            call_request("editor_command_browser_set", json!({"open":true})))]);
        assert!(!windows.command_browser_open());
        windows.set_command_browser_open(true);
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let list_target = palette_list(requests);
        assert!(windows.palette.is_some());
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(requests.is_empty(), "the tool list is asked for once");

        let mut session = soul2d_core::Session::new();
        windows.deliver_browser(list_target, session.handle_mcp(&list_request()));
        {
            let palette = windows.palette.as_mut().unwrap();
            assert!(palette.tools.len() > 50, "{} tools", palette.tools.len());
            assert_eq!(palette.listing, PaletteList::Ready);
            palette.query = "open".to_owned();
        }
        // Selecting `open` fills a template; running it with the empty path is refused locally.
        choose(&mut windows, "open");
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (requests, output) = click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command");
        assert!(requests.is_empty(), "invalid arguments never reach the endpoint: {requests:?}");
        assert!(has(&output, "Missing") || has(&output, "required"), "{:?}", texts(&output));
        windows.palette.as_mut().unwrap().args = r#"{"path": "/tmp/none.inx"}"#.to_owned();
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command");
        let call = call_request("open", json!({"path": "/tmp/none.inx"}));
        let call_target = palette_call(requests, call.clone());
        // The failing answer of the real session is shown as a failure with its message.
        windows.deliver_browser(call_target, session.handle_mcp(&call));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "Failed"), "{:?}", texts(&output));
        assert!(!windows.palette.as_ref().unwrap().running());
    }

    #[test]
    fn palette_enter_only_runs_tools_without_declared_arguments() {
        for (id, runs) in [("parameter_group_create", false), ("history_summary", true), ("open", false)] {
            let ctx = context();
            let mut rig = Rig::new();
            rig.store.set("firstrun_complete", true).unwrap();
            rig.store.set("hasDoneQuickSetup", true).unwrap();
            let mut windows = Windows::new();
            loaded_palette(&mut windows);
            windows.palette.as_mut().unwrap().query = id.to_owned();
            choose(&mut windows, id);
            frame(&ctx, &mut windows, &mut rig, Vec::new());
            let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Enter, false, false)]);
            if runs {
                palette_call(requests, call_request(id, json!({})));
            } else {
                assert!(requests.is_empty(), "{id} ran before its arguments were confirmed: {requests:?}");
            }
            if id == "parameter_group_create" {
                assert_eq!(windows.palette.as_ref().unwrap().args, "{}");
                let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command");
                palette_call(requests, call_request(id, json!({})));
            }
        }
    }

    #[test]
    fn running_an_editor_action_from_the_palette_sends_its_request_and_closes_it() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.set_command_browser_open(true);
        windows.palette.as_mut().unwrap().listing = PaletteList::Ready;
        windows.palette.as_mut().unwrap().query = "redo".to_owned();
        windows.palette.as_mut().unwrap().chosen = Some("EditCommand.Undo".to_owned());
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        // Redo is disabled while nothing was undone; Undo (the earlier choice) is hidden by the filter.
        let (_, laid_out) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, run) = nodes(&laid_out).into_iter().find(|(_, n)| n.role() == Role::Button && n.label() == Some("Run Command")).unwrap();
        assert!(run.is_disabled());
        windows.palette.as_mut().unwrap().query = "undo".to_owned();
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Run Command");
        assert!(matches!(only(requests),Request::Browser(request)
            if matches!(request.operation,CapturedBrowserOperation::Action(CapturedBrowserAction::Undo(_)))));
        assert!(windows.command_browser_open(), "the shared operation applies after drawing");
        windows.set_command_browser_open(false);
        assert!(windows.palette.is_none(), "D closes the palette after a command ran");
    }

    #[test]
    fn command_browser_duplicate_and_self_open_preserve_its_payload() {
        let contents = |palette: &Palette| (palette.owner, palette.tools.clone(), palette.query.clone(), palette.chosen.clone(),
            palette.args.clone(), palette.args_error.clone(), palette.listing.clone(), palette.retained_outcome().cloned(), palette.focus);
        for (id, busy) in [("EditCommand.ShowCommandBrowserWindow", false), ("EditCommand.ShowCommandBrowserWindow", true),
            (PALETTE_ID, false), (PALETTE_ID, true)] {
            let ctx = context();
            let mut rig = Rig::new();
            rig.store.set("firstrun_complete", true).unwrap();
            rig.store.set("hasDoneQuickSetup", true).unwrap();
            let mut windows = Windows::new();
            loaded_palette(&mut windows);
            let palette = windows.palette.as_mut().unwrap();
            palette.query = "command".into();
            palette.chosen = Some(id.into());
            palette.args = "retained argument draft".into();
            palette.args_error = Some("retained validation message".into());
            palette.listing = PaletteList::Failed("retained listing message".into());
            palette.execution = PaletteExecution::Idle(Some(Outcome { ok: true, text: "retained result".into() }));
            palette.focus = false;
            let pending = busy.then(|| windows.begin_browser_call().unwrap());
            let before = contents(windows.palette.as_ref().unwrap());
            windows.set_command_browser_open(true);
            windows.set_command_browser_open(true);
            assert_eq!(contents(windows.palette.as_ref().unwrap()), before);
            assert_eq!(windows.palette.as_ref().unwrap().running(),busy);

            if let Some(request) = pending {
                windows.deliver_browser(BrowserReplyTarget::Call(request), Some(json!({"jsonrpc":"2.0","id":2,
                    "result":{"isError":false,"content":[{"type":"text","text":"retained result"}]}})));
            }
            frame(&ctx, &mut windows, &mut rig, Vec::new());
            let (_, laid_out) = frame(&ctx, &mut windows, &mut rig, Vec::new());
            let at = center(&laid_out, Role::Button, "Run Command");
            let before = contents(windows.palette.as_ref().unwrap());
            let (requests, _) = frame(&ctx, &mut windows, &mut rig,
                vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
            let Request::Browser(request) = only(requests) else {panic!("expected a typed Browser action")};
            assert_eq!(request.operation,CapturedBrowserOperation::Action(CapturedBrowserAction::OpenBrowser));
            assert_eq!(contents(windows.palette.as_ref().unwrap()), before, "{id}");
            windows.set_command_browser_open(true);
            assert_eq!(contents(windows.palette.as_ref().unwrap()), before, "{id}");
            assert!(windows.palette.as_ref().unwrap().running());
            let document = crate::editor_agent::ObjectDiscardDocument {revision:rig.snapshot["revision"].as_u64().unwrap(),path:None};
            let consumed = windows.activate_browser(request,&document).unwrap();
            assert_eq!(consumed.captured,CapturedBrowserOperation::Action(CapturedBrowserAction::OpenBrowser));
            windows.browser_action_window(BrowserAction::Browser,None);
            assert!(windows.complete_browser(consumed.context,&document,None,Outcome {ok:true,text:"Command completed".into()}));
            assert_eq!(contents(windows.palette.as_ref().unwrap()),before,"actual retained completion: {id}");
            assert!(!windows.palette.as_ref().unwrap().running());
        }
    }

    #[test]
    fn command_browser_menu_and_native_dismissal_share_the_operation() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Edit");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Command Browser");
        assert_eq!(only(requests), Request::Mcp(McpTarget::Layout,
            call_request("editor_command_browser_set", json!({"open":true}))));
        assert!(!windows.command_browser_open());
        windows.set_command_browser_open(true);
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Escape, false, false)]);
        assert!(matches!(only(requests),Request::Browser(request) if request.operation == CapturedBrowserOperation::Close));
        windows.set_command_browser_open(false);
        windows.set_command_browser_open(false);
        assert!(!windows.command_browser_open(), "native dismissal stays closed");
        windows.set_command_browser_open(true);
        let palette = windows.palette.as_ref().unwrap();
        assert!(palette.query.is_empty() && palette.chosen.is_none() && palette.args.is_empty() && palette.outcome().is_none());
    }

    #[test]
    fn command_browser_native_close_suppresses_same_frame_commands_tools_and_refresh() {
        for action in ["command", "tool", "refresh"] {
            let ctx = context();
            let mut rig = Rig::new();
            rig.store.set("firstrun_complete", true).unwrap();
            rig.store.set("hasDoneQuickSetup", true).unwrap();
            let mut windows = Windows::new();
            loaded_palette(&mut windows);
            if action == "tool" {
                choose(&mut windows, "editor_command_browser_set");
                windows.palette.as_mut().unwrap().args = r#"{"open":true}"#.into();
            } else {
                windows.palette.as_mut().unwrap().chosen = Some("FileCommand.NewFile".into());
            }
            frame(&ctx, &mut windows, &mut rig, Vec::new());
            let (_, laid_out) = frame(&ctx, &mut windows, &mut rig, Vec::new());
            let at = center(&laid_out, Role::Button, if action == "refresh" { "Refresh" } else { "Run Command" });
            let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(at),
                press(at, true), press(at, false), key(egui::Key::Escape, false, false)]);
            assert!(matches!(only(requests),Request::Browser(request)
                if request.operation == CapturedBrowserOperation::Close), "{action}");
            windows.set_command_browser_open(false);
            assert!(!windows.command_browser_open());
        }
    }

    #[test]
    fn enter_on_a_tool_that_creates_a_node_waits_for_its_arguments() {
        let ctx = context();
        let mut rig = Rig::new();
        let mut windows = Windows::new();
        loaded_palette(&mut windows);
        let tr = |msgid: &str| msgid.to_owned();
        let env = flip_env(&ctx, &mut rig, &tr);
        let entries = windows.palette.as_ref().unwrap().tools.clone();
        choose(&mut windows, "Node_Add_GridDeformer");
        let palette = windows.palette.as_mut().unwrap();
        palette.args = "{}".to_owned();
        assert!(palette.activate(&entries, &env, PaletteActivation::Enter).is_none(), "Enter must not create a node");
        // A tool that needs no argument still runs at once.
        choose(&mut windows, "nodes_list");
        let palette = windows.palette.as_mut().unwrap();
        assert!(matches!(palette.activate(&entries, &env, PaletteActivation::Enter), Some(PaletteAction::Call { name, .. }) if name == "nodes_list"));
    }

    #[test]
    fn settings_controls_write_the_d_keys_and_ask_the_editor_to_follow() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.settings = Some(SettingsWindow { pane: Pane::Files, ..Default::default() });
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::CheckBox, "Enable Autosaves");
        assert_eq!(only(requests), Request::AutosaveChanged);
        assert_eq!(rig.store.get::<bool>("AutosaveEnabled"), Ok(false));
        assert_eq!(rig.store.get::<i64>("AutosaveInterval"), Ok(5));
        assert_eq!(rig.store.get::<i64>("AutosaveFileLimit"), Ok(3));

        // The import behaviour combos store D's option keys.
        windows.settings = Some(SettingsWindow { pane: Pane::Files, ..Default::default() });
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, laid_out) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let at = center(&laid_out, Role::ComboBox, "Always ask");
        frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
        let (_, open) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let pick = center(&open, Role::Button, "Preserve");
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(pick), press(pick, true), press(pick, false)]);
        assert_eq!(only(requests), Request::ImportDefaultsChanged);
        assert_eq!(rig.store.get::<String>("KeepLayerFolder"), Ok("Preserve".to_owned()));

        // Language goes to the editor, which owns the catalogue.
        windows.settings = Some(SettingsWindow::default());
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, laid_out) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let at = center(&laid_out, Role::ComboBox, "English");
        frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
        let (_, open) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let pick = center(&open, Role::Button, "日本語");
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::PointerMoved(pick), press(pick, true), press(pick, false)]);
        assert_eq!(only(requests), Request::SetLanguage("ja".to_owned()));
    }

    #[test]
    fn the_integration_pane_starts_the_editors_mcp_server_from_named_fields_and_shows_a_generated_token() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.settings = Some(SettingsWindow { pane: Pane::Integration, ..Default::default() });
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        for name in ["Enable MCP server", "Require a bearer token (MCP.authEnabled)"] {
            assert!(has(&output, name), "{name}");
        }
        assert!(has(&output, "Off: no port is opened."), "{:?}", texts(&output));
        assert!(!has(&output, "Bearer token"), "no token is shown while the server is off");
        assert!(assert_all_named(&output, "integration pane") >= 5);
        // Nothing is stored or applied until Apply; the button is disabled without a change.
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::CheckBox, "Enable MCP server");
        assert!(requests.is_empty());
        assert_eq!(rig.store.get::<bool>("MCP.Enabled"), Ok(false));
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Apply MCP settings");
        assert_eq!(only(requests), Request::McpApply);
        assert_eq!(rig.store.get::<bool>("MCP.Enabled"), Ok(true));
        assert_eq!(rig.store.get::<i64>("MCP.Port"), Ok(8088));
        assert_eq!(rig.store.get::<String>("MCP.Host"), Ok("127.0.0.1".to_owned()));
        assert_eq!(rig.store.get::<bool>("MCP.authEnabled"), Ok(false));

        // The running server's URL, error and generated token come from the host.
        rig.mcp = McpStatus { url: Some("http://127.0.0.1:8088/mcp".into()), token: Some("ab".repeat(32)), error: None };
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "Serving on http://127.0.0.1:8088/mcp"), "{:?}", texts(&output));
        assert!(has(&output, &"ab".repeat(32)), "the generated token is shown as copyable text");
        assert!(has(&output, "D's OAuth flow, approval popup and SSE stream are replaced by this static bearer token."));
        assert_all_named(&output, "integration pane with a token");
        rig.mcp = McpStatus { url: None, token: None, error: Some("refusing to serve 0.0.0.0".into()) };
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "refusing to serve 0.0.0.0"));
        assert!(!has(&output, "Serving on"));
    }

    #[test]
    fn the_files_pane_offers_the_save_on_close_choice() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.settings = Some(SettingsWindow { pane: Pane::Files, ..Default::default() });
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "Save project on close"), "{:?}", texts(&output));
        assert!(has(&output, "Unsaved changes"));
        assert_all_named(&output, "files pane");
    }

    #[test]
    fn file_recent_lists_the_autosaves_and_opening_one_asks_for_its_backup_under_the_project() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        rig.store.set("prev_projects", strings(&["/work/a.inx"])).unwrap();
        autosave::add_prev_autosave(&mut rig.store, "/config/autosaves/a/a_100.inx", "/work/a.inx").unwrap();
        let mut windows = Windows::new();
        click(&ctx, &mut windows, &mut rig, Role::Button, "File");
        click(&ctx, &mut windows, &mut rig, Role::Button, "Recent");
        let (_, menu) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&menu, "Autosaves"), "{:?}", texts(&menu));
        assert!(has(&menu, "a.inx"), "the recent project stays listed");
        click(&ctx, &mut windows, &mut rig, Role::Button, "Autosaves");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "a_100.inx");
        assert_eq!(
            only(requests),
            Request::OpenAutosave(autosave::AutosaveRecord {
                autosave: "/config/autosaves/a/a_100.inx".into(),
                mainsave: "/work/a.inx".into(),
            })
        );
    }

    #[test]
    fn rebinding_a_shortcut_takes_it_from_its_old_command_and_persists_it_in_the_store() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.settings = Some(SettingsWindow { pane: Pane::Shortcuts, ..Default::default() });
        click(&ctx, &mut windows, &mut rig, Role::Button, "Set shortcut for New");
        assert!(windows.settings.as_ref().unwrap().capture.is_some());
        // Ctrl+O belongs to Open: the key press is swallowed by the capture and moves the binding.
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::O, true, false)]);
        assert!(requests.is_empty(), "the captured press must not run Open: {requests:?}");
        assert_eq!(rig.keys_left, 0, "the key event is removed before editor_ui's own shortcut handler runs");
        let chord = |text: &str| Chord::from_spec(text).unwrap();
        assert_eq!(rig.shortcuts.binding_for("FileCommand.NewFile").unwrap().chord, chord("Ctrl-O"));
        assert!(rig.shortcuts.binding_for("FileCommand.ShowOpenFileDialog").is_none());
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let shown = chord_text(&chord("Ctrl-O"), Platform::current(), false);
        let message = format!("{shown} was used by Open; that shortcut is now unassigned");
        assert!(has(&output, &message), "{:?}", texts(&output));
        let stored = rig.store.get::<std::collections::BTreeMap<String, String>>("Shortcuts").unwrap();
        let stored_text = chord("Ctrl-O").format(Platform::current());
        assert_eq!(stored.get("FileCommand.NewFile"), Some(&stored_text));
        assert_eq!(stored.get("FileCommand.ShowOpenFileDialog"), None);

        // Without a capture the same key stays in the input for editor_ui.
        frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::O, true, false)]);
        assert_eq!(rig.keys_left, 1);

        // Clear removes a binding; Escape cancels a capture without binding anything.
        let (_, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Clear shortcut for Undo");
        assert!(rig.shortcuts.binding_for("EditCommand.Undo").is_none());
        click(&ctx, &mut windows, &mut rig, Role::Button, "Set shortcut for Redo");
        let before = rig.shortcuts.clone();
        frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Escape, false, false)]);
        assert!(windows.settings.as_ref().unwrap().capture.is_none());
        assert_eq!(rig.shortcuts, before);
    }

    /// The answer of a `texture_get` call as the MCP endpoint wraps it.
    fn texture_response(slot: u64, width: u32, height: u32) -> Value {
        use base64::Engine;
        let mut data = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(width, height, image::Rgba([1, 2, 3, 255])))
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        let answer = json!({"slot": slot, "width": width, "height": height, "format": "png",
            "base64": base64::engine::general_purpose::STANDARD.encode(data.into_inner())});
        json!({"result": {"isError": false, "content": [{"type": "text", "text": "{}"}], "structuredContent": answer}})
    }

    #[test]
    fn texture_viewer_load_pending_survives_refusal_and_reopen() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        rig.snapshot["model"]["nodes"]["children"][0]["textures"] = json!([4, 7, 5]);
        let mut windows = Windows::new();
        assert!(windows.begin_texture_viewer_load(&ctx, &rig.snapshot, rig.selected).is_err());
        assert!(windows.ctx.is_none() && windows.texture_request.is_none());
        windows.set_texture_viewer(true, Some(2), Some(2.75));
        let requests = windows.begin_texture_viewer_load(&ctx, &rig.snapshot, rig.selected).unwrap();
        assert_eq!(requests, [(0, 4), (1, 7), (2, 5)].map(|(position, slot)|
            (McpTarget::Texture(position), call_request("texture_get", json!({"slot":slot})))).to_vec());
        windows.deliver(McpTarget::Texture(2), Some(texture_response(5, 1, 1)));
        let waiting = windows.texture_request.as_ref().unwrap().waiting;
        let pixels = windows.texture_request.as_ref().unwrap().slots[2].as_ref().unwrap().rgba.clone();
        let before = windows.texture_viewer_load_state();
        assert!(windows.begin_texture_viewer_load(&ctx, &rig.snapshot, rig.selected).is_err());
        assert_eq!(windows.texture_viewer_load_state(), before);
        assert_eq!(windows.texture_request.as_ref().unwrap().waiting, waiting);
        assert_eq!(windows.texture_viewer_state(), json!({"slot":2,"zoom":2.75}));
        windows.set_texture_viewer(false, None, None);
        assert_eq!(windows.texture_viewer_load_state(), Value::Null);
        windows.set_texture_viewer(true, None, None);
        assert_eq!(windows.texture_viewer_load_state()["loading"], false);
        assert_eq!(windows.texture_viewer_load_state()["pending"], json!({"node":9,"revision":3}));
        let mut empty = rig.snapshot.clone();
        empty["model"]["nodes"]["children"][0]["textures"] = json!([]);
        assert!(windows.begin_texture_viewer_load(&ctx, &empty, rig.selected).is_err());
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Load textures");
        assert!(requests.is_empty());
        assert_eq!(windows.texture_request.as_ref().unwrap().waiting, waiting);
        assert_eq!(windows.texture_request.as_ref().unwrap().slots[2].as_ref().unwrap().rgba, pixels);
        windows.deliver(McpTarget::Texture(0), Some(texture_response(4, 3, 2)));
        assert!(windows.texture_request.is_some());
        windows.deliver(McpTarget::Texture(1), Some(texture_response(7, 2, 2)));
        let state = windows.texture_viewer_load_state();
        assert_eq!(state["pending"], Value::Null);
        assert_eq!((state["loaded"]["node"].clone(), state["loaded"]["revision"].clone()), (json!(9), json!(3)));
        assert_eq!(state["loaded"]["slots"], json!([
            {"slot":4,"width":3,"height":2,"displayable":true},
            {"slot":7,"width":2,"height":2,"displayable":true},
            {"slot":5,"width":1,"height":1,"displayable":true}]));
        assert_eq!(windows.texture_viewer_state(), json!({"slot":0,"zoom":1.0}));
        assert!(windows.begin_texture_viewer_load(&ctx, &empty, rig.selected).unwrap().is_empty());
    }

    #[test]
    fn texture_viewer_load_failure_retry_and_empty_share_delivery() {
        let ctx = context();
        let _ = ctx.run(egui::RawInput { max_texture_side:Some(1024), ..Default::default() }, |_| {});
        let mut rig = Rig::new();
        let mut windows = Windows::new();
        windows.set_texture_viewer(true, Some(2), Some(2.75));
        windows.begin_texture_viewer_load(&ctx, &rig.snapshot, rig.selected).unwrap();
        windows.deliver(McpTarget::Texture(0), Some(texture_response(0, 1025, 1)));
        let state = windows.texture_viewer_load_state();
        assert_eq!(state["hasError"], true);
        assert_eq!(state["loaded"]["slots"][0], json!({"slot":0,"width":1025,"height":1,"displayable":false}));
        assert!(windows.texture_viewer_load_error().unwrap().contains("larger than the 1024 px"));
        windows.begin_texture_viewer_load(&ctx, &rig.snapshot, rig.selected).unwrap();
        assert_eq!(windows.texture_viewer_load_state()["hasError"], true);
        windows.deliver(McpTarget::Texture(0), Some(texture_response(0, 2, 1)));
        assert_eq!(windows.texture_viewer_load_state()["hasError"], false);
        let loaded = windows.texture.as_ref().unwrap().loaded.as_ref().unwrap();
        let pixels = loaded.slots[0].as_ref().unwrap().rgba.clone();
        let handle = loaded.handles[0].as_ref().unwrap().id();
        windows.begin_texture_viewer_load(&ctx, &rig.snapshot, rig.selected).unwrap();
        let before = windows.texture_viewer_load_state();
        assert!(windows.begin_texture_viewer_load(&ctx, &rig.snapshot, rig.selected).is_err());
        assert_eq!(windows.texture_viewer_load_state(), before);
        let loaded = windows.texture.as_ref().unwrap().loaded.as_ref().unwrap();
        assert_eq!(loaded.slots[0].as_ref().unwrap().rgba, pixels);
        assert_eq!(loaded.handles[0].as_ref().unwrap().id(), handle);
        let mut garbled = texture_response(0, 2, 1);
        garbled["result"]["structuredContent"]["base64"] = json!("not-base64");
        windows.deliver(McpTarget::Texture(0), Some(garbled));
        let state = windows.texture_viewer_load_state();
        assert_eq!(state["pending"], Value::Null);
        assert_eq!(state["loaded"], Value::Null);
        assert_eq!(state["hasError"], true);
        windows.begin_texture_viewer_load(&ctx, &rig.snapshot, rig.selected).unwrap();
        windows.forget_document();
        windows.deliver(McpTarget::Texture(0), Some(texture_response(0, 2, 1)));
        assert_eq!(windows.texture_viewer_load_state(),
            json!({"loading":false,"pending":null,"loaded":null,"hasError":false}));
        rig.snapshot["model"]["nodes"]["children"][0]["textures"] = json!([]);
        assert!(windows.begin_texture_viewer_load(&ctx, &rig.snapshot, rig.selected).unwrap().is_empty());
        assert_eq!(windows.texture_viewer_load_state(), json!({"loading":false,"pending":null,"hasError":false,
            "loaded":{"node":9,"revision":3,"slots":[null,null,null]}}));
        assert_eq!(windows.texture_viewer_state(), json!({"slot":2,"zoom":2.75}));
    }

    #[test]
    fn texture_viewer_menu_close_and_repeated_open_preserve_payload() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        assert!(!windows.texture_viewer_open());
        click(&ctx, &mut windows, &mut rig, Role::Button, "Tools");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Texture Viewer");
        assert_eq!(only(requests), Request::Mcp(McpTarget::Layout,
            call_request("editor_texture_viewer_set", json!({"open":true}))));
        assert!(!windows.texture_viewer_open());
        windows.set_texture_viewer(true, None, None);
        click(&ctx, &mut windows, &mut rig, Role::Button, "Load textures");
        windows.deliver(McpTarget::Texture(0), Some(texture_response(0, 2, 1)));
        let viewer = windows.texture.as_mut().unwrap();
        viewer.controls.apply(Some(2), Some(2.75));
        let loaded = viewer.loaded.as_ref().unwrap();
        let handle = loaded.handles[0].as_ref().unwrap().id();
        let pixels = loaded.slots[0].as_ref().unwrap().rgba.clone();
        let stamp = (loaded.node, loaded.revision);
        for (slot, zoom) in [(1, 3.5), (2, 2.75)] {
            windows.set_texture_viewer(true, Some(slot), Some(zoom));
            let viewer = windows.texture.as_ref().unwrap();
            assert_eq!((viewer.controls.slot, viewer.controls.zoom), (slot, zoom as f32));
            let loaded = viewer.loaded.as_ref().unwrap();
            assert_eq!((loaded.node, loaded.revision), stamp);
            assert_eq!(loaded.handles[0].as_ref().unwrap().id(), handle);
            assert_eq!(loaded.slots[0].as_ref().unwrap().rgba, pixels);
        }
        click(&ctx, &mut windows, &mut rig, Role::Button, "Load textures");
        assert!(windows.texture.as_ref().unwrap().loading);
        let waiting = windows.texture_request.as_ref().unwrap().waiting;
        windows.set_texture_viewer(true, Some(1), Some(4.5));
        assert!(windows.texture.as_ref().unwrap().loading);
        assert_eq!(windows.texture_viewer_state(), json!({"slot":1,"zoom":4.5}));
        assert_eq!(windows.texture_request.as_ref().unwrap().waiting, waiting);
        windows.deliver(McpTarget::Texture(0), Some(json!({"result":{"isError":true,
            "content":[{"type":"text","text":"retained texture failure"}]}})));
        windows.set_texture_viewer(true, Some(2), Some(5.5));
        assert_eq!(windows.texture.as_ref().unwrap().error.as_deref(), Some("retained texture failure"));
        assert_eq!(windows.texture_viewer_state(), json!({"slot":2,"zoom":5.5}));
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Close window");
        assert_eq!(only(requests), Request::Mcp(McpTarget::Layout,
            call_request("editor_texture_viewer_set", json!({"open":false}))));
        assert!(windows.texture_viewer_open(), "only the shared handler destroys the viewer");
        windows.set_texture_viewer(false, None, None);
        windows.set_texture_viewer(false, None, None);
        assert!(!windows.texture_viewer_open());
        windows.set_texture_viewer(true, None, None);
        let viewer = windows.texture.as_ref().unwrap();
        assert_eq!((viewer.controls.slot, viewer.controls.zoom), (0, 1.0));
        assert!(viewer.loaded.is_none() && viewer.error.is_none() && !viewer.loading);
        assert!(!Windows::new().texture_viewer_open());
    }

    #[test]
    fn texture_viewer_same_frame_close_precedes_reads_and_closed_replies() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        rig.snapshot["model"]["nodes"]["children"][0]["textures"] = json!([4, 7, 5]);
        let mut windows = Windows::new();
        windows.set_texture_viewer(true, None, None);
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        let events = ["Close window", "Load textures"].map(|label| {
            let target = output.iter().find(|(_, node)| node.role() == Role::Button
                && node.label() == Some(label)).unwrap().0;
            egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Click, target, data: None })
        });
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, events.into());
        let mut expected = vec![Request::Mcp(McpTarget::Layout,
            call_request("editor_texture_viewer_set", json!({"open":false})))];
        expected.extend([(0u8, 4u64), (1, 7), (2, 5)].into_iter().map(|(position, slot)|
            Request::Mcp(McpTarget::Texture(position), call_request("texture_get", json!({"slot":slot})))));
        assert_eq!(requests, expected);
        assert!(windows.texture_viewer_open());
        windows.set_texture_viewer(false, None, None);
        assert!(windows.texture_request.is_some(), "close retains the existing aggregation lifetime");
        windows.deliver(McpTarget::Texture(2), Some(texture_response(5, 1, 1)));
        windows.deliver(McpTarget::Texture(0), Some(texture_response(4, 3, 2)));
        assert!(windows.texture_request.is_some());
        assert!(!windows.texture_viewer_open());
        windows.deliver(McpTarget::Texture(1), Some(texture_response(7, 2, 2)));
        assert!(windows.texture_request.is_none());
        assert!(!windows.texture_viewer_open(), "replies cannot reopen the viewer");
        windows.set_texture_viewer(true, None, None);
        assert!(windows.texture.as_ref().unwrap().loaded.is_none());
    }

    #[test]
    fn the_texture_viewer_loads_each_listed_slot_with_texture_get_and_shows_size_and_slots() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.set_texture_viewer(true, None, None);
        // The Part lists only its albedo slot (the 4294967295 entry is the empty marker).
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Load textures");
        let call = call_request("texture_get", json!({"slot": 0}));
        assert_eq!(only(requests), Request::Mcp(McpTarget::Texture(0), call));
        windows.deliver(McpTarget::Texture(0), Some(texture_response(0, 2, 1)));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        for expected in ["2 x 1 px, texture slot 0", "Slot", "Zoom"] {
            assert!(has(&output, expected), "missing {expected:?} in {:?}", texts(&output));
        }
        assert_all_named(&output, "loaded texture viewer");
        // A document change after loading is flagged.
        rig.snapshot["revision"] = json!(4);
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "The document changed since these were loaded."), "{:?}", texts(&output));
        // A failing read is reported, not shown.
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Load textures");
        assert_eq!(requests.len(), 1);
        let failed = json!({"result": {"isError": true, "content": [{"type": "text", "text": "texture slot 0 is out of range (0 textures)"}]}});
        windows.deliver(McpTarget::Texture(0), Some(failed));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "texture slot 0 is out of range (0 textures)"), "{:?}", texts(&output));
        assert!(!has(&output, "2 x 1 px"));
    }

    #[test]
    fn a_part_with_three_slots_asks_for_each_and_waits_for_all_answers() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        rig.snapshot["model"]["nodes"]["children"][0]["textures"] = json!([4, 7, 5]);
        let mut windows = Windows::new();
        windows.set_texture_viewer(true, None, None);
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Load textures");
        let expected: Vec<Request> = [(0u8, 4u64), (1, 7), (2, 5)]
            .into_iter()
            .map(|(position, slot)| Request::Mcp(McpTarget::Texture(position), call_request("texture_get", json!({"slot": slot}))))
            .collect();
        assert_eq!(requests, expected);

        windows.deliver(McpTarget::Texture(2), Some(texture_response(5, 1, 1)));
        windows.deliver(McpTarget::Texture(0), Some(texture_response(4, 3, 2)));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(!has(&output, "Zoom"), "still waiting for the emissive slot: {:?}", texts(&output));
        windows.deliver(McpTarget::Texture(1), Some(texture_response(7, 2, 2)));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "3 x 2 px, texture slot 4"), "{:?}", texts(&output));
        let loaded = windows.texture.as_ref().unwrap().loaded.as_ref().unwrap();
        let sizes: Vec<Option<(usize, usize)>> = loaded.slots.iter().map(|s| s.as_ref().map(|i| (i.width, i.height))).collect();
        assert_eq!(sizes, [Some((3, 2)), Some((2, 2)), Some((1, 1))]);
        for (position, label) in [(1, "2 x 2 px, texture slot 7"), (2, "1 x 1 px, texture slot 5")] {
            windows.set_texture_viewer(true, Some(position), Some(2.75));
            let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
            assert!(has(&output, label), "{:?}", texts(&output));
            assert_eq!(windows.texture_viewer_state(), json!({"slot":position,"zoom":2.75}));
        }

        // One failing slot fails the whole load with its message.
        click(&ctx, &mut windows, &mut rig, Role::Button, "Load textures");
        windows.deliver(McpTarget::Texture(0), Some(texture_response(4, 3, 2)));
        windows.deliver(McpTarget::Texture(1), Some(json!({"result": {"isError": true, "content": [{"type": "text", "text": "boom"}]}})));
        windows.deliver(McpTarget::Texture(2), Some(texture_response(5, 1, 1)));
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "boom") && !has(&output, "Zoom"), "{:?}", texts(&output));
    }

    #[test]
    fn a_part_without_slots_loads_nothing_and_asks_for_nothing() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        rig.snapshot["model"]["nodes"]["children"][0]["textures"] = json!([4294967295u64, null, null]);
        let mut windows = Windows::new();
        windows.set_texture_viewer(true, None, None);
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Load textures");
        assert!(requests.is_empty(), "{requests:?}");
        let (_, output) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(has(&output, "This slot has no texture."), "{:?}", texts(&output));
    }

    fn flip_read_request(requests: Vec<Request>) -> FlipReadRequest {
        let Request::FlipRead(request) = only(requests) else {panic!("typed Flip read expected")};
        request
    }

    fn native_flip_open(ctx: &egui::Context, windows: &mut Windows, rig: &mut Rig) -> Option<FlipReadRequest> {
        let tr = |text: &str|text.to_owned();
        let mut env = flip_env(ctx, rig, &tr);
        windows.open_flip(&mut env);
        if env.out.is_empty() {None} else {Some(flip_read_request(env.out))}
    }

    fn complete_flip_read(windows: &mut Windows, request: FlipReadRequest, answer: FlipReadAnswer) -> FlipOpenResult {
        let document = request.document.clone();
        windows.finish_flip_read(request, &document, answer)
    }

    fn flip_env<'a>(
        ctx: &'a egui::Context,
        rig: &'a mut Rig,
        tr: &'a dyn Fn(&str) -> String,
    ) -> Env<'a> {
        Env {
            all_keys: [false; 2],
            browser_node_capture:&unavailable_browser_node_capture, browser_key_values:&unavailable_browser_key_values,
            browser_keys:&rig.browser_keys,
            close:CloseObservation::default(),
            ctx,
            snapshot: &rig.snapshot,
            selected: None,
            project: None,
            store: &mut rig.store,
            store_path: None,
            shortcuts: &mut rig.shortcuts,
            locales: &[],
            lang: "en",
            tr,
            mcp: &rig.mcp,
            out: Vec::new(),
        }
    }

    fn flip_owner(pairs: Vec<FlipPair>) -> (egui::Context, Windows, Rig) {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.started = true;
        let request = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
        let payload = dump_flip_config(&pairs);
        assert_eq!(complete_flip_read(&mut windows, request, FlipReadAnswer::Stored(payload)), FlipOpenResult::Opened);
        (ctx, windows, rig)
    }

    fn flip_identity(windows: &Windows) -> String { windows.flip_input_state().identity.unwrap() }

    fn flip_view(windows: &Windows) -> FlipViewTarget {
        windows.capture_flip_view(windows.flip_view_identity().as_deref().unwrap()).unwrap()
    }

    fn edit_flip(ctx: &egui::Context, windows: &mut Windows, edit: FlipEdit) -> Result<(), FlipRefusal> {
        let target = flip_view(windows);
        windows.edit_flip_if_current(ctx, &target, edit)
    }

    fn flip_focus(ctx: &egui::Context, windows: &mut Windows, rig: &mut Rig, label: &str) {
        frame(ctx, windows, rig, Vec::new());
        let (_, output) = frame(ctx, windows, rig, Vec::new());
        let at = crate::editor_test_support::center(&output, Role::TextInput, label);
        frame(ctx, windows, rig, vec![egui::Event::PointerMoved(at), press(at, true), press(at, false)]);
    }

    fn flip_text(ctx: &egui::Context, windows: &mut Windows, rig: &mut Rig, label: &str, value: &str) {
        flip_focus(ctx, windows, rig, label);
        let select = |pressed|egui::Event::Key {key:egui::Key::A, physical_key:None, pressed,
            repeat:false, modifiers:egui::Modifiers::COMMAND};
        let mut events = vec![select(true)];
        if value.is_empty() {
            for pressed in [true, false] {
                events.push(egui::Event::Key {key:egui::Key::Backspace, physical_key:None, pressed,
                    repeat:false, modifiers:egui::Modifiers::NONE});
            }
        } else {events.push(egui::Event::Text(value.to_owned()));}
        events.push(select(false));
        frame(ctx, windows, rig, events);
        frame(ctx, windows, rig, Vec::new());
    }

    #[test]
    fn flip_text_event_domain_preserves_literal_text_and_only_paste_replaces_newlines() {
        let literal = "A\r\nB\0\t\u{1}é\u{2028}";
        for field in ["Filter nodes", "Part 1", "Part 2"] {
            for case in 0..5 {
                let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
                flip_text(&ctx, &mut windows, &mut rig, field, "seed");
                let identity = flip_identity(&windows);
                let key = |pressed|egui::Event::Key {key:egui::Key::A, physical_key:None, pressed,
                    repeat:false, modifiers:egui::Modifiers::COMMAND};
                let event = match case {
                    0 => egui::Event::Text("\n".to_owned()),
                    1 => egui::Event::Text("\r".to_owned()),
                    2 => egui::Event::Text("\r\n".to_owned()),
                    3 => egui::Event::Text(literal.to_owned()),
                    _ => egui::Event::Paste(literal.to_owned()),
                };
                frame(&ctx, &mut windows, &mut rig, vec![key(true), event, key(false)]);
                let window = windows.flip.as_ref().unwrap();
                let actual = match field {"Filter nodes"=>&window.fields.filter, "Part 1"=>&window.fields.left, _=>&window.fields.right};
                let expected = match case {0 | 1=>"seed", 2=>"\r\n", 3=>literal, _=>"A  B\0\t\u{1}é\u{2028}"};
                assert_eq!(actual, expected, "{field} case {case}");
                assert_eq!(flip_identity(&windows) == identity, case < 2, "{field} case {case}");
            }
        }
    }

    #[test]
    fn flip_text_replacement_preserves_real_keyboard_undo_redo_and_retires_only_its_field_view() {
        for (field, label) in [(FlipTextField::Filter,"Filter nodes"), (FlipTextField::LeftPattern,"Part 1"),
            (FlipTextField::RightPattern,"Part 2")] {
            let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
            flip_text(&ctx, &mut windows, &mut rig, label, "before one");
            for _ in 0..70 {frame(&ctx, &mut windows, &mut rig, Vec::new());}
            flip_text(&ctx, &mut windows, &mut rig, label, "before two");
            for _ in 0..70 {frame(&ctx, &mut windows, &mut rig, Vec::new());}
            let owner = windows.flip.as_ref().unwrap().input_view;
            let ids = windows.flip.as_ref().unwrap().text_views;
            let old = flip_view(&windows);
            let replacement = "  日本語\r\n\0👾  ";
            windows.edit_flip_if_current(&ctx, &old, FlipEdit::ReplaceText {field, text:replacement.into()}).unwrap();
            let window = windows.flip.as_ref().unwrap();
            assert_eq!(window.input_view, owner);
            assert_ne!(window.text_views[field.index()], ids[field.index()]);
            for other in [FlipTextField::Filter, FlipTextField::LeftPattern, FlipTextField::RightPattern] {
                if other != field {assert_eq!(window.text_views[other.index()], ids[other.index()]);}
            }
            assert!(!ctx.memory(|memory|memory.has_focus(ids[field.index()])));
            assert!(!ctx.memory(|memory|memory.has_focus(window.text_views[field.index()])), "replacement does not auto-focus");
            frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Ime(egui::ImeEvent::Preedit("retired tail".into())),
                egui::Event::Ime(egui::ImeEvent::Commit("retired commit".into())), egui::Event::Ime(egui::ImeEvent::Disabled)]);
            assert_eq!(windows.flip.as_ref().unwrap().fields.text(field), replacement);
            flip_focus(&ctx, &mut windows, &mut rig, label);
            frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::End,true,false)]);
            frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Z,true,false)]);
            assert_eq!(windows.flip.as_ref().unwrap().fields.text(field), "before two", "native Undo restores pre-replacement text: {label}");
            frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Z,true,true)]);
            assert_eq!(windows.flip.as_ref().unwrap().fields.text(field), replacement, "native Redo restores literal replacement: {label}");
            for _ in 0..5 {
                frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Z,true,false)]);
                if windows.flip.as_ref().unwrap().fields.text(field) == "before one" {break;}
            }
            assert_eq!(windows.flip.as_ref().unwrap().fields.text(field), "before one", "older native undo history survives: {label}");
            assert_eq!(windows.check_flip_view(&old), Err(InputRefusal::StaleInput));
        }
    }

    #[test]
    fn flip_text_replacement_during_target_active_or_cancelled_ime_retires_tails_and_keeps_keyboard_undo() {
        for (field,label) in [(FlipTextField::Filter,"Filter nodes"),(FlipTextField::LeftPattern,"Part 1"),
            (FlipTextField::RightPattern,"Part 2")] {
            for cancelled in [false,true] {
                let (ctx,mut windows,mut rig)=flip_owner(Vec::new());
                flip_text(&ctx,&mut windows,&mut rig,label,"seed");
                frame(&ctx,&mut windows,&mut rig,vec![egui::Event::Ime(egui::ImeEvent::Enabled),
                    egui::Event::Ime(egui::ImeEvent::Preedit("日本".into()))]);
                let old_id=windows.flip.as_ref().unwrap().text_views[field.index()];
                assert!(ctx.memory(|memory|memory.has_focus(old_id)));
                if cancelled {
                    frame(&ctx,&mut windows,&mut rig,vec![egui::Event::Ime(egui::ImeEvent::Preedit(String::new())),
                        egui::Event::Ime(egui::ImeEvent::Disabled)]);
                }
                let before=windows.flip.as_ref().unwrap().fields.text(field).to_owned();
                let view=flip_view(&windows);
                windows.edit_flip_if_current(&ctx,&view,FlipEdit::ReplaceText {field,text:"replacement 👾".into()}).unwrap();
                assert_ne!(windows.flip.as_ref().unwrap().text_views[field.index()],old_id);
                assert!(!ctx.memory(|memory|memory.has_focus(old_id)));
                frame(&ctx,&mut windows,&mut rig,vec![egui::Event::Ime(egui::ImeEvent::Preedit("retired".into())),
                    egui::Event::Ime(egui::ImeEvent::Commit("retired commit".into())),
                    egui::Event::Ime(egui::ImeEvent::Preedit(String::new())),egui::Event::Ime(egui::ImeEvent::Disabled)]);
                assert_eq!(windows.flip.as_ref().unwrap().fields.text(field),"replacement 👾","{label} cancelled={cancelled}");
                flip_focus(&ctx,&mut windows,&mut rig,label);
                assert!(ctx.memory(|memory|memory.has_focus(windows.flip.as_ref().unwrap().text_views[field.index()])));
                frame(&ctx,&mut windows,&mut rig,vec![key(egui::Key::End,true,false)]);
                frame(&ctx,&mut windows,&mut rig,vec![key(egui::Key::Z,true,false)]);
                assert_eq!(windows.flip.as_ref().unwrap().fields.text(field),before,"Undo {label} cancelled={cancelled}");
                frame(&ctx,&mut windows,&mut rig,vec![key(egui::Key::Z,true,true)]);
                assert_eq!(windows.flip.as_ref().unwrap().fields.text(field),"replacement 👾");
            }
        }
    }

    #[test]
    fn flip_text_replacement_leaves_another_fields_active_ime_and_focus_usable() {
        let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
        flip_text(&ctx, &mut windows, &mut rig, "Part 1", "left");
        frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Ime(egui::ImeEvent::Enabled),
            egui::Event::Ime(egui::ImeEvent::Preedit("日本".into()))]);
        let left = windows.flip.as_ref().unwrap().fields.left.clone();
        let left_id = windows.flip.as_ref().unwrap().text_views[FlipTextField::LeftPattern.index()];
        assert!(ctx.memory(|memory|memory.has_focus(left_id)));
        edit_flip(&ctx, &mut windows, FlipEdit::ReplaceText {field:FlipTextField::RightPattern, text:"right replacement".into()}).unwrap();
        assert_eq!(windows.flip.as_ref().unwrap().fields.left, left);
        assert_eq!(windows.flip.as_ref().unwrap().text_views[FlipTextField::LeftPattern.index()], left_id);
        assert!(ctx.memory(|memory|memory.has_focus(left_id)), "unrelated focus is preserved");
        frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Ime(egui::ImeEvent::Commit("日本語".into())),
            egui::Event::Ime(egui::ImeEvent::Disabled)]);
        assert_eq!(windows.flip.as_ref().unwrap().fields.left, "left日本語");
        assert_eq!(windows.flip.as_ref().unwrap().fields.right, "right replacement");
    }

    #[test]
    fn flip_text_literal_same_empty_and_stale_replacements_advance_only_accepted_current_input() {
        let (ctx, mut windows, _rig) = flip_owner(Vec::new());
        for field in [FlipTextField::Filter, FlipTextField::LeftPattern, FlipTextField::RightPattern] {
            for text in ["", "", "\r\n\0\t\u{1}é\u{2028}", "\r\n\0\t\u{1}é\u{2028}", ""] {
                let before = flip_view(&windows);
                windows.edit_flip_if_current(&ctx, &before, FlipEdit::ReplaceText {field,text:text.into()}).unwrap();
                assert_eq!(windows.flip.as_ref().unwrap().fields.text(field), text);
                assert_eq!(windows.check_flip_view(&before), Err(InputRefusal::StaleInput));
                let current = flip_view(&windows);
                assert_eq!(windows.edit_flip_if_current(&ctx, &before, FlipEdit::ReplaceText {field,text:"stale".into()}),
                    Err(FlipRefusal::Input(InputRefusal::StaleInput)));
                assert_eq!(windows.check_flip_view(&current), Ok(()));
                assert_eq!(windows.flip.as_ref().unwrap().fields.text(field), text);
            }
        }
    }

    #[test]
    fn flip_content_paging_preserves_native_raw_facts_literal_utf8_and_current_basis_without_mutation() {
        let (_ctx, mut windows, rig) = flip_owner(Vec::new());
        let snapshot = rig.snapshot.clone();
        let window = windows.flip.as_mut().unwrap();
        window.fields = FlipFields {pairs:vec![FlipPair {parts:[None, Some(13)]}, FlipPair {parts:[None,None]},
            FlipPair {parts:[Some(44),None]}], filter:"eYe".into(), picked:Some(9),
            left:"  é\r\n日本語\0\"\\  ".into(), right:"👾\u{2028}".into(), message:"owned native message".into()};
        let owner = window.input_view;
        let text_views = window.text_views;
        let target = flip_view(&windows);
        let full = windows.flip_content_page(&target, 0, 16_384).unwrap();
        assert!(full.done && full.next_offset == full.bytes.len());
        let content: Value = serde_json::from_slice(&full.bytes).unwrap();
        assert_eq!(content.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(),
            ["controls", "filter", "leftPattern", "message", "nodes", "picked", "rightPattern", "rows"]);
        assert_eq!(content["leftPattern"], "  é\r\n日本語\0\"\\  ");
        assert_eq!(content["rightPattern"], "👾\u{2028}");
        assert_eq!(content["rows"][0], json!({"index":0,"parts":[null,13],"labels":["<< Not assigned >>","Eye_R"],
            "assignEnabled":true,"removeEnabled":true}));
        assert_eq!(content["rows"][1]["parts"], json!([null,null]));
        assert_eq!(content["rows"][2]["labels"], json!(["(missing 44)","<< Not assigned >>"]));
        assert_eq!(content["nodes"][1], json!({"uuid":9,"name":"Face","kind":"Part","available":false,"selected":true,"taken":false}));
        assert_eq!(content["nodes"][2]["available"], true);
        assert_eq!(content["nodes"][3]["taken"], true);
        assert_eq!(content["nodes"][3]["available"], false);
        assert_eq!(content["controls"], json!({"add":true,"pair":true,"save":true,"cancel":true}));
        let available: Vec<_> = content["nodes"].as_array().unwrap().iter().filter(|node|node["available"] == true)
            .map(|node|node["uuid"].as_u64().unwrap() as u32).collect();
        let window = windows.flip.as_ref().unwrap();
        assert_eq!(available, flip_available_nodes(&window.fields, &window.nodes).map(|node|node.0).collect::<Vec<_>>());
        for size in [1,2,3,7,16_384] {
            let mut bytes = Vec::new();
            let mut offset = 0;
            loop {
                let page = windows.flip_content_page(&target, offset, size).unwrap();
                assert!(page.bytes.len() <= size);
                assert_eq!(page.next_offset, offset + page.bytes.len());
                bytes.extend(page.bytes);
                if page.done {break;}
                assert!(page.next_offset > offset);
                offset = page.next_offset;
            }
            assert_eq!(bytes, full.bytes, "byte slices can split UTF-8 and JSON escapes: {size}");
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), content);
        }
        let end = windows.flip_content_page(&target, full.bytes.len(), 1).unwrap();
        assert!(end.bytes.is_empty() && end.done && end.next_offset == full.bytes.len());
        for (offset, size) in [(full.bytes.len()+1,1), (usize::MAX,1), (0,0), (0,16_385)] {
            assert_eq!(windows.flip_content_page(&target, offset, size).err(), Some(FlipRefusal::InvalidTarget));
        }
        assert_eq!(windows.check_flip_view(&target), Ok(()));
        let window = windows.flip.as_ref().unwrap();
        assert_eq!(window.input_view, owner);
        assert_eq!(window.text_views, text_views);
        assert_eq!(window.fields.pairs[0].parts, [None,Some(13)]);
        assert_eq!(window.fields.pairs.len(), 3, "content reads do not normalize rows");
        assert_eq!(rig.snapshot, snapshot);
    }

    #[test]
    fn flip_content_large_text_uses_bounded_pages_and_rejects_stale_or_absent_views() {
        let (ctx, mut windows, _rig) = flip_owner(Vec::new());
        let text = "👾é\r\n\0\"".repeat(4000);
        edit_flip(&ctx, &mut windows, FlipEdit::ReplaceText {field:FlipTextField::LeftPattern, text:text.clone()}).unwrap();
        let target = flip_view(&windows);
        let mut bytes = Vec::new();
        let mut offset = 0;
        loop {
            let page = windows.flip_content_page(&target, offset, 16_384).unwrap();
            assert!(page.bytes.len() <= 16_384);
            bytes.extend(page.bytes);
            if page.done {break;}
            offset = page.next_offset;
        }
        assert!(bytes.len() > 16_384);
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["leftPattern"], text);
        edit_flip(&ctx, &mut windows, FlipEdit::ReplaceText {field:FlipTextField::LeftPattern, text}).unwrap();
        assert_eq!(windows.flip_content_page(&target, 0, 1).err(), Some(FlipRefusal::Input(InputRefusal::StaleInput)),
            "equal replacement is still new input activity");
        windows.cancel_flip_owner();
        let absent = flip_view(&windows);
        assert_eq!(windows.flip_content_page(&absent, 0, 1).err(), Some(FlipRefusal::Input(InputRefusal::Unavailable)));
        assert!(!windows.flip_input_state().open);
    }

    #[test]
    fn flip_checked_edits_use_native_hidden_pick_row_assignment_remove_and_pair_semantics() {
        let (ctx, mut windows, _rig) = flip_owner(Vec::new());
        edit_flip(&ctx, &mut windows, FlipEdit::Pick {uuid:12}).unwrap();
        edit_flip(&ctx, &mut windows, FlipEdit::ReplaceText {field:FlipTextField::Filter, text:"Face".into()}).unwrap();
        edit_flip(&ctx, &mut windows, FlipEdit::Add).unwrap();
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, [FlipPair {parts:[Some(12),None]}]);
        assert_eq!(windows.flip.as_ref().unwrap().fields.picked, None);
        assert_eq!(edit_flip(&ctx, &mut windows, FlipEdit::Add), Err(FlipRefusal::Disabled));
        let before = flip_view(&windows);
        assert_eq!(edit_flip(&ctx, &mut windows, FlipEdit::Pick {uuid:13}), Err(FlipRefusal::InvalidTarget));
        assert_eq!(windows.check_flip_view(&before), Ok(()));
        edit_flip(&ctx, &mut windows, FlipEdit::Pick {uuid:9}).unwrap();
        edit_flip(&ctx, &mut windows, FlipEdit::Assign {row:0, slot:FlipSlot::Part2}).unwrap();
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, [pair_of(12,9)]);
        edit_flip(&ctx, &mut windows, FlipEdit::Remove {row:0}).unwrap();
        assert_eq!(edit_flip(&ctx, &mut windows, FlipEdit::Remove {row:0}), Err(FlipRefusal::InvalidTarget));
        edit_flip(&ctx, &mut windows, FlipEdit::Pick {uuid:9}).unwrap();
        edit_flip(&ctx, &mut windows, FlipEdit::ReplaceText {field:FlipTextField::LeftPattern, text:"_L".into()}).unwrap();
        edit_flip(&ctx, &mut windows, FlipEdit::ReplaceText {field:FlipTextField::RightPattern, text:"_R".into()}).unwrap();
        edit_flip(&ctx, &mut windows, FlipEdit::Pair).unwrap();
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, [pair_of(12,13)], "Pair uses the full captured catalogue");
        assert_eq!(windows.flip.as_ref().unwrap().fields.picked, Some(9));
        let unchanged = flip_view(&windows);
        edit_flip(&ctx, &mut windows, FlipEdit::Pair).unwrap();
        assert_eq!(windows.check_flip_view(&unchanged), Err(InputRefusal::StaleInput), "native added-count message changed");
        let noop = flip_view(&windows);
        edit_flip(&ctx, &mut windows, FlipEdit::Pair).unwrap();
        assert_eq!(windows.check_flip_view(&noop), Ok(()), "genuine native Pair no-op stays current");
        windows.flip.as_mut().unwrap().fields.pairs = vec![FlipPair {parts:[None,Some(12)]}];
        edit_flip(&ctx, &mut windows, FlipEdit::ReplaceText {field:FlipTextField::LeftPattern, text:String::new()}).unwrap();
        edit_flip(&ctx, &mut windows, FlipEdit::Pair).unwrap();
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, [FlipPair {parts:[Some(12),None]}]);
        assert!(!windows.flip.as_ref().unwrap().fields.message.is_empty(), "handled native Pair errors can normalize first");
    }

    #[test]
    fn flip_pair_native_and_checked_commands_preserve_literal_case_duplicate_order_and_incomplete_rows() {
        let pair = |a,b|FlipPair {parts:[a,b]};
        let cases = [
            ("case",vec![(10,"Limb_L"),(11,"Limb_R"),(12,"limb_l"),(13,"limb_r"),(14,"LIMB_R")],
                "_L","_R",vec![],vec![pair(Some(10),Some(11))],"1 pairs added"),
            ("duplicate_order",vec![(22,"Eye_R"),(13,"Eye_L"),(21,"Eye_R"),(12,"Eye_L")],
                "_L","_R",vec![],vec![pair(Some(13),Some(22)),pair(Some(12),Some(21))],"2 pairs added"),
            ("equal_patterns",vec![(1,"Eye_X"),(2,"Eye_X"),(3,"Eye_X")],
                "_X","_X",vec![],vec![pair(Some(1),Some(2))],"1 pairs added"),
            ("literal_repeat_nul",vec![(1,"a[L]a[L]"),(2,"a[R]a[R]"),(3,"b[L]\0tail"),(4,"b[R]")],
                "[L]","[R]",vec![],vec![pair(Some(1),Some(2)),pair(Some(3),Some(4))],"2 pairs added"),
            ("incomplete",vec![(1,"A_L"),(2,"A_R"),(3,"B_L"),(4,"B_R"),(99,"C_L"),(100,"C_R")],
                "_L","_R",vec![pair(None,None),pair(None,Some(1)),pair(Some(99),None)],
                vec![pair(Some(1),None),pair(Some(99),None),pair(Some(3),Some(4))],"1 pairs added"),
            ("zero",vec![(1,"Eye_L"),(2,"Eye_R")],"_L","_Z",vec![],vec![],"0 pairs added"),
            ("empty_pattern",vec![(1,"Eye_L"),(2,"Eye_R")],"","_R",vec![pair(None,None),pair(None,Some(1))],
                vec![pair(Some(1),None)],"Both leftPattern and rightPattern are required"),
        ];
        for native in [false,true] {
            for (case,names,left,right,raw,expected,message) in &cases {
                let (ctx,mut windows,mut rig)=flip_owner(Vec::new());
                let window=windows.flip.as_mut().unwrap();
                window.nodes=names.iter().map(|(uuid,name)|(*uuid,(*name).to_owned(),"Node".into())).collect();
                window.nodes.push((90,"unrelated picked node".into(),"Node".into()));
                window.fields=FlipFields {pairs:raw.clone(),filter:"no matches".into(),picked:Some(90),
                    left:(*left).into(),right:(*right).into(),message:if *case=="zero" {(*message).into()} else {"old message".into()}};
                let before=flip_view(&windows);
                let snapshot=rig.snapshot.clone();
                if native {click(&ctx,&mut windows,&mut rig,Role::Button,"Pair");}
                else {edit_flip(&ctx,&mut windows,FlipEdit::Pair).unwrap();}
                let fields=&windows.flip.as_ref().unwrap().fields;
                assert_eq!(&fields.pairs,expected,"{case} native={native}");
                assert_eq!(fields.message,*message,"{case} native={native}");
                assert_eq!(fields.picked,Some(90));
                assert_eq!((&*fields.filter,&*fields.left,&*fields.right),("no matches",*left,*right));
                assert_eq!(windows.check_flip_view(&before).is_ok(),*case=="zero","{case} native={native}");
                if native {click(&ctx,&mut windows,&mut rig,Role::Button,"Pair");}
                else {edit_flip(&ctx,&mut windows,FlipEdit::Pair).unwrap();}
                let stable=flip_view(&windows);
                if native {click(&ctx,&mut windows,&mut rig,Role::Button,"Pair");}
                else {edit_flip(&ctx,&mut windows,FlipEdit::Pair).unwrap();}
                assert_eq!(windows.check_flip_view(&stable),Ok(()),"settled native no-op: {case} native={native}");
                assert_eq!(&windows.flip.as_ref().unwrap().fields.pairs,expected);
                assert_eq!(rig.snapshot,snapshot);
            }
        }
    }

    #[test]
    fn flip_remove_native_and_checked_rows_shift_without_normalizing_or_changing_other_inputs() {
        for native in [false,true] {
            let (ctx,mut windows,mut rig)=flip_owner(Vec::new());
            let raw=vec![FlipPair {parts:[Some(12),Some(13)]},FlipPair {parts:[None,Some(9)]},
                FlipPair {parts:[None,None]},FlipPair {parts:[Some(999),None]}];
            windows.flip.as_mut().unwrap().fields=FlipFields {pairs:raw,filter:"hidden".into(),picked:Some(12),
                left:"literal left".into(),right:"literal right".into(),message:"retained message".into()};
            let snapshot=rig.snapshot.clone();
            for remaining in [vec![FlipPair {parts:[Some(12),Some(13)]},FlipPair {parts:[None,None]},FlipPair {parts:[Some(999),None]}],
                vec![FlipPair {parts:[Some(12),Some(13)]},FlipPair {parts:[Some(999),None]}]] {
                let before=flip_view(&windows);
                if native {click(&ctx,&mut windows,&mut rig,Role::Button,"Remove row 2");}
                else {edit_flip(&ctx,&mut windows,FlipEdit::Remove {row:1}).unwrap();}
                let fields=&windows.flip.as_ref().unwrap().fields;
                assert_eq!(fields.pairs,remaining,"native={native}");
                assert_eq!(fields.picked,Some(12));
                assert_eq!((&*fields.filter,&*fields.left,&*fields.right,&*fields.message),
                    ("hidden","literal left","literal right","retained message"));
                assert_eq!(windows.check_flip_view(&before),Err(InputRefusal::StaleInput));
            }
            let current=flip_view(&windows);
            assert_eq!(edit_flip(&ctx,&mut windows,FlipEdit::Remove {row:2}),Err(FlipRefusal::InvalidTarget));
            assert_eq!(windows.check_flip_view(&current),Ok(()));
            assert_eq!(rig.snapshot,snapshot);
        }
    }

    #[test]
    fn flip_view_lifecycle_captures_absence_pending_reads_replacements_and_forget_without_read_side_effects() {
        let ctx = context();
        let mut rig = Rig::new();
        let mut windows = Windows::new();
        let first = windows.capture_flip_view(windows.flip_view_identity().as_deref().unwrap()).unwrap();
        windows.about = true;
        for _ in 0..4 {
            assert_eq!(windows.check_flip_view(&first), Ok(()));
            assert!(!windows.flip_input_state().open && !windows.flip_input_state().pending_read);
        }
        let request = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
        assert_eq!(windows.check_flip_view(&first), Err(InputRefusal::StaleInput));
        let pending = windows.capture_flip_view(windows.flip_view_identity().as_deref().unwrap()).unwrap();
        assert_eq!(complete_flip_read(&mut windows, request, FlipReadAnswer::Stored(None)), FlipOpenResult::Opened);
        assert_eq!(windows.check_flip_view(&pending), Err(InputRefusal::StaleInput));
        windows.cancel_flip_owner();
        assert_eq!(windows.check_flip_view(&first), Err(InputRefusal::StaleInput), "absent ABA cannot restore authority");
        let absent = windows.capture_flip_view(windows.flip_view_identity().as_deref().unwrap()).unwrap();
        windows.forget_document();
        assert_eq!(windows.check_flip_view(&absent), Err(InputRefusal::StaleInput), "forget invalidates even an absent owner");
        assert!(windows.about);
        assert_eq!(windows.capture_flip_view("wrong"), Err(InputRefusal::StaleInput));
        windows.flip_epochs.fail_instance_for_test();
        assert_eq!(windows.capture_flip_view("wrong"), Err(InputRefusal::IdentityUnavailable));
    }

    #[test]
    fn flip_open_delayed_window_read_distinguishes_native_independence_from_remote_exact_cancel() {
        for origin in [FlipOpenOrigin::NativeIndependent, FlipOpenOrigin::RemoteExact] {
            let (ctx, mut windows, mut rig) = flip_owner(vec![pair_of(12,13)]);
            let snapshot = rig.snapshot.clone();
            let request = windows.begin_flip_open(&rig.snapshot, None, origin).unwrap().unwrap();
            click(&ctx, &mut windows, &mut rig, Role::Button, "Cancel");
            assert!(!windows.flip_input_state().open && windows.flip_input_state().pending_read);
            let result = complete_flip_read(&mut windows, request, FlipReadAnswer::Stored(None));
            if matches!(origin, FlipOpenOrigin::NativeIndependent) {
                assert_eq!(result, FlipOpenResult::Opened);
                assert!(windows.flip_input_state().open);
            } else {
                assert_eq!(result, FlipOpenResult::Input(InputRefusal::StaleInput));
                assert!(!windows.flip_input_state().open, "remote completion cannot revive a cancelled owner");
            }
            assert!(!windows.flip_input_state().pending_read);
            assert_eq!(rig.snapshot, snapshot);
        }
    }

    #[test]
    fn flip_open_delayed_window_remote_read_rejects_new_input_save_document_and_owner_lifecycle() {
        for case in ["text", "save_start", "forget", "revision", "path", "replacement", "abort"] {
            let (ctx, mut windows, mut rig) = flip_owner(vec![pair_of(12,13)]);
            flip_text(&ctx, &mut windows, &mut rig, "Part 1", "retained");
            let owner = windows.flip.as_ref().unwrap().input_view;
            let request = windows.begin_flip_open(&rig.snapshot, Some(Path::new("owned.inx")), FlipOpenOrigin::RemoteExact)
                .unwrap().unwrap();
            let mut document = request.document.clone();
            match case {
                "text" => flip_text(&ctx, &mut windows, &mut rig, "Part 1", "newer"),
                "save_start" => {let _save = windows.begin_flip_save(&rig.snapshot, Some(Path::new("owned.inx"))).unwrap();},
                "forget" => windows.forget_document(),
                "revision" => document.revision += 1,
                "path" => document.path = Some("another.inx".into()),
                "replacement" => windows.install_flip(Vec::new(), Vec::new(), "newer owner".into()),
                "abort" => {
                    windows.abort_flip_read(request);
                    assert!(!windows.flip_input_state().pending_read);
                    assert_eq!(windows.flip.as_ref().unwrap().input_view, owner);
                    continue;
                },
                _ => unreachable!(),
            }
            let result = windows.finish_flip_read(request, &document, FlipReadAnswer::Stored(None));
            assert_eq!(result, if matches!(case, "revision" | "path") {FlipOpenResult::StaleDocument}
                else {FlipOpenResult::Input(InputRefusal::StaleInput)}, "{case}");
            assert!(!windows.flip_input_state().pending_read, "terminal requests leave no live generation: {case}");
            if case == "forget" {assert!(!windows.flip_input_state().open);}
            else if case == "replacement" {assert_eq!(windows.flip.as_ref().unwrap().fields.message, "newer owner");}
            else {
                let window = windows.flip.as_ref().unwrap();
                assert_eq!(window.input_view, owner, "{case}");
                assert_eq!(window.fields.left, if case == "text" {"newer"} else {"retained"}, "{case}");
                assert_eq!(window.fields.pairs, [pair_of(12,13)], "{case}");
            }
        }
    }

    #[test]
    fn flip_open_delayed_old_read_cannot_consume_a_newer_catalogue_or_outlive_non_inx_reopening() {
        for origin in [FlipOpenOrigin::NativeIndependent, FlipOpenOrigin::RemoteExact] {
            let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
            let old = windows.begin_flip_open(&rig.snapshot, None, origin).unwrap().unwrap();
            rig.snapshot["model"]["nodes"]["children"][1]["name"] = json!("New captured name");
            let new = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
            assert_eq!(complete_flip_read(&mut windows, old, FlipReadAnswer::Stored(None)),
                FlipOpenResult::Input(InputRefusal::StaleInput));
            assert!(windows.flip_input_state().pending_read, "old reply cannot take the newer pending slot");
            assert_eq!(complete_flip_read(&mut windows, new, FlipReadAnswer::Stored(None)), FlipOpenResult::Opened);
            assert_eq!(windows.flip.as_ref().unwrap().nodes[2].1, "New captured name");
            let old = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
            rig.snapshot["documentFormat"] = json!("live2d.cmo3");
            assert!(native_flip_open(&ctx, &mut windows, &mut rig).is_none());
            assert_eq!(complete_flip_read(&mut windows, old, FlipReadAnswer::Stored(None)),
                FlipOpenResult::Input(InputRefusal::StaleInput));
            assert_eq!(windows.flip.as_ref().unwrap().fields.message, "Flip pairs need an open INX document.");
            assert!(!windows.flip_input_state().pending_read);
        }
    }

    #[test]
    fn flip_cancel_observation_is_pure_and_only_existing_owners_are_available() {
        let windows = Windows::new();
        let absent = windows.flip_input_state();
        assert!(!absent.open && !absent.dirty && !absent.pending_read && absent.identity.is_none());
        assert_eq!(windows.capture_flip_cancel_target("absent"), Err(InputRefusal::Unavailable));
        let (ctx, mut windows, mut rig) = flip_owner(vec![pair_of(12, 13)]);
        let snapshot = rig.snapshot.clone();
        let identity = flip_identity(&windows);
        let target = windows.capture_flip_cancel_target(&identity).unwrap();
        windows.about = true;
        for _ in 0..3 {
            let state = windows.flip_input_state();
            assert!(state.open && !state.dirty && !state.pending_read);
            assert_eq!(state.identity.as_deref(), Some(identity.as_str()));
            frame(&ctx, &mut windows, &mut rig, Vec::new());
            assert_eq!(windows.check_flip_cancel_target(&target), Ok(()));
        }
        assert!(windows.about);
        assert_eq!(rig.snapshot, snapshot);
        assert_eq!(windows.capture_flip_cancel_target("wrong"), Err(InputRefusal::StaleInput));
    }

    #[test]
    fn flip_cancel_actual_pick_row_and_pair_aba_change_identity_without_redefining_dirty() {
        let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
        let snapshot = rig.snapshot.clone();
        let initial = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Eye_L (Node)");
        assert!(!windows.has_document_draft());
        assert_eq!(windows.check_flip_cancel_target(&initial), Err(InputRefusal::StaleInput));
        let picked = flip_identity(&windows);
        click(&ctx, &mut windows, &mut rig, Role::Button, "Eye_L (Node)");
        assert_eq!(flip_identity(&windows), picked);
        let target = windows.capture_flip_cancel_target(&picked).unwrap();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Add as new row");
        assert!(windows.has_document_draft());
        assert_eq!(windows.check_flip_cancel_target(&target), Err(InputRefusal::StaleInput));
        let added = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Remove row 1");
        assert!(!windows.has_document_draft());
        assert_eq!(windows.check_flip_cancel_target(&added), Err(InputRefusal::StaleInput));
        assert_eq!(windows.check_flip_cancel_target(&initial), Err(InputRefusal::StaleInput));
        assert_eq!(rig.snapshot, snapshot);
    }

    #[test]
    fn flip_cancel_raw_normalization_and_message_changes_stale_but_genuine_pair_noops_do_not() {
        let (ctx, mut windows, mut rig) = flip_owner(vec![FlipPair {parts:[Some(12), None]}]);
        click(&ctx, &mut windows, &mut rig, Role::Button, "Remove row 1");
        click(&ctx, &mut windows, &mut rig, Role::Button, "Eye_L (Node)");
        flip_text(&ctx, &mut windows, &mut rig, "Part 1", "_L");
        flip_text(&ctx, &mut windows, &mut rig, "Part 2", "_R");
        let before_pair = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Pair");
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, [pair_of(12, 13)]);
        assert_eq!(windows.check_flip_cancel_target(&before_pair), Err(InputRefusal::StaleInput));
        let before_assign = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Use selected node as Part 2 of row 1");
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs[0].parts, [None, Some(12)]);
        assert!(!windows.has_document_draft());
        assert_eq!(windows.check_flip_cancel_target(&before_assign), Err(InputRefusal::StaleInput));
        let raw = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Pair");
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs[0].parts, [Some(12), None]);
        assert!(!windows.has_document_draft());
        assert_eq!(windows.check_flip_cancel_target(&raw), Err(InputRefusal::StaleInput));
        let normalized = flip_identity(&windows);
        click(&ctx, &mut windows, &mut rig, Role::Button, "Pair");
        assert_eq!(flip_identity(&windows), normalized);
        flip_text(&ctx, &mut windows, &mut rig, "Part 1", "");
        let before_error = flip_identity(&windows);
        click(&ctx, &mut windows, &mut rig, Role::Button, "Pair");
        assert_ne!(flip_identity(&windows), before_error);
        let error = flip_identity(&windows);
        click(&ctx, &mut windows, &mut rig, Role::Button, "Pair");
        assert_eq!(flip_identity(&windows), error);
    }

    #[test]
    fn flip_cancel_real_text_equivalent_aba_cancelled_ime_and_idle_have_distinct_freshness() {
        for label in ["Filter nodes", "Part 1", "Part 2"] {
            for edit in ["equivalent", "aba", "ime", "bare_ime", "caret"] {
                let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
                flip_text(&ctx, &mut windows, &mut rig, label, "seed");
                let target = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
                let select = |pressed|egui::Event::Key {key:egui::Key::A, physical_key:None, pressed,
                    repeat:false, modifiers:egui::Modifiers::COMMAND};
                let events = match edit {
                    "equivalent" => vec![select(true), egui::Event::Text("seed".into()), select(false)],
                    "aba" => vec![select(true), egui::Event::Text("changed".into()), select(false),
                        select(true), egui::Event::Text("seed".into()), select(false)],
                    "ime" => vec![egui::Event::Ime(egui::ImeEvent::Enabled), egui::Event::Ime(egui::ImeEvent::Preedit("x".into())),
                        egui::Event::Ime(egui::ImeEvent::Preedit(String::new())), egui::Event::Ime(egui::ImeEvent::Disabled)],
                    "bare_ime" => vec![egui::Event::Ime(egui::ImeEvent::Enabled), egui::Event::Ime(egui::ImeEvent::Disabled)],
                    _ => vec![key(egui::Key::ArrowLeft, false, false)],
                };
                frame(&ctx, &mut windows, &mut rig, events);
                let window = windows.flip.as_ref().unwrap();
                let text = match label {"Filter nodes" => &window.fields.filter, "Part 1" => &window.fields.left, _ => &window.fields.right};
                assert_eq!(text, "seed", "{label} {edit}");
                assert!(!windows.has_document_draft());
                let expected = if matches!(edit, "bare_ime" | "caret") {Ok(())} else {Err(InputRefusal::StaleInput)};
                assert_eq!(windows.check_flip_cancel_target(&target), expected, "{label} {edit}");
                frame(&ctx, &mut windows, &mut rig, Vec::new());
                assert_eq!(windows.check_flip_cancel_target(&target), expected, "no revival {label} {edit}");
            }
        }
    }

    #[test]
    fn flip_cancel_native_and_checked_disposal_preserve_independent_read_and_siblings() {
        for action in ["Cancel", "Close window", "checked"] {
            let (ctx, mut windows, mut rig) = flip_owner(vec![pair_of(12, 13)]);
            let snapshot = rig.snapshot.clone();
            windows.about = true;
            windows.notices.push("owned unrelated notice".into());
            let request = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
            let target = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
            if action == "checked" {windows.cancel_flip_if_current(&target).unwrap();}
            else {assert!(click(&ctx, &mut windows, &mut rig, Role::Button, action).0.iter()
                .all(|request|matches!(request, Request::Notice(_))));}
            let pending = windows.flip_input_state();
            assert!(!pending.open && !pending.dirty && pending.pending_read && pending.identity.is_none());
            assert_eq!(windows.capture_flip_cancel_target(&target.identity), Err(InputRefusal::Unavailable));
            assert_eq!(windows.cancel_flip_if_current(&target), Err(InputRefusal::Unavailable));
            assert!(windows.flip_input_state().pending_read);
            assert!(windows.about);
            assert_eq!(rig.snapshot, snapshot);
            assert_eq!(complete_flip_read(&mut windows, request,
                FlipReadAnswer::Stored(Some(br#"[{"uuid1":12,"uuid2":13}]"#.to_vec()))), FlipOpenResult::Opened);
            assert!(windows.flip_input_state().open && !windows.flip_input_state().pending_read);
            assert_eq!(windows.cancel_flip_if_current(&target), Err(InputRefusal::StaleInput));
            let request = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
            windows.forget_document();
            assert_eq!(complete_flip_read(&mut windows, request, FlipReadAnswer::Stored(None)),
                FlipOpenResult::Input(InputRefusal::StaleInput));
            assert!(!windows.flip_input_state().open && !windows.flip_input_state().pending_read);
        }
    }

    #[test]
    fn flip_cancel_failed_malformed_and_non_inx_native_owners_are_eligible() {
        for kind in ["failed", "malformed", "non_inx"] {
            let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
            let old = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
            if kind == "non_inx" {rig.snapshot["documentFormat"] = json!("live2d.cmo3");}
            let request = native_flip_open(&ctx, &mut windows, &mut rig);
            if let Some(request) = request {
                let answer = if kind == "failed" {FlipReadAnswer::Failed("The endpoint sent no response".into())}
                    else {FlipReadAnswer::Stored(Some(b"not JSON".to_vec()))};
                assert_eq!(complete_flip_read(&mut windows, request, answer), FlipOpenResult::Opened);
            }
            let state = windows.flip_input_state();
            assert!(state.open && !state.dirty && state.identity.is_some());
            assert_eq!(windows.check_flip_cancel_target(&old), Err(InputRefusal::StaleInput));
            let target = windows.capture_flip_cancel_target(state.identity.as_deref().unwrap()).unwrap();
            windows.cancel_flip_if_current(&target).unwrap();
            assert!(!windows.flip_input_state().open);
        }
    }

    #[test]
    fn flip_cancel_identity_failure_and_exhaustion_keep_native_cancel_available() {
        for exhausted in [false, true] {
            let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
            let target = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
            let view = windows.flip_view_identity().unwrap();
            let operations = [FlipOperation::Open, FlipOperation::Read {offset:0,max_bytes:1},
                FlipOperation::Edit(FlipEdit::Pair), FlipOperation::Save];
            let captures:Vec<_> = operations.iter().map(|operation|windows.capture_flip_operation(&view,operation.clone()).unwrap()).collect();
            if exhausted {windows.flip_epochs.exhaust_for_test();} else {windows.flip_epochs.fail_instance_for_test();}
            let state = windows.flip_input_state();
            assert!(state.open && state.identity.is_none());
            assert_eq!(windows.check_flip_cancel_target(&target), Err(InputRefusal::IdentityUnavailable));
            assert!(windows.flip_view_identity().is_none());
            for (operation,capture) in operations.into_iter().zip(captures) {
                assert_eq!(windows.check_flip_view(&capture.view),Err(InputRefusal::IdentityUnavailable));
                assert!(matches!(windows.capture_flip_operation(&view,operation),Err(InputRefusal::IdentityUnavailable)));
            }
            assert!(click(&ctx, &mut windows, &mut rig, Role::Button, "Cancel").0.is_empty());
            assert!(!windows.flip_input_state().open);
        }
    }

    #[test]
    fn flip_cancel_reopening_separates_real_text_undo_and_ime_view_memory() {
        let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
        flip_text(&ctx, &mut windows, &mut rig, "Part 1", "old private pattern");
        let old = windows.capture_flip_cancel_target(&flip_identity(&windows)).unwrap();
        let request = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
        assert_eq!(complete_flip_read(&mut windows, request, FlipReadAnswer::Stored(None)), FlipOpenResult::Opened);
        assert_eq!(windows.check_flip_cancel_target(&old), Err(InputRefusal::StaleInput));
        flip_focus(&ctx, &mut windows, &mut rig, "Part 1");
        frame(&ctx, &mut windows, &mut rig, vec![key(egui::Key::Z, true, false)]);
        assert_eq!(windows.flip.as_ref().unwrap().fields.left, "");
        frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Ime(egui::ImeEvent::Enabled),
            egui::Event::Ime(egui::ImeEvent::Preedit("old composition".into()))]);
        let request = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
        assert_eq!(complete_flip_read(&mut windows, request, FlipReadAnswer::Stored(None)), FlipOpenResult::Opened);
        flip_text(&ctx, &mut windows, &mut rig, "Part 1", "new");
        frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Ime(egui::ImeEvent::Preedit(String::new())),
            egui::Event::Ime(egui::ImeEvent::Disabled)]);
        assert_eq!(windows.flip.as_ref().unwrap().fields.left, "new");
        assert!(!windows.has_document_draft());
    }

    #[test]
    fn the_flip_window_reads_the_document_with_extdata_get_and_saves_with_extdata_set() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.started = true;
        let tr = |msgid: &str| msgid.to_owned();

        // Opening asks the session for the stored pairs and shows nothing until they arrive.
        let requests = {
            let mut env = flip_env(&ctx, &mut rig, &tr);
            windows.open_flip(&mut env);
            env.out
        };
        let request = flip_read_request(requests);
        assert_eq!(&request.document, &ObjectDiscardDocument {revision:3, path:None});
        assert!(windows.flip.is_none());
        assert_eq!(complete_flip_read(&mut windows, request,
            FlipReadAnswer::Stored(Some(br#"[{"uuid1":12,"uuid2":13}]"#.to_vec()))), FlipOpenResult::Opened);
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, [pair_of(12, 13)]);
        assert_eq!(windows.flip.as_ref().unwrap().fields.message, "Read from the document.");

        // Pair more by name, then Save sends the whole list to the document.
        windows.flip.as_mut().unwrap().fields.pairs.clear();
        windows.flip.as_mut().unwrap().fields.left = "_L".to_owned();
        windows.flip.as_mut().unwrap().fields.right = "_R".to_owned();
        click(&ctx, &mut windows, &mut rig, Role::Button, "Pair");
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, [pair_of(12, 13)]);
        assert_eq!(windows.flip.as_ref().unwrap().fields.message, "1 pairs added");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Save");
        let Request::FlipSave(request) = only(requests) else {panic!("typed Flip Save request expected")};
        assert_eq!(request.payload(), Some(br#"[{"uuid1":12,"uuid2":13}]"#.as_slice()));
        assert!(windows.flip.is_some(), "only a confirmed correlated write may release the owner");
        let before = request.document().clone();
        let mut after = before.clone();
        after.revision += 1;
        let receipt = request.completed(before, after.clone(), FlipWriteAnswer::Saved {changed:true});
        assert_eq!(windows.finish_flip_save(receipt, &after, true), FlipSaveResult::Saved);
        assert!(windows.flip.is_none());
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(requests.is_empty(), "{requests:?}");

        windows.install_flip(vec![pair_of(12,13)], Vec::new(), String::new());
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        let request = windows.begin_flip_save(&rig.snapshot, None).unwrap();
        let before = request.document().clone();
        let receipt = request.completed(before.clone(), before.clone(), FlipWriteAnswer::Refused("base64 payload is too large".into()));
        assert_eq!(windows.finish_flip_save(receipt, &before, true), FlipSaveResult::Refused);
        assert!(windows.flip.is_some());
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert_eq!(only(requests), Request::Notice("Flip pairs were not saved: base64 payload is too large".to_owned()));
        let request = windows.begin_flip_save(&rig.snapshot, None).unwrap();
        let receipt = request.completed(before.clone(), before.clone(), FlipWriteAnswer::Unknown);
        assert_eq!(windows.finish_flip_save(receipt, &before, true), FlipSaveResult::Unknown);
        assert!(windows.flip.is_some());
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert_eq!(only(requests), Request::Notice("Flip pair saving could not be confirmed; the current inputs were kept.".to_owned()));
    }

    #[test]
    fn flip_save_normalizes_only_the_proposed_payload_and_keeps_raw_inputs_until_confirmation() {
        let (ctx, mut windows, mut rig) = flip_owner(Vec::new());
        click(&ctx, &mut windows, &mut rig, Role::Button, "Eye_L (Node)");
        flip_text(&ctx, &mut windows, &mut rig, "Part 1", "_L");
        flip_text(&ctx, &mut windows, &mut rig, "Part 2", "_R");
        click(&ctx, &mut windows, &mut rig, Role::Button, "Pair");
        click(&ctx, &mut windows, &mut rig, Role::Button, "Use selected node as Part 2 of row 1");
        let raw = vec![FlipPair {parts:[None, Some(12)]}];
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, raw);
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Save");
        let Request::FlipSave(request) = only(requests) else {panic!("typed Flip Save request expected")};
        assert_eq!(request.payload(), Some(br#"[{"uuid1":12,"uuid2":4294967295}]"#.as_slice()));
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, raw, "normalization must not rewrite retained input");
        let document = request.document().clone();
        let receipt = request.completed(document.clone(), document.clone(), FlipWriteAnswer::Refused("owned refusal".into()));
        assert_eq!(windows.finish_flip_save(receipt, &document, true), FlipSaveResult::Refused);
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, raw);

        windows.flip.as_mut().unwrap().fields.pairs = vec![FlipPair {parts:[None, None]}];
        let request = windows.begin_flip_save(&rig.snapshot, None).unwrap();
        assert_eq!(request.payload(), None, "a normalized empty proposal removes the key");
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, [FlipPair {parts:[None, None]}]);
    }

    #[test]
    fn flip_save_correlated_receipts_keep_inputs_after_refusal_unknown_or_a_moved_basis() {
        for case in ["refused", "unknown", "old_prewrite", "wrong_revision", "changed_path", "moved_document",
            "moved_owner", "disposal_blocked", "saved"] {
            let (_ctx, mut windows, rig) = flip_owner(vec![pair_of(12,13)]);
            windows.flip.as_mut().unwrap().fields.left = "retained pattern".into();
            let old = flip_identity(&windows);
            let request = windows.begin_flip_save(&rig.snapshot, None).unwrap();
            assert_ne!(flip_identity(&windows), old, "Save itself retires old captures: {case}");
            let mut before = request.document().clone();
            let mut after = before.clone();
            after.revision += 1;
            let answer = match case {
                "refused" => FlipWriteAnswer::Refused("owned refusal".into()),
                "unknown" => FlipWriteAnswer::Unknown,
                _ => FlipWriteAnswer::Saved {changed:true},
            };
            match case {
                "old_prewrite" => before.revision += 1,
                "wrong_revision" => after.revision += 1,
                "changed_path" => after.path = Some("another.inx".into()),
                "moved_owner" => {windows.flip.as_mut().unwrap().edit(FlipEdit::ReplaceText {
                    field:FlipTextField::LeftPattern, text:"newer input".into()}, &mut windows.flip_epochs).unwrap();},
                _ => {},
            }
            let mut current = after.clone();
            if case == "moved_document" {current.revision += 1;}
            let receipt = request.completed(before, after, answer);
            let result = windows.finish_flip_save(receipt, &current, case != "disposal_blocked");
            let expected = match case {
                "refused" => FlipSaveResult::Refused,
                "unknown" | "old_prewrite" | "wrong_revision" | "changed_path" => FlipSaveResult::Unknown,
                "saved" => FlipSaveResult::Saved,
                _ => FlipSaveResult::SavedOwnerRetained,
            };
            assert_eq!(result, expected, "{case}");
            if case == "saved" {assert!(windows.flip.is_none());}
            else {
                let owner = windows.flip.as_ref().unwrap();
                assert_eq!(owner.fields.left, if case == "moved_owner" {"newer input"} else {"retained pattern"}, "{case}");
                assert_eq!(owner.fields.pairs, [pair_of(12,13)], "{case}");
            }
        }
    }

    #[test]
    fn flip_save_defensive_delayed_receipts_never_dispose_replaced_or_recreate_discarded_or_forgotten_owners() {
        for transition in ["replaced","discarded","forgotten"] {
            for answer in ["saved","refused","unknown"] {
                let (ctx,mut windows,mut rig)=flip_owner(vec![pair_of(12,13)]);
                let request=windows.begin_flip_save(&rig.snapshot,None).unwrap();
                let before=request.document().clone();
                let mut after=before.clone();
                if answer!="refused" {after.revision+=1;}
                match transition {
                    "replaced"=>{
                        let read=native_flip_open(&ctx,&mut windows,&mut rig).unwrap();
                        assert_eq!(complete_flip_read(&mut windows,read,FlipReadAnswer::Stored(Some(
                            br#"[{"uuid1":9,"uuid2":4294967295}]"#.to_vec()))),FlipOpenResult::Opened);
                        flip_text(&ctx,&mut windows,&mut rig,"Part 1","new replacement draft");
                    },
                    "discarded"=>{click(&ctx,&mut windows,&mut rig,Role::Button,"Cancel");},
                    _=>windows.forget_document(),
                }
                windows.about=true;
                let view=windows.flip_view_identity();
                let snapshot=rig.snapshot.clone();
                let owner=windows.flip.as_ref().map(|window|(window.input_view,window.fields.pairs.clone(),window.fields.left.clone(),
                    window.fields.message.clone(),window.nodes.clone()));
                let answer=match answer {"saved"=>FlipWriteAnswer::Saved {changed:true},
                    "refused"=>FlipWriteAnswer::Refused("owned refusal".into()),_=>FlipWriteAnswer::Unknown};
                let expected=match &answer {FlipWriteAnswer::Saved {..}=>FlipSaveResult::SavedOwnerRetained,
                    FlipWriteAnswer::Refused(_)=>FlipSaveResult::Refused,_=>FlipSaveResult::Unknown};
                let receipt=request.completed(before,after.clone(),answer);
                assert_eq!(windows.finish_flip_save(receipt,&after,true),expected,"{transition}");
                frame(&ctx,&mut windows,&mut rig,Vec::new());
                assert_eq!(windows.flip_view_identity(),view);
                assert_eq!(windows.flip.as_ref().map(|window|(window.input_view,window.fields.pairs.clone(),window.fields.left.clone(),
                    window.fields.message.clone(),window.nodes.clone())),owner);
                assert!(!windows.flip_input_state().pending_read);
                assert!(windows.about);
                assert_eq!(rig.snapshot,snapshot);
            }
        }
    }

    #[test]
    fn saving_no_pairs_removes_the_key_and_a_failed_read_says_so() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        windows.started = true;
        let tr = |msgid: &str| msgid.to_owned();
        let request = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
        assert_eq!(complete_flip_read(&mut windows, request, FlipReadAnswer::Stored(None)), FlipOpenResult::Opened);
        assert_eq!(windows.flip.as_ref().unwrap().fields.pairs, Vec::<FlipPair>::new());
        assert_eq!(windows.flip.as_ref().unwrap().fields.message, "The document has no flip pairs yet.");
        let (requests, _) = click(&ctx, &mut windows, &mut rig, Role::Button, "Save");
        let Request::FlipSave(request) = only(requests) else {panic!("typed Flip Save request expected")};
        assert_eq!(request.payload(), None);
        let before = request.document().clone();
        let receipt = request.completed(before.clone(), before.clone(), FlipWriteAnswer::Saved {changed:false});
        assert_eq!(windows.finish_flip_save(receipt, &before, true), FlipSaveResult::Saved);

        // The read failed: the window opens empty with the reason.
        windows.flip = None;
        let request = native_flip_open(&ctx, &mut windows, &mut rig).unwrap();
        assert_eq!(complete_flip_read(&mut windows, request,
            FlipReadAnswer::Failed("unrecognised data after the texture section".into())), FlipOpenResult::Opened);
        assert_eq!(
            windows.flip.as_ref().unwrap().fields.message,
            "The document's flip pairs could not be read: unrecognised data after the texture section"
        );

        // A document that is not INX cannot hold pairs and nothing is asked of the session.
        windows.flip = None;
        rig.snapshot["documentFormat"] = json!("live2d.can3");
        let requests = {
            let mut env = flip_env(&ctx, &mut rig, &tr);
            windows.open_flip(&mut env);
            env.out
        };
        assert!(requests.is_empty());
        assert_eq!(windows.flip.as_ref().unwrap().fields.message, "Flip pairs need an open INX document.");
    }

    #[test]
    fn look_settings_are_applied_to_the_context_once() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        rig.store.set("DarkMode", false).unwrap();
        let mut windows = Windows::new();
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(!ctx.style().visuals.dark_mode, "DarkMode=false selects the light theme");
        rig.store.set("DarkMode", true).unwrap();
        frame(&ctx, &mut windows, &mut rig, Vec::new());
        assert!(ctx.style().visuals.dark_mode);
        if Platform::current() != Platform::MacOs {
            rig.store.set("UIScale", 1.5).unwrap();
            frame(&ctx, &mut windows, &mut rig, Vec::new());
            // egui applies a requested zoom at the start of the next pass.
            frame(&ctx, &mut windows, &mut rig, Vec::new());
            assert_eq!(ctx.zoom_factor(), 1.5);
        }
    }

    #[test]
    fn clipboard_chords_reach_the_node_commands_through_egui_clipboard_events() {
        let ctx = context();
        let mut rig = Rig::new();
        rig.store.set("firstrun_complete", true).unwrap();
        rig.store.set("hasDoneQuickSetup", true).unwrap();
        let mut windows = Windows::new();
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Copy]);
        assert_eq!(requests, [Request::NodeCopy]);
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Cut]);
        assert_eq!(requests, [Request::NodeCut]);
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Paste("text".to_owned())]);
        assert_eq!(requests, [Request::NodePaste]);
        // Nothing is selected: copy and cut are refused, paste still works with a clipboard.
        rig.selected = None;
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Copy, egui::Event::Cut]);
        assert!(requests.is_empty());
        // A rebinding moves the command: Ctrl+C no longer copies.
        rig.shortcuts.clear("NodeCommand.CopyNode");
        rig.selected = Some(9);
        let (requests, _) = frame(&ctx, &mut windows, &mut rig, vec![egui::Event::Copy]);
        assert!(requests.is_empty());
        assert_eq!(
            key_press(&key(egui::Key::ArrowLeft, true, true), false),
            Some(Press { key: "Left", command: true, super_key: false, alt: false, shift: true, repeat: false })
        );
        assert_eq!(key_press(&egui::Event::Text("x".to_owned()), false), None);
        // MacSwapCmdCtrl only acts on macOS: there Cmd becomes Super and Control becomes the chord's Ctrl,
        // and the clipboard events, which the platform sends for Cmd, follow.
        let mac = cfg!(target_os = "macos");
        let cmd = egui::Modifiers { command: true, mac_cmd: mac, ctrl: !mac, ..Default::default() };
        let control = egui::Modifiers { ctrl: true, command: !mac, ..Default::default() };
        assert_eq!(chord_modifiers(cmd, false), (true, false));
        assert_eq!(chord_modifiers(cmd, true), if mac { (false, true) } else { (true, false) });
        assert_eq!(chord_modifiers(control, false), if mac { (false, true) } else { (true, false) });
        assert_eq!(chord_modifiers(control, true), (true, false));
        let chord = Chord::from_spec("Ctrl-N").unwrap();
        assert_eq!(chord_text(&chord, Platform::MacOs, false), "Cmd+N");
        assert_eq!(chord_text(&chord, Platform::MacOs, true), "Ctrl+N", "swapped, Ctrl is the Control key");
        assert_eq!(chord_text(&Chord::from_spec("Super-N").unwrap(), Platform::MacOs, true), "Cmd+N");
        assert_eq!(chord_text(&chord, Platform::Linux, true), "Ctrl+N");
        let copy = key_press(&egui::Event::Copy, true).unwrap();
        assert_eq!((copy.command, copy.super_key), if mac { (false, true) } else { (true, false) });
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }
}
