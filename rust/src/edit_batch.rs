//! `edit_batch`, `values_set`, `parameters_list` and `animations_list`: many edits in one undo step, many preview
//! values with one refresh, and the small ways to find a parameter or a clip.

use crate::api_error::{classify, ApiError};
use crate::caller::ReplyMode;
use crate::mcp::{closed_schema, tool, ModuleTool};
use crate::{
    bone_deform, checked_parameter_value, dirty, evaluation, find_parameter, mcp_discovery, native_range_value, nodes, parse_pair,
    HistoryState, Session,
};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

const MAX_EDITS: usize = 256;
const MAX_LABEL_CHARS: usize = 80;
const MAX_VALUES: usize = 1024;
const MAX_ROWS: u64 = 2000;
const DEFAULT_ROWS: u64 = 200;

pub(crate) const TOOLS: &[ModuleTool] = &[
    ModuleTool { name: "edit_batch", op: "edit.batch", effect: "document-edit", native: true, animation: true, pending_deform: false },
    ModuleTool { name: "values_set", op: "values.set", effect: "session-state", native: true, animation: true, pending_deform: false },
    ModuleTool { name: "parameters_list", op: "parameters.list", effect: "-", native: true, animation: true, pending_deform: true },
    ModuleTool { name: "animations_list", op: "animations.list", effect: "-", native: false, animation: false, pending_deform: true },
];

/// Edits that move through the history, that belong to a batch as a whole, or that only a person may apply for the
/// built-in coding agent: the editor sees the batch and not the edits in it.
const NOT_IN_A_BATCH: &[&str] =
    &["undo", "redo", "history_goto", "deform_continue", "edit_batch", "deformer_accept_recognition"];

/// The keys of `Session::snapshot`. An edit that answers with one describes the fork; the batch answers for the document.
const SNAPSHOT_KEYS: &[&str] = &[
    "animation", "animationClipboard", "bindingClipboard", "canRedo", "canUndo", "clipboard", "counts",
    "defaultFormLocked", "deformPending", "depthDraw", "documentFormat", "history", "model", "modified", "motion3",
    "motion3Library", "name", "nativePhysics", "nativePlayback", "nativePose", "omitted", "parameterClipboard",
    "partSplit", "physics", "playlist", "poseRevision", "previewDeformation", "projectPath", "randomPose", "revision",
    "scene", "values", "views",
];

/// Definitions of [`TOOLS`].
pub(crate) fn tools() -> Vec<Value> {
    vec![
        tool("edit_batch",
            "Run up to 256 document edits in order as one undo step, or none of them: when an edit fails, the document, \
             revision, history, clipboards and playback stay as they were, and the error names the edit. Use it for every \
             change that takes more than one call. Allowed are the tools whose effect is document-edit, without undo, redo, \
             history_goto, deform_continue and deformer_accept_recognition. Anywhere in the arguments of a later edit, \
             {\"$ref\": NAME, \"path\": POINTER} stands for a value from the result of the earlier edit whose as is NAME. \
             POINTER is a JSON Pointer to anything in that result, brief or full: /created/0/uuid after node_create, /uuid \
             after parameter_create. A brief reply lists in results, by index, only the edits that made something or have \
             an as; reply full lists all.",
            closed_schema(&[
                ("edits", json!({"type": "array", "minItems": 1, "maxItems": MAX_EDITS, "description": "The edits, run in order.",
                    "items": {"type": "object", "properties": {
                        "as": {"type": "string", "pattern": "^[A-Za-z][A-Za-z0-9_]{0,31}$",
                            "description": "A name of its own for this edit's result, for $ref in later edits."},
                        "tool": {"type": "string", "description": "Name of a tool that edits the document."},
                        "arguments": {"type": "object", "description": "The tool's arguments, without expectedRevision."},
                    }, "required": ["tool"], "additionalProperties": false}})),
                ("label", json!({"type": "string", "minLength": 1, "maxLength": MAX_LABEL_CHARS,
                    "description": "Name of the undo step in the history."})),
                ("dryRun", json!({"type": "boolean", "description": "Run the edits and return their results without keeping them."})),
            ], &["edits"])),
        tool("values_set",
            "Set up to 1024 preview values with one refresh. In an INP/INX document a key is a parameter's UUID or its name, \
             and a value is a number, or [x, y] for a 2D parameter. In a Live2D document a key is the parameter ID and a \
             value is a number. All are checked before any is set. A value outside the parameter's range is clamped, or wraps \
             when the parameter repeats; the answer has the values that were set. Not a document edit.",
            closed_schema(&[
                ("values", json!({"type": "object", "minProperties": 1, "maxProperties": MAX_VALUES,
                    "description": "Parameter UUID, name or Live2D ID to value, in the parameter's own unit.",
                    "additionalProperties": {"type": ["number", "array"], "items": {"type": "number"}, "minItems": 2, "maxItems": 2}})),
            ], &["values"])),
        tool("parameters_list",
            "List parameters without their keyforms: id, name, dimensions, min, max, default, current value and the number \
             of bindings. total counts every match.",
            closed_schema(&[
                ("filter", json!({"type": "string", "description": "Only parameters whose name or id contains this text, in any case."})),
                ("limit", json!({"type": "integer", "minimum": 1, "maximum": MAX_ROWS,
                    "description": "Most parameters to return, default 200."})),
            ], &[])),
        tool("animations_list",
            "List the animations (clips) of the INP/INX document: name, length in frames, fps and the number of lanes. \
             animation_sample reads one, animation_seek shows it. The scenes of a CAN3 are in live2d_animation_list.",
            closed_schema(&[], &[])),
    ]
}

pub(crate) fn dispatch(session: &mut Session, op: &str, request: &Value) -> Option<Result<Value, String>> {
    let result = match op {
        "edit.batch" => edit_batch(session, request),
        "values.set" => values_set(session, request),
        "parameters.list" => parameters_list(session, request),
        "animations.list" => Ok(animations_list(session)),
        _ => return None,
    };
    Some(result.map_err(|error| session.fail(error.code, error.message, error.details)))
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new("invalid_argument", message)
}

/// An optional argument; `null` counts as not given.
fn given<'a>(request: &'a Value, key: &str) -> Option<&'a Value> {
    request.get(key).filter(|value| !value.is_null())
}

struct Edit {
    name: Option<String>,
    tool: String,
    arguments: Value,
    /// The tool requires `expectedRevision`, which the batch supplies.
    takes_revision: bool,
    /// A later edit reads the result, so the whole one is needed too.
    referenced: bool,
}

/// What `error` means for the batch: which edit it was, and the edit's own code and details.
fn in_edit(index: usize, tool: &str, error: ApiError) -> ApiError {
    let tool = crate::mcp::echoed([tool]);
    ApiError::with_details(error.code, format!("edit {index} ({tool}): {}", error.message),
        json!({"index": index, "tool": tool, "code": error.code, "details": error.details}))
}

/// Calls `visit` for every `{"$ref": ..}` object in `value`.
fn references(value: &mut Value, visit: &mut dyn FnMut(&mut Value) -> Result<(), ApiError>) -> Result<(), ApiError> {
    match value {
        Value::Object(object) if object.contains_key("$ref") => visit(value),
        Value::Object(object) => object.values_mut().try_for_each(|value| references(value, visit)),
        Value::Array(items) => items.iter_mut().try_for_each(|value| references(value, visit)),
        _ => Ok(()),
    }
}

fn valid_name(name: &str) -> bool {
    name.len() <= 32
        && name.starts_with(|first: char| first.is_ascii_alphabetic())
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Reads one edit and checks all of it that can be checked before the edits ahead of it have run.
fn read_edit(item: &Value, earlier: &mut [Edit]) -> Result<Edit, ApiError> {
    let object = item.as_object().ok_or_else(|| invalid("an edit must be an object"))?;
    if let Some(key) = object.keys().find(|key| !matches!(key.as_str(), "as" | "tool" | "arguments")) {
        return Err(invalid(format!("unknown key {}: an edit has as, tool and arguments", crate::mcp::echoed([key.as_str()]))));
    }
    let tool = object.get("tool").and_then(Value::as_str).ok_or_else(|| invalid("tool must be a tool name"))?;
    let name = match given(item, "as") {
        None => None,
        Some(name) => {
            let name = name.as_str().filter(|name| valid_name(name))
                .ok_or_else(|| invalid("as must be a letter and up to 31 more letters, digits or _"))?;
            if earlier.iter().any(|edit| edit.name.as_deref() == Some(name)) {
                return Err(invalid(format!("as {name} is used twice")));
            }
            Some(name.to_owned())
        }
    };
    let definition = mcp_discovery::definition(tool)
        .ok_or_else(|| crate::mcp::declared_arguments(tool, &json!({})).expect_err("the tool is unknown"))?;
    let target = mcp_discovery::alias_target(tool).unwrap_or(tool);
    if mcp_discovery::effect(definition) != "document-edit" || crate::mcp::is_editor_tool(target)
        || NOT_IN_A_BATCH.contains(&target) {
        return Err(invalid("this tool is not a document edit that a batch can run"));
    }
    let mut arguments = given(item, "arguments").cloned().unwrap_or_else(|| json!({}));
    if arguments.get("expectedRevision").is_some() {
        return Err(invalid("give expectedRevision to edit_batch, not to an edit"));
    }
    let takes_revision = definition["inputSchema"]["required"].as_array()
        .is_some_and(|required| required.iter().any(|key| key == "expectedRevision"));
    if let Some(arguments) = arguments.as_object_mut().filter(|_| takes_revision) {
        arguments.insert("expectedRevision".into(), json!(0));
    }
    if !arguments.is_object() {
        return Err(classify(crate::api_error::ARGUMENTS_NOT_OBJECT.to_owned()));
    }
    crate::mcp::declared_arguments(tool, &arguments)?;
    references(&mut arguments, &mut |reference| {
        let known = reference.as_object().is_some_and(|object| object.keys().all(|key| key == "$ref" || key == "path"));
        if !known || !reference.get("path").is_none_or(Value::is_string) {
            return Err(invalid("a reference is an object with $ref and an optional path string"));
        }
        let source = earlier.iter_mut().find(|edit| edit.name.is_some() && edit.name.as_deref() == reference["$ref"].as_str())
            .ok_or_else(|| invalid("$ref must be the as of an earlier edit"))?;
        source.referenced = true;
        Ok(())
    })?;
    Ok(Edit { name, tool: tool.to_owned(), arguments, takes_revision, referenced: false })
}

/// Pointers to the first values in `value`, at most ten.
fn pointers(value: &Value, at: &str, found: &mut Vec<String>) {
    let mut each = |key: &str, value| pointers(value, &format!("{at}/{}", key.replace('~', "~0").replace('/', "~1")), found);
    match value {
        Value::Object(object) if !object.is_empty() => object.iter().for_each(|(key, value)| each(key, value)),
        Value::Array(items) if !items.is_empty() => items.iter().take(10).enumerate()
            .for_each(|(index, value)| each(&index.to_string(), value)),
        _ if found.len() < 10 => found.push(at.to_owned()),
        _ => {}
    }
}

/// Puts the values that `later` edits, the first of which is edit `next`, take from the result of `name` in their
/// place: from its `short` form, or else from the `full` one.
fn resolve(name: &str, short: &Value, full: &Value, later: &mut [Edit], next: usize) -> Result<(), ApiError> {
    for (offset, edit) in later.iter_mut().enumerate() {
        references(&mut edit.arguments, &mut |reference| {
            if reference["$ref"] == name {
                let path = reference["path"].as_str().unwrap_or_default();
                *reference = short.pointer(path).or_else(|| full.pointer(path)).cloned().ok_or_else(|| {
                    let mut known = Vec::new();
                    pointers(short, "", &mut known);
                    invalid(format!("the result of {name} has nothing at the path of this $ref; it has {}", known.join(", ")))
                })?;
            }
            Ok(())
        }).map_err(|error| in_edit(next + offset, &edit.tool, error))?;
    }
    Ok(())
}

/// What the edit itself says, without the state of the fork it ran on.
fn without_state(mut result: Value) -> Value {
    if let Some(object) = result.as_object_mut() {
        if object.contains_key("documentFormat") && object.contains_key("canUndo") {
            object.retain(|key, _| !SNAPSHOT_KEYS.contains(&key.as_str()));
        } else {
            object.remove("revision");
            object.remove("poseRevision");
        }
    }
    result
}

/// Whether two values are the same, `1` and `1.0` too.
fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b)),
        _ => a == b,
    }
}

/// Whether `result` only has what the edit was given, or is the short form of a node or parameter that was there
/// before it.
fn repeats(fork: &Session, arguments: &Value, result: &Value, edited: bool) -> bool {
    let given = |(key, value): (&String, &Value)| arguments.get(key).is_some_and(|given| equal(given, value));
    if result.is_null() || result.as_object().is_some_and(|result| result.iter().all(given)) {
        return true;
    }
    let known = |key: &str| result[key].as_u64().and_then(crate::valid_id);
    let before = &fork.history[fork.history_position - usize::from(edited)].model;
    match (known("uuid"), known("id")) {
        (Some(id), _) if result["childCount"].is_u64() => nodes::find_node(before, id).is_some(),
        (_, Some(id)) if result["dimensions"].is_u64() => find_parameter(before, id).is_some(),
        _ => false,
    }
}

fn run_edits(fork: &mut Session, mut edits: Vec<Edit>) -> Result<Vec<Value>, ApiError> {
    let brief = fork.caller.reply == ReplyMode::Brief;
    let mut results = Vec::with_capacity(edits.len());
    for index in 0..edits.len() {
        let (done, later) = edits.split_at_mut(index + 1);
        let edit = &mut done[index];
        if edit.takes_revision {
            edit.arguments["expectedRevision"] = json!(fork.revision);
        }
        if edit.referenced || !brief {
            edit.arguments["reply"] = json!("full");
        }
        let revision = fork.revision;
        let mut result = crate::mcp::run_tool(fork, &edit.tool, &edit.arguments)
            .and_then(|result| {
                while fork.deform_cursor.is_some() {
                    crate::mcp::run_tool(fork, "deform_continue", &json!({}))?;
                }
                Ok(result)
            })
            .map_err(|error| in_edit(index, &edit.tool, error))?;
        let edited = fork.revision != revision;
        if let Some(name) = edit.name.as_deref().filter(|_| edit.referenced) {
            let mut short = result.clone();
            fork.shorten(&mut short, edited);
            resolve(name, &short, &result, later, index + 1)?;
            if brief {
                result = short;
            }
        }
        let result = without_state(result);
        if brief && edit.name.is_none() && repeats(fork, &edit.arguments, &result, edited) {
            continue;
        }
        let mut row = json!({"index": index, "tool": edit.tool, "result": result});
        if let Some(name) = &edit.name {
            row["as"] = json!(name);
        }
        results.push(row);
    }
    Ok(results)
}

impl Session {
    /// A session with the same document, preview and clipboards, for edits that may be thrown away. Texture and
    /// native payloads are shared. Its history keeps the state before the newest edit, which a brief answer compares
    /// with. What no edit changes and is no use in two places moves into the fork, and `on_fork` brings it back: the
    /// attached model, the pictures of DepthDraw and the speech jobs, which own threads.
    fn fork_for_batch(&mut self) -> Self {
        let state = &self.history[self.history_position];
        Session {
            document: self.document.clone(),
            native_playback: self.native_playback.fork(),
            motion_sync: std::mem::take(&mut self.motion_sync),
            native_attachment_id: self.native_attachment_id,
            runtime_values: self.runtime_values.clone(),
            native_runtime_values: self.native_runtime_values.clone(),
            native_motions: self.native_motions.clone(),
            native_motion_preview: self.native_motion_preview.clone(),
            native_pose: self.native_pose.clone(),
            native_physics: self.native_physics.clone(),
            physics_runtime: self.physics_runtime.clone(),
            physics_output: self.physics_output.clone(),
            animation_preview: self.animation_preview.clone(),
            gpu_probe: self.gpu_probe,
            scene_ambient: self.scene_ambient,
            config_dir: self.config_dir.clone(),
            history: VecDeque::from([HistoryState {
                model: self.document.model.clone(),
                sections: state.sections.clone(),
                payloads: state.payloads.clone(),
                label: String::new(),
                client: String::new(),
                split_applications: state.split_applications.carried_into(&self.document.model),
            }]),
            history_limit: 2,
            default_form_locked: self.default_form_locked,
            views: self.views.clone(),
            active_view: self.active_view,
            views_synchronized: self.views_synchronized,
            file_path: self.file_path.clone(),
            clipboard: self.clipboard.clone(),
            clipboard_sections: self.clipboard_sections.clone(),
            animation_clipboard: self.animation_clipboard.clone(),
            parameter_clipboard: self.parameter_clipboard.clone(),
            binding_clipboard: self.binding_clipboard.clone(),
            recording: self.recording.clone(),
            mesh_clipboard: self.mesh_clipboard.clone(),
            revision: self.revision,
            preview_deformation: self.preview_deformation.clone(),
            depth_draw: std::mem::take(&mut self.depth_draw),
            local_illustration: self.local_illustration,
            caller: self.caller.clone(),
            ..Session::new()
        }
    }

    /// Runs `run` on a fork, which is returned with the answer. This session is as it was, also after a panic.
    fn on_fork<T>(&mut self, run: impl FnOnce(&mut Session) -> Result<T, ApiError>) -> Result<(Session, T), ApiError> {
        let mut fork = self.fork_for_batch();
        let outcome = catch_unwind(AssertUnwindSafe(|| run(&mut fork)));
        self.native_playback.model = fork.native_playback.model.take();
        self.motion_sync = std::mem::take(&mut fork.motion_sync);
        self.depth_draw = std::mem::take(&mut fork.depth_draw);
        Ok((fork, outcome.unwrap_or_else(|panic| resume_unwind(panic))?))
    }

    /// Takes over what the edits of a batch left in `fork`, as one undo step when the document changed.
    fn adopt_batch(&mut self, mut fork: Session, label: Option<&str>) {
        let candidate = fork.document.model.take();
        let changed = candidate != self.document.model
            || fork.document.inx_sections() != self.document.inx_sections()
            || fork.document.native_payloads() != self.document.native_payloads();
        // `rig_apply_deform` can set the values it is given without a change of the document.
        let posed = fork.runtime_values != self.runtime_values;
        self.runtime_values = fork.runtime_values;
        self.native_runtime_values = fork.native_runtime_values;
        self.native_motions = fork.native_motions;
        self.views = fork.views;
        self.clipboard = fork.clipboard;
        self.clipboard_sections = fork.clipboard_sections;
        self.animation_clipboard = fork.animation_clipboard;
        self.parameter_clipboard = fork.parameter_clipboard;
        self.binding_clipboard = fork.binding_clipboard;
        self.mesh_clipboard = fork.mesh_clipboard;
        self.recording = fork.recording;
        if changed {
            fork.document.model = self.document.model.take();
            self.document = fork.document;
            let op = std::mem::take(&mut self.history_op);
            self.history_op = label.map_or_else(|| op.clone(), |label| format!("{op}: {label}"));
            self.install_model(candidate);
            self.history_op = op;
        } else if posed {
            self.animation_preview = None;
            self.reset_physics();
        }
        if changed || posed {
            self.preview_deformation = fork.preview_deformation;
        }
    }
}

fn edit_batch(session: &mut Session, request: &Value) -> Result<Value, ApiError> {
    let items = request["edits"].as_array().filter(|items| (1..=MAX_EDITS).contains(&items.len()))
        .ok_or_else(|| invalid(format!("edits must be an array of 1 to {MAX_EDITS} edits")))?;
    let label = given(request, "label")
        .map(|label| label.as_str().filter(|label| (1..=MAX_LABEL_CHARS).contains(&label.chars().count()))
            .ok_or_else(|| invalid(format!("label must be a text of 1 to {MAX_LABEL_CHARS} characters"))))
        .transpose()?;
    let dry_run = given(request, "dryRun").map_or(Ok(false), |dry| dry.as_bool().ok_or_else(|| invalid("dryRun must be a boolean")))?;
    let mut edits = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let edit = read_edit(item, &mut edits)
            .map_err(|error| in_edit(index, item["tool"].as_str().unwrap_or("no tool"), error))?;
        edits.push(edit);
    }
    let count = edits.len();
    let (fork, results) = session.on_fork(|fork| run_edits(fork, edits))?;
    if !dry_run {
        session.adopt_batch(fork, label);
    }
    Ok(json!({"committed": !dry_run, "edits": count, "revision": session.revision, "poseRevision": session.pose_revision, "results": results}))
}

/// The parameters of an INX model in tree order, without the groups.
fn leaf_parameters(model: &Value) -> Vec<&Value> {
    fn collect<'a>(items: &'a Value, out: &mut Vec<&'a Value>) {
        for item in items.as_array().into_iter().flatten() {
            if item.get("groupUUID").is_none() {
                out.push(item);
            }
            collect(&item["children"], out);
        }
    }
    let mut out = Vec::new();
    collect(&model["param"], &mut out);
    out
}

/// The parameters of the active or attached Live2D model.
fn native_parameters(session: &Session) -> Result<&Vec<Value>, ApiError> {
    session.native_model_source().and_then(|source| source["parameters"].as_array())
        .ok_or_else(|| ApiError::new("no_document", "attach a model to the CAN3 first"))
}

fn unknown_parameter<'a>(name: &str, known: impl Iterator<Item = &'a str>) -> ApiError {
    ApiError::new("not_found", format!("parameter {} was not found; the document has {}", crate::mcp::echoed([name]),
        crate::mcp::known_names(name, known)))
}

fn values_set(session: &mut Session, request: &Value) -> Result<Value, ApiError> {
    let input = request["values"].as_object().filter(|values| (1..=MAX_VALUES).contains(&values.len()))
        .ok_or_else(|| invalid(format!("values must be an object with 1 to {MAX_VALUES} parameters")))?;
    let set = if session.document.is_inx() { set_inx_values(session, input)? } else { set_native_values(session, input)? };
    Ok(json!({"revision": session.revision, "poseRevision": session.pose_revision, "values": set}))
}

/// The parameters whose pose preview has to be computed: a rig keeps the one of the last parameter that drives it.
fn rig_drivers(model: &Value, values: &BTreeMap<u32, [f64; 2]>) -> Result<BTreeSet<u32>, String> {
    let mut drivers = BTreeSet::new();
    for rig in dirty::rig_ids(model) {
        for id in values.keys().rev() {
            if bone_deform::parameter_drives_rig(model, rig, *id)? {
                drivers.insert(*id);
                break;
            }
        }
    }
    Ok(drivers)
}

fn set_inx_values(session: &mut Session, input: &Map<String, Value>) -> Result<Value, ApiError> {
    let model = &session.document.model;
    let mut by_id = BTreeMap::new();
    let mut by_name: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    for parameter in leaf_parameters(model) {
        let Some(id) = parameter["uuid"].as_u64().and_then(crate::valid_id) else { continue };
        by_id.insert(id, parameter);
        by_name.entry(parameter["name"].as_str().unwrap_or_default()).or_default().push(id);
    }
    let mut values = BTreeMap::new();
    for (key, value) in input {
        let shown = crate::mcp::echoed([key.as_str()]);
        let id = match (key.parse().ok().filter(|id| by_id.contains_key(id)), by_name.get(key.as_str()).map(Vec::as_slice)) {
            (Some(id), _) | (None, Some(&[id])) => id,
            (None, Some(ids)) => return Err(ApiError::with_details("invalid_argument",
                format!("{} parameters are named {shown}: use a UUID", ids.len()), json!({"uuids": ids}))),
            (None, None) => return Err(unknown_parameter(key, by_name.keys().copied())),
        };
        let parameter = by_id[&id];
        let pair = parameter["is_vec2"] == true;
        let mut value = if pair {
            parse_pair(value, "value").map_err(|_| invalid(format!("the value of {shown} must be [x, y]")))?
        } else {
            [value.as_f64().ok_or_else(|| invalid(format!("the value of {shown} must be a number")))?, 0.0]
        };
        let limit = |key: &str, default| parse_pair(&parameter[key], key).unwrap_or(default);
        let (min, max) = (limit("min", [0.0; 2]), limit("max", [1.0; 2]));
        for axis in 0..2 {
            if axis == 1 || !evaluation::parameter_repeats(parameter) {
                value[axis] = value[axis].max(min[axis]).min(max[axis]);
            }
        }
        let value = checked_parameter_value(model, id, value).map_err(classify)?;
        if values.insert(id, value).is_some() {
            return Err(invalid(format!("parameter {id} is given twice")));
        }
    }
    let answer = values.iter()
        .map(|(id, value)| (id.to_string(), if by_id[id]["is_vec2"] == true { json!(value) } else { json!(value[0]) }))
        .collect();
    let before = (session.runtime_values.clone(), session.preview_deformation.clone());
    session.runtime_values.extend(&values);
    let refreshed = rig_drivers(&session.document.model, &values)
        .and_then(|drivers| drivers.into_iter().try_for_each(|id| session.refresh_pose_preview(id)));
    if let Err(error) = refreshed {
        (session.runtime_values, session.preview_deformation) = before;
        return Err(classify(error));
    }
    session.physics_output = None;
    session.animation_preview = None;
    if let Some(recording) = &mut session.recording {
        let frame = recording.frame();
        recording.samples.extend(values.iter().map(|(id, value)| (*id, frame, *value)));
    }
    Ok(Value::Object(answer))
}

fn set_native_values(session: &mut Session, input: &Map<String, Value>) -> Result<Value, ApiError> {
    let parameters = native_parameters(session)?;
    let mut values = BTreeMap::new();
    for (key, value) in input {
        let shown = crate::mcp::echoed([key.as_str()]);
        let parameter = parameters.iter().find(|parameter| parameter["id"] == key.as_str())
            .ok_or_else(|| unknown_parameter(key, parameters.iter().filter_map(|parameter| parameter["id"].as_str())))?;
        let value = value.as_f64().ok_or_else(|| invalid(format!("the value of {shown} must be a number")))?;
        let (Some(minimum), Some(maximum)) = (parameter["minimum"].as_f64(), parameter["maximum"].as_f64()) else {
            return Err(ApiError::new("operation_failed", format!("parameter {shown} has no range")));
        };
        values.insert(key.clone(), native_range_value(value, minimum, maximum, parameter["repeat"] == true));
    }
    let answer = json!(values);
    session.native_runtime_values.extend(values);
    session.native_motion_preview = None;
    session.native_playback.reset_animation();
    if let Some(physics) = &mut session.native_physics {
        physics.rewind();
    }
    Ok(answer)
}

fn animations_list(session: &Session) -> Value {
    let items: Vec<Value> = session.document.model["animations"].as_object().into_iter().flatten().map(|(name, clip)| {
        json!({"name": name, "length": clip["length"], "lanes": clip["lanes"].as_array().map_or(0, Vec::len),
            "fps": clip["timestep"].as_f64().filter(|step| *step > 0.0).map(|step| (1000.0 / step).round() / 1000.0)})
    }).collect();
    json!({"items": items, "total": items.len()})
}

fn parameters_list(session: &Session, request: &Value) -> Result<Value, ApiError> {
    let filter = given(request, "filter").map_or(Ok(""), |filter| filter.as_str().ok_or_else(|| invalid("filter must be a text")))?
        .to_lowercase();
    let limit = given(request, "limit").map_or(Some(DEFAULT_ROWS), Value::as_u64).filter(|limit| (1..=MAX_ROWS).contains(limit))
        .ok_or_else(|| invalid(format!("limit must be 1 to {MAX_ROWS}")))? as usize;
    let mut items = Vec::new();
    let mut total = 0;
    let mut add = |id: String, name: &Value, row: &dyn Fn() -> Value| {
        if id.to_lowercase().contains(&filter) || name.as_str().is_some_and(|name| name.to_lowercase().contains(&filter)) {
            total += 1;
            if items.len() < limit {
                items.push(row());
            }
        }
    };
    if session.document.is_inx() {
        for parameter in leaf_parameters(&session.document.model) {
            add(parameter["uuid"].to_string(), &parameter["name"], &|| session.parameter_row(parameter));
        }
    } else {
        let source = session.native_model_source().unwrap_or(&Value::Null);
        // Objects with a keyform axis or a morph target of the parameter.
        let mut bindings: BTreeMap<&str, usize> = BTreeMap::new();
        for object in source["sources"].as_array().into_iter().flatten() {
            let axes = object["grid"]["axes"].as_array().into_iter().flatten();
            let morphs = object["morphTargets"]["targets"].as_array().into_iter().flatten();
            for guid in axes.chain(morphs).filter_map(|entry| entry["parameterGuid"].as_str()).collect::<HashSet<_>>() {
                *bindings.entry(guid).or_default() += 1;
            }
        }
        let values = session.effective_native_playback_values().map_err(classify)?;
        for parameter in native_parameters(session)? {
            let id = parameter["id"].as_str().unwrap_or_default();
            add(id.to_owned(), &parameter["name"], &|| {
                json!({"id": id, "name": parameter["name"], "dimensions": 1, "min": [parameter["minimum"]],
                    "max": [parameter["maximum"]], "default": [parameter["default"]], "value": [values.get(id)],
                    "bindings": parameter["guid"].as_str().and_then(|guid| bindings.get(guid)).unwrap_or(&0)})
            });
        }
    }
    Ok(json!({"items": items, "total": total}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(session: &mut Session, request: Value) -> ApiError {
        let response = session.handle_request(&request);
        assert_eq!(response["succeeded"], false, "{response}");
        session.failure(response["message"].as_str().unwrap().to_owned())
    }

    #[test]
    fn a_failed_edit_passes_on_its_code_and_says_which_edit_it_was() {
        let mut session = Session::new();
        session.handle_request(&json!({"op": "node.create", "className": "Node"}));
        let rename = |id: u32| json!({"tool": "node_rename", "arguments": {"id": id, "name": format!("N{id}")}});
        let error = refusal(&mut session, json!({"op": "edit.batch", "edits": [rename(2), rename(9)]}));
        assert_eq!((error.code, error.message.as_str()), ("not_found", "edit 1 (node_rename): node 9 was not found"));
        assert_eq!(error.details, json!({"index": 1, "tool": "node_rename", "code": "not_found", "details": {}}));
        for (edit, code) in [
            (json!({"tool": "no_such_tool"}), "unknown_tool"),
            (json!({"tool": "undo"}), "invalid_argument"),
            (json!({"tool": "node_rename", "arguments": {"id": 1}}), "invalid_argument"),
            (json!({"tool": "node_rename", "arguments": {"id": 1, "name": {"$ref": "none"}}}), "invalid_argument"),
        ] {
            assert_eq!(refusal(&mut session, json!({"op": "edit.batch", "edits": [edit]})).code, code, "{edit}");
        }
        assert_eq!(refusal(&mut session, json!({"op": "values.set", "values": {"9": 1}})).code, "not_found");
        assert_eq!(refusal(&mut session, json!({"op": "values.set", "values": {}, "expectedRevision": 9})).code, "revision_conflict");
    }

    #[test]
    fn a_rig_is_refreshed_once_for_all_its_parameters() {
        let bone = |id: u32| json!({"uuid": id, "type": "DepthBone"});
        let parameter = |id: u32, bones: &[u32]| json!({"uuid": id, "bindings": bones.iter()
            .map(|bone| json!({"node": bone, "param_name": "transform.t.x"})).collect::<Vec<_>>()});
        let model = json!({
            "nodes": {"uuid": 1, "type": "Node", "children": [
                {"uuid": 2, "type": "DepthRigRoot", "children": [bone(3)]}, {"uuid": 4, "type": "DepthRigRoot", "children": [bone(5)]}]},
            "param": [parameter(10, &[3, 5]), parameter(11, &[3]), parameter(12, &[3]), parameter(13, &[])],
        });
        let drivers = |ids: &[u32]| rig_drivers(&model, &ids.iter().map(|id| (*id, [0.0; 2])).collect()).unwrap();
        assert_eq!(drivers(&[10, 11, 12, 13]), BTreeSet::from([10, 12]));
        assert_eq!(drivers(&[11, 13]), BTreeSet::from([11]));
    }

    #[test]
    fn a_panic_on_the_fork_leaves_the_session_with_its_playback_and_jobs() {
        let mut session = Session::new();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/physics3-editor.cmo3");
        for request in [
            json!({"op": "live2d.animation.create", "name": "Clip", "fps": 30, "durationFrames": 60, "expectedRevision": 0}),
            json!({"op": "live2d.animation.resource.add", "modelPath": path, "expectedRevision": 1}),
        ] {
            let response = session.handle_request(&request);
            assert_eq!(response["succeeded"], true, "{}", response["message"]);
            if let Some(guid) = response["result"].get("resourceGuid") {
                session.handle_request(&json!({"op": "live2d.model.attach", "path": path, "resourceGuid": guid}));
            }
        }
        assert!(session.native_playback.model.is_some());
        let before = session.snapshot();
        let panicked = catch_unwind(AssertUnwindSafe(|| session.on_fork(|fork| -> Result<(), ApiError> {
            assert!(fork.native_playback.model.is_some());
            fork.document.model = Value::Null;
            panic!("an edit failed")
        }).is_ok()));
        assert!(panicked.is_err());
        assert_eq!(session.snapshot(), before);
    }
}
