//! Core tools and extended operations whose schema and code live outside `mcp.rs` and `lib.rs` (part D).

use crate::caller::{ReplyMode, Surface};
use crate::mcp::{closed_schema, integer_schema, number_schema, pair_schema, string_schema, tool, ModuleTool};
use crate::parameter_flip::FLIP_CONFIG_KEY;
use crate::{depth_draw, export, mesh_edit, nodes, Session};
use base64::prelude::{Engine, BASE64_STANDARD};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(crate) const TOOLS: &[ModuleTool] = &[
    ModuleTool { name: "depth_render", op: "depth.render", effect: "file-write",
        native: false, animation: false, pending_deform: true },
    ModuleTool { name: "deformer_path_insert", op: "deformer.path_insert", effect: "document-edit",
        native: false, animation: false, pending_deform: false },
    ModuleTool { name: "scene_pick", op: "scene.pick", effect: "-",
        native: true, animation: true, pending_deform: true },
    ModuleTool { name: "motion3_points_read", op: "motion3.points.read", effect: "-",
        native: true, animation: false, pending_deform: true },
    ModuleTool { name: "flip_pairs_read", op: "flip_pairs.read", effect: "-",
        native: false, animation: false, pending_deform: true },
    ModuleTool { name: "flip_pairs_set", op: "flip_pairs.set", effect: "document-edit",
        native: false, animation: false, pending_deform: false },
];

const MERGE_POLICIES: [depth_draw::MergePolicy; 5] = {
    use depth_draw::MergePolicy::*;
    [Replace, Frontmost, Backmost, Add, KeepExistingWhereMissing]
};

/// The names `deformer.set` takes. Each belongs to the node type it starts with.
const DEFORMER_PROPERTIES: [&str; 11] = [
    "GridDeformDynamic", "MeshGroupDynamic", "MeshGroupTranslateChildren", "PathDeformDynamic", "PathDeformPhysicsEnabled",
    "PathDeformCurveType", "PathDeformGravity", "PathDeformRestoreConstant", "PathDeformDamping", "PathDeformInputScale",
    "PathDeformPropagateScale",
];

/// Definitions of [`TOOLS`], made with `mcp::tool` and `mcp::closed_schema`.
pub(crate) fn tools() -> Vec<Value> {
    let side = json!({"type": "integer", "minimum": 2});
    vec![
        tool("depth_render", "Draw the stored depths of a GridDeformer as a PNG heat map with the colours of the depth \
             editor: blue at min, light grey half way, orange at max, one grey when all depths are equal. The grid is \
             drawn in its own coordinates, without its transform, fitted into the picture; the rest is transparent. \
             Result {target, min, max, bounds, width, height, path?}: bounds is [x0, y0, x1, y1] at the centres of the \
             first and last pixel. path also writes the PNG to a file, replacing it.",
            closed_schema(
                &[("target", integer_schema()), ("width", side.clone()), ("height", side), ("path", string_schema())],
                &["target", "width", "height"])),
        tool("deformer_path_insert", "Add a control point to a PathDeformer where its curve passes nearest to point, \
             keeping the shape of the curve: exactly for a Bezier curve, whose inner points all move, nearly for \
             a Spline, where up to two points on each side of the new one shift to fit. \
             Refused where a control point already is, and \
             on a path that has deform keys. Result {id, index, deviation}: index of the new point, or of the nearest \
             one to it on a Bezier curve, and the largest distance between the old and the new curve. mesh_edit move \
             moves control points. One undo step.",
            closed_schema(
                &[("id", integer_schema()), ("point", pair_schema()), ("space", space_schema(CANVAS))], &["id", "point"])),
        tool("scene_pick", "What is drawn at a point of the canvas (the coordinates of render bounds and \
             scene_geometry) at the current parameter values: Parts whose mesh covers it, front first, the first of \
             them being what a click in the editor selects. Result {items: [{uuid, name, type, zsort, alpha}]}: alpha is \
             0 to 1, the texture there times the opacity of the Part; masks are not counted. Read only.",
            closed_schema(&[
                ("point", pair_schema()),
                ("limit", json!({"type": "integer", "minimum": 1, "default": 10})),
                ("respectLocks", json!({"type": "boolean", "default": true,
                    "description": "Leave out locked Parts, as a click does."})),
                ("alphaThreshold", json!({"type": "number", "minimum": 0, "maximum": 1, "default": 0,
                    "description": "Leave out Parts with a smaller alpha at the point."})),
            ], &["point"])),
        tool("motion3_points_read", "Read one curve of an imported Motion3 motion as keys, in order of time. Result {name, \
             curve, target, id, items: [{index, time, value, type, in?, out?}], revision}: index is the point that \
             motion3_point_set takes, time is in seconds, and type is how the curve runs on to the next key: linear, \
             bezier, stepped or inverseStepped (the last key has none). in and out are the Bezier handles before and \
             after the key, each {index, time, value}. Read only.",
            closed_schema(&[
                ("name", described(string_schema(), "Name of the motion, from motion3_list.")),
                ("curve", json!({"type": "integer", "minimum": 0,
                    "description": "Position of the curve, from 0, in the order in which motion3_sample lists them."})),
            ], &["name", "curve"])),
        tool("flip_pairs_read", "Read the flip pairs of the INX document: the nodes that stand for each other when \
             parameter_mirrored_autofill, parameter_duplicate_flip, parameter_paste or binding_keypoint mirrors a pose. \
             Result {pairs: [[a, b]], revision}, without pairs that lack a node. Read only.",
            closed_schema(&[], &[])),
        tool("flip_pairs_set", "Replace all flip pairs of the INX document, the table of the editor's Flip Pairing \
             window. An empty list removes them. Refused when a node is missing or is in two pairs. Result {pairs, \
             changed}. One undo step.",
            closed_schema(&[("pairs", json!({"type": "array", "description": "Each pair as the UUIDs of two nodes, such \
                as the left and the right eye.",
                "items": {"type": "array", "items": integer_schema(), "minItems": 2, "maxItems": 2}}))], &["pairs"])),
    ]
}

const CANVAS: &str = "local (default) is the node's own coordinates. canvas is those of render bounds, mapped by the \
    node's transform at the current parameter values; what a deformer above does to its vertices is not undone.";

fn space_schema(description: &str) -> Value {
    json!({"type": "string", "enum": ["local", "canvas"], "default": "local", "description": description})
}

/// A change to the input schema of a tool that `mcp.rs` defines.
pub(crate) struct Patch {
    pub tool: &'static str,
    /// An object of property schemas, each added or put in place of the old one.
    pub properties: Value,
    /// Arguments that stop being required.
    pub optional: &'static [&'static str],
}

impl Patch {
    pub(crate) fn apply(self, tools: &mut [Value]) {
        let tool = tools.iter_mut().find(|tool| tool["name"] == self.tool).expect("a patch names a listed tool");
        let schema = &mut tool["inputSchema"];
        let declared = schema["properties"].as_object_mut().expect("a tool schema has properties");
        declared.extend(self.properties.as_object().expect("a patch has an object of properties").clone());
        if let Some(required) = schema["required"].as_array_mut() {
            required.retain(|key| !self.optional.iter().any(|name| key == name));
        }
    }
}

pub(crate) fn patches() -> Vec<Patch> {
    let patch = |tool, properties| Patch { tool, properties, optional: &[] };
    let names = |names: Vec<&str>| json!({"type": "string", "enum": names});
    let channel = names(depth_draw::Channel::ALL.map(|channel| channel.name()).to_vec());
    let convolution = names(depth_draw::Convolution::all().map(|convolution| convolution.name()).collect());
    let operation = crate::depth_ops::op_schema();
    let operations = json!({"type": "array", "items": operation});
    let psd = json!({"channel": channel, "convolution": convolution,
        "missingPolicy": {"type": "string", "enum": ["KeepExisting", "SetZero", "SetBack", "SkipGrid"]}});
    let mesh = json!({
        "indices": {"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": 65535},
            "description": "Three for each triangle, counted from 0."},
        "uvs": {"type": "array", "items": number_schema(), "description": "x, y for each vertex, as many as vertices."},
        "origin": pair_schema(),
    });
    let constraint = crate::bone_edit::constraint_schema();
    let rect = "Positions, rect and lasso. ";
    let edits = "Every point, move and list of points in the request; brush sizes and mirror directions stay the node's own. ";
    let mut patches = vec![
        patch("depth_edit_apply", json!({"operations": operations, "dryRun": {"type": "boolean", "default": false,
            "description": "Change nothing and answer {target, plan, min, max, changed}: what the edit would do, the range \
                of the depths it would leave and how many vertices get another depth."}})),
        patch("depth_draw_layer_update", json!({"channel": channel, "convolution": convolution})),
        patch("depth_draw_binding_update",
            json!({"mergePolicy": names(MERGE_POLICIES.map(|policy| policy.name()).to_vec())})),
        patch("node_property_set", json!({"property": names(nodes::property_names())})),
        patch("deformer_set", json!({"property": names(DEFORMER_PROPERTIES.to_vec())})),
        patch("node_transform", json!({
            "component": names(vec!["translationX", "translationY", "translationZ", "rotationX", "rotationY", "rotationZ",
                "scaleX", "scaleY", "zSort"]),
            "space": {"type": "string", "enum": ["local", "world"], "default": "local",
                "description": "world takes translation (or a translation component) as the position on the canvas that the \
                    node's origin gets at the current parameter values, without what a deformer does to a Part's vertices; \
                    rotation, scale and zsort are local only."},
            "relative": {"type": "boolean", "default": false,
                "description": "Take the values as changes: translation, rotation and zsort are added, scale is multiplied."},
        })),
        patch("mesh_select", json!({"space": space_schema(&format!("{rect}{CANVAS}")),
            "id": described(integer_schema(), "Part, MeshGroup, PathDeformer (control points) or GridDeformer (points row by row).")})),
        patch("mesh_edit", json!({"space": space_schema(&format!("{edits}{CANVAS}")),
            "id": described(integer_schema(), "Part, MeshGroup, or PathDeformer, which takes move edits only.")})),
        patch("deform_edit", json!({"space": space_schema(&format!("{edits}{CANVAS} translate on a Part does undo it: \
            delta moves the selected vertices as drawn, without mirror."))})),
        patch("bounds", json!({"nodes": {"type": "array", "items": integer_schema(), "minItems": 1,
            "description": "Only what is drawn of these nodes and of those below them, without the margin."}})),
        patch("physics_step", json!({"compact": {"type": "boolean", "default": false,
            "description": "Answer just revision, documentFormat, values, physics and the active animation, playlist or \
                randomPose. values has what the physics makes of the parameters."}})),
        Patch { tool: "animation_motionsync_status", properties: json!({"job": {"type": "integer", "minimum": 1,
            "description": "Id of the job, from animation_motionsync_start. Without it the result is {jobs}, every job \
                without its cues."}}), optional: &["job"] },
        patch("animation_motionsync_bake", json!({"mappings": mouth_mappings()})),
    ];
    for tool in ["export_video_start", "export_video_command"] {
        patches.push(patch(tool, json!({
            "bitrateKbps": {"type": "integer", "minimum": export::BITRATE_KBPS.start(), "maximum": export::BITRATE_KBPS.end(),
                "description": "Average video bit rate in kbit/s, in place of the constant quality of the preset. Not for \
                    mov or images."},
            "pixelFormat": {"type": "string", "enum": export::PIXEL_FORMATS,
                "description": "Pixel format of the video, yuva* with transparency and yuv* without it. An encoder given as \
                    codec that lacks the format gets the nearest it has. Not for mov or images."},
        })));
    }
    for tool in ["depth_ops_set", "DepthMapCommand_SetDepthOps"] {
        patches.push(patch(tool, json!({"operations": operations})));
    }
    for tool in ["depth_ops_add", "depth_ops_update", "DepthMapCommand_AddDepthOp", "DepthMapCommand_UpdateDepthOp"] {
        patches.push(patch(tool, json!({"operation": operation})));
    }
    for tool in ["depth_import_psd", "depth_import_psd_plan", "DepthMapCommand_ImportPSDDepths"] {
        patches.push(patch(tool, psd.clone()));
    }
    for tool in ["deformer_define_mesh", "VertexCommand_DefineMesh"] {
        patches.push(patch(tool, mesh.clone()));
    }
    for tool in ["rig_set_constraint", "DepthBoneCommand_SetDepthBoneConstraint"] {
        patches.push(patch(tool, json!({"constraint": constraint})));
    }
    patches
}

/// `mappings` of the lip-sync bake, where `preset` can stand in for `shapes`.
fn mouth_mappings() -> Value {
    let shapes = crate::motion_sync::SHAPES;
    let values: serde_json::Map<String, Value> = shapes.iter().map(|shape| ((*shape).to_owned(), number_schema())).collect();
    json!({"type": "array", "minItems": 1, "maxItems": 32, "items": {
        "type": "object", "required": ["parameter", "axis"], "additionalProperties": false,
        "oneOf": [{"required": ["shapes"]}, {"required": ["preset"]}],
        "properties": {
            "parameter": integer_schema(),
            "axis": {"type": "integer", "minimum": 0, "maximum": 1},
            "shapes": {"type": "object", "properties": values, "required": shapes, "additionalProperties": false},
            "preset": {"type": "string", "enum": ["openness"], "description": "In place of shapes: from closed at the \
                smallest value of the axis to wide open at the largest."},
        },
    }})
}

fn described(mut schema: Value, description: &str) -> Value {
    schema["description"] = json!(description);
    schema
}

/// Runs `op` when it belongs to this module. It sees every operation before `lib.rs` does, after the revision and
/// document format checks, so it can also take over a call that uses a patched argument. `None` leaves `op` to `lib.rs`.
pub(crate) fn dispatch(session: &mut Session, op: &str, request: &Value) -> Option<Result<Value, String>> {
    let given = |key: &str| request.get(key).is_some_and(|value| !value.is_null());
    match op {
        "depth.ops.set" | "depth.ops.add" | "depth.ops.update" | "depth.edit.apply" => {
            // JSONL and library callers may leave fields out and keep some of their own on an operation.
            if matches!(session.caller.surface, Surface::Mcp | Surface::Api) {
                if let Some((message, details)) = crate::depth_ops::field_refusal(&session.document.model, request) {
                    return Some(Err(session.fail("invalid_argument", message, details)));
                }
            }
            match request.get("dryRun").filter(|_| op == "depth.edit.apply") {
                None | Some(Value::Bool(false)) => None,
                Some(Value::Bool(true)) => Some(crate::depth_ops::edit_preview(&session.document.model, request)),
                Some(_) => Some(Err("dryRun must be a boolean".into())),
            }
        }
        "depth.render" => Some(crate::depth_render::render(session, request)),
        "scene.pick" => Some(crate::scene_pick::pick(session, request)),
        "bounds" if given("nodes") => Some(crate::scene_pick::bounds_of(session, request)),
        "deformer.path_insert" => Some(path_insert(session, request)),
        "node.transform" if given("space") || given("relative") => Some(node_transform(session, request)),
        "mesh.select" | "mesh.edit" | "deform.edit" if given("space") => Some(in_space(session, op, request)),
        "motion3.points.read" => Some(motion3_points(session, request)),
        "flip_pairs.read" => Some(session.flip_pairs().map(|pairs| json!({"pairs": pairs, "revision": session.revision}))),
        "flip_pairs.set" => Some(set_flip_pairs(session, request)),
        "physics.step" if given("compact") => Some(physics_step(session, request)),
        _ => None,
    }
}

fn motion3_points(session: &Session, request: &Value) -> Result<Value, String> {
    let index = request.get("curve").and_then(Value::as_u64).and_then(|index| usize::try_from(index).ok())
        .ok_or("curve must be a nonnegative integer")?;
    let mut points = crate::motion3::read_points(session.motion3_document(request)?, index)?;
    points["name"] = request["name"].clone();
    points["revision"] = json!(session.revision);
    Ok(points)
}

fn set_flip_pairs(session: &mut Session, request: &Value) -> Result<Value, String> {
    let pairs: Vec<[u32; 2]> = request.get("pairs").and_then(|pairs| serde_json::from_value(pairs.clone()).ok())
        .ok_or("pairs must be a list of pairs of node UUIDs")?;
    let mut paired = BTreeSet::new();
    for id in pairs.iter().flatten() {
        if nodes::find_node(&session.document.model, *id).is_none() {
            return Err(format!("node {id} was not found"));
        }
        if !paired.insert(id) {
            return Err(format!("node {id} is in more than one place of pairs"));
        }
    }
    let table: Vec<Value> = pairs.iter().map(|[a, b]| json!({"uuid1": a, "uuid2": b})).collect();
    let payload = (!table.is_empty()).then(|| BASE64_STANDARD.encode(json!(table).to_string()));
    let stored = session.op_extdata_set(&json!({"key": FLIP_CONFIG_KEY, "base64": payload}))?;
    Ok(json!({"pairs": pairs, "changed": stored["changed"]}))
}

fn physics_step(session: &mut Session, request: &Value) -> Result<Value, String> {
    let compact = crate::compact_preview(request)?;
    if !compact {
        return session.op_physics_step(request);
    }
    // The answer of the step itself is not used, so ask for the small one. `handle_request` puts the mode back.
    session.caller.reply = ReplyMode::Brief;
    session.op_physics_step(request)?;
    let mut answer = session.preview_response(true);
    let paths = session.physics_output.as_ref().map(|output| crate::preview_json(&output.path_deformations));
    answer["physics"] = json!({"active": true, "pathDeformation": paths});
    Ok(answer)
}

fn node_transform(session: &mut Session, request: &Value) -> Result<Value, String> {
    let id = crate::required_id(request, "id")?;
    let relative = match request.get("relative") {
        None | Some(Value::Null) => false,
        Some(relative) => relative.as_bool().ok_or("relative must be a boolean")?,
    };
    match request.get("space").filter(|space| !space.is_null()).map(|space| space.as_str()) {
        Some(Some("world")) => {
            let translation = nodes::world_translation(session, id, request, relative)?;
            session.op_node_transform(&json!({"id": id, "translation": translation}))
        }
        None | Some(Some("local")) => {
            if !relative {
                return session.op_node_transform(request);
            }
            let absolute = nodes::absolute_transform(&session.document.model, id, request)?;
            session.op_node_transform(&absolute)
        }
        _ => Err("space must be local or world".into()),
    }
}

/// The map between the canvas and the coordinates of node `id`, or `None` when the request is in the latter.
fn canvas_map(session: &Session, id: u32, request: &Value) -> Result<Option<mesh_edit::CanvasMap>, String> {
    match request.get("space") {
        None | Some(Value::Null) => return Ok(None),
        Some(space) if space == "local" => return Ok(None),
        Some(space) if space == "canvas" => {}
        Some(_) => return Err("space must be local or canvas".into()),
    }
    let (evaluated, scene) = session.evaluate_scene(&json!({}))?;
    let missing = || format!("node {id} was not found");
    let node = nodes::find_node(&evaluated, id).ok_or_else(missing)?;
    let map = mesh_edit::CanvasMap::new(scene.world_matrices.get(&id).ok_or_else(missing)?, node)?;
    map.map(Some).ok_or_else(|| format!("node {id} is flattened to scale 0, so a canvas point has no local one"))
}

/// `mesh.select`, `mesh.edit` and `deform.edit` with `space`.
fn in_space(session: &mut Session, op: &str, request: &Value) -> Result<Value, String> {
    let id = crate::required_id(request, "id")?;
    let map = canvas_map(session, id, request)?;
    let model = &session.document.model;
    if op == "mesh.select" {
        return mesh_edit::select_vertices_in(model, request, map.as_ref());
    }
    let is_part = nodes::find_node(model, id).is_some_and(|node| node["type"] == "Part");
    let mut local = match &map {
        None => request.clone(),
        Some(map) if op == "deform.edit" && request["tool"] == "translate" && is_part => {
            let selected = mesh_edit::select_on_canvas(model, request, map)?;
            return session.op_deform_edit_canvas(&selected);
        }
        Some(map) if op == "deform.edit" => mesh_edit::localize_deform_edit(model, request, map)?,
        Some(map) => mesh_edit::localize_mesh_edit(request, map)?,
    };
    if let Some(object) = local.as_object_mut() {
        object.remove("space");
    }
    if op == "mesh.edit" { session.op_mesh_edit(&local) } else { session.op_deform_edit(&local) }
}

fn path_insert(session: &mut Session, request: &Value) -> Result<Value, String> {
    let id = crate::required_id(request, "id")?;
    let mut point = crate::required_pair(request, "point")?;
    if let Some(map) = canvas_map(session, id, request)? {
        point = map.to_local(point);
    }
    let node = nodes::find_node(&session.document.model, id).ok_or_else(|| format!("node {id} was not found"))?;
    if node["type"] != "PathDeformer" {
        return Err(format!("node {id} is not a PathDeformer"));
    }
    let points = crate::deformers::node_geometry_points(node);
    let inserted = mesh_edit::insert_on_curve(&points, node["curve_type"] == "Bezier", point)?;
    session.op_define_vertices(&json!({"id": id, "vertices": inserted.points.concat()}))?;
    Ok(json!({"id": id, "index": inserted.index, "deviation": inserted.deviation}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_adds_properties_and_relaxes_required_ones() {
        let job = json!({"type": "integer"});
        let mut tools = vec![json!({"name": "job_status", "inputSchema": {"properties": {"job": job}, "required": ["job"]}})];
        Patch { tool: "job_status", properties: json!({"extra": {"type": "boolean"}}), optional: &["job"] }.apply(&mut tools);
        let schema = &tools[0]["inputSchema"];
        assert_eq!(schema["properties"], json!({"job": job, "extra": {"type": "boolean"}}));
        assert_eq!(schema["required"], json!([]));
    }
}
