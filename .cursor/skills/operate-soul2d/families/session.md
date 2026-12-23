# Session, files and document maintenance

Status: run live against the headless host (`new`, `open`, `save`, `FileCommand_SaveFile`, `snapshot`, `puppet_meta_set`, `extdata_set` / `extdata_get`, `tool_regenerate_node_ids`, `CommandScopeCommand_GetCurrentCommandScope`). `tool_repair`, `tool_generate_fake_layer_names` and `FileCommand_OpenFile` are written from the manifest only.

Retained Flip Session Save is editor-only; its focused egui/App, Client HTTP, persistent stdio host and owned-fake ACP checks are separate from headless, physical GUI, vendor and real-provider acceptance.

The session owns one document at a time (INP/INX, or a native Live2D CMO3/CAN3 where the tool says so). `new`, `open`, `recovery_restore` and the `import_*` tools replace it; everything else edits it.

## Sequence

1. Explore: `snapshot {}` is the whole state (model, `values`, `history`, `revision`, `modified`, clipboards, `depthDraw`, `partSplit`, `views`). The cheaper read is `resource://soul2d/document/state`
   (`revision`, `canUndo`, `canRedo`, `documentFormat`, `modified`, `values`).
2. Act: `new {}` blank INX; `open {path}` INP/INX or supported CMO3; edit with the other families; `save {path}` writes atomically.
3. Confirm: `save` answers `{path}`; `open` the file in a scratch host and compare, or `export_inp` for a runtime file (atlas-export.md).

## Tools

| Tool | Purpose and minimum arguments |
| --- | --- |
| `new` | `{model?}` empty model or a supplied one; a supplied model without `nodes` fails with "model is missing nodes". |
| `open` / `FileCommand_OpenFile` | `{path, discardUnsaved?, expectedRevision?}` / `{file}` INP, INX, CMO3, CAN3; history becomes one empty state. Unsaved changes refuse it with `unsaved_changes` until you save, or pass `discardUnsaved: true` with the current `expectedRevision`. `new` and the imports do the same. |
| `save` / `FileCommand_SaveFile` | `{path, mark_saved?}` / `{file}`. The D forms use `file`, not `path`. |
| `snapshot` | `{}` read only. |
| `edit_batch` | `{edits:[{tool, arguments, as?}], label?, dryRun?, expectedRevision?}` up to 256 document edits as one undo step, or none of them. `{"$ref": "hand", "path": "/created/0/uuid"}` in the arguments of a later edit stands for a value from the result of the edit named `as: "hand"`. Not `undo`, `redo`, `history_goto`, `deform_continue` or `deformer_accept_recognition`. A brief reply lists only the edits that made something or have an `as`. |
| `wait_for_change` | `{sinceSeq?, types?, timeoutMs?}` waits up to 30 s (default 10 s) for an edit, preview value, selection, playback, dialog, draft, job or Studio event. Answers `{seq, events, reset, timedOut}`. Pass `seq` as the next `sinceSeq`. `reset` true: read the state again. |
| `tool_search` | `{query?, effect?, limit?}` finds tools by what they do. |
| `tool_describe` | `{names:[...]}` the full definition of up to 20 tools. |
| `tool_call` | `{name, arguments?}` runs a tool that your client does not list, for example on a host started with `--tools core`. |
| `recovery_list` | `{}` the snapshots of unsaved work that hosts and editors left behind, newest first. A running host also has one while its document has unsaved changes. `soul2d-core` only; the editor has `editor_recovery_list`. |
| `recovery_restore` | `{id, discardUnsaved?, expectedRevision?}` opens one as an untitled document with unsaved changes. Save it under a new path. `soul2d-core` only. |
| `host_shutdown` | `{discardUnsaved?, expectedRevision?}` ends this `soul2d-core` host after its answer. The editor closes with `editor_quit`. |
| `puppet_meta_set` | `{property, value}` one undo step: `name`, `artist`, `rigger`, `contact`, `licenseURL`, `copyright`, `reference`, `preservePixels`, `pixelsPerMeter`, `gravity`. |
| `extdata_set` / `extdata_get` | `{key, base64}` (`null` removes) / `{key}` named payload of the INX extension section; `set` answers `{bytes, changed, present, key}`. The stored flip-pair list is key `com.inochi2d.creator.FlipConfig`, base64 JSON array of `{uuid1, uuid2}`. These do not open, read or edit the separate retained Flip owner; its typed native coordinator uses the same Session storage operations. |
| `editor_flip_pairing_save` | `{expectedRevision,expectedViewIdentity}` from editor state admits native Save of the captured retained Flip owner. Normalizes a cloned proposal; empty removes FlipConfig; changed bytes make one undo entry, identical bytes make none. Source files are not saved. Every ACP occurrence needs original human Allow once, including empty Save. Exact local reply and final document/view/invocation checks precede the fixed Session write. Other drafts/dialogs remain protected. `saved` releases only its exact confirmed owner; `save_refused`/`save_unknown` keep inputs, and `saved_owner_retained` distinguishes a known write. No automatic retry or dialog answer. |
| `tool_regenerate_node_ids` / `ToolCommand_RegenerateNodeIDs` | `{}` new UUID for every node, references rewritten; answers `{regenerated}`. Invalidates every UUID you hold; re-list. |
| `tool_repair` / `ToolCommand_AttemptRepairPuppet` | `{}` full repair; also regenerates node UUIDs. |
| `tool_generate_fake_layer_names` / `ToolCommand_GenerateFakeLayerName` | `{}` set every Part's layer path to `/name`. |
| `CommandScopeCommand_GetCurrentCommandScope` | `{}` available commands; the Rust host always reports the normal scope. |

## Gotchas

- Verified: a batch that created a Node and moved a Part under it with `$ref` raised `revision` by one, and one `undo` took both back. A batch whose second edit failed changed nothing and named that edit in `details.index`.
- Verified: `soul2d-core` keeps a recovery snapshot of unsaved work, written once a minute and removed after a save (`--no-autosave` turns it off).
- Verified: `save` and `open` round trip: the opened document had the saved Part and no history.
- Verified: `snapshot.revision` never decreases inside one host process; `new` and `open` add one.
- Verified: `save` to `scratch.inx` and `FileCommand_SaveFile {file}` both wrote the path given. `export_inp` forces `.inp` (atlas-export.md); use `save` for the editable `.inx`.
- Tool results are not always the changed thing: some answer `{created}` or `{updated}`, some a full snapshot. Never assume a UUID, read it from the reply or `nodes_list`.
- Resources: `resource://vsoul/snapshot`, `resource://vsoul/parameters`, `resource://vsoul/nodes` are legacy-named listings of the same data.
