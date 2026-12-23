use eframe::egui;
use serde_json::{json, Value};
use soul2d_core::editor_controller::EditorController;
use soul2d_core::ROOT_DEFORMER_GUID;
use std::cell::RefCell;
use std::collections::HashMap;

const RANGE_FIELDS: [(&str, &str); 3] = [("minimum", "Minimum"), ("maximum", "Maximum"), ("default", "Default")];

fn parse_range_number(raw: &str) -> Option<f64> {
    raw.chars().filter(|c| !c.is_whitespace()).map(|c| if c == '−' { '-' } else { c })
        .collect::<String>().parse::<f64>().ok().filter(|value| value.is_finite())
}

struct RangeNumberInput {
    raw: String,
    interaction_seed: f64,
}

impl RangeNumberInput {
    fn new(value: f64) -> Self { Self { raw: value.to_string(), interaction_seed: value } }

    fn set_text(&mut self, text: &str) -> Option<f64> {
        self.raw = text.to_owned();
        let value = parse_range_number(text);
        if let Some(value) = value { self.interaction_seed = value; }
        value
    }

    fn set_number(&mut self, value: f64) {
        if value.is_finite() { self.interaction_seed = value; }
        if parse_range_number(&self.raw) != Some(value) { self.raw = value.to_string(); }
    }
}

struct RangeDraft {
    fields: [RangeNumberInput; 3],
    original: [f64; 3],
}

impl RangeDraft {
    fn new(original: [f64; 3]) -> Self { Self { fields: original.map(RangeNumberInput::new), original } }

    fn values(&self) -> Result<[f64; 3], String> {
        let mut values = [0.0; 3];
        for (index, field) in self.fields.iter().enumerate() {
            values[index] = parse_range_number(&field.raw)
                .ok_or_else(|| format!("Parameter {} must be a finite number", RANGE_FIELDS[index].1))?;
        }
        Ok(values)
    }

    fn dirty(&self) -> bool { self.values().map_or(true, |values| values != self.original) }

    fn accept(&mut self, fresh: [f64; 3], applied: bool) -> bool {
        if applied || !self.dirty() { *self = Self::new(fresh); true } else { false }
    }

    fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        for ((_, caption), field) in RANGE_FIELDS.into_iter().zip(self.fields.iter_mut()) {
            ui.horizontal(|ui| {
                let caption = ui.label(caption);
                changed |= range_drag_value(ui, field).labelled_by(caption.id).changed();
            });
        }
        changed
    }
}

fn range_drag_value(ui: &mut egui::Ui, field: &mut RangeNumberInput) -> egui::Response {
    let field = RefCell::new(field);
    ui.add(egui::DragValue::from_get_set(|value| {
        let mut field = field.borrow_mut();
        if let Some(value) = value { field.set_number(value); }
        field.interaction_seed
    }).custom_parser(|text| field.borrow_mut().set_text(text))
        .custom_formatter(|_, _| field.borrow().raw.clone()).speed(0.1).max_decimals(4))
}

fn objects(model: &Value) -> Vec<(&Value, bool)> {
    let list = |name: &str, parameter: bool| {
        model[name].as_array().into_iter().flatten().map(move |entry| (entry, parameter)).collect::<Vec<_>>()
    };
    [list("sources", false), list("parameters", true)].concat()
}

fn label(entry: &Value, parameter: bool) -> String {
    let name = entry["name"].as_str().filter(|name| !name.is_empty()).or_else(|| entry["id"].as_str()).unwrap_or("?");
    let kind = if parameter { "Parameter" } else { entry["data"]["type"].as_str().unwrap_or("Source") };
    format!("{name} [{kind}]")
}

fn deformer_choices<'a>(sources: &'a [Value], selected: &str) -> Vec<(&'a str, String)> {
    let mut names = HashMap::new();
    let mut choices = Vec::new();
    for entry in sources {
        let Some(guid) = entry["guid"].as_str() else { continue };
        if guid.is_empty() || guid == selected || !matches!(entry["data"]["type"].as_str(), Some("Rotation" | "Warp")) {
            continue;
        }
        let text = label(entry, false);
        *names.entry(text.clone()).or_insert(0) += 1;
        choices.push((guid, text));
    }
    for (guid, text) in &mut choices {
        if names[text.as_str()] > 1 {
            text.push_str(&format!(" ({guid})"));
        }
    }
    choices
}

struct FieldDraft<T> {
    value: T,
    original: T,
}

impl<T: Clone + PartialEq> FieldDraft<T> {
    fn new(value: T) -> Self { Self { original: value.clone(), value } }
    fn dirty(&self) -> bool { self.value != self.original }
    fn accept(&mut self, fresh: T, applied: bool) {
        if applied || !self.dirty() {
            *self = Self::new(fresh);
        }
    }
}

fn accept_optional<T: Clone + PartialEq>(
    current: &mut Option<FieldDraft<T>>, fresh: Option<FieldDraft<T>>, applied: bool,
) {
    if let Some(fresh) = fresh {
        if let Some(current) = current {
            current.accept(fresh.value, applied);
        } else {
            *current = Some(fresh);
        }
    } else if applied || !current.as_ref().is_some_and(FieldDraft::dirty) {
        *current = None;
    }
}

enum ObjectDetails {
    Source {
        kind: String,
        parent: Option<FieldDraft<String>>,
        destination: Option<FieldDraft<Option<String>>>,
    },
    Parameter { range: RangeDraft },
}

struct LoadedObject {
    guid: String,
    revision: u64,
    name: FieldDraft<String>,
    id: FieldDraft<String>,
    details: ObjectDetails,
}

#[derive(Clone, Copy)]
enum ObjectAction {
    ApplyName, ApplyId, Move, Retarget, ApplyRange, Duplicate, AddKey, DeleteKey, Delete,
}

enum Observation<'a> {
    Current(&'a Value),
    Stale(&'a Value),
    Missing,
}

impl LoadedObject {
    fn from_entry(entry: &Value, parameter: bool, revision: u64) -> Self {
        let kind = entry["data"]["type"].as_str().unwrap_or_default().to_owned();
        let details = if parameter {
            ObjectDetails::Parameter {
                range: RangeDraft::new(RANGE_FIELDS.map(|(key, _)| entry[key].as_f64().unwrap_or_default())),
            }
        } else {
            ObjectDetails::Source {
                destination: matches!(kind.as_str(), "ArtMesh" | "Warp" | "Rotation").then(|| FieldDraft::new(
                    entry["targetDeformerGuid"].as_str().filter(|guid| !guid.is_empty()).map(str::to_owned))),
                parent: entry["parentPartGuid"].as_str().map(|parent| FieldDraft::new(parent.to_owned())),
                kind,
            }
        };
        Self {
            guid: entry["guid"].as_str().unwrap_or_default().to_owned(), revision,
            name: FieldDraft::new(entry["name"].as_str().unwrap_or_default().to_owned()),
            id: FieldDraft::new(entry["id"].as_str().unwrap_or_default().to_owned()), details,
        }
    }

    fn parameter(&self) -> bool { matches!(self.details, ObjectDetails::Parameter { .. }) }

    fn matches(&self, entry: &Value, parameter: bool) -> bool {
        entry["guid"].as_str() == Some(self.guid.as_str()) && match &self.details {
            ObjectDetails::Parameter { .. } => parameter,
            ObjectDetails::Source { kind, .. } => !parameter && entry["data"]["type"].as_str().unwrap_or_default() == kind,
        }
    }

    fn find<'a>(&self, model: &'a Value) -> Option<&'a Value> {
        objects(model).into_iter().find(|(entry, parameter)| self.matches(entry, *parameter)).map(|(entry, _)| entry)
    }

    fn observe<'a>(&self, snapshot: &'a Value) -> Observation<'a> {
        match self.find(&snapshot["model"]) {
            Some(entry) if snapshot["revision"].as_u64() == Some(self.revision) => Observation::Current(entry),
            Some(entry) => Observation::Stale(entry),
            None => Observation::Missing,
        }
    }

    fn has_draft(&self) -> bool {
        [ObjectAction::ApplyName, ObjectAction::ApplyId, ObjectAction::Move, ObjectAction::Retarget, ObjectAction::ApplyRange]
            .into_iter().any(|action| self.dirty(action))
    }

    /// Whether the field that `action` writes is edited.
    fn dirty(&self, action: ObjectAction) -> bool {
        match (action, &self.details) {
            (ObjectAction::ApplyName, _) => self.name.dirty(),
            (ObjectAction::ApplyId, _) => self.id.dirty(),
            (ObjectAction::ApplyRange, ObjectDetails::Parameter { range }) => range.dirty(),
            (ObjectAction::Move, ObjectDetails::Source { parent, .. }) => parent.as_ref().is_some_and(FieldDraft::dirty),
            (ObjectAction::Retarget, ObjectDetails::Source { destination, .. }) => destination.as_ref().is_some_and(FieldDraft::dirty),
            _ => false,
        }
    }

    fn accept(&mut self, action: ObjectAction, entry: &Value, revision: u64) -> bool {
        let fresh = Self::from_entry(entry, self.parameter(), revision);
        self.name.accept(fresh.name.value, matches!(action, ObjectAction::ApplyName));
        self.id.accept(fresh.id.value, matches!(action, ObjectAction::ApplyId));
        let range_replaced = match (&mut self.details, fresh.details) {
            (ObjectDetails::Parameter { range }, ObjectDetails::Parameter { range: fresh }) =>
                range.accept(fresh.original, matches!(action, ObjectAction::ApplyRange)),
            (ObjectDetails::Source { parent, destination, .. }, ObjectDetails::Source { parent: new_parent, destination: new_destination, .. }) => {
                accept_optional(parent, new_parent, matches!(action, ObjectAction::Move));
                accept_optional(destination, new_destination, matches!(action, ObjectAction::Retarget));
                false
            }
            _ => unreachable!("accepted object kind was checked before incorporation"),
        };
        self.revision = revision;
        range_replaced
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ObjectInputIdentity(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ObjectInputRefusal { Unavailable, IdentityUnavailable, StaleInput }

impl ObjectInputRefusal {
    pub(crate) fn state(self) -> &'static str {
        match self { Self::Unavailable => "unavailable", Self::IdentityUnavailable => "identity_unavailable", Self::StaleInput => "stale_input" }
    }
}

pub struct ObjectEditor {
    loaded: Option<LoadedObject>,
    input_instance: Option<String>,
    input_generation: u64,
    range_widget_epoch: u64,
    axis: String,
    key: f64,
    status: String,
    error: String,
}

impl Default for ObjectEditor {
    fn default() -> Self {
        Self { loaded:None, input_instance:soul2d_core::mcp_http::random_token().ok(), input_generation:0,
            range_widget_epoch:0, axis:String::new(), key:0.0, status:String::new(), error:String::new() }
    }
}

impl ObjectEditor {
    pub fn new() -> Self { Self::default() }
    pub fn reset(&mut self) {
        self.loaded = None;
        self.axis.clear(); self.key = 0.0; self.status.clear(); self.error.clear();
        self.advance_inputs();
        self.advance_range_widgets();
    }
    pub fn has_draft(&self) -> bool { self.loaded.as_ref().is_some_and(LoadedObject::has_draft) }

    /// Which object and which state of its fields; every edit advances the generation.
    pub fn content(&self) -> String {
        format!("{:?}", (&self.input_instance, self.input_generation, self.loaded.as_ref().map(|loaded| &loaded.guid)))
    }

    /// Runs Apply of each edited field, or "Reload and discard".
    pub fn resolve_draft(&mut self, controller: &mut EditorController, apply: bool) -> Result<(), String> {
        if !apply {
            self.reload_discard(controller.snapshot());
            return Ok(());
        }
        for action in [ObjectAction::ApplyName, ObjectAction::ApplyId, ObjectAction::Move, ObjectAction::Retarget, ObjectAction::ApplyRange] {
            if self.loaded.as_ref().is_some_and(|loaded| loaded.dirty(action)) && !self.dispatch(action, controller) {
                return Err(self.error.clone());
            }
        }
        Ok(())
    }

    fn advance_inputs(&mut self) { self.input_generation = self.input_generation.saturating_add(1); }

    fn input_identity(&self) -> Option<ObjectInputIdentity> {
        self.input_instance.as_ref().filter(|_| self.input_generation != u64::MAX)
            .map(|instance| ObjectInputIdentity(format!("{instance}:{}", self.input_generation)))
    }

    fn reload_available(&self, snapshot: &Value) -> bool {
        snapshot["documentFormat"] == "live2d.cmo3" && self.loaded.is_some()
    }

    pub(crate) fn input_snapshot(&self, snapshot: &Value) -> Value {
        let available = self.reload_available(snapshot);
        let identity = self.input_identity().filter(|_| available);
        let observation = match self.loaded.as_ref().map(|loaded| loaded.observe(snapshot)) {
            None => "none", Some(Observation::Current(_)) => "current",
            Some(Observation::Stale(_)) => "stale", Some(Observation::Missing) => "missing",
        };
        json!({"identity":identity.as_ref().map(|identity| &identity.0), "reloadAvailable":available,
            "discardable":available && identity.is_some(), "dirty":self.has_draft(), "observation":observation})
    }

    pub(crate) fn capture_discard_target(&self, expected: &str, snapshot: &Value) -> Result<ObjectInputIdentity, ObjectInputRefusal> {
        if !self.reload_available(snapshot) { return Err(ObjectInputRefusal::Unavailable); }
        let identity = self.input_identity().ok_or(ObjectInputRefusal::IdentityUnavailable)?;
        if identity.0 != expected { return Err(ObjectInputRefusal::StaleInput); }
        Ok(identity)
    }

    pub(crate) fn check_discard_target(&self, expected: &ObjectInputIdentity, snapshot: &Value) -> Result<(), ObjectInputRefusal> {
        self.capture_discard_target(&expected.0, snapshot).map(|_| ())
    }

    pub(crate) fn discard_if_current(&mut self, expected: &ObjectInputIdentity, snapshot: &Value) -> Result<(), ObjectInputRefusal> {
        self.check_discard_target(expected, snapshot)?;
        self.reload_discard(snapshot);
        Ok(())
    }

    fn advance_range_widgets(&mut self) {
        self.range_widget_epoch = self.range_widget_epoch.checked_add(1).expect("Object range widget identities exhausted");
    }

    fn normalize_axis(&mut self, entry: &Value) {
        let axes = entry["grid"]["axes"].as_array().map(Vec::as_slice).unwrap_or_default();
        if !axes.iter().any(|axis| axis["parameterGuid"] == self.axis.as_str()) {
            self.axis = axes.first().and_then(|axis| axis["parameterGuid"].as_str()).unwrap_or_default().to_owned();
        }
    }

    fn load(&mut self, entry: &Value, parameter: bool, revision: u64) {
        self.advance_inputs();
        self.advance_range_widgets();
        self.loaded = Some(LoadedObject::from_entry(entry, parameter, revision));
        self.normalize_axis(entry);
    }

    fn reconcile(&mut self, snapshot: &Value) {
        if self.has_draft() || self.loaded.as_ref().is_some_and(|loaded| matches!(loaded.observe(snapshot), Observation::Current(_))) {
            return;
        }
        let entries = objects(&snapshot["model"]);
        let selected = self.loaded.as_ref().and_then(|loaded| entries.iter().copied()
            .find(|(entry, parameter)| loaded.matches(entry, *parameter))).or_else(|| entries.first().copied());
        if let Some((entry, parameter)) = selected {
            if self.loaded.is_some() { self.error.clear(); self.status.clear(); }
            self.load(entry, parameter, snapshot["revision"].as_u64().unwrap_or(0));
        } else {
            if self.loaded.is_some() { self.advance_inputs(); }
            self.loaded = None;
            self.axis.clear();
        }
    }

    fn reload_discard(&mut self, snapshot: &Value) {
        self.advance_inputs();
        let entries = objects(&snapshot["model"]);
        let selected = self.loaded.as_ref().and_then(|loaded| entries.iter().copied()
            .find(|(entry, parameter)| loaded.matches(entry, *parameter))).or_else(|| entries.first().copied());
        if let Some((entry, parameter)) = selected {
            self.load(entry, parameter, snapshot["revision"].as_u64().unwrap_or(0));
        } else {
            self.loaded = None;
            self.axis.clear();
        }
        self.error.clear();
        self.status.clear();
    }

    fn request(&self, action: ObjectAction) -> Result<Value, String> {
        let loaded = self.loaded.as_ref().ok_or("No Live2D object is loaded")?;
        let mut request = match action {
            ObjectAction::ApplyName => json!({"op":"live2d.rename","guid":loaded.guid,"name":loaded.name.value}),
            ObjectAction::ApplyId => json!({"op":"live2d.set_id","guid":loaded.guid,"id":loaded.id.value}),
            ObjectAction::Move => {
                let ObjectDetails::Source { parent: Some(parent), .. } = &loaded.details else { return Err("This object has no editable Parent Part".into()) };
                json!({"op":"live2d.reparent","guid":loaded.guid,"parent":parent.value})
            }
            ObjectAction::Retarget => {
                let ObjectDetails::Source { destination: Some(destination), .. } = &loaded.details else { return Err("This object has no Deformer destination".into()) };
                json!({"op":"live2d.reparent_deformer","sourceGuid":loaded.guid,"targetDeformerGuid":destination.value})
            }
            ObjectAction::ApplyRange => {
                let ObjectDetails::Parameter { range } = &loaded.details else { return Err("This object is not a parameter".into()) };
                let [minimum, maximum, default] = range.values()?;
                json!({"op":"live2d.parameter.edit","guid":loaded.guid,"minimum":minimum,"maximum":maximum,"default":default})
            }
            ObjectAction::Duplicate => json!({"op":"live2d.duplicate","guid":loaded.guid}),
            ObjectAction::AddKey | ObjectAction::DeleteKey => json!({
                "op":if matches!(action,ObjectAction::AddKey) {"live2d.keyform.add"} else {"live2d.keyform.delete"},
                "sourceGuid":loaded.guid,"parameterGuid":self.axis,"key":self.key}),
            ObjectAction::Delete => json!({
                "op":if loaded.parameter() {"live2d.parameter.delete"} else {"live2d.delete"},"guid":loaded.guid}),
        };
        request["expectedRevision"] = json!(loaded.revision);
        Ok(request)
    }

    fn dispatch(&mut self, action: ObjectAction, controller: &mut EditorController) -> bool {
        let Some(loaded) = &self.loaded else { return false };
        if !matches!(loaded.observe(controller.snapshot()), Observation::Current(_)) {
            self.error = "Object changed elsewhere. Your input is preserved; reload and discard before applying.".into();
            return false;
        }
        if matches!(action, ObjectAction::Delete) && loaded.has_draft() {
            self.error = "Apply or explicitly discard all object edits before deleting the object.".into();
            return false;
        }
        let before = loaded.revision;
        let request = match self.request(action) {
            Ok(request) => request,
            Err(message) => { self.error = message; self.status.clear(); return false; }
        };
        let response = controller.core_request(&request);
        if response["succeeded"] != true {
            self.status.clear();
            self.error = response["message"].as_str().unwrap_or("Live2D object edit failed").to_owned();
            return false;
        }
        self.error.clear();
        self.status = if matches!(action, ObjectAction::Retarget) && controller.snapshot()["revision"] == before {
            "Deformer target unchanged"
        } else { "Live2D object updated" }.into();
        if matches!(action, ObjectAction::Delete) {
            self.loaded = None;
            self.advance_inputs();
        } else {
            let snapshot = controller.snapshot().clone();
            let entry = self.loaded.as_ref().and_then(|loaded| loaded.find(&snapshot["model"]));
            if let Some(entry) = entry {
                if self.loaded.as_mut().unwrap().accept(action, entry, snapshot["revision"].as_u64().unwrap_or(before)) {
                    self.advance_range_widgets();
                }
                self.normalize_axis(entry);
                self.advance_inputs();
            } else {
                self.error = "The action succeeded but its object is unavailable. Pending input is preserved.".into();
            }
        }
        true
    }

    pub fn show(&mut self, ui: &mut egui::Ui, controller: &mut EditorController) -> bool {
        let snapshot = controller.snapshot().clone();
        self.reconcile(&snapshot);
        let model = &snapshot["model"];
        let revision = snapshot["revision"].as_u64().unwrap_or(0);
        let entries = objects(model);
        if ui.add_enabled(!self.has_draft(), egui::Button::new(crate::editor_ui::tr("Add Parameter"))).clicked() {
            let response = controller.core_request(&json!({"op":"live2d.parameter.add","expectedRevision":revision}));
            if response["succeeded"] == true {
                let result = &response["result"];
                if let Some(parameter) = result["model"]["parameters"].as_array().into_iter().flatten()
                    .find(|p| p["guid"] == result["guid"]) {
                    self.load(parameter, true, result["revision"].as_u64().unwrap());
                }
                self.status.clear();
                self.error.clear();
                return true;
            }
            self.error = response["message"].as_str().unwrap_or("Parameter creation failed").into();
            self.status.clear();
        }
        let Some(loaded) = &self.loaded else {
            ui.label("No sources or parameters are available");
            if !self.error.is_empty() { ui.colored_label(egui::Color32::LIGHT_RED, &self.error); }
            return false;
        };
        let selected = loaded.find(model);
        let shown = selected.map(|entry| label(entry, loaded.parameter()))
            .unwrap_or_else(|| format!("Unavailable object [{}]", loaded.guid));
        let mut chosen = None;
        ui.add_enabled_ui(!loaded.has_draft(), |ui| {
            egui::ComboBox::from_label("Object").selected_text(shown).show_ui(ui, |ui| {
                for &(entry, parameter) in &entries {
                    if ui.selectable_label(loaded.matches(entry, parameter), label(entry, parameter)).clicked() {
                        chosen = Some((entry, parameter));
                    }
                }
            });
        });
        if let Some((entry, parameter)) = chosen {
            if !self.loaded.as_ref().unwrap().matches(entry, parameter) {
                self.load(entry, parameter, revision);
                self.error.clear(); self.status.clear();
            }
        }
        let loaded = self.loaded.as_mut().unwrap();
        let (current, selected) = match loaded.observe(&snapshot) {
            Observation::Current(entry) => (true, Some(entry)),
            Observation::Stale(entry) => (false, Some(entry)),
            Observation::Missing => (false, None),
        };
        if !current {
            ui.colored_label(egui::Color32::LIGHT_RED, format!(
                "Object {} changed or is unavailable. Input from revision {} is preserved; reload and discard before applying.",
                loaded.guid, loaded.revision));
        }
        let guid = loaded.guid.clone();
        let mut action = None;
        let mut inputs_changed = false;
        for (caption, field, button, apply) in [
            ("Name", &mut loaded.name.value, "Apply name", ObjectAction::ApplyName),
            ("ID", &mut loaded.id.value, "Apply ID", ObjectAction::ApplyId),
        ] {
            ui.horizontal(|ui| {
                let text = ui.label(caption);
                inputs_changed |= ui.text_edit_singleline(field).labelled_by(text.id).changed();
                if ui.add_enabled(current, egui::Button::new(button)).clicked() { action = Some(apply); }
            });
        }
        let sources = model["sources"].as_array().map(Vec::as_slice).unwrap_or_default();
        match &mut loaded.details {
            ObjectDetails::Parameter { range } => {
                inputs_changed |= ui.push_id(("object_parameter_range", self.range_widget_epoch, &guid), |ui| range.show(ui)).inner;
                if ui.add_enabled(current, egui::Button::new("Apply range")).clicked() { action = Some(ObjectAction::ApplyRange); }
            }
            ObjectDetails::Source { parent, destination, .. } => {
                if let Some(parent) = parent {
                    let parts: Vec<&Value> = sources.iter().filter(|source| source["data"]["type"] == "Part" && source["guid"] != guid.as_str()).collect();
                    let shown = parts.iter().find(|part| part["guid"] == parent.value.as_str())
                        .map_or_else(|| format!("Unavailable: {}", parent.value), |part| label(part, false));
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_label("Parent Part").selected_text(shown).show_ui(ui, |ui| {
                            for part in &parts {
                                inputs_changed |= ui.selectable_value(&mut parent.value, part["guid"].as_str().unwrap_or_default().to_owned(), label(part, false)).changed();
                            }
                        });
                        if ui.add_enabled(current, egui::Button::new("Move")).clicked() { action = Some(ObjectAction::Move); }
                    });
                }
                if let Some(destination) = destination {
                    let deformers = deformer_choices(sources, &guid);
                    let name = |target: &str| deformers.iter().find(|(id, _)| *id == target).map(|(_, name)| name.clone());
                    let shown = selected.map(|entry| match entry["targetDeformerGuid"].as_str() {
                        Some(ROOT_DEFORMER_GUID) => "Canvas".to_owned(),
                        Some(target) if !target.is_empty() => name(target).unwrap_or_else(|| format!("Unlisted target: {target}")),
                        None if entry["forms"][0]["coordinateType"] == "Canvas" => "Canvas".to_owned(),
                        _ => "None".into(),
                    }).unwrap_or_else(|| "Unavailable".into());
                    ui.label(format!("Current target: {shown}"));
                    let shown = destination.value.as_deref().map(|guid| {
                        if guid == ROOT_DEFORMER_GUID { return "Canvas (detach)".to_owned(); }
                        name(guid).unwrap_or_else(|| format!("Unavailable: {guid}"))
                    }).unwrap_or_else(|| "Choose a deformer".into());
                    egui::ComboBox::from_label("Deformer destination").selected_text(shown).show_ui(ui, |ui| {
                        inputs_changed |= ui.selectable_value(&mut destination.value, Some(ROOT_DEFORMER_GUID.to_owned()),
                            "Canvas (detach)").on_hover_text(ROOT_DEFORMER_GUID).changed();
                        for (guid, label) in &deformers {
                            inputs_changed |= ui.selectable_value(&mut destination.value, Some((*guid).to_owned()), label.as_str())
                                .on_hover_text(*guid).changed();
                        }
                    });
                    let chosen = destination.value.as_deref() == Some(ROOT_DEFORMER_GUID)
                        || deformers.iter().any(|(id, _)| Some(*id) == destination.value.as_deref());
                    if ui.add_enabled(current && chosen, egui::Button::new("Reparent")).clicked() { action = Some(ObjectAction::Retarget); }
                    if deformers.is_empty() { ui.label("No Warp or Rotation destinations are available"); }
                    ui.label("Keeps the canvas pose at stored keys. Incompatible chains leave the model unchanged.");
                }
            }
        }
        let axes = selected.and_then(|entry| entry["grid"]["axes"].as_array()).map(Vec::as_slice).unwrap_or_default();
        if !loaded.parameter() && !axes.is_empty() {
            let name = |guid: &str| model["parameters"].as_array().into_iter().flatten()
                .find(|parameter| parameter["guid"] == guid).and_then(|parameter| parameter["id"].as_str()).unwrap_or(guid).to_owned();
            let keys = axes.iter().find(|axis| axis["parameterGuid"] == self.axis.as_str())
                .and_then(|axis| axis["keys"].as_array()).map(|keys| keys.iter().map(Value::to_string).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            egui::ComboBox::from_label("Key axis").selected_text(format!("{} [{keys}]", name(&self.axis))).show_ui(ui, |ui| {
                for axis in axes {
                    let guid = axis["parameterGuid"].as_str().unwrap_or_default();
                    ui.selectable_value(&mut self.axis, guid.to_owned(), name(guid));
                }
            });
            ui.horizontal(|ui| {
                let text = ui.label("Key");
                ui.add(egui::DragValue::new(&mut self.key).speed(0.1).max_decimals(4)).labelled_by(text.id);
                for (button, selected) in [("Add key", ObjectAction::AddKey), ("Delete key", ObjectAction::DeleteKey)] {
                    if ui.add_enabled(current, egui::Button::new(button)).clicked() { action = Some(selected); }
                }
            });
        }
        if ui.add_enabled(current, egui::Button::new("Duplicate")).clicked() { action = Some(ObjectAction::Duplicate); }
        if ui.add_enabled(current && !loaded.has_draft(), egui::Button::new("Delete"))
            .on_hover_text("Delete an object nothing else uses; Undo restores it").clicked() { action = Some(ObjectAction::Delete); }
        if loaded.has_draft() { ui.label("Apply or discard all object edits before selecting another object or deleting it."); }
        if !self.error.is_empty() { ui.colored_label(egui::Color32::LIGHT_RED, self.error.as_str()); }
        if !self.status.is_empty() { ui.label(self.status.as_str()); }
        ui.label("Reload discards Name, ID, Parent Part, Deformer destination and parameter range edits.");
        let reload = ui.button("Reload and discard all object edits").clicked();
        if inputs_changed { self.advance_inputs(); }
        if reload {
            self.reload_discard(&snapshot);
            return false;
        }
        action.is_some_and(|action| self.dispatch(action, controller))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn object_input_identity_reads_lifecycle_and_native_failures() {
        let (mut controller, mut editor, mut harness) = open("object-identity-lifecycle");
        let before = controller.snapshot().clone();
        for _ in 0..2 {
            assert_eq!(editor.input_snapshot(&before)["identity"], Value::Null);
            assert!(!editor.reload_available(&before));
        }
        choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
        let initial = editor.input_identity().unwrap();
        harness.frame(Vec::new(),|ctx| { egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); }); });
        assert_eq!(editor.input_identity().as_ref(),Some(&initial));
        assert_eq!(controller.snapshot(),&before);
        click(&mut harness,&mut editor,&mut controller,"Apply name");
        let incorporated = editor.input_identity().unwrap();
        assert_ne!(incorporated,initial,"successful no-op Apply incorporates a fresh buffer");
        number_text(&mut harness,&mut editor,&mut controller,"Minimum","1e");
        let invalid = editor.input_identity().unwrap();
        click(&mut harness,&mut editor,&mut controller,"Apply range");
        assert_eq!(editor.input_identity().as_ref(),Some(&invalid));
        let pending = pairs(&editor);
        let mut stale = controller.snapshot().clone(); stale["revision"] = json!(999);
        editor.reconcile(&stale);
        assert_eq!(editor.input_identity().as_ref(),Some(&invalid));
        assert_eq!(pairs(&editor),pending);
        assert_eq!(editor.input_snapshot(&stale)["observation"],"stale");
        editor.key = 0.75;
        editor.discard_if_current(&invalid,&stale).unwrap();
        assert!(!editor.has_draft()); assert_eq!(editor.key,0.75);
        assert!(editor.status.is_empty() && editor.error.is_empty());
        let reloaded = editor.input_identity().unwrap(); assert_ne!(reloaded,invalid);
        editor.reset(); assert_ne!(editor.input_identity().as_ref(),Some(&reloaded));
        assert!(editor.loaded.is_none());
        assert_eq!(controller.snapshot(),&before);
    }

    #[test]
    fn object_input_identity_five_groups_and_equal_numeric_spelling() {
        let xml = include_str!("../tests/fixtures/rotation-reparent.xml");
        let (mut controller,mut editor,mut harness,_) = open_rotation("object-identity-groups",xml);
        text(&mut harness,&mut editor,&mut controller,"Name","first");
        let mut old = editor.input_identity();
        for (kind,value) in [("ID","ArtMeshOther"),("Parent Part","Arm [Part]"),("Deformer destination","NewChild [Rotation]")] {
            if kind == "ID" { text(&mut harness,&mut editor,&mut controller,kind,value); }
            else { choose(&mut harness,&mut editor,&mut controller,kind,value); }
            let fresh = editor.input_identity(); assert_ne!(fresh,old,"{kind}"); old=fresh;
        }
        let before = controller.snapshot().clone();
        let target = editor.input_identity().unwrap();
        editor.discard_if_current(&target,&before).unwrap();
        assert!(!editor.has_draft()); assert_eq!(controller.snapshot(),&before);
        let parameter = controller.snapshot()["model"]["parameters"].as_array().and_then(|entries|entries.first()).cloned();
        if let Some(parameter) = parameter { editor.load(&parameter,true,controller.snapshot()["revision"].as_u64().unwrap()); }
        else {
            let (fresh,_,_) = open("object-identity-range-spelling"); controller=fresh;
            editor.load(&controller.snapshot()["model"]["parameters"][0],true,controller.snapshot()["revision"].as_u64().unwrap());
        }
        for field in ["Minimum","Maximum","Default"] {
            let initial = editor.input_identity();
            let index = RANGE_FIELDS.iter().position(|(_,name)| *name==field).unwrap();
            let spelling = if range(&editor).original[index] == 0.0 { "0.0".into() } else { format!("{}.0",range(&editor).original[index]) };
            number_text(&mut harness,&mut editor,&mut controller,field,&spelling);
            assert_ne!(editor.input_identity(),initial,"{field}");
            assert!(!editor.has_draft(),"equal numeric spelling still invalidates delayed requests");
        }
    }

    #[test]
    fn object_input_identity_real_widget_aba_and_cancelled_ime() {
        for field in ["Name","Default"] {
            for ime in [false,true] {
                let (mut controller,mut editor,mut harness) = open(&format!("object-identity-aba-{field}-{ime}"));
                choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
                if field == "Name" { text(&mut harness,&mut editor,&mut controller,field,if ime { "" } else { "Name" }); }
                let role = if field == "Name" { Role::TextInput } else { Role::SpinButton };
                harness.click(role,field,|ctx| { egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); }); });
                let initial = editor.input_identity().unwrap();
                let values = pairs(&editor); let before = controller.snapshot().clone();
                let key = |key,modifiers,pressed| egui::Event::Key {key,physical_key:None,pressed,repeat:false,modifiers};
                let events = if ime {
                    vec![key(egui::Key::End,egui::Modifiers::NONE,true),key(egui::Key::End,egui::Modifiers::NONE,false),egui::Event::Ime(egui::ImeEvent::Enabled),
                        egui::Event::Ime(egui::ImeEvent::Preedit("x".into())),egui::Event::Ime(egui::ImeEvent::Preedit(String::new())),
                        egui::Event::Ime(egui::ImeEvent::Disabled)]
                } else {
                    let original = if field == "Name" { draft(&editor).name.value.clone() } else { range(&editor).fields[2].raw.clone() };
                    vec![key(egui::Key::A,egui::Modifiers::COMMAND,true),key(egui::Key::A,egui::Modifiers::COMMAND,false),egui::Event::Text("x".into()),
                        key(egui::Key::A,egui::Modifiers::COMMAND,true),key(egui::Key::A,egui::Modifiers::COMMAND,false),egui::Event::Text(original)]
                };
                harness.frame(events,|ctx| { egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); }); });
                assert_eq!(pairs(&editor),values,"{field} ime={ime}");
                assert_ne!(editor.input_identity().as_ref(),Some(&initial),"{field} ime={ime}");
                assert_eq!(editor.discard_if_current(&initial,controller.snapshot()),Err(ObjectInputRefusal::StaleInput));
                assert_eq!(controller.snapshot(),&before);
            }
        }
    }

    #[test]
    fn object_input_identity_exhaustion_and_rng_failure_keep_native_reload() {
        for generation in [0,u64::MAX-1] {
            let (mut controller,mut editor,mut harness) = open(&format!("object-identity-exhaustion-{generation}"));
            choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
            editor.input_generation = generation;
            if generation == 0 { editor.input_instance=None; }
            text(&mut harness,&mut editor,&mut controller,"Name","Native input");
            assert!(editor.input_identity().is_none()); assert!(editor.has_draft());
            assert_eq!(editor.capture_discard_target("old",controller.snapshot()),Err(ObjectInputRefusal::IdentityUnavailable));
            click(&mut harness,&mut editor,&mut controller,"Reload and discard all object edits");
            assert!(!editor.has_draft()); assert!(editor.input_identity().is_none());
            editor.reset(); assert!(editor.input_identity().is_none());
        }
    }

    #[test]
    fn object_input_identity_missing_empty_and_unsupported_do_not_manufacture_buffers() {
        let (mut controller,mut editor,mut harness) = open("object-identity-missing-empty");
        choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
        text(&mut harness,&mut editor,&mut controller,"Name","Pending absent parameter");
        let initial=editor.input_identity().unwrap();
        let mut empty=controller.snapshot().clone();empty["model"]["parameters"]=json!([]);empty["model"]["sources"]=json!([]);
        editor.reconcile(&empty);assert_eq!(editor.input_identity().as_ref(),Some(&initial));
        assert_eq!(editor.input_snapshot(&empty)["observation"],"missing");
        for format in ["inx","live2d.can3"] {
            let mut other=empty.clone();other["documentFormat"]=json!(format);
            assert_eq!(editor.check_discard_target(&initial,&other),Err(ObjectInputRefusal::Unavailable));
            assert!(editor.has_draft());
        }
        editor.discard_if_current(&initial,&empty).unwrap();
        assert!(editor.loaded.is_none() && !editor.has_draft());
        assert!(!editor.input_snapshot(&empty)["reloadAvailable"].as_bool().unwrap());
        let gone=editor.input_identity();editor.reconcile(&empty);assert_eq!(editor.input_identity(),gone);
        assert_eq!(editor.check_discard_target(&initial,&empty),Err(ObjectInputRefusal::Unavailable));
    }

    #[test]
    fn remote_quit_object_drafts_compare_loaded_authored_values_and_reverts() {
        let mut editor = super::ObjectEditor::new();
        editor.load(&serde_json::json!({"guid":"test","name":"Name","id":"ID","parentPartGuid":"parent",
            "targetDeformerGuid":"rotation","data":{"type":"ArtMesh"}}), false, 1);
        assert!(!editor.has_draft());
        draft_mut(&mut editor).name.value.push(' '); assert!(editor.has_draft());
        draft_mut(&mut editor).name.value = draft(&editor).name.original.clone();
        draft_mut(&mut editor).id.value.push('x'); assert!(editor.has_draft());
        draft_mut(&mut editor).id.value = draft(&editor).id.original.clone();
        parent_mut(&mut editor).value.push('x'); assert!(editor.has_draft());
        parent_mut(&mut editor).value = parent(&editor).original.clone();
        destination_mut(&mut editor).value = Some("other-guid".into()); assert!(editor.has_draft());
        destination_mut(&mut editor).value = destination(&editor).original.clone();
        assert!(!editor.has_draft());
        editor.load(&json!({"guid":"parameter","name":"Name","id":"ID","minimum":-1,"maximum":1,"default":0}),true,1);
        for index in 0..3 {
            let range = range_mut(&mut editor);
            range.fields[index].set_number(range.original[index] + 0.5); assert!(editor.has_draft());
            let original = range_mut(&mut editor).original; *range_mut(&mut editor) = RangeDraft::new(original);
        }
        assert!(!editor.has_draft());
        draft_mut(&mut editor).name.value.push('x'); draft_mut(&mut editor).revision += 1;
        assert!(editor.has_draft(), "invalidating a read is not applying another field's draft");
        editor.reset(); assert!(!editor.has_draft());
    }

    use super::*;
    use crate::editor_test_support::{assert_all_named, cmo3_bytes, has, keyed_cmo3_bytes, temp_dir, two_part_cmo3_bytes, Harness};
    use egui::accesskit::Role;

    fn draft(editor: &ObjectEditor) -> &LoadedObject { editor.loaded.as_ref().unwrap() }
    fn range(editor: &ObjectEditor) -> &RangeDraft {
        let ObjectDetails::Parameter { range } = &draft(editor).details else { panic!("expected parameter range") }; range
    }
    fn draft_mut(editor: &mut ObjectEditor) -> &mut LoadedObject { editor.loaded.as_mut().unwrap() }
    fn parent(editor: &ObjectEditor) -> &FieldDraft<String> {
        let ObjectDetails::Source { parent:Some(parent),.. } = &draft(editor).details else { panic!("expected Parent Part") }; parent
    }
    fn parent_mut(editor: &mut ObjectEditor) -> &mut FieldDraft<String> {
        let ObjectDetails::Source { parent:Some(parent),.. } = &mut draft_mut(editor).details else { panic!("expected Parent Part") }; parent
    }
    fn destination(editor: &ObjectEditor) -> &FieldDraft<Option<String>> {
        let ObjectDetails::Source { destination:Some(destination),.. } = &draft(editor).details else { panic!("expected Deformer destination") }; destination
    }
    fn destination_mut(editor: &mut ObjectEditor) -> &mut FieldDraft<Option<String>> {
        let ObjectDetails::Source { destination:Some(destination),.. } = &mut draft_mut(editor).details else { panic!("expected Deformer destination") }; destination
    }
    fn range_mut(editor: &mut ObjectEditor) -> &mut RangeDraft {
        let ObjectDetails::Parameter { range } = &mut draft_mut(editor).details else { panic!("expected parameter range") }; range
    }

    fn pairs(editor: &ObjectEditor) -> Value {
        let loaded = draft(editor);
        let mut out = json!({"name":{"value":loaded.name.value,"original":loaded.name.original},
            "id":{"value":loaded.id.value,"original":loaded.id.original}});
        match &loaded.details {
            ObjectDetails::Parameter { range } => out["range"] = json!({"value":range.values().ok(),"original":range.original,
                "raw":range.fields.each_ref().map(|field|field.raw.clone()),
                "interaction":range.fields.each_ref().map(|field|field.interaction_seed)}),
            ObjectDetails::Source { parent,destination,.. } => {
                if let Some(parent) = parent { out["parent"] = json!({"value":parent.value,"original":parent.original}); }
                if let Some(destination) = destination { out["destination"] = json!({"value":destination.value,"original":destination.original}); }
            }
        }
        out
    }

    fn text(harness: &mut Harness, editor: &mut ObjectEditor, controller: &mut EditorController, label: &str, value: &str) {
        harness.text(label,value,|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,controller); });
        });
    }

    fn drag_number(harness: &mut Harness, editor: &mut ObjectEditor, controller: &mut EditorController, label: &str, dx: f32) {
        let output = harness.frame(Vec::new(),|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,controller); });
        });
        let from = crate::editor_test_support::center(&output,Role::SpinButton,label);
        let press = |pos,pressed| egui::Event::PointerButton {pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        for events in [vec![egui::Event::PointerMoved(from),press(from,true)],
            vec![egui::Event::PointerMoved(from+egui::vec2(dx/2.0,0.0))],vec![egui::Event::PointerMoved(from+egui::vec2(dx,0.0))],
            vec![press(from+egui::vec2(dx,0.0),false)],Vec::new()] {
            harness.frame(events,|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,controller); });
            });
        }
    }

    fn number_text(harness: &mut Harness, editor: &mut ObjectEditor, controller: &mut EditorController, label: &str, value: &str) {
        harness.click(Role::SpinButton,label,|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,controller); });
        });
        let key = |pressed| egui::Event::Key {key:egui::Key::A,physical_key:None,pressed,repeat:false,
            modifiers:egui::Modifiers::COMMAND};
        for events in [vec![key(true),egui::Event::Text(value.to_owned()),key(false)],Vec::new()] {
            harness.frame(events,|ctx| { egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,controller); }); });
        }
    }

    fn open(name: &str) -> (EditorController, ObjectEditor, Harness) {
        let dir = temp_dir(name);
        std::fs::write(dir.join("fixture.cmo3"), cmo3_bytes()).unwrap();
        let mut controller = EditorController::new();
        let opened = controller.core_request(&json!({"op": "open", "path": dir.join("fixture.cmo3").to_str().unwrap()}));
        assert_eq!(opened["succeeded"], true, "{opened}");
        let mut harness = Harness::new();
        harness.screen = egui::vec2(900.0, 1200.0);
        (controller, ObjectEditor::new(), harness)
    }

    fn click(harness: &mut Harness, editor: &mut ObjectEditor, controller: &mut EditorController, label: &str) {
        harness.click(Role::Button, label, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.show(ui, controller);
            });
        });
    }

    fn choose(harness: &mut Harness, editor: &mut ObjectEditor, controller: &mut EditorController, combo: &str, choice: &str) {
        use crate::editor_test_support::name_of;
        let output = harness.click(Role::ComboBox, combo, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, controller); });
        });
        let role = output.iter().find(|(_, node)| name_of(&output, node).as_deref() == Some(choice))
            .map(|(_, node)| node.role()).unwrap_or_else(|| panic!("missing choice {choice}"));
        harness.click(role, choice, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, controller); });
        });
    }

    fn open_rotation(name: &str, xml: &str) -> (EditorController, ObjectEditor, Harness, std::path::PathBuf) {
        let directory = temp_dir(name);
        let path = directory.join("fixture.cmo3");
        std::fs::write(&path, crate::editor_test_support::caff_with_xml(xml)).unwrap();
        let mut controller = EditorController::new();
        let opened = controller.core_request(&json!({"op": "open", "path": path}));
        assert_eq!(opened["succeeded"], true, "{opened}");
        let mut harness = Harness::new();
        harness.screen = egui::vec2(900.0, 1200.0);
        (controller, ObjectEditor::new(), harness, path)
    }

    #[test]
    fn object_panel_adds_and_selects_the_first_native_parameter() {
        let (mut controller, mut editor, mut harness, _) = open_rotation("add-first-parameter",
            include_str!("../tests/fixtures/empty-parameter-group.xml"));
        assert!(controller.snapshot()["model"]["parameters"].as_array().unwrap().is_empty());
        click(&mut harness, &mut editor, &mut controller, "Add Parameter");
        assert_eq!(controller.snapshot()["model"]["parameters"][0]["id"], "Param");
        assert_eq!(draft(&editor).guid, controller.snapshot()["model"]["parameters"][0]["guid"].as_str().unwrap());
        text(&mut harness, &mut editor, &mut controller, "Name", "Pendulum");
        assert!(editor.has_draft());
        click(&mut harness, &mut editor, &mut controller, "Apply name");
        assert_eq!(controller.snapshot()["model"]["parameters"][0]["name"], "Pendulum");
        click(&mut harness, &mut editor, &mut controller, "Add Parameter");
        assert_eq!(controller.snapshot()["model"]["parameters"][1]["id"], "Param2");
        assert_eq!(draft(&editor).guid, controller.snapshot()["model"]["parameters"][1]["guid"].as_str().unwrap());
    }

    #[test]
    fn object_drafts_applying_one_named_field_keeps_the_other_input() {
        for first in ["Apply name", "Apply ID"] {
            let (mut controller, mut editor, mut harness, _) = open_rotation(
                &format!("objects-sibling-{first}"), &crate::editor_test_support::artpath_cmo3_xml());
            for (field, value) in [("Name","Unapplied mesh name"), ("ID","ArtMeshFace")] {
                harness.text(field,value,|ctx| {
                    egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
                });
            }
            let before = controller.snapshot().clone();
            assert!(editor.has_draft());
            click(&mut harness,&mut editor,&mut controller,first);
            assert!(editor.error.is_empty(),"{}",editor.error);
            assert_eq!(controller.snapshot()["revision"].as_u64().unwrap(),before["revision"].as_u64().unwrap()+1);
            assert_eq!(draft(&editor).name.value,"Unapplied mesh name","applying ID must preserve pending Name input");
            assert_eq!(draft(&editor).id.value,"ArtMeshFace","applying Name must preserve pending ID input");
            assert!(editor.has_draft(),"the other field has not been applied");
            let output = harness.frame(Vec::new(),|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
            });
            let sibling = if first == "Apply name" {"ID"} else {"Name"};
            let expected = if first == "Apply name" {"ArtMeshFace"} else {"Unapplied mesh name"};
            assert_eq!(crate::editor_test_support::find(&output,Role::TextInput,sibling).unwrap().value(),Some(expected));
        }
    }

    #[test]
    fn object_drafts_external_revision_keeps_actual_named_input_until_explicit_resolution() {
        let (mut controller, mut editor, mut harness, _) = open_rotation(
            "objects-external-draft",&crate::editor_test_support::artpath_cmo3_xml());
        harness.text("Name","Pending local name",|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        let loaded = draft(&editor).revision;
        let response = controller.core_request(&json!({"op":"live2d.set_id","guid":"mesh-guid","id":"RemoteID",
            "expectedRevision":controller.snapshot()["revision"]}));
        assert_eq!(response["succeeded"],true,"{response}");
        let before = controller.snapshot().clone();
        harness.frame(Vec::new(),|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        assert_eq!(draft(&editor).name.value,"Pending local name","an external revision must not erase unsent input");
        assert!(editor.has_draft());
        assert_eq!(draft(&editor).revision,loaded,"an external revision cannot silently authorize stale input");
        assert_eq!(controller.snapshot(),&before);
    }

    #[test]
    fn object_drafts_all_applicable_groups_preserve_siblings_and_originals_in_each_frame_and_reopen() {
        for parameter in [false,true] {
            let actions = if parameter {vec![("Apply name","name"),("Apply ID","id"),("Apply range","range")]} else {
                vec![("Apply name","name"),("Apply ID","id"),("Move","parent"),("Reparent","destination")]};
            for &(first,applied) in &actions {
                let xml = if parameter {
                    crate::editor_test_support::artpath_cmo3_xml().replace("<CParameterSource>",
                        "<CParameterSource><s xs.n='name'>Parameter</s>")
                } else {
                    include_str!("../tests/fixtures/rotation-reparent.xml").replace("<CArtMeshGuid xs.n='guid' uuid='mesh-guid'/>",
                        "<s xs.n='localName'>Mesh</s><CArtMeshGuid xs.n='guid' uuid='mesh-guid'/>")
                };
                let (mut controller,mut editor,mut harness,path) = open_rotation(&format!("object-pairs-{parameter}-{first}"),&xml);
                if parameter { choose(&mut harness,&mut editor,&mut controller,"Object","Parameter [Parameter]"); }
                let before = controller.snapshot().clone();
                text(&mut harness,&mut editor,&mut controller,"Name","Changed display name");
                text(&mut harness,&mut editor,&mut controller,"ID",if parameter {"ParamChanged"} else {"ArtMeshChanged"});
                if parameter {
                    for (name,dx) in [("Minimum",-10.0),("Maximum",10.0),("Default",10.0)] {
                        drag_number(&mut harness,&mut editor,&mut controller,name,dx);
                    }
                    let range = range_mut(&mut editor);
                    assert!(range.values().unwrap().iter().zip(range.original).all(|(value,original)|*value != original));
                } else {
                    choose(&mut harness,&mut editor,&mut controller,"Parent Part","Arm [Part]");
                    choose(&mut harness,&mut editor,&mut controller,"Deformer destination","NewChild [Rotation]");
                }
                let pending = pairs(&editor); let guid = draft(&editor).guid.clone();
                let start = controller.snapshot()["revision"].as_u64().unwrap(); let mut observed = false;
                assert_eq!(controller.snapshot(),&before);
                harness.click(Role::Button,first,|ctx| {
                    egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
                    if controller.snapshot()["revision"].as_u64() == Some(start+1) {
                        observed = true;
                        assert_eq!(draft(&editor).guid,guid);
                        assert_eq!(draft(&editor).revision,start+1);
                        let actual = pairs(&editor);
                        assert_eq!(actual[applied]["value"],actual[applied]["original"]);
                        for &(_,sibling) in &actions {
                            if sibling != applied { assert_eq!(actual[sibling],pending[sibling],"{first} loses {sibling}"); }
                        }
                    }
                });
                assert!(observed,"{first}: {}",editor.error);
                for &(remaining,_) in &actions {
                    if remaining != first { click(&mut harness,&mut editor,&mut controller,remaining); }
                    assert!(editor.error.is_empty(),"{remaining}: {}",editor.error);
                }
                assert!(!editor.has_draft());
                assert_eq!(controller.snapshot()["revision"].as_u64(),Some(start+actions.len() as u64));
                assert_eq!(controller.snapshot()["history"]["count"].as_u64().unwrap(),
                    before["history"]["count"].as_u64().unwrap()+actions.len() as u64);
                let expected = controller.snapshot()["model"].clone();
                for _ in &actions { assert_eq!(controller.core_request(&json!({"op":"undo"}))["succeeded"],true); }
                assert_eq!(controller.snapshot()["model"],before["model"]);
                for _ in &actions { assert_eq!(controller.core_request(&json!({"op":"redo"}))["succeeded"],true); }
                assert_eq!(controller.snapshot()["model"],expected);
                let saved = path.with_file_name("saved.cmo3");
                assert_eq!(controller.core_request(&json!({"op":"save","path":saved}))["succeeded"],true);
                let mut reopened = EditorController::new();
                assert_eq!(reopened.core_request(&json!({"op":"open","path":saved}))["succeeded"],true);
                assert_eq!(reopened.snapshot()["model"],expected);
                let old = soul2d_core::caff::CaffDocument::parse(&std::fs::read(path).unwrap()).unwrap();
                let new = soul2d_core::caff::CaffDocument::parse(&std::fs::read(saved).unwrap()).unwrap();
                for entry in old.entries().iter().filter(|entry|entry.alias != "main_xml") {
                    assert_eq!(new.entry_data(&entry.name),old.entry_data(&entry.name));
                }
            }
        }
    }

    #[test]
    fn object_drafts_structural_actions_keep_the_original_owner_and_pending_metadata() {
        let dir = temp_dir("objects-structural-pending"); let path = dir.join("fixture.cmo3");
        let keyed = soul2d_core::caff::CaffDocument::parse(&keyed_cmo3_bytes()).unwrap();
        let xml = String::from_utf8(keyed.main_xml()).unwrap().replace("<CPartId xs.n='id' idstr='root'/>",
            "<CPartId xs.n='id' idstr='root'/><carray_list xs.n='_childGuids' count='1'><CArtMeshGuid uuid='mesh-guid'/></carray_list>");
        std::fs::write(&path,crate::editor_test_support::caff_with_xml(&xml)).unwrap();
        let mut controller = EditorController::new();
        assert_eq!(controller.core_request(&json!({"op":"open","path":path}))["succeeded"],true);
        let mut editor = ObjectEditor::new(); let mut harness = Harness::new(); harness.screen = egui::vec2(900.0,1600.0);
        text(&mut harness,&mut editor,&mut controller,"Name","Retained source input");
        text(&mut harness,&mut editor,&mut controller,"ID","RetainedID");
        let before = pairs(&editor); let guid = draft(&editor).guid.clone();
        for (action,key) in [("Duplicate",0.0),("Add key",0.25),("Delete key",0.25)] {
            editor.key = key;
            let revision = controller.snapshot()["revision"].as_u64().unwrap();
            click(&mut harness,&mut editor,&mut controller,action);
            assert!(editor.error.is_empty(),"{action}: {}",editor.error);
            assert_eq!(draft(&editor).guid,guid);
            assert_eq!(pairs(&editor),before);
            assert_eq!(draft(&editor).revision,revision+1);
        }
        let before = controller.snapshot().clone();
        click(&mut harness,&mut editor,&mut controller,"Delete");
        assert_eq!(controller.snapshot(),&before,"Delete cannot erase pending metadata");
        click(&mut harness,&mut editor,&mut controller,"Reload and discard all object edits");
        assert_eq!(controller.snapshot(),&before); assert!(!editor.has_draft());
        let sources = before["model"]["sources"].as_array().unwrap();
        assert!(sources.iter().any(|source|source["guid"] != guid && source["id"] == "mesh_copy"));
        assert!(sources.iter().all(|source|source["name"] != "Retained source input" && source["id"] != "RetainedID"));
    }

    #[test]
    fn object_drafts_refusal_and_no_op_keep_input_originals_and_the_redo_branch() {
        let xml = crate::editor_test_support::artpath_cmo3_xml().replace("<s xs.n='localName'>Mesh</s>","");
        let (mut controller,mut editor,mut harness,path) = open_rotation("objects-refusal-noop",&xml);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(controller.core_request(&json!({"op":"live2d.set_id","guid":"mesh-guid","id":"StoredID",
            "expectedRevision":controller.snapshot()["revision"]}))["succeeded"],true);
        assert_eq!(controller.core_request(&json!({"op":"undo"}))["succeeded"],true);
        text(&mut harness,&mut editor,&mut controller,"Name","Pending name");
        let pending = pairs(&editor); let before = controller.snapshot().clone();
        click(&mut harness,&mut editor,&mut controller,"Apply name");
        assert!(!editor.error.is_empty()); assert_eq!(pairs(&editor),pending);
        assert_eq!(controller.snapshot(),&before);
        let error = editor.error.clone();
        let output = harness.frame(Vec::new(),|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        assert!(crate::editor_test_support::texts(&output).contains(&error));
        click(&mut harness,&mut editor,&mut controller,"Apply ID");
        assert!(editor.error.is_empty()); assert_eq!(pairs(&editor),pending);
        assert_eq!(controller.snapshot(),&before,"no-op must not clear unrelated input or Redo");
        assert_eq!(std::fs::read(path).unwrap(),bytes);
        assert_eq!(controller.core_request(&json!({"op":"redo"}))["succeeded"],true);
        let before = controller.snapshot().clone();
        click(&mut harness,&mut editor,&mut controller,"Apply name");
        assert_eq!(pairs(&editor),pending); assert_eq!(controller.snapshot(),&before);
    }

    #[test]
    fn object_drafts_missing_and_empty_targets_keep_visible_input_until_explicit_discard() {
        for empty in [false,true] {
            let (mut controller,mut editor,mut harness,_) = open_rotation(&format!("objects-missing-{empty}"),
                &crate::editor_test_support::artpath_cmo3_xml());
            text(&mut harness,&mut editor,&mut controller,"Name","Pending absent object");
            let pending = pairs(&editor); let revision = draft(&editor).revision;
            let request = if empty {json!({"op":"new"})} else {json!({"op":"live2d.delete","guid":"mesh-guid",
                "expectedRevision":controller.snapshot()["revision"]})};
            let response = controller.core_request(&request); assert_eq!(response["succeeded"],true,"{response}");
            let before = controller.snapshot().clone();
            let output = harness.frame(Vec::new(),|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
            });
            assert_eq!(pairs(&editor),pending); assert_eq!(draft(&editor).guid,"mesh-guid");
            assert_eq!(draft(&editor).revision,revision); assert!(editor.has_draft());
            assert_eq!(crate::editor_test_support::find(&output,Role::TextInput,"Name").unwrap().value(),Some("Pending absent object"));
            assert!(crate::editor_test_support::find(&output,Role::Button,"Duplicate").unwrap().is_disabled());
            assert!(crate::editor_test_support::find(&output,Role::ComboBox,"Object").unwrap().is_disabled());
            click(&mut harness,&mut editor,&mut controller,"Reload and discard all object edits");
            assert!(!editor.has_draft()); assert_eq!(controller.snapshot(),&before);
            if empty {assert!(editor.loaded.is_none());} else {assert_ne!(draft(&editor).guid,"mesh-guid");}
        }
    }

    #[test]
    fn object_drafts_nonfinite_range_refuses_the_whole_group_before_json() {
        let (mut controller,mut editor,mut harness) = open("objects-nonfinite-range");
        choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
        for (field, text) in range_mut(&mut editor).fields.iter_mut().zip(["NaN","2.5","0.5"]) { field.set_text(text); }
        let before = controller.snapshot().clone();
        assert!(!editor.dispatch(ObjectAction::ApplyRange,&mut controller));
        assert!(editor.error.contains("finite")); assert_eq!(controller.snapshot(),&before);
        assert_eq!(range_mut(&mut editor).fields.each_ref().map(|field|field.raw.as_str()),["NaN","2.5","0.5"]);
        assert!(editor.has_draft());
    }

    #[test]
    fn object_raw_range_siblings_keep_text_seeds_and_baselines_through_noops_stale_and_missing() {
        let xml = crate::editor_test_support::artpath_cmo3_xml().replace("<CParameterSource>",
            "<CParameterSource><s xs.n='name'>ParamTest</s>");
        let (mut controller,mut editor,mut harness,_) = open_rotation("objects-range-sibling-state",&xml);
        choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
        text(&mut harness,&mut editor,&mut controller,"Name","Kept Parameter");
        text(&mut harness,&mut editor,&mut controller,"ID","ParamKept");
        number_text(&mut harness,&mut editor,&mut controller,"Minimum","-0.5");
        number_text(&mut harness,&mut editor,&mut controller,"Minimum","1e");
        number_text(&mut harness,&mut editor,&mut controller,"Maximum","2.5000000000000004");
        number_text(&mut harness,&mut editor,&mut controller,"Default","0.375");
        let pending = pairs(&editor)["range"].clone(); let guid = draft(&editor).guid.clone();
        for button in ["Apply name","Apply ID","Apply ID"] {
            let mut accepted = false;
            harness.click(Role::Button,button,|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| {
                    if editor.show(ui,&mut controller) {
                        accepted=true; assert_eq!(pairs(&editor)["range"],pending);
                    }
                });
            });
            assert!(accepted,"{button}: {}",editor.error);
            assert_eq!(pairs(&editor)["range"],pending);
            assert_eq!(draft(&editor).guid,guid);
        }
        let before = controller.snapshot().clone();
        assert!(!editor.dispatch(ObjectAction::Delete,&mut controller));
        assert_eq!(controller.snapshot(),&before);
        let loaded_revision = draft(&editor).revision;
        let changed = controller.core_request(&json!({"op":"live2d.set_id","guid":guid,"id":"ExternalParameter",
            "expectedRevision":controller.snapshot()["revision"]}));
        assert_eq!(changed["succeeded"],true,"{changed}");
        for op in [None,Some("undo"),Some("redo")] {
            if let Some(op) = op { assert_eq!(controller.core_request(&json!({"op":op}))["succeeded"],true); }
            let before = controller.snapshot().clone();
            harness.frame(Vec::new(),|ctx| { egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); }); });
            assert_eq!(pairs(&editor)["range"],pending);
            assert_eq!((draft(&editor).guid.as_str(),draft(&editor).revision),(guid.as_str(),loaded_revision));
            assert!(!editor.dispatch(ObjectAction::ApplyRange,&mut controller));
            assert_eq!(controller.snapshot(),&before);
        }
        let deleted = controller.core_request(&json!({"op":"live2d.parameter.delete","guid":guid,
            "expectedRevision":controller.snapshot()["revision"]}));
        assert_eq!(deleted["succeeded"],true,"{deleted}");
        let before = controller.snapshot().clone();
        harness.frame(Vec::new(),|ctx| { egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); }); });
        assert_eq!(pairs(&editor)["range"],pending); assert!(editor.has_draft());
        assert_eq!((draft(&editor).guid.as_str(),draft(&editor).revision),(guid.as_str(),loaded_revision));
        click(&mut harness,&mut editor,&mut controller,"Reload and discard all object edits");
        assert!(!editor.has_draft()); assert_eq!(controller.snapshot(),&before);
    }

    #[test]
    fn object_raw_range_reset_same_owner_and_discard_do_not_reuse_old_keyboard_text() {
        let (mut controller,mut editor,mut harness) = open("objects-range-reset-text");
        let entry = controller.snapshot()["model"]["parameters"][0].clone();
        let revision = controller.snapshot()["revision"].as_u64().unwrap();
        editor.load(&entry,true,revision);
        number_text(&mut harness,&mut editor,&mut controller,"Minimum","pending-invalid-range");
        assert!(editor.has_draft()); let before = controller.snapshot().clone();
        editor.reset(); editor.load(&entry,true,revision);
        let output = harness.frame(Vec::new(),|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        assert!(!editor.has_draft());
        assert!(!crate::editor_test_support::texts(&output).iter().any(|text|text=="pending-invalid-range"));
        number_text(&mut harness,&mut editor,&mut controller,"Minimum","-");
        click(&mut harness,&mut editor,&mut controller,"Reload and discard all object edits");
        assert!(!editor.has_draft());
        choose(&mut harness,&mut editor,&mut controller,"Object","mesh [ArtMesh]");
        choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
        harness.click(Role::SpinButton,"Minimum",|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        assert_eq!(range_mut(&mut editor).fields[0].raw,"-1");
        assert_eq!(range_mut(&mut editor).fields[0].interaction_seed,-1.0);
        assert!(!editor.has_draft()); assert_eq!(controller.snapshot(),&before);
        number_text(&mut harness,&mut editor,&mut controller,"Minimum","1e");
        let pending = pairs(&editor)["range"].clone();
        assert_eq!(controller.core_request(&json!({"op":"new"}))["succeeded"],true);
        let empty = controller.snapshot().clone();
        harness.frame(Vec::new(),|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        assert!(editor.has_draft()); assert_eq!(pairs(&editor)["range"],pending);
        click(&mut harness,&mut editor,&mut controller,"Reload and discard all object edits");
        assert!(editor.loaded.is_none()); assert!(!editor.has_draft());
        assert_eq!(controller.snapshot(),&empty);
    }

    #[test]
    fn object_raw_range_real_keyboard_accessibility_and_shift_drag_keep_numeric_interactions() {
        let (mut controller,mut editor,mut harness) = open("objects-range-keyboard-actions");
        choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
        let before = controller.snapshot().clone();
        for (action,data,expected) in [
            (egui::accesskit::Action::SetValue,Some(egui::accesskit::ActionData::NumericValue(2.5)),2.5),
            (egui::accesskit::Action::Increment,None,2.6),
            (egui::accesskit::Action::Decrement,None,2.5),
        ] {
            let output = harness.frame(Vec::new(),|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
            });
            let target = output.iter().find(|(_,node)| node.role()==Role::SpinButton &&
                crate::editor_test_support::name_of(&output,node).as_deref()==Some("Maximum")).unwrap().0;
            harness.frame(vec![egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {action,target,data})],|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
            });
            assert_eq!(range_mut(&mut editor).values().unwrap()[1],expected);
        }
        harness.click(Role::SpinButton,"Minimum",|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        let key = |key,pressed,modifiers| egui::Event::Key {key,physical_key:None,pressed,repeat:false,modifiers};
        harness.frame(vec![key(egui::Key::Tab,true,egui::Modifiers::NONE),key(egui::Key::Tab,false,egui::Modifiers::NONE)],|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        harness.frame(vec![key(egui::Key::A,true,egui::Modifiers::COMMAND),egui::Event::Text("2.75".into()),
            key(egui::Key::A,false,egui::Modifiers::COMMAND)],|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        assert_eq!(range_mut(&mut editor).fields[1].raw,"2.75");
        harness.frame(vec![key(egui::Key::ArrowLeft,true,egui::Modifiers::NONE),key(egui::Key::ArrowLeft,false,egui::Modifiers::NONE),
            egui::Event::Text("0".into())],|ctx| {
            egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
        });
        assert_eq!(range_mut(&mut editor).fields[1].raw,"2.705");
        assert_eq!(controller.snapshot(),&before);
        let mut deltas = Vec::new();
        for (name,shift) in [("objects-range-drag-normal",false),("objects-range-drag-fine",true)] {
            let (mut controller,mut editor,mut harness) = open(name);
            choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
            let before = controller.snapshot().clone();
            let output = harness.frame(Vec::new(),|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
            });
            let from = crate::editor_test_support::center(&output,Role::SpinButton,"Default");
            let modifiers = if shift {egui::Modifiers::SHIFT} else {egui::Modifiers::NONE};
            let press = |pos,pressed| egui::Event::PointerButton {pos,button:egui::PointerButton::Primary,pressed,modifiers};
            for events in [vec![egui::Event::PointerMoved(from),press(from,true)],
                vec![egui::Event::PointerMoved(from+egui::vec2(10.0,0.0))],
                vec![egui::Event::PointerMoved(from+egui::vec2(20.0,0.0))],
                vec![press(from+egui::vec2(20.0,0.0),false)],Vec::new()] {
                harness.next_input=Some(Box::new(move |input| input.modifiers=modifiers));
                harness.frame(events,|ctx| {
                    egui::CentralPanel::default().show(ctx,|ui| { editor.show(ui,&mut controller); });
                });
            }
            deltas.push(range_mut(&mut editor).values().unwrap()[2]);
            assert_eq!(controller.snapshot(),&before);
        }
        assert!(deltas[0]>0.0 && deltas[1]>0.0 && deltas[1]<deltas[0],"Shift must retain finer drag control: {deltas:?}");
    }

    #[test]
    fn rotation_destination_controls_preserve_the_model_except_target_and_positions_with_one_undo() {
        let (mut controller, mut editor, mut harness, _path) = open_rotation("object-rotation-success", include_str!("../tests/fixtures/rotation-reparent.xml"));
        let before = controller.snapshot().clone();
        choose(&mut harness, &mut editor, &mut controller, "Object", "Old [Rotation]");
        choose(&mut harness, &mut editor, &mut controller, "Object", "mesh [ArtMesh]");
        choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "NewChild [Rotation]");
        assert_eq!(controller.snapshot(), &before, "choosing a destination is only a draft");
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        let changed = controller.snapshot().clone();
        let mut expected = before["model"].clone();
        let mesh = expected["sources"].as_array_mut().unwrap().iter_mut().find(|s| s["guid"] == "mesh-guid").unwrap();
        mesh["targetDeformerGuid"] = json!("new-child-guid");
        let positions = changed["model"]["sources"].as_array().unwrap().iter().find(|s| s["guid"] == "mesh-guid")
            .unwrap()["forms"][0]["data"]["positions"].clone();
        for (actual, expected) in positions.as_array().unwrap().iter().zip([-45.25, 37.25, -47.25, 39.25, -49.25, 41.25]) {
            assert!((actual.as_f64().unwrap() - expected).abs() < 1e-12, "positions={positions}, target={}, selected={}, error={}",
                changed["model"]["sources"][0]["targetDeformerGuid"], draft(&editor).guid, editor.error);
        }
        mesh["forms"][0]["data"]["positions"] = positions;
        assert_eq!(changed["model"], expected, "{}", editor.error);
        assert_eq!(changed["revision"].as_u64().unwrap(), before["revision"].as_u64().unwrap() + 1);
        assert_eq!(changed["history"]["count"].as_u64().unwrap(), before["history"]["count"].as_u64().unwrap() + 1);
        assert_eq!(controller.core_request(&json!({"op": "undo"}))["succeeded"], true);
        assert_eq!(controller.snapshot()["model"], before["model"]);
        assert_eq!(controller.core_request(&json!({"op": "redo"}))["succeeded"], true);
        assert_eq!(controller.snapshot()["model"], changed["model"]);
        let no_op = controller.snapshot().clone();
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        assert_eq!(controller.snapshot(), &no_op);
        assert_eq!(editor.status, "Deformer target unchanged");
    }

    #[test]
    fn rotation_refusal_keeps_the_redo_branch_and_current_target_remains_a_no_op() {
        let xml = include_str!("../tests/fixtures/rotation-reparent.xml").replace(
            "<CDeformerGuid xs.n='targetDeformerGuid' xs.ref='old-guid-def'/>",
            "<CDeformerGuid xs.n='targetDeformerGuid' xs.id='target-slot' xs.ref='old-guid-def'/>");
        let (mut controller, mut editor, mut harness, path) = open_rotation("object-rotation-refusal", &xml);
        let bytes = std::fs::read(&path).unwrap();
        let edited = controller.core_request(&json!({"op": "live2d.form.set_vertex", "sourceGuid": "mesh-guid",
            "formGuid": "form-guid", "coordinateType": "DeformerLocal", "vertexIndex": 0,
            "position": [7.0, 8.0], "expectedRevision": controller.snapshot()["revision"]}));
        assert_eq!(edited["succeeded"], true, "{edited}");
        let changed = controller.snapshot()["model"].clone();
        assert_eq!(controller.core_request(&json!({"op": "undo"}))["succeeded"], true);
        let before = controller.snapshot().clone();
        assert_eq!(before["canRedo"], true);
        choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "NewChild [Rotation]");
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        assert_eq!(controller.snapshot(), &before);
        assert!(!editor.error.is_empty());
        let output = harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, &mut controller); });
        });
        assert!(crate::editor_test_support::texts(&output).iter().any(|text| text == &editor.error));
        assert!(editor.status.is_empty());
        choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "Old [Rotation]");
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        assert_eq!(controller.snapshot(), &before);
        assert!(editor.error.is_empty());
        assert_eq!(editor.status, "Deformer target unchanged");
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert_eq!(controller.core_request(&json!({"op": "redo"}))["succeeded"], true);
        assert_eq!(controller.snapshot()["model"], changed);
    }

    #[test]
    fn rotation_destinations_with_matching_labels_show_their_distinct_guids() {
        let xml = include_str!("../tests/fixtures/rotation-reparent.xml").replace("idstr='NewChild'", "idstr='Old'");
        let (mut controller, mut editor, mut harness, _path) = open_rotation("object-rotation-duplicate-labels", &xml);
        choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "Old [Rotation] (new-child-guid)");
        let output = harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, &mut controller); });
        });
        assert!(crate::editor_test_support::texts(&output).iter().any(|text| text == "Current target: Old [Rotation] (old-guid)"));
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        assert!(editor.error.is_empty(), "{}", editor.error);
        assert_eq!(controller.snapshot()["model"]["sources"][0]["targetDeformerGuid"], "new-child-guid");
    }

    #[test]
    fn rotation_draft_is_retained_on_external_revision_until_explicit_reload_and_reset() {
        let (mut controller, mut editor, mut harness, _path) = open_rotation("object-rotation-reload", include_str!("../tests/fixtures/rotation-reparent.xml"));
        choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "NewChild [Rotation]");
        let renamed = controller.core_request(&json!({"op": "live2d.set_id", "guid": "mesh-guid", "id": "renamed",
            "expectedRevision": controller.snapshot()["revision"]}));
        assert_eq!(renamed["succeeded"], true, "{renamed}");
        let before = controller.snapshot().clone();
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        assert_eq!(controller.snapshot(), &before, "stale pending destination must not apply");
        assert_eq!(destination(&editor).value,Some("new-child-guid".into()));
        assert!(editor.has_draft());
        click(&mut harness,&mut editor,&mut controller,"Reload and discard all object edits");
        assert!(!editor.has_draft());
        choose(&mut harness, &mut editor, &mut controller, "Object", "NewChild [Rotation]");
        let output = harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, &mut controller); });
        });
        assert!(has(&output, Role::ComboBox, "Deformer destination"));
        assert!(has(&output, Role::Button, "Reparent"));
        choose(&mut harness, &mut editor, &mut controller, "Object", "renamed [ArtMesh]");
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        assert_eq!(controller.snapshot(), &before, "object reload uses its actual target");
        choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "NewChild [Rotation]");
        let (other_controller, _, _, _) = open_rotation("object-rotation-reset", include_str!("../tests/fixtures/rotation-reparent.xml"));
        controller = other_controller;
        editor.reset();
        let before = controller.snapshot().clone();
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        assert_eq!(controller.snapshot(), &before, "replacement/reset clears the previous destination");
    }

    #[test]
    fn rotation_empty_choices_are_disabled_and_parameters_have_no_rotation_action() {
        let (mut controller, mut editor, mut harness) = open("object-rotation-empty");
        let before = controller.snapshot().clone();
        let output = harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, &mut controller); });
        });
        assert!(crate::editor_test_support::find(&output, Role::Button, "Reparent").unwrap().is_disabled());
        assert!(crate::editor_test_support::texts(&output).iter().any(|text| text == "No Warp or Rotation destinations are available"));
        assert_all_named(&output, "rotation controls");
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        assert_eq!(controller.snapshot(), &before);
        choose(&mut harness, &mut editor, &mut controller, "Object", "ParamTest [Parameter]");
        let output = harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, &mut controller); });
        });
        assert!(!has(&output, Role::Button, "Reparent"));
        assert!(has(&output, Role::Button, "Apply range"));
    }

    #[test]
    fn rotation_without_a_rotation_target_requires_an_explicit_choice_and_shows_the_backend_refusal() {
        let xml = include_str!("../tests/fixtures/rotation-reparent.xml").replace(
            "<CDeformerGuid xs.n='targetDeformerGuid' xs.ref='old-guid-def'/>", "<null xs.n='targetDeformerGuid'/>");
        let (mut controller, mut editor, mut harness, _path) = open_rotation("object-rotation-no-target", &xml);
        let before = controller.snapshot().clone();
        let output = harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, &mut controller); });
        });
        let text = crate::editor_test_support::texts(&output);
        assert!(text.iter().any(|text| text == "Current target: None"), "{text:?}");
        assert!(text.iter().any(|text| text == "Choose a deformer"));
        assert!(crate::editor_test_support::find(&output, Role::Button, "Reparent").unwrap().is_disabled());
        choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "NewChild [Rotation]");
        click(&mut harness, &mut editor, &mut controller, "Reparent");
        assert_eq!(controller.snapshot(), &before);
        assert!(!editor.error.is_empty());
    }

    #[test]
    fn deformer_choices_show_the_current_warp_and_canvas_separately_from_the_draft() {
        for (name, warp, shown) in [("object-rotation-warp-target", true, "Old [Warp]"),
            ("object-rotation-root-target", false, "Canvas")]
        {
            let mut xml = include_str!("../tests/fixtures/rotation-reparent.xml").to_owned();
            if warp {
                let start = xml.find("<CRotationDeformerSource xs.id='old'>").unwrap();
                let end = start + xml[start..].find("</CRotationDeformerSource>").unwrap() + "</CRotationDeformerSource>".len();
                xml.replace_range(start..end, "<CWarpDeformerSource xs.id='old'><CWarpGuid xs.n='guid' uuid='old-guid'/>\
                    <CWarpId xs.n='id' idstr='Old'/><CPartGuid xs.n='parentGuid' uuid='part-guid'/>\
                    <i xs.n='col'>1</i><i xs.n='row'>1</i><carray_list xs.n='keyforms' count='1'><CWarpDeformerForm>\
                    <CFormGuid xs.n='guid' uuid='old-form'/><CWarpDeformerSource xs.n='_source' xs.ref='old'/>\
                    <CoordType xs.n='coordType'><s xs.n='coordName'>Canvas</s></CoordType>\
                    <float-array xs.n='positions' count='8'>0 0 1 0 0 1 1 1</float-array>\
                    </CWarpDeformerForm></carray_list></CWarpDeformerSource>");
                xml = xml.replace("<CRotationDeformerSource xs.ref='old'/>", "<CWarpDeformerSource xs.ref='old'/>");
            } else {
                xml = xml.replace("<CDeformerGuid xs.n='targetDeformerGuid' xs.ref='old-guid-def'/>",
                    "<CDeformerGuid xs.n='targetDeformerGuid' uuid='71fae776-e218-4aee-873e-78e8ac0cb48a'/>");
            }
            let (mut controller, mut editor, mut harness, _path) = open_rotation(name, &xml);
            let before = controller.snapshot().clone();
            let output = harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, &mut controller); });
            });
            let texts = crate::editor_test_support::texts(&output);
            assert!(texts.iter().any(|text| text == &format!("Current target: {shown}")), "{texts:?}");
            assert!(!editor.has_draft(),"displaying the stored destination is not a user edit");
            click(&mut harness, &mut editor, &mut controller, "Reparent");
            assert_eq!(controller.snapshot(), &before);
            assert_eq!(editor.status, "Deformer target unchanged");
            choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "NewChild [Rotation]");
            let output = harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, &mut controller); });
            });
            assert!(crate::editor_test_support::texts(&output).iter().any(|text| text == &format!("Current target: {shown}")));
            click(&mut harness, &mut editor, &mut controller, "Reparent");
            if warp {
                assert!(editor.error.is_empty(), "{}", editor.error);
                assert_eq!(controller.snapshot()["model"]["sources"][0]["targetDeformerGuid"], "new-child-guid");
                choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "Canvas (detach)");
                click(&mut harness, &mut editor, &mut controller, "Reparent");
                assert!(editor.error.is_empty(), "{}", editor.error);
                assert_eq!(controller.snapshot()["model"]["sources"][0]["targetDeformerGuid"], ROOT_DEFORMER_GUID);
                assert_eq!(controller.snapshot()["model"]["sources"][0]["forms"][0]["coordinateType"], "Canvas");
                choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "Old [Warp]");
                click(&mut harness, &mut editor, &mut controller, "Reparent");
                assert!(editor.error.is_empty(), "{}", editor.error);
                assert_eq!(controller.snapshot()["model"]["sources"][0]["targetDeformerGuid"], "old-guid");
                let before_warp = controller.snapshot()["model"].clone();
                choose(&mut harness, &mut editor, &mut controller, "Object", "Old [Warp]");
                choose(&mut harness, &mut editor, &mut controller, "Deformer destination", "NewRoot [Rotation]");
                click(&mut harness, &mut editor, &mut controller, "Reparent");
                assert!(editor.error.is_empty(), "{}", editor.error);
                let model = &controller.snapshot()["model"];
                let warp = model["sources"].as_array().unwrap().iter().find(|s| s["guid"] == "old-guid").unwrap();
                assert_eq!(warp["targetDeformerGuid"], "new-root-guid");
                assert_eq!(warp["forms"][0]["coordinateType"], "DeformerLocal");
                assert_eq!(model["sources"][0], before_warp["sources"][0]);
                let origin = &warp["forms"][0]["data"]["positions"];
                assert!((origin[0].as_f64().unwrap() + 100.0).abs() < 1e-9);
                assert!((origin[1].as_f64().unwrap() + 200.0).abs() < 1e-9);
                assert_eq!(controller.core_request(&json!({"op":"undo"}))["result"]["model"], before_warp);
            } else {
                // A mesh pointing at the canvas still has DeformerLocal forms in this malformed fixture.
                assert_eq!(controller.snapshot(), &before);
                assert!(!editor.error.is_empty());
            }
        }
    }

    #[test]
    fn a_key_is_added_and_deleted_on_the_chosen_axis() {
        let dir = temp_dir("object-keys");
        std::fs::write(dir.join("fixture.cmo3"), keyed_cmo3_bytes()).unwrap();
        let mut controller = EditorController::new();
        let opened = controller.core_request(&json!({"op": "open", "path": dir.join("fixture.cmo3").to_str().unwrap()}));
        assert_eq!(opened["succeeded"], true, "{opened}");
        let mut editor = ObjectEditor::new();
        let mut harness = Harness::new();
        harness.screen = egui::vec2(900.0, 1200.0);
        let output = harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.show(ui, &mut controller);
            });
        });
        let keys = |controller: &EditorController| controller.snapshot()["model"]["sources"][0]["grid"]["axes"][0]["keys"].clone();
        assert!(has(&output, Role::ComboBox, "Key axis"));
        assert!(has(&output, Role::Button, "Add key") && has(&output, Role::Button, "Delete key"));
        editor.key = 0.25;
        click(&mut harness, &mut editor, &mut controller, "Add key");
        assert_eq!(editor.status, "Live2D object updated", "{}", editor.error);
        assert_eq!(keys(&controller), json!([-1.0, 0.25, 1.0]));
        editor.key = -1.0;
        click(&mut harness, &mut editor, &mut controller, "Delete key");
        assert_eq!(keys(&controller), json!([0.25, 1.0]), "{}", editor.error);
    }

    #[test]
    fn the_buttons_change_the_id_refuse_with_the_backend_message_and_copy_and_delete_a_parameter() {
        let (mut controller, mut editor, mut harness) = open("objects");
        let output = harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.show(ui, &mut controller);
            });
        });
        assert!(has(&output, Role::ComboBox, "Object"));
        for button in ["Apply name", "Apply ID", "Move", "Duplicate", "Delete"] {
            assert!(has(&output, Role::Button, button), "{button}");
        }
        assert!(assert_all_named(&output, "object editor") >= 6);
        assert_eq!((draft(&editor).guid.as_str(), draft(&editor).id.value.as_str()), ("mesh-guid", "mesh"));

        let start = controller.snapshot()["revision"].as_u64().unwrap();
        draft_mut(&mut editor).id.value = "ArtMeshFace".into();
        click(&mut harness, &mut editor, &mut controller, "Apply ID");
        assert_eq!(editor.status, "Live2D object updated", "{}", editor.error);
        assert_eq!(controller.snapshot()["model"]["sources"][0]["id"], "ArtMeshFace");
        assert_eq!(controller.snapshot()["revision"], start + 1);

        draft_mut(&mut editor).name.value = "Face".into();
        click(&mut harness, &mut editor, &mut controller, "Apply name");
        assert!(editor.error.contains("localName"), "{}", editor.error);
        assert_eq!(controller.snapshot()["revision"], start + 1);

        click(&mut harness,&mut editor,&mut controller,"Reload and discard all object edits");
        choose(&mut harness,&mut editor,&mut controller,"Object","ParamTest [Parameter]");
        click(&mut harness, &mut editor, &mut controller, "Duplicate");
        assert_eq!(controller.snapshot()["model"]["parameters"][1]["id"], "ParamTest_copy", "{}", editor.error);
        controller.core_request(&json!({"op": "undo"}));
        harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.show(ui, &mut controller);
            });
        });
        for (field, value) in range_mut(&mut editor).fields.iter_mut().zip([-1.0,2.0,0.5]) { field.set_number(value); }
        click(&mut harness, &mut editor, &mut controller, "Apply range");
        let edited = &controller.snapshot()["model"]["parameters"][0];
        assert_eq!((edited["maximum"].as_f64(), edited["default"].as_f64()), (Some(2.0), Some(0.5)), "{}", editor.error);
        controller.core_request(&json!({"op": "undo"}));
        click(&mut harness,&mut editor,&mut controller,"Reload and discard all object edits");
        click(&mut harness, &mut editor, &mut controller, "Delete");
        assert_eq!(editor.status, "Live2D object updated", "{}", editor.error);
        assert_eq!(controller.snapshot()["model"]["parameters"], json!([]));
        controller.core_request(&json!({"op": "undo"}));
        assert_eq!(controller.snapshot()["model"]["parameters"][0]["id"], "ParamTest", "one undo restores it");
    }

    #[test]
    fn move_sends_the_chosen_part_with_the_loaded_revision_and_one_undo_puts_the_source_back() {
        let dir = temp_dir("object-move");
        std::fs::write(dir.join("fixture.cmo3"), two_part_cmo3_bytes()).unwrap();
        let mut controller = EditorController::new();
        let opened = controller.core_request(&json!({"op": "open", "path": dir.join("fixture.cmo3").to_str().unwrap()}));
        assert_eq!(opened["succeeded"], true, "{opened}");
        let mut editor = ObjectEditor::new();
        let mut harness = Harness::new();
        harness.screen = egui::vec2(900.0, 1200.0);
        harness.frame(Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.show(ui, &mut controller);
            });
        });
        assert_eq!((draft(&editor).guid.as_str(), parent(&editor).value.as_str()), ("mesh-guid", "part-guid"));
        let start = controller.snapshot()["revision"].as_u64().unwrap();
        let source = |controller: &EditorController, guid: &str| {
            let sources = controller.snapshot()["model"]["sources"].clone();
            sources.as_array().unwrap().iter().find(|source| source["guid"] == guid).unwrap().clone()
        };
        parent_mut(&mut editor).value = "arm-guid".into();
        click(&mut harness, &mut editor, &mut controller, "Move");
        assert_eq!(editor.status, "Live2D object updated", "{}", editor.error);
        assert_eq!(controller.snapshot()["revision"], start + 1);
        assert_eq!(source(&controller, "mesh-guid")["parentPartGuid"], "arm-guid");
        assert_eq!(source(&controller, "arm-guid")["data"]["childGuids"], json!(["mesh-guid"]));
        assert_eq!(source(&controller, "part-guid")["data"]["childGuids"], json!(["arm-guid"]));
        assert_eq!((draft(&editor).guid.as_str(), parent(&editor).value.as_str()), ("mesh-guid", "arm-guid"));

        controller.core_request(&json!({"op": "undo"}));
        assert_eq!(source(&controller, "mesh-guid")["parentPartGuid"], "part-guid");
        assert_eq!(source(&controller, "part-guid")["data"]["childGuids"], json!(["mesh-guid", "arm-guid"]));
    }
}
