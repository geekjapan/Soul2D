---
name: operate-soul2d
description: Operate a soul2d document through its MCP tools (nodes, meshes, deformers, parameters and bindings, animation, depth, rig, physics, import, export, Live2D) and perform a live VTuber avatar with it, from an agent such as Claude Code, Codex or Cursor. Use when asked to build, edit, inspect, render or perform a soul2d/INX/INP puppet over MCP, njc or HTTP, or when you need to know which tool does a job and how to confirm it. Not for verifying changes to the soul2d code itself (use verify-soul2d).
---

# Operate soul2d

soul2d exposes every operation as an MCP tool and every readable thing as an MCP resource. One session owns one open document. To perform a live avatar, go straight to [families/studio.md](families/studio.md). This skill gives the loop, the
revision rules and one map per tool family. The tool list itself is [doc/commands.manifest.json](../../../doc/commands.manifest.json) (name,
description, input schema, effect); [doc/mcp_api.md](../../../doc/mcp_api.md) is the protocol note. Do not copy descriptions from them; read the manifest entry when
the map says "see manifest".

## Reach a host

Headless host (disposable, one session, loopback only):

```bash
./tools/build-rust-core.sh --locked
./out/rust/debug/soul2d-core --mcp-port 0 --project model.inx   # serves until you stop it; 0 picks a free port
./out/rust/debug/njc hosts                                      # what runs on this computer, with ports
./out/rust/debug/njc call nodes_list                            # prints only the result
./out/rust/debug/njc call node_rename id:=2 name=Head           # key=text, key:=number, true, false, list or object
./out/rust/debug/njc tools search rename node                   # find a tool; tools describe NAME shows its arguments
./out/rust/debug/njc --project model.inx --save call node_rename id:=2 name=Head   # no host at all
./out/rust/debug/njc resources read 'resource://soul2d/document/state'
```

`njc start core -- --project model.inx` starts a host in the background, and `njc --kind core stop` ends it. An MCP client can start `soul2d-core --mcp`
(stdio) or `njc bridge` (stdio to a host that runs). `--tools core` lists about fifty everyday tools; the others stay reachable with `tool_search`,
`tool_describe` and `tool_call`. Plain HTTP is in [doc/http-api.md](../../../doc/http-api.md), and every command in [doc/commands.md](../../../doc/commands.md).

The editor (`soul2d-editor`) runs the same session behind its own listener. `soul2d-editor --mcp-port 0` turns it on for one run and `--mcp` serves stdio.
A person can also turn it on under Settings, "MCP server (this editor)": host (default `127.0.0.1`), port (default 8088), bearer token, "Apply MCP settings"; the panel then shows `Serving on <url>`.
`njc` finds the port and the token of a host by itself. Without `njc`, read `mcp-<port>.token` in the config directory (address on line 1, bearer on line 2).
`SOUL2D_MCP_BEARER` sets a token of your own. End only the host you started.

The editor's agent panel speaks ACP; `python3 -I tools/acp-claude.py` as `ACP.Command` runs Claude Code headless with the panel's MCP server as its only tool source. `python3 -I tools/verify-acp-agent.py --core <soul2d-core> --njc <njc> [--editor <soul2d-editor>] [--families history,textures,...]` checks one workflow per family three ways (the setup alone as a negative control, a scripted MCP client, the agent): 22 families against a headless host, and with `--editor` the editor-state family, scripted over the editor's stdio MCP (a headless host refuses the editor tools) and run by the agent in the editor's agent panel, which needs an unlocked screen.

A failed call has `isError: true`, the message in `content[0].text`, and `structuredContent.error {code, message, details}`. Decide by `code`. `njc` exits 1 then and
repeats the message on stderr (`--ignore-tool-error` keeps 0). `njc call NAME key=text key:=json` prints only the result.
A successful JSON result is in `content[0].text`, and as `structuredContent` when it is an object. `njc call`, `/api` and clients on protocol 2025-06-18 or later get brief replies: no model or long
lists, lists as `{items: [...]}`, and `revision` and `poseRevision` in every object. Pass `reply: "full"` for everything. A read above 256 KiB is refused with `result_too_large` until then.
Images (`render`, `split_overlay`, `studio_picture`) are `content[type=image].data`, base64; `njc call ... --save-image FILE` writes them to a file.
A failed document edit changes nothing and does not move `revision`. A file-writing tool can leave side effects when it fails: `export_frames` removes the frames it created but does not
restore the ones it overwrote, and a failed or cancelled video export can leave a partial file. Look at the destination after a failure (doc/mcp_api.md, Export Tools).

## The loop: Explore, Read, Act, Confirm

1. **Explore**: `nodes_list {}`, `parameters_list {}`, or `resources/list` and `resource://soul2d/resources/find?selector=*` (selector syntax: `resource://soul2d/guides/selectors`).
2. **Read**: `resource://soul2d/resources/<uuid>` for a node, `resource://soul2d/bindings/get?parameter=<id>&target=<node>&name=<binding>` for one binding,
   `resource://soul2d/document/state` or `snapshot {}` for the whole state. Resources never change anything; tools are the only writers.
3. **Act**: one `tools/call` per edit, one undo step each. Put a change that takes several edits in one `edit_batch` (session.md): it is one undo step, or nothing happens. Use UUIDs read in steps 1 and 2; they are not predictable (after `node_create`, paste, import, rig creation, read them back).
4. **Confirm** from state, not from the reply: read the resource again, or `render {width, height, bounds, path}` and look at the PNG (render-scene.md). For files, read the file back.

The `Explore`, `Read`, `Act` split is the contract in doc/mcp_api.md. Two spellings of many tools exist: the snake_case name (`node_rename`) and a D-era name (`NodeCommand_SetNodeName`,
`Inspector_Apply_*`, `ModelCommand_*`). Both reach the same operation, but the argument shape is not the same and a few behave differently (`NodeCommand_ToggleVisibility` toggles only the first context node).
Take the shape from the row of the name you call, never by analogy with its twin (for example `translation` has 2 numbers in `binding_set_trs` and 3 in `node_transform`). A row that lists two names with `/`
either has one shape for both or shows both. Three rules cover whole classes of D names:

- A D name that edits nodes and shows `context:{nodes}` (`NodeCommand_ConvertTo`, `_CopyNode`, `_CutNode`, `_MoveNode`, `_DeleteNode`, `Node_Insert_*`, `Node_ConvertTo_*`, `Inspector_Apply_*`, `VertexCommand_*`)
  reads its targets from `context.nodes` only, lists `context` as required, and is refused with "unknown argument(s) for <tool>: nodes" when given a bare `nodes` or `id`. The snake_case node tools read explicit arguments only (`node_paste` refuses `context` with "unknown argument(s) for node_paste: context").
- A D name that fixes a class or a property in its name (`Node_Add_*`, `Node_Insert_*`, `Node_ConvertTo_*`, `Inspector_Apply_*`) must be called with the row's arguments and nothing else:
  the host refuses every argument that the tool's schema does not declare (a stray `className`, `property`, `component`, `nodes` or `id`) with "unknown argument(s) for <tool>: <names>", for these and for all other tools.
- The host refuses a call that leaves out an argument the manifest lists in `required`, before anything runs, with "missing required argument(s) for <tool>: <names>". An argument the host can default is
  not listed, and neither is one it also reads under another name: the snake_case node tools take `id`, then `ids`, in place of `nodes`, `node_move` and `node_paste` take `newParent` for `parent`, the depth tools take `id` for `target`
  (such a call with no target at all fails in the operation: "node UUIDs are required", "target must be a node UUID"). The tools that create a node are the exception: `className` (`node_create`, `node_insert`, `NodeCommand_AddNode`) and
  `_suffix` (`NodeCommand_AddNode`, `Node_Add_*`, `Node_Insert_*`) are required although the operation could default them; `_suffix: ""` names the node `Unnamed <Class>`.

## Revision check

`revision` is an unsigned counter owned by the session. Object replies carry it; `history_summary` and `resource://soul2d/document/state` read it.

- It starts at 0 in a fresh host and only goes up inside one host process. It rises by one for each committed edit, `undo`, `redo`, `history_goto`, `history_clear`, `history_limit_set` that drops states, `new`, `open`
  and `import_*`. It does not move for a failed call, an edit that leaves the document unchanged, reads, renders, exports, or previews (`value_set`, `values_set`, `animation_seek`, `motion3_seek`, `physics_step`,
  `live2d_parameter_set`). `poseRevision` counts the preview changes too.
- Send `expectedRevision`, the `revision` you last read, with every edit in a shared session. A person or another agent may have edited since. A stale value fails with `revision_conflict` and
  `details {expected, actual}`, and changes nothing. Read the target again before you retry.
- Some tools require it: `history_goto`, CAN3 key, handle, curve-type, parameter-curve, track and scene edits, CMO3 form, name and user-data edits, and `live2d_physics3_edit`. Without it on the other tools the edit is unguarded.
- `new`, `open`, imports, `host_shutdown` and `editor_quit` refuse unsaved changes with `unsaved_changes`. Save, or pass `discardUnsaved: true` with the matching `expectedRevision` when the user wants that.
- DepthDraw and the split draft have their own counters (`snapshot.depthDraw.revision`, `snapshot.partSplit.revision`; `split_open` answers the draft's). They are not the document `revision`.

## Undo and redo

`undo {}` and `redo {}` (D twins `EditCommand_Undo`, `EditCommand_Redo`) step the shared history; `history_summary {}` shows `position`, `count`, `limit` and every state's label; `history_goto` jumps with a
revision check. Any new edit drops the redo states. `new`, `open` and `import_*` reset history to one state. Preview tools add no history. After an undo, re-read: UUIDs created by the undone edit are gone.
Details and verified behaviour: [families/history.md](families/history.md).

## Family maps

[Standalone automation](../../../doc/standalone-automation.md) lists the independent MCP and live ACP
checks per family. Use `tools/verify-acp-agent.py --no-agent` for scripted checks or
`--local-operator` to connect an existing local agent to isolated test projects. Check the
scope in each row before relying on a particular tool or format.

Each map has the Explore/Read/Act/Confirm sequence for its family, a table of tools with minimum arguments taken from the manifest, and gotchas. "Run" means the sequence was executed against
`soul2d-core --mcp-port` on a scratch document under `build/verification/operate-skill/` (generated PNGs and hand-written files only), or by `tools/verify-acp-agent.py` on synthetic fixtures in a temporary directory, and the map corrected to match; "manifest only" means it was written
from the manifest and source descriptions and not executed. A "Not run" line inside a map lists the tools of a run map that were not exercised.

| Map | Covers | Tool rows | Status |
| --- | --- | --- | --- |
| [nodes-inspector](families/nodes-inspector.md) | `node_*`, `NodeCommand_*`, `Node_*`, `Inspector_Apply_*` for nodes | 82 | run |
| [mesh-deform](families/mesh-deform.md) | mesh edit and select, keypoint deform edit, welds, INX brush strokes | 13 | run |
| [automesh](families/automesh.md) | `automesh_generate`, `automesh_preset_*`, `cv_analyze` | 5 | run |
| [deformers](families/deformers.md) | Grid, Path, MeshGroup, recognition and generation | 32 | run |
| [parameters-bindings](families/parameters-bindings.md) | parameters, groups, links, bindings, keypoints, `value_set`, `values_set`, flip pairs, default form lock | 52 | run |
| [animation](families/animation.md) | INX animations and keys | 76 | run |
| [depth-map-draw](families/depth-map-draw.md) | depth values, depth operations, DepthDraw layers, PSD depth import, heat map | 41 | run (PSD import and several DepthDraw tools not) |
| [depth-bones-rig](families/depth-bones-rig.md) | DepthRigRoot, bones, sources, posing, MMD, glTF rig and mesh import | 47 | run for create, skeleton, bones, sources, influence rule, drag; rest manifest only |
| [physics](families/physics.md) | SimplePhysics (INX) | 18 | run for `physics_set`, `physics_step`, `physics_reset`; two `Inspector_Apply_SimplePhysics*` names run, the rest inferred |
| [import-merge](families/import-merge.md) | `import_*`, `merge_*`, PSD and Krita plans, runtime models, model templates | 20 | run for images and INP; see the map for other formats |
| [split](families/split.md) | `portrait_generate`, `illustration_providers` and `split_*` | 13 | run |
| [atlas-export](families/atlas-export.md) | atlas planning, INP/Iki/image/frame/GIF/video/glTF export, codec probe, command preview, collect | 20 | run except video; shared reads have focused tests |
| [textures](families/textures.md) | `texture_get`, `texture_set`, `texture_export`, `texture_replace`, texture clean-up, `image_process` | 9 | run except premultiply, `texture_set`, `texture_export` and `texture_replace` |
| [history](families/history.md) | undo, redo, goto, limit, clear | 8 | run |
| [session](families/session.md) | `new`, `open`, `save`, `snapshot`, `edit_batch`, `wait_for_change`, finding tools, recovery, ending the host, metadata, extension data, retained Flip Session Save, repair | 25 | run except repair and fake layer names; retained Flip checks use owned App/HTTP/stdio/ACP fixtures |
| [render-scene](families/render-scene.md) | `render`, `bounds`, `evaluate`, `scene_*`, `model_statistics`, screenshots, `view_*`, `sketch_snapshot` | 19 | run |
| [motion3](families/motion3.md) | Motion3 import, bind, sample, seek, edit, fades, pose switches, export (`motion3_*`, `Motion3Command_*`) | 27 | run on INX; CMO3 paths manifest only |
| [live2d-authoring](families/live2d-authoring.md) | CMO3 source reads, form vertex, opacity, draw order, colour, rotation, blend, ArtPath point and brush edits, reparenting, copying, deletion, renaming, ID changes, parameter creation and ranges, keyform keys, user data, display information, physics and user data export, motion reflection, INX conversion, runtime model reads | 48 | run for `live2d_parameter_edit`, `live2d_physics3_read` and `live2d_physics3_edit` (tools/verify-acp-agent.py); rest manifest only |
| [live2d-animation](families/live2d-animation.md) | CAN3 read, attach, preview, key insertion/deletion, Image/Guide point edits and insertion/deletion, handle, curve type, Sound volume, linked media sampling, channel, parameter curve, resource, track and scene edits | 37 | key, parameter-curve and track MCP proofs; fixed-volume backend/controller/accessible egui/HTTP tests; `live2d_animation_key_add` run by tools/verify-acp-agent.py; other entries narrower tests |
| [live2d-expression](families/live2d-expression.md) | expressions and `live2d_parameter_set` | 6 | run (tools/verify-acp-agent.py) except `fades: true` and `Live2DCommand_ParameterSet` |
| [live2d-physics](families/live2d-physics.md) | Physics3 runtime | 5 | run (tools/verify-acp-agent.py) |
| [live2d-pose](families/live2d-pose.md) | Pose3 runtime | 3 | run (tools/verify-acp-agent.py) |
| [editor-state](families/editor-state.md) | editor window state: selection, armed parameter, tool, camera and per-view sync, Parameters filter/bookmark/clip selection, native parameter name-or-ID filter, selection overlays, background, Part menu sorting, About, Welcome and Command Browser visibility, explicit contents, editing and native actions, Texture Viewer visibility/Slot/Zoom/loading, address dialog and clipboard queue, grid, guides, physics preview, Solo, animation overlays, real-time and Lightweight playback, Timeline zoom, panels, layout reset, workspaces, crash recovery and Keep for later, settings, shortcuts, nonsecret coding-agent lifecycle observations, current-turn Cancel, retained-run Stop, opt-in, unsent draft, Start, New session, external Send and conditional external Quit, explicit Object/Forms/Motion3 input discard and retained Flip Pairing opening, explicit contents, editing and Cancel, the whole state, dialogs, drafts and autosaves (`editor_*`) | 64 | See the family map for verification scope; individual panel checks use `tools/verify-editor-panel-state.py` |
| [studio](families/studio.md) | the live VTuber avatar: `studio_*` for status, picture, pose, movement, speech, looks, recording, broadcast, devices, guest | 17 | run against `soul2d-core --studio --headless` and through a core host; `studio_devices start`, `studio_guest` and a live broadcast not |

Choices of grouping. File and session tools, rendering and the `split_*` tools have maps of their own. "Mesh and deform" is one map;
"textures" and "history" are separate. `editor-state` is its own map because its tools act on the editor window, its recovery snapshots and its settings file, and need `soul2d-editor`. Motion3 serves INX and CMO3 with one tool set, so it has its own map beside the Live2D ones. `live2d_parameter_set`
sits in live2d-expression because it is the same session-only runtime state; `live2d_form_set_*` sit in live2d-authoring, `live2d_model_attach` in live2d-animation. Tool rows count table rows, so
a cross-listed tool (for example `node_mask_edit`, `mesh_mirror`) counts in each map that lists it.

## Keeping the maps true

[tools/verify-operating-skill.py](../../../tools/verify-operating-skill.py) exits non-zero and lists names when a manifest tool is in no map, a map's table lists a name that is not in the manifest, or the "Tool rows" number above is not the number of tools the map lists. It runs from
`tools/verify-command-manifest.sh`. When you add a tool, put it in the table of its map (first cell, backticked, aliases separated by ` / `) and run both scripts. When you change what a map says,
run the sequence against a headless host and keep the "Verified" lines honest; do not mark a map run if it was not.

Related skills: `verify-soul2d` (prove changes to the soul2d code, GUI-free), `split-illustration` (the full split workflow).
