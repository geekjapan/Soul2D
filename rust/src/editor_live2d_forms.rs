//! Revision-guarded drafts for the Live2D source-form editor.

use eframe::egui;
use serde_json::{json, Map, Value};
use soul2d_core::editor_controller::{EditorController, FormsInputAction};

use crate::editor_input_epoch::{InputEpoch, InputEpochs, InputRefusal};
use crate::editor_number_input::{new_input_view, NumberInput};
use crate::editor_ui::tr;

fn number_values<const N: usize>(input: &[NumberInput<f64>; N]) -> Result<[f64; N], String> {
    let mut values = [0.0; N];
    for (value, input) in values.iter_mut().zip(input) { *value = input.value()?; }
    Ok(values)
}

/// The colorComposition and alphaComposition names `live2d.source.set` accepts (`native_blend::Mode::parse`).
const COLOR_COMPOSITIONS: [&str; 17] = [
    "NORMAL", "ADD", "ADD_R2", "ADD_GLOW", "DARKEN", "MULTIPLY_R2", "COLOR_BURN", "LINEAR_BURN", "LIGHTEN", "SCREEN",
    "COLOR_DODGE", "OVERLAY", "SOFTLIGHT", "HARDLIGHT", "LINEAR_LIGHT", "HSL_HUE", "HSL_COLOR",
];
const ALPHA_COMPOSITIONS: [&str; 5] = ["OVER", "ATOP", "OUT", "CONJOINT", "DISJOINT"];

/// A supported source need not have an editable primary form.
pub fn editable_source(source: &Value) -> bool {
    matches!(source["data"]["type"].as_str(), Some("ArtMesh" | "Warp" | "Part" | "Rotation" | "Glue" | "ArtPath"))
}

fn source_name(source: &Value) -> &str {
    ["name", "id", "guid"].into_iter().filter_map(|key| source[key].as_str())
        .find(|value| !value.trim().is_empty()).unwrap_or("Source")
}

fn source_label(source: &Value) -> String {
    format!("{} [{}]", source_name(source), source["data"]["type"].as_str().unwrap_or(""))
}

fn form_label(form: &Value) -> String {
    let guid = form["guid"].as_str().unwrap_or("");
    form["coordinateType"].as_str().map_or_else(|| guid.to_owned(), |coordinate| format!("{guid} ({coordinate})"))
}

/// The forms of `source` that can be edited: same data type as the source. ArtMesh and Warp forms need positions
/// and a coordinate type, Rotation and ArtPath forms a coordinate type; Part and Glue forms have neither.
pub fn editable_forms(source: &Value) -> Vec<&Value> {
    let source_type = source["data"]["type"].as_str().unwrap_or_default();
    source["forms"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|form| {
            form["data"]["type"].as_str() == Some(source_type)
                && match source_type {
                    "ArtMesh" | "Warp" => form["data"].get("positions").is_some() && form["coordinateType"].is_string(),
                    "Rotation" => form["coordinateType"].is_string(),
                    "ArtPath" => form["coordinateType"].as_str().is_some_and(|coordinate| !coordinate.is_empty()),
                    _ => true,
                }
        })
        .collect()
}

/// Part and Glue forms have no coordinate type, so the empty string stands for none.
fn same_form(form: &Value, guid: &str, coordinate: &str) -> bool {
    form["guid"].as_str() == Some(guid) && form["coordinateType"].as_str().unwrap_or_default() == coordinate
}

fn bend_handles(ui: &mut egui::Ui, form: &Value, revision: u64, source: &str) -> Option<Value> {
    let points = form["data"]["positions"].as_array()?;
    let vertices = || points.chunks_exact(2).filter_map(|p| Some([p[0].as_f64()?, p[1].as_f64()?]));
    let mut min = vertices().next()?;
    let mut max = min;
    for v in vertices() {
        for i in 0..2 {
            min[i] = min[i].min(v[i]);
            max[i] = max[i].max(v[i]);
        }
    }
    let center = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0];
    let axis = usize::from(max[1] - min[1] > max[0] - min[0]);
    let span = max[axis] - min[axis];
    if span <= 0.0 || !span.is_finite() {
        ui.label(tr("A bend needs a form with distinct vertices."));
        return None;
    }
    ui.label(tr("Drag a handle to bend this form. Release to apply."));
    let size = ui.available_width().clamp(96.0, 300.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let scale = 0.68 * f64::from(size) / span;
    let screen = |v: [f64; 2]| rect.center() + egui::vec2(
        ((v[0] - center[0]) * scale) as f32, ((v[1] - center[1]) * scale) as f32,
    );
    let mut path = [center; 3];
    path[0][axis] -= 0.6 * span;
    path[2][axis] += 0.6 * span;
    let mut target = path;
    let mut apply = false;
    let color = ui.visuals().selection.stroke.color;
    painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
    let labels = [tr("Bend start"), tr("Bend center"), tr("Bend end")];
    for (index, point) in target.iter_mut().enumerate() {
        let key = (source, form["guid"].as_str(), form["coordinateType"].as_str(), revision, index);
        let hit = egui::Rect::from_center_size(screen(*point), egui::Vec2::splat(20.0));
        let response = ui.interact(hit, ui.id().with(key), egui::Sense::drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, ui.is_enabled(), &labels[index]));
        let released = response.drag_stopped_by(egui::PointerButton::Primary);
        if ui.is_enabled() && (released || response.dragged_by(egui::PointerButton::Primary)) {
            let pointer = ui.input(|input| input.pointer.latest_pos())?;
            let next = rect.clamp(pointer);
            *point = [center[0] + f64::from(next.x - rect.center().x) / scale,
                      center[1] + f64::from(next.y - rect.center().y) / scale];
            apply = released;
        }
    }
    // A bounded live preview. The command always evaluates every vertex of the form.
    let mut dots: Vec<_> = vertices().step_by((points.len() / 2).div_ceil(2048).max(1)).collect();
    if let Err(message) = soul2d_core::mesh_edit::path_deform(&mut dots, &[], &path, &target, 40) {
        ui.colored_label(egui::Color32::LIGHT_RED, message);
        return None;
    }
    for v in dots { painter.circle_filled(screen(v), 2.0, ui.visuals().text_color()); }
    for pair in target.windows(2) {
        painter.line_segment([screen(pair[0]), screen(pair[1])], (1.5, color));
    }
    for v in target { painter.circle_filled(screen(v), 5.0, color); }
    apply.then(|| json!({"op":"live2d.form.path_deform","sourceGuid":source,"formGuid":form["guid"],
        "coordinateType":form["coordinateType"],"path":path,"target":target,"expectedRevision":revision}))
}

#[derive(Clone, Default)]
struct Reflection {
    from: usize,
    reference: Option<usize>,
    vertical: bool,
    center: usize,
    guide: f64,
    pivot: usize,
}

fn reflection_parent(source: &Value) -> Option<&str> {
    source["targetDeformerGuid"].as_str().filter(|&id| id != soul2d_core::ROOT_DEFORMER_GUID)
}

fn reflection_controls(
    ui: &mut egui::Ui, owner: &Value, target: &Value, sources: &[&Value], revision: u64,
) -> Option<Value> {
    let cells = owner["grid"]["cells"].as_array()?;
    let keys: Vec<_> = editable_forms(owner).into_iter()
        .filter(|f| f["coordinateType"] == target["coordinateType"] && f["guid"] != target["guid"]
            && cells.iter().any(|cell| cell["formGuid"] == f["guid"]))
        .collect();
    if keys.is_empty() { return None; }
    let id = ui.id().with(("reflect", revision, owner["guid"].as_str(), target["guid"].as_str()));
    let mut options: Reflection = ui.data(|data| data.get_temp(id)).unwrap_or_default();
    options.from = options.from.min(keys.len() - 1);
    ui.label(format!("{} {}", tr("Replace the selected key"), form_label(target)));
    egui::ComboBox::from_label(tr("Copy movement from"))
        .selected_text(form_label(keys[options.from])).show_ui(ui, |ui| {
            for (i, key) in keys.iter().enumerate() {
                ui.selectable_value(&mut options.from, i, form_label(key));
            }
        });
    let mut request = json!({"op":"live2d.form.reflect_motion","sourceGuid":owner["guid"],"formGuid":target["guid"],
        "fromFormGuid":keys[options.from]["guid"],"coordinateType":target["coordinateType"],"expectedRevision":revision});
    if owner["data"]["type"] == "ArtMesh" {
        let whole = tr("Flip artwork with geometry");
        if options.reference.is_some_and(|i| i >= keys.len() || i == options.from) {
            options.reference = None;
        }
        if keys.len() > 1 {
            egui::ComboBox::from_label(tr("Reference for movement"))
                .selected_text(options.reference.map_or_else(|| whole.clone(), |i| form_label(keys[i])))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut options.reference, None, whole);
                    for (i, key) in keys.iter().enumerate().filter(|(i, _)| *i != options.from) {
                        ui.selectable_value(&mut options.reference, Some(i), form_label(key));
                    }
                });
        } else {
            ui.label(whole);
        }
        if let Some(i) = options.reference { request["referenceFormGuid"] = keys[i]["guid"].clone(); }
    }
    ui.horizontal(|ui| {
        ui.radio_value(&mut options.vertical, false, tr("Mirror left and right"));
        ui.radio_value(&mut options.vertical, true, tr("Mirror up and down"));
    });
    request["axis"] = json!(if options.vertical { "vertical" } else { "horizontal" });
    let pivots: Vec<_> = sources.iter().copied()
        .filter(|s| s["data"]["type"] == "Rotation" && reflection_parent(s) == reflection_parent(owner))
        .flat_map(|s| editable_forms(s).into_iter().map(move |f| (s, f)))
        .filter(|(_, f)| f["coordinateType"] == target["coordinateType"]).collect();
    if pivots.is_empty() && options.center == 2 { options.center = 0; }
    ui.radio_value(&mut options.center, 0, tr("Canvas or parent center"));
    ui.radio_value(&mut options.center, 1, tr("Use a guide"));
    if !pivots.is_empty() { ui.radio_value(&mut options.center, 2, tr("Use a Rotation origin")); }
    match options.center {
        1 => {
            ui.horizontal(|ui| {
                let caption = ui.label(tr("Guide coordinate"));
                ui.add(egui::DragValue::new(&mut options.guide).speed(0.01)).labelled_by(caption.id);
            });
            request["center"] = json!("guide");
            request["guide"] = json!(options.guide);
        }
        2 => {
            options.pivot = options.pivot.min(pivots.len() - 1);
            let label = |(s, f): (&Value, &Value)| format!("{} {}", source_name(s), form_label(f));
            egui::ComboBox::from_label(tr("Rotation key")).selected_text(label(pivots[options.pivot])).show_ui(ui, |ui| {
                for (i, &pivot) in pivots.iter().enumerate() {
                    ui.selectable_value(&mut options.pivot, i, label(pivot));
                }
            });
            request["center"] = json!("rotation");
            request["rotationGuid"] = pivots[options.pivot].0["guid"].clone();
            request["rotationFormGuid"] = pivots[options.pivot].1["guid"].clone();
        }
        _ => request["center"] = json!("space"),
    }
    ui.data_mut(|data| data.insert_temp(id, options));
    ui.button(tr("Apply reflection")).clicked().then_some(request)
}

pub fn vertex_request(
    source: &str,
    form: &str,
    coordinate: &str,
    index: usize,
    position: [f64; 2],
    revision: u64,
) -> Result<Value, String> {
    check_identity(source, form, coordinate)?;
    if !position.iter().all(|n| n.is_finite()) {
        return Err("Live2D source coordinates must be finite".into());
    }
    Ok(json!({
        "op": "live2d.form.set_vertex", "sourceGuid": source, "formGuid": form, "coordinateType": coordinate,
        "vertexIndex": index, "position": position, "expectedRevision": revision,
    }))
}

pub fn opacity_request(source: &str, form: &str, coordinate: &str, opacity: f64, revision: u64) -> Result<Value, String> {
    check_identity(source, form, coordinate)?;
    if !opacity.is_finite() {
        return Err("Live2D opacity must be finite".into());
    }
    Ok(json!({
        "op": "live2d.form.set_opacity", "sourceGuid": source, "formGuid": form, "coordinateType": coordinate,
        "opacity": opacity, "expectedRevision": revision,
    }))
}

/// What a form without a stored draw order shows, as Cubism's default.
const DEFAULT_DRAW_ORDER: i64 = 500;

/// The stored settings of one primary form that `live2d.form.set` edits, as the draft holds them.
#[derive(Clone, Default, PartialEq)]
pub struct FormSettings {
    draw_order: i64,
    multiply: [f64; 4],
    screen: [f64; 4],
    angle: f64,
    origin: [f64; 2],
    scale: f64,
    reflect_x: bool,
    reflect_y: bool,
    intensity: f64,
}

impl FormSettings {
    fn from_form(form: &Value) -> Self {
        let data = &form["data"];
        let number = |value: &Value, default: f64| value.as_f64().filter(|n| n.is_finite()).unwrap_or(default);
        let channels = |value: &Value, default: [f64; 4]| {
            let mut out = default;
            for (slot, channel) in out.iter_mut().zip(value.as_array().into_iter().flatten()) {
                *slot = number(channel, *slot);
            }
            out
        };
        Self {
            draw_order: form["drawOrder"].as_i64().unwrap_or(DEFAULT_DRAW_ORDER),
            multiply: channels(&form["multiplyColor"], [1.0; 4]),
            screen: channels(&form["screenColor"], [0.0, 0.0, 0.0, 1.0]),
            angle: number(&data["angle"], 0.0),
            origin: [number(&data["origin"][0], 0.0), number(&data["origin"][1], 0.0)],
            scale: number(&data["scale"], 1.0),
            reflect_x: data["reflectX"].as_bool().unwrap_or(false),
            reflect_y: data["reflectY"].as_bool().unwrap_or(false),
            intensity: number(&data["intensity"], 1.0),
        }
    }
}

/// The stored settings of one supported source that `live2d.source.set` edits, as the draft holds them.
#[derive(Clone, Default, PartialEq)]
pub struct SourceSettings {
    color_composition: String,
    alpha_composition: String,
    invert_clipping_mask: bool,
    use_offscreen: bool,
    clip_guids: Vec<String>,
    closed: bool,
    division_count: u32,
    brush_guid: String,
}

impl SourceSettings {
    fn from_source(source: &Value) -> Self {
        let data = &source["data"];
        Self {
            color_composition: data["colorComposition"].as_str().unwrap_or("NORMAL").to_owned(),
            alpha_composition: data["alphaComposition"].as_str().unwrap_or("OVER").to_owned(),
            invert_clipping_mask: data["invertClippingMask"].as_bool().unwrap_or(false),
            use_offscreen: data["useOffscreen"].as_bool().unwrap_or(false),
            clip_guids: data["clipGuids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect(),
            closed: data["closed"].as_bool().unwrap_or(false),
            division_count: data["divisionCount"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or_default(),
            brush_guid: data["brushGuid"].as_str().unwrap_or_default().to_owned(),
        }
    }
}

struct FormInputs {
    draw_order: NumberInput<i64>,
    multiply: [NumberInput<f64>; 4],
    screen: [NumberInput<f64>; 4],
    angle: NumberInput<f64>,
    origin: [NumberInput<f64>; 2],
    scale: NumberInput<f64>,
    reflect_x: bool,
    reflect_y: bool,
    intensity: NumberInput<f64>,
}

impl FormInputs {
    fn new(settings: &FormSettings) -> Self {
        let colors = |values: [f64; 4], labels: [&'static str; 4]| std::array::from_fn(|at|
            NumberInput::new(values[at], labels[at], 0.01, 0.0..=1.0, 6));
        Self {
            draw_order: NumberInput::new(settings.draw_order, "Draw order", 1.0, 0.0..=1000.0, 6),
            multiply: colors(settings.multiply, ["Multiply color R", "Multiply color G", "Multiply color B", "Multiply color A"]),
            screen: colors(settings.screen, ["Screen color R", "Screen color G", "Screen color B", "Screen color A"]),
            angle: NumberInput::new(settings.angle, "Angle", 0.1, -1.0e6..=1.0e6, 6),
            origin: [NumberInput::new(settings.origin[0], "Origin X", 0.1, -1.0e6..=1.0e6, 6),
                NumberInput::new(settings.origin[1], "Origin Y", 0.1, -1.0e6..=1.0e6, 6)],
            scale: NumberInput::new(settings.scale, "Scale", 0.01, 1.0e-6..=1.0e6, 6),
            reflect_x: settings.reflect_x,
            reflect_y: settings.reflect_y,
            intensity: NumberInput::new(settings.intensity, "Intensity", 0.01, 0.0..=1.0, 6),
        }
    }

    fn values(&self) -> Result<FormSettings, String> {
        Ok(FormSettings { draw_order: self.draw_order.value()?, multiply: number_values(&self.multiply)?,
            screen: number_values(&self.screen)?, angle: self.angle.value()?, origin: number_values(&self.origin)?,
            scale: self.scale.value()?, reflect_x: self.reflect_x, reflect_y: self.reflect_y, intensity: self.intensity.value()? })
    }
}

impl Default for FormInputs {
    fn default() -> Self { Self::new(&FormSettings::default()) }
}

struct SourceInputs {
    color_composition: String,
    alpha_composition: String,
    invert_clipping_mask: bool,
    use_offscreen: bool,
    clip_guids: Vec<String>,
    closed: bool,
    division_count: NumberInput<u32>,
    brush_guid: String,
}

impl SourceInputs {
    fn new(settings: &SourceSettings) -> Self {
        Self { color_composition: settings.color_composition.clone(), alpha_composition: settings.alpha_composition.clone(),
            invert_clipping_mask: settings.invert_clipping_mask, use_offscreen: settings.use_offscreen,
            clip_guids: settings.clip_guids.clone(), closed: settings.closed,
            division_count: NumberInput::new(settings.division_count, "Division count", 1.0, 0.0..=u32::MAX as f64, 6),
            brush_guid: settings.brush_guid.clone() }
    }

    fn values(&self) -> Result<SourceSettings, String> {
        Ok(SourceSettings { color_composition: self.color_composition.clone(), alpha_composition: self.alpha_composition.clone(),
            invert_clipping_mask: self.invert_clipping_mask, use_offscreen: self.use_offscreen,
            clip_guids: self.clip_guids.clone(), closed: self.closed, division_count: self.division_count.value()?,
            brush_guid: self.brush_guid.clone() })
    }
}

impl Default for SourceInputs {
    fn default() -> Self { Self::new(&SourceSettings::default()) }
}

/// One `live2d.form.set` request with the settings of `draft` that differ from `original`. `coordinate` is empty for
/// the Part and Glue forms, which have none.
pub fn form_set_request(
    source: &str,
    form: &str,
    coordinate: &str,
    kind: &str,
    draft: &FormSettings,
    original: &FormSettings,
    revision: u64,
) -> Result<Value, String> {
    if source.is_empty() || form.is_empty() {
        return Err("Live2D source and form GUIDs are required".into());
    }
    if matches!(kind, "ArtMesh" | "Rotation" | "ArtPath") && coordinate.is_empty() {
        return Err("Live2D coordinate type is required".into());
    }
    let mut numbers = draft.multiply.iter().chain(&draft.screen).chain(&draft.origin).chain([&draft.angle, &draft.scale, &draft.intensity]);
    if kind != "ArtPath" && !numbers.all(|n| n.is_finite()) {
        return Err("Live2D form settings must be finite".into());
    }
    let mut set = Map::new();
    match kind {
        "ArtPath" => {
            if draft.draw_order != original.draw_order {
                set.insert("drawOrder".into(), json!(draft.draw_order));
            }
        }
        "ArtMesh" | "Part" => {
            if kind == "ArtMesh" && draft.draw_order != original.draw_order {
                set.insert("drawOrder".into(), json!(draft.draw_order));
            }
            for (key, new, old) in
                [("multiplyColor", &draft.multiply, &original.multiply), ("screenColor", &draft.screen, &original.screen)]
            {
                if new != old {
                    // The alpha channel goes along only when it changed, so an unchanged one is not written.
                    let sent: &[f64] = if new[3] == old[3] { &new[..3] } else { &new[..] };
                    set.insert(key.into(), json!(sent));
                }
            }
        }
        "Rotation" => {
            if draft.angle != original.angle {
                set.insert("angle".into(), json!(draft.angle));
            }
            if draft.origin != original.origin {
                set.insert("origin".into(), json!(draft.origin));
            }
            if draft.scale != original.scale {
                set.insert("scale".into(), json!(draft.scale));
            }
            if draft.reflect_x != original.reflect_x {
                set.insert("reflectX".into(), json!(draft.reflect_x));
            }
            if draft.reflect_y != original.reflect_y {
                set.insert("reflectY".into(), json!(draft.reflect_y));
            }
        }
        "Glue" => {
            if draft.intensity != original.intensity {
                set.insert("intensity".into(), json!(draft.intensity));
            }
        }
        _ => return Err(format!("{kind} forms have no stored settings")),
    }
    if set.is_empty() {
        return Err("No Live2D form setting changed".into());
    }
    let mut request = json!({"op": "live2d.form.set", "sourceGuid": source, "formGuid": form, "expectedRevision": revision});
    if !coordinate.is_empty() {
        request["coordinateType"] = json!(coordinate);
    }
    request.as_object_mut().expect("a JSON object").extend(set);
    Ok(request)
}

/// One `live2d.source.set` request with the settings of `draft` that differ from `original`.
pub fn source_set_request(
    guid: &str,
    kind: &str,
    draft: &SourceSettings,
    original: &SourceSettings,
    revision: u64,
) -> Result<Value, String> {
    if guid.is_empty() {
        return Err("Live2D source GUID is required".into());
    }
    if !matches!(kind, "ArtMesh" | "Part" | "ArtPath") {
        return Err(format!("{kind} sources have no stored settings"));
    }
    let mut set = Map::new();
    if kind != "ArtPath" && draft.color_composition != original.color_composition {
        set.insert("colorComposition".into(), json!(draft.color_composition));
    }
    if kind != "ArtPath" && draft.alpha_composition != original.alpha_composition {
        set.insert("alphaComposition".into(), json!(draft.alpha_composition));
    }
    if draft.invert_clipping_mask != original.invert_clipping_mask {
        set.insert("invertClippingMask".into(), json!(draft.invert_clipping_mask));
    }
    if kind == "Part" && draft.use_offscreen != original.use_offscreen {
        set.insert("useOffscreen".into(), json!(draft.use_offscreen));
    }
    if draft.clip_guids != original.clip_guids {
        set.insert("clipGuids".into(), json!(draft.clip_guids));
    }
    if kind == "ArtPath" {
        if draft.closed != original.closed {
            set.insert("closed".into(), json!(draft.closed));
        }
        if draft.division_count != original.division_count {
            set.insert("divisionCount".into(), json!(draft.division_count));
        }
        if draft.brush_guid != original.brush_guid {
            set.insert("brushGuid".into(), json!(draft.brush_guid));
        }
    }
    if set.is_empty() {
        return Err("No Live2D source setting changed".into());
    }
    let mut request = json!({"op": "live2d.source.set", "guid": guid, "expectedRevision": revision});
    request.as_object_mut().expect("a JSON object").extend(set);
    Ok(request)
}

fn check_identity(source: &str, form: &str, coordinate: &str) -> Result<(), String> {
    if source.is_empty() || form.is_empty() {
        return Err("Live2D source and form GUIDs are required".into());
    }
    if coordinate.is_empty() {
        return Err("Live2D coordinate type is required".into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Half {
    Form,
    Source,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct FormKey {
    source: String,
    form: String,
    coordinate: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainChoice {
    Vertex(usize),
    FormOpacity,
    ArtPathPoint(usize),
}

#[derive(Clone, PartialEq)]
struct PointValues {
    position: [f64; 2],
    start_velocity: [f64; 2],
    end_velocity: [f64; 2],
    width: f64,
    opacity: f64,
    color: [f64; 4],
    corner: bool,
}

impl PointValues {
    fn from_point(point: &Value) -> Result<Self, String> {
        let number = |value: &Value, name: &str| value.as_f64().filter(|value| value.is_finite())
            .ok_or_else(|| format!("ArtPath point {name} must be a stored finite number"));
        let pair = |name: &str| -> Result<[f64; 2], String> {
            let values = point[name].as_array().filter(|values| values.len() == 2)
                .ok_or_else(|| format!("ArtPath point {name} must contain two stored numbers"))?;
            Ok([number(&values[0], name)?, number(&values[1], name)?])
        };
        let channels = point["color"].as_array().filter(|values| values.len() == 4)
            .ok_or("ArtPath point color must contain four stored numbers")?;
        Ok(Self {
            position: pair("position")?, start_velocity: pair("startVelocity")?, end_velocity: pair("endVelocity")?,
            width: number(&point["width"], "width")?, opacity: number(&point["opacity"], "opacity")?,
            color: [number(&channels[0], "color R")?, number(&channels[1], "color G")?,
                number(&channels[2], "color B")?, number(&channels[3], "color A")?],
            corner: point["corner"].as_bool().ok_or("ArtPath point corner must be a stored boolean")?,
        })
    }

    fn changes(&self, original: &Self) -> Result<Map<String, Value>, String> {
        let mut changes = Map::new();
        for (key, current, before) in [("position", self.position, original.position),
            ("startVelocity", self.start_velocity, original.start_velocity), ("endVelocity", self.end_velocity, original.end_velocity)] {
            if current != before {
                if !current.iter().all(|value| (*value as f32).is_finite()) {
                    return Err(format!("{key} must contain two finite f32 values"));
                }
                changes.insert(key.into(), json!(current));
            }
        }
        for (key, current, before, maximum) in [("width", self.width, original.width, 1.0e6),
            ("opacity", self.opacity, original.opacity, 1.0)] {
            if current != before {
                if !current.is_finite() || !(0.0..=maximum).contains(&current) {
                    return Err(format!("ArtPath point {key} must be in 0..={maximum}"));
                }
                changes.insert(key.into(), json!(current));
            }
        }
        if self.color != original.color {
            let count = if self.color[3] == original.color[3] { 3 } else { 4 };
            if !self.color[..count].iter().all(|value| value.is_finite() && (0.0..=1.0).contains(value)) {
                return Err("ArtPath point color channels must be in 0..=1".into());
            }
            changes.insert("color".into(), json!(&self.color[..count]));
        }
        if self.corner != original.corner {
            changes.insert("corner".into(), json!(self.corner));
        }
        Ok(changes)
    }
}

struct PointInput {
    view_id: egui::Id,
    position: [String; 2],
    start_velocity: [String; 2],
    end_velocity: [String; 2],
    width: String,
    opacity: String,
    color: [String; 4],
    corner: bool,
}

impl PointInput {
    fn from_values(values: &PointValues) -> Self {
        Self {
            view_id: new_input_view(),
            position: values.position.map(|value| value.to_string()),
            start_velocity: values.start_velocity.map(|value| value.to_string()),
            end_velocity: values.end_velocity.map(|value| value.to_string()),
            width: values.width.to_string(), opacity: values.opacity.to_string(),
            color: values.color.map(|value| value.to_string()), corner: values.corner,
        }
    }

    fn values(&self) -> Result<PointValues, String> {
        let number = |text: &str, name: &str| text.trim().parse::<f64>().ok().filter(|value| value.is_finite())
            .ok_or_else(|| format!("ArtPath point {name} must be a finite number"));
        let pair = |values: &[String; 2], name: &str| -> Result<[f64; 2], String> {
            Ok([number(&values[0], name)?, number(&values[1], name)?])
        };
        Ok(PointValues {
            position: pair(&self.position, "position")?, start_velocity: pair(&self.start_velocity, "start velocity")?,
            end_velocity: pair(&self.end_velocity, "end velocity")?, width: number(&self.width, "width")?,
            opacity: number(&self.opacity, "opacity")?, color: [number(&self.color[0], "color R")?,
                number(&self.color[1], "color G")?, number(&self.color[2], "color B")?, number(&self.color[3], "color A")?],
            corner: self.corner,
        })
    }

    fn show(&mut self, ui: &mut egui::Ui) -> bool {
        fn input(ui: &mut egui::Ui, label: &str, text: &mut String) -> bool {
            ui.horizontal(|ui| {
                let caption = ui.label(label);
                ui.add(egui::TextEdit::singleline(text).desired_width(150.0)).labelled_by(caption.id).changed()
            }).inner
        }
        ui.scope_builder(egui::UiBuilder::new().id(self.view_id), |ui| {
            let mut changed = false;
            for (prefix, pair) in [("Position", &mut self.position), ("Start velocity", &mut self.start_velocity),
                ("End velocity", &mut self.end_velocity)] {
                for (axis, text) in ["X", "Y"].into_iter().zip(pair.iter_mut()) {
                    changed |= input(ui, &format!("{prefix} {axis}"), text);
                }
            }
            changed |= input(ui, "Point width", &mut self.width);
            changed |= input(ui, "Point opacity", &mut self.opacity);
            for (channel, text) in ["R", "G", "B", "A"].into_iter().zip(self.color.iter_mut()) {
                changed |= input(ui, &format!("Point color {channel}"), text);
            }
            changed | ui.checkbox(&mut self.corner, "Corner").changed()
        }).inner
    }
}

enum MainValues {
    Vertex { index: usize, original: [f64; 2], draft: [NumberInput<f64>; 2] },
    FormOpacity { original: f64, draft: NumberInput<f64> },
    ArtPathPoint { index: usize, original: PointValues, input: PointInput },
}

struct MainEdit {
    key: FormKey,
    revision: u64,
    values: MainValues,
}

enum MainDraft {
    Unloaded(MainChoice),
    Unavailable { choice: MainChoice, message: String },
    Loaded(MainEdit),
}

#[derive(Clone, Copy)]
enum PointTopology {
    Add(usize),
    Delete(usize),
}

struct CapturedTopology {
    owner: FormKey,
    selected_index: usize,
    revision: u64,
    main_epoch: InputEpoch,
    edit: PointTopology,
}

enum MainAction {
    Apply,
    Topology(CapturedTopology),
}

impl Default for MainDraft {
    fn default() -> Self { Self::Unloaded(MainChoice::Vertex(0)) }
}

impl MainDraft {
    fn revision(&self) -> Option<u64> {
        match self { Self::Loaded(edit) => Some(edit.revision), _ => None }
    }

    fn choice(&self) -> MainChoice {
        match self {
            Self::Unloaded(choice) | Self::Unavailable { choice, .. } => *choice,
            Self::Loaded(edit) => match &edit.values {
                MainValues::Vertex { index, .. } => MainChoice::Vertex(*index),
                MainValues::FormOpacity { .. } => MainChoice::FormOpacity,
                MainValues::ArtPathPoint { index, .. } => MainChoice::ArtPathPoint(*index),
            },
        }
    }

    fn is_dirty(&self) -> bool {
        matches!(self, Self::Loaded(edit) if match &edit.values {
            MainValues::Vertex { original, draft, .. } => number_values(draft).map_or(true, |values| values != *original),
            MainValues::FormOpacity { original, draft } => draft.value().map_or(true, |value| value != *original),
            MainValues::ArtPathPoint { original, input, .. } => input.values().map_or(true, |values| values != *original),
        })
    }

    fn rebase(&mut self, revision: u64) {
        if let Self::Loaded(edit) = self { edit.revision = revision; }
    }

    fn request(&self) -> Result<Option<Value>, String> {
        let Self::Loaded(edit) = self else { return Err("No editable form value is loaded".into()) };
        let key = &edit.key;
        match &edit.values {
            MainValues::Vertex { index, original, draft } => {
                let values = number_values(draft)?;
                if values == *original { return Ok(None) }
                vertex_request(&key.source, &key.form, &key.coordinate, *index, values, edit.revision).map(Some)
            }
            MainValues::FormOpacity { original, draft } => {
                let value = draft.value()?;
                if value == *original { return Ok(None) }
                opacity_request(&key.source, &key.form, &key.coordinate, value, edit.revision).map(Some)
            }
            MainValues::ArtPathPoint { index, original, input } => {
                check_identity(&key.source, &key.form, &key.coordinate)?;
                let changes = input.values()?.changes(original)?;
                if changes.is_empty() { return Ok(None) }
                let mut request = json!({"op":"live2d.artpath.point.set", "sourceGuid":key.source, "formGuid":key.form,
                    "coordinateType":key.coordinate, "index":index, "expectedRevision":edit.revision});
                request.as_object_mut().unwrap().extend(changes);
                Ok(Some(request))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StoredSections {
    form: bool,
    source: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormReloadFailure {
    MissingSource,
    MissingForm,
    InvalidStoredMetadata,
    StoredUnreconciled,
}

impl FormReloadFailure {
    fn state(self) -> &'static str {
        match self {
            Self::MissingSource => "missing_source", Self::MissingForm => "missing_form",
            Self::InvalidStoredMetadata => "invalid_stored_metadata", Self::StoredUnreconciled => "stored_unreconciled",
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct FormsDiscardTarget {
    action: FormsInputAction,
    identity: String,
    key: FormKey,
    choice: MainChoice,
    review_label: String,
}

impl std::fmt::Debug for FormsDiscardTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FormsDiscardTarget").field("action", &self.action).finish_non_exhaustive()
    }
}

impl FormsDiscardTarget {
    pub(crate) fn action(&self) -> FormsInputAction { self.action }
    pub(crate) fn review_label(&self) -> &str { &self.review_label }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FormRetained {
    main: bool,
    form: bool,
    source: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormsDiscardOutcome {
    MainDiscarded,
    FormReloaded,
    FormsReset,
    NativeIncomplete { reason:FormReloadFailure, retained:FormRetained },
}

impl FormsDiscardOutcome {
    pub(crate) fn value(self) -> Value {
        match self {
            Self::MainDiscarded => json!({"state":"main_discarded"}),
            Self::FormReloaded => json!({"state":"form_reloaded"}),
            Self::FormsReset => json!({"state":"forms_reset"}),
            Self::NativeIncomplete { reason, retained } => json!({"state":"native_incomplete", "reason":reason.state(),
                "retained":{"main":retained.main, "formSettings":retained.form, "sourceSettings":retained.source}}),
        }
    }
}

/// The drafts of the stored settings of the selected source and form. The two halves are applied separately and
/// share the revision they were loaded at.
#[derive(Default)]
struct Stored {
    /// The selection the drafts were loaded for: source, form and coordinate type.
    key: FormKey,
    loaded: bool,
    revision: u64,
    form: FormInputs,
    form_original: FormSettings,
    source: SourceInputs,
    source_original: SourceSettings,
}

impl Stored {
    fn is_dirty(&self) -> bool {
        self.form_dirty() || self.source_dirty()
    }

    fn form_dirty(&self) -> bool { self.form.values().map_or(true, |values| values != self.form_original) }
    fn source_dirty(&self) -> bool { self.source.values().map_or(true, |values| values != self.source_original) }

    fn load_form(&mut self, form: Option<&Value>) {
        self.form_original = form.map(FormSettings::from_form).unwrap_or_default();
        self.form = FormInputs::new(&self.form_original);
    }

    fn load_source(&mut self, source: &Value) {
        self.source_original = SourceSettings::from_source(source);
        self.source = SourceInputs::new(&self.source_original);
    }
}

#[derive(Default)]
pub struct FormEditor {
    epochs: InputEpochs,
    input_context: Option<InputEpoch>,
    main_epoch: Option<InputEpoch>,
    form_epoch: Option<InputEpoch>,
    source_epoch: Option<InputEpoch>,
    source: String,
    form: String,
    coordinate: String,
    last_vertex: usize,
    last_point: usize,
    main: MainDraft,
    conflict: bool,
    error: String,
    status: String,
    stored: Stored,
}

impl FormEditor {
    pub fn new() -> Self {
        Self::default()
    }

    /// A different document: forget the selection and any draft.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn has_draft(&self) -> bool {
        self.main.is_dirty() || self.stored.is_dirty()
    }

    /// Which sections are edited. Every edit of one gives it a new epoch.
    pub fn content(&self) -> String {
        format!("{:?}", (self.input_context, self.main_epoch, self.form_epoch, self.source_epoch, self.main.is_dirty(),
            self.stored.form_dirty(), self.stored.source_dirty()))
    }

    /// Runs Apply of each edited section, or reads the form again.
    pub fn resolve_draft(&mut self, controller: &mut EditorController, apply: bool) -> Result<(), String> {
        if !apply {
            self.perform_native_input_action(FormsInputAction::ReloadForm, &Value::Null);
            return Ok(());
        }
        let kind = controller.snapshot()["model"]["sources"].as_array().into_iter().flatten()
            .find(|source| source["guid"].as_str() == Some(self.stored.key.source.as_str()))
            .and_then(|source| source["data"]["type"].as_str()).unwrap_or_default().to_owned();
        let applied = (!self.main.is_dirty() || self.apply(controller))
            && (!self.stored.form_dirty() || self.apply_stored(controller, Half::Form, &kind))
            && (!self.stored.source_dirty() || self.apply_stored(controller, Half::Source, &kind));
        if applied { Ok(()) } else { Err(self.error.clone()) }
    }

    fn input_identity(&self, action: FormsInputAction) -> Option<String> {
        self.input_context?;
        match action {
            FormsInputAction::DiscardMain => self.epochs.identity(action.name(), &[self.input_context, self.main_epoch]),
            FormsInputAction::ReloadForm | FormsInputAction::ReloadForms => self.epochs.identity(action.name(),
                &[self.input_context, self.main_epoch, self.form_epoch, self.source_epoch]),
        }
    }

    fn native_input_available(&self, action: FormsInputAction, snapshot: &Value) -> bool {
        if snapshot["documentFormat"] != "live2d.cmo3" || self.input_context.is_none() { return false; }
        let sources = snapshot["model"]["sources"].as_array().map(Vec::as_slice).unwrap_or_default();
        if !sources.iter().any(editable_source) { return false; }
        let source = sources.iter().find(|source| source["guid"].as_str() == Some(self.source.as_str()) && editable_source(source));
        if source.is_none() && !self.has_draft() { return false; }
        let forms = source.map(editable_forms).unwrap_or_default();
        let form = forms.iter().copied().find(|form| same_form(form, &self.form, &self.coordinate));
        if form.is_none() {
            return action == FormsInputAction::ReloadForms && (forms.is_empty() || self.has_draft());
        }
        match action {
            FormsInputAction::ReloadForm => true,
            FormsInputAction::DiscardMain => self.main.is_dirty() && form.is_some_and(|form|
                form["data"].get("positions").is_some() || form["data"]["type"] == "ArtPath"),
            FormsInputAction::ReloadForms => false,
        }
    }

    pub(crate) fn input_snapshot(&self, snapshot: &Value) -> Value {
        let observation = |retained:bool, key:&FormKey, revision:u64, needs_form:bool, ready:bool| {
            if !retained { return "none"; }
            let source = snapshot["model"]["sources"].as_array().into_iter().flatten()
                .find(|source| source["guid"].as_str() == Some(key.source.as_str()));
            if source.is_none() || (needs_form && source.is_none_or(|source|
                !editable_forms(source).iter().any(|form| same_form(form, &key.form, &key.coordinate)))) { "missing" }
            else if !ready { "unreconciled" }
            else if snapshot["revision"].as_u64() != Some(revision) { "stale" } else { "current" }
        };
        let main_key = match &self.main { MainDraft::Loaded(main) => &main.key, _ => &self.stored.key };
        let main_revision = self.main.revision().unwrap_or(0);
        let actions: Vec<_> = FormsInputAction::ALL.into_iter().map(|action| {
            let available = self.native_input_available(action, snapshot);
            let identity = available.then(|| self.input_identity(action)).flatten();
            json!({"action":action.name(), "nativeAvailable":available, "discardable":identity.is_some(), "identity":identity})
        }).collect();
        json!({"owners":{
            "main":{"retained":self.main_epoch.is_some(), "dirty":self.main_epoch.is_some() && self.main.is_dirty(),
                "valid":self.main_epoch.map(|_| self.main.request().is_ok()),
                "observation":if matches!(self.main, MainDraft::Unavailable { .. }) { "unavailable" }
                    else { observation(self.main_epoch.is_some(), main_key, main_revision, true, true) }},
            "formSettings":{"retained":self.form_epoch.is_some(), "dirty":self.form_epoch.is_some() && self.stored.form_dirty(),
                "valid":self.form_epoch.map(|_| self.stored.form.values().is_ok()),
                "observation":observation(self.form_epoch.is_some(), &self.stored.key, self.stored.revision, true, self.stored.loaded)},
            "sourceSettings":{"retained":self.source_epoch.is_some(), "dirty":self.source_epoch.is_some() && self.stored.source_dirty(),
                "valid":self.source_epoch.map(|_| self.stored.source.values().is_ok()),
                "observation":observation(self.source_epoch.is_some(), &self.stored.key, self.stored.revision, false, self.stored.loaded)}},
            "actions":actions})
    }

    pub(crate) fn capture_discard_target(&self, action:FormsInputAction, expected:&str, snapshot:&Value)
        -> Result<FormsDiscardTarget, InputRefusal>
    {
        if !self.native_input_available(action, snapshot) { return Err(InputRefusal::Unavailable); }
        let identity = self.input_identity(action).ok_or(InputRefusal::IdentityUnavailable)?;
        if identity != expected { return Err(InputRefusal::StaleInput); }
        let source = snapshot["model"]["sources"].as_array().into_iter().flatten()
            .find(|source| source["guid"].as_str() == Some(self.source.as_str()));
        let label = source.map(source_label).unwrap_or_else(|| self.source.clone());
        let choice = self.main.choice();
        let scope = match choice {
            MainChoice::Vertex(index) => format!("vertex {index}"), MainChoice::FormOpacity => "form opacity".into(),
            MainChoice::ArtPathPoint(index) => format!("ArtPath point {index}"),
        };
        Ok(FormsDiscardTarget { action, identity, key:self.form_key(), choice,
            review_label:format!("{label} / form {} [{}] / {scope}", self.form, self.coordinate) })
    }

    pub(crate) fn check_discard_target(&self, target:&FormsDiscardTarget, snapshot:&Value) -> Result<(), InputRefusal> {
        let identity = self.input_identity(target.action).ok_or(InputRefusal::IdentityUnavailable)?;
        if self.form_key() != target.key || self.main.choice() != target.choice
            || identity != target.identity {
            return Err(InputRefusal::StaleInput);
        }
        if !self.native_input_available(target.action, snapshot) { return Err(InputRefusal::Unavailable); }
        Ok(())
    }

    pub(crate) fn discard_if_current(&mut self, target:&FormsDiscardTarget, snapshot:&Value)
        -> Result<FormsDiscardOutcome, InputRefusal>
    {
        self.check_discard_target(target, snapshot)?;
        let old = (self.main_epoch, self.form_epoch, self.source_epoch);
        self.perform_native_input_action(target.action, snapshot);
        match target.action {
            FormsInputAction::DiscardMain => Ok(FormsDiscardOutcome::MainDiscarded),
            FormsInputAction::ReloadForms => Ok(FormsDiscardOutcome::FormsReset),
            FormsInputAction::ReloadForm => {
                let failure = self.settle_form_reload(snapshot).err();
                let retained = FormRetained { main:old.0.is_some() && old.0 == self.main_epoch,
                    form:old.1.is_some() && old.1 == self.form_epoch, source:old.2.is_some() && old.2 == self.source_epoch };
                Ok(if let Some(reason) = failure {
                    FormsDiscardOutcome::NativeIncomplete { reason, retained }
                } else if retained.main || retained.form || retained.source {
                    FormsDiscardOutcome::NativeIncomplete { reason:FormReloadFailure::StoredUnreconciled, retained }
                } else { FormsDiscardOutcome::FormReloaded })
            }
        }
    }

    fn replace_main(&mut self, main: MainDraft) {
        let unchanged_empty = match (&self.main, &main) {
            (MainDraft::Unloaded(old), MainDraft::Unloaded(new)) => old == new,
            (MainDraft::Unavailable { choice:old, message:old_message },
                MainDraft::Unavailable { choice:new, message:new_message }) => old == new && old_message == new_message,
            _ => false,
        };
        if !unchanged_empty {
            self.input_context = Some(self.epochs.next());
            self.main_epoch = matches!(main, MainDraft::Loaded(_)).then(|| self.epochs.next());
        }
        self.main = main;
    }

    fn perform_native_input_action(&mut self, action: FormsInputAction, snapshot: &Value) {
        self.input_context = Some(self.epochs.next());
        match action {
            FormsInputAction::DiscardMain => {
                self.replace_main(MainDraft::Unloaded(self.main.choice()));
                self.conflict = self.stored.loaded && self.stored.is_dirty()
                    && self.stored.revision != snapshot["revision"].as_u64().unwrap_or(0);
                if !self.conflict { self.error.clear(); }
                self.status.clear();
            }
            FormsInputAction::ReloadForm => {
                self.replace_main(MainDraft::Unloaded(self.main.choice()));
                self.conflict = false;
                self.error.clear();
                self.status.clear();
                self.stored.loaded = false;
            }
            FormsInputAction::ReloadForms => self.reset(),
        }
    }

    fn prepare_main(&mut self, form: &Value, revision: u64) {
        if (form["data"].get("positions").is_some() || form["data"]["type"] == "ArtPath")
            && !matches!(self.main, MainDraft::Loaded(_)) {
            self.load_draft(form, revision);
        }
    }

    fn prepare_stored(&mut self, source: &Value, form: Option<&Value>, revision: u64)
        -> Result<StoredSections, FormReloadFailure>
    {
        let kind = source["data"]["type"].as_str().unwrap_or_default();
        let sections = StoredSections {
            form: form.is_some() && matches!(kind, "ArtMesh" | "Part" | "Rotation" | "Glue" | "ArtPath"),
            source: matches!(kind, "ArtMesh" | "Part" | "ArtPath"),
        };
        if !sections.form && !sections.source { return Ok(sections); }
        if kind == "ArtPath" && (source["data"]["closed"].as_bool().is_none()
            || source["data"]["divisionCount"].as_u64().and_then(|n| u32::try_from(n).ok()).is_none()
            || source["data"]["brushGuid"].as_str().is_none()) {
            self.error = "ArtPath stored metadata is invalid".into();
            return Err(FormReloadFailure::InvalidStoredMetadata);
        }
        self.sync_stored(source, form, revision, sections);
        Ok(sections)
    }

    fn settle_form_reload(&mut self, snapshot: &Value) -> Result<StoredSections, FormReloadFailure> {
        let source = snapshot["model"]["sources"].as_array().into_iter().flatten()
            .find(|source| source["guid"].as_str() == Some(self.source.as_str()) && editable_source(source))
            .ok_or(FormReloadFailure::MissingSource)?;
        let form = editable_forms(source).into_iter().find(|form| same_form(form, &self.form, &self.coordinate))
            .ok_or(FormReloadFailure::MissingForm)?;
        let revision = snapshot["revision"].as_u64().unwrap_or(0);
        self.prepare_main(form, revision);
        self.prepare_stored(source, Some(form), revision)
    }

    #[cfg(test)]
    pub fn fail_for_test(&mut self, error: &str) {
        self.error = error.to_owned();
    }

    #[cfg(test)]
    pub fn state(&self) -> (bool, bool, &str) {
        (self.main.is_dirty(), self.conflict, self.error.as_str())
    }

    fn load_draft(&mut self, form: &Value, revision: u64) {
        if self.main.is_dirty() {
            self.error = "Apply or discard the current form edit before loading another value".into();
            return;
        }
        let mut choice = self.main.choice();
        if form["data"]["type"] == "ArtPath" && matches!(choice, MainChoice::Vertex(_)) {
            choice = MainChoice::FormOpacity;
        }
        let values = (|| -> Result<MainValues, String> {
            match choice {
                MainChoice::Vertex(index) => {
                    let positions = form["data"]["positions"].as_array().filter(|p| !p.is_empty() && p.len() % 2 == 0)
                        .ok_or("This form has no editable vertex positions")?;
                    let index = index.min(positions.len() / 2 - 1);
                    let at = index * 2;
                    let x = positions[at].as_f64().filter(|value| value.is_finite()).ok_or("This form has invalid vertex coordinates")?;
                    let y = positions[at + 1].as_f64().filter(|value| value.is_finite()).ok_or("This form has invalid vertex coordinates")?;
                    self.last_vertex = index;
                    Ok(MainValues::Vertex { index, original: [x, y], draft: [
                        NumberInput::new(x, "Source X", 0.01, f64::NEG_INFINITY..=f64::INFINITY, 4),
                        NumberInput::new(y, "Source Y", 0.01, f64::NEG_INFINITY..=f64::INFINITY, 4)] })
                }
                MainChoice::FormOpacity => {
                    let opacity = form["opacity"].as_f64().filter(|value| value.is_finite()).ok_or("This form has invalid opacity")?;
                    Ok(MainValues::FormOpacity { original: opacity,
                        draft: NumberInput::new(opacity, "Opacity", 0.01, f64::NEG_INFINITY..=f64::INFINITY, 6) })
                }
                MainChoice::ArtPathPoint(index) => {
                    if form["data"]["type"] != "ArtPath" {
                        return Err("Control points require an ArtPath form".into());
                    }
                    let point = form["data"]["points"].as_array().and_then(|points| points.get(index))
                        .ok_or("Selected ArtPath point is unavailable")?;
                    let original = PointValues::from_point(point)?;
                    let input = PointInput::from_values(&original);
                    self.last_point = index;
                    Ok(MainValues::ArtPathPoint { index, original, input })
                }
            }
        })();
        match values {
            Ok(values) => {
                self.replace_main(MainDraft::Loaded(MainEdit { key: self.form_key(), revision, values }));
                if !(self.stored.loaded && self.stored.is_dirty() && self.stored.revision != revision) {
                    self.error.clear();
                    self.conflict = false;
                }
            }
            Err(message) => {
                self.error = message.clone();
                self.replace_main(MainDraft::Unavailable { choice, message });
            }
        }
    }

    fn form_key(&self) -> FormKey {
        FormKey { source: self.source.clone(), form: self.form.clone(), coordinate: self.coordinate.clone() }
    }

    fn choose_main(&mut self, choice: MainChoice) -> Result<(), String> {
        if self.main.is_dirty() || self.conflict {
            return Err("Apply or discard the current form edit before changing its mode or index".into());
        }
        match choice {
            MainChoice::Vertex(index) => self.last_vertex = index,
            MainChoice::ArtPathPoint(index) => self.last_point = index,
            MainChoice::FormOpacity => {}
        }
        self.input_context = Some(self.epochs.next());
        self.replace_main(MainDraft::Unloaded(choice));
        self.error.clear();
        self.status.clear();
        Ok(())
    }

    fn select_source(&mut self, guid: &str) {
        if self.has_draft() || self.conflict {
            self.error = "Apply or discard the current edits before changing source".into();
            return;
        }
        self.source = guid.to_owned();
        self.form.clear();
        self.coordinate.clear();
        self.last_vertex = 0;
        self.last_point = 0;
        self.input_context = Some(self.epochs.next());
        self.replace_main(MainDraft::default());
        self.conflict = false;
        self.error.clear();
    }

    fn select_form(&mut self, guid: &str, coordinate: &str) {
        if self.has_draft() || self.conflict {
            self.error = "Apply or discard the current edits before changing form".into();
            return;
        }
        let choice = match self.main.choice() {
            MainChoice::Vertex(_) => MainChoice::Vertex(0),
            MainChoice::FormOpacity => MainChoice::FormOpacity,
            MainChoice::ArtPathPoint(_) => MainChoice::ArtPathPoint(0),
        };
        self.form = guid.to_owned();
        self.coordinate = coordinate.to_owned();
        self.last_vertex = 0;
        self.last_point = 0;
        self.input_context = Some(self.epochs.next());
        self.replace_main(MainDraft::Unloaded(choice));
        self.conflict = false;
        self.error.clear();
    }

    /// Returns true when the session changed.
    pub fn show(&mut self, ui: &mut egui::Ui, controller: &mut EditorController) -> bool {
        let snapshot = controller.snapshot().clone();
        let model = &snapshot["model"];
        let revision = snapshot["revision"].as_u64().unwrap_or(0);
        ui.label("Live2D source forms");
        let sources: Vec<&Value> = model["sources"].as_array().into_iter().flatten().filter(|s| editable_source(s)).collect();
        if !model["sources"].is_array() {
            ui.label("No native source records are available");
            return false;
        }
        if sources.is_empty() {
            ui.label("No editable ArtMesh, Warp, Part, Rotation, Glue or ArtPath sources are available");
            return false;
        }
        let stale_main = self.main.revision().is_some_and(|loaded| loaded != revision);
        if stale_main {
            if self.main.is_dirty() {
                self.conflict = true;
                self.error = "Document changed elsewhere. Your draft is preserved; reload before applying.".into();
            } else {
                self.replace_main(MainDraft::Unloaded(self.main.choice()));
                self.error.clear();
            }
        }
        let masks: Vec<(String, String)> = sources
            .iter()
            .filter(|s| s["data"]["type"] == "ArtMesh")
            .map(|s| (s["guid"].as_str().unwrap_or_default().to_owned(), source_name(s).to_owned()))
            .collect();
        let brushes = model["brushes"].as_array().map(Vec::as_slice).unwrap_or_default();
        let editing = self.has_draft();
        let mut selected = sources.iter().copied().find(|s| s["guid"].as_str() == Some(self.source.as_str()));
        if selected.is_none() {
            if editing {
                self.conflict = true;
                self.error = "Selected source changed elsewhere. Your draft is preserved; reload before applying.".into();
            } else {
                selected = Some(sources[0]);
                let guid = sources[0]["guid"].as_str().unwrap_or_default().to_owned();
                self.select_source(&guid);
            }
        }
        let mut chosen_source = None;
        ui.add_enabled_ui(!editing, |ui| {
            egui::ComboBox::from_label("Source")
                .selected_text(selected.map_or_else(|| "Source unavailable".to_owned(), source_label))
                .show_ui(ui, |ui| {
                    for source in &sources {
                        let guid = source["guid"].as_str().unwrap_or_default();
                        if ui.selectable_label(guid == self.source, source_label(source)).clicked() {
                            chosen_source = Some(guid.to_owned());
                        }
                    }
                });
        });
        if let Some(guid) = chosen_source {
            self.select_source(&guid);
            selected = sources.iter().copied().find(|s| s["guid"].as_str() == Some(guid.as_str()));
        }
        let forms = selected.map(editable_forms).unwrap_or_default();
        let (current_form, current_coordinate) = (self.form.clone(), self.coordinate.clone());
        let matches = move |form: &Value| same_form(form, &current_form, &current_coordinate);
        let mut selected_form = forms.iter().copied().find(|form| matches(form));
        if selected_form.is_none() && !forms.is_empty() {
            if editing {
                self.conflict = true;
                self.error = "Selected form changed elsewhere. Your draft is preserved; reload before applying.".into();
            } else {
                let first = forms[0];
                self.select_form(first["guid"].as_str().unwrap_or_default(), first["coordinateType"].as_str().unwrap_or_default());
                selected_form = Some(first);
            }
        }
        let mut chosen_form = None;
        ui.add_enabled_ui(!editing && selected.is_some(), |ui| {
            egui::ComboBox::from_label("Form")
                .selected_text(selected_form.map_or_else(|| "Form unavailable".to_owned(), form_label))
                .show_ui(ui, |ui| {
                    for form in &forms {
                        let is_current = matches(*form);
                        if ui.selectable_label(is_current, form_label(form)).clicked() {
                            chosen_form = Some(*form);
                        }
                    }
                });
        });
        if let Some(form) = chosen_form {
            self.select_form(form["guid"].as_str().unwrap_or_default(), form["coordinateType"].as_str().unwrap_or_default());
            selected_form = Some(form);
        }
        let Some(form) = selected_form else {
            ui.label(if forms.is_empty() { "This source has no editable primary forms" } else { "Selected form is unavailable" });
            self.notices(ui);
            // Source settings do not require a primary form.
            let changed = selected.is_some_and(|source| self.stored_ui(ui, controller, source, None, revision, &masks, brushes));
            if self.has_draft() {
                ui.label("Reload discards the main edit, form settings and source settings.");
            }
            if ui.add_enabled(self.native_input_available(FormsInputAction::ReloadForms, &snapshot), egui::Button::new("Reload forms")).clicked() {
                self.perform_native_input_action(FormsInputAction::ReloadForms, &snapshot);
            }
            return changed;
        };
        let artpath = form["data"]["type"] == "ArtPath";
        let vertex_form = form["data"].get("positions").is_some();
        self.prepare_main(form, revision);
        if let Some(owner) = selected.filter(|s| matches!(s["data"]["type"].as_str(), Some("ArtMesh" | "Warp" | "Rotation"))
            && form["coordinateType"] == if reflection_parent(s).is_some() { "DeformerLocal" } else { "Canvas" }
            && s["grid"]["cells"].as_array().is_some_and(|cells| cells.len() >= 2
                && cells.iter().any(|cell| cell["formGuid"] == form["guid"]))) {
            let request = ui.add_enabled_ui(!self.has_draft() && !self.conflict, |ui| {
                ui.collapsing(tr("Reflect motion"), |ui| reflection_controls(ui, owner, form, &sources, revision))
                    .body_returned.flatten()
            }).inner;
            if let Some(request) = request {
                let changed = self.apply_request(controller, Ok(request));
                if changed { self.stored.loaded = false; }
                return changed;
            }
        }
        let mut changed = false;
        let mut pending_main = None;
        if vertex_form || artpath {
            let artmesh = selected.is_some_and(|s| s["data"]["type"] == "ArtMesh");
            let previous = self.main.choice();
            let mut choice = previous;
            ui.add_enabled_ui(!self.main.is_dirty() && !self.conflict, |ui| {
                if artpath {
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut choice, MainChoice::FormOpacity, "Form opacity");
                        ui.radio_value(&mut choice, MainChoice::ArtPathPoint(self.last_point), "Control point");
                    });
                } else if artmesh {
                    let mut opacity = choice == MainChoice::FormOpacity;
                    if ui.checkbox(&mut opacity, "Edit opacity").changed() {
                        choice = if opacity { MainChoice::FormOpacity } else { MainChoice::Vertex(self.last_vertex) };
                    }
                }
            });
            if choice != previous {
                if let Err(message) = self.choose_main(choice) { self.error = message; }
                self.load_draft(form, revision);
            }
            if let MainChoice::ArtPathPoint(index) = self.main.choice() {
                let points = form["data"]["points"].as_array().map(Vec::as_slice).unwrap_or_default();
                let mut selected = index;
                ui.add_enabled_ui(!self.main.is_dirty() && !self.conflict, |ui| {
                    egui::ComboBox::from_label("Point index").selected_text(index.to_string()).show_ui(ui, |ui| {
                        for (at, point) in points.iter().enumerate() {
                            let label = point["guid"].as_str().map_or_else(|| at.to_string(), |guid| format!("{at}: {guid}"));
                            ui.selectable_value(&mut selected, at, label);
                        }
                    });
                });
                if selected != index {
                    if let Err(message) = self.choose_main(MainChoice::ArtPathPoint(selected)) { self.error = message; }
                    self.load_draft(form, revision);
                }
            } else if let MainChoice::Vertex(index) = self.main.choice() {
                let count = form["data"]["positions"].as_array().map_or(0, |p| p.len() / 2);
                let mut selected = index as i64;
                let mut selected_changed = false;
                ui.add_enabled_ui(!self.main.is_dirty() && !self.conflict, |ui| {
                    ui.horizontal(|ui| {
                        let caption = ui.label("Vertex index");
                        let range = 0..=(count.max(1) as i64 - 1);
                        selected_changed = ui.add(egui::DragValue::new(&mut selected).range(range)).labelled_by(caption.id).changed();
                    });
                });
                if selected_changed && selected.max(0) as usize != index {
                    if let Err(message) = self.choose_main(MainChoice::Vertex(selected.max(0) as usize)) { self.error = message; }
                    self.load_draft(form, revision);
                }
            }
            let mut input_changed = false;
            if let MainDraft::Loaded(edit) = &mut self.main {
                ui.add_enabled_ui(!self.conflict, |ui| {
                    match &mut edit.values {
                        MainValues::FormOpacity { draft, .. } => input_changed = draft.show(ui).changed(),
                        MainValues::Vertex { draft, .. } => {
                            for field in draft { input_changed |= field.show(ui).changed(); }
                        }
                        MainValues::ArtPathPoint { input, .. } => input_changed = input.show(ui),
                    }
                });
                let label = match &edit.values {
                    MainValues::Vertex { .. } => "Apply vertex",
                    MainValues::FormOpacity { .. } => "Apply opacity",
                    MainValues::ArtPathPoint { .. } => "Apply point",
                };
                if ui.add_enabled(self.main.is_dirty() && !self.conflict, egui::Button::new(label)).clicked() {
                    pending_main = Some(MainAction::Apply);
                }
            } else if let MainDraft::Unavailable { message, .. } = &self.main {
                ui.colored_label(egui::Color32::LIGHT_RED, message);
            }
            if input_changed {
                self.main_epoch = Some(self.epochs.next());
                self.error.clear();
                self.status.clear();
            }
            if matches!(self.main.choice(), MainChoice::Vertex(_)) {
                let enabled = !self.has_draft() && !self.conflict && pending_main.is_none();
                let bend = ui.add_enabled_ui(enabled, |ui| {
                    ui.collapsing(tr("Bend along path"), |ui| bend_handles(ui, form, revision, &self.source))
                        .body_returned.flatten()
                }).inner;
                if let Some(request) = bend {
                    return self.apply_request(controller, Ok(request));
                }
            }
            if let MainChoice::ArtPathPoint(index) = self.main.choice() {
                let count = form["data"]["points"].as_array().map_or(0, Vec::len);
                ui.label("Affects every keyform. Insert and append copy each keyform's own neighbouring point.");
                ui.horizontal(|ui| {
                    for (label, edit) in [("Insert copy before", PointTopology::Add(index)),
                        ("Append copy", PointTopology::Add(count)), ("Delete point", PointTopology::Delete(index))] {
                        let action = self.capture_topology(edit, revision);
                        if ui.add_enabled(action.is_some(), egui::Button::new(label)).clicked() {
                            pending_main = action;
                        }
                    }
                });
            }
            if self.main.is_dirty() {
                ui.label("Apply or discard this edit before changing its mode or index.");
            }
            if ui.add_enabled(self.native_input_available(FormsInputAction::DiscardMain, &snapshot), egui::Button::new("Discard main edit")).clicked() {
                self.perform_native_input_action(FormsInputAction::DiscardMain, &snapshot);
                pending_main = None;
            }
        }
        self.notices(ui);
        if let Some(source) = selected {
            changed |= self.stored_ui(ui, controller, source, Some(form), revision, &masks, brushes);
        }
        if self.has_draft() {
            ui.label("Reload discards the main edit, form settings and source settings.");
        }
        if ui.add_enabled(self.native_input_available(FormsInputAction::ReloadForm, &snapshot), egui::Button::new("Reload form")).clicked() {
            self.perform_native_input_action(FormsInputAction::ReloadForm, &snapshot);
            pending_main = None;
        }
        if let Some(action) = pending_main {
            changed |= self.commit_main(controller, action);
        }
        changed
    }

    fn notices(&self, ui: &mut egui::Ui) {
        if !self.error.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_RED, self.error.as_str());
        }
        if !self.status.is_empty() {
            ui.label(self.status.as_str());
        }
    }

    /// Loads the drafts of the stored settings when the selection changed, or when the document did and no draft
    /// would be lost; a draft the document outran is kept and marked as a conflict.
    fn sync_stored(&mut self, source: &Value, form: Option<&Value>, revision: u64, sections: StoredSections) {
        let key = self.form_key();
        let stored = &mut self.stored;
        if stored.loaded && stored.key == key && stored.revision != revision && stored.is_dirty() {
            self.conflict = true;
            self.error = "Document changed elsewhere. Your draft is preserved; reload before applying.".into();
        } else if !stored.loaded || stored.key != key || stored.revision != revision {
            stored.load_form(form);
            stored.load_source(source);
            (stored.key, stored.revision, stored.loaded) = (key, revision, true);
            self.form_epoch = sections.form.then(|| self.epochs.next());
            self.source_epoch = sections.source.then(|| self.epochs.next());
        }
    }

    /// The stored settings of the selected source and, when there is one, form. Returns true when the session changed.
    fn stored_ui(
        &mut self,
        ui: &mut egui::Ui,
        controller: &mut EditorController,
        source: &Value,
        form: Option<&Value>,
        revision: u64,
        masks: &[(String, String)],
        brushes: &[Value],
    ) -> bool {
        let kind = source["data"]["type"].as_str().unwrap_or_default();
        let sections = match self.prepare_stored(source, form, revision) {
            Ok(sections) => sections,
            Err(_) => { ui.colored_label(egui::Color32::LIGHT_RED, self.error.as_str()); return false; }
        };
        if !sections.form && !sections.source { return false; }
        ui.separator();
        ui.label("Stored settings");
        let (own, mut apply) = (self.source.clone(), None);
        let (mut form_changed, mut source_changed) = (false, false);
        ui.add_enabled_ui(!self.conflict, |ui| {
            let stored = &mut self.stored;
            if sections.form {
                form_changed |= form_fields(ui, kind, &mut stored.form);
                if ui.add_enabled(stored.form_dirty(), egui::Button::new("Apply form settings")).clicked() {
                    apply = Some(Half::Form);
                }
            }
            if sections.source {
                source_changed |= source_fields(ui, kind, &mut stored.source, masks, &own, brushes);
                if ui.add_enabled(stored.source_dirty(), egui::Button::new("Apply source settings")).clicked() {
                    apply = Some(Half::Source);
                }
            }
        });
        if form_changed { self.form_epoch = Some(self.epochs.next()); }
        if source_changed { self.source_epoch = Some(self.epochs.next()); }
        apply.is_some_and(|half| self.apply_stored(controller, half, kind))
    }

    fn apply_stored(&mut self, controller: &mut EditorController, half: Half, kind: &str) -> bool {
        let stored = &self.stored;
        let request = match half {
            Half::Form => stored.form.values().and_then(|draft| form_set_request(&stored.key.source, &stored.key.form,
                &stored.key.coordinate, kind, &draft, &stored.form_original, stored.revision)),
            Half::Source => stored.source.values().and_then(|draft|
                source_set_request(&stored.key.source, kind, &draft, &stored.source_original, stored.revision)),
        };
        match send(controller, request) {
            Ok(()) => {
                // The edit was guarded by the loaded revision, so only the applied half has to be read back; the
                // other half keeps its draft on the new revision.
                let snapshot = controller.snapshot().clone();
                self.main.rebase(snapshot["revision"].as_u64().unwrap_or(0));
                let source = snapshot["model"]["sources"].as_array().into_iter().flatten().find(|s| s["guid"].as_str() == Some(self.source.as_str()));
                if let Some(source) = source {
                    match half {
                        Half::Form => {
                            let form = editable_forms(source).into_iter().find(|form| same_form(form, &self.form, &self.coordinate));
                            self.stored.load_form(form);
                            self.form_epoch = form.map(|_| self.epochs.next());
                        }
                        Half::Source => {
                            self.stored.load_source(source);
                            self.source_epoch = Some(self.epochs.next());
                        }
                    }
                    self.stored.revision = snapshot["revision"].as_u64().unwrap_or(0);
                } else {
                    self.stored.loaded = false;
                }
                self.error.clear();
                self.status = "Live2D settings updated".into();
                true
            }
            Err(message) => {
                self.conflict |= message.contains("revision conflict");
                self.error = message;
                self.status.clear();
                false
            }
        }
    }

    fn capture_topology(&self, edit: PointTopology, snapshot_revision: u64) -> Option<MainAction> {
        if self.conflict || self.main.is_dirty()
            || (self.stored.loaded && self.stored.is_dirty() && self.stored.revision != snapshot_revision) {
            return None;
        }
        let MainDraft::Loaded(main) = &self.main else { return None };
        let MainValues::ArtPathPoint { index, .. } = &main.values else { return None };
        if main.key != self.form_key() || main.revision != snapshot_revision { return None; }
        Some(MainAction::Topology(CapturedTopology {
            owner: main.key.clone(), selected_index: *index, revision: main.revision,
            main_epoch: self.main_epoch?, edit,
        }))
    }

    fn commit_main(&mut self, controller: &mut EditorController, action: MainAction) -> bool {
        let MainAction::Topology(clicked) = action else { return self.apply(controller) };
        if self.conflict || self.main.is_dirty() || self.main_epoch != Some(clicked.main_epoch)
            || self.form_key() != clicked.owner
            || !matches!(&self.main, MainDraft::Loaded(main) if main.key == clicked.owner
                && matches!(main.values, MainValues::ArtPathPoint { index, .. } if index == clicked.selected_index)) {
            return false;
        }
        let (op, index) = match clicked.edit {
            PointTopology::Add(index) => ("live2d.artpath.point.add", index),
            PointTopology::Delete(index) => ("live2d.artpath.point.delete", index),
        };
        let request = json!({"op":op,"sourceGuid":clicked.owner.source,"index":index,
            "expectedRevision":clicked.revision});
        if let Err(message) = send(controller, Ok(request)) {
            self.conflict |= message.contains("revision conflict");
            self.error = message;
            self.status.clear();
            return false;
        }
        let snapshot = controller.snapshot().clone();
        let revision = snapshot["revision"].as_u64().unwrap_or(0);
        if self.stored.loaded { self.stored.revision = revision; }
        self.conflict = false;
        let form = snapshot["model"]["sources"].as_array().into_iter().flatten()
            .find(|source| source["guid"].as_str() == Some(clicked.owner.source.as_str()))
            .and_then(|source| editable_forms(source).into_iter()
                .find(|form| same_form(form, &clicked.owner.form, &clicked.owner.coordinate)));
        if let Some((form, count)) = form.and_then(|form| form["data"]["points"].as_array()
            .filter(|points| !points.is_empty()).map(|points| (form, points.len()))) {
            let selected = match clicked.edit {
                PointTopology::Add(index) => index,
                PointTopology::Delete(index) => index.min(count - 1),
            };
            self.replace_main(MainDraft::Unloaded(MainChoice::ArtPathPoint(selected)));
            self.load_draft(form, revision);
            self.status = "ArtPath points updated".into();
        } else {
            let message = "Updated ArtPath point is unavailable".to_owned();
            self.error = message.clone();
            self.replace_main(MainDraft::Unavailable { choice:MainChoice::ArtPathPoint(index), message });
            self.status.clear();
        }
        true
    }

    fn apply(&mut self, controller: &mut EditorController) -> bool {
        let request = match self.main.request() {
            Ok(Some(request)) => Ok(request),
            Ok(None) => return false,
            Err(message) => Err(message),
        };
        self.apply_request(controller, request)
    }

    fn apply_request(&mut self, controller: &mut EditorController, request: Result<Value, String>) -> bool {
        match send(controller, request) {
            Ok(()) => {
                let snapshot = controller.snapshot().clone();
                let revision = snapshot["revision"].as_u64().unwrap_or(0);
                self.replace_main(MainDraft::Unloaded(self.main.choice()));
                self.conflict = false;
                if self.stored.loaded {
                    self.stored.revision = revision;
                }
                let source = snapshot["model"]["sources"].as_array().into_iter().flatten()
                    .find(|source| source["guid"].as_str() == Some(self.source.as_str()));
                if let Some(form) = source.and_then(|source| editable_forms(source).into_iter()
                    .find(|form| same_form(form, &self.form, &self.coordinate))) {
                    self.load_draft(form, revision);
                }
                self.error.clear();
                self.status = "Live2D form updated".into();
                true
            }
            Err(message) => {
                self.conflict |= message.contains("revision conflict");
                self.error = message;
                false
            }
        }
    }
}

fn send(controller: &mut EditorController, request: Result<Value, String>) -> Result<(), String> {
    request.and_then(|request| {
        let response = controller.core_request(&request);
        if response["succeeded"].as_bool() == Some(true) {
            Ok(())
        } else {
            Err(response["message"].as_str().unwrap_or("Live2D form edit failed").to_owned())
        }
    })
}

fn form_fields(ui: &mut egui::Ui, kind: &str, draft: &mut FormInputs) -> bool {
    let mut changed = false;
    if matches!(kind, "ArtMesh" | "ArtPath") {
        changed |= draft.draw_order.show(ui).changed();
    }
    if matches!(kind, "ArtMesh" | "Part") {
        for field in &mut draft.multiply { changed |= field.show(ui).changed(); }
        for field in &mut draft.screen { changed |= field.show(ui).changed(); }
    }
    if kind == "Rotation" {
        changed |= draft.angle.show(ui).changed();
        changed |= draft.origin[0].show(ui).changed();
        changed |= draft.origin[1].show(ui).changed();
        changed |= draft.scale.show(ui).changed();
        changed |= ui.checkbox(&mut draft.reflect_x, "Reflect X").changed();
        changed |= ui.checkbox(&mut draft.reflect_y, "Reflect Y").changed();
    }
    if kind == "Glue" {
        changed |= draft.intensity.show(ui).changed();
    }
    changed
}

fn source_fields(ui: &mut egui::Ui, kind: &str, draft: &mut SourceInputs, masks: &[(String, String)], own: &str, brushes: &[Value]) -> bool {
    let mut changed = false;
    if kind == "ArtPath" {
        changed |= ui.checkbox(&mut draft.closed, "Closed").changed();
        changed |= draft.division_count.show(ui).changed();
        let label = |brush: &Value| format!("{} [{}]", brush["name"].as_str().filter(|name| !name.is_empty())
            .or_else(|| brush["id"].as_str()).unwrap_or("Brush"), brush["guid"].as_str().unwrap_or_default());
        let selected = brushes.iter().find(|brush| brush["guid"] == draft.brush_guid)
            .map(&label).unwrap_or_else(|| draft.brush_guid.clone());
        ui.add_enabled_ui(!brushes.is_empty(), |ui| {
            egui::ComboBox::from_label("Brush").selected_text(selected).show_ui(ui, |ui| {
                for brush in brushes {
                    if let Some(guid) = brush["guid"].as_str() {
                        changed |= ui.selectable_value(&mut draft.brush_guid, guid.to_owned(), label(brush)).changed();
                    }
                }
            });
        });
    } else {
        let choices = [
            ("Color composition", &COLOR_COMPOSITIONS[..], &mut draft.color_composition),
            ("Alpha composition", &ALPHA_COMPOSITIONS[..], &mut draft.alpha_composition),
        ];
        for (label, names, value) in choices {
            egui::ComboBox::from_label(label).selected_text(value.as_str()).show_ui(ui, |ui| {
                for name in names {
                    changed |= ui.selectable_value(value, (*name).to_owned(), *name).changed();
                }
            });
        }
    }
    changed |= ui.checkbox(&mut draft.invert_clipping_mask, "Invert clipping mask").changed();
    if kind == "Part" {
        changed |= ui.checkbox(&mut draft.use_offscreen, "Use offscreen").changed();
    }
    ui.label("Clipping masks");
    egui::ScrollArea::vertical().max_height(160.0).id_salt("clipping-masks").show(ui, |ui| {
        for (guid, name) in masks.iter().filter(|(guid, _)| guid.as_str() != own) {
            let mut on = draft.clip_guids.contains(guid);
            if ui.checkbox(&mut on, name.as_str()).changed() {
                changed = true;
                if on {
                    draft.clip_guids.push(guid.clone());
                } else {
                    draft.clip_guids.retain(|clip| clip != guid);
                }
            }
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_test_support::{assert_all_named, cmo3_bytes, has, temp_dir, texts, Harness};
    use egui::accesskit::Role;

    #[test]
    fn requests_carry_identity_and_the_expected_revision_and_refuse_bad_input() {
        assert_eq!(
            vertex_request("mesh-guid", "form-guid", "Canvas", 1, [30.25, -40.5], 8).unwrap(),
            json!({"op": "live2d.form.set_vertex", "sourceGuid": "mesh-guid", "formGuid": "form-guid", "coordinateType": "Canvas",
                "vertexIndex": 1, "position": [30.25, -40.5], "expectedRevision": 8})
        );
        assert_eq!(
            opacity_request("mesh-guid", "form-guid", "Canvas", 0.5, 3).unwrap(),
            json!({"op": "live2d.form.set_opacity", "sourceGuid": "mesh-guid", "formGuid": "form-guid", "coordinateType": "Canvas",
                "opacity": 0.5, "expectedRevision": 3})
        );
        assert_eq!(vertex_request("", "f", "Canvas", 0, [0.0, 0.0], 1).unwrap_err(), "Live2D source and form GUIDs are required");
        assert_eq!(vertex_request("m", "f", "", 0, [0.0, 0.0], 1).unwrap_err(), "Live2D coordinate type is required");
        assert_eq!(vertex_request("m", "f", "Canvas", 0, [f64::NAN, 0.0], 1).unwrap_err(), "Live2D source coordinates must be finite");
        assert_eq!(opacity_request("m", "f", "Canvas", f64::INFINITY, 1).unwrap_err(), "Live2D opacity must be finite");
    }

    #[test]
    fn source_labels_fall_back_to_nonempty_identifiers_without_changing_names() {
        for (name, id, guid, expected) in [
            (Some("Face"), Some("mesh"), Some("g"), "Face"),
            (Some("  顔  "), Some("mesh"), Some("g"), "  顔  "),
            (Some(""), Some("mesh"), Some("g"), "mesh"),
            (Some(" \t"), Some("mesh"), Some("g"), "mesh"),
            (None, Some("mesh"), Some("g"), "mesh"),
            (Some(""), Some(" "), Some("g"), "g"),
            (None, None, Some("g"), "g"),
            (Some(""), Some(" "), Some("\t"), "Source"),
            (None, None, None, "Source"),
        ] {
            let source = json!({"name": name, "id": id, "guid": guid, "data": {"type": "ArtMesh"}});
            assert_eq!(source_name(&source), expected);
            assert_eq!(source_label(&source), format!("{expected} [ArtMesh]"));
        }
    }

    #[test]
    fn sources_and_forms_are_filtered_like_d() {
        let source = json!({"guid": "a", "data": {"type": "ArtMesh"}, "forms": [
            {"guid": "ok", "coordinateType": "Canvas", "data": {"type": "ArtMesh", "positions": [1, 2]}},
            {"guid": "other-type", "coordinateType": "Canvas", "data": {"type": "Warp", "positions": [1, 2]}},
            {"guid": "no-positions", "coordinateType": "Canvas", "data": {"type": "ArtMesh"}},
            {"guid": "no-coords", "data": {"type": "ArtMesh", "positions": [1, 2]}}]});
        assert!(editable_source(&source) && editable_source(&json!({"data": {"type": "Warp"}})));
        for kind in ["Part", "Rotation", "Glue", "ArtPath"] {
            assert!(editable_source(&json!({"data": {"type": kind}})), "{kind}");
        }
        assert!(!editable_source(&json!({})));
        let forms = editable_forms(&source);
        assert_eq!(forms.len(), 1);
        assert_eq!(forms[0]["guid"], "ok");
        // Part and Glue forms have no coordinate type and no positions; a Rotation form needs a coordinate type.
        let part = json!({"data": {"type": "Part"}, "forms": [{"guid": "p", "data": {"type": "Part"}}]});
        let glue = json!({"data": {"type": "Glue"}, "forms": [{"guid": "g", "data": {"type": "Glue", "intensity": 1}}]});
        let rotation = json!({"data": {"type": "Rotation"}, "forms": [
            {"guid": "r", "coordinateType": "DeformerLocal", "data": {"type": "Rotation"}},
            {"guid": "bare", "data": {"type": "Rotation"}}]});
        assert_eq!((editable_forms(&part).len(), editable_forms(&glue).len(), editable_forms(&rotation).len()), (1, 1, 1));
        assert_eq!(form_label(&part["forms"][0]), "p");
        assert_eq!(form_label(&rotation["forms"][0]), "r (DeformerLocal)");
        assert!(same_form(&part["forms"][0], "p", "") && !same_form(&rotation["forms"][0], "r", ""));
    }

    fn mesh_form() -> Value {
        json!({"guid": "f", "coordinateType": "Canvas", "drawOrder": 502, "multiplyColor": [1, 0.5, 0.25, 1],
            "screenColor": [0, 0, 0, 1], "data": {"type": "ArtMesh", "positions": [1, 2]}})
    }

    fn rotation_form() -> Value {
        json!({"guid": "r", "coordinateType": "DeformerLocal", "data": {"type": "Rotation", "angle": 15, "origin": [10, 20],
            "scale": 1, "reflectX": false, "reflectY": false}})
    }

    #[test]
    fn form_set_requests_name_only_the_changed_settings_of_the_kind() {
        let original = FormSettings::from_form(&mesh_form());
        assert_eq!((original.draw_order, original.multiply, original.screen), (502, [1.0, 0.5, 0.25, 1.0], [0.0, 0.0, 0.0, 1.0]));
        let mut draft = original.clone();
        draft.draw_order = 600;
        draft.multiply[0] = 0.5;
        draft.angle = 9.0;
        assert_eq!(
            form_set_request("m", "f", "Canvas", "ArtMesh", &draft, &original, 4).unwrap(),
            json!({"op": "live2d.form.set", "sourceGuid": "m", "formGuid": "f", "coordinateType": "Canvas",
                "expectedRevision": 4, "drawOrder": 600, "multiplyColor": [0.5, 0.5, 0.25]})
        );
        draft.screen = [0.1, 0.2, 0.3, 0.5];
        let request = form_set_request("m", "f", "Canvas", "ArtMesh", &draft, &original, 4).unwrap();
        assert_eq!(request["screenColor"], json!([0.1, 0.2, 0.3, 0.5]), "a changed alpha channel goes along");

        let original = FormSettings::from_form(&rotation_form());
        let mut draft = original.clone();
        (draft.angle, draft.origin, draft.reflect_x) = (-30.5, [12.0, 24.0], true);
        assert_eq!(
            form_set_request("m", "r", "DeformerLocal", "Rotation", &draft, &original, 2).unwrap(),
            json!({"op": "live2d.form.set", "sourceGuid": "m", "formGuid": "r", "coordinateType": "DeformerLocal",
                "expectedRevision": 2, "angle": -30.5, "origin": [12.0, 24.0], "reflectX": true})
        );
        draft.scale = 2.0;
        draft.reflect_y = true;
        let request = form_set_request("m", "r", "DeformerLocal", "Rotation", &draft, &original, 2).unwrap();
        assert_eq!((&request["scale"], &request["reflectY"]), (&json!(2.0), &json!(true)));

        // Part and Glue forms have no coordinate type, and a setting of another kind is not sent.
        let part = FormSettings::from_form(&json!({"guid": "p", "data": {"type": "Part"}}));
        let mut draft = part.clone();
        draft.draw_order = 700;
        assert_eq!(form_set_request("m", "p", "", "Part", &draft, &part, 1).unwrap_err(), "No Live2D form setting changed");
        draft.screen[1] = 1.0;
        assert_eq!(
            form_set_request("m", "p", "", "Part", &draft, &part, 1).unwrap(),
            json!({"op": "live2d.form.set", "sourceGuid": "m", "formGuid": "p", "expectedRevision": 1, "screenColor": [0.0, 1.0, 0.0]})
        );
        let glue = FormSettings::from_form(&json!({"guid": "g", "data": {"type": "Glue", "intensity": 1.5}}));
        let mut draft = glue.clone();
        draft.intensity = 0.25;
        assert_eq!(
            form_set_request("m", "g", "", "Glue", &draft, &glue, 3).unwrap(),
            json!({"op": "live2d.form.set", "sourceGuid": "m", "formGuid": "g", "expectedRevision": 3, "intensity": 0.25})
        );
    }

    #[test]
    fn form_set_requests_refuse_missing_identity_nothing_changed_and_non_finite_numbers() {
        let original = FormSettings::from_form(&mesh_form());
        let mut draft = original.clone();
        assert_eq!(form_set_request("m", "f", "Canvas", "ArtMesh", &draft, &original, 1).unwrap_err(), "No Live2D form setting changed");
        draft.draw_order = 1;
        assert_eq!(form_set_request("", "f", "Canvas", "ArtMesh", &draft, &original, 1).unwrap_err(), "Live2D source and form GUIDs are required");
        assert_eq!(form_set_request("m", "", "Canvas", "ArtMesh", &draft, &original, 1).unwrap_err(), "Live2D source and form GUIDs are required");
        assert_eq!(form_set_request("m", "f", "", "ArtMesh", &draft, &original, 1).unwrap_err(), "Live2D coordinate type is required");
        assert_eq!(form_set_request("m", "f", "Canvas", "Warp", &draft, &original, 1).unwrap_err(), "Warp forms have no stored settings");
        draft.multiply[2] = f64::NAN;
        assert_eq!(form_set_request("m", "f", "Canvas", "ArtMesh", &draft, &original, 1).unwrap_err(), "Live2D form settings must be finite");
    }

    #[test]
    fn source_set_requests_name_only_the_changed_settings_of_the_kind() {
        let mesh = json!({"guid": "m", "data": {"type": "ArtMesh", "colorComposition": "NORMAL", "alphaComposition": "OVER",
            "invertClippingMask": false, "clipGuids": ["a"]}});
        let original = SourceSettings::from_source(&mesh);
        assert_eq!((original.color_composition.as_str(), original.clip_guids.clone()), ("NORMAL", vec!["a".to_owned()]));
        let mut draft = original.clone();
        draft.color_composition = "SCREEN".into();
        draft.invert_clipping_mask = true;
        draft.clip_guids.push("b".into());
        draft.use_offscreen = true;
        assert_eq!(
            source_set_request("m", "ArtMesh", &draft, &original, 7).unwrap(),
            json!({"op": "live2d.source.set", "guid": "m", "expectedRevision": 7, "colorComposition": "SCREEN",
                "invertClippingMask": true, "clipGuids": ["a", "b"]}),
            "useOffscreen belongs to a Part only"
        );
        draft.clip_guids.clear();
        draft.alpha_composition = "ATOP".into();
        let request = source_set_request("m", "Part", &draft, &original, 7).unwrap();
        assert_eq!((&request["useOffscreen"], &request["clipGuids"], &request["alphaComposition"]), (&json!(true), &json!([]), &json!("ATOP")));

        assert_eq!(source_set_request("m", "ArtMesh", &original, &original, 1).unwrap_err(), "No Live2D source setting changed");
        assert_eq!(source_set_request("", "ArtMesh", &draft, &original, 1).unwrap_err(), "Live2D source GUID is required");
        assert_eq!(source_set_request("m", "Glue", &draft, &original, 1).unwrap_err(), "Glue sources have no stored settings");
        let bare = SourceSettings::from_source(&json!({"data": {"type": "Part"}}));
        assert_eq!((bare.color_composition.as_str(), bare.alpha_composition.as_str(), bare.use_offscreen), ("NORMAL", "OVER", false));
    }

    #[test]
    fn the_rotation_and_glue_fields_are_named_controls() {
        let mut harness = Harness::new();
        harness.screen = egui::vec2(900.0, 1500.0);
        let mut rotation = FormInputs::new(&FormSettings::from_form(&rotation_form()));
        let mut glue = FormInputs::new(&FormSettings::from_form(&json!({"guid": "g", "data": {"type": "Glue", "intensity": 0.5}})));
        let mut draw = |kind: &str, draft: &mut FormInputs| {
            for _ in 0..2 {
                harness.frame(Vec::new(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| form_fields(ui, kind, draft));
                });
            }
            harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| form_fields(ui, kind, draft));
            })
        };
        let output = draw("Rotation", &mut rotation);
        for label in ["Angle", "Origin X", "Origin Y", "Scale"] {
            assert!(texts(&output).iter().any(|t| t == label), "{label}");
        }
        for label in ["Reflect X", "Reflect Y"] {
            assert!(has(&output, Role::CheckBox, label), "{label}");
        }
        assert!(assert_all_named(&output, "rotation settings") >= 6);
        assert_eq!((rotation.angle.value().unwrap(), number_values(&rotation.origin).unwrap(), rotation.scale.value().unwrap()), (15.0, [10.0, 20.0], 1.0), "drawing leaves the draft alone");
        let output = draw("Glue", &mut glue);
        assert!(texts(&output).iter().any(|t| t == "Intensity"));
        assert!(assert_all_named(&output, "glue settings") >= 1);
        assert_eq!(glue.intensity.value().unwrap(), 0.5);
    }

    #[test]
    fn forms_raw_all_numeric_fields_preserve_unfinished_input_as_drafts() {
        let cases=[("mesh","Source X"),("mesh","Source Y"),("opacity","Opacity"),("mesh","Draw order"),
            ("mesh","Multiply color R"),("mesh","Multiply color G"),("mesh","Multiply color B"),("mesh","Multiply color A"),
            ("mesh","Screen color R"),("mesh","Screen color G"),("mesh","Screen color B"),("mesh","Screen color A"),
            ("rotation","Angle"),("rotation","Origin X"),("rotation","Origin Y"),("rotation","Scale"),("artpath","Division count")];
        for (kind,label) in cases {
            let name=format!("forms-raw-widget-{kind}-{label}");
            let mut rig=if kind=="artpath" {Rig::artpath(&name,&crate::editor_test_support::artpath_cmo3_xml())} else {Rig::new(&name)};
            rig.harness.screen=egui::vec2(1300.0,2600.0);
            if kind=="rotation" {
                let path=temp_dir(&name).join("rotation.cmo3");
                std::fs::write(&path,crate::editor_test_support::caff_with_xml(include_str!("../tests/fixtures/rotation-reparent.xml"))).unwrap();
                assert_eq!(rig.controller.core_request(&json!({"op":"open","path":path}))["succeeded"],true);
                rig.editor.reset();rig.draw();rig.choose("Source","Old [Rotation]");
            } else {rig.draw();}
            if kind=="opacity" {rig.click(Role::CheckBox,"Edit opacity");}
            let before=rig.draw();
            let number=crate::editor_test_support::find(&before,Role::SpinButton,label).expect(label).numeric_value();
            let snapshot=rig.controller.snapshot().clone();assert!(!rig.editor.has_draft());
            let output=rig.number_text(label,"unfinished-forms-number");
            let visible=texts(&output).iter().any(|text|text.contains("unfinished-forms-number"));
            let after=crate::editor_test_support::find(&output,Role::SpinButton,label).unwrap().numeric_value();
            assert!(visible);assert_eq!(number,after);assert_eq!(rig.controller.snapshot(),&snapshot);
            let dirty=rig.editor.has_draft();
            let focus=rig.harness.ctx.memory(|memory|memory.focused()).unwrap();
            rig.harness.ctx.memory_mut(|memory|memory.surrender_focus(focus));let blurred=rig.frame(Vec::new());
            assert!(dirty,"{kind} {label}: visible unparsed input is a draft");
            assert!(texts(&blurred).iter().any(|text|text.contains("unfinished-forms-number")),"{kind} {label}: blur preserves raw input");
            assert_eq!(rig.controller.snapshot(),&snapshot);
        }
        let mut stored=Stored::default();stored.form_original=FormSettings::from_form(&json!({"data":{"type":"Glue","intensity":1.5}}));
        stored.form=FormInputs::new(&stored.form_original);let mut harness=Harness::new();
        let mut draw=|ctx:&egui::Context| {egui::CentralPanel::default().show(ctx,|ui|form_fields(ui,"Glue",&mut stored.form));};
        harness.click(Role::SpinButton,"Intensity",&mut draw);
        let key=|pressed|egui::Event::Key {key:egui::Key::A,physical_key:None,pressed,repeat:false,modifiers:egui::Modifiers::COMMAND};
        harness.frame(vec![key(true),key(false),egui::Event::Text("unfinished-forms-number".into())],&mut draw);
        let output=harness.frame(Vec::new(),&mut draw);
        assert!(texts(&output).iter().any(|text|text.contains("unfinished-forms-number")));
        assert_eq!(crate::editor_test_support::find(&output,Role::SpinButton,"Intensity").unwrap().numeric_value(),Some(1.5));
        assert!(stored.is_dirty(),"Glue intensity: actual field input participates in Stored draft detection");
    }

    #[test]
    fn forms_raw_each_apply_owner_refuses_partial_commit_and_preserves_input() {
        for owner in ["main","form","source"] {
            let mut rig=if owner=="source" {Rig::artpath("forms-raw-partial-source",&crate::editor_test_support::artpath_cmo3_xml())}
                else {Rig::new(&format!("forms-raw-partial-{owner}"))};
            rig.harness.screen=egui::vec2(1300.0,2600.0);rig.draw();
            let (invalid,button)=match owner {
                "main"=>{rig.number_text("Source Y","9.5");("Source X","Apply vertex")}
                "form"=>{rig.number_text("Multiply color G","0.5");("Draw order","Apply form settings")}
                _=>{rig.click(Role::CheckBox,"Closed");("Division count","Apply source settings")}
            };
            let shown=rig.number_text(invalid,"unfinished-forms-number");
            assert!(texts(&shown).iter().any(|text|text.contains("unfinished-forms-number")));assert!(rig.editor.has_draft());
            let before=rig.controller.snapshot().clone();rig.click(Role::Button,button);
            assert_eq!(rig.controller.snapshot(),&before,"{owner} must validate its complete pending group");
            assert!(rig.editor.has_draft());assert!(!rig.editor.error.is_empty());
            assert!(texts(&rig.frame(Vec::new())).iter().any(|text|text.contains("unfinished-forms-number")));
        }
    }

    #[test]
    fn forms_raw_clean_refresh_replaces_previous_keyboard_text() {
        let mut rig=Rig::new("forms-clean-widget-refresh");rig.draw();
        let shown=rig.number_text("Source X","1.0000000000000");
        assert!(texts(&shown).iter().any(|value|value=="1.0000000000000"));assert!(!rig.editor.has_draft());
        let revision=rig.controller.snapshot()["revision"].clone();
        assert_eq!(rig.controller.core_request(&json!({"op":"live2d.form.set_vertex","sourceGuid":"mesh-guid","formGuid":"form-guid",
            "coordinateType":"Canvas","vertexIndex":0,"position":[9.5,2.0],"expectedRevision":revision}))["succeeded"],true);
        let snapshot=rig.controller.snapshot().clone();let refreshed=rig.draw();
        assert!(!texts(&refreshed).iter().any(|value|value=="1.0000000000000"),"clean refresh must replace the prior editing buffer");
        assert_eq!(rig.vertex(),[9.5,2.0]);assert!(!rig.editor.has_draft());
        rig.click(Role::SpinButton,"Source X");
        let key=|pressed|egui::Event::Key {key:egui::Key::End,physical_key:None,pressed,repeat:false,modifiers:egui::Modifiers::NONE};
        rig.frame(vec![key(true),key(false),egui::Event::Text("0".into())]);
        assert_eq!(rig.vertex(),[9.5,2.0]);assert!(!rig.editor.has_draft());assert_eq!(rig.controller.snapshot(),&snapshot);
    }

    #[test]
    fn forms_raw_numeric_grammar_preserves_finite_casts_and_refuses_nonfinite() {
        let cases=[("mesh","Draw order","5e2"),("mesh","Draw order","500.75"),("mesh","Draw order"," 5 0 0 "),
            ("mesh","Draw order","−10"),("mesh","Draw order","5000"),("mesh","Draw order","NaN"),
            ("artpath","Division count","3.75"),("artpath","Division count","1e2"),("artpath","Division count"," 2 0 "),
            ("artpath","Division count","−1"),("artpath","Division count","4294967296"),("artpath","Division count","NaN"),
            ("mesh","Multiply color R","0.1234567890123456"),("mesh","Multiply color R","1.75"),
            ("mesh","Multiply color R","NaN"),("mesh","Multiply color R","inf"),
            ("opacity","Opacity","-2.5"),("opacity","Opacity","1.00005"),("opacity","Opacity","NaN"),
            ("opacity","Opacity","inf"),("opacity","Opacity"," 0 . 7 5 ")];
        let expected=[500.0,500.0,500.0,0.0,1000.0,0.0,3.0,100.0,20.0,0.0,u32::MAX as f64,0.0,
            0.1234567890123456,1.0,0.0,0.0,-2.5,1.00005,0.0,0.0,0.75];
        for (at,(kind,label,text)) in cases.into_iter().enumerate() {
            let name=format!("forms-number-grammar-{at}");
            let mut rig=if kind=="artpath" {Rig::artpath(&name,&crate::editor_test_support::artpath_cmo3_xml())}else{Rig::new(&name)};
            rig.harness.screen=egui::vec2(1300.0,2600.0);rig.draw();
            if kind=="opacity" {rig.click(Role::CheckBox,"Edit opacity");}
            let original=crate::editor_test_support::find(&rig.draw(),Role::SpinButton,label).unwrap().numeric_value().unwrap();
            let before=rig.controller.snapshot().clone();let output=rig.number_text(label,text);
            assert_eq!(rig.controller.snapshot(),&before);
            if matches!(text,"NaN"|"inf") {
                assert!(rig.editor.has_draft());
                rig.click(Role::Button,match label {"Opacity"=>"Apply opacity","Division count"=>"Apply source settings",_=>"Apply form settings"});
                assert_eq!(rig.controller.snapshot(),&before,"{label} {text}: nonfinite raw must not become a clamped value");
                assert!(rig.editor.has_draft() && !rig.editor.error.is_empty());
                assert!(texts(&rig.frame(Vec::new())).iter().any(|value|value==text));
            } else {
                assert_eq!(crate::editor_test_support::find(&output,Role::SpinButton,label).unwrap().numeric_value(),Some(expected[at]),"{label} {text}");
                assert_eq!(rig.editor.has_draft(),expected[at]!=original,"{label} {text}");
            }
        }
    }

    #[test]
    fn forms_raw_loaded_legacy_numbers_keep_precision_and_unchanged_members() {
        let mut settings=FormSettings::from_form(&mesh_form());
        settings.draw_order=9_007_199_254_740_993;settings.multiply[0]=0.1234567890123456;settings.multiply[3]=2.25;
        let original=settings.clone();let mut input=FormInputs::new(&settings);let mut harness=Harness::new();harness.screen=egui::vec2(1200.0,1800.0);
        for _ in 0..3 {harness.frame(Vec::new(),|ctx| {egui::CentralPanel::default().show(ctx,|ui|form_fields(ui,"ArtMesh",&mut input));});}
        assert!(input.values().unwrap()==original,"rendering must not round i64, precision or legacy alpha through the widget f64 bridge");
        settings.multiply[1]=0.75;
        let request=form_set_request("mesh-guid","form-guid","Canvas","ArtMesh",&settings,&original,1).unwrap();
        assert_eq!(request["multiplyColor"],json!([0.1234567890123456,0.75,0.25]));
        assert!(request.get("drawOrder").is_none());
    }

    #[test]
    fn forms_raw_pristine_legacy_focus_keeps_exact_loaded_values() {
        for label in ["Draw order", "Multiply color R", "Multiply color A"] {
            let mut settings = FormSettings::from_form(&mesh_form());
            settings.draw_order = 9_007_199_254_740_993;
            settings.multiply[0] = 0.1234567890123456;
            settings.multiply[3] = 2.25;
            let original = settings.clone();
            let mut input = FormInputs::new(&settings);
            let mut harness = Harness::new();
            harness.screen = egui::vec2(1200.0, 1800.0);
            let mut draw = |ctx: &egui::Context| {
                egui::CentralPanel::default().show(ctx, |ui| form_fields(ui, "ArtMesh", &mut input));
            };
            harness.click(Role::SpinButton, label, &mut draw);
            let focus = harness.ctx.memory(|memory| memory.focused()).unwrap();
            harness.ctx.memory_mut(|memory| memory.surrender_focus(focus));
            harness.frame(Vec::new(), &mut draw);
            assert!(input.values().unwrap() == original, "{label}: focus alone must not round or clamp a loaded value");
        }
    }

    #[test]
    fn forms_raw_identical_legacy_text_is_an_authored_clamped_edit() {
        let mut settings = FormSettings::from_form(&mesh_form());
        settings.multiply[3] = 2.25;
        let mut input = FormInputs::new(&settings);
        let mut harness = Harness::new();
        harness.screen = egui::vec2(1200.0, 1800.0);
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| form_fields(ui, "ArtMesh", &mut input));
        };
        harness.click(Role::SpinButton, "Multiply color A", &mut draw);
        let key = |pressed| egui::Event::Key { key: egui::Key::A, physical_key: None, pressed, repeat: false,
            modifiers: egui::Modifiers::COMMAND };
        harness.frame(vec![key(true), key(false), egui::Event::Text("2.25".into())], &mut draw);
        harness.frame(Vec::new(), &mut draw);
        assert_eq!(input.values().unwrap().multiply[3], 1.0, "authored input follows the native clamp even when its bytes match the loaded value");
    }

    #[test]
    fn forms_raw_invalid_siblings_survive_each_successful_apply_invocation() {
        for first in ["Apply opacity", "Apply form settings", "Apply source settings"] {
            let mut rig = Rig::artpath(&format!("forms-raw-siblings-{first}"), &crate::editor_test_support::artpath_cmo3_xml());
            rig.harness.screen = egui::vec2(1300.0, 2600.0);
            rig.draw();
            for (label, raw) in [("Opacity", "pending-main"), ("Draw order", "pending-form"), ("Division count", "pending-source")] {
                rig.number_text(label, raw);
            }
            let (label, value) = match first {
                "Apply opacity" => ("Opacity", "0.5"),
                "Apply form settings" => ("Draw order", "900"),
                _ => ("Division count", "21"),
            };
            rig.number_text(label, value);
            let form_original = rig.editor.stored.form_original.clone();
            let source_original = rig.editor.stored.source_original.clone();
            let start = rig.revision();
            let mut applied = 0;
            rig.click_observing(first, |editor, controller| {
                let revision = controller.snapshot()["revision"].as_u64().unwrap();
                if revision > start {
                    applied += 1;
                    assert!(!editor.conflict && editor.error.is_empty());
                    assert_eq!(editor.main.revision(), Some(revision));
                    assert_eq!(editor.stored.revision, revision);
                    assert_eq!(editor.main.is_dirty(), first != "Apply opacity");
                    assert_eq!(editor.stored.form.values().is_err(), first != "Apply form settings");
                    assert_eq!(editor.stored.source.values().is_err(), first != "Apply source settings");
                    if first != "Apply form settings" { assert!(editor.stored.form_original == form_original); }
                    if first != "Apply source settings" { assert!(editor.stored.source_original == source_original); }
                }
            });
            assert!(applied > 0);
            assert_eq!(rig.revision(), start + 1);
            let output = rig.draw();
            for (button, raw) in [("Apply opacity", "pending-main"), ("Apply form settings", "pending-form"), ("Apply source settings", "pending-source")] {
                assert_eq!(texts(&output).iter().any(|text| text == raw), button != first);
            }
        }
    }

    #[test]
    fn forms_discard_observation_is_pure_unopened_and_never_discloses_input() {
        let mut rig = Rig::new("forms-discard-observation");
        let before = rig.controller.snapshot().clone();
        let unopened = rig.editor.input_snapshot(&before);
        for _ in 0..5 { assert_eq!(rig.editor.input_snapshot(&before), unopened); }
        assert!(rig.editor.input_context.is_none() && rig.editor.main_epoch.is_none());
        assert!(!rig.editor.stored.loaded && rig.editor.form_epoch.is_none() && rig.editor.source_epoch.is_none());
        assert!(unopened["actions"].as_array().unwrap().iter().all(|action| action["identity"].is_null() && action["nativeAvailable"] == false));
        rig.draw(); rig.number_text("Source X", "never-disclose-pending-input");
        let observed = rig.editor.input_snapshot(&before);
        let encoded = observed.to_string();
        for secret in ["never-disclose-pending-input", "mesh-guid", "form-guid", "Source X"] {
            assert!(!encoded.contains(secret));
        }
        assert_eq!(observed["owners"]["main"]["dirty"], true);
        assert_eq!(observed["owners"]["main"]["valid"], false);
        let identity = rig.editor.input_identity(FormsInputAction::DiscardMain).unwrap();
        let target = rig.editor.capture_discard_target(FormsInputAction::DiscardMain, &identity, &before).unwrap();
        assert!(!format!("{target:?}").contains("mesh-guid"));
        assert_eq!(rig.editor.input_snapshot(&before), observed);
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn forms_discard_captured_scope_rejects_reuse_and_preserves_settings_without_draw() {
        let mut rig = Rig::new("forms-discard-captured-scope");
        rig.harness.screen = egui::vec2(1300.0, 2600.0);
        rig.draw(); rig.number_text("Source X", "pending-main"); rig.number_text("Draw order", "pending-form");
        let before = rig.controller.snapshot().clone();
        let identity = rig.editor.input_identity(FormsInputAction::DiscardMain).unwrap();
        let target = rig.editor.capture_discard_target(FormsInputAction::DiscardMain, &identity, &before).unwrap();
        assert_eq!(rig.editor.capture_discard_target(FormsInputAction::ReloadForm, &identity, &before), Err(InputRefusal::StaleInput));
        rig.number_text("Draw order", "newer-settings-input");
        assert_eq!(rig.editor.check_discard_target(&target, &before), Ok(()));
        assert_eq!(rig.editor.discard_if_current(&target, &before), Ok(FormsDiscardOutcome::MainDiscarded));
        assert!(!rig.editor.main.is_dirty() && rig.editor.stored.form.values().is_err());
        assert_eq!(rig.editor.check_discard_target(&target, &before), Err(InputRefusal::StaleInput));
        let identity = rig.editor.input_identity(FormsInputAction::ReloadForm).unwrap();
        let target = rig.editor.capture_discard_target(FormsInputAction::ReloadForm, &identity, &before).unwrap();
        let observed = rig.editor.input_snapshot(&before);
        assert_eq!(observed["owners"]["main"]["retained"], false);
        assert_eq!(rig.editor.discard_if_current(&target, &before), Ok(FormsDiscardOutcome::FormReloaded));
        assert!(!rig.editor.has_draft() && rig.editor.stored.loaded);
        assert_eq!(rig.editor.check_discard_target(&target, &before), Err(InputRefusal::StaleInput));
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn forms_discard_availability_preserves_missing_inputs_and_exact_no_form_reset() {
        let mut rig = Rig::new("forms-discard-availability");
        rig.draw(); rig.number_text("Source X", "pending-main");
        let before = rig.controller.snapshot().clone();
        let identity = rig.editor.input_identity(FormsInputAction::DiscardMain).unwrap();
        let target = rig.editor.capture_discard_target(FormsInputAction::DiscardMain, &identity, &before).unwrap();
        let mut missing = before.clone(); missing["model"]["sources"] = json!([]);
        assert_eq!(rig.editor.discard_if_current(&target, &missing), Err(InputRefusal::Unavailable));
        assert!(rig.editor.main.is_dirty());
        assert!(rig.editor.input_snapshot(&missing)["actions"].as_array().unwrap().iter().all(|action| action["identity"].is_null()));
        let mut no_form = before.clone();
        no_form["model"]["sources"].as_array_mut().unwrap().iter_mut()
            .find(|source| source["guid"] == "mesh-guid").unwrap()["forms"] = json!([]);
        let identity = rig.editor.input_identity(FormsInputAction::ReloadForms).unwrap();
        let target = rig.editor.capture_discard_target(FormsInputAction::ReloadForms, &identity, &no_form).unwrap();
        assert_eq!(rig.editor.discard_if_current(&target, &no_form), Ok(FormsDiscardOutcome::FormsReset));
        assert!(rig.editor.source.is_empty() && rig.editor.form.is_empty() && !rig.editor.has_draft());
        assert!(rig.editor.input_context.is_none());
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn forms_discard_actual_widget_epochs_detect_equal_text_aba_and_cancelled_ime() {
        let mut rig = Rig::new("forms-discard-widget-epochs");
        rig.harness.screen = egui::vec2(1300.0, 2600.0);
        assert!(rig.editor.input_identity(FormsInputAction::ReloadForm).is_none());
        rig.draw();
        let before = rig.controller.snapshot().clone();
        let main = rig.editor.input_identity(FormsInputAction::DiscardMain).unwrap();
        let all = rig.editor.input_identity(FormsInputAction::ReloadForm).unwrap();
        rig.number_text("Draw order", "pending-form");
        assert_eq!(rig.editor.input_identity(FormsInputAction::DiscardMain).as_ref(), Some(&main));
        assert_ne!(rig.editor.input_identity(FormsInputAction::ReloadForm).as_ref(), Some(&all));
        let settings = rig.editor.form_epoch;
        let context = rig.editor.input_context;
        rig.number_text("Source X", "1.000000");
        assert!(!rig.editor.main.is_dirty());
        assert_ne!(rig.editor.input_identity(FormsInputAction::DiscardMain).as_ref(), Some(&main));
        assert_eq!(rig.editor.form_epoch, settings);
        let key = |key, modifiers, pressed| egui::Event::Key { key, physical_key:None, pressed, repeat:false, modifiers };
        let select = || vec![key(egui::Key::A,egui::Modifiers::COMMAND,true),key(egui::Key::A,egui::Modifiers::COMMAND,false)];
        for ime in [false, true] {
            let identity = rig.editor.input_identity(FormsInputAction::DiscardMain).unwrap();
            let events = if ime {
                vec![key(egui::Key::End,egui::Modifiers::NONE,true),key(egui::Key::End,egui::Modifiers::NONE,false),
                    egui::Event::Ime(egui::ImeEvent::Enabled),egui::Event::Ime(egui::ImeEvent::Preedit("x".into())),
                    egui::Event::Ime(egui::ImeEvent::Preedit(String::new())),egui::Event::Ime(egui::ImeEvent::Disabled)]
            } else {
                let mut events = select(); events.push(egui::Event::Text("x".into())); events.extend(select());
                events.push(egui::Event::Text("1.000000".into())); events
            };
            rig.frame(events);
            assert!(!rig.editor.main.is_dirty());
            assert_ne!(rig.editor.input_identity(FormsInputAction::DiscardMain).as_ref(), Some(&identity));
            assert_eq!(rig.editor.form_epoch, settings);
            assert_eq!(rig.editor.input_context, context);
        }
        let all = rig.editor.input_identity(FormsInputAction::ReloadForm).unwrap();
        for _ in 0..3 { rig.draw(); }
        assert_eq!(rig.editor.input_identity(FormsInputAction::ReloadForm).as_ref(), Some(&all));
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn forms_discard_artpath_reload_retires_the_actual_text_widget() {
        let mut rig = Rig::artpath("forms-discard-point-view", &crate::editor_test_support::artpath_cmo3_xml());
        rig.harness.screen = egui::vec2(1300.0, 3200.0);
        rig.draw();
        rig.click(Role::RadioButton, "Control point");
        rig.text("Point width", "pending-point");
        let find = |output: &crate::editor_test_support::Out| output.iter().find(|(_, node)| node.role() == Role::TextInput
            && crate::editor_test_support::name_of(output, node).as_deref() == Some("Point width")).unwrap().0;
        let old = find(&rig.draw());
        let before = rig.controller.snapshot().clone();
        rig.click(Role::Button, "Discard main edit");
        let current = find(&rig.draw());
        assert_ne!(old, current);
        let focus = |target| egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action:egui::accesskit::Action::Focus, target, data:None });
        rig.frame(vec![focus(old)]);
        rig.frame(vec![egui::Event::Text("stale".into())]);
        assert!(!rig.editor.main.is_dirty());
        rig.frame(vec![focus(current)]);
        let key = |pressed| egui::Event::Key {key:egui::Key::A,physical_key:None,pressed,repeat:false,modifiers:egui::Modifiers::COMMAND};
        rig.frame(vec![key(true),key(false),egui::Event::Text("2.25".into())]);
        assert!(rig.editor.main.is_dirty());
        let MainDraft::Loaded(MainEdit { values:MainValues::ArtPathPoint { input, .. }, .. }) = &rig.editor.main else { panic!("point") };
        assert_eq!(input.width, "2.25");
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn forms_discard_epoch_failure_keeps_native_reload_and_retained_owner_semantics() {
        for exhausted in [false, true] {
            let mut rig = Rig::new(&format!("forms-discard-epoch-failure-{exhausted}"));
            rig.harness.screen = egui::vec2(1300.0, 2600.0);
            rig.draw();
            rig.number_text("Source X", "pending-main");
            rig.number_text("Draw order", "pending-form");
            let owner = rig.editor.form_epoch;
            rig.editor.stored.loaded = false;
            assert_eq!(rig.editor.form_epoch, owner);
            assert!(owner.is_some() && rig.editor.has_draft());
            if exhausted { rig.editor.epochs.exhaust_for_test(); }
            else { rig.editor.epochs.fail_instance_for_test(); }
            assert!(rig.editor.input_identity(FormsInputAction::ReloadForm).is_none());
            let before = rig.controller.snapshot().clone();
            rig.click(Role::Button, "Reload form");
            assert!(!rig.editor.has_draft());
            assert!(rig.editor.input_identity(FormsInputAction::ReloadForm).is_none());
            assert_eq!(rig.controller.snapshot(), &before);
        }
    }

    #[test]
    fn forms_discard_native_unload_and_nonvisual_reconstruction_preserve_scopes() {
        let mut rig = Rig::new("forms-discard-nonvisual");
        rig.harness.screen = egui::vec2(1300.0, 2600.0);
        rig.draw();
        rig.number_text("Source X", "pending-main");
        rig.number_text("Draw order", "pending-form");
        rig.click(Role::CheckBox, "Invert clipping mask");
        let before = rig.controller.snapshot().clone();
        let source_path = rig.controller.project_path().unwrap().to_owned();
        let bytes = std::fs::read(&source_path).unwrap();
        let key = rig.editor.form_key();
        let revision = rig.editor.stored.revision;
        rig.editor.perform_native_input_action(FormsInputAction::DiscardMain, &before);
        assert!(matches!(rig.editor.main, MainDraft::Unloaded(_)));
        assert!(rig.editor.stored.form.values().is_err() && rig.editor.stored.source.invert_clipping_mask);
        assert_eq!(rig.editor.stored.revision, revision);
        rig.draw();
        assert!(!rig.editor.main.is_dirty() && rig.editor.stored.is_dirty());
        rig.editor.perform_native_input_action(FormsInputAction::ReloadForm, &before);
        assert!(!rig.editor.stored.loaded && rig.editor.stored.is_dirty());
        assert!(matches!(rig.editor.main, MainDraft::Unloaded(_)));
        assert_eq!(rig.editor.settle_form_reload(&before), Ok(StoredSections { form:true, source:true }));
        assert!(rig.editor.stored.loaded && !rig.editor.has_draft());
        assert!(matches!(rig.editor.main, MainDraft::Loaded(_)));
        assert!(rig.editor.form_key() == key);
        assert_eq!(rig.controller.snapshot(), &before);
        assert_eq!(std::fs::read(source_path).unwrap(), bytes);
    }

    #[test]
    fn forms_discard_native_click_keeps_the_original_unloaded_frame() {
        let mut rig = Rig::new("forms-discard-native-frame");
        rig.harness.screen = egui::vec2(1300.0, 2600.0);
        rig.draw();
        rig.number_text("Source X", "pending-main");
        rig.number_text("Draw order", "pending-form");
        rig.click(Role::CheckBox, "Invert clipping mask");
        let before = rig.controller.snapshot().clone();
        let mut states = Vec::new();
        let (editor, controller) = (&mut rig.editor, &mut rig.controller);
        rig.harness.click(Role::Button, "Reload form", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, controller); });
            states.push((matches!(editor.main, MainDraft::Loaded(_)), editor.stored.loaded, editor.stored.is_dirty()));
        });
        assert_eq!(states.len(), 4);
        assert_eq!(states[2], (false, false, true));
        assert_eq!(states[3], (true, true, false));
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn forms_discard_guarded_reconstruction_retains_invalid_stored_inputs() {
        let mut rig = Rig::artpath("forms-discard-invalid-settings", &crate::editor_test_support::artpath_cmo3_xml());
        rig.harness.screen = egui::vec2(1300.0, 2600.0);
        rig.draw();
        rig.number_text("Opacity", "pending-main");
        rig.number_text("Draw order", "pending-form");
        rig.number_text("Division count", "pending-source");
        let before = rig.controller.snapshot().clone();
        let mut malformed = before.clone();
        let source = malformed["model"]["sources"].as_array_mut().unwrap().iter_mut()
            .find(|source| source["guid"] == "path-guid").unwrap();
        source["data"]["divisionCount"] = json!(4294967296_u64);
        let form_original = rig.editor.stored.form_original.clone();
        let source_original = rig.editor.stored.source_original.clone();
        let identity = rig.editor.input_identity(FormsInputAction::ReloadForm).unwrap();
        let target = rig.editor.capture_discard_target(FormsInputAction::ReloadForm, &identity, &malformed).unwrap();
        let outcome = rig.editor.discard_if_current(&target, &malformed).unwrap();
        assert_eq!(outcome.value(), json!({"state":"native_incomplete", "reason":"invalid_stored_metadata",
            "retained":{"main":false, "formSettings":true, "sourceSettings":true}}));
        assert!(matches!(rig.editor.main, MainDraft::Loaded(_)) && !rig.editor.main.is_dirty());
        assert!(!rig.editor.stored.loaded && rig.editor.stored.is_dirty() && rig.editor.has_draft());
        assert!(rig.editor.stored.form.values().is_err() && rig.editor.stored.source.values().is_err());
        assert!(rig.editor.stored.form_original == form_original);
        assert!(rig.editor.stored.source_original == source_original);
        assert_eq!(rig.editor.error, "ArtPath stored metadata is invalid");
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn forms_discard_reconstruction_never_selects_a_missing_target() {
        let mut rig = Rig::new("forms-discard-missing-target");
        rig.draw();
        rig.number_text("Source X", "pending-main");
        rig.number_text("Draw order", "pending-form");
        let before = rig.controller.snapshot().clone();
        let key = rig.editor.form_key();
        for missing_source in [true, false] {
            let mut missing = before.clone();
            let sources = missing["model"]["sources"].as_array_mut().unwrap();
            if missing_source { sources.retain(|source| source["guid"] != key.source); }
            else { sources.iter_mut().find(|source| source["guid"] == key.source).unwrap()["forms"] = json!([]); }
            assert_eq!(rig.editor.settle_form_reload(&missing), Err(if missing_source {
                FormReloadFailure::MissingSource
            } else { FormReloadFailure::MissingForm }));
            assert!(rig.editor.form_key() == key);
            assert!(rig.editor.main.is_dirty() && rig.editor.stored.form.values().is_err());
            assert_eq!(rig.controller.snapshot(), &before);
        }
    }

    #[test]
    fn forms_raw_stale_inputs_and_discard_reload_reset_keep_their_scopes() {
        let mut rig = Rig::new("forms-raw-stale-discard");
        rig.draw();
        rig.number_text("Source X", "pending-main");
        rig.number_text("Draw order", "pending-form");
        rig.click(Role::CheckBox, "Invert clipping mask");
        let loaded = rig.revision();
        assert_eq!(rig.controller.core_request(&json!({"op":"live2d.form.set_vertex", "sourceGuid":"mesh-guid",
            "formGuid":"form-guid", "coordinateType":"Canvas", "vertexIndex":0, "position":[7.0,8.0],
            "expectedRevision":loaded}))["succeeded"], true);
        let before = rig.controller.snapshot().clone();
        let stale = rig.draw();
        assert!(rig.editor.conflict && rig.editor.has_draft());
        assert_eq!(rig.editor.main.revision(), Some(loaded));
        assert_eq!(rig.editor.stored.revision, loaded);
        assert!(texts(&stale).iter().any(|text| text == "pending-main"));
        assert!(texts(&stale).iter().any(|text| text == "pending-form"));
        rig.click(Role::Button, "Discard main edit");
        let output = rig.draw();
        assert_eq!(rig.vertex(), [7.0, 8.0]);
        assert!(rig.editor.conflict && rig.editor.stored.form.values().is_err());
        assert!(rig.editor.stored.source.invert_clipping_mask);
        assert!(!texts(&output).iter().any(|text| text == "pending-main"));
        rig.click(Role::Button, "Reload form");
        assert!(!rig.editor.has_draft() && !rig.editor.conflict);
        assert_eq!(rig.controller.snapshot(), &before);
        for _ in 0..2 {
            rig.number_text("Source X", "pending-reset");
            rig.editor.reset();
            let output = rig.draw();
            assert!(!rig.editor.has_draft());
            assert!(!texts(&output).iter().any(|text| text == "pending-reset"));
            assert_eq!(rig.vertex(), [7.0, 8.0]);
            assert_eq!(rig.controller.snapshot(), &before);
        }
    }

    #[test]
    fn forms_raw_unfinished_and_overflow_inputs_refuse_without_using_the_old_number() {
        for raw in ["", "-", "1e", "Infinity", "1e999"] {
            let mut rig = Rig::new(&format!("forms-raw-boundary-{raw}"));
            rig.draw();
            rig.number_text("Source Y", "9.5");
            rig.number_text("Source X", raw);
            let before = rig.controller.snapshot().clone();
            rig.click(Role::Button, "Apply vertex");
            assert!(rig.editor.main.is_dirty() && !rig.editor.error.is_empty());
            assert!(rig.editor.main.request().is_err());
            assert_eq!(rig.controller.snapshot(), &before);
            rig.number_text("Source X", "3");
            assert_eq!(rig.editor.main.request().unwrap().unwrap()["position"], json!([3.0,9.5]));
        }
    }

    #[test]
    fn forms_raw_keyboard_and_accessibility_recover_from_the_last_valid_input() {
        let mut rig = Rig::new("forms-raw-keyboard-accessibility");
        rig.draw();
        let before = rig.controller.snapshot().clone();
        for (action, data, expected) in [
            (egui::accesskit::Action::SetValue, Some(egui::accesskit::ActionData::NumericValue(2.5)), 2.5),
            (egui::accesskit::Action::Increment, None, 2.51),
            (egui::accesskit::Action::Decrement, None, 2.5),
        ] {
            let output = rig.draw();
            let target = output.iter().find(|(_, node)| node.role() == Role::SpinButton &&
                crate::editor_test_support::name_of(&output, node).as_deref() == Some("Source Y")).unwrap().0;
            rig.frame(vec![egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest { action, target, data })]);
            assert_eq!(rig.vertex()[1], expected);
        }
        rig.number_text("Source X", "5.25");
        rig.number_text("Source X", "-");
        let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        rig.frame(vec![key(egui::Key::ArrowUp, true), key(egui::Key::ArrowUp, false)]);
        assert_eq!(rig.vertex()[0], 5.26);
        rig.frame(vec![key(egui::Key::ArrowDown, true), key(egui::Key::ArrowDown, false)]);
        assert_eq!(rig.vertex()[0], 5.25);
        rig.frame(vec![key(egui::Key::Tab, true), key(egui::Key::Tab, false)]);
        let select = |pressed| egui::Event::Key { key:egui::Key::A, physical_key:None, pressed, repeat:false,
            modifiers:egui::Modifiers::COMMAND };
        rig.frame(vec![select(true), select(false), egui::Event::Text("6.5".into())]);
        assert_eq!(rig.vertex()[1], 6.5);
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn forms_raw_lost_focus_during_a_drag_keeps_the_numeric_gesture() {
        let mut rig = Rig::new("forms-raw-blur-drag");
        let output = rig.draw();
        let before = rig.controller.snapshot().clone();
        let from = crate::editor_test_support::center(&output, Role::SpinButton, "Source X");
        let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
            pressed, modifiers: egui::Modifiers::NONE };
        rig.frame(vec![egui::Event::PointerMoved(from), press(from, true)]);
        rig.frame(vec![egui::Event::PointerMoved(from + egui::vec2(20.0, 0.0))]);
        let id = rig.harness.ctx.dragged_id().expect("the numeric widget is being dragged");
        rig.harness.ctx.memory_mut(|memory| memory.request_focus(id));
        rig.frame(Vec::new());
        let select = |pressed| egui::Event::Key { key:egui::Key::A, physical_key:None, pressed, repeat:false,
            modifiers:egui::Modifiers::COMMAND };
        rig.frame(vec![select(true), select(false), egui::Event::Text("1.2500".into())]);
        assert!(texts(&rig.frame(Vec::new())).iter().any(|text| text == "1.2500"));
        let previous = rig.vertex()[0];
        let tab = |pressed| egui::Event::Key { key:egui::Key::Tab, physical_key:None, pressed,
            repeat:false, modifiers:egui::Modifiers::NONE };
        rig.frame(vec![tab(true), tab(false), egui::Event::PointerMoved(from + egui::vec2(30.0, 0.0))]);
        assert_ne!(rig.harness.ctx.memory(|memory| memory.focused()), Some(id));
        rig.frame(vec![egui::Event::PointerMoved(from + egui::vec2(40.0, 0.0))]);
        assert!(rig.vertex()[0] > previous, "a blur parser must not swallow the subsequent drag setter");
        rig.frame(vec![press(from + egui::vec2(40.0, 0.0), false)]);
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn forms_raw_shift_drag_retains_fine_control_without_applying() {
        let mut deltas = Vec::new();
        for shift in [false, true] {
            let mut rig = Rig::new(&format!("forms-raw-fine-drag-{shift}"));
            let output = rig.draw();
            let before = rig.controller.snapshot().clone();
            let from = crate::editor_test_support::center(&output, Role::SpinButton, "Source X");
            let modifiers = if shift { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE };
            let press = |pos, pressed| egui::Event::PointerButton { pos, button:egui::PointerButton::Primary, pressed, modifiers };
            for events in [vec![egui::Event::PointerMoved(from), press(from, true)],
                vec![egui::Event::PointerMoved(from + egui::vec2(10.0,0.0))],
                vec![egui::Event::PointerMoved(from + egui::vec2(20.0,0.0))],
                vec![press(from + egui::vec2(20.0,0.0), false)], Vec::new()] {
                rig.harness.next_input = Some(Box::new(move |input| input.modifiers = modifiers));
                rig.frame(events);
            }
            deltas.push(rig.vertex()[0] - 1.0);
            assert_eq!(rig.controller.snapshot(), &before);
        }
        assert!(deltas[0] > deltas[1] && deltas[1] > 0.0, "Shift retains finer control: {deltas:?}");
    }

    #[test]
    fn forms_raw_partial_apply_refusal_preserves_the_existing_redo_branch() {
        let mut rig = Rig::new("forms-raw-refusal-redo");
        rig.draw();
        rig.edit_vertex([7.0, 8.0]);
        rig.click(Role::Button, "Apply vertex");
        let committed = rig.controller.snapshot()["model"].clone();
        assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"], true);
        rig.draw();
        rig.number_text("Source X", "pending-redo");
        rig.number_text("Source Y", "9.5");
        let before = rig.controller.snapshot().clone();
        rig.click(Role::Button, "Apply vertex");
        assert_eq!(rig.controller.snapshot(), &before);
        assert!(rig.editor.main.is_dirty() && !rig.editor.error.is_empty());
        assert_eq!(rig.controller.core_request(&json!({"op":"redo"}))["succeeded"], true);
        assert_eq!(rig.controller.snapshot()["model"], committed);
    }

    fn form_opacity(editor: &FormEditor) -> f64 {
        match &editor.main {
            MainDraft::Loaded(MainEdit { values: MainValues::FormOpacity { draft, .. }, .. }) => draft.value().unwrap(),
            _ => panic!("expected a loaded opacity draft"),
        }
    }

    struct Rig {
        controller: EditorController,
        editor: FormEditor,
        harness: Harness,
    }

    impl Rig {
        fn vertex(&self) -> [f64; 2] {
            match &self.editor.main {
                MainDraft::Loaded(MainEdit { values: MainValues::Vertex { draft, .. }, .. }) => number_values(draft).unwrap(),
                _ => panic!("expected a loaded vertex draft"),
            }
        }

        fn edit_vertex(&mut self, value: [f64; 2]) {
            self.number_text("Source X", &value[0].to_string());
            self.number_text("Source Y", &value[1].to_string());
        }

        fn opacity(&self) -> f64 { form_opacity(&self.editor) }

        fn text(&mut self, label: &str, value: &str) {
            let (editor, controller) = (&mut self.editor, &mut self.controller);
            self.harness.text(label, value, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, controller); });
            });
        }

        fn number_text(&mut self, label: &str, value: &str) -> crate::editor_test_support::Out {
            self.click(Role::SpinButton,label);
            let key=|pressed|egui::Event::Key {key:egui::Key::A,physical_key:None,pressed,repeat:false,modifiers:egui::Modifiers::COMMAND};
            let mut events = vec![key(true),key(false)];
            if value.is_empty() {
                for pressed in [true, false] {
                    events.push(egui::Event::Key { key:egui::Key::Backspace, physical_key:None, pressed,
                        repeat:false, modifiers:egui::Modifiers::NONE });
                }
            } else { events.push(egui::Event::Text(value.to_owned())); }
            self.frame(events);
            self.frame(Vec::new())
        }

        fn point_input(&self) -> &PointInput {
            match &self.editor.main {
                MainDraft::Loaded(MainEdit { values: MainValues::ArtPathPoint { input, .. }, .. }) => input,
                _ => panic!("expected a loaded point draft"),
            }
        }

        fn edit_opacity(&mut self, value: f64) {
            self.number_text("Opacity", &value.to_string());
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> crate::editor_test_support::Out {
            let (editor, controller) = (&mut self.editor, &mut self.controller);
            self.harness.frame(events, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, controller); });
            })
        }

        fn choose(&mut self, combo: &str, choice: &str) {
            let output = {
                let (editor, controller) = (&mut self.editor, &mut self.controller);
                self.harness.click(Role::ComboBox, combo, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| { editor.show(ui, controller); });
                })
            };
            let role = output.iter().find(|(_, node)| crate::editor_test_support::name_of(&output, node).as_deref() == Some(choice))
                .map(|(_, node)| node.role()).unwrap_or_else(|| panic!("missing choice {choice}"));
            self.click(role, choice);
        }

        fn drag(&mut self, label: &str, dx: f32) {
            let output = self.draw();
            let from = crate::editor_test_support::center(&output, Role::SpinButton, label);
            let to = from + egui::vec2(dx, 0.0);
            let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            self.frame(vec![egui::Event::PointerMoved(from), press(from, true)]);
            self.frame(vec![egui::Event::PointerMoved(from + egui::vec2(dx/2.0, 0.0))]);
            self.frame(vec![egui::Event::PointerMoved(to)]);
            self.frame(vec![press(to, false)]);
            self.frame(Vec::new());
        }

        fn artpath(name: &str, xml: &str) -> Self {
            let mut rig = Self::new(name);
            let path = temp_dir(name).join("path.cmo3");
            std::fs::write(&path, crate::editor_test_support::caff_with_xml(xml)).unwrap();
            let opened = rig.controller.core_request(&json!({"op":"open", "path":path}));
            assert_eq!(opened["succeeded"], true, "{opened}");
            rig.editor.reset();
            rig.editor.select_source("path-guid");
            rig
        }

        fn new(name: &str) -> Self {
            let dir = temp_dir(name);
            std::fs::write(dir.join("fixture.cmo3"), cmo3_bytes()).unwrap();
            let mut controller = EditorController::new();
            let opened = controller.core_request(&json!({"op": "open", "path": dir.join("fixture.cmo3").to_str().unwrap()}));
            assert_eq!(opened["succeeded"], true, "{opened}");
            let mut harness = Harness::new();
            harness.screen = egui::vec2(900.0, 1500.0);
            Self { controller, editor: FormEditor::new(), harness }
        }

        fn draw(&mut self) -> crate::editor_test_support::Out {
            let (editor, controller) = (&mut self.editor, &mut self.controller);
            self.harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    editor.show(ui, controller);
                });
            });
            let (editor, controller) = (&mut self.editor, &mut self.controller);
            self.harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    editor.show(ui, controller);
                });
            })
        }

        fn click(&mut self, role: Role, label: &str) {
            let (editor, controller) = (&mut self.editor, &mut self.controller);
            self.harness.click(role, label, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    editor.show(ui, controller);
                });
            });
        }

        fn click_observing(&mut self, label: &str, mut observe: impl FnMut(&FormEditor, &EditorController)) {
            let (editor, controller) = (&mut self.editor, &mut self.controller);
            self.harness.click(Role::Button, label, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    editor.show(ui, controller);
                    observe(editor, controller);
                });
            });
        }

        fn form(&self) -> Value {
            self.controller.snapshot()["model"]["sources"][0]["forms"][0].clone()
        }

        fn revision(&self) -> u64 {
            self.controller.snapshot()["revision"].as_u64().unwrap()
        }
    }

    #[test]
    fn reflection_pivots_accept_both_root_encodings() {
        let primary = json!({"targetDeformerGuid":null});
        let pivot = json!({"targetDeformerGuid":soul2d_core::ROOT_DEFORMER_GUID});
        assert_eq!(reflection_parent(&primary), reflection_parent(&pivot));
        assert_ne!(reflection_parent(&primary), reflection_parent(&json!({"targetDeformerGuid":"warp"})));
    }

    #[test]
    fn reflect_motion_from_the_other_key_in_the_form_panel() {
        let mut rig = Rig::new("reflect-key");
        let path = temp_dir("reflect-key-pair").join("pair.cmo3");
        std::fs::write(&path, crate::editor_test_support::keyed_cmo3_bytes()).unwrap();
        assert_eq!(rig.controller.core_request(&json!({"op":"open","path":path}))["succeeded"], true);
        rig.editor.reset();
        rig.editor.select_source("mesh-guid");
        let output = rig.draw();
        let role = output.iter().find(|(_, node)| crate::editor_test_support::name_of(&output, node).as_deref()
            == Some("Reflect motion")).unwrap().1.role();
        rig.click(role, "Reflect motion");
        let before = rig.form();
        let revision = rig.revision();
        assert!(has(&rig.draw(), Role::ComboBox, "Copy movement from"));
        rig.click(Role::RadioButton, "Mirror up and down");
        rig.click(Role::Button, "Apply reflection");
        assert_eq!(rig.revision(), revision + 1, "{}", rig.editor.error);
        assert_eq!(rig.form()["data"]["positions"], json!([1.0,98.0,30.0,60.0,5.0,94.0]));
        assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"], true);
        assert_eq!(rig.form(), before);
    }

    #[test]
    fn form_bend_drag_is_preview_only_until_release_and_undoes_in_one_step() {
        let mut rig = Rig::new("forms-bend-drag");
        let output = rig.draw();
        let role = output.iter().find(|(_, node)| crate::editor_test_support::name_of(&output, node).as_deref()
            == Some("Bend along path")).unwrap().1.role();
        rig.click(role, "Bend along path");
        let before = rig.form();
        let rev = rig.revision();
        let from = crate::editor_test_support::center(&rig.draw(), Role::SpinButton, "Bend center");
        let to = from + egui::vec2(10.0, 20.0);
        let press = |pos, pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        };
        rig.frame(vec![egui::Event::PointerMoved(from), press(from, true)]);
        rig.frame(vec![egui::Event::PointerMoved(to)]);
        assert_eq!(rig.revision(), rev);
        rig.frame(vec![press(to, false)]);
        rig.draw();
        assert_eq!(rig.revision(), rev + 1, "{}", rig.editor.error);
        assert_ne!(rig.form()["data"]["positions"], before["data"]["positions"]);
        assert!(!rig.editor.has_draft());
        assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"], true);
        assert_eq!(rig.form(), before);
    }

    #[test]
    fn artpath_point_editor_exposes_named_controls_for_all_existing_point_settings() {
        let mut rig = Rig::artpath("forms-point-controls", &crate::editor_test_support::artpath_cmo3_xml());
        let output = rig.draw();
        assert!(has(&output, Role::RadioButton, "Control point"), "ArtPath control-point mode is not offered");
        rig.click(Role::RadioButton, "Control point");
        let output = rig.draw();
        assert!(has(&output, Role::ComboBox, "Point index"));
        for label in ["Position X", "Position Y", "Start velocity X", "Start velocity Y", "End velocity X",
            "End velocity Y", "Point width", "Point opacity", "Point color R", "Point color G", "Point color B", "Point color A"] {
            assert!(has(&output, Role::TextInput, label), "missing {label}");
        }
        assert!(has(&output, Role::CheckBox, "Corner"));
        assert!(has(&output, Role::Button, "Apply point"));
        assert!(assert_all_named(&output, "ArtPath point editor") >= 18);
        assert!(!rig.editor.has_draft());
        let before = rig.controller.snapshot().clone();
        rig.draw();
        assert_eq!(rig.controller.snapshot(), &before, "drawing controls changes no document state");
    }

    #[test]
    fn artpath_topology_controls_insert_append_delete_all_forms_with_history_and_reopen() {
        let xml = crate::editor_test_support::two_form_artpath_cmo3_xml();
        for coordinate in ["Canvas", "DeformerLocal"] {
            let name = format!("forms-topology-{coordinate}");
            let mut rig = Rig::artpath(&name, &xml);
            let source = rig.controller.project_path().unwrap().to_owned();
            let original = std::fs::read(&source).unwrap();
            rig.draw(); rig.choose("Form", &format!("path-form ({coordinate})"));
            rig.click(Role::RadioButton, "Control point");
            let before = rig.controller.snapshot().clone();
            let mut inserted = String::new();
            let mut appended = String::new();
            for (step, label, origins, selected) in [
                (0, "Insert copy before", vec![0, 0, 1], 0),
                (1, "Append copy", vec![0, 0, 1, 1], 3),
                (2, "Delete point", vec![0, 0, 1], 2),
                (3, "Delete point", vec![0, 1], 0),
            ] {
                if step == 3 { rig.choose("Point index", &format!("0: {inserted}")); }
                let previous = rig.controller.snapshot().clone();
                rig.click(Role::Button, label);
                assert!(rig.editor.error.is_empty(), "{coordinate}: {}", rig.editor.error);
                let model = &rig.controller.snapshot()["model"];
                let path = model["sources"].as_array().unwrap().iter().find(|s| s["guid"] == "path-guid").unwrap();
                let points = path["forms"][0]["data"]["points"].as_array().unwrap();
                if step == 0 { inserted = points[0]["guid"].as_str().unwrap().to_owned(); }
                if step == 1 { appended = points[3]["guid"].as_str().unwrap().to_owned(); }
                assert!(!inserted.is_empty() && inserted != "point-a" && inserted != "point-b");
                if step >= 1 { assert!(!appended.is_empty() && appended != inserted && appended != "point-a" && appended != "point-b"); }
                let guids: Vec<&str> = match step {
                    0 | 2 => vec![&inserted, "point-a", "point-b"],
                    1 => vec![&inserted, "point-a", "point-b", &appended],
                    _ => vec!["point-a", "point-b"],
                };
                let mut expected = before["model"].clone();
                let path = expected["sources"].as_array_mut().unwrap().iter_mut().find(|s| s["guid"] == "path-guid").unwrap();
                for form in path["forms"].as_array_mut().unwrap() {
                    let original_points = form["data"]["points"].as_array().unwrap().clone();
                    form["data"]["points"] = json!(origins.iter().zip(&guids).map(|(at, guid)| {
                        let mut point = original_points[*at].clone(); point["guid"] = json!(guid); point
                    }).collect::<Vec<_>>());
                }
                assert_eq!(model, &expected, "each form copies its own values at step {step}");
                assert_eq!(rig.editor.main.choice(), MainChoice::ArtPathPoint(selected));
                assert_eq!(rig.editor.last_point, selected);
                assert_eq!(rig.revision(), previous["revision"].as_u64().unwrap() + 1);
                assert_eq!(rig.controller.snapshot()["history"]["count"].as_u64().unwrap(),
                    previous["history"]["count"].as_u64().unwrap() + 1);
                assert!(!rig.editor.has_draft() && !rig.editor.conflict);
                rig.controller.core_request(&json!({"op":"undo"}));
                assert_eq!(rig.controller.snapshot()["model"], previous["model"]);
                rig.controller.core_request(&json!({"op":"redo"}));
                assert_eq!(rig.controller.snapshot()["model"], expected);
                rig.draw();
                let saved = temp_dir(&format!("{name}-step-{step}")).join("saved.cmo3");
                let response = rig.controller.core_request(&json!({"op":"save","path":saved,"mark_saved":false}));
                assert_eq!(response["succeeded"], true, "{response}");
                let mut reopened = EditorController::new();
                assert_eq!(reopened.core_request(&json!({"op":"open","path":saved}))["succeeded"], true);
                assert_eq!(reopened.snapshot()["model"], expected, "retained topology at step {step}");
                let original_caff = soul2d_core::caff::CaffDocument::parse(&original).unwrap();
                let saved_caff = soul2d_core::caff::CaffDocument::parse(&std::fs::read(saved).unwrap()).unwrap();
                for entry in original_caff.entries().iter().filter(|entry| entry.alias != "main_xml") {
                    assert_eq!(saved_caff.entry_data(&entry.name), original_caff.entry_data(&entry.name));
                }
            }
            assert_eq!(rig.controller.snapshot()["model"], before["model"]);
            let saved = temp_dir(&format!("{name}-saved")).join("saved.cmo3");
            assert_eq!(rig.controller.core_request(&json!({"op":"save","path":saved}))["succeeded"], true);
            let mut reopened = EditorController::new();
            assert_eq!(reopened.core_request(&json!({"op":"open","path":saved}))["succeeded"], true);
            assert_eq!(reopened.snapshot()["model"], before["model"]);
            assert_eq!(std::fs::read(&source).unwrap(), original);
            let written = soul2d_core::caff::CaffDocument::parse(&std::fs::read(saved).unwrap()).unwrap();
            assert_eq!(String::from_utf8(written.main_xml()).unwrap(), xml);
        }
    }

    #[test]
    fn artpath_topology_preserves_raw_sibling_drafts_and_epochs_in_the_click_and_next_frame() {
        for label in ["Insert copy before", "Append copy", "Delete point"] {
            let mut rig = Rig::artpath(&format!("forms-topology-siblings-{label}"),
                &crate::editor_test_support::two_form_artpath_cmo3_xml());
            rig.draw(); rig.click(Role::RadioButton, "Control point");
            rig.number_text("Draw order", "pending-form");
            rig.number_text("Division count", "pending-source");
            let originals = (rig.editor.stored.form_original.clone(), rig.editor.stored.source_original.clone());
            let epochs = (rig.editor.form_epoch, rig.editor.source_epoch);
            let revision = rig.revision();
            let mut observed = false;
            rig.click_observing(label, |editor, controller| {
                if controller.snapshot()["revision"].as_u64().unwrap() == revision + 1 {
                    observed = true;
                    assert!(!editor.conflict && !editor.main.is_dirty());
                    assert_eq!(editor.main.revision(), Some(revision + 1));
                    assert_eq!(editor.stored.revision, revision + 1);
                    assert_eq!((editor.form_epoch, editor.source_epoch), epochs);
                    assert!(editor.stored.form_original == originals.0 && editor.stored.source_original == originals.1);
                    assert!(editor.stored.form.values().is_err() && editor.stored.source.values().is_err());
                }
            });
            assert!(observed);
            let output = rig.draw();
            assert!(texts(&output).iter().any(|text| text == "pending-form"));
            assert!(texts(&output).iter().any(|text| text == "pending-source"));
            assert_eq!((rig.editor.form_epoch, rig.editor.source_epoch), epochs);
            assert!(rig.editor.stored.form_original == originals.0 && rig.editor.stored.source_original == originals.1);
            assert!(!rig.editor.conflict);
        }
    }

    #[test]
    fn artpath_topology_disables_dirty_unavailable_and_stale_sibling_inputs() {
        for raw in ["4.25", "-"] {
            let mut rig = Rig::artpath(&format!("forms-topology-dirty-{raw}"), &crate::editor_test_support::artpath_cmo3_xml());
            rig.draw(); rig.click(Role::RadioButton, "Control point"); rig.text("Point width", raw);
            let before = rig.controller.snapshot().clone();
            let output = rig.draw();
            for label in ["Insert copy before", "Append copy", "Delete point"] {
                assert!(crate::editor_test_support::find(&output, Role::Button, label).unwrap().is_disabled());
                rig.click(Role::Button, label);
                assert_eq!(rig.controller.snapshot(), &before);
                assert_eq!(rig.point_input().width, raw);
            }
            assert!(rig.editor.capture_topology(PointTopology::Add(0), rig.revision()).is_none());
        }
        let mut rig = Rig::artpath("forms-topology-stale-sibling", &crate::editor_test_support::artpath_cmo3_xml());
        rig.draw(); rig.click(Role::RadioButton, "Control point"); rig.number_text("Draw order", "pending-form");
        let response = rig.controller.core_request(&json!({"op":"live2d.source.set","guid":"path-guid",
            "closed":true,"expectedRevision":rig.revision()}));
        assert_eq!(response["succeeded"], true);
        let before = rig.controller.snapshot().clone();
        let output = rig.frame(Vec::new());
        for label in ["Insert copy before", "Append copy", "Delete point"] {
            assert!(crate::editor_test_support::find(&output, Role::Button, label).unwrap().is_disabled(),
                "stale sibling admission must be disabled in the first frame: {label}");
            rig.click(Role::Button, label);
        }
        assert!(rig.editor.conflict && rig.editor.stored.form.values().is_err());
        assert_eq!(rig.controller.snapshot(), &before);
        let mut malformed = before["model"]["sources"].as_array().unwrap().iter()
            .find(|source| source["guid"] == "path-guid").unwrap()["forms"][0].clone();
        malformed["data"]["points"][0]["width"] = Value::Null;
        rig.editor.conflict = false;
        rig.editor.replace_main(MainDraft::Unloaded(MainChoice::ArtPathPoint(0)));
        rig.editor.load_draft(&malformed, rig.revision());
        assert!(matches!(rig.editor.main, MainDraft::Unavailable { .. }));
        assert!(rig.editor.capture_topology(PointTopology::Add(0), rig.revision()).is_none());
    }

    #[test]
    fn artpath_topology_frozen_click_refuses_rebased_revision_and_replaced_epoch() {
        let mut rig = Rig::artpath("forms-topology-frozen", &crate::editor_test_support::artpath_cmo3_xml());
        rig.draw(); rig.click(Role::RadioButton, "Control point");
        rig.number_text("Draw order", "pending-form"); rig.click(Role::CheckBox, "Closed");
        let action = rig.editor.capture_topology(PointTopology::Add(0), rig.revision()).unwrap();
        let epoch = rig.editor.main_epoch;
        assert!(rig.editor.apply_stored(&mut rig.controller, Half::Source, "ArtPath"));
        assert_eq!(rig.editor.main_epoch, epoch);
        let before = rig.controller.snapshot().clone();
        assert!(!rig.editor.commit_main(&mut rig.controller, action));
        assert!(rig.editor.error.contains("revision conflict"), "{}", rig.editor.error);
        assert_eq!(rig.controller.snapshot(), &before);
        assert!(rig.editor.stored.form.values().is_err());
        assert_eq!(rig.editor.main.choice(), MainChoice::ArtPathPoint(0));

        let mut rig = Rig::artpath("forms-topology-epoch", &crate::editor_test_support::artpath_cmo3_xml());
        rig.draw(); rig.click(Role::RadioButton, "Control point");
        let action = rig.editor.capture_topology(PointTopology::Add(0), rig.revision()).unwrap();
        let epoch = rig.editor.main_epoch;
        rig.editor.choose_main(MainChoice::ArtPathPoint(1)).unwrap(); rig.draw();
        rig.editor.choose_main(MainChoice::ArtPathPoint(0)).unwrap(); rig.draw();
        assert_ne!(rig.editor.main_epoch, epoch);
        let before = rig.controller.snapshot().clone();
        assert!(!rig.editor.commit_main(&mut rig.controller, action));
        assert_eq!(rig.controller.snapshot(), &before);
        assert_eq!(rig.editor.main.choice(), MainChoice::ArtPathPoint(0));
    }

    #[test]
    fn artpath_topology_backend_refusals_keep_redo_selection_and_sibling_inputs() {
        for case in ["last", "reference", "uneven"] {
            let mut xml = crate::editor_test_support::artpath_cmo3_xml();
            let (label, message) = match case {
                "reference" => {
                    assert!(xml.contains("</root>"));
                    xml = xml.replace("</root>", "<Opaque xs.id='point-user' uuid='point-a'>keep</Opaque></root>");
                    ("Delete point", "named from elsewhere")
                }
                "uneven" => {
                    xml = crate::editor_test_support::two_form_artpath_cmo3_xml();
                    let second = xml.find("</CArtPathForm>").unwrap() + "</CArtPathForm>".len();
                    let start = second + xml[second..].find("<CArtPathPoint>").unwrap();
                    let end = start + xml[start..].find("</CArtPathPoint>").unwrap() + "</CArtPathPoint>".len();
                    xml.replace_range(start..end, "");
                    let tail = xml[second..].replacen("<carray_list xs.n='positions' count='2'>",
                        "<carray_list xs.n='positions' count='1'>", 1);
                    xml.replace_range(second.., &tail);
                    ("Insert copy before", "different numbers of points")
                }
                _ => ("Delete point", "last control point"),
            };
            let mut rig = Rig::artpath(&format!("forms-topology-refusal-{case}"), &xml);
            let source = rig.controller.project_path().unwrap().to_owned();
            let original = std::fs::read(&source).unwrap();
            rig.draw(); rig.click(Role::RadioButton, "Control point");
            if case == "last" { rig.click(Role::Button, "Delete point"); }
            rig.text("Point width", "4.25"); rig.click(Role::Button, "Apply point");
            assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"], true);
            rig.draw(); rig.number_text("Draw order", "pending-form"); rig.number_text("Division count", "pending-source");
            let before = rig.controller.snapshot().clone();
            assert_eq!(before["canRedo"], true);
            let selection = rig.editor.main.choice();
            let epochs = (rig.editor.main_epoch, rig.editor.form_epoch, rig.editor.source_epoch);
            rig.click(Role::Button, label);
            assert!(rig.editor.error.contains(message), "{case}: {}", rig.editor.error);
            assert_eq!(rig.controller.snapshot(), &before);
            assert_eq!(rig.editor.main.choice(), selection);
            assert_eq!((rig.editor.main_epoch, rig.editor.form_epoch, rig.editor.source_epoch), epochs);
            assert!(rig.editor.stored.form.values().is_err() && rig.editor.stored.source.values().is_err());
            assert_eq!(std::fs::read(&source).unwrap(), original);
            assert_eq!(rig.controller.core_request(&json!({"op":"redo"}))["succeeded"], true);
        }
    }

    #[test]
    fn artpath_point_editor_all_settings_target_only_the_selected_point_and_coordinate_with_history_and_reopen() {
        let mut xml = crate::editor_test_support::artpath_cmo3_xml();
        let start = xml.find("<CArtPathForm>").unwrap();
        let end = start + xml[start..].find("</CArtPathForm>").unwrap() + "</CArtPathForm>".len();
        let other = xml[start..end].replace("<s xs.n='coordName'>Canvas</s>", "<s xs.n='coordName'>DeformerLocal</s>");
        xml.insert_str(end, &other);
        xml = xml.replace("<carray_list xs.n='keyforms' count='1'><CArtPathForm>",
            "<carray_list xs.n='keyforms' count='2'><CArtPathForm>");
        for coordinate in ["Canvas", "DeformerLocal"] {
            for index in 0..2 {
                let name = format!("forms-point-all-{coordinate}-{index}");
                let mut rig = Rig::artpath(&name, &xml);
                rig.draw();
                rig.choose("Form", &format!("path-form ({coordinate})"));
                rig.click(Role::RadioButton, "Control point");
                rig.choose("Point index", if index == 0 { "0: point-a" } else { "1: point-b" });
                let before = rig.controller.snapshot().clone();
                for (label, value) in [("Position X", "-8.25"), ("Position Y", "7.5"),
                    ("Start velocity X", "1.25"), ("Start velocity Y", "-2.5"),
                    ("End velocity X", "3.5"), ("End velocity Y", "-4.25"), ("Point width", "6.5"),
                    ("Point opacity", "0.375"), ("Point color R", "0.125"), ("Point color G", "0.25"),
                    ("Point color B", "0.5"), ("Point color A", "0.75")] {
                    rig.text(label, value);
                }
                rig.click(Role::CheckBox, "Corner");
                assert_eq!(rig.controller.snapshot(), &before, "typing does not apply");
                let mut expected = before["model"].clone();
                let path = expected["sources"].as_array_mut().unwrap().iter_mut().find(|s| s["guid"] == "path-guid").unwrap();
                let form = path["forms"].as_array_mut().unwrap().iter_mut().find(|f| f["coordinateType"] == coordinate).unwrap();
                let point = &mut form["data"]["points"][index];
                for (key, value) in [("position", json!([-8.25,7.5])), ("startVelocity", json!([1.25,-2.5])),
                    ("endVelocity", json!([3.5,-4.25])), ("width", json!(6.5)), ("opacity", json!(0.375)),
                    ("color", json!([0.125,0.25,0.5,0.75])), ("corner", json!(true))] { point[key] = value; }
                rig.click(Role::Button, "Apply point");
                assert!(rig.editor.error.is_empty(), "{}", rig.editor.error);
                assert!(!rig.editor.has_draft());
                assert_eq!(rig.controller.snapshot()["model"], expected);
                assert_eq!(rig.revision(), before["revision"].as_u64().unwrap() + 1);
                assert_eq!(rig.controller.snapshot()["history"]["count"].as_u64().unwrap(), before["history"]["count"].as_u64().unwrap() + 1);
                rig.controller.core_request(&json!({"op":"undo"}));
                assert_eq!(rig.controller.snapshot()["model"], before["model"]);
                rig.controller.core_request(&json!({"op":"redo"}));
                assert_eq!(rig.controller.snapshot()["model"], expected);
                let saved = temp_dir(&format!("{name}-saved")).join("saved.cmo3");
                assert_eq!(rig.controller.core_request(&json!({"op":"save","path":saved}))["succeeded"], true);
                let mut reopened = EditorController::new();
                assert_eq!(reopened.core_request(&json!({"op":"open","path":saved}))["succeeded"], true);
                assert_eq!(reopened.snapshot()["model"], expected);
            }
        }
    }

    #[test]
    fn artpath_point_editor_requests_preserve_untouched_precision_and_validate_only_changed_settings() {
        let mut rig = Rig::artpath("forms-point-requests", &crate::editor_test_support::artpath_cmo3_xml());
        rig.draw(); rig.click(Role::RadioButton, "Control point");
        let mut form = rig.controller.snapshot()["model"]["sources"].as_array().unwrap().iter()
            .find(|s| s["guid"] == "path-guid").unwrap()["forms"][0].clone();
        let original = &mut form["data"]["points"][0];
        original["position"][1] = json!(0.1234567890123456);
        original["width"] = json!(-3.0);
        original["color"][3] = json!(1.125);
        rig.editor.main = MainDraft::Unloaded(MainChoice::ArtPathPoint(0));
        rig.editor.load_draft(&form, rig.revision());
        rig.draw();
        assert!(!rig.editor.has_draft(), "readable legacy values outside setter ranges are not edits");
        assert_eq!(rig.editor.main.request().unwrap(), None);
        rig.text("Position X", "3.125");
        let request = rig.editor.main.request().unwrap().unwrap();
        assert_eq!(request, json!({"op":"live2d.artpath.point.set", "sourceGuid":"path-guid", "formGuid":"path-form",
            "coordinateType":"Canvas", "index":0,"expectedRevision":rig.revision(), "position":[3.125,0.1234567890123456]}));
        rig.text("Position X", "1.000");
        assert!(!rig.editor.has_draft());
        rig.text("Point color R", "0.1234567890123456");
        let request = rig.editor.main.request().unwrap().unwrap();
        assert_eq!(request["color"], json!([0.1234567890123456,1.0,1.0]));
        assert!(request.get("width").is_none());
        rig.text("Point color A", "0.25");
        assert_eq!(rig.editor.main.request().unwrap().unwrap()["color"], json!([0.1234567890123456,1.0,1.0,0.25]));
    }

    #[test]
    fn artpath_point_editor_invalid_input_retains_raw_text_history_and_selection_until_discarded() {
        let mut rig = Rig::artpath("forms-point-invalid", &crate::editor_test_support::artpath_cmo3_xml());
        rig.draw(); rig.click(Role::CheckBox,"Closed"); rig.click(Role::Button,"Apply source settings");
        assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"],true);
        rig.draw(); rig.click(Role::RadioButton, "Control point");
        let before = rig.controller.snapshot().clone();
        for (label, bad) in [("Position X","-"), ("Position X","NaN"), ("Position X","inf"),
            ("Position X","1e40"), ("Point width","-1"), ("Point width","1000001"),
            ("Point opacity","1.01"), ("Point color R","-0.01")] {
            rig.text(label, bad);
            let output = rig.draw();
            assert!(rig.editor.has_draft());
            assert!(crate::editor_test_support::find(&output, Role::TextInput, label).unwrap().value().unwrap().contains(bad));
            for (role, label) in [(Role::ComboBox,"Source"), (Role::ComboBox,"Form"),
                (Role::ComboBox,"Point index"), (Role::RadioButton,"Form opacity")] {
                assert!(crate::editor_test_support::find(&output,role,label).unwrap().is_disabled(), "{label}");
            }
            rig.click(Role::Button,"Apply point");
            assert!(!rig.editor.error.is_empty() && !rig.editor.conflict);
            assert_eq!(rig.controller.snapshot(), &before);
            assert!(rig.editor.choose_main(MainChoice::ArtPathPoint(1)).is_err());
            rig.editor.select_source("mesh-guid");
            assert_eq!(rig.editor.source,"path-guid");
            rig.click(Role::Button,"Discard main edit"); rig.draw();
            assert!(!rig.editor.has_draft());
        }
        rig.text("Point width","4.5"); rig.text("Point width","3.000");
        assert!(!rig.editor.has_draft());
        rig.click(Role::Button,"Apply point");
        assert_eq!(rig.controller.snapshot(), &before);
    }

    #[test]
    fn artpath_point_editor_three_apply_owners_preserve_originals_and_raw_inputs_in_the_event_and_next_frame() {
        for first in ["Apply point","Apply form settings","Apply source settings"] {
            let mut rig = Rig::artpath(&format!("forms-point-three-{first}"), &crate::editor_test_support::artpath_cmo3_xml());
            rig.draw(); rig.click(Role::RadioButton,"Control point");
            rig.text("Point width","4.25"); rig.drag("Draw order",-10.0); rig.click(Role::CheckBox,"Closed");
            let before = rig.revision();
            let form_original = rig.editor.stored.form_original.clone();
            let source_original = rig.editor.stored.source_original.clone();
            let mut observed = false;
            rig.click_observing(first, |editor,controller| {
                if controller.snapshot()["revision"].as_u64().unwrap() == before + 1 {
                    observed = true;
                    assert!(!editor.conflict);
                    assert_eq!(editor.main.revision(), Some(before + 1));
                    assert_eq!(editor.stored.revision, before + 1);
                    assert_eq!(editor.main.is_dirty(), first != "Apply point");
                    if first != "Apply form settings" { assert!(editor.stored.form_original == form_original); }
                    if first != "Apply source settings" { assert!(editor.stored.source_original == source_original); }
                    if let MainDraft::Loaded(MainEdit { values: MainValues::ArtPathPoint { original,input,.. },.. }) = &editor.main {
                        assert_eq!(input.width,"4.25");
                        assert_eq!(original.width,if first == "Apply point" {4.25} else {3.0});
                    } else { panic!("point draft lost"); }
                }
            });
            assert!(observed);
            rig.draw();
            assert_eq!(rig.point_input().width,"4.25");
            for next in ["Apply point","Apply form settings","Apply source settings"] {
                if next != first { rig.click(Role::Button,next); }
            }
            assert_eq!(rig.revision(),before+3);
            assert!(!rig.editor.has_draft());
        }
        let mut rig = Rig::artpath("forms-point-raw-rebase", &crate::editor_test_support::artpath_cmo3_xml());
        rig.draw(); rig.click(Role::RadioButton,"Control point");
        rig.text("Point width","-"); rig.click(Role::CheckBox,"Closed");
        rig.click(Role::Button,"Apply source settings"); rig.draw();
        assert_eq!(rig.point_input().width,"-");
        assert!(rig.editor.has_draft() && !rig.editor.conflict);
        rig.controller.core_request(&json!({"op":"undo"})); rig.draw();
        assert!(rig.editor.conflict);
        assert_eq!(rig.point_input().width,"-");
        rig.click(Role::Button,"Apply point");
        assert_eq!(rig.point_input().width,"-");
    }

    #[test]
    fn artpath_point_editor_discard_and_reload_explicitly_preserve_or_drop_the_three_drafts() {
        let mut rig = Rig::artpath("forms-point-discard", &crate::editor_test_support::artpath_cmo3_xml());
        rig.draw(); rig.click(Role::RadioButton,"Control point");
        rig.text("Point width","4.25"); rig.drag("Draw order",-10.0); rig.click(Role::CheckBox,"Closed");
        let before = rig.controller.snapshot().clone();
        let form = rig.editor.stored.form.values().unwrap(); let source = rig.editor.stored.source.values().unwrap();
        assert!(texts(&rig.draw()).contains(&"Reload discards the main edit, form settings and source settings.".into()));
        rig.click(Role::Button,"Discard main edit"); rig.draw();
        assert!(!rig.editor.main.is_dirty() && rig.editor.stored.is_dirty());
        assert!(rig.editor.stored.form.values().unwrap() == form && rig.editor.stored.source.values().unwrap() == source);
        rig.text("Point width","5.25");
        let changed = rig.controller.core_request(&json!({"op":"live2d.source.set","guid":"path-guid",
            "closed":true,"expectedRevision":rig.revision()}));
        assert_eq!(changed["succeeded"],true,"{changed}"); rig.draw();
        assert!(rig.editor.conflict);
        rig.click(Role::Button,"Discard main edit"); rig.draw();
        assert!(rig.editor.conflict && rig.editor.stored.is_dirty(),"main-only discard must not clear a sibling conflict");
        assert!(rig.editor.stored.form.values().unwrap() == form && rig.editor.stored.source.values().unwrap() == source);
        let after_external = rig.controller.snapshot().clone();
        rig.click(Role::Button,"Reload form"); rig.draw();
        assert!(!rig.editor.has_draft() && !rig.editor.conflict);
        assert_eq!(rig.point_input().width,"3");
        assert_eq!(rig.editor.stored.form.draw_order.value().unwrap(),950);
        assert!(rig.editor.stored.source.closed);
        assert_eq!(rig.controller.snapshot(),&after_external);
        assert_ne!(after_external["model"],before["model"]);

        let mut xml = crate::editor_test_support::artpath_cmo3_xml();
        let start = xml.find("<carray_list xs.n='keyforms' count='1'><CArtPathForm>").unwrap();
        let end = start+xml[start..].find("</CArtPathForm></carray_list>").unwrap()+"</CArtPathForm></carray_list>".len();
        xml.replace_range(start..end,"<carray_list xs.n='keyforms' count='0'/>");
        let mut rig = Rig::artpath("forms-point-reload-no-form",&xml);
        rig.draw(); rig.click(Role::CheckBox,"Closed");
        let before = rig.controller.snapshot().clone();
        assert!(texts(&rig.draw()).contains(&"Reload discards the main edit, form settings and source settings.".into()));
        rig.click(Role::Button,"Reload forms"); rig.draw();
        assert!(!rig.editor.has_draft());
        assert_eq!(rig.controller.snapshot(),&before);
    }

    #[test]
    fn artpath_point_editor_missing_ambiguous_and_removed_targets_never_retarget_pending_input() {
        for case in ["source", "index", "ambiguous"] {
            let base = crate::editor_test_support::artpath_cmo3_xml();
            let mut xml = base.clone();
            if case == "ambiguous" {
                let start = xml.find("<CArtPathForm>").unwrap();
                let end = start+xml[start..].find("</CArtPathForm>").unwrap()+"</CArtPathForm>".len();
                let duplicate = xml[start..end].to_owned(); xml.insert_str(end,&duplicate);
                xml = xml.replace("<carray_list xs.n='keyforms' count='1'><CArtPathForm>",
                    "<carray_list xs.n='keyforms' count='2'><CArtPathForm>");
            }
            let mut rig = Rig::artpath(&format!("forms-point-target-{case}"),&base);
            rig.draw(); rig.click(Role::RadioButton,"Control point"); rig.choose("Point index","1: point-b");
            rig.text("Point width","4.25");
            let request = rig.editor.main.request().unwrap().unwrap();
            if case == "ambiguous" {
                let path = temp_dir("forms-point-target-ambiguous").join("ambiguous.cmo3");
                std::fs::write(&path,crate::editor_test_support::caff_with_xml(&xml)).unwrap();
                let before = rig.controller.snapshot().clone();
                let response = rig.controller.core_request(&json!({"op":"open","path":path}));
                assert_eq!(response["succeeded"],false);
                assert!(response["message"].as_str().unwrap().contains("duplicate authoring form GUID and coordinate type"));
                assert_eq!(rig.controller.snapshot(),&before,"an ambiguous source never enters the active Session");
            } else {
                let operation = if case == "source" { json!({"op":"live2d.delete","guid":"path-guid",
                    "expectedRevision":rig.revision()}) } else { json!({"op":"live2d.artpath.point.delete",
                    "sourceGuid":"path-guid","index":1,"expectedRevision":rig.revision()}) };
                let response = rig.controller.core_request(&operation);
                assert_eq!(response["succeeded"],true,"{case}: {response}");
            }
            let before = rig.controller.snapshot().clone();
            rig.draw();
            if case == "ambiguous" {
                assert!(!rig.editor.conflict && rig.editor.error.is_empty());
            } else { assert!(rig.editor.conflict); }
            assert!(rig.editor.has_draft());
            assert_eq!(rig.point_input().width,"4.25");
            assert_eq!(rig.editor.main.request().unwrap().unwrap(),request);
            assert_eq!(rig.controller.snapshot(),&before);
        }
    }

    #[test]
    fn artpath_point_editor_malformed_projection_is_unavailable_and_real_storage_refusal_preserves_redo() {
        let xml = crate::editor_test_support::artpath_cmo3_xml()
            .replace("<f xs.n='width'>3</f>","<f xs.n='width'><![CDATA[3]]></f>");
        let mut rig = Rig::artpath("forms-point-storage-refusal", &xml);
        rig.draw(); rig.click(Role::CheckBox,"Closed"); rig.click(Role::Button,"Apply source settings");
        rig.controller.core_request(&json!({"op":"undo"})); rig.draw();
        rig.click(Role::RadioButton,"Control point"); rig.text("Point width","4.25");
        let before = rig.controller.snapshot().clone();
        rig.click(Role::Button,"Apply point");
        assert!(!rig.editor.error.is_empty() && !rig.editor.conflict);
        assert_eq!(rig.point_input().width,"4.25");
        assert_eq!(rig.controller.snapshot(), &before);
        assert_eq!(rig.controller.core_request(&json!({"op":"redo"}))["succeeded"],true);
        rig.draw(); assert!(rig.editor.conflict);
        rig.click(Role::Button,"Reload form"); rig.draw();
        let source = rig.controller.snapshot()["model"]["sources"].as_array().unwrap().iter()
            .find(|s|s["guid"] == "path-guid").unwrap().clone();
        for (key,value) in [("position",json!([1])),("color",json!([1,1,1])),("corner",Value::Null),
            ("width",json!("bad"))] {
            let mut form = source["forms"][0].clone(); form["data"]["points"][0][key] = value;
            rig.editor.main = MainDraft::Unloaded(MainChoice::ArtPathPoint(0));
            rig.editor.load_draft(&form,rig.revision());
            assert!(matches!(rig.editor.main,MainDraft::Unavailable{..}));
            assert!(!rig.editor.has_draft());
            assert!(rig.editor.main.request().is_err());
        }
    }

    #[test]
    fn the_editor_lists_the_source_and_form_with_named_controls_and_loads_the_first_vertex() {
        let mut rig = Rig::new("forms-names");
        let output = rig.draw();
        assert!(texts(&output).iter().any(|text| text == "mesh [ArtMesh]"), "{:?}", texts(&output));
        for label in ["Source", "Form"] {
            assert!(has(&output, Role::ComboBox, label), "{label}");
        }
        assert!(has(&output, Role::CheckBox, "Edit opacity"));
        for label in ["Apply vertex", "Reload form"] {
            assert!(has(&output, Role::Button, label), "{label}: {:?}", texts(&output));
        }
        for label in ["Vertex index", "Source X", "Source Y"] {
            assert!(texts(&output).iter().any(|t| t == label), "{label}");
        }
        assert!(assert_all_named(&output, "form editor") >= 6);
        assert_eq!(rig.vertex(), [1.0, 2.0]);
        assert_eq!((rig.form()["opacity"].as_f64().unwrap(), rig.editor.coordinate.as_str()), (0.75, "Canvas"));
        assert!(!rig.editor.has_draft());
    }

    #[test]
    fn applying_a_vertex_or_the_opacity_is_one_guarded_undo_step() {
        let mut rig = Rig::new("forms-apply");
        rig.draw();
        let start = rig.revision();
        rig.editor.choose_main(MainChoice::Vertex(1)).unwrap();
        rig.draw();
        assert_eq!(rig.vertex(), [3.0, 4.0], "vertex 1 of the form");
        rig.edit_vertex([30.25, -40.5]);
        rig.click(Role::Button, "Apply vertex");
        assert_eq!(rig.editor.status, "Live2D form updated", "{}", rig.editor.error);
        assert_eq!(rig.revision(), start + 1);
        assert_eq!(rig.form()["data"]["positions"], json!([1.0, 2.0, 30.25, -40.5, 5.0, 6.0]));
        assert!(!rig.editor.has_draft());
        rig.controller.core_request(&json!({"op": "undo"}));
        assert_eq!(rig.form()["data"]["positions"], json!([1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), "one undo restores it");

        rig.draw();
        rig.click(Role::CheckBox, "Edit opacity");
        assert_eq!(rig.editor.main.choice(), MainChoice::FormOpacity);
        rig.edit_opacity(0.5);
        let before = rig.revision();
        rig.click(Role::Button, "Apply opacity");
        assert_eq!(rig.form()["opacity"], 0.5, "{}", rig.editor.error);
        assert_eq!(rig.revision(), before + 1);
    }

    #[test]
    fn a_change_elsewhere_makes_the_draft_a_conflict_and_the_backend_refuses_a_stale_revision() {
        let mut rig = Rig::new("forms-conflict");
        rig.draw();
        rig.edit_vertex([9.0, 9.0]);
        let loaded_at = rig.revision();
        let changed = rig.controller.core_request(&json!({"op": "live2d.form.set_vertex", "sourceGuid": "mesh-guid", "formGuid": "form-guid",
            "coordinateType": "Canvas", "vertexIndex": 2, "position": [7.0, 7.0], "expectedRevision": loaded_at}));
        assert_eq!(changed["succeeded"], true, "{changed}");
        rig.draw();
        let (dirty, conflict, error) = rig.editor.state();
        assert!(dirty && conflict, "dirty {dirty} conflict {conflict} {error}");
        assert_eq!(error, "Document changed elsewhere. Your draft is preserved; reload before applying.");
        let revision = rig.revision();
        // The Apply button is disabled for a conflict, and a request that is sent anyway is refused by the
        // backend's revision check, which marks the conflict again.
        let output = rig.draw();
        let node = crate::editor_test_support::find(&output, Role::Button, "Apply vertex").unwrap();
        assert!(node.is_disabled());
        rig.editor.conflict = false;
        assert!(!rig.editor.apply(&mut rig.controller));
        assert!(rig.editor.error.contains("revision conflict"), "{}", rig.editor.error);
        assert!(rig.editor.state().1, "the refusal marks the conflict");
        assert_eq!(rig.revision(), revision);
        rig.click(Role::Button, "Reload form");
        let (dirty, conflict, error) = rig.editor.state();
        assert!(!dirty && !conflict && error.is_empty());
        assert_eq!(rig.vertex(), [1.0, 2.0]);
    }

    #[test]
    fn stored_settings_apply_as_one_guarded_undo_step_and_a_refusal_is_shown() {
        let mut rig = Rig::new("forms-stored");
        let output = rig.draw();
        for label in ["Color composition", "Alpha composition"] {
            assert!(has(&output, Role::ComboBox, label), "{label}");
        }
        assert!(has(&output, Role::CheckBox, "Invert clipping mask"));
        for label in ["Apply form settings", "Apply source settings"] {
            assert!(has(&output, Role::Button, label), "{label}: {:?}", texts(&output));
        }
        for label in ["Draw order", "Multiply color R", "Screen color A", "Clipping masks"] {
            assert!(texts(&output).iter().any(|t| t == label), "{label}");
        }
        assert_all_named(&output, "stored settings");
        assert!(crate::editor_test_support::find(&output, Role::Button, "Apply form settings").unwrap().is_disabled());
        assert_eq!(number_values(&rig.editor.stored.form.multiply).unwrap(), [1.0, 1.0, 1.0, 1.0]);
        assert!(!rig.editor.has_draft());

        let start = rig.revision();
        rig.number_text("Multiply color R", "0.5");
        rig.number_text("Multiply color G", "0.25");
        rig.number_text("Multiply color B", "0");
        assert!(rig.editor.has_draft());
        rig.click(Role::Button, "Apply form settings");
        assert_eq!(rig.editor.status, "Live2D settings updated", "{}", rig.editor.error);
        assert_eq!(rig.revision(), start + 1);
        assert_eq!(rig.form()["multiplyColor"], json!([0.5, 0.25, 0.0, 1.0]));
        assert!(!rig.editor.has_draft());
        rig.controller.core_request(&json!({"op": "undo"}));
        assert_eq!(rig.form()["multiplyColor"], json!([1.0, 1.0, 1.0, 1.0]), "one undo restores it");

        // The fixture stores no draw order, so the file refuses it; the draft stays and the refusal text is shown.
        rig.draw();
        let revision = rig.revision();
        rig.number_text("Draw order", "640");
        rig.click(Role::Button, "Apply form settings");
        assert!(!rig.editor.error.is_empty());
        assert!(rig.editor.status.is_empty());
        assert_eq!(rig.revision(), revision);
        assert_eq!(rig.editor.stored.form.draw_order.value().unwrap(), 640);
        assert!(!rig.editor.state().1, "a refusal that is not a revision conflict is not a conflict");
        let message = rig.editor.error.clone();
        assert!(texts(&rig.draw()).contains(&message));
    }

    #[test]
    fn a_stale_settings_draft_is_a_conflict_and_the_other_half_keeps_its_draft_after_an_apply() {
        let mut rig = Rig::new("forms-stored-conflict");
        rig.draw();
        rig.number_text("Multiply color R", "0.5");
        let loaded_at = rig.revision();
        let changed = rig.controller.core_request(&json!({"op": "live2d.form.set_vertex", "sourceGuid": "mesh-guid",
            "formGuid": "form-guid", "coordinateType": "Canvas", "vertexIndex": 0, "position": [7.0, 7.0], "expectedRevision": loaded_at}));
        assert_eq!(changed["succeeded"], true, "{changed}");
        rig.draw();
        let (_, conflict, error) = rig.editor.state();
        assert!(conflict, "{error}");
        assert_eq!(rig.editor.stored.form.multiply[0].value().unwrap(), 0.5, "the draft is preserved");
        rig.click(Role::Button, "Reload form");
        assert_eq!(rig.editor.stored.form.multiply[0].value().unwrap(), 1.0);
        assert!(!rig.editor.has_draft() && !rig.editor.state().1);

        // Applying one half rebases the other half's draft on the new revision instead of dropping it.
        rig.number_text("Multiply color R", "0.5");
        rig.editor.stored.source.invert_clipping_mask = true;
        rig.click(Role::Button, "Apply form settings");
        assert_eq!(rig.editor.status, "Live2D settings updated", "{}", rig.editor.error);
        assert!(rig.editor.stored.source.invert_clipping_mask && rig.editor.stored.is_dirty());
        assert_eq!(rig.editor.stored.revision, rig.revision());
        assert!(!rig.editor.state().1);

        // The reverse: a vertex apply must not make a dirty settings draft look stale.
        rig.number_text("Multiply color R", "0.25");
        rig.edit_vertex([9.0, 9.0]);
        rig.click(Role::Button, "Apply vertex");
        assert_eq!(rig.editor.status, "Live2D form updated", "{}", rig.editor.error);
        rig.draw();
        assert!(!rig.editor.state().1, "{}", rig.editor.error);
        assert_eq!(rig.editor.stored.form.multiply[0].value().unwrap(), 0.25);
    }

    #[test]
    fn opacity_gui_main_apply_preserves_both_settings_drafts_in_the_event_invocation() {
        let mut rig = Rig::new("forms-opacity-event-rebase");
        rig.draw();
        rig.number_text("Multiply color R", "0.25");
        rig.editor.stored.source.invert_clipping_mask = true;
        rig.edit_vertex([9.0, 9.0]);
        let form_draft = rig.editor.stored.form.values().unwrap();
        let source_draft = rig.editor.stored.source.values().unwrap();
        let form_original = rig.editor.stored.form_original.clone();
        let source_original = rig.editor.stored.source_original.clone();
        let mut applied_invocations = 0;
        let (editor, controller) = (&mut rig.editor, &mut rig.controller);
        rig.harness.click(Role::Button, "Apply vertex", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let before = controller.snapshot()["revision"].as_u64().unwrap();
                let changed = editor.show(ui, controller);
                let after = controller.snapshot()["revision"].as_u64().unwrap();
                if after > before {
                    applied_invocations += 1;
                    assert!(changed);
                    assert!(!editor.conflict, "event invocation: {}", editor.error);
                    assert_eq!(editor.stored.revision, after);
                }
                assert!(editor.stored.form.values().unwrap() == form_draft && editor.stored.source.values().unwrap() == source_draft);
                assert!(editor.stored.form_original == form_original && editor.stored.source_original == source_original);
            });
        });
        assert_eq!(applied_invocations, 1);
        assert!(!rig.editor.conflict, "{}", rig.editor.error);
    }

    #[test]
    fn opacity_gui_artpath_offers_opacity_without_vertex_controls() {
        let mut rig = Rig::artpath("forms-opacity-artpath-controls", &crate::editor_test_support::artpath_cmo3_xml());
        let output = rig.draw();
        assert!(has(&output, Role::SpinButton, "Opacity"));
        assert!(has(&output, Role::Button, "Apply opacity"));
        assert!(has(&output, Role::CheckBox, "Closed"));
        for label in ["Apply vertex", "Vertex index", "Source X", "Source Y", "Edit opacity"] {
            assert!(!texts(&output).iter().any(|text| text == label), "{label}");
        }
    }

    #[test]
    fn opacity_gui_artpath_numeric_edit_history_noop_and_save_keep_other_fields() {
        for coordinate in ["Canvas", "DeformerLocal"] {
            let xml = crate::editor_test_support::artpath_cmo3_xml()
                .replace("<s xs.n='coordName'>Canvas</s>", &format!("<s xs.n='coordName'>{coordinate}</s>"));
            let mut rig = Rig::artpath(&format!("forms-opacity-history-{coordinate}"), &xml);
            rig.draw();
            let before = rig.controller.snapshot().clone();
            rig.drag("Opacity", -150.0);
            assert!(rig.opacity() < 0.0, "authored opacity is not clamped");
            let opacity = rig.opacity();
            let mut expected = before["model"].clone();
            expected["sources"].as_array_mut().unwrap().iter_mut().find(|s| s["guid"] == "path-guid").unwrap()
                ["forms"][0]["opacity"] = json!(opacity);
            rig.click(Role::Button, "Apply opacity");
            assert!(rig.editor.error.is_empty(), "{}", rig.editor.error);
            assert_eq!(rig.editor.coordinate, coordinate);
            assert_eq!(rig.controller.snapshot()["model"], expected);
            assert_eq!(rig.controller.snapshot()["history"]["count"].as_u64().unwrap(), before["history"]["count"].as_u64().unwrap() + 1);
            rig.controller.core_request(&json!({"op":"undo"}));
            assert_eq!(rig.controller.snapshot()["model"], before["model"]);
            rig.controller.core_request(&json!({"op":"redo"}));
            assert_eq!(rig.controller.snapshot()["model"], expected);
            rig.draw();
            let unchanged = rig.controller.snapshot().clone();
            rig.drag("Opacity", 10.0);
            rig.drag("Opacity", -10.0);
            assert!(!rig.editor.has_draft());
            assert!(crate::editor_test_support::find(&rig.draw(), Role::Button, "Apply opacity").unwrap().is_disabled());
            rig.click(Role::Button, "Apply opacity");
            assert_eq!(rig.controller.snapshot(), &unchanged);
            rig.edit_opacity(1.00005);
            rig.click(Role::Button, "Apply opacity");
            expected["sources"].as_array_mut().unwrap().iter_mut().find(|s| s["guid"] == "path-guid").unwrap()
                ["forms"][0]["opacity"] = json!(1.00005);
            assert_eq!(rig.controller.snapshot()["model"], expected);
            let saved = temp_dir(&format!("forms-opacity-saved-{coordinate}")).join("saved.cmo3");
            assert_eq!(rig.controller.core_request(&json!({"op":"save","path":saved}))["succeeded"], true);
            let mut reopened = EditorController::new();
            assert_eq!(reopened.core_request(&json!({"op":"open","path":saved}))["succeeded"], true);
            assert_eq!(reopened.snapshot()["model"], expected);
        }
    }

    #[test]
    fn opacity_gui_artpath_three_drafts_rebase_in_each_event_and_following_invocation() {
        for first in ["Apply opacity", "Apply form settings", "Apply source settings"] {
            let mut rig = Rig::artpath(&format!("forms-opacity-three-{first}"), &crate::editor_test_support::artpath_cmo3_xml());
            rig.draw();
            rig.drag("Opacity", -25.0);
            let opacity = rig.opacity();
            rig.drag("Draw order", -10.0);
            let order = rig.editor.stored.form.draw_order.value().unwrap();
            rig.click(Role::CheckBox, "Closed");
            let start = rig.revision();
            let mut applied = 0;
            rig.click_observing(first, |editor, controller| {
                let revision = controller.snapshot()["revision"].as_u64().unwrap();
                assert!(!editor.conflict, "{first}: {}", editor.error);
                if revision > start {
                    applied += 1;
                    assert_eq!(editor.main.revision(), Some(revision));
                    assert_eq!(editor.stored.revision, revision);
                    assert_eq!(form_opacity(editor), opacity);
                    assert_eq!(editor.stored.form.draw_order.value().unwrap(), order);
                    assert!(editor.stored.source.closed);
                    assert_eq!(editor.main.is_dirty(), first != "Apply opacity");
                    assert_eq!(editor.stored.form_dirty(), first != "Apply form settings");
                    assert_eq!(editor.stored.source_dirty(), first != "Apply source settings");
                }
            });
            assert!(applied > 0, "the actual button must apply");
            for remaining in ["Apply opacity", "Apply form settings", "Apply source settings"] {
                if remaining != first {
                    rig.click(Role::Button, remaining);
                    assert!(rig.editor.error.is_empty(), "{}", rig.editor.error);
                }
            }
            assert_eq!(rig.revision(), start + 3);
            assert!(!rig.editor.has_draft());
        }
    }

    #[test]
    fn opacity_gui_artpath_storage_refusal_keeps_redo_and_stale_reload_keeps_metadata_available() {
        let xml = crate::editor_test_support::artpath_cmo3_xml()
            .replace("<i xs.n='drawOrder'>950</i><f xs.n='opacity'>1</f>", "<i xs.n='drawOrder'>950</i><f xs.n='opacity'><![CDATA[1]]></f>");
        let mut rig = Rig::artpath("forms-opacity-refusal", &xml);
        rig.draw();
        rig.click(Role::CheckBox, "Closed");
        rig.click(Role::Button, "Apply source settings");
        rig.controller.core_request(&json!({"op":"undo"}));
        rig.draw();
        rig.drag("Opacity", -25.0);
        let opacity = rig.opacity();
        let before = rig.controller.snapshot().clone();
        rig.click(Role::Button, "Apply opacity");
        assert_eq!(rig.controller.snapshot(), &before);
        assert!(rig.editor.main.is_dirty() && !rig.editor.conflict && !rig.editor.error.is_empty());
        assert_eq!(rig.opacity(), opacity);
        let error = rig.editor.error.clone();
        assert!(texts(&rig.draw()).contains(&error));
        rig.controller.core_request(&json!({"op":"redo"}));
        rig.draw();
        assert!(rig.editor.conflict && rig.editor.main.is_dirty());
        assert_eq!(rig.opacity(), opacity);
        rig.click(Role::Button, "Reload form");
        let output = rig.draw();
        assert!(!rig.editor.has_draft() && !rig.editor.conflict);
        assert_eq!(rig.opacity(), 1.0);
        assert!(has(&output, Role::CheckBox, "Closed"));
        rig.choose("Source", "Mesh [ArtMesh]");
        assert!(matches!(rig.editor.main.choice(), MainChoice::Vertex(_)));
        assert!(has(&rig.draw(), Role::Button, "Apply vertex"));
        rig.choose("Source", "Path [ArtPath]");
        assert_eq!(rig.editor.main.choice(), MainChoice::FormOpacity);
        assert!(has(&rig.draw(), Role::Button, "Apply opacity"));
    }

    #[test]
    fn opacity_gui_artpath_same_guid_in_another_coordinate_is_not_edited() {
        let mut xml = crate::editor_test_support::artpath_cmo3_xml();
        let start = xml.find("<CArtPathForm>").unwrap();
        let end = start + xml[start..].find("</CArtPathForm>").unwrap() + "</CArtPathForm>".len();
        let other = xml[start..end].replace("<s xs.n='coordName'>Canvas</s>", "<s xs.n='coordName'>DeformerLocal</s>");
        xml.insert_str(end, &other);
        xml = xml.replace("<carray_list xs.n='keyforms' count='1'><CArtPathForm>", "<carray_list xs.n='keyforms' count='2'><CArtPathForm>");
        let mut rig = Rig::artpath("forms-opacity-coordinate-identity", &xml);
        rig.draw();
        rig.choose("Form", "path-form (DeformerLocal)");
        let before = rig.controller.snapshot().clone();
        rig.drag("Opacity", -25.0);
        let mut expected = before["model"].clone();
        let path = expected["sources"].as_array_mut().unwrap().iter_mut().find(|s| s["guid"] == "path-guid").unwrap();
        assert_eq!(path["forms"].as_array().unwrap().len(), 2);
        path["forms"].as_array_mut().unwrap().iter_mut().find(|f| f["coordinateType"] == "DeformerLocal").unwrap()
            ["opacity"] = json!(rig.opacity());
        rig.click(Role::Button, "Apply opacity");
        assert!(rig.editor.error.is_empty(), "{}", rig.editor.error);
        assert_eq!(rig.controller.snapshot()["model"], expected);
    }

    #[test]
    fn opacity_gui_invalid_opacity_does_not_create_zero_or_disable_stored_settings() {
        let mut rig = Rig::artpath("forms-opacity-invalid-projection", &crate::editor_test_support::artpath_cmo3_xml());
        rig.draw();
        let source = rig.controller.snapshot()["model"]["sources"].as_array().unwrap().iter()
            .find(|s| s["guid"] == "path-guid").unwrap().clone();
        for value in [Value::Null, json!("bad"), json!([])] {
            let mut form = source["forms"][0].clone();
            form["opacity"] = value;
            let before = rig.controller.snapshot().clone();
            rig.editor.main = MainDraft::Unloaded(MainChoice::FormOpacity);
            rig.editor.load_draft(&form, rig.revision());
            assert!(matches!(rig.editor.main, MainDraft::Unavailable { .. }) && !rig.editor.error.is_empty());
            assert_eq!(rig.controller.snapshot(), &before, "invalid projection creates no editable zero or document change");
            let (editor, controller) = (&mut rig.editor, &mut rig.controller);
            let revision = controller.snapshot()["revision"].as_u64().unwrap();
            let output = rig.harness.frame(Vec::new(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    editor.notices(ui);
                    assert!(!editor.stored_ui(ui, controller, &source, Some(&form), revision, &[], &[]));
                });
            });
            assert!(has(&output, Role::Button, "Apply source settings"));
            assert!(has(&output, Role::Button, "Apply form settings"));
            assert!(texts(&output).contains(&"This form has invalid opacity".to_owned()));
        }
    }

    #[test]
    fn artpath_stored_controls_apply_alongside_opacity_without_vertex_controls() {
        let mut rig = Rig::artpath("forms-artpath-controls", &crate::editor_test_support::artpath_cmo3_xml());
        let output = rig.draw();
        assert!(has(&output, Role::CheckBox, "Closed"));
        assert!(has(&output, Role::SpinButton, "Division count"));
        assert!(has(&output, Role::ComboBox, "Brush"));
        assert!(has(&output, Role::SpinButton, "Draw order"));
        for label in ["Apply vertex", "Use offscreen", "Color composition", "Multiply color R"] {
            assert!(!texts(&output).iter().any(|text| text == label), "{label}");
        }
        let before = rig.controller.snapshot().clone();
        rig.choose("Source", "Mesh [ArtMesh]");
        rig.choose("Source", "Path [ArtPath]");
        rig.click(Role::CheckBox, "Closed");
        rig.drag("Division count", 10.0);
        let division = rig.editor.stored.source.division_count.value().unwrap();
        assert_ne!(division, 20);
        rig.choose("Brush", "BrushB [brush-b]");
        rig.click(Role::CheckBox, "Invert clipping mask");
        rig.click(Role::CheckBox, "Mesh");
        rig.drag("Draw order", -10.0);
        let order = rig.editor.stored.form.draw_order.value().unwrap();
        assert_ne!(order, 950);
        rig.click(Role::Button, "Apply source settings");
        let mut expected = before["model"].clone();
        let path = expected["sources"].as_array_mut().unwrap().iter_mut().find(|s| s["guid"] == "path-guid").unwrap();
        path["data"]["closed"] = json!(true);
        path["data"]["divisionCount"] = json!(division);
        path["data"]["brushGuid"] = json!("brush-b");
        path["data"]["invertClippingMask"] = json!(true);
        path["data"]["clipGuids"] = json!(["mesh-guid"]);
        assert_eq!(rig.controller.snapshot()["model"], expected, "{}", rig.editor.error);
        assert_eq!(rig.revision(), before["revision"].as_u64().unwrap()+1);
        assert_eq!(rig.editor.stored.form.draw_order.value().unwrap(), order, "other half draft survives");
        rig.click(Role::Button, "Apply form settings");
        expected["sources"].as_array_mut().unwrap().iter_mut().find(|s| s["guid"] == "path-guid").unwrap()["forms"][0]["drawOrder"] = json!(order);
        assert_eq!(rig.controller.snapshot()["model"], expected, "{}", rig.editor.error);
        assert_eq!(rig.revision(), before["revision"].as_u64().unwrap()+2);
        let changed = rig.controller.snapshot().clone();
        rig.click(Role::CheckBox, "Closed");
        rig.click(Role::CheckBox, "Closed");
        assert!(!rig.editor.has_draft());
        assert_eq!(rig.controller.snapshot(), &changed);
        assert!(crate::editor_test_support::find(&rig.draw(),Role::Button,"Apply source settings").unwrap().is_disabled());
        assert_eq!(rig.controller.core_request(&json!({"op":"undo"}))["succeeded"], true);
        assert_eq!(rig.controller.core_request(&json!({"op":"redo"}))["succeeded"], true);
        assert_eq!(rig.controller.snapshot()["model"], expected);
        rig.draw();
        rig.click(Role::CheckBox,"Closed");
        rig.drag("Draw order",-10.0);
        rig.click(Role::Button,"Apply form settings");
        assert!(!rig.editor.stored.source.closed && rig.editor.stored.is_dirty(),"source draft survives form apply");
        assert_eq!(rig.editor.stored.revision,rig.revision());
        rig.click(Role::Button,"Apply source settings");
        assert!(rig.editor.error.is_empty() && !rig.editor.has_draft(),"{}",rig.editor.error);
    }

    #[test]
    fn artpath_requests_send_only_supported_changed_fields_and_keep_real_coordinates() {
        let source = json!({"data":{"type":"ArtPath","closed":false,"divisionCount":0,"brushGuid":"unknown"}});
        let original = SourceSettings::from_source(&source);
        let mut draft = original.clone();
        draft.closed = true;
        draft.division_count = u32::MAX;
        draft.color_composition = "invalid".into();
        draft.alpha_composition = "invalid".into();
        draft.use_offscreen = true;
        assert_eq!(source_set_request("path", "ArtPath", &draft, &original, 7).unwrap(),
            json!({"op":"live2d.source.set","guid":"path","closed":true,"divisionCount":u32::MAX,"expectedRevision":7}));
        let original = FormSettings::default();
        let mut draft = original.clone();
        draft.draw_order = 951;
        draft.multiply[0] = f64::NAN;
        assert_eq!(form_set_request("path","form","DeformerLocal","ArtPath",&draft,&original,8).unwrap(),
            json!({"op":"live2d.form.set","sourceGuid":"path","formGuid":"form","coordinateType":"DeformerLocal","drawOrder":951,"expectedRevision":8}));
        assert!(form_set_request("path","form","","ArtPath",&draft,&original,8).is_err());
        let source = json!({"data":{"type":"ArtPath"},"forms":[
            {"guid":"same","coordinateType":"Canvas","data":{"type":"ArtPath","points":[]}},
            {"guid":"same","coordinateType":"DeformerLocal","data":{"type":"ArtPath","points":[]}},
            {"guid":"bad","coordinateType":"","data":{"type":"ArtPath"}}]});
        assert_eq!(editable_forms(&source).len(),2);
        assert!(same_form(editable_forms(&source)[1],"same","DeformerLocal"));
        assert!(!same_form(editable_forms(&source)[0],"same","DeformerLocal"));
    }

    #[test]
    fn artpath_refusal_retains_drafts_and_external_changes_conflict() {
        let xml = crate::editor_test_support::artpath_cmo3_xml()
            .replace("<b xs.n='invertClippingMask'>false</b>", "");
        let mut rig = Rig::artpath("forms-artpath-refusal", &xml);
        rig.draw();
        rig.click(Role::CheckBox, "Closed");
        rig.click(Role::CheckBox, "Invert clipping mask");
        let before = rig.controller.snapshot().clone();
        rig.click(Role::Button, "Apply source settings");
        assert_eq!(rig.controller.snapshot(), &before);
        assert!(rig.editor.stored.source.closed && rig.editor.stored.source.invert_clipping_mask);
        assert!(!rig.editor.error.is_empty() && !rig.editor.conflict);
        let message = rig.editor.error.clone();
        assert!(texts(&rig.draw()).contains(&message));
        let reply = rig.controller.core_request(&json!({"op":"live2d.rename","guid":"path-guid","name":"Changed","expectedRevision":rig.revision()}));
        assert_eq!(reply["succeeded"],true,"{reply}");
        rig.draw();
        assert!(rig.editor.conflict && rig.editor.stored.source.closed);
        rig.click(Role::Button,"Reload form");
        rig.draw();
        assert!(!rig.editor.has_draft() && !rig.editor.conflict);
    }

    #[test]
    fn artpath_without_forms_preserves_unknown_brush_and_still_edits_source() {
        let mut xml = crate::editor_test_support::artpath_cmo3_xml();
        let start = xml.find("<carray_list xs.n='keyforms' count='1'><CArtPathForm>").unwrap();
        let end = start+xml[start..].find("</CArtPathForm></carray_list>").unwrap()+"</CArtPathForm></carray_list>".len();
        xml.replace_range(start..end,"<carray_list xs.n='keyforms' count='0'/>");
        xml = xml.replace("<CArtPathBrushGuid xs.n='brushGuid' uuid='brush-guid'/>","<CArtPathBrushGuid xs.n='brushGuid' uuid='unknown'/>");
        let mut rig = Rig::artpath("forms-artpath-noforms",&xml);
        let output = rig.draw();
        assert!(has(&output,Role::ComboBox,"Brush"));
        assert!(!has(&output,Role::SpinButton,"Draw order"));
        assert!(!has(&output,Role::Button,"Apply form settings"));
        assert_eq!(rig.editor.stored.source.brush_guid,"unknown");
        assert!(!rig.editor.has_draft());
        rig.click(Role::CheckBox,"Closed");
        rig.click(Role::Button,"Apply source settings");
        assert!(rig.editor.error.is_empty(),"{}",rig.editor.error);
        let path = rig.controller.snapshot()["model"]["sources"].as_array().unwrap().iter().find(|s| s["guid"]=="path-guid").unwrap();
        assert_eq!(path["data"]["brushGuid"],"unknown");
        assert_eq!(path["data"]["closed"],true);
        let start = xml.find("<CArtPathBrushSetting xs.n='artPathBrushesSetting'>").unwrap();
        let end = start+xml[start..].find("</CArtPathBrushSetting>").unwrap()+"</CArtPathBrushSetting>".len();
        xml.replace_range(start..end,"");
        let mut rig = Rig::artpath("forms-artpath-empty-brushes",&xml);
        let output = rig.draw();
        assert!(crate::editor_test_support::find(&output,Role::ComboBox,"Brush").unwrap().is_disabled());
        assert_eq!(rig.editor.stored.source.brush_guid,"unknown");
        rig.click(Role::CheckBox,"Closed");
        rig.click(Role::Button,"Apply source settings");
        assert!(rig.editor.error.is_empty(),"{}",rig.editor.error);
        assert_eq!(rig.editor.stored.source.brush_guid,"unknown");
    }

    #[test]
    fn invalid_artpath_projection_is_visible_without_loading_an_editable_default() {
        let mut rig = Rig::new("forms-artpath-invalid-projection");
        for data in [json!({"type":"ArtPath","closed":false,"divisionCount":4294967296_u64,"brushGuid":"b"}),
            json!({"type":"ArtPath","closed":null,"divisionCount":20,"brushGuid":"b"})]
        {
            let source = json!({"data":data});
            let (editor,controller) = (&mut rig.editor,&mut rig.controller);
            let output = rig.harness.frame(Vec::new(),|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| {
                    assert!(!editor.stored_ui(ui,controller,&source,None,0,&[],&[]));
                });
            });
            assert!(texts(&output).contains(&"ArtPath stored metadata is invalid".to_owned()));
            assert!(!rig.editor.stored.loaded);
        }
    }

    #[test]
    fn a_part_without_forms_still_offers_its_source_settings() {
        let mut rig = Rig::new("forms-part");
        rig.draw();
        rig.editor.select_source("part-guid");
        let output = rig.draw();
        assert!(texts(&output).iter().any(|t| t == "This source has no editable primary forms"), "{:?}", texts(&output));
        assert!(has(&output, Role::CheckBox, "Use offscreen"));
        assert!(has(&output, Role::Button, "Apply source settings"));
        assert!(!has(&output, Role::Button, "Apply form settings"));
        assert!(!has(&output, Role::Button, "Apply vertex"));
    }
}
