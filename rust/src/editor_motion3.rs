//! The Live2D Motion3 panel (port of `panels/rustcore_motion3.d`): import, list, select, export, reload,
//! curve and point drafts, parameter bindings, sample / pose readouts and the preview transport, all over the
//! `motion3.*` session operations.
//!
//! Drafts follow D's rules: an edit is held in the panel until Apply; a draft is a conflict when the document's
//! motion (or bindings) no longer equal what the draft was loaded from, and then it can only be reloaded or
//! discarded. While a draft is open, switching motions, exporting and replacing the document are refused
//! (`has_draft`). A native CMO3 holds its clips in the session only (`motion3Library`): those get the import,
//! export and transport controls but no point or binding editing, as in D.

use crate::editor_input_epoch::{InputEpoch, InputEpochs, InputRefusal};
use crate::editor_number_input::NumberInput;
use eframe::egui;
use serde_json::{json, Value};
use soul2d_core::editor_controller::{EditorController, Motion3InputAction};

// ------------------------------------------------------------------------------------------ pure helpers

/// One logical point of a curve: the flat `Segments` array decoded as D's `curvePoints` does.
#[derive(Clone, Debug, PartialEq)]
pub struct PointInfo {
    pub index: usize,
    pub time: f64,
    pub value: f64,
    pub kind: String,
}

pub fn curves(motion: &Value) -> &[Value] {
    motion["Curves"].as_array().map_or(&[], Vec::as_slice)
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

/// Logical points of curve `curve`: the initial point, then per segment a linear / stepped / inverse-stepped
/// endpoint (tags 0, 2, 3) or two Bezier controls and an endpoint (tag 1).
pub fn curve_points(motion: &Value, curve: usize) -> Result<Vec<PointInfo>, String> {
    let curve = curves(motion).get(curve).ok_or("Motion3 curve index is out of range")?;
    let flat = curve["Segments"].as_array().ok_or("Motion3 curve segments are malformed")?;
    if flat.len() < 2 {
        return Err("Motion3 curve has no initial point".into());
    }
    let mut points = Vec::new();
    let mut add = |time_at: usize, value_at: usize, kind: String| -> Result<(), String> {
        let time = flat.get(time_at).and_then(number);
        let value = flat.get(value_at).and_then(number);
        let (Some(time), Some(value)) = (time, value) else {
            return Err("Motion3 point is truncated or nonnumeric".into());
        };
        points.push(PointInfo { index: points.len(), time, value, kind });
        Ok(())
    };
    add(0, 1, "Initial point".into())?;
    let (mut at, mut segment) = (2, 0);
    while at < flat.len() {
        let tag = number(&flat[at]).ok_or("Motion3 segment tag is not numeric")?;
        let prefix = format!("Segment {segment}: ");
        if tag == 0.0 {
            add(at + 1, at + 2, format!("{prefix}Linear endpoint"))?;
            at += 3;
        } else if tag == 1.0 {
            add(at + 1, at + 2, format!("{prefix}Bezier control 1"))?;
            add(at + 3, at + 4, format!("{prefix}Bezier control 2"))?;
            add(at + 5, at + 6, format!("{prefix}Bezier endpoint"))?;
            at += 7;
        } else if tag == 2.0 {
            add(at + 1, at + 2, format!("{prefix}Stepped endpoint"))?;
            at += 3;
        } else if tag == 3.0 {
            add(at + 1, at + 2, format!("{prefix}Inverse-stepped endpoint"))?;
            at += 3;
        } else {
            return Err("Motion3 segment type is unsupported".into());
        }
        segment += 1;
    }
    Ok(points)
}

/// D `effectiveClipEnd`: the larger of the metadata duration and every curve's last point time.
pub fn effective_clip_end(motion: &Value) -> f64 {
    let mut end = number(&motion["Meta"]["Duration"]).unwrap_or(0.0);
    for index in 0..curves(motion).len() {
        if let Some(last) = curve_points(motion, index).ok().and_then(|points| points.last().map(|p| p.time)) {
            end = end.max(last);
        }
    }
    end
}

fn live2d_registry<'a>(snapshot: &'a Value, key: &str) -> Option<&'a Value> {
    snapshot["model"]["live2d"].get(key).filter(|value| value.is_object())
}

/// `true` for a native CMO3 document, whose clips live in the session only.
pub fn is_native(snapshot: &Value) -> bool {
    snapshot.get("motion3Library").is_some_and(Value::is_object)
}

pub fn motion_names(snapshot: &Value) -> Vec<String> {
    let registry = if is_native(snapshot) { snapshot.get("motion3Library") } else { live2d_registry(snapshot, "motions") };
    let mut names: Vec<String> = registry.and_then(Value::as_object).map(|o| o.keys().cloned().collect()).unwrap_or_default();
    names.sort();
    names
}

/// The document's current copy of a motion.
pub fn stored_motion<'a>(snapshot: &'a Value, name: &str) -> Option<&'a Value> {
    let registry = if is_native(snapshot) { snapshot.get("motion3Library") } else { live2d_registry(snapshot, "motions") };
    registry?.get(name)
}

/// The document's binding rows of a motion (empty when none).
pub fn stored_bindings(snapshot: &Value, name: &str) -> Value {
    live2d_registry(snapshot, "motionBindings")
        .and_then(|rows| rows.get(name))
        .filter(|rows| rows.is_array())
        .cloned()
        .unwrap_or_else(|| json!([]))
}

/// A parameter a Motion3 curve can be mapped to.
#[derive(Clone, Debug, PartialEq)]
pub struct LeafParameter {
    pub uuid: u32,
    pub name: String,
    pub is_vec2: bool,
}

/// Non-group parameters of the model, in tree order (D `flattenLeafParameters`).
pub fn leaf_parameters(snapshot: &Value) -> Vec<LeafParameter> {
    fn walk(list: &Value, out: &mut Vec<LeafParameter>) {
        for item in list.as_array().into_iter().flatten() {
            if item.get("groupUUID").is_none() {
                if let Some(uuid) = item["uuid"].as_u64().and_then(|id| u32::try_from(id).ok()) {
                    out.push(LeafParameter {
                        uuid,
                        name: item["name"].as_str().unwrap_or("Parameter").to_owned(),
                        is_vec2: item["is_vec2"].as_bool() == Some(true),
                    });
                }
            }
            walk(&item["children"], out);
        }
    }
    let mut out = Vec::new();
    walk(&snapshot["model"]["param"], &mut out);
    out
}

pub fn binding_for<'a>(rows: &'a Value, curve_id: &str) -> Option<&'a Value> {
    rows.as_array()?.iter().find(|row| row["id"].as_str() == Some(curve_id))
}

pub fn is_parameter_curve(motion: &Value, curve_id: &str) -> bool {
    curves(motion).iter().any(|curve| curve["Target"] == "Parameter" && curve["Id"].as_str() == Some(curve_id))
}

/// Checks a mapping the way D's `ngRustCoreMotion3SetBindingDraft` does before it edits the draft.
pub fn check_binding(
    motion: &Value,
    parameters: &[LeafParameter],
    curve_id: &str,
    parameter: u32,
    axis: i64,
) -> Result<(), String> {
    if curve_id.is_empty() || !is_parameter_curve(motion, curve_id) {
        return Err("Select a Parameter curve with an external Motion3 ID.".into());
    }
    let Some(found) = parameters.iter().find(|candidate| candidate.uuid == parameter).filter(|_| parameter != 0) else {
        return Err("Choose an existing parameter UUID.".into());
    };
    if axis != 0 && axis != 1 || axis == 1 && !found.is_vec2 {
        return Err(if found.is_vec2 { "Axis must be X or Y." } else { "This 1D parameter only supports X." }.into());
    }
    Ok(())
}

/// The binding rows after adding, replacing (`choice`) or removing (`None`) the row of `curve_id`.
pub fn bindings_with(rows: &Value, curve_id: &str, choice: Option<(u32, i64)>) -> Result<Value, String> {
    let mut list = match rows {
        Value::Array(list) => list.clone(),
        Value::Null => Vec::new(),
        _ => return Err("Reload bindings before editing this Motion3 mapping.".into()),
    };
    let found = list.iter().position(|row| row["id"].as_str() == Some(curve_id));
    match (choice, found) {
        (None, Some(at)) => {
            list.remove(at);
        }
        (None, None) => {}
        (Some((parameter, axis)), Some(at)) => {
            let row = list[at].as_object_mut().ok_or("The matching binding row is malformed; reload before editing.")?;
            row.insert("parameter".into(), json!(parameter));
            row.insert("axis".into(), json!(axis));
        }
        (Some((parameter, axis)), None) => list.push(json!({"id": curve_id, "parameter": parameter, "axis": axis})),
    }
    Ok(Value::Array(list))
}

fn curve_title(curve: &Value, index: usize) -> String {
    format!(
        "{index}. {} / {}",
        curve["Target"].as_str().unwrap_or("Unknown"),
        curve["Id"].as_str().unwrap_or("(missing ID)")
    )
}

fn point_title(point: &PointInfo) -> String {
    format!("#{} {}  t={}  v={}", point.index, point.kind, point.time, point.value)
}

fn row_text(row: &Value, applied: bool) -> String {
    let number = |key: &str| number(&row[key]).map_or_else(|| "?".to_owned(), |n| n.to_string());
    if applied {
        if let Some(parameter) = row["parameter"].as_str() {
            return format!("{parameter} = {}", number("value"));
        }
        let axis = if row["axis"].as_i64() == Some(1) { "Y" } else { "X" };
        format!(
            "{} -> {} {axis}, raw {}, value {}",
            row["id"].as_str().unwrap_or(""),
            row["parameter"],
            number("raw"),
            row["value"]
        )
    } else {
        format!("{} / {} = {}", row["target"].as_str().unwrap_or(""), row["id"].as_str().unwrap_or(""), number("value"))
    }
}

// ------------------------------------------------------------------------------------------ state

#[derive(Clone, Copy, Debug, PartialEq)]
struct PointValues {
    time: f64,
    value: f64,
}

struct PointDraft {
    curve: usize,
    number: usize,
    time: NumberInput<f64>,
    value: NumberInput<f64>,
    original_time: f64,
    original_value: f64,
    kind: String,
    /// The motion this draft was loaded from; a different document motion makes the draft a conflict.
    baseline: Value,
    conflict: bool,
}

impl PointDraft {
    fn values(&self) -> Result<PointValues, String> {
        match (self.time.value(), self.value.value()) {
            (Ok(time), Ok(value)) if time.is_finite() && value.is_finite() => Ok(PointValues { time, value }),
            _ => Err("Point time and value must be finite numbers.".into()),
        }
    }

    fn dirty(&self) -> bool {
        self.values().map_or(true, |values| values.time != self.original_time || values.value != self.original_value)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct BindingDraft {
    baseline: Value,
    rows: Value,
    conflict: bool,
}

impl BindingDraft {
    fn dirty(&self) -> bool {
        self.rows != self.baseline
    }
}

/// What the panel changed this frame.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    /// The session changed (preview, document): the editor should re-render.
    pub changed: bool,
    /// A preview started playing: the editor starts its frame clock.
    pub play_started: bool,
}

#[derive(Default)]
pub struct Motion3Panel {
    epochs: InputEpochs,
    selection_epoch: Option<InputEpoch>,
    motion_epoch: Option<InputEpoch>,
    curve_epoch: Option<InputEpoch>,
    point_epoch: Option<InputEpoch>,
    bindings_epoch: Option<InputEpoch>,
    chooser_epoch: Option<InputEpoch>,
    selected: String,
    motion: Option<Value>,
    missing: bool,
    curve: usize,
    point_index: usize,
    point: Option<PointDraft>,
    bindings: Option<BindingDraft>,
    bind_parameter: u32,
    bind_axis: i64,
    seek_draft: f64,
    last_sample: Option<Value>,
    last_pose: Option<Value>,
    import_name: String,
    import_path: String,
    export_path: String,
    error: String,
    status: String,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Motion3DiscardTarget {
    action: Motion3InputAction,
    identity: String,
    selected: String,
    curve: usize,
    point: usize,
    review_label: String,
}

impl std::fmt::Debug for Motion3DiscardTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Motion3DiscardTarget").field("action", &self.action).finish_non_exhaustive()
    }
}

impl Motion3DiscardTarget {
    pub(crate) fn action(&self) -> Motion3InputAction { self.action }
    pub(crate) fn review_label(&self) -> &str { &self.review_label }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Motion3InputEffects {
    point: bool,
    bindings: bool,
    cache: bool,
    chooser: bool,
}

impl Motion3InputEffects {
    fn value(self) -> Value {
        json!({"point":self.point, "bindings":self.bindings, "cache":self.cache, "chooser":self.chooser})
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Motion3DiscardOutcome {
    Completed { action:Motion3InputAction, effects:Motion3InputEffects },
    NativeError { effects:Motion3InputEffects },
}

impl Motion3DiscardOutcome {
    pub(crate) fn value(self) -> Value {
        match self {
            Self::Completed { action, effects } => {
                let state = match action {
                    Motion3InputAction::DiscardPoint => "point_discarded", Motion3InputAction::ReloadPoint => "point_reloaded",
                    Motion3InputAction::DiscardBindings => "bindings_discarded", Motion3InputAction::ReloadBindings => "bindings_reloaded",
                    Motion3InputAction::ReloadMotion => "motion_reloaded",
                };
                json!({"state":state, "inputEffects":effects.value()})
            }
            Self::NativeError { effects } => json!({"state":"native_error", "inputEffects":effects.value()}),
        }
    }
}

#[derive(Debug)]
enum Click {
    Import,
    Refresh,
    Select(String),
    Export,
    Reload,
    Curve(usize),
    Point(usize),
    ApplyPoint,
    ReloadPoint,
    DiscardPoint,
    BindParameter(u32),
    BindAxis(i64),
    AddBinding,
    RemoveBinding,
    ApplyBindings,
    ReloadBindings,
    DiscardBindings,
    Sample,
    Pose,
    Seek,
    PlayPause,
    Reset,
}

fn call(controller: &mut EditorController, request: Value) -> Result<Value, String> {
    let response = controller.core_request(&request);
    if response["succeeded"].as_bool() == Some(true) {
        Ok(response["result"].clone())
    } else {
        Err(response["message"].as_str().unwrap_or("Motion3 command failed").to_owned())
    }
}

impl Motion3Panel {
    pub fn new() -> Self {
        Self::default()
    }

    /// A new document replaced the old one: nothing selected, no drafts.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// True while a point or binding draft is open: the editor must not replace the document or save.
    pub fn has_draft(&self) -> bool {
        self.point.as_ref().is_some_and(PointDraft::dirty) || self.bindings.as_ref().is_some_and(BindingDraft::dirty)
    }

    /// Which motion and which state of its sections; every edit of one gives it a new epoch.
    pub fn content(&self) -> String {
        format!("{:?}", (self.selection_epoch, self.point_epoch, self.bindings_epoch))
    }

    /// Runs Apply, or Discard, of each edited section.
    pub fn resolve_draft(&mut self, controller: &mut EditorController, apply: bool) -> Result<(), String> {
        let point = self.point.as_ref().is_some_and(PointDraft::dirty);
        let bindings = self.bindings.as_ref().is_some_and(BindingDraft::dirty);
        for (dirty, click) in [(point, if apply { Click::ApplyPoint } else { Click::DiscardPoint }),
            (bindings, if apply { Click::ApplyBindings } else { Click::DiscardBindings })] {
            if dirty {
                let snapshot = controller.snapshot().clone();
                self.perform(click, controller, &snapshot, &mut Outcome::default());
                if !self.error.is_empty() { return Err(self.error.clone()); }
            }
        }
        Ok(())
    }

    fn input_identity(&self, action: Motion3InputAction) -> Option<String> {
        self.selection_epoch?;
        match action {
            Motion3InputAction::DiscardPoint | Motion3InputAction::ReloadPoint =>
                self.epochs.identity(action.name(), &[self.selection_epoch, self.point_epoch]),
            Motion3InputAction::DiscardBindings | Motion3InputAction::ReloadBindings =>
                self.epochs.identity(action.name(), &[self.selection_epoch, self.motion_epoch, self.curve_epoch,
                    self.bindings_epoch, self.chooser_epoch]),
            Motion3InputAction::ReloadMotion => self.epochs.identity(action.name(),
                &[self.selection_epoch, self.motion_epoch, self.point_epoch, self.bindings_epoch]),
        }
    }

    fn native_input_available(&self, action:Motion3InputAction, snapshot:&Value) -> bool {
        if is_native(snapshot) || snapshot["deformPending"].as_bool() == Some(true)
            || self.selection_epoch.is_none() || self.selected.is_empty() { return false; }
        let Some(motion) = self.motion.as_ref() else { return false };
        let present = stored_motion(snapshot, &self.selected).is_some();
        if !present && !self.has_draft() { return false; }
        if action == Motion3InputAction::ReloadMotion { return present && !self.has_draft(); }
        let list = curves(motion);
        let Some(curve) = list.get(self.curve.min(list.len().saturating_sub(1))) else { return false };
        match action {
            Motion3InputAction::DiscardPoint => self.point.is_some(),
            Motion3InputAction::ReloadPoint => self.point.is_some() && present,
            Motion3InputAction::DiscardBindings => curve["Target"] == "Parameter" && self.bindings.is_some(),
            Motion3InputAction::ReloadBindings => curve["Target"] == "Parameter" && (self.bindings.is_none() || present),
            Motion3InputAction::ReloadMotion => unreachable!(),
        }
    }

    pub(crate) fn input_snapshot(&self, snapshot:&Value) -> Value {
        let current = stored_motion(snapshot, &self.selected);
        let point = self.point.as_ref().filter(|_| self.point_epoch.is_some());
        let bindings = self.bindings.as_ref().filter(|_| self.bindings_epoch.is_some());
        let point_observation = match point {
            None => "none", Some(_) if current.is_none() => "missing",
            Some(point) if current != Some(&point.baseline) => "stale", Some(_) => "current",
        };
        let binding_observation = match bindings {
            None => "none", Some(_) if current.is_none() => "missing",
            Some(bindings) if bindings.baseline != stored_bindings(snapshot, &self.selected) => "stale", Some(_) => "current",
        };
        let actions: Vec<_> = Motion3InputAction::ALL.into_iter().map(|action| {
            let available = self.native_input_available(action, snapshot);
            let identity = available.then(|| self.input_identity(action)).flatten();
            json!({"action":action.name(), "nativeAvailable":available, "discardable":identity.is_some(), "identity":identity})
        }).collect();
        json!({"owners":{
            "point":{"retained":point.is_some(), "dirty":point.is_some_and(PointDraft::dirty),
                "valid":point.map(|point|point.values().is_ok()), "observation":point_observation},
            "bindings":{"retained":bindings.is_some(), "dirty":bindings.is_some_and(BindingDraft::dirty),
                "valid":bindings.map(|bindings|bindings.rows.is_array()), "observation":binding_observation}},
            "actions":actions})
    }

    pub(crate) fn capture_discard_target(&self, action:Motion3InputAction, expected:&str, snapshot:&Value)
        -> Result<Motion3DiscardTarget, InputRefusal>
    {
        if !self.native_input_available(action, snapshot) { return Err(InputRefusal::Unavailable); }
        let identity = self.input_identity(action).ok_or(InputRefusal::IdentityUnavailable)?;
        if identity != expected { return Err(InputRefusal::StaleInput); }
        Ok(Motion3DiscardTarget { action, identity, selected:self.selected.clone(), curve:self.curve, point:self.point_index,
            review_label:format!("Motion3 {} / curve {} / point {}", self.selected, self.curve, self.point_index) })
    }

    pub(crate) fn check_discard_target(&self, target:&Motion3DiscardTarget, snapshot:&Value) -> Result<(), InputRefusal> {
        let identity = self.input_identity(target.action).ok_or(InputRefusal::IdentityUnavailable)?;
        let point_action = matches!(target.action, Motion3InputAction::DiscardPoint | Motion3InputAction::ReloadPoint | Motion3InputAction::ReloadMotion);
        if self.selected != target.selected || self.curve != target.curve || (point_action && self.point_index != target.point)
            || identity != target.identity { return Err(InputRefusal::StaleInput); }
        if !self.native_input_available(target.action, snapshot) { return Err(InputRefusal::Unavailable); }
        Ok(())
    }

    pub(crate) fn discard_if_current(&mut self, target:&Motion3DiscardTarget, controller:&mut EditorController)
        -> Result<Motion3DiscardOutcome, InputRefusal>
    {
        let snapshot = controller.shared_snapshot();
        self.check_discard_target(target, &snapshot)?;
        let old = (self.point_epoch, self.bindings_epoch, self.motion_epoch, self.chooser_epoch);
        self.error.clear();
        let result = self.perform_input_action(target.action, controller, &snapshot);
        let succeeded = self.present_result(result);
        let effects = Motion3InputEffects { point:old.0 != self.point_epoch, bindings:old.1 != self.bindings_epoch,
            cache:old.2 != self.motion_epoch, chooser:old.3 != self.chooser_epoch };
        Ok(if succeeded { Motion3DiscardOutcome::Completed { action:target.action, effects } }
            else { Motion3DiscardOutcome::NativeError { effects } })
    }

    fn replace_motion(&mut self, motion: Value) {
        self.motion_epoch = Some(self.epochs.next());
        self.motion = Some(motion);
    }

    fn replace_bindings(&mut self, rows: Value) {
        self.bindings = Some(BindingDraft { baseline:rows.clone(), rows, conflict:false });
        self.bindings_epoch = Some(self.epochs.next());
    }

    fn clear_point(&mut self) {
        self.point = None;
        self.point_epoch = None;
    }

    fn perform_input_action(&mut self, action: Motion3InputAction, controller: &mut EditorController,
        snapshot: &Value) -> Result<String, String>
    {
        let name = self.selected.clone();
        match action {
            Motion3InputAction::ReloadMotion => {
                let motion = call(controller, json!({"op":"motion3.read", "name":name}))?;
                let (curve, number) = (self.curve, self.point_index);
                self.clear_point();
                self.bindings = None;
                self.bindings_epoch = None;
                if self.load_point(&motion, curve, number).is_err() { let _ = self.load_point(&motion, 0, 0); }
                self.replace_motion(motion);
                if !is_native(snapshot) {
                    let rows = call(controller, json!({"op":"motion3.bindings", "name":name}))?;
                    self.replace_bindings(rows);
                }
                Ok("Motion3 reloaded.".into())
            }
            Motion3InputAction::ReloadPoint => {
                let motion = stored_motion(snapshot, &name).cloned().ok_or("The selected Motion3 was removed.")?;
                let (curve, number) = (self.curve, self.point_index);
                self.clear_point();
                self.load_point(&motion, curve, number)?;
                Ok("Motion3 point reloaded.".into())
            }
            Motion3InputAction::DiscardPoint => {
                let (curve, number) = (self.curve, self.point_index);
                self.clear_point();
                if let Some(motion) = stored_motion(snapshot, &name).cloned() { self.load_point(&motion, curve, number)?; }
                Ok(String::new())
            }
            Motion3InputAction::ReloadBindings | Motion3InputAction::DiscardBindings => {
                let rows = if stored_motion(snapshot, &name).is_none() { json!([]) }
                    else { call(controller, json!({"op":"motion3.bindings", "name":name}))? };
                self.replace_bindings(rows);
                self.bind_parameter = 0;
                self.bind_axis = 0;
                self.chooser_epoch = Some(self.epochs.next());
                Ok(String::new())
            }
        }
    }

    #[cfg(test)]
    pub fn selected(&self) -> &str {
        &self.selected
    }

    #[cfg(test)]
    pub fn select_for_test(&mut self, name: &str) {
        self.selected = name.to_owned();
        self.selection_epoch = Some(self.epochs.next());
    }

    fn clear_selection(&mut self) {
        let keep = (self.import_name.clone(), self.import_path.clone(), self.export_path.clone());
        *self = Self::default();
        (self.import_name, self.import_path, self.export_path) = keep;
    }

    /// Follow a successful preview switch. The caller checks pending drafts before starting playback.
    pub fn follow_playback(&mut self, name: &str, snapshot: &Value) {
        if self.selected != name && !self.has_draft() {
            self.clear_selection();
            self.selected = name.to_owned();
            self.selection_epoch = Some(self.epochs.next());
            self.sync(snapshot);
        }
    }

    fn load_point(&mut self, motion: &Value, curve: usize, number: usize) -> Result<(), String> {
        let points = curve_points(motion, curve)?;
        let picked = points.get(number).ok_or("Motion3 point index is out of range.")?;
        if self.curve != curve || self.curve_epoch.is_none() { self.curve_epoch = Some(self.epochs.next()); }
        self.curve = curve;
        self.point_index = number;
        self.point = Some(PointDraft {
            curve,
            number,
            time: NumberInput::new(picked.time, "Time (seconds)", 0.01, f64::NEG_INFINITY..=f64::INFINITY, 6),
            value: NumberInput::new(picked.value, "Value", 0.01, f64::NEG_INFINITY..=f64::INFINITY, 6),
            original_time: picked.time,
            original_value: picked.value,
            kind: picked.kind.clone(),
            baseline: motion.clone(),
            conflict: false,
        });
        self.point_epoch = Some(self.epochs.next());
        Ok(())
    }

    /// Follows the document: reloads clean state when the motion changed, flags drafts that went stale.
    pub fn sync(&mut self, snapshot: &Value) {
        if self.selected.is_empty() {
            return;
        }
        let current = stored_motion(snapshot, &self.selected).cloned();
        self.missing = current.is_none();
        let (point_dirty, bindings_dirty) =
            (self.point.as_ref().is_some_and(PointDraft::dirty), self.bindings.as_ref().is_some_and(BindingDraft::dirty));
        let Some(current) = current else {
            if point_dirty || bindings_dirty {
                self.error = "The selected Motion3 was removed; discard its retained draft before switching.".into();
                if let Some(point) = self.point.as_mut().filter(|_| point_dirty) {
                    point.conflict = true;
                }
                if let Some(bindings) = self.bindings.as_mut().filter(|_| bindings_dirty) {
                    bindings.conflict = true;
                }
            } else {
                self.clear_selection();
            }
            return;
        };
        if let Some(point) = self.point.as_mut().filter(|_| point_dirty) {
            point.conflict = point.baseline != current;
        } else if self.motion.as_ref() != Some(&current) {
            let (curve, number) = (self.curve, self.point_index);
            self.clear_point();
            if self.load_point(&current, curve, number).is_err() && self.load_point(&current, 0, 0).is_err() {
                self.clear_point();
            }
            self.replace_motion(current);
        }
        if is_native(snapshot) {
            return;
        }
        let rows = stored_bindings(snapshot, &self.selected);
        match self.bindings.as_mut() {
            Some(draft) if draft.dirty() => draft.conflict = draft.baseline != rows,
            _ => {
                if !self.bindings.as_ref().is_some_and(|draft| draft.rows == rows && draft.baseline == rows && !draft.conflict) {
                    self.replace_bindings(rows);
                }
            }
        }
    }

    // -------------------------------------------------------------------------------------- actions

    fn perform(&mut self, click: Click, controller: &mut EditorController, snapshot: &Value, outcome: &mut Outcome) {
        self.error.clear();
        let result = self.perform_inner(click, controller, snapshot, outcome);
        self.present_result(result);
    }

    fn present_result(&mut self, result:Result<String, String>) -> bool {
        match result {
            Ok(status) => { self.status = status; true }
            Err(error) => {
                self.status.clear();
                self.error = error;
                false
            }
        }
    }

    fn perform_inner(
        &mut self,
        click: Click,
        controller: &mut EditorController,
        snapshot: &Value,
        outcome: &mut Outcome,
    ) -> Result<String, String> {
        let name = self.selected.clone();
        match click {
            Click::Import => {
                if self.has_draft() {
                    return Err("Apply or discard Motion3 drafts before importing.".into());
                }
                let new_name = self.import_name.trim().to_owned();
                call(controller, json!({"op": "motion3.import", "name": new_name, "path": self.import_path.trim()}))?;
                let motion = call(controller, json!({"op": "motion3.read", "name": new_name}))?;
                controller.pause();
                self.clear_selection();
                self.selected = new_name;
                self.selection_epoch = Some(self.epochs.next());
                self.seek_draft = 0.0;
                if !is_native(snapshot) {
                    let _ = self.load_point(&motion, 0, 0);
                }
                self.replace_motion(motion);
                outcome.changed = true;
                Ok("Motion3 imported.".into())
            }
            Click::Refresh => {
                let listing = call(controller, json!({"op": "motion3.list"}))?;
                let count = listing["motions"].as_array().ok_or("Motion3 list response is malformed")?.len();
                Ok(format!("Motion3 list refreshed ({count})."))
            }
            Click::Select(picked) => {
                if self.has_draft() {
                    return Err("Apply or discard Motion3 drafts before switching motions.".into());
                }
                if stored_motion(snapshot, &picked).is_none() {
                    return Err("Select an existing Motion3 motion.".into());
                }
                let motion = call(controller, json!({"op": "motion3.read", "name": picked}))?;
                controller.pause();
                self.clear_selection();
                self.selected = picked;
                self.selection_epoch = Some(self.epochs.next());
                self.seek_draft = 0.0;
                if !is_native(snapshot) {
                    let _ = self.load_point(&motion, 0, 0);
                }
                self.replace_motion(motion);
                Ok("Motion3 selected. Seek or play explicitly to change the preview.".into())
            }
            Click::Export => {
                call(controller, json!({"op": "motion3.export", "name": name, "path": self.export_path.trim()}))?;
                Ok("Motion3 exported.".into())
            }
            Click::Reload => self.perform_input_action(Motion3InputAction::ReloadMotion, controller, snapshot),
            Click::Curve(index) => {
                let motion = self.motion.clone().ok_or("Select a Motion3 first.")?;
                self.load_point(&motion, index, 0)?;
                Ok(String::new())
            }
            Click::Point(index) => {
                let motion = self.motion.clone().ok_or("Select a Motion3 first.")?;
                let curve = self.curve;
                self.load_point(&motion, curve, index)?;
                Ok(String::new())
            }
            Click::ApplyPoint => self.apply_point(controller, snapshot, outcome),
            Click::ReloadPoint => self.perform_input_action(Motion3InputAction::ReloadPoint, controller, snapshot),
            Click::DiscardPoint => self.perform_input_action(Motion3InputAction::DiscardPoint, controller, snapshot),
            Click::BindParameter(id) => {
                self.bind_parameter = id;
                self.bind_axis = 0;
                self.chooser_epoch = Some(self.epochs.next());
                Ok(String::new())
            }
            Click::BindAxis(axis) => {
                self.bind_axis = axis;
                self.chooser_epoch = Some(self.epochs.next());
                Ok(String::new())
            }
            Click::AddBinding | Click::RemoveBinding => {
                let remove = matches!(click, Click::RemoveBinding);
                let motion = self.motion.clone().ok_or("Select a Motion3 first.")?;
                let curve_id = curves(&motion).get(self.curve).and_then(|c| c["Id"].as_str()).unwrap_or_default().to_owned();
                let draft = self.bindings.as_ref().filter(|d| !d.conflict).ok_or("Reload bindings before editing this Motion3 mapping.")?;
                let choice = if remove {
                    None
                } else {
                    check_binding(&motion, &leaf_parameters(snapshot), &curve_id, self.bind_parameter, self.bind_axis)?;
                    Some((self.bind_parameter, self.bind_axis))
                };
                let rows = bindings_with(&draft.rows, &curve_id, choice)?;
                if let Some(draft) = self.bindings.as_mut() {
                    draft.rows = rows;
                    self.bindings_epoch = Some(self.epochs.next());
                }
                controller.pause();
                Ok(String::new())
            }
            Click::ApplyBindings => {
                let draft = self.bindings.clone().filter(BindingDraft::dirty).ok_or("There are no binding changes to apply.")?;
                if draft.conflict || draft.baseline != stored_bindings(snapshot, &name) {
                    if let Some(own) = self.bindings.as_mut() {
                        own.conflict = true;
                    }
                    return Err("Reload the Motion3 bindings before applying this stale draft.".into());
                }
                let applied = call(
                    controller,
                    json!({"op": "motion3.bind", "name": name, "bindings": draft.rows, "preserve_unknown": true}),
                )?;
                self.replace_bindings(applied);
                outcome.changed = true;
                Ok("Motion3 bindings applied.".into())
            }
            Click::ReloadBindings | Click::DiscardBindings => {
                let action = if matches!(click, Click::ReloadBindings) { Motion3InputAction::ReloadBindings }
                    else { Motion3InputAction::DiscardBindings };
                self.perform_input_action(action, controller, snapshot)
            }
            Click::Sample => {
                self.last_sample = Some(call(controller, json!({"op": "motion3.sample", "name": name, "time": self.seek_draft}))?);
                Ok("Motion3 curves sampled.".into())
            }
            Click::Pose => {
                self.last_pose = Some(call(controller, json!({"op": "motion3.pose", "name": name, "time": self.seek_draft}))?);
                Ok("Motion3 mapped pose evaluated.".into())
            }
            Click::Seek => {
                controller.pause();
                call(controller, json!({"op": "motion3.seek", "name": name, "time": self.seek_draft}))?;
                outcome.changed = true;
                Ok("Motion3 preview positioned.".into())
            }
            Click::PlayPause => {
                if controller.playing() {
                    controller.pause();
                    return Ok("Motion3 playback paused.".into());
                }
                if self.has_draft() {
                    return Err("Apply or discard Motion3 drafts before playing.".into());
                }
                let started = controller.play_motion3(&name);
                if started["succeeded"].as_bool() != Some(true) {
                    return Err(started["message"].as_str().unwrap_or("Motion3 playback failed").to_owned());
                }
                outcome.changed = true;
                outcome.play_started = true;
                Ok("Motion3 playback started.".into())
            }
            Click::Reset => {
                controller.pause();
                if snapshot["motion3"]["name"].as_str() == Some(name.as_str()) {
                    call(controller, json!({"op": "motion3.reset"}))?;
                    self.seek_draft = 0.0;
                    self.last_pose = None;
                    outcome.changed = true;
                }
                Ok("Motion3 preview reset.".into())
            }
        }
    }

    fn apply_point(&mut self, controller: &mut EditorController, snapshot: &Value, outcome: &mut Outcome) -> Result<String, String> {
        let draft = self.point.as_ref().ok_or("There are no point changes to apply.")?;
        let values = draft.values()?;
        if values.time == draft.original_time && values.value == draft.original_value {
            return Err("There are no point changes to apply.".into());
        }
        let name = self.selected.clone();
        if draft.conflict || stored_motion(snapshot, &name) != Some(&draft.baseline) {
            if let Some(own) = self.point.as_mut() {
                own.conflict = true;
            }
            return Err("Reload this Motion3 point before applying the stale draft.".into());
        }
        let mut request = json!({"op": "motion3.point.set", "name": name, "curve": draft.curve, "point": draft.number});
        if values.time != draft.original_time {
            request["time"] = json!(values.time);
        }
        if values.value != draft.original_value {
            request["value"] = json!(values.value);
        }
        let (curve, number) = (draft.curve, draft.number);
        call(controller, request)?;
        controller.pause();
        let motion = call(controller, json!({"op": "motion3.read", "name": name}))?;
        self.load_point(&motion, curve, number)?;
        self.replace_motion(motion);
        outcome.changed = true;
        Ok("Motion3 point applied.".into())
    }

    // -------------------------------------------------------------------------------------- drawing

    /// Draws the panel. `looping` is the editor's shared Loop flag for previews.
    pub fn show(&mut self, ui: &mut egui::Ui, controller: &mut EditorController, looping: &mut bool) -> Outcome {
        let snapshot = controller.shared_snapshot();
        self.sync(&snapshot);
        let mut outcome = Outcome::default();
        let busy = snapshot["deformPending"].as_bool() == Some(true);
        let native = is_native(&snapshot);
        let mut clicks: Vec<Click> = Vec::new();
        ui.heading("Live2D Motion3");
        if native {
            ui.label("Session-only clips: export separately before opening another document.");
        }
        ui.add_enabled_ui(!busy, |ui| {
            self.import_row(ui, &mut clicks);
            let names = motion_names(&snapshot);
            self.select_row(ui, &names, &mut clicks);
            if !self.error.is_empty() {
                ui.colored_label(egui::Color32::LIGHT_RED, self.error.as_str());
            }
            if !self.status.is_empty() {
                ui.label(self.status.as_str());
            }
            let Some(motion) = self.motion.clone().filter(|_| !self.selected.is_empty()) else {
                ui.label(if names.is_empty() { "No Motion3 motions are imported." } else { "Select a Motion3 to inspect its curves." });
                return;
            };
            ui.label(format!("Selected: {}", self.selected));
            self.export_row(ui, &mut clicks);
            if !native {
                self.curve_section(ui, &motion, &snapshot, &mut clicks);
            }
            self.transport(ui, &snapshot, controller.playing(), looping, &mut clicks);
            self.diagnostics(ui, &snapshot);
        });
        for click in clicks {
            self.perform(click, controller, &snapshot, &mut outcome);
        }
        outcome
    }

    fn import_row(&mut self, ui: &mut egui::Ui, clicks: &mut Vec<Click>) {
        text_row(ui, "Motion3 name", &mut self.import_name);
        text_row(ui, "Motion3 JSON path", &mut self.import_path);
        let ready = !self.import_name.trim().is_empty() && !self.import_path.trim().is_empty() && !self.has_draft();
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, egui::Button::new("Import Motion3")).clicked() {
                clicks.push(Click::Import);
            }
            if ui.button("Refresh Motion3 list").clicked() {
                clicks.push(Click::Refresh);
            }
        });
    }

    fn select_row(&mut self, ui: &mut egui::Ui, names: &[String], clicks: &mut Vec<Click>) {
        let label = if self.selected.is_empty() { "Select Motion3" } else { self.selected.as_str() };
        ui.add_enabled_ui(!self.has_draft(), |ui| {
            egui::ComboBox::from_label("Motion3").selected_text(label).show_ui(ui, |ui| {
                for name in names {
                    if ui.selectable_label(*name == self.selected, name.as_str()).clicked() {
                        clicks.push(Click::Select(name.clone()));
                    }
                }
            });
        });
        if self.has_draft() {
            ui.label("Apply or discard drafts before changing the Motion3 selection.");
        }
    }

    fn export_row(&mut self, ui: &mut egui::Ui, clicks: &mut Vec<Click>) {
        text_row(ui, "Export path", &mut self.export_path);
        if self.has_draft() {
            ui.label("Apply or discard point and binding drafts before exporting Motion3.");
        }
        ui.horizontal(|ui| {
            let ready = !self.missing && !self.has_draft() && !self.export_path.trim().is_empty();
            if ui.add_enabled(ready, egui::Button::new("Export Motion3")).clicked() {
                clicks.push(Click::Export);
            }
            if ui.add_enabled(!self.missing && !self.has_draft(), egui::Button::new("Reload Motion3")).clicked() {
                clicks.push(Click::Reload);
            }
        });
    }

    fn curve_section(&mut self, ui: &mut egui::Ui, motion: &Value, snapshot: &Value, clicks: &mut Vec<Click>) {
        let list = curves(motion);
        if list.is_empty() {
            ui.label("This motion has no curves.");
            return;
        }
        let curve = self.curve.min(list.len() - 1);
        let drafting = self.has_draft();
        ui.add_enabled_ui(!self.missing && !drafting, |ui| {
            egui::ComboBox::from_label("Curve").selected_text(curve_title(&list[curve], curve)).show_ui(ui, |ui| {
                for (index, item) in list.iter().enumerate() {
                    if ui.selectable_label(index == curve, curve_title(item, index)).clicked() {
                        clicks.push(Click::Curve(index));
                    }
                }
            });
            if let Ok(points) = curve_points(motion, curve) {
                let shown = self.point.as_ref().map_or_else(|| "Select logical point".to_owned(), |p| {
                    point_title(&PointInfo { index: p.number, time: p.original_time, value: p.original_value, kind: p.kind.clone() })
                });
                egui::ComboBox::from_label("Logical point").selected_text(shown).show_ui(ui, |ui| {
                    for point in &points {
                        if ui.selectable_label(point.index == self.point_index, point_title(point)).clicked() {
                            clicks.push(Click::Point(point.index));
                        }
                    }
                });
            }
        });
        ui.label(format!(
            "Target: {}    Curve ID: {}",
            list[curve]["Target"].as_str().unwrap_or(""),
            list[curve]["Id"].as_str().unwrap_or("")
        ));
        if let Some(point) = self.point.as_mut() {
            ui.label(format!("Logical point {}: {}", point.number, point.kind));
            let editable = !self.missing && !point.conflict;
            let changed = ui.add_enabled_ui(editable, |ui| {
                let time_changed = point.time.show(ui).changed();
                let value_changed = point.value.show(ui).changed();
                time_changed | value_changed
            }).inner;
            if changed { self.point_epoch = Some(self.epochs.next()); }
            let (dirty, conflict) = (point.dirty(), point.conflict);
            ui.horizontal(|ui| {
                if ui.add_enabled(dirty && !conflict && !self.missing, egui::Button::new("Apply point")).clicked() {
                    clicks.push(Click::ApplyPoint);
                }
                let reload = if conflict { "Reload conflicted point" } else { "Reload point" };
                if ui.add_enabled(!self.missing, egui::Button::new(reload)).clicked() {
                    clicks.push(Click::ReloadPoint);
                }
                if ui.button("Discard point draft").clicked() {
                    clicks.push(Click::DiscardPoint);
                }
            });
            if conflict {
                ui.label("This point changed in the document. Reload before applying your draft.");
            }
        }
        self.binding_section(ui, &list[curve], snapshot, clicks);
    }

    fn binding_section(&mut self, ui: &mut egui::Ui, curve: &Value, snapshot: &Value, clicks: &mut Vec<Click>) {
        if curve["Target"] != "Parameter" {
            ui.label("Only Parameter curves can be mapped to INX parameters.");
            return;
        }
        let curve_id = curve["Id"].as_str().unwrap_or_default().to_owned();
        let Some(draft) = self.bindings.clone() else {
            if ui.button("Reload bindings").clicked() {
                clicks.push(Click::ReloadBindings);
            }
            return;
        };
        let existing = binding_for(&draft.rows, &curve_id).cloned();
        if let Some(row) = &existing {
            // The selector follows the stored mapping until the user picks something else.
            if self.bind_parameter == 0 {
                let previous = (self.bind_parameter, self.bind_axis);
                self.bind_parameter = row["parameter"].as_u64().and_then(|id| u32::try_from(id).ok()).unwrap_or(0);
                self.bind_axis = row["axis"].as_i64().unwrap_or(0);
                if (self.bind_parameter, self.bind_axis) != previous { self.chooser_epoch = Some(self.epochs.next()); }
            }
        }
        ui.separator();
        ui.label(format!("Parameter mapping for {curve_id}"));
        let parameters = leaf_parameters(snapshot);
        let chosen = parameters.iter().find(|p| p.uuid == self.bind_parameter);
        let shown = chosen.map_or_else(|| "Select parameter UUID".to_owned(), |p| format!("{} ({})", p.name, p.uuid));
        let locked = draft.conflict || draft.dirty();
        ui.add_enabled_ui(!locked, |ui| {
            egui::ComboBox::from_label("INX parameter").selected_text(shown).show_ui(ui, |ui| {
                for parameter in &parameters {
                    if ui.selectable_label(parameter.uuid == self.bind_parameter, format!("{} ({})", parameter.name, parameter.uuid)).clicked() {
                        clicks.push(Click::BindParameter(parameter.uuid));
                    }
                }
            });
            if chosen.is_some_and(|p| p.is_vec2) {
                egui::ComboBox::from_label("Axis").selected_text(if self.bind_axis == 1 { "Y" } else { "X" }).show_ui(ui, |ui| {
                    for (axis, label) in [(0, "X"), (1, "Y")] {
                        if ui.selectable_label(self.bind_axis == axis, label).clicked() {
                            clicks.push(Click::BindAxis(axis));
                        }
                    }
                });
            }
        });
        ui.horizontal(|ui| {
            let add = if existing.is_some() { "Update binding draft" } else { "Add binding draft" };
            if ui.add_enabled(!draft.conflict && self.bind_parameter != 0, egui::Button::new(add)).clicked() {
                clicks.push(Click::AddBinding);
            }
            if ui.add_enabled(!draft.conflict && existing.is_some(), egui::Button::new("Remove binding draft")).clicked() {
                clicks.push(Click::RemoveBinding);
            }
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(draft.dirty() && !draft.conflict, egui::Button::new("Apply bindings")).clicked() {
                clicks.push(Click::ApplyBindings);
            }
            let reload = if draft.conflict { "Reload conflicted bindings" } else { "Reload bindings" };
            if ui.add_enabled(!self.missing, egui::Button::new(reload)).clicked() {
                clicks.push(Click::ReloadBindings);
            }
            if ui.button("Discard binding draft").clicked() {
                clicks.push(Click::DiscardBindings);
            }
        });
        if draft.dirty() {
            ui.label("Unapplied parameter mappings are retained as a draft.");
        }
        if draft.conflict {
            ui.label("Bindings changed in the document. Reload before applying this draft.");
        }
        match draft.rows.as_array().filter(|rows| !rows.is_empty()) {
            None => {
                ui.label("No parameter curves are mapped yet.");
            }
            Some(rows) => {
                ui.label("Current mapping drafts:");
                for row in rows {
                    ui.label(format!(
                        "{} -> {}{}",
                        row["id"].as_str().unwrap_or("(unknown curve)"),
                        row["parameter"],
                        if row["axis"].as_i64() == Some(1) { " Y" } else { " X" }
                    ));
                }
            }
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui, snapshot: &Value, playing: bool, looping: &mut bool, clicks: &mut Vec<Click>) {
        ui.separator();
        let active = &snapshot["motion3"];
        let current = active["name"].as_str() == Some(self.selected.as_str());
        if current {
            // The editor's preview moves on its own while playing; the field follows it until edited.
            if let Some(time) = active["time"].as_f64().filter(|_| playing) {
                self.seek_draft = time;
            }
        }
        ui.add_enabled_ui(!self.missing, |ui| {
            number_row(ui, "Preview time (seconds)", &mut self.seek_draft);
            if !self.seek_draft.is_finite() {
                ui.colored_label(egui::Color32::LIGHT_RED, "Preview time must be finite.");
            }
            let finite = self.seek_draft.is_finite();
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(finite, egui::Button::new("Sample curves")).clicked() {
                    clicks.push(Click::Sample);
                }
                if ui.add_enabled(finite, egui::Button::new("Evaluate mapped pose")).clicked() {
                    clicks.push(Click::Pose);
                }
                if ui.add_enabled(finite, egui::Button::new("Seek preview")).clicked() {
                    clicks.push(Click::Seek);
                }
                if ui.button(if playing { "Pause" } else { "Play" }).clicked() {
                    clicks.push(Click::PlayPause);
                }
                ui.checkbox(looping, "Loop");
                if ui.button("Stop / reset").clicked() {
                    clicks.push(Click::Reset);
                }
            });
        });
        if current {
            ui.label(format!(
                "Preview {} at {:.6} / {:.6} seconds",
                self.selected,
                active["time"].as_f64().unwrap_or(0.0),
                active["clipEnd"].as_f64().unwrap_or(0.0)
            ));
        } else {
            let length = self.motion.as_ref().map_or(0.0, effective_clip_end);
            ui.label(format!("No active Motion3 preview for {} (clip length {length:.6} seconds).", self.selected));
        }
    }

    fn diagnostics(&mut self, ui: &mut egui::Ui, snapshot: &Value) {
        if let Some(curves) = self.last_sample.as_ref().and_then(|s| s["curves"].as_array()) {
            ui.separator();
            ui.label("Sampled curve values");
            for curve in curves {
                ui.label(row_text(curve, false));
            }
        }
        let active = &snapshot["motion3"];
        let report = if active["name"].as_str() == Some(self.selected.as_str()) { Some(active) } else { self.last_pose.as_ref() };
        let Some(report) = report.filter(|report| report.is_object()) else { return };
        ui.separator();
        for (title, key, applied) in [("Applied parameter curves", "applied", true), ("Unmapped curves", "unmapped", false)] {
            let Some(rows) = report[key].as_array() else { continue };
            ui.label(title);
            if rows.is_empty() {
                ui.label("None");
            }
            for row in rows {
                ui.label(row_text(row, applied));
            }
        }
    }
}

fn text_row(ui: &mut egui::Ui, label: &str, text: &mut String) {
    ui.horizontal(|ui| {
        let caption = ui.label(label);
        ui.text_edit_singleline(text).labelled_by(caption.id);
    });
}

fn number_row(ui: &mut egui::Ui, label: &str, value: &mut f64) {
    ui.horizontal(|ui| {
        let caption = ui.label(label);
        ui.add(egui::DragValue::new(value).speed(0.01).max_decimals(6)).labelled_by(caption.id);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_test_support::{assert_all_named, has, temp_dir, texts, Harness};
    use egui::accesskit::Role;

    fn fixture() -> Value {
        json!({"Version":3,"Meta":{"Duration":2,"Fps":30,"Loop":true,
            "AreBeziersRestricted":false,"CurveCount":4,"TotalSegmentCount":6,"TotalPointCount":12,
            "FadeInTime":-1,"UserDataCount":1,"TotalUserDataSize":1},
            "Curves":[
                {"Target":"Parameter","Id":"Linear","Segments":[0,2,0,1,6]},
                {"Target":"Parameter","Id":"Bezier","Segments":[0,0,1,0.2,2,0.9,-1,1,1]},
                {"Target":"Model","Id":"Opacity","Segments":[0,10,2,1,20,0,2,30]},
                {"Target":"PartOpacity","Id":"Arm","Segments":[0,10,3,1,20,2,2,30]}],
            "UserData":[{"Time":0.75,"Value":"a"}]})
    }

    fn point(index: usize, time: f64, value: f64, kind: &str) -> PointInfo {
        PointInfo { index, time, value, kind: kind.to_owned() }
    }

    #[test]
    fn segments_decode_into_logical_points_like_d() {
        let motion = fixture();
        assert_eq!(
            curve_points(&motion, 0).unwrap(),
            [point(0, 0.0, 2.0, "Initial point"), point(1, 1.0, 6.0, "Segment 0: Linear endpoint")]
        );
        assert_eq!(
            curve_points(&motion, 1).unwrap(),
            [
                point(0, 0.0, 0.0, "Initial point"),
                point(1, 0.2, 2.0, "Segment 0: Bezier control 1"),
                point(2, 0.9, -1.0, "Segment 0: Bezier control 2"),
                point(3, 1.0, 1.0, "Segment 0: Bezier endpoint"),
            ]
        );
        assert_eq!(
            curve_points(&motion, 2).unwrap(),
            [
                point(0, 0.0, 10.0, "Initial point"),
                point(1, 1.0, 20.0, "Segment 0: Stepped endpoint"),
                point(2, 2.0, 30.0, "Segment 1: Linear endpoint"),
            ]
        );
        assert_eq!(
            curve_points(&motion, 3).unwrap()[1..],
            [point(1, 1.0, 20.0, "Segment 0: Inverse-stepped endpoint"), point(2, 2.0, 30.0, "Segment 1: Stepped endpoint")]
        );
        let broken = |segments: Value| json!({"Curves": [{"Target": "Parameter", "Id": "X", "Segments": segments}]});
        assert_eq!(curve_points(&broken(json!([0])), 0).unwrap_err(), "Motion3 curve has no initial point");
        assert_eq!(curve_points(&broken(json!([0, 1, 0, 1])), 0).unwrap_err(), "Motion3 point is truncated or nonnumeric");
        assert_eq!(curve_points(&broken(json!([0, 1, 7, 1, 1])), 0).unwrap_err(), "Motion3 segment type is unsupported");
        assert_eq!(curve_points(&broken(json!([0, 1, "a", 1, 1])), 0).unwrap_err(), "Motion3 segment tag is not numeric");
        assert_eq!(curve_points(&motion, 9).unwrap_err(), "Motion3 curve index is out of range");
        assert_eq!(curve_points(&json!({"Curves": [{"Id": "X"}]}), 0).unwrap_err(), "Motion3 curve segments are malformed");
    }

    #[test]
    fn the_clip_end_is_the_larger_of_the_duration_and_the_last_point() {
        assert_eq!(effective_clip_end(&fixture()), 2.0);
        let mut short = fixture();
        short["Meta"]["Duration"] = json!(0.5);
        assert_eq!(effective_clip_end(&short), 2.0);
        short["Meta"]["Duration"] = json!(9);
        assert_eq!(effective_clip_end(&short), 9.0);
        assert_eq!(effective_clip_end(&json!({})), 0.0);
    }

    fn parameters() -> Vec<LeafParameter> {
        vec![
            LeafParameter { uuid: 17, name: "Move".into(), is_vec2: true },
            LeafParameter { uuid: 18, name: "Blink".into(), is_vec2: false },
        ]
    }

    #[test]
    fn binding_choices_are_checked_and_edit_the_rows() {
        let motion = fixture();
        assert_eq!(check_binding(&motion, &parameters(), "Linear", 17, 1), Ok(()));
        assert_eq!(check_binding(&motion, &parameters(), "Linear", 18, 0), Ok(()));
        let err = |id: &str, parameter: u32, axis: i64| check_binding(&motion, &parameters(), id, parameter, axis).unwrap_err();
        assert_eq!(err("Opacity", 17, 0), "Select a Parameter curve with an external Motion3 ID.");
        assert_eq!(err("", 17, 0), "Select a Parameter curve with an external Motion3 ID.");
        assert_eq!(err("Linear", 0, 0), "Choose an existing parameter UUID.");
        assert_eq!(err("Linear", 99, 0), "Choose an existing parameter UUID.");
        assert_eq!(err("Linear", 18, 1), "This 1D parameter only supports X.");
        assert_eq!(err("Linear", 17, 2), "Axis must be X or Y.");

        let rows = json!([{"id": "Bezier", "parameter": 18, "axis": 0, "future": true}]);
        let added = bindings_with(&rows, "Linear", Some((17, 1))).unwrap();
        assert_eq!(added, json!([{"id": "Bezier", "parameter": 18, "axis": 0, "future": true}, {"id": "Linear", "parameter": 17, "axis": 1}]));
        let replaced = bindings_with(&added, "Bezier", Some((17, 0))).unwrap();
        assert_eq!(replaced[0], json!({"id": "Bezier", "parameter": 17, "axis": 0, "future": true}), "unknown fields are kept");
        let removed = bindings_with(&replaced, "Linear", None).unwrap();
        assert_eq!(removed, json!([{"id": "Bezier", "parameter": 17, "axis": 0, "future": true}]));
        assert_eq!(bindings_with(&removed, "Missing", None).unwrap(), removed);
        assert_eq!(bindings_with(&json!({}), "Linear", None).unwrap_err(), "Reload bindings before editing this Motion3 mapping.");
        assert_eq!(bindings_with(&json!([1]), "Linear", Some((17, 0))).unwrap(), json!([1, {"id": "Linear", "parameter": 17, "axis": 0}]));
        assert_eq!(binding_for(&removed, "Bezier").unwrap()["parameter"], 17);
    }

    // ---- the panel on a real controller

    struct Rig {
        controller: EditorController,
        panel: Motion3Panel,
        harness: Harness,
        looping: bool,
        dir: std::path::PathBuf,
        parameter: u64,
    }

    impl Rig {
        fn new(name: &str) -> Self {
            let dir = temp_dir(name);
            let mut controller = EditorController::new();
            let made = controller.core_request(&json!({"op": "parameter.create", "name": "Move", "dimensions": 2, "min": [-10, -10], "max": [10, 10]}));
            assert_eq!(made["succeeded"], true, "{made}");
            let parameter = made["result"]["uuid"].as_u64().unwrap();
            std::fs::write(dir.join("wave.motion3.json"), fixture().to_string()).unwrap();
            let mut harness = Harness::new();
            harness.screen = egui::vec2(900.0, 5000.0);
            Self { controller, panel: Motion3Panel::new(), harness, looping: false, dir, parameter }
        }

        fn draw(&mut self) -> crate::editor_test_support::Out {
            let (panel, controller, looping) = (&mut self.panel, &mut self.controller, &mut self.looping);
            self.harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        panel.show(ui, controller, looping);
                    });
                });
            });
            let (panel, controller, looping) = (&mut self.panel, &mut self.controller, &mut self.looping);
            self.harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        panel.show(ui, controller, looping);
                    });
                });
            })
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> crate::editor_test_support::Out {
            let (panel, controller, looping) = (&mut self.panel, &mut self.controller, &mut self.looping);
            self.harness.frame(events, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| { panel.show(ui, controller, looping); });
                });
            })
        }

        fn number_text(&mut self, label: &str, raw: &str) -> crate::editor_test_support::Out {
            self.click(Role::SpinButton, label);
            let key = |pressed| egui::Event::Key { key:egui::Key::A, physical_key:None, pressed,
                repeat:false, modifiers:egui::Modifiers::COMMAND };
            self.frame(vec![key(true),key(false),egui::Event::Text(raw.into())]);
            self.frame(Vec::new())
        }

        fn choose(&mut self, label: &str, choice: &str) {
            let output = self.click(Role::ComboBox, label);
            let role = output.iter().find(|(_,node)| crate::editor_test_support::name_of(&output,node).as_deref()==Some(choice))
                .unwrap_or_else(|| panic!("missing choice {choice}")).1.role();
            self.click(role, choice);
        }

        fn draft_binding(&mut self) {
            self.choose("INX parameter", &format!("Move ({})", self.parameter));
            self.choose("Axis", "Y");
            self.click(Role::Button, "Add binding draft");
            assert!(self.panel.bindings.as_ref().unwrap().dirty());
        }

        fn click_observing(&mut self, label: &str, mut observe: impl FnMut(&Motion3Panel, &EditorController)) {
            let (panel,controller,looping) = (&mut self.panel,&mut self.controller,&mut self.looping);
            self.harness.click(Role::Button,label,|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| {
                    egui::ScrollArea::vertical().show(ui,|ui| {
                        panel.show(ui,controller,looping);
                        observe(panel,controller);
                    });
                });
            });
        }

        fn click(&mut self, role: Role, label: &str) -> crate::editor_test_support::Out {
            let (panel, controller, looping) = (&mut self.panel, &mut self.controller, &mut self.looping);
            self.harness.click(role, label, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        panel.show(ui, controller, looping);
                    });
                });
            })
        }

        fn import(&mut self) {
            self.panel.import_name = "Wave".into();
            self.panel.import_path = self.dir.join("wave.motion3.json").display().to_string();
            self.click(Role::Button, "Import Motion3");
        }

        fn motion(&mut self) -> Value {
            let response = self.controller.core_request(&json!({"op": "motion3.read", "name": "Wave"}));
            response["result"].clone()
        }

        fn snapshot(&self) -> Value {
            self.controller.snapshot().clone()
        }
    }

    #[test]
    fn every_control_of_the_panel_has_a_name_in_each_state() {
        let mut rig = Rig::new("motion3-names");
        let output = rig.draw();
        assert!(has(&output, Role::Button, "Import Motion3") && has(&output, Role::Button, "Refresh Motion3 list"));
        assert!(has(&output, Role::TextInput, "Motion3 name") && has(&output, Role::TextInput, "Motion3 JSON path"));
        assert!(texts(&output).iter().any(|t| t == "No Motion3 motions are imported."));
        assert_all_named(&output, "empty panel");

        rig.import();
        assert_eq!(rig.panel.selected(), "Wave", "{}", rig.panel.error);
        let output = rig.draw();
        for label in [
            "Export Motion3", "Reload Motion3", "Apply point", "Reload point", "Discard point draft", "Add binding draft",
            "Remove binding draft", "Apply bindings", "Reload bindings", "Discard binding draft", "Sample curves",
            "Evaluate mapped pose", "Seek preview", "Play", "Stop / reset",
        ] {
            assert!(has(&output, Role::Button, label), "{label} in {:?}", texts(&output));
        }
        assert!(has(&output, Role::CheckBox, "Loop"));
        for label in ["Motion3", "Curve", "Logical point", "INX parameter"] {
            assert!(has(&output, Role::ComboBox, label), "{label}");
        }
        for label in ["Export path", "Time (seconds)", "Value", "Preview time (seconds)"] {
            assert!(texts(&output).iter().any(|t| t == label), "{label}");
        }
        let checked = assert_all_named(&output, "selected motion");
        assert!(checked >= 20, "{checked}");
    }

    #[test]
    fn importing_selecting_and_listing_work_and_a_bad_path_reports_without_changing_anything() {
        let mut rig = Rig::new("motion3-import");
        rig.panel.import_name = "Wave".into();
        rig.panel.import_path = rig.dir.join("missing.json").display().to_string();
        let before = rig.snapshot();
        rig.click(Role::Button, "Import Motion3");
        assert!(rig.panel.error.contains("could not open Motion3"), "{}", rig.panel.error);
        assert_eq!(rig.snapshot(), before);
        rig.import();
        assert_eq!(rig.panel.status, "Motion3 imported.");
        assert_eq!(motion_names(&rig.snapshot()), ["Wave"]);
        rig.click(Role::Button, "Refresh Motion3 list");
        assert_eq!(rig.panel.status, "Motion3 list refreshed (1).");
        // Importing the same name again is refused by the session.
        rig.click(Role::Button, "Import Motion3");
        assert!(rig.panel.error.contains("already exists"), "{}", rig.panel.error);
    }

    #[test]
    fn motion3_discard_observation_is_pure_and_refuses_busy_or_native_targets() {
        let mut rig = Rig::new("motion3-discard-observation");
        let before = rig.snapshot();
        let unopened = rig.panel.input_snapshot(&before);
        for _ in 0..5 { assert_eq!(rig.panel.input_snapshot(&before), unopened); }
        assert!(rig.panel.selection_epoch.is_none() && rig.panel.point.is_none() && rig.panel.bindings.is_none());
        assert!(unopened["actions"].as_array().unwrap().iter().all(|action| action["identity"].is_null()));
        rig.import(); rig.draw(); rig.number_text("Value", "never-disclose-motion3-input");
        let before = rig.snapshot();
        let observed = rig.panel.input_snapshot(&before);
        for secret in ["never-disclose-motion3-input", "Wave", "wave.motion3.json"] { assert!(!observed.to_string().contains(secret)); }
        assert_eq!(observed["owners"]["point"]["valid"], false);
        let identity = rig.panel.input_identity(Motion3InputAction::DiscardPoint).unwrap();
        let target = rig.panel.capture_discard_target(Motion3InputAction::DiscardPoint, &identity, &before).unwrap();
        assert!(!format!("{target:?}").contains("Wave"));
        assert_eq!(rig.panel.input_snapshot(&before), observed);
        for native in [false, true] {
            let mut unavailable = before.clone();
            if native { unavailable["motion3Library"] = json!({}); } else { unavailable["deformPending"] = json!(true); }
            assert_eq!(rig.panel.capture_discard_target(Motion3InputAction::DiscardPoint, &identity, &unavailable), Err(InputRefusal::Unavailable));
            assert!(rig.panel.input_snapshot(&unavailable)["actions"].as_array().unwrap().iter().all(|action| action["identity"].is_null()));
        }
        assert_eq!(rig.snapshot(), before);
    }

    #[test]
    fn motion3_discard_no_buffer_reload_and_point_target_are_independent() {
        let mut rig = Rig::new("motion3-discard-empty-bindings");
        rig.import(); rig.draw();
        let before = rig.snapshot();
        let point_id = rig.panel.input_identity(Motion3InputAction::DiscardPoint).unwrap();
        let point = rig.panel.capture_discard_target(Motion3InputAction::DiscardPoint, &point_id, &before).unwrap();
        rig.panel.bindings = None; rig.panel.bindings_epoch = None;
        let identity = rig.panel.input_identity(Motion3InputAction::ReloadBindings).unwrap();
        assert_eq!(rig.panel.capture_discard_target(Motion3InputAction::ReloadBindings, &point_id, &before), Err(InputRefusal::StaleInput));
        let target = rig.panel.capture_discard_target(Motion3InputAction::ReloadBindings, &identity, &before).unwrap();
        let observed = rig.panel.input_snapshot(&before);
        assert_eq!(observed["owners"]["bindings"]["retained"], false);
        let outcome = rig.panel.discard_if_current(&target, &mut rig.controller).unwrap();
        assert_eq!(outcome.value()["state"], "bindings_reloaded");
        assert_eq!(outcome.value()["inputEffects"]["point"], false);
        assert!(rig.panel.bindings.is_some());
        assert_eq!(rig.panel.check_discard_target(&point, &before), Ok(()));
        assert_eq!(rig.panel.check_discard_target(&target, &before), Err(InputRefusal::StaleInput));
        let identity = rig.panel.input_identity(Motion3InputAction::DiscardBindings).unwrap();
        let bindings = rig.panel.capture_discard_target(Motion3InputAction::DiscardBindings, &identity, &before).unwrap();
        assert_eq!(rig.panel.discard_if_current(&point, &mut rig.controller).unwrap().value()["state"], "point_discarded");
        assert_eq!(rig.panel.check_discard_target(&bindings, &before), Ok(()));
        assert_eq!(rig.snapshot(), before);
    }

    #[test]
    fn motion3_discard_missing_point_reload_refuses_before_discard_removes_it() {
        let mut rig = Rig::new("motion3-discard-point-missing");
        rig.import(); rig.draw(); rig.draft_binding(); rig.number_text("Value", "pending-point");
        assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"], true);
        let before = rig.snapshot();
        let identity = rig.panel.input_identity(Motion3InputAction::ReloadPoint).unwrap();
        assert_eq!(rig.panel.capture_discard_target(Motion3InputAction::ReloadPoint, &identity, &before), Err(InputRefusal::Unavailable));
        let identity = rig.panel.input_identity(Motion3InputAction::DiscardPoint).unwrap();
        let target = rig.panel.capture_discard_target(Motion3InputAction::DiscardPoint, &identity, &before).unwrap();
        let bindings = rig.panel.bindings.as_ref().unwrap().rows.clone();
        assert_eq!(rig.panel.discard_if_current(&target, &mut rig.controller).unwrap().value()["state"], "point_discarded");
        assert!(rig.panel.point.is_none());
        assert_eq!(rig.panel.bindings.as_ref().unwrap().rows, bindings);
        assert_eq!(rig.snapshot(), before);
    }

    #[test]
    fn motion3_discard_point_reload_reports_real_partial_effect_after_undo_and_reimport() {
        let mut rig = Rig::new("motion3-discard-partial-point");
        rig.import(); rig.draw();
        let before = rig.snapshot(); let mut ignored = Outcome::default();
        rig.panel.perform(Click::Point(1), &mut rig.controller, &before, &mut ignored);
        rig.draw(); rig.draft_binding(); rig.number_text("Value", "pending-removed-point");
        assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"], true);
        let short = json!({"Version":3,"Meta":{"Duration":2,"Fps":30,"Loop":true,"AreBeziersRestricted":false,
            "CurveCount":1,"TotalSegmentCount":0,"TotalPointCount":1},
            "Curves":[{"Target":"Parameter","Id":"Linear","Segments":[0,2]}]});
        let path = rig.dir.join("short.motion3.json"); std::fs::write(&path, short.to_string()).unwrap();
        let imported = rig.controller.core_request(&json!({"op":"motion3.import","name":"Wave","path":path}));
        assert_eq!(imported["succeeded"], true, "{imported}");
        let before = rig.snapshot();
        let identity = rig.panel.input_identity(Motion3InputAction::ReloadPoint).unwrap();
        let target = rig.panel.capture_discard_target(Motion3InputAction::ReloadPoint, &identity, &before).unwrap();
        let bindings = rig.panel.bindings.as_ref().unwrap().rows.clone();
        let cache = rig.panel.motion.clone();
        let outcome = rig.panel.discard_if_current(&target, &mut rig.controller).unwrap().value();
        assert_eq!(outcome["state"], "native_error");
        assert_eq!(outcome["inputEffects"], json!({"point":true,"bindings":false,"cache":false,"chooser":false}));
        assert!(rig.panel.point.is_none());
        assert_eq!(rig.panel.bindings.as_ref().unwrap().rows, bindings);
        assert_eq!(rig.panel.motion, cache);
        assert!(!rig.panel.error.is_empty());
        assert!(!outcome.to_string().contains("pending-removed-point"));
        assert_eq!(rig.snapshot(), before);
    }

    #[test]
    fn motion3_discard_owner_epochs_preserve_unrelated_input_and_stable_idle() {
        let mut rig = Rig::new("motion3-discard-owner-epochs");
        assert!(rig.panel.input_identity(Motion3InputAction::ReloadMotion).is_none());
        rig.import(); rig.draw();
        let before = rig.snapshot();
        let point = rig.panel.input_identity(Motion3InputAction::DiscardPoint).unwrap();
        rig.draft_binding();
        assert_eq!(rig.panel.input_identity(Motion3InputAction::DiscardPoint).as_ref(), Some(&point));
        let bindings = rig.panel.input_identity(Motion3InputAction::DiscardBindings).unwrap();
        rig.number_text("Value", "2.000000");
        assert!(!rig.panel.point.as_ref().unwrap().dirty());
        assert_ne!(rig.panel.input_identity(Motion3InputAction::DiscardPoint).as_ref(), Some(&point));
        assert_eq!(rig.panel.input_identity(Motion3InputAction::DiscardBindings).as_ref(), Some(&bindings));
        let point = rig.panel.input_identity(Motion3InputAction::DiscardPoint).unwrap();
        for _ in 0..3 { rig.draw(); }
        assert_eq!(rig.panel.input_identity(Motion3InputAction::DiscardPoint).as_ref(), Some(&point));
        assert_eq!(rig.panel.input_identity(Motion3InputAction::DiscardBindings).as_ref(), Some(&bindings));
        let mut outcome = Outcome::default();
        rig.panel.perform(Click::ReloadPoint, &mut rig.controller, &before, &mut outcome);
        assert_ne!(rig.panel.input_identity(Motion3InputAction::DiscardPoint).as_ref(), Some(&point));
        assert_eq!(rig.panel.input_identity(Motion3InputAction::DiscardBindings).as_ref(), Some(&bindings));
        assert_eq!(rig.snapshot(), before);
    }

    #[test]
    fn motion3_discard_chooser_following_invalidates_once_after_zero_reset() {
        let mut rig = Rig::new("motion3-discard-chooser-follow");
        rig.import(); rig.draw(); rig.draft_binding();
        rig.click(Role::Button, "Apply bindings"); rig.draw();
        let before = rig.snapshot();
        let point = rig.panel.input_identity(Motion3InputAction::DiscardPoint).unwrap();
        let mut outcome = Outcome::default();
        rig.panel.perform(Click::DiscardBindings, &mut rig.controller, &before, &mut outcome);
        assert_eq!((rig.panel.bind_parameter, rig.panel.bind_axis), (0,0));
        let reset = rig.panel.input_identity(Motion3InputAction::DiscardBindings).unwrap();
        assert_eq!(rig.panel.input_identity(Motion3InputAction::DiscardBindings).as_ref(), Some(&reset));
        rig.draw();
        assert_eq!(rig.panel.bind_parameter, rig.parameter as u32);
        assert_ne!(rig.panel.input_identity(Motion3InputAction::DiscardBindings).as_ref(), Some(&reset));
        let settled = rig.panel.input_identity(Motion3InputAction::DiscardBindings).unwrap();
        rig.draw();
        assert_eq!(rig.panel.input_identity(Motion3InputAction::DiscardBindings).as_ref(), Some(&settled));
        assert_eq!(rig.panel.input_identity(Motion3InputAction::DiscardPoint).as_ref(), Some(&point));
        assert_eq!(rig.snapshot(), before);
    }

    #[test]
    fn motion3_discard_hidden_missing_bindings_uses_snapshot_without_point_sync() {
        let mut rig = Rig::new("motion3-discard-hidden-missing");
        rig.import(); rig.draw(); rig.draft_binding(); rig.number_text("Value", "pending-point");
        let point = rig.panel.point_epoch;
        let motion = rig.panel.motion.clone();
        let baseline = rig.panel.point.as_ref().unwrap().baseline.clone();
        assert!(!rig.panel.missing);
        rig.controller.allow_replace_unsaved(true);
        assert_eq!(rig.controller.core_request(&json!({"op":"new"}))["succeeded"], true);
        let before = rig.snapshot();
        let mut outcome = Outcome::default();
        rig.panel.perform(Click::DiscardBindings, &mut rig.controller, &before, &mut outcome);
        assert!(rig.panel.error.is_empty());
        assert_eq!(rig.panel.bindings.as_ref().unwrap().rows, json!([]));
        assert_eq!(rig.panel.point_epoch, point);
        assert_eq!(rig.panel.motion, motion);
        assert_eq!(rig.panel.point.as_ref().unwrap().baseline, baseline);
        assert!(rig.panel.point.as_ref().unwrap().values().is_err());
        assert!(!rig.panel.point.as_ref().unwrap().conflict && !rig.panel.missing);
        assert_eq!(rig.snapshot(), before);
    }

    #[test]
    fn motion3_raw_apply_validates_both_fields_and_retains_unfinished_input() {
        for invalid in ["Time (seconds)", "Value"] {
            let mut rig = Rig::new(&format!("motion3-raw-partial-{invalid}"));
            rig.import(); rig.draw();
            let valid = if invalid == "Time (seconds)" { "Value" } else { "Time (seconds)" };
            let value = if valid == "Value" { "5.25" } else { "0.25" };
            rig.number_text(valid, value);
            let shown = rig.number_text(invalid, "unfinished-motion3-number");
            assert!(texts(&shown).iter().any(|text|text=="unfinished-motion3-number"));
            assert!(rig.panel.has_draft());
            let before = rig.snapshot();
            rig.click(Role::Button, "Apply point");
            assert_eq!(rig.snapshot(), before, "{invalid}: no partial commit may ignore the other input");
            assert!(rig.panel.has_draft() && !rig.panel.error.is_empty());
            assert!(texts(&rig.draw()).iter().any(|text|text=="unfinished-motion3-number"));
        }
    }

    #[test]
    fn motion3_raw_clean_refresh_replaces_the_previous_editing_text() {
        let mut rig = Rig::new("motion3-raw-clean-refresh"); rig.import(); rig.draw();
        let shown = rig.number_text("Value", "2.0000000000000");
        assert!(texts(&shown).iter().any(|text|text=="2.0000000000000"));
        assert!(!rig.panel.has_draft());
        assert_eq!(rig.controller.core_request(&json!({"op":"motion3.point.set", "name":"Wave",
            "curve":0,"point":0,"value":9.5}))["succeeded"], true);
        let before = rig.snapshot(); let output = rig.draw();
        assert_eq!(rig.panel.point.as_ref().unwrap().value.value().unwrap(), 9.5);
        assert!(!rig.panel.has_draft());
        assert!(!texts(&output).iter().any(|text|text=="2.0000000000000"));
        rig.click(Role::SpinButton, "Value");
        let key = |pressed|egui::Event::Key {key:egui::Key::End,physical_key:None,pressed,repeat:false,
            modifiers:egui::Modifiers::NONE};
        rig.frame(vec![key(true),key(false),egui::Event::Text("0".into())]); rig.frame(Vec::new());
        assert_eq!(rig.panel.point.as_ref().unwrap().value.value().unwrap(), 9.5);
        assert!(!rig.panel.has_draft()); assert_eq!(rig.snapshot(), before);
    }

    #[test]
    fn motion3_raw_numbers_keep_finite_grammar_and_refuse_nonfinite_input() {
        for (field, raw, expected) in [("Time (seconds)"," 0 . 0 ",Some(0.0)),("Time (seconds)","−0.5",Some(-0.5)),
            ("Time (seconds)","1e2",Some(100.0)),("Time (seconds)","NaN",None),("Time (seconds)","inf",None),
            ("Value","2.0000000000000",Some(2.0)),("Value","0.1234567890123456",Some(0.1234567890123456)),
            ("Value","1e-7",Some(1e-7)),("Value","1e308",Some(1e308)),("Value","NaN",None),("Value","inf",None)] {
            let mut rig = Rig::new(&format!("motion3-raw-grammar-{field}-{raw}")); rig.import(); rig.draw();
            let before = rig.snapshot(); rig.number_text(field, raw);
            assert_eq!(rig.snapshot(), before);
            if let Some(expected) = expected {
                let point = rig.panel.point.as_ref().unwrap().values().unwrap();
                assert_eq!(if field=="Value" {point.value} else {point.time}, expected, "{field} {raw}");
                assert_eq!(rig.panel.has_draft(), expected != if field=="Value" {2.0} else {0.0});
            } else {
                rig.click(Role::Button,"Apply point");
                assert_eq!(rig.snapshot(), before);
                assert!(rig.panel.has_draft() && !rig.panel.error.is_empty());
                assert!(texts(&rig.draw()).iter().any(|text|text==raw), "{field} {raw}: preserve the actual nonfinite input");
            }
        }
    }

    #[test]
    fn motion3_raw_keyboard_keeps_focus_when_a_draft_notice_appears() {
        for (field, initial, suffix) in [("Time (seconds)","0.2","5"),("Value","3","4")] {
            let mut rig = Rig::new(&format!("motion3-raw-incremental-{field}")); rig.import(); rig.draw();
            let before = rig.snapshot(); rig.click(Role::SpinButton, field);
            let focus = rig.harness.ctx.memory(|memory|memory.focused()).unwrap();
            let key = |key, pressed, modifiers|egui::Event::Key {key,physical_key:None,pressed,repeat:false,modifiers};
            rig.frame(vec![key(egui::Key::A,true,egui::Modifiers::COMMAND),key(egui::Key::A,false,egui::Modifiers::COMMAND),
                egui::Event::Text(initial.into())]); rig.frame(Vec::new());
            assert_eq!(rig.harness.ctx.memory(|memory|memory.focused()), Some(focus), "{field}: keep the active editor after its first change");
            rig.frame(vec![key(egui::Key::End,true,egui::Modifiers::NONE),key(egui::Key::End,false,egui::Modifiers::NONE),
                egui::Event::Text(suffix.into())]); rig.frame(Vec::new());
            let expected = format!("{initial}{suffix}").parse::<f64>().unwrap();
            let point = rig.panel.point.as_ref().unwrap().values().unwrap();
            assert_eq!(if field=="Value" {point.value} else {point.time}, expected);
            assert_eq!(rig.snapshot(), before);
        }
    }

    #[test]
    fn motion3_raw_focus_alone_preserves_loaded_precision_and_clean_state() {
        for (field, slot) in [("Time (seconds)",0),("Value",1)] {
            let mut rig = Rig::new(&format!("motion3-raw-precise-focus-{field}"));
            let mut motion = fixture(); motion["Curves"][0]["Segments"][slot] = json!(0.1234567890123456);
            std::fs::write(rig.dir.join("wave.motion3.json"), motion.to_string()).unwrap();
            rig.import(); rig.draw(); let before = rig.snapshot();
            rig.click(Role::SpinButton, field);
            let key = |pressed|egui::Event::Key {key:egui::Key::Tab,physical_key:None,pressed,repeat:false,
                modifiers:egui::Modifiers::NONE};
            rig.frame(vec![key(true),key(false)]); rig.frame(Vec::new()); rig.frame(Vec::new());
            let point = rig.panel.point.as_ref().unwrap().values().unwrap();
            assert_eq!(if field=="Value" {point.value} else {point.time}, 0.1234567890123456);
            assert!(!rig.panel.has_draft()); assert_eq!(rig.snapshot(), before);
        }
    }

    #[test]
    fn motion3_raw_export_and_selection_controls_protect_unfinished_point_input() {
        let mut observed = Vec::new();
        for field in ["Time (seconds)", "Value"] {
            let mut rig = Rig::new(&format!("motion3-raw-export-{field}")); rig.import();
            let path = rig.dir.join("exported.motion3.json");
            rig.panel.export_path = path.to_string_lossy().into_owned(); rig.draw();
            let original = std::fs::read(rig.dir.join("wave.motion3.json")).unwrap();
            let output = rig.number_text(field, "unfinished-export-input");
            assert!(texts(&output).iter().any(|text|text=="unfinished-export-input"));
            let disabled = [(Role::ComboBox,"Motion3"),(Role::ComboBox,"Curve"),(Role::ComboBox,"Logical point"),
                (Role::Button,"Export Motion3"),(Role::Button,"Reload Motion3")].into_iter().all(|(role,label)|
                    crate::editor_test_support::find(&output,role,label).unwrap().is_disabled());
            let before = rig.snapshot(); rig.click(Role::Button, "Export Motion3");
            assert_eq!(rig.snapshot(), before);
            assert_eq!(std::fs::read(rig.dir.join("wave.motion3.json")).unwrap(), original);
            observed.push(json!({"field":field,"fileWritten":path.exists(),"controlsDisabled":disabled,
                "rawAfter":texts(&rig.draw()).iter().any(|text|text=="unfinished-export-input"),"draft":rig.panel.has_draft()}));
        }
        assert!(observed.iter().all(|row|row["fileWritten"]==false && row["controlsDisabled"]==true
            && row["rawAfter"]==true && row["draft"]==true), "{observed:?}");
    }

    #[test]
    fn motion3_raw_binding_actions_preserve_unfinished_point_input_and_unknown_rows() {
        let mut rig = Rig::new("motion3-raw-binding-sibling"); rig.import();
        let unknown = json!({"id":"Bezier","parameter":rig.parameter,"axis":0,"future":{"keep":true}});
        assert_eq!(rig.controller.core_request(&json!({"op":"motion3.bind","name":"Wave",
            "bindings":[unknown.clone()],"preserve_unknown":true}))["succeeded"],true);
        rig.draw(); rig.draft_binding(); rig.number_text("Value","pending-binding-sibling");
        let baseline = rig.panel.point.as_ref().unwrap().baseline.clone();
        let start = rig.snapshot()["revision"].as_u64().unwrap(); let mut applied = 0;
        rig.click_observing("Apply bindings",|panel,controller| {
            if controller.snapshot()["revision"].as_u64().unwrap()>start {
                applied += 1;
                let point = panel.point.as_ref().unwrap();
                assert!(point.values().is_err() && point.baseline==baseline && !point.conflict);
                assert!(!panel.bindings.as_ref().unwrap().dirty());
                assert_eq!(controller.snapshot()["model"]["live2d"]["motionBindings"]["Wave"][0],unknown);
            }
        });
        assert!(applied>0); assert_eq!(rig.snapshot()["revision"].as_u64().unwrap(),start+1);
        let before = rig.snapshot();
        for action in ["Reload bindings","Discard binding draft"] {
            rig.click(Role::Button,"Remove binding draft");
            assert!(rig.panel.bindings.as_ref().unwrap().dirty());
            rig.click(Role::Button,action);
            assert!(!rig.panel.bindings.as_ref().unwrap().dirty());
            assert!(rig.panel.point.as_ref().unwrap().values().is_err());
            assert_eq!(rig.panel.point.as_ref().unwrap().baseline,baseline);
            assert!(texts(&rig.draw()).iter().any(|text|text=="pending-binding-sibling"));
            assert_eq!(rig.snapshot(),before);
        }
    }

    #[test]
    fn motion3_raw_point_actions_preserve_the_binding_draft_in_each_invocation() {
        for action in ["Apply point","Reload point","Discard point draft"] {
            let mut rig = Rig::new(&format!("motion3-raw-point-sibling-{action}")); rig.import(); rig.draw(); rig.draft_binding();
            let binding = rig.panel.bindings.as_ref().unwrap().clone();
            let chooser = (rig.panel.bind_parameter,rig.panel.bind_axis);
            rig.number_text("Value",if action=="Apply point" {"9.5"} else {"pending-point-sibling"});
            let before = rig.snapshot(); let start = before["revision"].as_u64().unwrap(); let mut committed = 0;
            rig.click_observing(action,|panel,controller| {
                assert_eq!(panel.bindings.as_ref().unwrap(),&binding);
                assert_eq!((panel.bind_parameter,panel.bind_axis),chooser);
                if controller.snapshot()["revision"].as_u64().unwrap()>start {
                    committed += 1; assert!(!panel.point.as_ref().unwrap().dirty());
                }
            });
            assert_eq!(committed>0,action=="Apply point");
            assert!(rig.panel.bindings.as_ref().unwrap().dirty());
            assert!(!rig.panel.point.as_ref().unwrap().dirty());
            assert_eq!(rig.panel.point.as_ref().unwrap().values().unwrap().value,if action=="Apply point" {9.5}else{2.0});
            assert!(!texts(&rig.draw()).iter().any(|text|text=="pending-point-sibling"));
            if action!="Apply point" {assert_eq!(rig.snapshot(),before);}
        }
    }

    #[test]
    fn motion3_raw_backend_and_partial_refusals_preserve_the_existing_redo_branch() {
        for raw in ["−0.5","-"] {
            let mut rig = Rig::new(&format!("motion3-raw-redo-{raw}")); rig.import(); rig.draw();
            rig.number_text("Value","9.5"); rig.click(Role::Button,"Apply point");
            let applied = rig.motion();
            assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"],true); rig.draw();
            rig.number_text("Value","5.25"); rig.number_text("Time (seconds)",raw);
            let before = rig.snapshot(); assert_eq!(before["canRedo"],true);
            rig.click(Role::Button,"Apply point");
            assert_eq!(rig.snapshot(),before);
            assert!(rig.panel.has_draft() && !rig.panel.error.is_empty());
            if raw=="−0.5" {assert!(rig.panel.error.contains("nonnegative"));}
            assert!(texts(&rig.draw()).iter().any(|text|text==raw));
            assert_eq!(rig.controller.core_request(&json!({"op":"redo"}))["succeeded"],true);
            assert_eq!(rig.motion(),applied);
        }
    }

    #[test]
    fn motion3_raw_single_member_apply_keeps_other_precision_with_history_and_reopen() {
        for (field,other_slot,edited_slot,new_value) in [("Time (seconds)",1,0,0.25),("Value",0,1,5.25)] {
            let mut rig = Rig::new(&format!("motion3-raw-precision-save-{field}"));
            let mut fixture = fixture(); fixture["Curves"][0]["Segments"][other_slot]=json!(0.1234567890123456);
            fixture["Meta"]["AreBeziersRestricted"]=json!(field=="Value"); fixture["future"]=json!({"keep":true});
            std::fs::write(rig.dir.join("wave.motion3.json"),fixture.to_string()).unwrap(); rig.import(); rig.draw();
            let original = rig.motion(); let mut expected = original.clone(); expected["Curves"][0]["Segments"][edited_slot]=json!(new_value);
            let start = rig.snapshot()["revision"].as_u64().unwrap();
            rig.number_text(field,&new_value.to_string()); rig.click(Role::Button,"Apply point");
            assert_eq!(rig.snapshot()["revision"].as_u64().unwrap(),start+1);
            assert_eq!(rig.motion(),expected); assert!(!rig.panel.has_draft());
            assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"],true); assert_eq!(rig.motion(),original);
            assert_eq!(rig.controller.core_request(&json!({"op":"redo"}))["succeeded"],true); assert_eq!(rig.motion(),expected);
            let path = rig.dir.join("edited.inx");
            assert_eq!(rig.controller.core_request(&json!({"op":"save","path":path}))["succeeded"],true);
            let mut reopened = EditorController::new();
            assert_eq!(reopened.core_request(&json!({"op":"open","path":path}))["succeeded"],true);
            assert_eq!(reopened.core_request(&json!({"op":"motion3.read","name":"Wave"}))["result"],expected);
        }
    }

    #[test]
    fn motion3_raw_all_logical_point_kinds_keep_unfinished_input_until_reload() {
        for (curve,index) in [(0,0),(0,1),(1,1),(1,2),(1,3),(2,1),(3,1)] {
            for field in ["Time (seconds)","Value"] {
                let mut rig = Rig::new(&format!("motion3-raw-kind-{curve}-{index}-{field}")); rig.import(); rig.draw();
                let motion = rig.motion();
                rig.choose("Curve",&curve_title(&motion["Curves"][curve],curve));
                let point = curve_points(&motion,curve).unwrap()[index].clone();
                rig.choose("Logical point",&point_title(&point));
                let before = rig.snapshot(); rig.number_text(field,"pending-point-kind");
                rig.click(Role::Button,"Apply point");
                assert_eq!(rig.snapshot(),before); assert!(rig.panel.has_draft());
                assert!(texts(&rig.draw()).iter().any(|text|text=="pending-point-kind"));
                rig.click(Role::Button,"Reload point");
                let loaded = rig.panel.point.as_ref().unwrap();
                assert_eq!((loaded.curve,loaded.number),(curve,index));
                assert_eq!(loaded.values().unwrap(),PointValues {time:point.time,value:point.value});
                assert!(!rig.panel.has_draft()); assert_eq!(rig.snapshot(),before);
            }
        }
    }

    #[test]
    fn motion3_raw_stale_accessibility_targets_cannot_edit_a_reloaded_point() {
        let mut rig = Rig::new("motion3-raw-accessibility-reload"); rig.import();
        let output = rig.draw(); let target = output.iter().find(|(_,node)|node.role()==Role::SpinButton &&
            crate::editor_test_support::name_of(&output,node).as_deref()==Some("Value")).unwrap().0;
        rig.number_text("Value","pending-old-widget"); rig.click(Role::Button,"Reload point");
        let before = rig.snapshot();
        let event = |target|egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action:egui::accesskit::Action::SetValue,target,data:Some(egui::accesskit::ActionData::NumericValue(9.5)) });
        rig.frame(vec![event(target)]); rig.draw();
        assert_eq!(rig.panel.point.as_ref().unwrap().values().unwrap().value,2.0); assert!(!rig.panel.has_draft());
        let output = rig.draw(); let current = output.iter().find(|(_,node)|node.role()==Role::SpinButton &&
            crate::editor_test_support::name_of(&output,node).as_deref()==Some("Value")).unwrap().0;
        assert_ne!(current,target); rig.frame(vec![event(current)]);
        assert_eq!(rig.panel.point.as_ref().unwrap().values().unwrap().value,9.5); assert!(rig.panel.has_draft());
        assert_eq!(rig.snapshot(),before);
    }

    #[test]
    fn motion3_raw_keyboard_accessibility_and_shift_drag_keep_native_numeric_controls() {
        let mut rig = Rig::new("motion3-raw-gestures"); rig.import(); rig.draw(); let before = rig.snapshot();
        for (action,data,expected) in [(egui::accesskit::Action::SetValue,Some(egui::accesskit::ActionData::NumericValue(5.25)),5.25),
            (egui::accesskit::Action::Increment,None,5.26),(egui::accesskit::Action::Decrement,None,5.25)] {
            let output = rig.draw(); let target = output.iter().find(|(_,node)|node.role()==Role::SpinButton &&
                crate::editor_test_support::name_of(&output,node).as_deref()==Some("Value")).unwrap().0;
            rig.frame(vec![egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {action,target,data})]);
            assert_eq!(rig.panel.point.as_ref().unwrap().values().unwrap().value,expected);
        }
        rig.number_text("Value","-");
        let key = |key,pressed|egui::Event::Key {key,physical_key:None,pressed,repeat:false,modifiers:egui::Modifiers::NONE};
        rig.frame(vec![key(egui::Key::ArrowUp,true),key(egui::Key::ArrowUp,false)]);
        assert_eq!(rig.panel.point.as_ref().unwrap().values().unwrap().value,5.26);
        rig.frame(vec![key(egui::Key::ArrowDown,true),key(egui::Key::ArrowDown,false)]);
        assert_eq!(rig.panel.point.as_ref().unwrap().values().unwrap().value,5.25);
        rig.click(Role::SpinButton,"Time (seconds)"); rig.frame(vec![key(egui::Key::Tab,true),key(egui::Key::Tab,false)]);
        let select = |pressed|egui::Event::Key {key:egui::Key::A,physical_key:None,pressed,repeat:false,modifiers:egui::Modifiers::COMMAND};
        rig.frame(vec![select(true),select(false),egui::Event::Text("6.5".into())]);
        assert_eq!(rig.panel.point.as_ref().unwrap().values().unwrap().value,6.5); assert_eq!(rig.snapshot(),before);
        let mut deltas = Vec::new();
        for shift in [false,true] {
            let mut rig = Rig::new(&format!("motion3-raw-fine-drag-{shift}")); rig.import(); let output = rig.draw();
            let before = rig.snapshot(); let from = crate::editor_test_support::center(&output,Role::SpinButton,"Value");
            let modifiers = if shift {egui::Modifiers::SHIFT}else{egui::Modifiers::NONE};
            let press = |pos,pressed|egui::Event::PointerButton {pos,button:egui::PointerButton::Primary,pressed,modifiers};
            for events in [vec![egui::Event::PointerMoved(from),press(from,true)],
                vec![egui::Event::PointerMoved(from+egui::vec2(10.0,0.0))],vec![egui::Event::PointerMoved(from+egui::vec2(20.0,0.0))],
                vec![press(from+egui::vec2(20.0,0.0),false)],Vec::new()] {
                rig.harness.next_input=Some(Box::new(move|input|input.modifiers=modifiers)); rig.frame(events);
            }
            deltas.push(rig.panel.point.as_ref().unwrap().values().unwrap().value-2.0); assert_eq!(rig.snapshot(),before);
        }
        assert!(deltas[0]>deltas[1] && deltas[1]>0.0,"fine dragging: {deltas:?}");
    }

    #[test]
    fn motion3_raw_error_and_status_updates_keep_the_active_keyboard_input() {
        let mut rig = Rig::new("motion3-raw-status-focus"); rig.import(); rig.draw(); rig.number_text("Value","3");
        let before = rig.snapshot(); let focus = rig.harness.ctx.memory(|memory|memory.focused()).unwrap();
        for (click,suffix,expected,error) in [(Click::BindParameter(rig.parameter as u32),"4",34.0,false),
            (Click::Sample,"5",345.0,false),(Click::Export,"6",3456.0,true)] {
            let snapshot = rig.snapshot(); let mut outcome = Outcome::default();
            rig.panel.perform(click,&mut rig.controller,&snapshot,&mut outcome);
            let output = rig.frame(Vec::new());
            assert_eq!(rig.harness.ctx.memory(|memory|memory.focused()),Some(focus));
            if error {
                assert!(!rig.panel.error.is_empty()); assert!(texts(&output).contains(&rig.panel.error));
            } else if !rig.panel.status.is_empty() {assert!(texts(&output).contains(&rig.panel.status));}
            let key = |pressed|egui::Event::Key {key:egui::Key::End,physical_key:None,pressed,repeat:false,
                modifiers:egui::Modifiers::NONE};
            rig.frame(vec![key(true),key(false),egui::Event::Text(suffix.into())]); rig.frame(Vec::new());
            assert_eq!(rig.panel.point.as_ref().unwrap().values().unwrap().value,expected);
            assert_eq!(rig.snapshot(),before);
        }
    }

    #[test]
    fn motion3_raw_missing_motion_and_reset_preserve_or_replace_the_correct_owner() {
        let mut rig = Rig::new("motion3-raw-missing-reset"); rig.import(); rig.draw(); rig.draft_binding();
        rig.number_text("Value","pending-missing-point");
        let baseline = rig.panel.point.as_ref().unwrap().baseline.clone(); let bindings = rig.panel.bindings.as_ref().unwrap().rows.clone();
        rig.controller.allow_replace_unsaved(true);
        assert_eq!(rig.controller.core_request(&json!({"op":"new"}))["succeeded"],true); rig.draw();
        let before = rig.snapshot();
        assert!(rig.panel.point.as_ref().unwrap().conflict && rig.panel.bindings.as_ref().unwrap().conflict);
        let mut outcome = Outcome::default(); rig.panel.perform(Click::ReloadPoint,&mut rig.controller,&before,&mut outcome);
        assert_eq!(rig.panel.point.as_ref().unwrap().baseline,baseline);
        assert!(rig.panel.point.as_ref().unwrap().values().is_err());
        assert_eq!(rig.panel.bindings.as_ref().unwrap().rows,bindings);
        rig.click(Role::Button,"Discard point draft");
        assert!(rig.panel.point.is_none() && rig.panel.bindings.as_ref().unwrap().dirty());
        assert_eq!(rig.panel.selected(),"Wave");
        rig.click(Role::Button,"Discard binding draft"); rig.draw();
        assert_eq!(rig.panel.selected(),""); assert!(!rig.panel.has_draft()); assert_eq!(rig.snapshot(),before);
        rig.import(); rig.draw(); rig.number_text("Value","pending-reset-point"); rig.panel.reset(); rig.draw();
        assert!(!rig.panel.has_draft()); rig.choose("Motion3","Wave"); let output = rig.draw();
        assert_eq!(rig.panel.point.as_ref().unwrap().values().unwrap().value,2.0); assert!(!rig.panel.has_draft());
        assert!(!texts(&output).iter().any(|text|text=="pending-reset-point"));
    }

    #[test]
    fn a_point_draft_applies_as_one_undo_step_blocks_switching_and_detects_conflicts() {
        let mut rig = Rig::new("motion3-point");
        rig.import();
        rig.draw();
        let draft = rig.panel.point.as_ref().unwrap();
        assert_eq!((draft.time.value().unwrap(), draft.value.value().unwrap(), draft.kind.as_str()), (0.0, 2.0, "Initial point"));
        assert!(!rig.panel.has_draft());
        // Move to the endpoint of the Linear curve and change it.
        let motion = rig.motion();
        rig.panel.load_point(&motion, 0, 1).unwrap();
        rig.number_text("Value", "9.5");
        assert!(rig.panel.has_draft());
        let revision = rig.snapshot()["revision"].clone();
        rig.click(Role::Button, "Export Motion3");
        assert_eq!(rig.snapshot()["revision"], revision);
        rig.panel.export_path = rig.dir.join("out.json").display().to_string();
        rig.draw();
        // Export is not offered while a draft is open.
        assert!(!rig.dir.join("out.json").exists());

        rig.click(Role::Button, "Apply point");
        assert_eq!(rig.panel.status, "Motion3 point applied.", "{}", rig.panel.error);
        assert!(!rig.panel.has_draft());
        assert_eq!(rig.motion()["Curves"][0]["Segments"], json!([0, 2, 0, 1, 9.5]));
        assert_eq!(rig.snapshot()["revision"].as_u64().unwrap(), revision.as_u64().unwrap() + 1, "one revision per Apply");
        rig.controller.core_request(&json!({"op": "undo"}));
        assert_eq!(rig.motion()["Curves"][0]["Segments"], json!([0, 2, 0, 1, 6]), "one undo restores it");

        // A change made elsewhere turns an open draft into a conflict that cannot be applied.
        rig.draw();
        let motion = rig.motion();
        rig.panel.load_point(&motion, 0, 1).unwrap();
        rig.number_text("Time (seconds)", "1.5");
        rig.controller.core_request(&json!({"op": "motion3.point.set", "name": "Wave", "curve": 0, "point": 1, "value": 7.0}));
        rig.draw();
        assert!(rig.panel.point.as_ref().unwrap().conflict);
        let revision = rig.snapshot()["revision"].clone();
        rig.click(Role::Button, "Apply point");
        assert!(rig.panel.error.is_empty() || rig.panel.error.contains("stale"), "{}", rig.panel.error);
        assert_eq!(rig.snapshot()["revision"], revision, "the stale draft was not applied");
        rig.click(Role::Button, "Reload conflicted point");
        let reloaded = rig.panel.point.as_ref().unwrap();
        assert!(!reloaded.conflict && !rig.panel.has_draft());
        assert_eq!((reloaded.time.value().unwrap(), reloaded.value.value().unwrap()), (1.0, 7.0), "the document's point is back in the draft");

        // Non-finite input is refused at Apply.
        rig.number_text("Value", "NaN");
        let revision = rig.snapshot()["revision"].clone();
        rig.click(Role::Button, "Apply point");
        assert_eq!(rig.panel.error, "Point time and value must be finite numbers.");
        assert_eq!(rig.snapshot()["revision"], revision);
        rig.click(Role::Button, "Discard point draft");
        assert!(!rig.panel.has_draft());
    }

    #[test]
    fn bindings_are_drafted_applied_and_conflicts_are_caught() {
        let mut rig = Rig::new("motion3-bindings");
        rig.import();
        rig.draw();
        // Choose the Linear curve and the Move parameter on its Y axis.
        rig.panel.bind_parameter = rig.parameter as u32;
        rig.panel.bind_axis = 1;
        rig.click(Role::Button, "Add binding draft");
        assert_eq!(
            rig.panel.bindings.as_ref().unwrap().rows,
            json!([{"id": "Linear", "parameter": rig.parameter, "axis": 1}])
        );
        assert!(rig.panel.has_draft(), "an unapplied mapping is a draft");
        let revision = rig.snapshot()["revision"].clone();
        let output = rig.draw();
        assert!(texts(&output).iter().any(|t| t.starts_with("Linear -> ") && t.ends_with(" Y")), "{:?}", texts(&output));
        assert_eq!(rig.snapshot()["revision"], revision, "a draft changes nothing in the document");

        rig.click(Role::Button, "Apply bindings");
        assert_eq!(rig.panel.status, "Motion3 bindings applied.", "{}", rig.panel.error);
        assert!(!rig.panel.has_draft());
        assert_eq!(rig.snapshot()["model"]["live2d"]["motionBindings"]["Wave"], json!([{"id": "Linear", "parameter": rig.parameter, "axis": 1}]));
        assert_eq!(rig.snapshot()["revision"].as_u64().unwrap(), revision.as_u64().unwrap() + 1);

        // Remove draft, then a change elsewhere conflicts with it.
        rig.draw();
        rig.click(Role::Button, "Remove binding draft");
        assert_eq!(rig.panel.bindings.as_ref().unwrap().rows, json!([]));
        rig.controller.core_request(&json!({"op": "motion3.bind", "name": "Wave", "bindings": [{"id": "Linear", "parameter": rig.parameter, "axis": 0}]}));
        rig.draw();
        assert!(rig.panel.bindings.as_ref().unwrap().conflict);
        let revision = rig.snapshot()["revision"].clone();
        rig.click(Role::Button, "Apply bindings");
        assert_eq!(rig.snapshot()["revision"], revision);
        rig.click(Role::Button, "Reload conflicted bindings");
        assert!(!rig.panel.has_draft());
        assert_eq!(rig.panel.bindings.as_ref().unwrap().rows, json!([{"id": "Linear", "parameter": rig.parameter, "axis": 0}]));
        // A 2D parameter's axis choice and an unknown parameter are refused before any draft is made.
        rig.panel.bind_parameter = 4242;
        rig.click(Role::Button, "Update binding draft");
        assert_eq!(rig.panel.error, "Choose an existing parameter UUID.");
        assert!(!rig.panel.has_draft());
        // The Opacity curve is not a Parameter curve: no mapping is offered for it.
        let motion = rig.motion();
        rig.panel.load_point(&motion, 2, 0).unwrap();
        rig.panel.curve = 2;
        let output = rig.draw();
        assert!(texts(&output).iter().any(|t| t == "Only Parameter curves can be mapped to INX parameters."));
    }

    #[test]
    fn sampling_pose_seek_play_and_export_use_the_session_ops() {
        let mut rig = Rig::new("motion3-transport");
        rig.import();
        rig.controller.core_request(&json!({"op": "motion3.bind", "name": "Wave", "bindings": [{"id": "Linear", "parameter": rig.parameter, "axis": 0}]}));
        rig.draw();
        rig.panel.seek_draft = 0.5;
        rig.click(Role::Button, "Sample curves");
        assert_eq!(rig.panel.status, "Motion3 curves sampled.");
        let sample = rig.panel.last_sample.clone().unwrap();
        let linear = sample["curves"].as_array().unwrap().iter().find(|c| c["id"] == "Linear").unwrap();
        assert_eq!(linear["value"], 4.0, "halfway between 2 and 6");
        let output = rig.draw();
        assert!(texts(&output).iter().any(|t| t == "Parameter / Linear = 4"), "{:?}", texts(&output));

        rig.click(Role::Button, "Evaluate mapped pose");
        assert_eq!(rig.panel.status, "Motion3 mapped pose evaluated.", "{}", rig.panel.error);
        assert_eq!(rig.panel.last_pose.as_ref().unwrap()["time"], 0.5);
        let output = rig.draw();
        assert!(texts(&output).iter().any(|t| t.starts_with("Linear -> ")), "{:?}", texts(&output));
        assert!(texts(&output).iter().any(|t| t == "Applied parameter curves") && texts(&output).iter().any(|t| t == "Unmapped curves"));

        let revision = rig.snapshot()["revision"].clone();
        rig.click(Role::Button, "Seek preview");
        assert_eq!(rig.snapshot()["motion3"]["name"], "Wave");
        assert_eq!(rig.snapshot()["motion3"]["time"], 0.5);
        assert_eq!(rig.snapshot()["revision"], revision, "the preview is not an edit");
        rig.draw();
        let output = rig.draw();
        assert!(texts(&output).iter().any(|t| t.starts_with("Preview Wave at 0.500000 / 2.000000")), "{:?}", texts(&output));

        // Play starts the controller's clock and its tick advances the INX Motion3 preview.
        let output = rig.click(Role::Button, "Play");
        assert!(rig.controller.playing(), "{}", rig.panel.error);
        assert!(has(&output, Role::Button, "Pause"));
        rig.controller.tick(0.25, false).expect("a tick");
        assert!((rig.snapshot()["motion3"]["time"].as_f64().unwrap() - 0.6).abs() < 1e-9, "the tick caps dt at 0.1");
        rig.click(Role::Button, "Pause");
        assert!(!rig.controller.playing());
        rig.click(Role::Button, "Stop / reset");
        assert!(rig.snapshot()["motion3"].is_null());

        let target = rig.dir.join("exported.motion3.json");
        rig.panel.export_path = target.display().to_string();
        rig.click(Role::Button, "Export Motion3");
        assert_eq!(rig.panel.status, "Motion3 exported.");
        let exported: Value = serde_json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
        assert_eq!(exported["Curves"][0]["Id"], "Linear");
        // Reload re-reads the motion from the document.
        rig.click(Role::Button, "Reload Motion3");
        assert_eq!(rig.panel.status, "Motion3 reloaded.");
    }

    #[test]
    fn a_playback_tick_caps_its_dt_and_steps_assigned_inx_physics() {
        let mut rig = Rig::new("motion3-tick");
        rig.import();
        rig.controller.core_request(&json!({"op": "motion3.bind", "name": "Wave", "bindings": [{"id": "Linear", "parameter": rig.parameter, "axis": 0}]}));
        rig.draw();
        let physics = rig.controller.core_request(&json!({"op": "node.create", "className": "SimplePhysics", "parents": [1]}));
        let node = physics["result"]["created"][0]["uuid"].as_u64().unwrap();
        let set = rig.controller.core_request(&json!({"op": "physics.set", "node": node, "param": rig.parameter}));
        assert_eq!(set["succeeded"], true, "{set}");
        rig.click(Role::Button, "Seek preview");
        rig.click(Role::Button, "Play");
        assert!(rig.controller.playing(), "{}", rig.panel.error);
        assert_eq!(rig.snapshot()["physics"]["active"], false, "seeking resets physics");
        let start = rig.snapshot()["motion3"]["time"].as_f64().unwrap();
        // A stalled frame advances the clip by the cap only, and assigned INX physics is stepped in the tick.
        let tick = rig.controller.tick(1.0, false).expect("a tick");
        assert_eq!(tick["succeeded"], true, "{tick}");
        let moved = rig.snapshot()["motion3"]["time"].as_f64().unwrap() - start;
        assert!((moved - 0.1).abs() < 1e-9, "{moved}");
        assert_eq!(rig.snapshot()["physics"]["active"], true, "advance alone would have dropped the physics result");
        assert!(rig.controller.take_physics_stepped());
        assert!(!rig.controller.take_physics_stepped(), "the flag is consumed once");
        // With "Enable physics" off the tick leaves physics alone.
        rig.controller.playback_physics = false;
        assert_eq!(rig.controller.tick(0.05, false).expect("a tick")["succeeded"], true);
        assert!(!rig.controller.take_physics_stepped());
        assert_eq!(rig.snapshot()["physics"]["active"], false);
        // The request itself keeps the dt it is given.
        let before = rig.snapshot()["motion3"]["time"].as_f64().unwrap();
        let advanced = rig.controller.core_request(&json!({"op": "motion3.advance", "dt": 0.4}));
        assert_eq!(advanced["succeeded"], true, "{advanced}");
        assert!((rig.snapshot()["motion3"]["time"].as_f64().unwrap() - before - 0.4).abs() < 1e-9);
    }

    #[test]
    fn a_removed_motion_keeps_a_dirty_draft_and_a_new_document_resets_the_panel() {
        let mut rig = Rig::new("motion3-reset");
        rig.import();
        rig.draw();
        rig.number_text("Value", "3");
        // A different document (new) takes the motion away; the editor refuses the replacement while a draft is open.
        rig.controller.allow_replace_unsaved(true);
        assert_eq!(rig.controller.core_request(&json!({"op": "new"}))["succeeded"], true);
        rig.draw();
        assert!(rig.panel.has_draft(), "the draft is retained");
        assert!(rig.panel.point.as_ref().unwrap().conflict);
        assert_eq!(rig.panel.error, "The selected Motion3 was removed; discard its retained draft before switching.");
        rig.click(Role::Button, "Discard point draft");
        rig.draw();
        assert_eq!(rig.panel.selected(), "", "a clean panel drops the vanished selection");
        rig.import();
        rig.panel.reset();
        assert_eq!(rig.panel.selected(), "");
        assert!(!rig.panel.has_draft());
    }
}

