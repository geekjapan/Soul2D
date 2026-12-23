//! `editor_window_set`: the parts of the window that have no tool of their own, and the options of the edit tools.

use super::*;
use crate::editor_depth::{RingMode, Tool as DepthTool};
use crate::editor_mesh_tools::{BrushKind, BrushMode, Mode, Settings as MeshSettings, Tool as MeshTool};
use soul2d_core::api_error::ApiError;

const EXTENT: (f64, f64) = (1.0, 2000.0);
const ORIGIN: (f64, f64) = (-100_000.0, 100_000.0);

/// A tool option with the range or the choices that its control has.
enum ToolOption<'a> {
    Number(&'a mut f64, (f64, f64)),
    Single(&'a mut f32, (f64, f64)),
    Count(&'a mut usize, (usize, usize)),
    Flag(&'a mut bool),
    Brush(&'a mut BrushKind),
    BrushMode(&'a mut BrushMode),
    RingMode(&'a mut RingMode),
}

const BRUSHES: [(&str, BrushKind); 4] = [("circle", BrushKind::Circle), ("doubleThreshold", BrushKind::DoubleThreshold),
    ("rectangle", BrushKind::Rectangle), ("line", BrushKind::Line)];
const BRUSH_MODES: [(&str, BrushMode); 3] = [("drag", BrushMode::Drag), ("flow", BrushMode::Flow), ("inflate", BrushMode::Inflate)];
const RING_MODES: [(&str, RingMode); 2] = [("create", RingMode::Create), ("edit", RingMode::Edit)];

fn choice<T: Copy + PartialEq>(value: T, choices: &[(&str, T)]) -> Value {
    json!({"value": choices.iter().find(|choice| choice.1 == value).map(|choice| choice.0),
        "allowed": choices.iter().map(|choice| choice.0).collect::<Vec<_>>()})
}

fn choose<T: Copy>(target: &mut T, value: &Value, choices: &[(&str, T)]) -> Result<(), String> {
    let found = choices.iter().find(|choice| value == choice.0);
    *target = found.ok_or_else(|| format!("must be one of {}", choices.iter().map(|choice| choice.0).collect::<Vec<_>>().join(", ")))?.1;
    Ok(())
}

impl ToolOption<'_> {
    fn state(&self) -> Value {
        match self {
            Self::Number(value, (min, max)) => json!({"value": **value, "min": min, "max": max}),
            Self::Single(value, (min, max)) => json!({"value": **value, "min": min, "max": max}),
            Self::Count(value, (min, max)) => json!({"value": **value, "min": min, "max": max}),
            Self::Flag(value) => json!({"value": **value}),
            Self::Brush(value) => choice(**value, &BRUSHES),
            Self::BrushMode(value) => choice(**value, &BRUSH_MODES),
            Self::RingMode(value) => choice(**value, &RING_MODES),
        }
    }

    fn set(&mut self, value: &Value) -> Result<(), String> {
        let number = |(min, max): (f64, f64)| value.as_f64().filter(|number| (min..=max).contains(number))
            .ok_or_else(|| format!("must be a number from {min} to {max}"));
        match self {
            Self::Number(target, range) => **target = number(*range)?,
            Self::Single(target, range) => **target = number(*range)? as f32,
            Self::Count(target, (min, max)) => **target = value.as_u64().map(|count| count as usize)
                .filter(|count| (*min..=*max).contains(count)).ok_or_else(|| format!("must be an integer from {min} to {max}"))?,
            Self::Flag(target) => **target = value.as_bool().ok_or("must be true or false")?,
            Self::Brush(target) => choose(*target, value, &BRUSHES)?,
            Self::BrushMode(target) => choose(*target, value, &BRUSH_MODES)?,
            Self::RingMode(target) => choose(*target, value, &RING_MODES)?,
        }
        Ok(())
    }
}

/// The controls that the window shows for `tool`; a brush lists the sizes of every shape.
fn mesh_options(settings: &mut MeshSettings, tool: MeshTool, vertex: bool) -> Vec<(&'static str, ToolOption<'_>)> {
    use ToolOption::{Count, Flag, Number};
    let [origin_x, origin_y] = &mut settings.mirror_origin;
    let mut options = vec![("mirrorHorizontal", Flag(&mut settings.mirror_horizontal)), ("mirrorVertical", Flag(&mut settings.mirror_vertical)),
        ("mirrorOriginX", Number(origin_x, ORIGIN)), ("mirrorOriginY", Number(origin_y, ORIGIN))];
    match tool {
        MeshTool::Brush => options.extend([("brush", ToolOption::Brush(&mut settings.brush)),
            ("brushMode", ToolOption::BrushMode(&mut settings.brush_mode)), ("inflateRate", Number(&mut settings.inflate_rate, (0.0, 2.0))),
            ("radius", Number(&mut settings.radius, EXTENT)), ("innerRadius", Number(&mut settings.inner_radius, EXTENT)),
            ("width", Number(&mut settings.width, EXTENT)), ("height", Number(&mut settings.height, EXTENT)),
            ("lineAngle", Number(&mut settings.line_angle_degrees, (-180.0, 180.0)))]),
        MeshTool::Lasso => options.push(("polyLasso", Flag(&mut settings.poly_lasso))),
        MeshTool::Grid => options.push(("gridCuts", Count(&mut settings.grid_cuts, (2, 64)))),
        MeshTool::Point if vertex => options.push(("autoConnect", Flag(&mut settings.auto_connect))),
        _ => {}
    }
    options
}

fn depth_options<'a>(brush: &'a mut soul2d_core::depth_draw::BrushSettings, ring_mode: &'a mut RingMode, tool: DepthTool)
    -> Vec<(&'static str, ToolOption<'a>)> {
    use ToolOption::{Flag, Single};
    let mut options = vec![("snapToGrid", Flag(&mut brush.snap_to_grid))];
    let ring = tool == DepthTool::Ring;
    if ring {
        options.extend([("ringMode", ToolOption::RingMode(ring_mode)), ("hardness", Single(&mut brush.hardness, (0.1, 8.0)))]);
    }
    if ring || tool == DepthTool::Plane {
        options.extend([("amount", Single(&mut brush.amount, (-2.0, 2.0))), ("radiusX", Single(&mut brush.radius_x, (1.0, 1000.0))),
            ("radiusY", Single(&mut brush.radius_y, (1.0, if ring { 400.0 } else { 1000.0 }))), ("angle", Single(&mut brush.angle, (-180.0, 180.0)))]);
    }
    if tool == DepthTool::Plane {
        options.push(("flattenStrength", Single(&mut brush.flatten_strength, (0.0, 1.0))));
    }
    options
}

/// Sets every named option, or says which one is wrong.
fn set_options(options: Vec<(&'static str, ToolOption<'_>)>, wanted: &serde_json::Map<String, Value>) -> Result<(), String> {
    let mut options = options;
    for (key, value) in wanted {
        let Some((_, option)) = options.iter_mut().find(|option| option.0 == key) else {
            return Err(format!("this tool has the options {}", options.iter().map(|option| option.0).collect::<Vec<_>>().join(", ")));
        };
        option.set(value).map_err(|error| format!("{key} {error}"))?;
    }
    Ok(())
}

impl EditorView<'_> {
    pub(super) fn tool_options(&self) -> Value {
        let state = |options: Vec<(&'static str, ToolOption)>|
            options.iter().map(|(key, option)| ((*key).to_owned(), option.state())).collect::<serde_json::Map<_, _>>().into();
        if self.depth_tools.captures() {
            let (mut brush, mut ring_mode) = (self.depth_tools.brush, self.depth_tools.ring_mode);
            return state(depth_options(&mut brush, &mut ring_mode, self.depth_tools.tool));
        }
        state(mesh_options(&mut self.mesh_tools.settings.clone(), self.mesh_tools.tool, self.mesh_tools.mode() == Some(Mode::Vertex)))
    }

    fn set_tool_options(&mut self, controller: &mut EditorController, wanted: &serde_json::Map<String, Value>) -> Result<(), String> {
        if self.depth_tools.captures() {
            let (mut brush, mut ring_mode) = (self.depth_tools.brush, self.depth_tools.ring_mode);
            set_options(depth_options(&mut brush, &mut ring_mode, self.depth_tools.tool), wanted)
                .map_err(|message| controller.refuse(ApiError::new("invalid_argument", message)))?;
            self.depth_tools.brush = brush;
            self.depth_tools.set_ring_mode(ring_mode);
            return Ok(());
        }
        let Some(mode) = self.mesh_tools.mode() else { return Err("toolOptions need an edit mode".into()) };
        // As in the window, where only these two controls stay enabled.
        if self.mesh_tools.options_locked() && wanted.keys().any(|key| !matches!(key.as_str(), "polyLasso" | "gridCuts")) {
            let code = if self.mesh_tools.can_undo_edit() { "draft_open" } else { "busy" };
            return Err(controller.refuse(ApiError::new(code, self.mesh_tools.settings_lock_note())));
        }
        let mut settings = self.mesh_tools.settings.clone();
        set_options(mesh_options(&mut settings, self.mesh_tools.tool, mode == Mode::Vertex), wanted)
            .map_err(|message| controller.refuse(ApiError::new("invalid_argument", message)))?;
        self.mesh_tools.settings = settings;
        Ok(())
    }

    pub(super) fn node_tree_state(&self) -> Value {
        let tree = &*self.node_options;
        json!({"filter": tree.filter, "reverse": tree.reverse, "follow": tree.follow})
    }

    /// Gives the edit tools the document, the selection and the armed parameter, from which they derive their mode.
    pub(super) fn sync_edit_tools(&mut self, controller: &EditorController) {
        let snapshot = controller.snapshot();
        let selected = controller.selected_node();
        let armed_key = self.parameters.armed.and_then(|id| {
            let parameter = find_plain(&snapshot["model"]["param"], id)?;
            closest_keypoint(parameter, value_pair(snapshot, id)).map(|(key, _)| (id, key))
        });
        let frame = selected
            .and_then(|id| u32::try_from(id).ok())
            .and_then(|id| self.viewport.world_matrix(id))
            .and_then(|matrix| crate::editor_mesh_tools::Frame::from_world_matrix(&matrix));
        let revision = snapshot["revision"].as_u64().unwrap_or(0);
        self.mesh_tools.sync(&crate::editor_mesh_tools::Ctx {
            revision,
            model: &snapshot["model"],
            selected,
            armed: armed_key,
            frame,
            zoom: self.viewport.camera.zoom,
        });
        self.depth_tools.sync(&crate::editor_depth::Ctx {
            model: &snapshot["model"],
            selected,
            armed: armed_key.is_some(),
            frame,
            zoom: self.viewport.camera.zoom,
            draw_key: (snapshot["depthDraw"]["revision"].as_u64().unwrap_or(0), revision),
        });
    }

    /// Enters or leaves an edit mode as its buttons do, without the frame that they wait for.
    fn set_mode(&mut self, controller: &mut EditorController, mode: &str, target: Option<u64>) -> Result<(), String> {
        if mode == "model" && self.mesh_tools.mode() == Some(Mode::Deform) {
            return Err("The armed parameter keeps the deform tools open; clear it with editor_armed_set".into());
        }
        self.refuse_over_unapplied_edits(controller)?;
        if mode == "model" {
            self.mesh_tools.cancel();
            self.depth_tools.cancel();
            self.sync_edit_tools(controller);
            return Ok(());
        }
        if self.parameters.armed.is_some() {
            return Err("Clear the armed parameter first (editor_armed_set)".into());
        }
        let id = target.or(controller.selected_node())
            .ok_or_else(|| controller.refuse(ApiError::new("invalid_argument", "Select a node, or give target")))?;
        let before = controller.selected_nodes().to_vec();
        self.mesh_tools.cancel();
        self.depth_tools.cancel();
        controller.select_node_target(id)?;
        // An edit of this frame is not drawn yet.
        self.viewport.invalidate_scene();
        self.viewport.sync_scene(&mut |request| controller.core_request(request), true, false);
        self.sync_edit_tools(controller);
        let (what, editable) = match mode {
            "mesh" => ("mesh", self.mesh_tools.edit_mesh_target()),
            _ => ("depth grid", self.depth_tools.candidate()),
        };
        let Some(node) = editable else {
            controller.select_nodes(&before)?;
            self.sync_edit_tools(controller);
            return Err(format!("node {id} has no {what} to edit"));
        };
        if mode == "mesh" { self.mesh_tools.start_edit_mesh(node) } else { self.depth_tools.enter(node) }
        self.sync_edit_tools(controller);
        let entered = if mode == "mesh" { self.mesh_tools.mode().is_some() } else { self.depth_tools.captures() };
        if entered { Ok(()) } else { Err(format!("node {id} cannot be edited in the viewport now")) }
    }

    /// `editor_window_set`. What can be refused comes first.
    pub(super) fn set_window(&mut self, controller: &mut EditorController, call: &Value) -> Result<Value, String> {
        self.refuse_under_a_dialog()?;
        let settings = call["settings"].as_str().or(call["settingsPage"].as_str().map(|_| "open"));
        if settings == Some("closed") && !self.windows.set_settings_open(false, None, &self.tools.store) {
            return Err(controller.refuse(ApiError::new("draft_open", "Finish the change in the Settings window first")));
        }
        if let Some(mode) = call["mode"].as_str() { self.set_mode(controller, mode, call["target"].as_u64())?; }
        if let Some(tool) = call["tool"].as_str() { self.set_tool(tool)?; }
        if let Some(options) = call["toolOptions"].as_object() { self.set_tool_options(controller, options)?; }
        let mut answer = json!({});
        if ["mode", "tool", "toolOptions"].iter().any(|key| call.get(*key).is_some()) { answer["tool"] = self.tool_state(); }
        if settings == Some("open") { self.windows.set_settings_open(true, call["settingsPage"].as_str(), &self.tools.store); }
        if settings.is_some() { answer["settings"] = self.windows.settings_state(); }
        if let Some(tree) = call["nodeTree"].as_object() {
            if let Some(filter) = tree.get("filter").and_then(Value::as_str) { filter.clone_into(&mut self.node_options.filter); }
            if let Some(reverse) = tree.get("reverse").and_then(Value::as_bool) { self.node_options.reverse = reverse; }
            if let Some(follow) = tree.get("follow").and_then(Value::as_bool) { self.node_options.follow = follow; }
            answer["nodeTree"] = self.node_tree_state();
        }
        if let Some(on) = call["formEdit"].as_bool() {
            *self.form_edit = on;
            answer["formEdit"] = json!(on);
        }
        if let Some(welcome) = call["welcome"].as_str() {
            if welcome == "open" {
                self.windows.set_welcome_open(true, &self.tools.store);
            } else {
                self.windows.finish_welcome(&mut self.tools.store)?;
                if let Some(path) = self.tools.store_path.as_deref() {
                    self.tools.store.save(path).map_err(|_| "The start page is closed, but the settings file could not be written")?;
                }
            }
            answer["welcome"] = json!({"open": self.windows.welcome_open()});
        }
        self.notice.clear();
        Ok(answer)
    }
}
