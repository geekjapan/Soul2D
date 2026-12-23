//! What the MCP server tells a client in words: the `resource://soul2d/guides/*` documents and the prompts (D's, plus
//! two workflows), the operating skill, the server instructions, and the title and argument descriptions of the tools.

use serde_json::{json, Value};

/// `instructions` of `initialize`, which clients put in front of the model: at most 1,500 characters.
pub const INSTRUCTIONS: &str = "Soul2D is a 2D avatar editor. One document is open. history_summary gives its revision, \
nodes_list its nodes, parameters_list its parameters; every tool takes the UUIDs those return, never a guess.
Work in a loop: read, act, then check with render or a read. A failed call changes nothing, and its error has a code \
and details.
The full tool list is long: ?tools=core in the URL, or --tools core on the host, lists everyday ones. \
tool_search finds the others, tool_describe shows their arguments, tool_call runs them.
Pass expectedRevision, the revision you last read, with every edit: on revision_conflict somebody else edited, so read \
again. edit_batch does many edits in one undo step or none. values_set previews a pose without editing.
Replies are brief; reply:\"full\" gives the whole result.
A call that would lose unsaved changes is refused until you save, or pass discardUnsaved:true.
wait_for_change waits for an edit or a job. editor_* tools need the window.
portrait_generate makes a character from one picture: read resource://soul2d/guides/portrait first.
The live avatar runs in the Studio: studio_start opens it with a saved model, and the studio_* tools then work on this \
connection. Read studio_status first, perform with studio_pose, studio_motion, studio_say and studio_play, and look at \
studio_picture. A person can pause you and grants broadcasting and devices.
The manual is resource://soul2d/skill/operate-soul2d; the prompts edit-verify and perform-avatar are short workflows.";

/// The format of the guide that `portrait_generate` reads.
pub const PORTRAIT_GUIDE_URI: &str = "resource://soul2d/guides/portrait";

pub const GUIDE_URIS: [(&str, &str); 4] = [
    (PORTRAIT_GUIDE_URI, "Portrait Guide: make a character from one picture, the format of guidePath"),
    ("resource://soul2d/guides/resources", "Resources Guide"),
    ("resource://soul2d/guides/selectors", "Selectors Guide"),
    ("resource://soul2d/guides/find", "Find Guide"),
];

/// The operating skill (`.cursor/skills/operate-soul2d`), served as resources so an ACP agent reaches it without a
/// checkout: `SKILL_URI` is its `SKILL.md`, `SKILL_FAMILY_PREFIX<family>` one family map.
pub const SKILL_URI: &str = "resource://soul2d/skill/operate-soul2d";
pub const SKILL_FAMILY_PREFIX: &str = "resource://soul2d/skill/operate-soul2d/families/";
const SKILL_MD: &str = include_str!("../../.cursor/skills/operate-soul2d/SKILL.md");
/// (family, map text), the files of `families/`; the test below checks the table against the checkout.
pub const SKILL_FAMILIES: [(&str, &str); 24] = [
    ("animation", include_str!("../../.cursor/skills/operate-soul2d/families/animation.md")),
    ("atlas-export", include_str!("../../.cursor/skills/operate-soul2d/families/atlas-export.md")),
    ("automesh", include_str!("../../.cursor/skills/operate-soul2d/families/automesh.md")),
    ("deformers", include_str!("../../.cursor/skills/operate-soul2d/families/deformers.md")),
    ("depth-bones-rig", include_str!("../../.cursor/skills/operate-soul2d/families/depth-bones-rig.md")),
    ("depth-map-draw", include_str!("../../.cursor/skills/operate-soul2d/families/depth-map-draw.md")),
    ("editor-state", include_str!("../../.cursor/skills/operate-soul2d/families/editor-state.md")),
    ("history", include_str!("../../.cursor/skills/operate-soul2d/families/history.md")),
    ("import-merge", include_str!("../../.cursor/skills/operate-soul2d/families/import-merge.md")),
    ("live2d-animation", include_str!("../../.cursor/skills/operate-soul2d/families/live2d-animation.md")),
    ("live2d-authoring", include_str!("../../.cursor/skills/operate-soul2d/families/live2d-authoring.md")),
    ("live2d-expression", include_str!("../../.cursor/skills/operate-soul2d/families/live2d-expression.md")),
    ("live2d-physics", include_str!("../../.cursor/skills/operate-soul2d/families/live2d-physics.md")),
    ("live2d-pose", include_str!("../../.cursor/skills/operate-soul2d/families/live2d-pose.md")),
    ("mesh-deform", include_str!("../../.cursor/skills/operate-soul2d/families/mesh-deform.md")),
    ("motion3", include_str!("../../.cursor/skills/operate-soul2d/families/motion3.md")),
    ("nodes-inspector", include_str!("../../.cursor/skills/operate-soul2d/families/nodes-inspector.md")),
    ("parameters-bindings", include_str!("../../.cursor/skills/operate-soul2d/families/parameters-bindings.md")),
    ("physics", include_str!("../../.cursor/skills/operate-soul2d/families/physics.md")),
    ("render-scene", include_str!("../../.cursor/skills/operate-soul2d/families/render-scene.md")),
    ("session", include_str!("../../.cursor/skills/operate-soul2d/families/session.md")),
    ("split", include_str!("../../.cursor/skills/operate-soul2d/families/split.md")),
    ("studio", include_str!("../../.cursor/skills/operate-soul2d/families/studio.md")),
    ("textures", include_str!("../../.cursor/skills/operate-soul2d/families/textures.md")),
];

/// The skill text behind a `resource://soul2d/skill/...` URI.
pub fn skill(uri: &str) -> Option<&'static str> {
    if uri == SKILL_URI {
        return Some(SKILL_MD);
    }
    let family = uri.strip_prefix(SKILL_FAMILY_PREFIX)?;
    SKILL_FAMILIES.iter().find(|(name, _)| *name == family).map(|(_, text)| *text)
}

pub fn guide(uri: &str) -> Option<&'static str> {
    Some(match uri {
        PORTRAIT_GUIDE_URI => include_str!("portrait/guide.md"),
        "resource://soul2d/guides/resources" => GUIDES_RESOURCES,
        "resource://soul2d/guides/selectors" => GUIDES_SELECTORS,
        "resource://soul2d/guides/find" => GUIDES_FIND,
        _ => return None,
    })
}

/// (name, description, response description, text): D's in its registration order, then the workflows.
pub const PROMPTS: [(&str, &str, &str, &str); 7] = [
    ("resources/find", "How to use the resources/find resource endpoint", "Guide for resources/find", RES_FIND_PROMPT),
    ("resources/get", "How to read one node or parameter by UUID", "Guide for reading one resource", RESOURCE_PROMPT),
    (
        "selectors/guide",
        "Selector syntax, examples, and returned tree shape for resources/find",
        "Selector syntax",
        SELECTOR_GUIDE,
    ),
    ("resources/guide", "Resources usage guide", "Resources policy", RESOURCES_GUIDE),
    ("tools/guide", "Tools input and context guide", "Tools usage", TOOLS_GUIDE),
    ("edit-verify", "How to change a document and make sure of the result", "The edit loop", EDIT_VERIFY),
    ("perform-avatar", "How to perform an avatar live in the Studio", "Performing live", PERFORM_AVATAR),
];

const GUIDES_RESOURCES: &str = "# Resources Guide

- Read `resource://soul2d/document/state` for the current Rust revision, format, runtime values and Motion3 preview.
- Read `resource://soul2d/document/statistics` for the rendered node count, mask references and the maximum offscreen depth.
- Runtime values use native Parameter IDs with scalars for CMO3, or numeric UUID strings with vectors for INX. `motion3` is null when inactive.
- For `live2d.cmo3`, use Live2D authoring tools; numeric node UUID endpoints describe INX models.
- For `live2d.can3`, read `resource://soul2d/document/animation-source` for the active stored keys, including modern and legacy-colon PartOpacity keys. The five key operations select a unique curveId across parameterCurves, modern partOpacityCurves, legacyPartOpacityCurves and underscorePartOpacityCurves. For underscore-map channels, read the raw mapKey and pass it as optional partOpacityMapKey; a duplicate curveId requires that exact key. Supplied selectors never fall back. Legacy and underscore curve creation and reordering are unsupported. Individual curve deletion accepts the same exact optional partOpacityMapKey selector and removes its owned map entry, optional member and attribute; shared/nested storage and outside references are refused. Parent track/scene deletion also removes exact owned mapped Part definitions; optional mapped members and inline unshared inheritance are supported, while unowned map/list entries, nested shared IDs and outside references are refused. Underscore playback binds exact Part GUIDs in an explicitly attached CMO3, keyed by scene/track/mapKey; empty PartOpacity curves produce no write and multiple populated writers for one Part are refused. Read underscorePartBindings and unboundUnderscorePartCurves to distinguish matched and unapplied channels. Raw map, attribute and source identities remain independent. Use `Live2DCommand_AnimationKeySet` with the current document revision to edit one existing anchor value, `live2d_animation_handle_set` and `live2d_animation_curve_type_set` to shape a curve, and `live2d_animation_scene_set` or `live2d_animation_scene_add` to rename, retime or add a scene (these four have no `Live2DCommand_*` name). Without an attached CMO3, runtime `values` are empty and `motion3` is null. Use an explicit model attachment for bounded playback; inspect nativePlayback.active poseSignals and partOpacities in the snapshot. This does not establish Cubism playback equivalence.
- Broad discovery: read `resource://soul2d/resources/find?selector=*`
- Narrow discovery: use `resource://soul2d/resources/find?selector=...`
- Read one item: use `resource://soul2d/resources/{uuid}`
- Selector syntax: read `resource://soul2d/guides/selectors`
- Find endpoint usage: read `resource://soul2d/guides/find`
";

const GUIDES_SELECTORS: &str = "# Selectors Guide

Used by `resource://soul2d/resources/find?selector=...`

Basics:
- `*` any resource
- `Node`, `Part`, `Parameter`, `Binding`, `Group`
- `.name` match by name
- `#123` match by UUID
- `[name=\"Eye\"]` attribute match
- `A > B` child combinator
- `A B` descendant combinator
- `A, B` union

Recommended first query:
- `resource://soul2d/resources/find?selector=*`
";

const GUIDES_FIND: &str = "# Find Guide

Endpoint: `resource://soul2d/resources/find?selector=...`

Recommended first query:
- `resource://soul2d/resources/find?selector=*`

Examples:
- all nodes: `resource://soul2d/resources/find?selector=Node`
- direct child parts: `resource://soul2d/resources/find?selector=Node%20%3E%20Part`
- part named Eye: `resource://soul2d/resources/find?selector=Part.%22Eye%22`

Next step:
- follow each item's `uri` with `resources/read`
";

const RES_FIND_PROMPT: &str = "Resource Endpoint: resources/find
Purpose: Hierarchical exploration ONLY. Use selector to locate resource instances and their UUIDs. For reading content, use resources/{uuid}. Returns Basics + Children tree.

Recommended first step:
- Start broad discovery with resource://soul2d/resources/find?selector=*

Selector syntax guide:
- See resource: resource://soul2d/guides/selectors

Workflow guide:
- See resource: resource://soul2d/guides/resources

Input fields:
- selector (string): soul2d.core.selector query

Examples:
1) List all nodes (basic info)
   resource://soul2d/resources/find?selector=Node
2) By name (Part named \"Eye\")
   resource://soul2d/resources/find?selector=Part.%22Eye%22
3) Direct children Parts of any Node
   resource://soul2d/resources/find?selector=Node%20%3E%20Part
4) Active bindings of selected node
   resource://soul2d/resources/find?selector=Binding%3Aactive

MCP command binding input:
- Do not pass Binding pseudo-UUIDs to tools. For commands such as RemoveBinding, pass context.parameters[0] plus context.bindings=[{target:<Node-or-Parameter UUID>, name:<binding name>}].

Binding value read endpoint:
- resource://soul2d/bindings/get?parameter=<parameter UUID>&target=<target UUID>&name=<binding name>

Official read endpoint:
- resource://soul2d/resources/{uuid} (see the prompt resources/get)
";

const RESOURCE_PROMPT: &str = "Reading one resource
Read a node or a parameter with the MCP method resources/read and the URI resource://soul2d/resources/{uuid}. A node \
returns Basics + State + Geometry + Links; a parameter returns Basics. There is no resources/get method or tool.

Example:
- resources/read with {\"uri\": \"resource://soul2d/resources/123456\"}

A client that only uses tools calls node_get or parameter_get with {\"id\": 123456}.

Binding values use a descriptor instead of a UUID:
- resource://soul2d/bindings/get?parameter=<parameter UUID>&target=<target UUID>&name=<binding name>

UUIDs come from resource://soul2d/resources/find?selector=*, nodes_list or parameters_list.
";

const SELECTOR_GUIDE: &str = "Selector Syntax (soul2d.core.selector)

Used by:
- resource://soul2d/resources/find?selector=...

Recommended discovery query:
- resource://soul2d/resources/find?selector=*

Overview:
- Pattern: [TypeId|*] [ .name | #UUID ] [ [attr=value] ] [ :pseudo(args) ] [ combinators ]
- Combinators: A > B (child), A B (descendant), A, B (union)

Types:
- Common: Root, Node, Part, Parameter, Binding, Group, * (any)

Basic selectors:
- .name              → match by name (string). Use quotes for spaces or non-ASCII.
- #UUID              → match by numeric UUID (decimal).
- [name=\"...\"]     → attribute equals (string).
- [uuid=123]         → attribute equals (numeric).

Quoting & escaping:
- Use double quotes for names with spaces: Part.\"Left Eye\"
- Escape quotes with \\\": Part.\\\"\"Quoted\"\\\"

Pseudoclasses (examples):
- Binding:active     → bindings on the currently armed parameter.

Tool input:
- Binding resources are for inspection. MCP tools identify bindings as {target:<UUID>, name:<binding name>} under context.bindings, together with context.parameters[0].

Binding value read:
- Use the Binding item's URI: resource://soul2d/bindings/get?parameter=<parameter UUID>&target=<target UUID>&name=<binding name>

Combinator examples:
- Node > Part        → direct Part children of any Node.
- Node Part          → any descendant Part under any Node.
- Node, Part         → all Nodes and Parts.

Result shape:
- resources/find returns a tree under 'items'.
- Each returned node includes 'uri' so clients can follow up with resources/read.
- Child combinators and descendant queries preserve hierarchy in the returned tree.

Advanced examples:
- Part.#123          → Part with UUID 123.
- Part[name=\"Eye\"] → Part whose name is \"Eye\".
- Binding:active     → only active bindings for the armed parameter.

Tips:
- Start with selector=* when you need the broad current resource tree.
- Prefer #UUID for precise targeting.
- Build lists with resources/find, then fetch details by UUID.
";

const RESOURCES_GUIDE: &str = "Resources vs Tools (Official Policy)

Policy:
- Exploration: Use resources/find (hierarchical traversal only).
- Reading:    Use resources/{uuid} (official endpoint) to fetch content.
- Listing:    'resources/list' returns currently readable resource instance URIs for the active puppet.
- Tools:      Use Tool commands only to mutate app state or perform actions.

URIs:
- resource://soul2d/resources/find?selector=... (exploration)
- resource://soul2d/resources/{uuid} (read one resource instance)
- resource://soul2d/bindings/get?parameter=...&target=...&name=... (read one binding value grid)
- resources/list (list current resource instances)

Prompt links:
- resource://soul2d/guides/find describes the exploration endpoint and recommends selector=* for first-pass discovery.
- resource://soul2d/guides/selectors describes selector syntax and returned tree shape.
- resource://soul2d/guides/resources describes the overall exploration/read workflow.

Typical flow:
1) Start broad discovery with resources/find?selector=*.
2) Narrow with more specific selectors as needed.
3) Read details via resources/{uuid}.
4) Read binding values via bindings/get descriptor URIs when needed.
5) Optionally call Tools to modify.

Notes:
- In soul2d, direct resource entries are rebuilt when a puppet is loaded so that 'resources/list' reflects current instances.
- 'resources/templates/list' lists parameterized read definitions such as resources/{uuid}.
- See also: 'selectors/guide' and 'tools/guide'.";

const TOOLS_GUIDE: &str = "Tools Input & Context

Role:
- Tools are action endpoints. They may change the document, the preview, the editor window or files.
- Use nodes_list, parameters_list, resources/find and resources/{uuid} for discovery and reading.

Arguments:
- A tool takes exactly the arguments of its inputSchema. Another one is refused with invalid_argument before anything \
runs, and the error lists the allowed names. null for an optional argument is the same as leaving it out.
- UUIDs are decimal numbers. Read them; they cannot be guessed.
- A tool never acts on the selection of the editor: name its targets.
- expectedRevision refuses the call when the document changed since you read that revision.

Two spellings:
- snake_case tools (node_rename) take their targets directly, as id or nodes. Prefer them.
- D command names (NodeCommand_SetNodeName, Inspector_Apply_*) stay for older clients. Those that declare context take \
their targets from it: context.nodes and context.parameters are lists of UUIDs.

Examples (arguments):
- node_rename: {\"id\": 123, \"name\": \"Eye\", \"expectedRevision\": 7}
- node_visibility_set: {\"nodes\": [123, 456], \"enabled\": false}
- value_set: {\"id\": 789, \"value\": [-0.5, 0]}
- NodeCommand_CopyNode: {\"context\": {\"nodes\": [123, 456]}}
";

const EDIT_VERIFY: &str = "Change a document and make sure of the result

1. Read. history_summary gives the revision. nodes_list and parameters_list give the UUIDs; node_get and parameter_get \
one record. render shows the picture.
2. Find the tool. tool_search with the words of the task, then tool_describe for its arguments.
3. Act. Pass expectedRevision. One call is one undo step; edit_batch makes many edits one step.
4. Check. Read the record again, or render the same bounds as before and compare. For a parameter, set it with values_set \
and render at its ends and in the middle. A reply that says a call succeeded does not show that the picture is right.
5. Correct or undo. undo takes the last step back. On revision_conflict read again and decide again: somebody else edited.
6. Save. save writes the file. Nothing else does.

Previews (values_set, animation_seek) never change the document, and values_reset ends them.
";

const PERFORM_AVATAR: &str = "Perform an avatar live

1. studio_start with models, the paths of one or two saved .inx or .inp files. Without models it takes the open document, \
which has to be saved. If the answer is starting, call studio_status until connected is true.
2. studio_status names what this model can do: gestures, expressions, clips, outfits and the grants a person gave. Use \
only those names.
3. Perform. studio_pose holds gaze, head and body for a time and then lets go. studio_motion plays one movement. \
studio_say plays a WAV that you made, with the mouth following. studio_play shows an expression, a clip, an outfit or a \
prop. Everything but an expression, an outfit or a looping clip ends by itself.
4. Look. studio_picture with after, the id of your command, shows what the audience sees.
5. Wait with studio_wait instead of polling. Queue with start: {after: id}.
6. studio_record writes a take. studio_broadcast makes the avatar public: only when you were asked to, and only after a \
person granted it.
7. studio_stop ends your movement and speech at once, and always works. studio_quit ends the show for everybody.

A person at the desk can pause you, mute you or send the avatar away. Do not undo that.
";

/// The title of a tool: what it does, then to what. `TITLES` has those that the rule makes a poor one of.
pub(crate) fn title(tool: &str) -> String {
    if let Some((_, title)) = TITLES.iter().find(|(name, _)| *name == tool) {
        return (*title).to_owned();
    }
    let mut words: Vec<&str> = tool.split('_').collect();
    // The verb is the last one in the name, or stands before what it acts on.
    if let Some(verb) = words.iter().rposition(|word| VERBS.contains(word)) {
        words[..=verb].rotate_right(1);
    }
    let words: Vec<&str> = words.into_iter()
        .map(|word| SPELLINGS.iter().find(|(plain, _)| *plain == word).map_or(word, |(_, spelling)| *spelling)).collect();
    let text = words.join(" ");
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// Describes every argument in `schema` that says nothing about itself, also inside objects and lists. `tools` are the
/// names of the tool, its own first; `path` is where in the arguments `schema` stands.
pub(crate) fn describe(tools: &[&str], schema: &mut Value, path: &str) {
    let Some(schema) = schema.as_object_mut() else { return };
    for (key, property) in schema.get_mut("properties").and_then(Value::as_object_mut).into_iter().flatten() {
        let path = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
        describe(tools, property, &path);
        if property.get("description").is_none() {
            if let (Some(text), Some(property)) = (argument(tools, &path), property.as_object_mut()) {
                property.insert("description".into(), json!(text));
            }
        }
    }
    for key in ["items", "additionalProperties"] {
        if let Some(inner) = schema.get_mut(key) {
            describe(tools, inner, path);
        }
    }
    for key in ["anyOf", "oneOf"] {
        for branch in schema.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
            describe(tools, branch, path);
        }
    }
}

fn argument(tools: &[&str], path: &str) -> Option<&'static str> {
    let names = |pattern: &str| pattern.split(' ').any(|name| match name.split_once('*') {
        Some((start, end)) => tools.iter().any(|tool| tool.starts_with(start) && tool.ends_with(end)),
        None => tools.contains(&name),
    });
    ARGUMENTS.iter().find(|(pattern, key, _)| *key == path && names(pattern)).map(|(_, _, text)| *text)
}

const VERBS: &[&str] = &[
    "accept", "add", "advance", "analyze", "answer", "apply", "attach", "bake", "bind", "build", "call", "cancel",
    "cleanup", "clear", "collect", "compose", "continue", "control", "convert", "copy", "create", "cut", "define",
    "delete", "describe", "discard", "drag", "duplicate", "edit", "evaluate", "export", "extend", "find", "fit",
    "flip", "generate", "get", "goto", "import", "insert", "inspect", "keep", "link", "list", "load", "merge",
    "mirror", "move", "open", "pack", "paste", "pick", "play", "preview", "probe", "propose", "quit", "read",
    "rebleed", "recognize", "redo", "reflect", "regenerate", "relink", "remove", "rename", "render", "repair",
    "reparent", "replace", "reset", "restore", "sample", "save", "search", "seek", "select", "send", "set",
    "shutdown", "solve", "stabilize", "start", "step", "stop", "swap", "sync", "synthesize", "toggle", "transform",
    "undo", "unlink", "update", "validate", "wait",
];

const SPELLINGS: &[(&str, &str)] = &[
    ("2d", "2D"), ("3d", "3D"), ("artpath", "ArtPath"), ("authoring", "source"), ("automesh", "automatic mesh"),
    ("cdi3", "CDI3"), ("csv", "CSV"), ("cv", "mask"), ("extdata", "extension data"), ("gif", "GIF"),
    ("gltf", "glTF"), ("gpu", "GPU"), ("id", "ID"), ("ids", "IDs"), ("ik", "IK"), ("inp", "INP"), ("inx", "INX"),
    ("kra", "Krita"), ("live2d", "Live2D"), ("mmd", "MMD"), ("model3", "Model3"), ("motion3", "Motion3"),
    ("motionsync", "lip sync"), ("ops", "operations"), ("physics3", "Physics3"), ("png", "PNG"), ("psd", "PSD"),
    ("trs", "transform"), ("userdata3", "UserData3"), ("z", "depth"),
];

const TITLES: &[(&str, &str)] = &[
    ("animation_blink_parameters_set", "Set blinking parameters"),
    ("animation_bookmark_parameters", "List parameters of a node for a bookmark"),
    ("animation_form_key", "Key a form edit"),
    ("animation_form_time", "Set form timing"),
    ("animation_frame_step", "Set stepped animation"),
    ("animation_freeze_set", "Freeze animation lanes"),
    ("animation_image_sequence", "Add image sequence"),
    ("animation_image_time", "Set image sequence timing"),
    ("animation_key_add_all", "Key all parameters"),
    ("animation_key_delete_all", "Remove all keys on a frame"),
    ("animation_motionsync_bake", "Bake lip sync"),
    ("animation_motionsync_cancel", "Cancel lip sync analysis"),
    ("animation_motionsync_start", "Start lip sync analysis"),
    ("animation_motionsync_status", "Get lip sync status"),
    ("animation_onion", "Draw onion skin"),
    ("animation_playlist_seek", "Preview animation playlist"),
    ("animation_record_start", "Start animation recording"),
    ("animation_record_status", "Get recording status"),
    ("animation_record_stop", "Stop animation recording"),
    ("animation_seek", "Preview animation frame"),
    ("animation_shy_set", "Mark lanes shy"),
    ("animation_take_import", "Import Studio take"),
    ("animation_template_list", "List animation templates"),
    ("animation_trajectory", "Trace vertex paths"),
    ("atlas_build", "Plan texture atlas"),
    ("atlas_pack", "Pack rectangles"),
    ("automesh_preset_list", "List automatic mesh presets"),
    ("binding_copy_to", "Copy binding to another node"),
    ("binding_keypoint", "Edit binding key"),
    ("binding_multi_edit", "Edit many binding keys"),
    ("binding_swap_with", "Swap bindings of two nodes"),
    ("bounds", "Get model bounds"),
    ("cv_analyze", "Analyze mask"),
    ("default_form_lock_set", "Lock default forms"),
    ("deform_continue", "Finish pending deform"),
    ("deform_edit", "Deform mesh key"),
    ("deformer_accept_recognition", "Create recognized deformers"),
    ("deformer_apply_to_children", "Apply deformer to its children"),
    ("deformer_bezier_controls", "Get Bezier controls of deformer"),
    ("deformer_bezier_warp", "Warp deformer with Bezier controls"),
    ("deformer_create_rotation", "Create rotation deformer"),
    ("deformer_extend_grid", "Extend deformer grid"),
    ("deformer_generate_face_turn", "Generate face turn"),
    ("deformer_generate_humanoid", "Generate body deformers"),
    ("deformer_generate_sway", "Generate sway"),
    ("deformer_path_insert", "Insert path control point"),
    ("deformer_recognition_read", "Read recognized deformers"),
    ("deformer_recognize", "Recognize parts for deformers"),
    ("depth_clear", "Clear depths"),
    ("depth_draw_auto_bind", "Bind depth layers by name"),
    ("depth_draw_diagnostics", "Check depth layers"),
    ("depth_draw_display", "Set depth view options"),
    ("depth_draw_fit_z", "Fit depth layer to a gap"),
    ("depth_import_psd_plan", "Plan PSD depth import"),
    ("depth_list", "List depths"),
    ("depth_ops_add", "Add depth operation"),
    ("depth_ops_move", "Move depth operation"),
    ("depth_ops_remove", "Remove depth operation"),
    ("depth_ops_update", "Replace depth operation"),
    ("depth_render", "Draw depth map"),
    ("depth_set", "Set depths"),
    ("edit_batch", "Run several edits as one"),
    ("editor_about_set", "Show About window"),
    ("editor_address_dialog", "Show address in editor"),
    ("editor_armed_set", "Choose edited parameter"),
    ("editor_autosave_list", "List automatic backups in the editor"),
    ("editor_camera_sync", "Synchronize editor views"),
    ("editor_coding_agent_new_session", "Start new coding agent session"),
    ("editor_coding_agent_read", "Read coding agent conversation"),
    ("editor_coding_agent_send", "Send prompt to coding agent"),
    ("editor_coding_agent_set", "Turn coding agent on or off"),
    ("editor_command_browser_run_copy", "Run Copy from command browser"),
    ("editor_command_browser_run_edit", "Run edit command from command browser"),
    ("editor_command_browser_run_new", "Run New from command browser"),
    ("editor_command_browser_run_save", "Run Save from command browser"),
    ("editor_command_browser_run_view", "Run view command from command browser"),
    ("editor_command_browser_set", "Show command browser"),
    ("editor_dialog_answer", "Answer editor dialog"),
    ("editor_draft_resolve", "Resolve editor draft"),
    ("editor_flip_pairing_save", "Save flip pairs"),
    ("editor_live2d_forms_discard", "Discard editor Live2D form input"),
    ("editor_live2d_objects_discard", "Discard editor Live2D object input"),
    ("editor_motion3_discard", "Discard editor Motion3 input"),
    ("editor_onion_set", "Show onion skin in editor"),
    ("editor_recovery_list", "List recovery snapshots in the editor"),
    ("editor_solo_set", "Show only the selection"),
    ("editor_state", "Read editor state"),
    ("editor_texture_viewer_load", "Load texture viewer"),
    ("editor_texture_viewer_set", "Show texture viewer"),
    ("editor_welcome_set", "Show Welcome window"),
    ("evaluate", "Evaluate model"),
    ("export", "Export INP bytes"),
    ("export_collect", "Collect document files"),
    ("export_video_cancel", "Cancel video export"),
    ("export_video_command", "Show video export command"),
    ("export_video_probe", "Test video encoders"),
    ("export_video_probe_status", "Get video encoder test"),
    ("export_video_start", "Start video export"),
    ("export_video_status", "Get video export status"),
    ("history_goto", "Go to history state"),
    ("history_summary", "List undo history"),
    ("illustration_providers", "List illustration providers"),
    ("image_process", "Process image"),
    ("live2d_animation_bindings", "Match Live2D animation with model"),
    ("live2d_animation_list", "List Live2D animation scenes"),
    ("live2d_authoring_inspect", "Inspect Live2D file"),
    ("live2d_authoring_linear_weights", "Compute Live2D keyform weights"),
    ("live2d_authoring_morph_forms", "Compute Live2D blend shapes"),
    ("live2d_authoring_primary_forms", "Compute Live2D keyforms"),
    ("live2d_authoring_read", "Read Live2D model source"),
    ("live2d_brush_replace_image", "Replace Live2D brush image"),
    ("live2d_convert_inx", "Convert Live2D to INX"),
    ("live2d_delete", "Delete Live2D object"),
    ("live2d_duplicate", "Duplicate Live2D object"),
    ("live2d_expression_list", "List Live2D expressions"),
    ("live2d_form_path_deform", "Bend Live2D form along a path"),
    ("live2d_form_reflect_motion", "Mirror Live2D form"),
    ("live2d_physics3_edit", "Edit Live2D physics"),
    ("live2d_physics3_preset_list", "List Live2D physics presets"),
    ("live2d_physics3_read", "Read Live2D physics"),
    ("live2d_pose_step", "Step Live2D pose"),
    ("live2d_rename", "Rename Live2D object"),
    ("live2d_reparent", "Move Live2D object to another Part"),
    ("live2d_set_id", "Set ID of Live2D object"),
    ("live2d_source_set", "Set Live2D object settings"),
    ("merge_kra_apply", "Merge Krita layers"),
    ("merge_kra_plan", "Plan Krita merge"),
    ("merge_psd_apply", "Merge PSD layers"),
    ("merge_psd_plan", "Plan PSD merge"),
    ("mesh_edit", "Edit mesh vertices"),
    ("mesh_import_gltf", "Import glTF meshes"),
    ("mesh_select", "Select mesh vertices"),
    ("model_statistics", "Count model nodes"),
    ("motion3_bindings", "List Motion3 bindings"),
    ("motion3_list", "List Motion3 motions"),
    ("motion3_pose", "Evaluate Motion3 pose"),
    ("motion3_pose_switch", "Key Motion3 pose switch"),
    ("motion3_sample", "Sample Motion3 curves"),
    ("motion3_seek", "Preview Motion3"),
    ("new", "New document"),
    ("node_enabled_set", "Show or hide node"),
    ("node_enabled_toggle", "Toggle node visibility"),
    ("node_lock_set", "Lock or unlock nodes"),
    ("node_mask_edit", "Edit node masks"),
    ("node_visibility_set", "Show or hide nodes"),
    ("object_export_csv", "Export names as CSV"),
    ("object_find", "Find objects by name"),
    ("object_import_csv", "Import names from CSV"),
    ("object_replace_name", "Replace text in names"),
    ("open", "Open document"),
    ("parameter_convert_to_2d", "Convert parameter to 2D"),
    ("parameter_create_mouth", "Create mouth parameter"),
    ("parameter_create_standard", "Create standard parameters"),
    ("parameter_duplicate_flip", "Duplicate parameter mirrored"),
    ("parameter_mirrored_autofill", "Fill parameter keys by mirroring"),
    ("parameter_set_all_defaults", "Set defaults of all parameters"),
    ("parameter_split", "Split parameter"),
    ("parameters", "Get raw parameters"),
    ("part_clear_weld", "Unweld Parts"),
    ("part_set_weld", "Weld Parts"),
    ("physics_preset_list", "List physics presets"),
    ("physics_step", "Step physics"),
    ("portrait_generate", "Generate character from portrait"),
    ("puppet_meta_set", "Set model metadata"),
    ("random_pose_seek", "Preview random pose"),
    ("recovery_list", "List recovery snapshots"),
    ("redo", "Redo"),
    ("render", "Render picture"),
    ("render_packet", "Build render packet"),
    ("rig_apply_deform", "Apply rig deform"),
    ("rig_apply_mmd_pose", "Apply MMD pose"),
    ("rig_bake_mmd_motion", "Bake MMD motion"),
    ("rig_drag_bone", "Move rig bone"),
    ("rig_fit_human", "Fit rig to body"),
    ("rig_gpu_offsets", "Compare GPU rig offsets"),
    ("rig_import_gltf", "Import glTF skeleton"),
    ("rig_overlay", "Get rig overlay"),
    ("rig_preview_deform", "Preview rig deform"),
    ("rig_solve_ik", "Solve rig IK"),
    ("save", "Save document"),
    ("scene_ambient_set", "Set scene light"),
    ("scene_evaluate", "Evaluate scene transforms"),
    ("scene_geometry", "Get drawn geometry"),
    ("scene_overlap", "Find overlapping triangles"),
    ("scene_pick", "Find what is at a point"),
    ("sketch_snapshot", "Keep pose as guide image"),
    ("snapshot", "Get whole document"),
    ("split_apply", "Create split Parts"),
    ("split_close", "Close split draft"),
    ("split_components", "List split islands"),
    ("split_mask_inspect", "Inspect split mask"),
    ("split_open", "Open picture to split"),
    ("split_overlay", "Draw split overlay"),
    ("split_part_order", "Order split parts"),
    ("split_plan", "Get split plan"),
    ("split_propose", "Propose split"),
    ("tool_call", "Run a tool"),
    ("tool_describe", "Describe tools"),
    ("tool_generate_fake_layer_names", "Set layer names from node names"),
    ("tool_import_session_data", "Import session bindings"),
    ("tool_premultiply_textures", "Premultiply textures"),
    ("tool_rebleed_textures", "Bleed texture edges"),
    ("tool_regenerate_node_ids", "Renumber nodes"),
    ("tool_repair", "Repair document"),
    ("tool_search", "Search tools"),
    ("undo", "Undo"),
    ("value_set", "Set parameter value"),
    ("values_reset", "Reset parameter values"),
    ("values_set", "Set parameter values"),
    ("node_transform", "Move or transform node"),
    ("view_add", "Add view"),
    ("view_list", "List views"),
    ("view_screenshot", "Save picture of model"),
    ("view_sync_set", "Synchronize views"),
    ("wait_for_change", "Wait for change"),
];

/// What an argument means and in which unit, for the arguments whose definition does not say: the tools (`x_*` for a
/// whole family), the argument (`list.key` inside an object or a list of them) and the text. The first match counts.
const ARGUMENTS: &[(&str, &str, &str)] = &[
    ("Inspector_Apply_Translation*", "value",
        "New position on this axis in the parent's coordinates, in canvas units."),
    ("Inspector_Apply_Rotation*", "value", "New angle about this axis in radians."),
    ("Inspector_Apply_Scale*", "value", "New size factor on this axis. 1 keeps the size, a negative one mirrors."),
    ("Inspector_Apply_ZSort", "value", "New drawing order. A smaller number is nearer to the viewer."),
    ("Inspector_Apply_*", "value",
        "New value of the setting that the command is named after: a number, true or false, a name, or a list of \
        numbers."),
    ("*", "expectedRevision",
        "The revision you last read. Another one is a revision_conflict."),
    ("*", "reply",
        "full gives the whole result."),
    ("*", "discardUnsaved",
        "true gives up unsaved changes. Without it the call is refused while there are any."),
    ("split_apply split_part_set split_propose", "draftRevision",
        "Revision of the split draft that you last read, in the reply of the split_* tools."),
    ("new", "model", "A whole INX model to install in place of the empty one, as snapshot returns it."),
    ("open", "as",
        "Path that the document takes over instead of its own, as when a backup is opened. It then counts as \
        modified."),
    ("open", "untitled", "true opens the file as a document without a path, which counts as modified."),
    ("save", "mark_saved", "false writes a copy and leaves the document modified. Default true."),
    ("save", "path", "File to write, as an absolute path. It becomes the file of the document."),
    ("open import_* merge_inp merge_kra_* motion3_import live2d_expression_import live2d_*_attach \
        live2d_runtime_inspect rig_import_gltf mesh_import_gltf rig_apply_mmd_pose rig_bake_mmd_motion \
        model_template_apply depth_import_psd depth_import_psd_plan tool_import_session_data split_open \
        depth_draw_load_png depth_draw_manifest_set", "path",
        "File or folder to read, as an absolute path on the computer of this host."),
    ("merge_psd_*", "path", "PSD file to read. Default: the one that the document is linked to."),
    ("texture_set", "path", "PNG, TGA or JPEG to read. Give path or png_base64."),
    ("animation_audio_add animation_motionsync_start", "path", "RIFF/WAVE file on the computer of this host."),
    ("animation_image_add", "path",
        "PNG, TGA or baseline JPEG on the computer of this host. The clip keeps a link to it."),
    ("split_mask_inspect", "path", "8-bit grayscale PNG of the size of the split source, white where the part is."),
    ("portrait_generate", "path", "PNG portrait to build the model from."),
    ("live2d_brush_replace_image", "path", "PNG of the same size as the image it replaces."),
    ("live2d_form_path_deform", "path",
        "Points [x, y] of the open path as it runs over the form now, in the coordinates of the form."),
    ("deform_edit", "path", "Points [x, y] of the path as it runs over the mesh now, in the units of space."),
    ("live2d_convert_inx", "path",
        "INX file to write, which must not exist. Without it only the loss report is returned."),
    ("object_import_csv", "path", "CSV file to read. Give path or csv."),
    ("editor_dialog_answer", "path", "File for the answer accept to a file dialog, as an absolute path."),
    ("live2d_animation_bindings", "path",
        "CAN3 file whose channels are matched to modelPath. Default: the open one."),
    ("live2d_authoring_* live2d_animation_read", "path", "CMO3 or CAN3 file to read. Default: the open document."),
    ("live2d_*_export", "path", "JSON file to write, which must not exist. Without it the JSON is only returned."),
    ("motion3_export", "path", "Motion3 file to write, which must not exist."),
    ("export_frames", "path", "File to write, ending in .png or .tga. Frame N goes to <stem>-N.<ext> beside it."),
    ("*", "path", "File to write, as an absolute path on the computer of this host."),
    ("*", "overwrite", "true replaces what already has that name. Default false: the call is refused."),
    ("*", "dryRun", "true returns the report and changes nothing."),
    ("*", "lossy", "true accepts the losses that the report lists. Without it nothing is written."),
    ("*", "acknowledgeRights",
        "true when the user agreed to the rights that the file states. Only the user may decide this."),
    ("mesh_import_gltf rig_import_gltf", "unitsPerSourceUnit",
        "Canvas units for one unit (a metre) of the file, for example 1000."),
    ("export_gltf", "unitsPerMetre", "Canvas units for one metre of the file, for example 1000."),
    ("node_create", "_suffix", "Text added to the parent's name to make the new name, when name is not given."),
    ("node_insert", "_suffix", "Text added to the name of the node below to make the new name."),
    ("node_create", "name", "Name of the new node. Default: one made from the class."),
    ("node_create", "className",
        "Type of the new nodes: Node, Composite, MeshGroup, DynamicComposite, Camera, Mask, PathDeformer, \
        GridDeformer, DepthRigRoot, DepthBone or SimplePhysics."),
    ("node_insert", "className",
        "Type of the new parent: Node, MeshGroup, DynamicComposite, Composite, PathDeformer or GridDeformer."),
    ("node_create", "parents", "UUIDs of the parents. Each gets one new child. Default: the root."),
    ("node_create", "parent", "UUID of the one parent, in place of parents."),
    ("node_create", "boneId", "DepthBone only: name of the bone in the standard skeleton, such as Head."),
    ("node_create rig_set_rest", "restHead",
        "Where the bone starts at rest, [x, y, z] in its own coordinates, in canvas units."),
    ("node_create rig_set_rest", "restTail",
        "Where the bone ends at rest, [x, y, z] in its own coordinates, in canvas units."),
    ("node_create rig_set_rest", "restRoll", "Turn of the resting bone about its own axis, in radians."),
    ("node_convert", "toType",
        "Type to convert to. A Node becomes a MeshGroup, DynamicComposite or GridDeformer, a DynamicComposite a \
        MeshGroup, Node, Part or Composite, a MeshGroup a DynamicComposite, Node or GridDeformer, a Composite a \
        DynamicComposite or Node, a GridDeformer a MeshGroup or Node."),
    ("node_convert", "className", "Same as toType, and read first."),
    ("node_move node_paste", "newParent", "Same as parent, and read when parent is absent."),
    ("node_move node_paste", "index", "Position among the children of the parent, from 0. Default: the end."),
    ("node_lock_set", "locked", "true locks, false unlocks. Default: the opposite of the first node's state."),
    ("node_visibility_set", "enabled", "true shows, false hides. Default: the opposite of the first node's state."),
    ("node_lock_set node_visibility_set", "recursive",
        "true includes every node below the listed ones. Default false."),
    ("node_lock_set node_visibility_set", "siblings",
        "true takes every child of the same parent with each listed node. Default false."),
    ("node_enabled_set node_enabled_toggle", "enabled", "true draws the node and those below it, false hides them."),
    ("node_rename parameter_rename live2d_rename", "name", "New name."),
    ("node_transform", "component",
        "The one number that value sets, in place of translation, rotation, scale and zsort."),
    ("node_transform", "value",
        "New number for component: canvas units, radians, a factor for scale, or the drawing order."),
    ("node_transform", "translation",
        "Position [x, y, z] in the parent's coordinates, in canvas units. A larger y is lower."),
    ("node_transform", "rotation", "Angles [x, y, z] in radians. The last one turns the picture."),
    ("node_transform", "scale", "Factors [x, y]. 1 keeps the size, a negative one mirrors."),
    ("node_transform", "zsort", "Drawing order among overlapping nodes. A smaller number is nearer to the viewer."),
    ("node_property_set deformer_set", "property", "Property to set. Each belongs to certain node types."),
    ("node_property_set", "value",
        "New value in the type of the property: a number, true or false, a name, or a list of numbers. Colours are \
        [r, g, b] from 0 to 1."),
    ("deformer_set", "value",
        "New value: true or false for Dynamic, TranslateChildren and PhysicsEnabled, Spline or Bezier for \
        CurveType, else a number."),
    ("node_mask_edit", "action", "add or remove a mask, mode to change its mode, or move to reorder it."),
    ("node_mask_edit", "source", "UUID of the node whose shape masks. Not needed for the actions that take index."),
    ("node_mask_edit", "mode", "Mask shows only what is inside the source, DodgeMask only what is outside."),
    ("node_mask_edit", "index", "Position in the list of masks to move the source to, from 0."),
    ("object_find", "text", "Part of a name to look for."),
    ("object_find", "types",
        "Only objects of these types, such as Part, Node, GridDeformer or Parameter. Default: every type."),
    ("object_replace_name", "ids", "UUIDs of the nodes, parameters and parameter groups to rename."),
    ("object_replace_name", "find", "Text to replace. Upper and lower case count."),
    ("object_replace_name", "replace", "Text to put in its place. An empty one removes it."),
    ("object_import_csv", "csv", "The CSV text itself. Give path or csv."),
    ("puppet_meta_set", "property",
        "name, artist, rigger, contact, licenseURL, copyright, reference, preservePixels, pixelsPerMeter or \
        gravity."),
    ("puppet_meta_set", "value",
        "New value: text, true or false for preservePixels, a number for pixelsPerMeter and gravity (metres per \
        second squared)."),
    ("extdata_get extdata_set", "key",
        "Name of the payload in the extension section, such as com.inochi2d.creator.FlipConfig."),
    ("extdata_set", "base64", "The bytes to store as base64, or null to remove the payload."),
    ("parameter_create*", "name", "Name of the new parameter."),
    ("parameter_duplicate parameter_split", "name", "Name of the copy. Default: one made from the old name."),
    ("parameter_group_create", "name", "Name of the new group."),
    ("parameter_create", "dimensions", "1 for a slider, 2 for a field with X and Y."),
    ("ParamCommand_*", "min", "Smallest value, on both axes of a 2D parameter."),
    ("ParamCommand_*", "max", "Largest value, on both axes of a 2D parameter."),
    ("parameter_create parameter_set_axes", "min", "Smallest value [x, y]. A 1D parameter only uses x."),
    ("parameter_create parameter_set_axes", "max", "Largest value [x, y]. A 1D parameter only uses x."),
    ("parameter_set_axes", "axis_points",
        "Key positions of each axis as fractions of its range, from 0 to 1 and rising: [[0, 0.5, 1], [0]]."),
    ("parameter_set_defaults", "value",
        "New starting position [x, y] in the parameter's units. Default: its current value."),
    ("value_set", "value", "New value [x, y] in the parameter's units. A 1D parameter takes [x, 0]."),
    ("parameter_set_repeat", "repeat", "true joins the ends of the range into a loop, false opens it."),
    ("parameter_flip parameter_link", "axis", "Axis of this parameter: 0 is X, 1 is Y. Default 0."),
    ("parameter_mirror", "axis", "Axis whose offsets change sign: 0 horizontal, 1 vertical."),
    ("parameter_mirrored_autofill", "direction", "The half to fill: 1 low X, 2 high X, 3 high Y, 4 low Y."),
    ("parameter_link parameter_unlink", "target", "UUID of the parameter that is driven."),
    ("parameter_link parameter_unlink", "target_axis", "Axis of the driven parameter: 0 is X, 1 is Y. Default 0."),
    ("parameter_move", "group", "UUID of the group to move into, or null for the top level."),
    ("parameter_move", "index", "Position in the list, from 0. Default: the end."),
    ("parameter_paste", "flip", "true pastes the mirror image onto the flip-pair partners. Default false."),
    ("parameter_group_create", "members", "UUIDs of the parameters to move into the group."),
    ("parameter_group_set_color", "color", "Colour [r, g, b], each from 0 to 1."),
    ("parameter_create_standard", "all",
        "true also creates the parameters that only some models need. Default false."),
    ("parameter_split", "nodes", "UUIDs of the nodes whose bindings move to the new parameter."),
    ("binding_*", "parameter", "UUID of the parameter."),
    ("binding_set_deform", "values",
        "Offsets dx, dy for each vertex in a row, in the node's own units: two numbers for each vertex."),
    ("binding_set_trs", "translation", "Offset [x, y] that the key adds to the position, in canvas units."),
    ("binding_set_trs", "translation_z", "Offset that the key adds to the depth, in canvas units."),
    ("binding_set_trs", "rotation_degrees", "Turn in the picture that the key adds, in degrees."),
    ("binding_set_trs", "scale", "Factors [x, y] that the key multiplies the scale with. 1 changes nothing."),
    ("binding_copy_to binding_swap_with", "target", "UUID of the other node."),
    ("binding_copy_to binding_remove binding_set_interpolation binding_swap_with", "bindings",
        "The bindings to act on."),
    ("binding_set_interpolation", "mode",
        "How values change between keys: Nearest jumps, Linear goes straight, Cubic curves."),
    ("binding_keypoint", "action",
        "What to do with the key. mirror and flip change its own shape, set_from_mirror takes it from the opposite \
        key."),
    ("binding_*", "bindings", "The bindings to act on. Default: every binding of the parameter."),
    ("binding_*", "bindings.node", "UUID of the bound node."),
    ("binding_*", "bindings.param_name",
        "What is bound: deform, transform.t.x, transform.r.z, transform.s.x, opacity, zSort, tint.r and so on, as \
        parameter_get lists them."),
    ("binding_paste live2d_form_paste", "ratio",
        "How far to go from the present shape to the copied one: 0 not at all, 1 fully. Default 1."),
    ("binding_paste", "invert", "Mirror the copied key while it is pasted."),
    ("binding_paste", "invert.axis", "Direction of the mirror line."),
    ("binding_paste", "invert.origin",
        "Where the mirror line is: its x if vertical, its y if horizontal. Default: the middle of the node."),
    ("binding_multi_edit", "channel", "The value that the edited bindings drive."),
    ("binding_multi_edit", "value", "One number, or a colour [r, g, b] from 0 to 1 for tint and screenTint."),
    ("binding_multi_edit", "method",
        "overwrite sets value (default), add adds it, multiply and screen blend a colour with it."),
    ("binding_multi_edit", "parameters", "UUIDs of the parameters whose keys change. Default: all."),
    ("binding_weight_limits_set", "node", "UUID of the node whose deform binding is limited."),
    ("binding_weight_limits_set", "limits",
        "One limit for each parameter that restrains the blend shape. The smallest weight counts. An empty list \
        removes them."),
    ("binding_weight_limits_set", "limits.parameter", "UUID of the restraining parameter. Its first axis counts."),
    ("binding_weight_limits_set", "limits.points",
        "Pairs [value, weight] with rising values. The weight is from 0 to 1."),
    ("random_pose_seek", "parameters", "UUIDs of the parameters that move. Default: the ones of the pattern."),
    ("random_pose_seek", "pattern",
        "B moves every parameter, A the head, eyes, body and mouth, Posing is B with quiet eyes, mouth and breath. \
        Default B."),
    ("random_pose_seek", "seed", "Any whole number. The same seed and time give the same pose. Default 0."),
    ("random_pose_seek", "time", "Seconds since the start of the movement."),
    ("automesh_generate automesh_preset_save", "algorithm",
        "grid lays a lattice, contour follows the outline with rings, optimum adapts to the shape, skeleton \
        follows the middle of thin shapes."),
    ("automesh_*", "mask_threshold",
        "Alpha from 1 to 200 above which a pixel belongs to the picture. Default 15, for optimum 1."),
    ("automesh_generate", "x_segments", "grid only: columns, 2 to 20. Default 2."),
    ("automesh_generate", "y_segments", "grid only: rows, 2 to 20. Default 2."),
    ("automesh_generate", "margin",
        "grid only: space around the picture as a fraction of its size, 0 to 1. Default 0.1."),
    ("automesh_generate", "scale_x",
        "grid only: places of the columns instead of x_segments, at least two, each -1 to 2. 0 is the left edge, 1 \
        the right one."),
    ("automesh_generate", "scale_y",
        "grid only: places of the rows instead of y_segments, at least two, each -1 to 2. 0 is the top edge, 1 the \
        bottom one."),
    ("automesh_*", "sampling_step", "contour only: pixels between points along the outline, 1 to 200. Default 32."),
    ("automesh_*", "min_distance",
        "Least distance of two vertices in pixels, 1 to 200. Default 16 for contour, 10 for optimum."),
    ("automesh_*", "max_distance",
        "contour only: largest distance of two vertices in pixels, up to 200. A negative one means twice \
        sampling_step, the default."),
    ("automesh_*", "scales",
        "Size of each ring of vertices, 0 to 2. 1 is the outline, 0 the middle. Default 1, 1.1, 0.9, 0.7, 0.4, \
        0.2, 0.1 for contour and 0.5, 0 for optimum."),
    ("automesh_*", "large_threshold",
        "optimum only: length of a part in pixels from which it counts as large, 50 to 2000. Default 400."),
    ("automesh_*", "length_threshold",
        "optimum only: length in pixels from which a thin part gets a middle line, 20 to 2000. Default 100."),
    ("automesh_*", "ratio_threshold",
        "optimum only: width divided by length below which a part counts as thin, 0.01 to 1. Default 0.2."),
    ("automesh_*", "sharp_expand",
        "optimum only: how far the outline goes beyond a sharp edge, as a fraction of the size, 0 to 0.2. Default \
        0.01."),
    ("automesh_*", "unsharp_expand",
        "optimum only: how far the outline goes beyond a soft edge, as a fraction of the size, 0 to 0.5. Default \
        0.05."),
    ("automesh_*", "unsharp_contract",
        "optimum only: how far the inner ring stays inside a soft edge, as a fraction of the size, 0 to 0.5. \
        Default 0.05."),
    ("automesh_*", "div_per_part",
        "optimum only: pieces that the outline of a part is cut into, 4 to 64. Default 12."),
    ("automesh_generate", "target_point_count", "skeleton only: points along the middle line, 2 to 128. Default 10."),
    ("automesh_generate", "preset",
        "Name of a built-in or saved preset for contour or optimum. Fields of the call replace its fields."),
    ("automesh_preset_save", "preset", "Built-in preset that the fields start from."),
    ("automesh_preset_* physics_preset_*", "name", "Name of the preset, 1 to 64 characters."),
    ("mesh_edit", "edits", "The edits in order. The tool description lists each op with its fields."),
    ("mesh_edit", "mirror",
        "Repeat each edit mirrored: horizontal and vertical are true or false, origin is the centre [x, y], \
        default [0, 0]."),
    ("deform_edit", "mirror",
        "Repeat the move mirrored: horizontal and vertical are true or false, origin is the centre [x, y], default \
        [0, 0]."),
    ("mesh_edit deform_edit", "zoom",
        "Zoom of the view in screen points per canvas unit, above 0. It sizes the radius in which a point is \
        found. Default 1."),
    ("mesh_edit", "autoConnect", "true joins each added vertex to the one added before. Default false."),
    ("mesh_paste", "reflect", "none (default), horizontal, vertical or both."),
    ("mesh_select", "rect", "Two corners [x0, y0, x1, y1] in the units of space."),
    ("mesh_select deform_edit", "lasso", "Corners [x, y] of the outline around the vertices, in the units of space."),
    ("mesh_select", "mode", "replace (default), add, remove or toggle the found vertices in current."),
    ("mesh_select", "current", "Vertex numbers, from 0, that are selected so far."),
    ("mesh_select", "parameter", "UUID of a parameter: select over the shape at its key instead of the rest shape."),
    ("mesh_mirror", "node", "UUID of the Part, PathDeformer or GridDeformer."),
    ("mesh_mirror", "axis", "x mirrors left and right, y up and down, both does both."),
    ("mesh_mirror", "origin", "Point [x, y] on the mirror line, in the node's own coordinates."),
    ("mesh_mirror", "vertices", "Numbers, from 0, of the vertices to mirror. A GridDeformer needs all of them."),
    ("deform_edit", "parameter", "UUID of the parameter whose key is edited."),
    ("deform_edit", "tool",
        "translate, reset, brush, inflate, path_deform, warp, perspective, bezier_translate or bezier_rotate. Each \
        reads its own arguments."),
    ("deform_edit", "delta", "Move [dx, dy] for translate and bezier_translate, in the units of space."),
    ("deform_edit", "brush",
        "kind (circle, double_threshold, rectangle or line) and its sizes in the node's units: radius, \
        innerRadius, width, height. angle is in radians."),
    ("deform_edit", "stroke", "Points [x, y] that the brush passes, in the units of space."),
    ("deform_edit", "flow",
        "true weighs the vertices again at each point of the stroke, false once where it starts. Default false."),
    ("deform_edit", "snapAxis", "true keeps the move horizontal or vertical. Default false."),
    ("deform_edit", "samples", "Touches of the inflate brush, in order."),
    ("deform_edit", "samples.center", "Middle [x, y] of the brush, in the units of space."),
    ("deform_edit", "samples.amount", "Strength: above 0 spreads the vertices, below 0 gathers them."),
    ("deform_edit", "target", "New places of the points of path, one [x, y] for each."),
    ("deform_edit live2d_form_path_deform", "resolution",
        "Samples for each piece of the path. Default 40. More follow a tight curve better."),
    ("deform_edit", "grid", "The lattice that warp lays over the vertices."),
    ("deform_edit", "grid.columns", "Cells across."),
    ("deform_edit", "grid.rows", "Cells down."),
    ("deform_edit", "grid.points",
        "New places [x, y] of the lattice points, row by row from the top left: (columns + 1) x (rows + 1)."),
    ("deform_edit", "corners",
        "New places [x, y] of the top left, top right, bottom left and bottom right corner for perspective."),
    ("deform_edit", "selected", "Numbers, from 0, of the vertices to work on. Give selected, rect or lasso."),
    ("deform_edit", "rect", "Work on the vertices between two corners [x0, y0, x1, y1], in the units of space."),
    ("deform_edit", "index", "Number of the control point, from 0, for bezier_translate and bezier_rotate."),
    ("deform_edit", "locked", "Number of the control point, from 0, that bezier_rotate turns about."),
    ("deform_edit", "from", "Point [x, y] where the turn of bezier_rotate starts."),
    ("deform_edit", "to", "Point [x, y] where the turn of bezier_rotate ends."),
    ("part_set_weld part_clear_weld", "part", "UUID of the first Part."),
    ("part_set_weld part_clear_weld", "target", "UUID of the second Part."),
    ("part_set_weld", "indices",
        "For each vertex of part the number, from 0, of the target vertex it is joined to, or -1."),
    ("part_set_weld", "weight", "Which side gives way, 0 to 1: 0.5 (default) meets in the middle."),
    ("deformer_accept_recognition", "assignments",
        "The reviewed names, one for each mesh. Leave a mesh out to leave it alone."),
    ("deformer_accept_recognition", "assignments.node", "UUID of the mesh."),
    ("deformer_accept_recognition", "assignments.name", "One of the choices that deformer_recognize returned."),
    ("deformer_accept_recognition", "reviewed", "true: a person looked at the assignments."),
    ("deformer_accept_recognition", "rename", "true gives each mesh its assigned name. Default false."),
    ("deformer_accept_recognition", "controls", "true also makes the face turn and the hair sway. Default false."),
    ("deformer_accept_recognition deformer_generate_humanoid", "parent",
        "UUID of the node that gets the grids. Default: the closest shared parent."),
    ("deformer_accept_recognition deformer_generate_humanoid", "margin",
        "Space around the meshes as a fraction of the larger side, 0 to 1. Default 0.05."),
    ("deformer_accept_recognition deformer_generate_humanoid", "divisions",
        "Cells of each grid along each side, 1 to 16. Default 4."),
    ("deformer_generate_humanoid", "roles",
        "Role name to the UUIDs of the meshes in it, for example {\"Face\": [12, 13]}. The description lists the \
        roles."),
    ("deformer_accept_recognition deformer_recognize split_propose", "provider",
        "The built-in local provider. No other exists."),
    ("deformer_recognize split_propose", "layout", "bust when the picture ends at the chest, full for a whole body."),
    ("deformer_recognize", "useNames", "false judges by shape and place only. Default true."),
    ("deformer_create_rotation", "name", "Name of the new deformer."),
    ("deformer_create_rotation", "pivot", "Centre of the turn [x, y] in canvas units."),
    ("deformer_create_rotation", "angle", "Turn at rest in radians. Default 0."),
    ("deformer_create_rotation", "handleLength",
        "Length of the handle that the editor draws, in canvas units above 0. Default 100."),
    ("deformer_create_rotation", "parent", "UUID of the parent. Default: the root."),
    ("deformer_create_rotation", "children",
        "UUIDs of the nodes that move into the deformer. They stay where they are drawn."),
    ("deformer_define_grid", "axisX",
        "Places of the columns in the node's own units, at least two, rising or falling."),
    ("deformer_define_grid", "axisY", "Places of the rows in the node's own units, at least two, rising or falling."),
    ("deformer_define_mesh", "vertices", "x, y for each vertex in a row, in the node's own units."),
    ("deformer_define_mesh", "origin", "Centre [x, y] of the mesh in the node's own units. Default [0, 0]."),
    ("deformer_define_vertices", "vertices",
        "x, y for each control point in a row, in the node's own units. A GridDeformer goes row by row."),
    ("deformer_bezier_controls deformer_bezier_warp", "parameter",
        "UUID of the parameter whose key is read or written."),
    ("deformer_generate_*", "parameter", "UUID of the 1D parameter that drives the movement."),
    ("deformer_bezier_controls deformer_bezier_warp", "divisions",
        "Bezier patches [columns, rows], each 1 to 16."),
    ("deformer_bezier_warp", "controls",
        "Points [x, y] of the lattice as deformer_bezier_controls returned them, moved as wanted."),
    ("deformer_generate_face_turn", "axis", "x turns left and right, y up and down."),
    ("deformer_generate_face_turn", "amount",
        "How far the middle moves as a fraction of half the grid, from 0 to below 0.5. Default 0.3."),
    ("deformer_generate_face_turn deformer_generate_sway", "flip", "true swaps the two directions. Default false."),
    ("deformer_generate_face_turn deformer_generate_sway", "replaceKeys",
        "true gives the parameter keys at its minimum, default and maximum. Default false: other keys are refused."),
    ("deformer_generate_sway", "fulcrum", "The edge that stays still. Default top."),
    ("deformer_generate_sway", "horizontal",
        "How far the free edge swings to each side, in grid units. Default 15 % of the grid's length."),
    ("deformer_generate_sway", "vertical",
        "How far the free edge lifts toward the still one, in grid units. Below 0 it droops. Default 0."),
    ("deformer_generate_sway", "softness",
        "How much the swing gathers at the free edge: 0 is even, larger is more. Default 1."),
    ("deformer_generate_sway", "zoom",
        "How much the free edge widens, as a fraction of its distance from the middle line. Default 0."),
    ("depth_* DepthMapCommand_*", "index", "Position in the list of operations, from 0."),
    ("depth_ops_move", "fromIndex", "Present position of the operation, from 0."),
    ("depth_ops_move", "toIndex", "New position of the operation, from 0."),
    ("depth_ops_*", "operation.type", "Kind of the operation. It decides the other fields."),
    ("depth_ops_* depth_edit_apply", "operations.type", "Kind of the operation. It decides the other fields."),
    ("depth_ops_set depth_edit_apply", "operations", "The whole list, which replaces the saved one."),
    ("depth_set depth_edit_apply", "depths",
        "One number for each vertex, row by row for a grid, in canvas units. A larger depth is nearer to the \
        viewer."),
    ("depth_edit_apply", "directEdits",
        "true writes depths and drops the saved operations. Default false: operations is saved and baked."),
    ("depth_import_psd*", "depthScale", "Factor for every depth that is read. Default 1."),
    ("depth_draw_layer_update depth_import_psd*", "alphaThreshold",
        "Alpha from 0 to 1 below which a pixel has no depth. Default 0.01."),
    ("depth_draw_layer_update depth_import_psd*", "backDepth", "Depth of a black pixel. Default -1."),
    ("depth_draw_layer_update depth_import_psd*", "frontDepth", "Depth of a white pixel. Default 1."),
    ("depth_draw_layer_update depth_import_psd*", "invert", "true swaps black and white. Default false."),
    ("depth_draw_layer_update depth_import_psd*", "channel",
        "Which colour of a pixel is its depth. Default AverageRGB."),
    ("depth_draw_layer_update depth_import_psd*", "convolution",
        "How the pixels around a vertex are combined. Default Gaussian3x3. The Custom ones use customRadius."),
    ("depth_draw_layer_update depth_import_psd*", "customRadius",
        "Radius of a Custom convolution in pixels, 1 to 64. Default 3."),
    ("depth_draw_auto_bind depth_import_psd*", "matchDirectGridName",
        "true also matches a layer to the deformer of the same name. Default true."),
    ("depth_import_psd*", "missingPolicy",
        "What a vertex without a depth pixel gets. Default KeepExisting. SkipGrid leaves the whole grid alone."),
    ("depth_import_psd*", "disabledGrids", "UUIDs of the grids to leave alone."),
    ("depth_import_psd*", "layers", "Settings of single layers. A layer that is not listed is matched by its name."),
    ("depth_import_psd*", "layers.layerPath", "Path of the layer in the PSD, as the plan lists it."),
    ("depth_import_psd*", "layers.enabled", "false leaves the layer out. Default true."),
    ("depth_import_psd*", "layers.visible", "Take the layer as visible or hidden. Default: as in the PSD."),
    ("depth_import_psd*", "layers.depthEnabled",
        "false keeps the layer's coverage and ignores its depth. Default true."),
    ("depth_import_psd*", "layers.invert", "true swaps black and white in this layer. Default false."),
    ("depth_import_psd*", "layers.depthScale", "Factor for the depths of this layer. Default 1."),
    ("depth_import_psd*", "layers.depthOffset", "Number added to the depths of this layer. Default 0."),
    ("depth_draw_layer_update", "xyOffset", "Move [x, y] of the layer in document pixels. Default [0, 0]."),
    ("depth_draw_layer_update", "xyScale", "Size factors [x, y] of the layer. Default [1, 1]."),
    ("depth_draw_layer_update", "zScale", "Factor for the depths of the layer. Default 1."),
    ("depth_draw_layer_update", "zOffset", "Number added to the depths of the layer. Default 0."),
    ("depth_draw_layer_update", "visible", "Show the layer in the depth view."),
    ("depth_draw_layer_update depth_draw_binding_update", "enabled", "true uses the layer when depths are composed."),
    ("depth_draw_*", "layer", "Id of the depth layer, as depth_draw_manifest_get lists it."),
    ("depth_draw_load_png", "id", "Id for the layer. Default: one made from the file name."),
    ("depth_draw_binding_update", "order", "Place in the order of composing. A smaller number comes first."),
    ("depth_draw_binding_update", "mergePolicy", "How this layer joins the ones before it. Default Frontmost."),
    ("depth_draw_binding_update", "useNormalLayerAlpha",
        "true takes the coverage from the colour picture of the target. Default true."),
    ("depth_draw_binding_update", "coverageThreshold",
        "Coverage from 0 to 1 below which a vertex gets nothing from the layer. Default 0.01."),
    ("depth_draw_binding_update depth_draw_apply", "target", "UUID of the GridDeformer or PathDeformer."),
    ("depth_draw_*", "target", "UUID of the GridDeformer or PathDeformer. Default: the selected one."),
    ("depth_draw_cleanup", "kind", "gap_fill closes holes inside the layer, contour_repair rebuilds its edge."),
    ("depth_draw_cleanup", "rules",
        "gap_fill only: rectangles {x, y, w, h} in pixels with lift, the step in grey from 0 to 255 that counts as \
        a gap, and radius in pixels."),
    ("depth_draw_cleanup", "thickness", "contour_repair only: width of the edge in pixels, 1 to 64. Default 2."),
    ("depth_draw_display", "showNormalImage", "Show the colour picture under the depths."),
    ("depth_draw_display", "showRawDepth", "Show the depth pixels as they are."),
    ("depth_draw_display", "showCoverage", "Show where the layers have pixels."),
    ("depth_draw_display", "showComposite", "Show the depths composed from all layers."),
    ("depth_draw_display", "showLayerPlanes", "Show each layer as a plane in space."),
    ("depth_draw_display", "showDepthRanges", "Show the depth range of each layer."),
    ("depth_draw_display", "showMissingVertices", "Mark the vertices that no layer covers."),
    ("depth_draw_display", "showWinningLayer", "Colour each vertex by the layer it takes its depth from."),
    ("depth_draw_display", "useGpuPreview", "Draw the preview on the graphics card."),
    ("depth_draw_export_png", "dir", "Folder to write to, as an absolute path."),
    ("depth_draw_export_png", "manifest", "File name of the manifest in dir."),
    ("depth_draw_manifest_set", "manifest",
        "The manifest as an object or as JSON text, or null to clear the session. Give manifest or path."),
    ("depth_draw_fit_z", "gap",
        "Where the layer is put: between its neighbours (adjacent, default), at the range of the target, between \
        two layers, or between two values."),
    ("depth_draw_fit_z", "back", "Far end of the gap for gap values, as a depth."),
    ("depth_draw_fit_z", "front", "Near end of the gap for gap values, as a depth."),
    ("depth_draw_fit_z", "backLayer", "Id of the layer behind the gap, for gap layers."),
    ("depth_draw_fit_z", "frontLayer", "Id of the layer before the gap, for gap layers."),
    ("depth_draw_fit_z", "margin", "Depth left free at each end of the gap. Default 0."),
    ("depth_draw_fit_z", "apply", "false only reports the fit. Default true."),
    ("depth_draw_select", "point", "Select the topmost layer at this point [x, y], in document pixels."),
    ("depth_draw_select", "clear", "true selects nothing."),
    ("rig_* mesh_import_gltf DepthBoneCommand_*", "root", "UUID of the DepthRigRoot."),
    ("rig_* DepthBoneCommand_*", "bone", "UUID of the DepthBone."),
    ("rig_solve_ik", "target", "Point [x, y, z] to reach, in the coordinates of the rig, in canvas units."),
    ("rig_solve_ik", "endEffector", "UUID of the DepthBone whose end reaches for the target."),
    ("rig_* DepthBoneCommand_*", "target", "UUID of the bound GridDeformer, PathDeformer or Part."),
    ("rig_add_skeleton DepthBoneCommand_*", "scale", "Size of the skeleton. 1 is the standard size. Default 1."),
    ("rig_drag_bone", "translation", "New position [x, y, z] in the parent's coordinates, in canvas units."),
    ("rig_drag_bone", "rotation", "New angles [x, y, z] in radians."),
    ("rig_drag_bone", "scale", "New factors [x, y]."),
    ("rig_drag_bone", "zsort", "New drawing order. A smaller number is nearer to the viewer."),
    ("rig_drag_bone", "component",
        "The one number that value sets: translationX, rotationZ and so on, in place of translation and rotation."),
    ("rig_drag_bone", "value", "New number for component: canvas units or radians."),
    ("rig_mirror", "bones", "UUIDs of the DepthBones. Each needs all bones below it in the list."),
    ("rig_mirror", "axis", "Only x, which swaps left and right."),
    ("rig_overlay", "selected", "UUID of a DepthBone to mark as selected."),
    ("rig_pick_bone", "point", "Point [x, y, z] in the coordinates of the rig, in canvas units."),
    ("rig_pick_bone", "radius", "Largest distance from the point in canvas units."),
    ("rig_set_influence_rule DepthBoneCommand_*", "rule",
        "maxInfluences (1 or more, default 4), radiusScale (default 1), minimumRadius (canvas units, default 1), \
        falloff (gaussian or linear) and multipliersByBoneUuid (UUID to factor). An absent field takes its \
        default."),
    ("rig_set_source_settings DepthBoneCommand_*", "settings",
        "weight (0 or more, default 1), depthOffset (default 0), depthScale (0.01 or more, default 1) and rotation \
        (radians, default 0)."),
    ("rig_set_vertex_weights", "weights",
        "One {bone, values} for each source bone: values has a weight from 0 to 1 for each vertex of the target. \
        The weights of a vertex sum to 1."),
    ("rig_*", "targets", "UUIDs of the bound nodes to work on. Default: all of the rig."),
    ("rig_apply_deform", "values", "Pose to use, as parameter UUID to [x, y]. Default: the current values."),
    ("rig_preview_deform", "values", "Pose to use, as parameter UUID to [x, y]. Default: the current values."),
    ("rig_* DepthBoneCommand_*", "parameter", "UUID of the parameter that drives the rig."),
    ("rig_apply_mmd_pose", "frame",
        "Frame to read, from 0, 30 for each second. A .vmd file needs it, a .vpd file refuses it."),
    ("rig_bake_mmd_motion", "frames",
        "Frames of the motion to read, 30 for each second and rising. Each goes to one key of the parameter."),
    ("rig_bake_mmd_motion", "axis", "Axis of the parameter that the motion runs along: 0 is X, 1 is Y. Default 0."),
    ("rig_bake_mmd_motion", "other", "Key number on the other axis of a 2D parameter, from 0. Default 0."),
    ("rig_bake_mmd_motion", "animation", "Name of an animation to make from the motion."),
    ("rig_bake_mmd_motion", "morphs", "MMD morph name to the parameter it drives. Needs animation."),
    ("rig_bake_mmd_motion", "morphs.parameter", "UUID of the parameter."),
    ("rig_bake_mmd_motion", "morphs.axis", "Axis of the parameter: 0 is X, 1 is Y. Default 0."),
    ("rig_bake_mmd_motion", "morphs.range",
        "Parameter values [at 0, at 1] for the weight of the morph. Default: the whole range."),
    ("rig_apply_mmd_pose rig_bake_mmd_motion", "boneTable",
        "MMD bone name to the bone of the rig it moves, such as Head, or null to ignore the bone."),
    ("rig_apply_mmd_pose rig_bake_mmd_motion", "storeBoneTable",
        "true keeps boneTable with the document. Default false."),
    ("rig_apply_mmd_pose rig_bake_mmd_motion", "translationScale",
        "Canvas units for one MMD unit. Default: from the size of the rig."),
    ("physics_set physics_preset_save", "node", "UUID of the SimplePhysics node."),
    ("physics_set", "nodes", "UUIDs of several SimplePhysics nodes. Give node or nodes."),
    ("physics_set", "param", "UUID of the parameter that the physics drives, or null for none."),
    ("physics_set", "preset", "Name of a saved preset. Settings of the call replace its settings."),
    ("physics_set physics_preset_save", "model_type", "Pendulum has a fixed length, SpringPendulum stretches."),
    ("physics_set physics_preset_save", "map_mode",
        "How the pendulum becomes the X and Y of the parameter: AngleLength, XY, LengthAngle or YX."),
    ("physics_set physics_preset_save", "gravity", "Factor for the gravity of the document. Default 1."),
    ("physics_set physics_preset_save", "length", "Length of the pendulum in canvas units. Default 100."),
    ("physics_set physics_preset_save", "frequency",
        "Swings for each second, in hertz. Usual 0.01 to 30. Default 1."),
    ("physics_set physics_preset_save", "angle_damping",
        "How fast the swing dies: 0 never, larger sooner. Usual 0 to 5. Default 0.5."),
    ("physics_set physics_preset_save", "length_damping",
        "How fast the stretching dies: 0 never, larger sooner. Usual 0 to 5. Default 0.5."),
    ("physics_set physics_preset_save", "output_scale",
        "Factors [x, y] for what reaches the parameter. Default [1, 1]."),
    ("physics_set", "output_scale_x", "Factor for what reaches the X of the parameter. Default 1."),
    ("physics_set", "output_scale_y", "Factor for what reaches the Y of the parameter. Default 1."),
    ("physics_set physics_preset_save", "local_only", "true ignores movement of the nodes above. Default false."),
    ("motion3_fade_set", "curve", "Number of the curve, from 0. Default: the whole motion."),
    ("motion3_point_set", "curve", "Number of the curve, from 0."),
    ("motion3_point_set", "point", "Number of the point on the curve, from 0."),
    ("motion3_point_set", "time", "New time of the point in seconds."),
    ("motion3_point_set", "value", "New value of the point, in the parameter's units."),
    ("Motion3Command_SetPoint", "curve", "Number of the curve, from 0."),
    ("Motion3Command_SetPoint", "point", "Number of the point on the curve, from 0."),
    ("Motion3Command_SetPoint", "changes", "time in seconds, value in the parameter's units, or both."),
    ("motion3_fade_set", "fadeIn", "Seconds to fade in, or null to remove the setting."),
    ("motion3_fade_set", "fadeOut", "Seconds to fade out, or null to remove the setting."),
    ("motion3_bind", "bindings", "The whole list of bindings. An empty one removes them all."),
    ("motion3_bind", "bindings.id", "Parameter ID in the motion, such as ParamAngleX."),
    ("motion3_bind", "bindings.parameter", "UUID of the parameter it drives."),
    ("motion3_bind", "bindings.axis", "Axis of the parameter: 0 is X, 1 is Y."),
    ("motion3_pose_switch", "part", "ID of the Part to show."),
    ("motion3_*", "time", "Seconds from the start of the motion."),
    ("motion3_import", "name", "Name to give the motion."),
    ("motion3_* Motion3Command_*", "name", "Name of the imported motion."),
    ("motion3_export", "runtimeModel", "A .model3.json or .moc3 that must have every ID of the motion."),
    ("motion3_seek live2d_expression_apply", "fades", "true applies the fade times. Default false."),
    ("motion3_advance live2d_animation_advance", "dt", "Seconds to go on by."),
    ("motion3_advance live2d_animation_advance", "loop", "true starts again at the end, false stops there."),
    ("animation_*", "entries", "What plays, one after another."),
    ("animation_playlist_set", "entries.animation", "Name of the animation. Give animation or group."),
    ("animation_playlist_set", "entries.group", "Name of the scene group. Give animation or group."),
    ("animation_playlist_*", "name", "Name of the playlist."),
    ("animation_playlist_seek", "time", "Seconds from the start of the playlist."),
    ("animation_scene_group_*", "name", "Name of the scene group."),
    ("animation_scene_group_set", "scenes", "The animations that play at once, applied in this order."),
    ("animation_scene_group_set", "scenes.animation", "Name of the animation."),
    ("animation_scene_group_set", "scenes.type",
        "overwrite (default) moves toward the animation's value, add adds to the value so far."),
    ("animation_scene_group_set", "scenes.weight", "Strength in percent. Default 100."),
    ("animation_create animation_take_import", "name", "Name of the new animation."),
    ("animation_rename", "name", "Present name of the animation."),
    ("animation_rename", "new_name", "New name of the animation."),
    ("animation_*", "name", "Name of the INX animation."),
    ("animation_set", "length", "Length in frames."),
    ("animation_set", "timestep",
        "Seconds for each frame, above 0 and at most 60. 0.0166667 is 60 frames for each second."),
    ("animation_set", "leadIn", "Frame where the loop begins, or -1 for the start."),
    ("animation_set", "leadOut", "Frame where the loop ends, or -1 for the end."),
    ("animation_set", "additive", "true adds the values to those of the pose, false replaces them."),
    ("animation_set", "animationWeight", "Strength of the whole animation. 1 is full, the default."),
    ("animation_set", "loopEditing", "true makes the editor treat the first and last frame as neighbours."),
    ("animation_advance", "dt", "Seconds to go on by."),
    ("physics_step", "dt", "Seconds to simulate."),
    ("live2d_physics_step live2d_pose_step", "dt", "Seconds to simulate."),
    ("animation_advance", "loop", "true starts again at the end, false stops there. Default true."),
    ("animation_advance animation_seek live2d_animation_seek", "compact",
        "true leaves out everything but the revision, the values and the preview state."),
    ("animation_form_delete", "frame", "Only the form edits on this frame, from 0. Default: all frames."),
    ("animation_form_*", "frame", "Frame of the form edit, from 0."),
    ("animation_audio_*", "frame", "Frame of the animation where the sound starts, from 0. Default 0."),
    ("animation_controller_move", "frame", "Frame that gets the keys, from 0."),
    ("animation_controller_read", "frame", "Frame to look at, from 0."),
    ("animation_controller_*", "frame", "Frame of the pose that counts, from 0. Default 0."),
    ("animation_freeze_set", "frame", "Frame at which frozen lanes stand still, or null to end the freeze."),
    ("animation_marker_* animation_blink_*", "frame", "Frame of the marker or key, from 0."),
    ("animation_record_start", "frame", "Frame where the recording starts, from 0. Default 0."),
    ("animation_template_apply", "frame", "Frame where the first key of the template goes, from 0."),
    ("animation_*", "frame", "Frame of the animation, counted from 0."),
    ("animation_template_save", "from", "First frame, from 0."),
    ("animation_controller_bake animation_physics_bake animation_motionsync_bake animation_trajectory", "from",
        "First frame, from 0. Default: the start."),
    ("animation_template_save", "to", "Last frame, included."),
    ("animation_controller_bake animation_physics_bake animation_motionsync_bake animation_trajectory", "to",
        "Last frame, included. Default: the end."),
    ("animation_bookmark_copy", "to", "Names of the animations that get the labels. Default: every other one."),
    ("animation_marker_set", "to", "Frame to move the marker to."),
    ("animation_image_set", "to", "New position in the list of images, from 0."),
    ("animation_audio_delete animation_audio_set", "index", "Position in the list of audio tracks, from 0."),
    ("animation_bookmark_delete", "index", "Position in the list of labels, from 0. Default: every label."),
    ("animation_bookmark_set", "index", "Position of the label to replace, from 0. Default: add a new one."),
    ("animation_image_sequence", "index", "Position of the sequence to reload in the list of images, from 0."),
    ("animation_image_*", "index", "Position in the list of images, from 0."),
    ("animation_key_* animation_lane_*", "parameter", "UUID of the parameter."),
    ("animation_key_* animation_lane_*", "axis", "Axis of the parameter: 0 is X, 1 is Y."),
    ("animation_key_set", "value", "Value on the frame, in the parameter's units."),
    ("animation_key_set", "tension",
        "Tension of a Bezier key, 0 to 1: 0.5 (default) goes straight, 0 starts and stops softly."),
    ("animation_key_set animation_lane_set", "interpolation",
        "How the lane goes from key to key. It counts for the whole lane."),
    ("animation_form_time animation_image_time", "interpolation",
        "How the time goes from key to key. Default Linear."),
    ("animation_lane_set", "merge_mode",
        "How the lane joins the pose: Forced (default) replaces it, Additive adds, Multiplicative multiplies, \
        Weighted blends, Passthrough takes the parameter's own mode."),
    ("animation_lane_set", "shy", "true hides the lane while the animation's shy is on."),
    ("animation_lane_set", "frozen", "true holds the lane still while the freeze is on."),
    ("animation_freeze_set", "mark", "Which lanes are frozen: all, the ones of parameters, all others, or none."),
    ("animation_shy_set", "mark",
        "Which lanes are shy: all, those without keys, the ones of parameters, all others, or none."),
    ("animation_shy_set", "active", "true hides shy lanes in the timeline, false shows them."),
    ("animation_freeze_set animation_shy_set", "parameters", "UUIDs of the parameters for mark listed or unlisted."),
    ("animation_blink_parameters_set", "parameters",
        "UUIDs of the 1D parameters that open the eyes. An empty list removes them."),
    ("animation_bookmark_set", "parameters", "UUIDs of the parameters that the label names."),
    ("animation_controller_add animation_controller_set", "parameters",
        "UUIDs of the parameters that the controller moves."),
    ("animation_key_add_all animation_key_delete_all", "parameters", "UUIDs of the parameters. Default: all."),
    ("animation_physics_bake", "parameters", "UUIDs of the driven parameters to bake. Default: all."),
    ("animation_template_save", "parameters", "UUIDs of the parameters to keep. Default: all."),
    ("animation_blink_set", "value", "How open the eyes are: 0 closed, 1 open."),
    ("animation_blink_set", "effect", "Strength of the blinking in percent."),
    ("animation_bookmark_set", "label", "Text of the label."),
    ("animation_bookmark_set", "x", "Place of the label on the canvas, in canvas units."),
    ("animation_bookmark_set", "y", "Place of the label on the canvas, in canvas units. A larger y is lower."),
    ("animation_controller_*", "controller", "Name of the controller."),
    ("animation_controller_add animation_controller_move", "x", "Place on the canvas, in canvas units."),
    ("animation_controller_add animation_controller_move", "y",
        "Place on the canvas, in canvas units. A larger y is lower."),
    ("animation_controller_add", "end",
        "End [x, y] of a direction controller, in canvas units. Without it the controller is a point."),
    ("animation_controller_set", "target", "Name of the controller to follow, or null for none."),
    ("animation_controller_set", "extend", "true lets the line reach beyond its ends. Default true."),
    ("animation_controller_set", "weight",
        "How much of the followed movement a bake keys, in percent from 0 to 100."),
    ("animation_form_delete", "node", "UUID of the node whose form edits go. Default: every node."),
    ("animation_form_key", "node", "UUID of the node with the form edit."),
    ("animation_form_delete", "mode", "Only the form edits of this mode, 1 or 2 as in animation_form_key. Default: both."),
    ("animation_form_key", "mode",
        "1 moves the node's own vertices before its parents deform them, 2 the drawn picture after everything. \
        Default 1."),
    ("animation_form_key", "space",
        "form measures delta in the units of the form edit (default), model in the picture shown."),
    ("animation_form_key", "delta", "Move [dx, dy] in canvas units."),
    ("animation_form_key", "vertices", "Numbers, from 0, of the vertices that delta moves. Default: all."),
    ("animation_form_key", "offsets", "Offset [dx, dy] of every vertex in canvas units, in place of delta."),
    ("animation_form_key", "reset", "true keys the shape without any edit."),
    ("animation_*", "keyframes", "The keys, by rising frame. null or an empty list removes the curve."),
    ("animation_*", "keyframes.frame", "Frame of the animation, from 0."),
    ("animation_form_time", "keyframes.value", "Form frame that shows there."),
    ("animation_image_time", "keyframes.value",
        "Picture that shows there, counted from the first number of the sequence, from 0."),
    ("animation_frame_step", "keyframes.value", "How many frames each pose is held from there on. 1 is smooth."),
    ("animation_*", "keyframes.tension",
        "Tension of a Bezier key, 0 to 1: 0.5 (default) goes straight, 0 starts and stops softly."),
    ("animation_frame_step", "parameterGroup",
        "UUID of the parameter group with its own stepping. Default: the whole animation."),
    ("animation_bookmark_parameters", "node", "UUID of the node."),
    ("animation_trajectory", "node", "UUID of the Part."),
    ("animation_trajectory", "vertices",
        "Numbers, from 0, of the vertices to follow. Default: every one, or a selection for a large mesh."),
    ("animation_trajectory", "step",
        "Frames from one position to the next, above 0. Default 1, or more in a long clip, for at most 2000 positions."),
    ("animation_onion", "before", "Ghosts of earlier frames. Default 2."),
    ("animation_onion", "after", "Ghosts of later frames. Default 2."),
    ("animation_onion", "step", "Frames from one ghost to the next, above 0. Default 1."),
    ("animation_onion", "opacity", "Opacity of the nearest ghosts. Default 0.3."),
    ("animation_onion", "size",
        "Longest side of the picture in pixels. Default 1024. Give size, or bounds with width and height."),
    ("animation_onion", "bounds", "Part of the canvas to draw, [left, top, right, bottom] in canvas units."),
    ("animation_onion", "width", "Width of the picture in pixels, with bounds."),
    ("animation_onion", "height", "Height of the picture in pixels, with bounds."),
    ("animation_group_*", "group", "Name of the group track."),
    ("animation_audio_set animation_image_add animation_image_set animation_image_sequence", "group",
        "Name of the group track to join. null changes nothing."),
    ("animation_group_set", "model", "true puts the model in the group, false takes it out."),
    ("animation_group_*", "x", "Move of the group to the right, in canvas units."),
    ("animation_group_*", "y", "Move of the group down, in canvas units."),
    ("animation_group_*", "scale", "Size factor of the group. 1 changes nothing."),
    ("animation_group_* animation_image_*", "opacity", "Opacity: 0 is invisible, 1 is solid."),
    ("animation_group_* animation_image_*", "hidden", "true leaves it out of the picture and of exports."),
    ("animation_group_* animation_image_* animation_marker_set", "locked",
        "true refuses edits until it is unlocked."),
    ("animation_image_*", "x", "Middle of the image on the canvas, in canvas units."),
    ("animation_image_*", "y", "Middle of the image on the canvas, in canvas units. A larger y is lower."),
    ("animation_image_*", "scale", "Canvas units for one pixel of the image."),
    ("animation_image_*", "front", "true draws the image over the model, false behind it. Default false."),
    ("animation_image_*", "guide", "true shows the image in the preview only, not in exports. Default false."),
    ("animation_image_set", "deleteMotionChannel", "Channel whose keys are all removed."),
    ("animation_image_*", "motionKey", "One key of a channel that moves the image."),
    ("animation_image_*", "motionKey.id",
        "The channel. scaleX and scaleY multiply scale. anchorX and anchorY are the turning point."),
    ("animation_image_*", "motionKey.frame", "Frame of the animation, from 0."),
    ("animation_image_*", "motionKey.value",
        "Value on the frame: canvas units for x and y, degrees for rotate, pixels for the anchor, else a factor. \
        null removes the key."),
    ("animation_image_*", "motionKey.interpolation",
        "How the channel goes from key to key. It counts for the whole channel."),
    ("animation_image_*", "motionKey.tension",
        "Tension of a Bezier key: 0.5 (default) goes straight, 0 starts and stops softly."),
    ("animation_image_sequence", "directory", "Folder with the numbered pictures, as an absolute path."),
    ("animation_image_sequence", "prefix", "File name before the number, such as walk_ for walk_001.png."),
    ("animation_audio_*", "volumeDb", "Level of the whole track in decibels. 0 leaves it as recorded."),
    ("animation_audio_*", "volumeKey", "One key of the volume curve."),
    ("animation_audio_*", "volumeKey.frame", "Frame counted from the start of the track, from 0."),
    ("animation_audio_*", "volumeKey.value", "Level in decibels. 0 leaves it as recorded."),
    ("animation_audio_*", "volumeKey.type", "LINEAR slides to the next key (default), STEP holds until it."),
    ("animation_audio_set", "deleteVolumeKey",
        "Frame, counted from the start of the track, of the volume key to remove."),
    ("animation_audio_set", "mute", "true silences the track."),
    ("animation_marker_set", "text", "The note."),
    ("animation_motionsync_start", "recognizer",
        "phonetic works for any language (default), pocketSphinx only for English."),
    ("animation_motionsync_*", "job", "Id of the job, from animation_motionsync_start."),
    ("animation_motionsync_bake", "audio_index", "Position in the list of audio tracks, from 0."),
    ("animation_motionsync_bake", "extend", "true lengthens the animation when the speech is longer. Default false."),
    ("animation_motionsync_bake", "mappings", "One entry for each parameter that the mouth moves."),
    ("animation_motionsync_bake", "mappings.parameter", "UUID of the parameter."),
    ("animation_motionsync_bake", "mappings.axis", "Axis of the parameter: 0 is X, 1 is Y."),
    ("animation_motionsync_bake", "mappings.shapes", "Value of the parameter for each mouth shape."),
    ("animation_motionsync_bake", "mappings.shapes.A", "Value for closed lips, as in m, b and p."),
    ("animation_motionsync_bake", "mappings.shapes.B", "Value for teeth together, as in s, k and ee."),
    ("animation_motionsync_bake", "mappings.shapes.C", "Value for an open mouth, as in e."),
    ("animation_motionsync_bake", "mappings.shapes.D", "Value for a wide open mouth, as in a."),
    ("animation_motionsync_bake", "mappings.shapes.E", "Value for a slightly rounded mouth, as in o."),
    ("animation_motionsync_bake", "mappings.shapes.F", "Value for puckered lips, as in u and w."),
    ("animation_motionsync_bake", "mappings.shapes.G", "Value for teeth on the lower lip, as in f and v."),
    ("animation_motionsync_bake", "mappings.shapes.H", "Value for the tongue up, as in l."),
    ("animation_motionsync_bake", "mappings.shapes.X", "Value for a mouth at rest."),
    ("animation_physics_bake", "warmup",
        "true plays the animation once before, so that the physics has settled. Default true."),
    ("animation_record_stop", "discard", "true throws the recording away. Default false."),
    ("animation_take_import", "durationMs", "Length of the take in milliseconds."),
    ("animation_take_import", "fps", "Frames for each second of the new animation."),
    ("animation_take_import", "samples", "What was recorded, by rising time."),
    ("animation_take_import", "samples.ms", "Time since the start in milliseconds."),
    ("animation_take_import", "samples.values", "Parameter UUID to its value [x, y]."),
    ("animation_template_*", "template", "Name of the template."),
    ("live2d_animation_create", "name", "Name of the project and of its first scene."),
    ("live2d_animation_scene_add live2d_animation_scene_set", "name", "Name of the scene."),
    ("live2d_animation_track_*", "name", "Name of the new track."),
    ("live2d_expression_*", "name", "Name of the imported expression."),
    ("live2d_parameter_add", "name", "Name of the parameter. Default: its ID."),
    ("live2d_physics3_preset_*", "name", "Name of the preset, 1 to 64 characters."),
    ("live2d_animation_create live2d_animation_scene_*", "fps", "Frames for each second."),
    ("live2d_animation_create live2d_animation_scene_*", "durationFrames", "Length in frames."),
    ("live2d_animation_scene_set", "loop", "Stored loop setting of the scene."),
    ("live2d_animation_scene_set", "tag", "Stored tag of the scene. An empty text clears it."),
    ("live2d_animation_*", "sceneGuid",
        "GUID of the scene, as live2d_animation_list and live2d_animation_read show it."),
    ("live2d_animation_*", "trackGuid", "GUID of the track, as live2d_animation_read shows it."),
    ("live2d_animation_*", "resourceGuid", "GUID of the linked resource, as live2d_animation_read shows it."),
    ("live2d_convert_inx live2d_model_attach", "resourceGuid",
        "GUID of the model resource of the animation, as live2d_animation_read shows it."),
    ("live2d_animation_channel_*", "curveId",
        "The channel. volume is for a Sound track, the others for an Image track."),
    ("live2d_animation_point_*", "curveId",
        "The channel of the point: xy is the position, anchor the turning point."),
    ("live2d_animation_*", "curveId", "Id of the curve in the track, as live2d_animation_read shows it."),
    ("live2d_animation_*", "partOpacityMapKey",
        "Raw key of an underscore PartOpacity channel, needed when curveId names more than one curve."),
    ("live2d_animation_point_add live2d_animation_key_add", "anchorFrame",
        "Frame of the new key. It may be below 0."),
    ("live2d_animation_*", "anchorFrame", "Frame of the key, as stored. It identifies the key."),
    ("live2d_animation_handle_set", "side", "The handle before the key or the one after it."),
    ("live2d_animation_handle_set", "frame", "New frame of the handle. It may be a fraction."),
    ("live2d_animation_handle_set", "value", "New value of the handle, in the unit of the curve."),
    ("live2d_animation_sample live2d_animation_seek", "frame", "Frame of the scene, from 0. It may be a fraction."),
    ("live2d_animation_key_*", "value",
        "Value of the key in the unit of the curve: the parameter's units, 0 to 1 for opacity, decibels for \
        volume."),
    ("live2d_animation_sound_volume_set", "value", "Level in decibels. 0 leaves the sound as recorded."),
    ("live2d_animation_curve_type_set live2d_animation_key_add", "type",
        "How the curve goes from this key to the next: STEP holds, LINEAR goes straight, SMOOTH and BEZIER follow \
        the handles."),
    ("live2d_animation_point_*", "x", "Horizontal coordinate as the file stores it."),
    ("live2d_animation_point_*", "y", "Vertical coordinate as the file stores it."),
    ("live2d_animation_point_*", "corner", "true for a sharp turn, false for a smooth one."),
    ("live2d_animation_curve_add", "parameterId",
        "ID of the parameter, such as ParamAngleX. Give parameterId or partId."),
    ("live2d_animation_curve_add", "partId",
        "ID of the Part whose opacity the curve drives. Give parameterId or partId."),
    ("live2d_animation_curve_add live2d_convert_inx", "expectedAttachmentId",
        "attachmentId of nativePlayback in the snapshot. The call is refused when another model was attached \
        since."),
    ("live2d_animation_curve_add", "modelPath",
        "CMO3 with the parameter, or the attached runtime model of a Soul2D animation project."),
    ("live2d_animation_bindings", "modelPath", "CMO3 or .model3.json to match the channels with."),
    ("live2d_animation_resource_add", "modelPath", "CMO3 or .model3.json to link, as an absolute path."),
    ("live2d_animation_sound_resource_add", "audioPath", "WAV file to link, as an absolute path."),
    ("live2d_animation_*", "imagePath", "PNG or JPEG to link, as an absolute path."),
    ("live2d_artpath_point_add", "index", "Where the point goes, from 0. The number of points means the end."),
    ("live2d_artpath_point_*", "index", "Number of the control point, from 0."),
    ("live2d_artpath_point_*", "position", "Place [x, y] in the coordinates of the form."),
    ("live2d_artpath_point_*", "startVelocity",
        "Tangent [x, y] of the curve that leaves the point, in the coordinates of the form."),
    ("live2d_artpath_point_*", "endVelocity",
        "Tangent [x, y] of the curve that arrives at the point, in the coordinates of the form."),
    ("live2d_artpath_point_*", "width", "Width of the stroke at the point, 0 or more."),
    ("live2d_artpath_point_*", "opacity", "Opacity at the point, 0 to 1."),
    ("live2d_artpath_point_*", "color", "[r, g, b] or [r, g, b, a], each from 0 to 1."),
    ("live2d_artpath_point_*", "corner", "true for a sharp turn, false for a smooth one."),
    ("live2d_authoring_*", "parameterValues",
        "Parameter ID to value, in the parameter's units. Others keep their current or default value."),
    ("live2d_authoring_*", "sourceGuid", "GUID of the one source to compute. Default: all."),
    ("live2d_* Live2DCommand_*", "sourceGuid", "GUID of the source, as live2d_authoring_read lists it."),
    ("live2d_brush_*", "guid", "GUID of the brush, as live2d_authoring_read lists it."),
    ("live2d_parameter_*", "guid", "GUID of the parameter, as live2d_authoring_read lists it."),
    ("live2d_user_data_set", "guid", "GUID of the ArtMesh, as live2d_authoring_read lists it."),
    ("live2d_* Live2DCommand_*", "guid",
        "GUID of the source, parameter or brush, as live2d_authoring_read lists it."),
    ("live2d_brush_set", "drawingCurveType",
        "SPRITE stamps the picture along the stroke, TIP_USE stretches it with its ends kept."),
    ("live2d_brush_set", "widthCoefficient", "Factor for the width of every stroke with this brush."),
    ("live2d_brush_set", "textureUvData", "Lines that divide the brush picture, as the file stores them."),
    ("live2d_brush_set", "textureUvData.up", "Upper edge of the used picture."),
    ("live2d_brush_set", "textureUvData.upInter", "Line between the upper edge and the middle."),
    ("live2d_brush_set", "textureUvData.center", "Middle line of the picture."),
    ("live2d_brush_set", "textureUvData.downInter", "Line between the middle and the lower edge."),
    ("live2d_brush_set", "textureUvData.down", "Lower edge of the used picture."),
    ("live2d_brush_set", "textureUvData.inStart", "Where the beginning of the stroke starts in the picture."),
    ("live2d_brush_set", "textureUvData.repeatStart", "Where the repeated piece starts in the picture."),
    ("live2d_brush_set", "textureUvData.repeatEnd", "Where the repeated piece ends in the picture."),
    ("live2d_brush_set", "textureUvData.outEnd", "Where the end of the stroke stops in the picture."),
    ("live2d_brush_set", "fixWidthData", "Edges whose width does not change with the stroke."),
    ("live2d_brush_set", "fixWidthData.upFixedWidth", "Stored fixed width of the upper edge."),
    ("live2d_brush_set", "fixWidthData.downFixedWidth", "Stored fixed width of the lower edge."),
    ("live2d_brush_set", "spriteData", "Settings of the stamped picture, for SPRITE."),
    ("live2d_brush_set", "spriteData.density", "Stored density of the stamps."),
    ("live2d_brush_set", "spriteData.useTextureMagnification", "Stored magnification of the picture."),
    ("live2d_brush_set", "textureInput", "The picture that the brush takes from the canvas."),
    ("live2d_brush_set", "textureInput.currentTextureInputData", "The picture in use."),
    ("live2d_brush_set", "textureInput.currentTextureInputData.optionalTransformOnCanvas",
        "Its place on the canvas: x' = m00 x + m01 y + m02, y' = m10 x + m11 y + m12."),
    ("live2d_brush_set", "textureInput.currentTextureInputData.optionalTransformOnCanvas.m00",
        "Part of x in the new x."),
    ("live2d_brush_set", "textureInput.currentTextureInputData.optionalTransformOnCanvas.m01",
        "Part of y in the new x."),
    ("live2d_brush_set", "textureInput.currentTextureInputData.optionalTransformOnCanvas.m02",
        "Move of x in canvas pixels."),
    ("live2d_brush_set", "textureInput.currentTextureInputData.optionalTransformOnCanvas.m10",
        "Part of x in the new y."),
    ("live2d_brush_set", "textureInput.currentTextureInputData.optionalTransformOnCanvas.m11",
        "Part of y in the new y."),
    ("live2d_brush_set", "textureInput.currentTextureInputData.optionalTransformOnCanvas.m12",
        "Move of y in canvas pixels."),
    ("live2d_convert_inx", "animation", "CAN3 to convert with the open CMO3, as an absolute path."),
    ("live2d_convert_inx import_model3", "combineAxes",
        "true joins two linked axes into one 2D parameter. Default true for a runtime model, false for a CMO3 or CAN3."),
    ("live2d_convert_inx import_model3", "gridSubdivisions",
        "Pieces that each span between keys is cut into. More follow the original better. Only with \
        combineAxes true. Default 2."),
    ("live2d_duplicate", "id", "ID of the copy. Default: the old ID with _copy."),
    ("live2d_parameter_add", "id", "ID of the parameter. Default: the first free one of Param, Param2 and so on."),
    ("live2d_set_id", "id", "New ID: 1 to 63 ASCII letters, digits or underscores."),
    ("live2d_parameter_add", "minimum", "Smallest value. Default -30."),
    ("live2d_parameter_add", "maximum", "Largest value. Default 30."),
    ("live2d_parameter_add", "default", "Value at rest, inside the range. Default 0."),
    ("live2d_parameter_*", "minimum", "Smallest value."),
    ("live2d_parameter_*", "maximum", "Largest value."),
    ("live2d_parameter_*", "default", "Value at rest, inside the range."),
    ("live2d_parameter_*", "repeat", "true joins the ends of the range into a loop."),
    ("live2d_parameter_set Live2DCommand_ParameterSet", "parameterId", "ID of the parameter, such as ParamAngleX."),
    ("live2d_parameter_set Live2DCommand_ParameterSet", "value", "New value in the parameter's units."),
    ("live2d_form_set_opacities", "forms", "The forms that change, one after another."),
    ("live2d_form_set_opacities", "forms.sourceGuid", "GUID of the source of the form."),
    ("live2d_form_set_opacities", "forms.formGuid", "GUID of the form."),
    ("live2d_form_set_opacities", "forms.coordinateType",
        "Coordinate type of the form, as live2d_authoring_read shows it."),
    ("live2d_form_set_opacities", "method", "overwrite sets the opacity (default), add adds to it."),
    ("live2d_form_set_opacities live2d_form_set_opacity", "opacity",
        "Opacity from 0 to 1, or the change for method add."),
    ("live2d_*", "formGuid", "GUID of the form that changes, as live2d_authoring_read lists it."),
    ("live2d_form_*", "fromFormGuid", "GUID of the form to copy from."),
    ("live2d_form_* live2d_artpath_*", "coordinateType",
        "Coordinate type of the form, as live2d_authoring_read shows it."),
    ("live2d_form_paste", "invert", "Mirror the copied shape about a line through its middle."),
    ("live2d_form_paste", "properties", "What to paste. Default: both."),
    ("live2d_form_path_deform", "target", "New places [x, y] of the points of path, one for each."),
    ("live2d_form_path_deform", "indices", "Numbers, from 0, of the vertices to move. Default: all."),
    ("live2d_form_reflect_motion", "axis", "horizontal mirrors X, vertical mirrors Y."),
    ("live2d_form_reflect_motion", "center",
        "Where the mirror line is: the middle of the space, the number in guide, or a rotation deformer."),
    ("live2d_form_reflect_motion", "guide",
        "Coordinate of the mirror line for center guide, in the coordinates of the form."),
    ("live2d_form_reflect_motion", "referenceFormGuid",
        "GUID of the form without movement. Then only the movement is mirrored, not the artwork."),
    ("live2d_form_reflect_motion", "rotationGuid", "GUID of the Rotation deformer for center rotation."),
    ("live2d_form_reflect_motion", "rotationFormGuid", "GUID of the form of that Rotation deformer."),
    ("live2d_form_set", "drawOrder", "Drawing order. A larger number is nearer to the viewer."),
    ("live2d_form_set", "multiplyColor",
        "Colour that multiplies the picture: [r, g, b] or [r, g, b, a] from 0 to 1. White changes nothing."),
    ("live2d_form_set", "screenColor",
        "Colour that lightens the picture: [r, g, b] or [r, g, b, a] from 0 to 1. Black changes nothing."),
    ("live2d_form_set", "angle", "Turn of a rotation deformer in degrees."),
    ("live2d_form_set", "origin", "Turning point [x, y] of a rotation deformer, in the coordinates of its parent."),
    ("live2d_form_set", "scale", "Size factor of a rotation deformer."),
    ("live2d_form_set", "reflectX", "true mirrors a rotation deformer left and right."),
    ("live2d_form_set", "reflectY", "true mirrors a rotation deformer up and down."),
    ("live2d_form_set", "intensity", "Strength of a Glue, 0 to 1."),
    ("live2d_form_set_vertex Live2DCommand_FormSetVertex", "vertexIndex", "Number of the vertex, from 0."),
    ("live2d_form_set_vertex Live2DCommand_FormSetVertex", "position",
        "New place [x, y] in the coordinates of the form."),
    ("live2d_keyform_*", "parameterGuid", "GUID of the parameter, as live2d_authoring_read lists it."),
    ("live2d_keyform_*", "key", "Value of the key in the parameter's units."),
    ("live2d_reparent", "parent", "GUID of the new parent Part."),
    ("live2d_reparent_deformer", "targetDeformerGuid",
        "GUID of the new parent deformer. The description gives the one that means the canvas."),
    ("live2d_source_set", "colorComposition", "Colour blend mode, one of the names in the description."),
    ("live2d_source_set", "alphaComposition", "Alpha blend mode: OVER, ATOP, OUT, CONJOINT or DISJOINT."),
    ("live2d_source_set", "invertClippingMask", "true shows only what is outside the mask."),
    ("live2d_source_set", "useOffscreen", "true draws the Part as one picture before it is blended."),
    ("live2d_source_set", "clipGuids", "GUIDs of the ArtMeshes that mask. An empty list removes the mask."),
    ("live2d_source_set", "closed", "true joins the ends of an ArtPath."),
    ("live2d_source_set", "divisionCount", "Pieces that each curve of an ArtPath is cut into."),
    ("live2d_source_set", "brushGuid", "GUID of the brush of an ArtPath."),
    ("live2d_user_data_set", "value", "The text. An empty one clears it."),
    ("live2d_physics_options_set", "gravity", "Gravity as a vector. A usual one is {x: 0, y: -1}."),
    ("live2d_physics_options_set", "gravity.x", "Pull to the right."),
    ("live2d_physics_options_set", "gravity.y", "Pull up. -1 is the usual pull down."),
    ("live2d_physics_options_set", "wind", "Wind as a vector. {x: 0, y: 0} is still air."),
    ("live2d_physics_options_set", "wind.x", "Wind to the right."),
    ("live2d_physics_options_set", "wind.y", "Wind up."),
    ("live2d_pose_step", "signals", "Parameter ID to its value, in place of the current one."),
    ("live2d_physics3_*", "group", "Number of the physics group, from 0, as live2d_physics3_read lists it."),
    ("live2d_physics3_*", "list", "The list of the group that is meant."),
    ("live2d_physics3_edit", "index", "Number of the item in list, from 0."),
    ("live2d_physics3_edit", "insert", "Position for a new item or group, from 0. value holds it."),
    ("live2d_physics3_edit", "field", "Field to set. The description lists them."),
    ("live2d_physics3_edit", "value", "New value of field, or the whole new item for insert."),
    ("live2d_physics3_edit", "remove", "true removes the item, or the group when list is not given."),
    ("live2d_physics3_edit", "duplicate", "true adds a copy of the group at the end."),
    ("live2d_physics3_edit", "detach",
        "true gives the model its own copy of shared physics settings. Give nothing else but expectedRevision."),
    ("live2d_physics3_edit", "initialize",
        "true creates the physics settings of a model that has none. Needs insert 0 and value."),
    ("live2d_physics3_edit", "preset", "Name of a saved preset that list becomes."),
    ("live2d_physics3_preset_save", "items", "The items to keep, in place of those of group."),
    ("atlas_build export_inp", "padding", "Empty pixels around each Part. Default 16."),
    ("atlas_build export_inp", "scale", "Size factor for every texture. Default 1."),
    ("atlas_build export_inp", "nonLinearScaling",
        "true shrinks only the Parts that do not fit a page, not all of them. Default false."),
    ("atlas_build", "resolution", "Side of a page in pixels. Default 2048."),
    ("export_inp", "atlasResolution", "Side of an atlas page in pixels. Default 2048."),
    ("export_inp", "optimizePruneUnused", "true leaves out what nothing uses. Default true."),
    ("atlas_build", "parts", "UUIDs of the Parts to pack. Default: all."),
    ("atlas_build", "preview", "Number of the page, from 0, to return as a picture."),
    ("atlas_layout_clear", "parts", "UUIDs of the Parts to free. Default: all."),
    ("atlas_layout_set", "parts", "The Parts to place."),
    ("atlas_layout_set", "parts.id", "UUID of the Part."),
    ("atlas_layout_set", "parts.atlas", "Number of the page, from 0."),
    ("atlas_layout_set", "parts.x", "Left edge on the page in pixels."),
    ("atlas_layout_set", "parts.y", "Top edge on the page in pixels."),
    ("atlas_layout_set", "parts.scale",
        "Pixels on the page for one pixel of the texture. Default: the scale of the packing."),
    ("atlas_pack", "size", "Size [width, height] of the page in pixels."),
    ("atlas_pack", "rectangles", "Sizes [width, height] to place, in pixels."),
    ("texture_get texture_set", "slot", "Number of the texture, from 0."),
    ("texture_set", "png_base64", "The PNG as base64. Give path or png_base64."),
    ("texture_set", "premultiplied", "true when the colours are already multiplied by alpha. Default false."),
    ("texture_set texture_replace", "allowResize",
        "true accepts a picture of another size. The meshes stay as they are. Default false."),
    ("texture_export texture_replace", "directory",
        "Existing folder with the slot-N.png files, as an absolute path."),
    ("export_frames export_gif export_video_*", "animation",
        "Name of the animation. Default: the one in the preview."),
    ("export_*", "camera", "Name of the Camera node to look through. Default: the first one."),
    ("export_*", "background", "Colour [r, g, b] behind the model. Default black. transparency replaces it."),
    ("export_*", "transparency", "true keeps the background transparent. Default false."),
    ("export_*", "loops", "How many times the loop is played. Default 1."),
    ("export_*", "framerate", "Frames for each second. Default: those of the animation."),
    ("export_*", "snap_to_framerate",
        "true shows only whole frames of the animation, false also poses between them. Default false."),
    ("export_image", "format", "File format. Default png."),
    ("export_gif", "colors", "Colours in the palette of each frame. Default 256."),
    ("export_gif", "repeat", "How many times the clip plays again. 0 plays it once. Default: for ever."),
    ("export_video_*", "codec",
        "ffmpeg name of the encoder, as export_video_probe lists them. Give codec or preset."),
    ("export_video_*", "preset", "Encoder and file type together. mov keeps transparency, webm too."),
    ("export_video_*", "audio", "Sound file to add. Default: the audio tracks of the animation."),
    ("export_video_*", "job", "Id of the job, from export_video_start."),
    ("export_collect", "dir", "Folder to copy to, as an absolute path."),
    ("model_template_export", "name", "Name of the template. Default: the file name."),
    ("model_template_export", "description", "Text about the template."),
    ("model_template_apply", "match", "name joins Parts of the same name (default), position the nearest ones."),
    ("model_template_apply", "offset", "Move [x, y] of the template in canvas units. Default: fitted."),
    ("model_template_apply", "scale", "Size factor of the template. Default: fitted."),
    ("model_template_apply", "parameters",
        "join uses the document's parameters of the same name (default), add always makes new ones."),
    ("model_template_apply", "parts", "UUIDs of the Parts that may be matched. Default: all."),
    ("import_kra import_psd", "keepStructure",
        "true makes a node for each layer group, false puts every layer below the root. Default true."),
    ("import_kra import_psd", "layerGroupNodeType", "Type of the node for a layer group. Default DynamicComposite."),
    ("merge_images FileCommand_MergeImageFiles", "paths", "Image files to add, as absolute paths."),
    ("merge_images", "parent", "UUID of the node that gets the Parts. Default: the root."),
    ("merge_inp", "mergeAnimations", "true also takes over the animations. Default true."),
    ("merge_inp", "mergeParameters", "true joins parameters of the same name. Default true."),
    ("merge_*", "choices", "Your decisions for single layers. The others follow the plan."),
    ("merge_*", "choices.layer", "Number of the layer in the plan, from 0."),
    ("merge_*", "choices.action", "replace the picture of a Part, add a new Part, or ignore the layer."),
    ("merge_*", "choices.part", "UUID of the Part to replace."),
    ("merge_*", "renameMapped", "true gives a replaced Part the name of its layer. Default false."),
    ("merge_*", "retranslateMapped", "true moves a replaced Part to the place of its layer. Default false."),
    ("merge_psd_apply", "link",
        "true links the document to this PSD, false never does. Default: only when it has no link."),
    ("merge_psd_apply", "removed", "What happens to a Part whose layer is gone. Default keep."),
    ("bounds deformer_validate evaluate render render_packet scene_*", "values",
        "Pose to use, as parameter UUID to [x, y]. Default: the current values."),
    ("render render_packet scene_* deformer_validate bounds", "deformations",
        "Extra offsets as node UUID to [dx, dy] for each vertex, in the node's own units."),
    ("render ViewCommand_*", "bounds",
        "Part of the canvas to draw, [left, top, right, bottom] in canvas units. bounds gives one that fits."),
    ("render ViewCommand_*", "width", "Width of the picture in pixels. Width times height is at most 67108864."),
    ("render ViewCommand_*", "height", "Height of the picture in pixels. Width times height is at most 67108864."),
    ("render", "solo", "UUIDs of the only nodes to draw. Those below them count too."),
    ("render", "solo_cover", "Colour [r, g, b, a] laid over the rest of the picture, which then stays visible."),
    ("view_screenshot", "size", "Longest side of the picture in pixels, 16 to 8192. Default 1024."),
    ("scene_ambient_set", "color", "Light [r, g, b]. [1, 1, 1] changes nothing."),
    ("scene_overlap", "all",
        "true looks at every mesh, not only at those with an advanced blend mode. Default false."),
    ("scene_pick", "point", "Point [x, y] on the canvas, in canvas units."),
    ("scene_pick", "limit", "Largest number of Parts to return."),
    ("depth_render", "target", "UUID of the GridDeformer."),
    ("depth_render", "width", "Width of the picture in pixels."),
    ("depth_render", "height", "Height of the picture in pixels."),
    ("deformer_path_insert", "id", "UUID of the PathDeformer."),
    ("deformer_path_insert", "point", "Point [x, y] near the curve, in the units of space."),
    ("sketch_snapshot", "opacity", "Opacity of the new Part. Default 0.25."),
    ("cv_analyze image_process", "size", "Size [width, height] of the picture in pixels."),
    ("cv_analyze", "pixels", "The mask row by row, one number for each pixel. 0 is outside, any other inside."),
    ("cv_analyze", "method", "distance to the edge, thin to a line, path for the longest line, or contours."),
    ("cv_analyze", "mode",
        "contours only: which contours to return and how they nest. Default External, the outer ones."),
    ("cv_analyze", "approximation", "contours only: how the points of a contour are thinned out. Default Simple."),
    ("image_process", "method", "inspect reports about the picture, bleed spreads colour into transparent pixels."),
    ("image_process", "format", "Numbers for each pixel: Mono 1, Rgb 3, Rgba 4."),
    ("image_process", "pixels", "The picture row by row, 0 to 255 for each number."),
    ("image_process", "iterations", "bleed only: how many pixels far the colour spreads. Default 32."),
    ("history_goto", "index", "Number of the state in history_summary, from 0."),
    ("history_limit_set", "limit", "How many states to keep."),
    ("default_form_lock_set", "locked", "true refuses edits of the default forms."),
    ("view_select view_remove", "id", "Id of the view, as view_list shows it."),
    ("view_sync_set", "synchronized", "true gives every view the same parameter values."),
    ("portrait_generate", "guidePath", "JSON file with the places of the eyes, mouth and chin, as an absolute path. Its format is the resource \
        resource://soul2d/guides/portrait."),
    ("portrait_generate", "output", "New folder for the results, as an absolute path."),
    ("portrait_generate", "plateLayers", "Names of the layers to write as full-size PNGs for retouching, such as Head or Closed.L."),
    ("split_apply", "parent", "UUID of the node that gets the Parts. Default: the root."),
    ("split_apply", "plan", "A plan of split_plan to replay in place of the open draft."),
    ("split_apply", "automesh", "true meshes the new Parts, or the arguments of automesh_generate without id."),
    ("split_apply", "reviewed", "true: a person looked at the overlay."),
    ("split_components", "threshold", "Alpha above which a pixel counts. Default 0."),
    ("split_components", "offset", "How many islands to skip: nextOffset of the last reply. Default 0."),
    ("split_overlay", "part", "Name of the one part to show. Default: all."),
    ("split_part_*", "name", "Name of the part of the draft."),
    ("split_part_order", "names", "Every part of the draft, back to front."),
    ("split_part_set", "index",
        "Place in the drawing order, from 0 at the back. Default: the front, or the present place."),
    ("split_part_set split_propose", "padding", "Transparent pixels around each texture. Default 0."),
    ("split_part_set split_propose", "extendUnder",
        "Pixels that a part is continued behind the parts over it. Default 0."),
    ("split_part_set", "steps", "How the mask is made, step by step. The description lists the fields of each op."),
    ("split_part_set", "steps.op",
        "alpha, component, flood, boundedFill, polygon, box, part, raster, grow, shrink, feather or side."),
    ("split_propose", "markers", "Points that name the parts, back to front, in place of layout."),
    ("split_propose", "markers.name", "Name of the part."),
    ("split_propose", "markers.points", "Pixels [x, y] that belong to the part."),
    ("stroke_create", "name", "Name of the new Part."),
    ("stroke_create", "parent", "UUID of the parent. Default: the root."),
    ("stroke_edit stroke_read", "node", "UUID of the stroke Part."),
    ("stroke_read", "value", "Value of the parameter to read the points at. Default: the current one."),
    ("stroke_*", "points", "The points of the line from start to end. Give points or trace."),
    ("stroke_*", "points.position", "Place [x, y] in the parent's coordinates, in canvas units."),
    ("stroke_*", "points.width", "Width of the line at the point, in canvas units."),
    ("stroke_*", "points.opacity", "Opacity at the point. Default 1."),
    ("stroke_*", "points.color", "Colour [r, g, b] at the point. Default white, which leaves the brush as it is."),
    ("stroke_*", "keys", "Shapes of the line at other values of parameter."),
    ("stroke_*", "keys.value", "Value of the parameter, in its units. Not its default."),
    ("stroke_*", "keys.points", "The points at that value, as many as in points."),
    ("stroke_*", "keys.points.position", "Place [x, y] in the parent's coordinates, in canvas units."),
    ("stroke_*", "keys.points.width", "Width of the line at the point, in canvas units."),
    ("stroke_*", "keys.points.opacity", "Opacity at the point. Default 1."),
    ("stroke_*", "keys.points.color",
        "Colour [r, g, b] at the point. Default white, which leaves the brush as it is."),
    ("stroke_*", "parameter", "UUID of the parameter that bends the line through keys, or null for none."),
    ("stroke_*", "interpolation", "How the line changes between keys. Default Linear."),
    ("stroke_*", "trace", "Make the points from a picture of a line."),
    ("stroke_*", "trace.slot", "Number of the texture with the line, from 0."),
    ("stroke_*", "trace.axis", "Direction in which the line runs through the picture. Default: the longer side."),
    ("stroke_*", "trace.samples", "Points to make. Default 32."),
    ("stroke_*", "trace.threshold", "Alpha from which on a pixel belongs to the line. Default 1."),
    ("stroke_*", "texture", "Number of the texture that the brush draws with, from 0, or null for solid white."),
    ("stroke_*", "imagePath", "Picture that the brush draws with, as an absolute path. Give texture or imagePath."),
    ("stroke_*", "brush", "How the line is drawn."),
    ("stroke_*", "brush.name", "Name of the brush."),
    ("stroke_*", "brush.widthScale", "Factor for the width of every point. Default 1."),
    ("stroke_*", "brush.imageScale", "Size factors [along, across] of the brush picture."),
    ("stroke_*", "brush.smooth", "true rounds the line between the points. Default false."),
    ("stroke_*", "brush.roundCaps", "true rounds the ends. Default false."),
    ("editor_about_set editor_command_browser_set editor_texture_viewer_set editor_welcome_set", "open",
        "true opens the window, false closes it."),
    ("editor_guides_set", "open", "true opens the Guide Settings window, false closes it."),
    ("editor_address_dialog", "action",
        "open shows an address, copy puts the shown one on the clipboard, close hides it."),
    ("editor_address_dialog", "target", "The address to show, for action open."),
    ("editor_armed_set", "parameter", "UUID of the parameter to edit, or null for none."),
    ("editor_autosave_restore editor_recovery_*", "id", "Id of the snapshot, as the list shows it."),
    ("editor_draft_resolve", "panel", "Panel of the draft, as editor_state.drafts names it."),
    ("editor_draft_resolve", "action",
        "One of the actions of the draft: apply, discard, or undo and redo of its unapplied edits."),
    ("editor_draft_resolve", "expectedIdentity",
        "Identity of the draft in editor_state.drafts. The call is refused when the draft changed since."),
    ("editor_coding_agent_read", "since", "Number of the first entry to return, from 0. Default 0."),
    ("editor_coding_agent_read", "limit", "Largest number of entries to return, 1 to 200. Default 50."),
    ("editor_window_set", "settings", "open shows the Settings window, closed hides it."),
    ("editor_window_set", "settingsPage", "Page of the Settings window, which then opens."),
    ("editor_window_set", "welcome", "open shows the Welcome window, done closes it and ends the quick setup."),
    ("editor_window_set", "nodeTree", "Settings of the node tree. Give at least one."),
    ("editor_window_set", "nodeTree.filter", "Text that shown names contain, at most 255 bytes. An empty one shows all."),
    ("editor_window_set", "nodeTree.reverse", "true lists the nodes in reverse order."),
    ("editor_window_set", "nodeTree.follow", "true scrolls to the selected node."),
    ("editor_window_set", "mode", "mesh opens Edit Mesh, depth opens Edit Depth, model leaves them."),
    ("editor_window_set", "target", "UUID of the node to edit, for mode mesh or depth. Default: the selected node."),
    ("editor_window_set", "tool", "Name of the tool, one of tool.offered in the editor state."),
    ("editor_window_set", "toolOptions", "Options of the tool with the names in editor_state.tool.options."),
    ("editor_window_set", "formEdit", "true turns form editing on, false off."),
    ("editor_recovery_delete", "expectedIdentity",
        "Identity of the snapshot that you read. The call is refused when it changed since."),
    ("editor_camera_fit", "nodes", "UUIDs of the nodes to frame. Default: the whole model."),
    ("editor_camera_set", "centre", "Point [x, y] of the canvas in the middle of the view, in canvas units."),
    ("editor_camera_set", "zoom", "Screen points for one canvas unit, 0.05 to 12."),
    ("editor_camera_set", "mirror", "true shows the view mirrored."),
    ("editor_coding_agent_set", "enabled",
        "true turns the coding agent panel on, false stops the agent and turns it off."),
    ("editor_coding_agent_prompt_set", "text", "The whole text of the message field. An empty one clears it."),
    ("editor_coding_agent_*", "expectedDraftIdentity",
        "codingAgentDraft.identity of the editor state that you read. The call is refused when the text changed \
        since."),
    ("editor_command_browser_*", "expectedViewIdentity",
        "commandBrowserView.identity of the editor state that you read. The call is refused when the view changed \
        since."),
    ("editor_flip_pairing_*", "expectedViewIdentity",
        "flipPairingView.identity of the editor state that you read. The call is refused when the view changed \
        since."),
    ("editor_flip_pairing_cancel editor_live2d_* editor_motion3_discard", "expectedInputIdentity",
        "Identity of the input that you read in the editor state. The call is refused when it changed since."),
    ("editor_dialog_answer", "expectedDialogIdentity",
        "Identity of the dialog that you read in the editor state. The call is refused when it changed since."),
    ("editor_dialog_answer", "answer", "The button to press. accept takes the file in path."),
    ("editor_command_browser_edit", "action",
        "search sets the search text, select picks a tool, arguments sets the arguments, refresh reloads the list, \
        close closes the browser."),
    ("editor_command_browser_edit", "id", "Id of the tool to select, as the list shows it."),
    ("editor_command_browser_edit", "text", "The whole search text, or the arguments as JSON text."),
    ("editor_command_browser_run_*", "id", "Command to run. It must be the selected one."),
    ("editor_command_browser_read", "section", "What to read."),
    ("editor_command_browser_read editor_flip_pairing_read", "offset", "First byte to return, from 0."),
    ("editor_command_browser_read editor_flip_pairing_read", "maxBytes", "Most bytes to return."),
    ("editor_flip_pairing_edit", "action",
        "filter, left_pattern and right_pattern set a text, pick, assign and remove work on one item, add makes a \
        row, pair matches by the patterns."),
    ("editor_flip_pairing_edit", "text", "The whole new text of the field."),
    ("editor_flip_pairing_edit", "uuid", "UUID of the node to pick."),
    ("editor_flip_pairing_edit", "row", "Number of the shown row, from 0."),
    ("editor_flip_pairing_edit", "slot", "Side of the pair, 1 or 2."),
    ("editor_live2d_forms_discard editor_motion3_discard", "action", "Which input to throw away or load again."),
    ("editor_playback_control", "action", "play, pause, or loop to set only the loop."),
    ("editor_playback_control", "loop", "true plays again from the start."),
    ("editor_playback_control editor_parameters_set", "animation", "Name of the INX animation."),
    ("editor_playback_control", "sceneGuid", "GUID of the CAN3 scene, as live2d_animation_list shows it."),
    ("editor_playback_control", "motion3", "Name of the Motion3 clip."),
    ("editor_playback_set", "lightweight", "true keeps the parameter panels still while an animation plays."),
    ("editor_playback_set", "snapToFramerate", "true plays in whole frames of the animation."),
    ("editor_grid_set editor_guides_set editor_solo_set", "colour", "Colour [r, g, b, a], each from 0 to 255."),
    ("editor_grid_set editor_guides_set editor_solo_set", "show", "true turns it on, false off."),
    ("editor_grid_set", "spacing", "Distance of the lines in canvas units."),
    ("editor_guides_set", "snap", "true makes moved vertices stick to a guide within 8 screen points."),
    ("editor_guides_set", "lines", "Every guide line. The list replaces the present one."),
    ("editor_guides_set", "lines.axis", "Direction of the line."),
    ("editor_guides_set", "lines.position",
        "Place of the line: its y if horizontal, its x if vertical, in canvas units."),
    ("editor_guides_set", "lines.colour", "Colour [r, g, b, a], each from 0 to 255. Default: colour."),
    ("editor_guides_set", "lines.memo", "Note about the line."),
    ("editor_onion_set", "onion", "true shows the frames around the present one as ghosts."),
    ("editor_onion_set", "trajectories", "true shows the paths of the vertices."),
    ("editor_panel_set", "panel", "The panel."),
    ("editor_panel_set", "visible", "true shows it, false hides it."),
    ("editor_native_parameters_set editor_parameters_set", "filter",
        "Text that the shown parameters have in their name. An empty one shows all."),
    ("editor_parameters_set", "bookmark", "Show only the parameters of a label or of a Part. null shows all."),
    ("editor_parameters_set", "bookmark.labelIndex", "Number of the label in the animation, from 0."),
    ("editor_parameters_set", "bookmark.part", "UUID of the Part."),
    ("editor_parameters_set", "bookmark.point", "Point [x, y] on the canvas where the label sits, in canvas units."),
    ("editor_physics_preview_set", "enabled", "true runs the physics in the viewport."),
    ("editor_selection_set", "nodes",
        "UUIDs of the nodes to select, the main one first. An empty list selects none."),
    ("editor_selection_set", "bindings", "Bindings of the edited parameter to select."),
    ("editor_selection_set", "bindings.node", "UUID of the bound node."),
    ("editor_selection_set", "bindings.channel", "What is bound, such as deform or transform.r.z."),
    ("editor_selection_set", "vertices", "Numbers, from 0, of the points of the open mesh edit to select."),
    ("editor_settings_set", "key", "Name of the setting, as editor_settings_get lists it."),
    ("editor_settings_set", "value", "New value in the type and range that editor_settings_get shows."),
    ("editor_shortcut_set", "command", "Id of the command, as editor_settings_get lists it."),
    ("editor_shortcut_set", "shortcut", "Keys joined by +, such as Ctrl+Shift+S, or null for none."),
    ("editor_shortcut_set", "repeat", "true repeats the command while the keys are held."),
    ("editor_state", "include", "Sections to return. Default: all."),
    ("editor_texture_viewer_set", "slot", "0 albedo, 1 emissive, 2 bump."),
    ("editor_texture_viewer_set", "zoom", "Size factor of the picture, 0.1 to 10."),
    ("editor_timeline_zoom_set", "zoom", "Size factor of the timeline, 0.5 to 10."),
    ("editor_tool_set", "tool", "Name of the tool, one of tool.offered in the editor state."),
    ("editor_viewport_set", "background", "Colour [r, g, b] behind the model, each from 0 to 255."),
    ("editor_viewport_set", "bounds", "true draws a box around the selection."),
    ("editor_viewport_set", "vertices", "true draws the vertices of the selection."),
    ("editor_viewport_set", "orientation", "true draws the axes of the selection."),
    ("editor_viewport_set", "partSort",
        "Order of the menu of Parts under the pointer: nearest first, or smallest first."),
    ("editor_workspace_*", "name", "Name of the workspace, 1 to 64 characters."),
    ("tool_call", "name", "Name of the tool to run."),
    ("ModelCommand_*", "rotationRadians", "Turn that the key adds, in radians."),
    ("ModelCommand_*", "rotationDegrees", "Turn in the picture that the key adds, in degrees."),
    ("ModelCommand_*", "applyRotation",
        "true also sets a rotation of 0, or rotationDegrees that is not given as 0. Any other rotationDegrees is \
        always set. Default false."),
    ("NodeCommand_SetNodeName", "newNames", "The new name of the one node in context.nodes, as a list of one."),
    ("ViewCommand_*", "overlayObjects", "Overlays are not drawn: leave it out, or give an empty list."),
    ("FileCommand_OpenFile", "file", "File to open, as an absolute path."),
    ("FileCommand_SaveFile", "file", "File to write, as an absolute path."),
    ("ViewCommand_SaveScreenshot", "filename", "PNG file to write, as an absolute path."),
    ("*", "context.nodes", "UUIDs of the nodes."),
    ("*", "context.parameters", "UUIDs of parameters. The first one is used."),
    ("*", "context.armedParameters", "UUIDs of parameters. The first one is used before those of parameters."),
    ("*", "context.parameterValue", "Value [x, y] of the parameter that the key belongs to."),
    ("*", "context", "The objects that the command works on."),
    ("parameter_get", "id", "UUID of the parameter or group."),
    ("parameter_group_*", "id", "UUID of the parameter group."),
    ("parameter_*", "id", "UUID of the parameter."),
    ("value_set", "id", "UUID of the parameter."),
    ("*", "key", "Number [x, y] of the key on each axis of the parameter, from 0. A 1D parameter has y 0."),
    ("*", "id", "UUID of the node."),
    ("*", "ids", "UUIDs of the nodes, in place of nodes."),
    ("*", "nodes", "UUIDs of the nodes."),
    ("*", "node", "UUID of the node."),
    ("rig_set_constraint", "constraint", "The fields to change. The others keep their values."),
    ("depth_ops_*", "operation", "The operation with the fields of its type."),
    ("node_move node_paste", "parent", "UUID of the new parent."),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_served_skill_is_the_checkout_s_operate_soul2d() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.cursor/skills/operate-soul2d/families");
        let mut names: Vec<String> = std::fs::read_dir(dir).unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().trim_end_matches(".md").to_owned()).collect();
        names.sort();
        let mut served: Vec<String> = SKILL_FAMILIES.iter().map(|(name, _)| (*name).to_owned()).collect();
        served.sort();
        assert_eq!(served, names, "every family map is served");
        assert!(skill(SKILL_URI).unwrap().contains("name: operate-soul2d"));
        assert!(skill(&format!("{SKILL_FAMILY_PREFIX}editor-state")).unwrap().contains("editor_selection_set"));
        assert_eq!(skill(&format!("{SKILL_FAMILY_PREFIX}nope")), None);
        assert_eq!(skill("resource://soul2d/skill/other"), None);
        assert_eq!(guide(SKILL_URI), None, "the skill is not a D guide");
    }

    /// Every argument of `schema` with its path, also inside objects and lists.
    fn walk(schema: &Value, path: &str, found: &mut Vec<(String, Value)>) {
        for (key, property) in schema["properties"].as_object().into_iter().flatten() {
            let path = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
            found.push((path.clone(), property.clone()));
            walk(property, &path, found);
        }
        for inner in ["items", "additionalProperties"].iter().filter_map(|key| schema.get(*key)) {
            walk(inner, path, found);
        }
        for branch in ["anyOf", "oneOf"].iter().flat_map(|key| schema[*key].as_array().into_iter().flatten()) {
            walk(branch, path, found);
        }
    }

    #[test]
    fn every_argument_of_every_tool_is_described_and_every_row_is_used() {
        let tools = crate::mcp::tool_list();
        let mut texts = std::collections::BTreeSet::new();
        for tool in &tools {
            let mut found = Vec::new();
            walk(&tool["inputSchema"], "", &mut found);
            for (path, property) in found {
                let name = tool["name"].as_str().unwrap();
                let text = property["description"].as_str().unwrap_or_else(|| panic!("{name} does not describe {path}"));
                let key = path.rsplit('.').next().unwrap();
                assert!(text.split_whitespace().count() > 1 && !text.eq_ignore_ascii_case(key), "{name} {path}: {text}");
                let least = property["minimum"].as_f64().or_else(|| property["items"]["minimum"].as_f64());
                assert!(!text.contains("from 0") || least.is_none_or(|least| least <= 0.0), "{name} {path}: {property}");
                assert!(!text.contains("[x, y]") || !matches!(property["type"].as_str(), Some("number" | "integer")),
                    "{name} {path} is no pair: {text}");
                texts.insert((path, text.to_owned()));
            }
        }
        for (pattern, path, text) in ARGUMENTS {
            assert!(texts.contains(&((*path).to_owned(), (*text).to_owned())), "no tool uses the text of {pattern} {path}");
        }
    }

    #[test]
    fn every_tool_has_a_readable_title() {
        let names: Vec<Value> = crate::mcp::tool_list().into_iter().map(|tool| {
            let title = tool["title"].as_str().unwrap_or_default();
            assert!(title.len() > 3 && !title.contains('_') && title.starts_with(char::is_uppercase), "{}: {title:?}", tool["name"]);
            tool["name"].clone()
        }).collect();
        for (name, _) in TITLES {
            assert!(names.contains(&json!(name)), "{name} is no tool");
        }
        assert_eq!(title("animation_key_set"), "Set animation key");
        assert_eq!(title("import_psd"), "Import PSD");
        assert_eq!(title("new"), "New document");
    }

    #[test]
    fn the_instructions_fit_in_front_of_a_model() {
        assert!(INSTRUCTIONS.chars().count() <= 1500, "{}", INSTRUCTIONS.chars().count());
        let tools = crate::mcp::tool_list();
        for word in INSTRUCTIONS.split(|letter: char| !letter.is_ascii_alphanumeric() && letter != '_').filter(|word| {
            word.contains('_') && !word.ends_with('_') && *word != "revision_conflict"
        }) {
            assert!(tools.iter().any(|tool| tool["name"] == word), "the instructions name {word}, which is no tool");
        }
    }
}
