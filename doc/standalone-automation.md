# Standalone editor and agent verification

[GUI operations](gui-operation-inventory.md) · [MCP API](mcp_api.md) · [Operating Skill](../.cursor/skills/operate-soul2d/SKILL.md)

## Live operator run

On 2026-12-12 a Codex session operated the 23 Skill families in separate ACP turns on Linux x86-64.
The [local operator adapter](../tools/acp-local-operator.py) delivered each prompt, forwarded the operator's
individual MCP requests to the authenticated server offered in `session/new` and reported tool updates.
There is no model or workflow implementation in the adapter. The operator read the family maps and
intermediate results, including UUIDs, revisions and render bounds. The first 22 families used the core
host. The editor-state turn used the production desktop ACP client under Xvfb. Only test fixtures were used.

[The harness](../tools/verify-acp-agent.py) separately tried each setup without the target edit, ran a
scripted client and checked the operator's result from a second client. All 23 negative controls failed
their target check as expected. All 23 scripted and all 23 operator workflows passed. The operator runs
included 302 completed requests, including resource reads. The first animation and automesh attempts
failed the zero-error condition because of incorrect resource paths. Both were repeated from scratch
using `resource://vsoul/snapshot` and `resource://soul2d/resources/2` respectively. The table counts only
the final runs. History was repeated to check the fresh undo stack after reopening.

The first numeric column counts ACP requests to MCP. The second gives the number of distinct colors
in the resulting 64 × 64 PNG, decoded independently with ImageMagick. A single color proves only file
production. In particular, fixtures without painted geometry cannot demonstrate visible deformation.
See the [illustration measurements](illustration-quality.md) and [conversion checks](format-conversion-map.md)
for comparisons on rendered subjects. CAN3 uses a separate render setup after persistence. The editor
view is confirmed through the editor resource, not inferred from a core render.

| Skill family | Calls | Colors | Reopened | Values checked across the edit and reversal |
|---|---:|---:|---|---|
| animation | 12 | 1 | INX | Restored original clip name and length 60, then renamed and set length 90 |
| atlas-export | 14 | 9 | INX | 16 × 16 mapping moved from (0,0) to (5,7), restored and exported as INP |
| automesh | 15 | 24 | INX | Face went from 4 to 25 vertices, back to 4, then 49 |
| deformers | 12 | 1 | INX | Restored two grid axes with two entries each, then set both to −1, 0, 1 |
| depth-bones-rig | 14 | 1 | INX | Rest tail Y went from 10 to 20, back to 10 and then 20 with translation X = 3 |
| depth-map-draw | 16 | 1 | INX | Removed the depth array and reapplied four values within 0.001 of 0.6 |
| editor-state | 14 | 9 | View only | Selected face, toggled the grid on, off and on at 25, enabled Solo and zoomed to 3 with unchanged revision |
| history | 14 | 1 | INX | Rename, undo, redo, check name and a fresh history after reopening |
| import-merge | 12 | 6 | INX | Added, removed and restored an extra PNG Part |
| live2d-animation | 12 | 1 | CAN3 | Added frame 5 at 0.8 between 0 and 10, removed and reinserted it |
| live2d-authoring | 19 | 1 | CMO3 | Reverted maximum 2 to 1, reapplied 2 and named the physics group |
| live2d-expression | 12 | 145 | Runtime only | Expression changed −0.5 to −0.2, reset to −0.5 and reapplied |
| live2d-physics | 11 | 76 | Runtime only | Reset cleared the evaluated values and returned 1, stabilization with wind yielded −1 |
| live2d-pose | 10 | 59 | Runtime only | Root and alternate opacities switched, reset and switched again |
| mesh-deform | 13 | 9 | INX | Undid the binding, then keyed four vertices with X translation 6 |
| motion3 | 15 | 1 | INX | End value 10 changed to 5, reverted and reapplied, checked the exported motion |
| nodes-inspector | 11 | 1 | INX | Renamed a node, restored its old name and renamed again |
| parameters-bindings | 11 | 1 | INX | Reversed and repeated the parameter rename |
| physics | 13 | 1 | INX | Restored gravity 1, then set 2.5 and stepped the simulation |
| render-scene | 12 | 77 | INX | Undid a snapshot, recreated it at opacity 0.5 and hid the original face |
| session | 12 | 1 | INX | Restored blank metadata, then set name and artist |
| split | 16 | 9 | INX | Applied a 256-pixel manual Part, removed it and restored it |
| textures | 12 | 5 | INX | Replaced width 16 with 32, undid and repeated the replacement |

## Additional desktop operations

A separate live ACP turn against the production Linux editor opened the Command Browser, selected
`EditCommand.Undo`, read the prepared command, then issued `editor_command_browser_run_edit`.
The test harness simulated three separate **Allow once** decisions in the isolated window. The
operator confirmed `applied` on attempt 3, the closed window, history position 2 → 1, revision
3 → 4 and the restored node name through both `nodes_list` and its MCP resource. The test fixture
made no file writes through ACP. The [App tests](../rust/src/editor_ui/browser_tests.rs) cover
refusal, stale input, cancelled delivery and literal drafts. The native and remote action tests
use the same 14 sets of result assertions. The desktop split and recognition runs are recorded
separately with their [per-Part scores and rendered poses](illustration-quality.md).

Another live turn used the production editor's `editor_playback_control` on a blank INX clip
named `Walking`. The operator made 18 successful ACP calls including state and history reads.
The desktop clock moved from frame 0.59 to 26.89 while looping. A second run paused at 39.88245
and two successive snapshots agreed, including after the loop flag was restored to false. The
revision stayed at 2 and the history at entry 1 of 1. This checks the clock and control path.
Run the editor tests matching `playback_control` for scene selection, Motion3 selection, revision
and target refusals, pausing, resuming, whole frames and stopping at the end of a scene.

The inventory review also checked 11 MCP calls in a fresh production editor on X11.
After each call, the corresponding field of `resource://soul2d/editor/state` agreed with
the tool reply and the entire document snapshot stayed unchanged. The five view controls were
`editor_camera_set` (mirror on and off), `editor_viewport_set` (change and reset background),
`editor_grid_set` (spacing and RGBA color), `editor_guides_set` (snap, default and line colors,
memos and recoloring) and `editor_timeline_zoom_set` (2, 0.5, 10 and 1). The Point tool test
`a_dragged_vertex_adheres_to_a_guide_and_shows_it_attached_until_release` covers snapping.
Zoom 1 restores the normal scale. Fitting a specific work area automatically remains unavailable.

An additional production editor turn used the [17-frame CC0 animation](format-conversion-map.md#active-can3-and-its-attached-model--animated-inx).
The operator made 13 successful ACP requests. After explicitly attaching the runtime package,
the operator read back frame 8 with both face angles at zero and Eyes at 0.75. A dry run of
`live2d_convert_inx` reported three lanes, 51 keys and one Part opacity lane. The test harness
simulated **Allow once** for a new file in the isolated fixture directory. The write returned
the same report and produced the same INX bytes as the independent HTTP run. The editor remained
paused at frame 8 with the original model, history, clean flag and revision 2.

A separate editor opened only the exported INX in a fresh directory. In 12 further local ACP
requests, the operator read state and history, called `animation_seek` at zero, then used
`animation_advance` for 8/24, 8/24 and 1/24 seconds with looping enabled. Each compact reply
contained the 37 parameter values, playhead, format and revision. At frames 0, 8, 16 and 0
the operator rendered into the reply at 759 × 410 using the desktop test's bounds.
All four PNGs matched the corresponding [desktop test](../tools/verify-editor-model3.py)
renders byte for byte. The loop restored all 37 initial values. History stayed empty at revision
1, the INX bytes were unchanged and the editor exited normally.

## Repeat the verification

Build the three binaries. Run the scripted checks separately. Use an isolated settings directory and
an available display for the editor. On Linux the command below uses Xvfb.

```sh
./tools/build-rust-core.sh --locked --features gui --bins
work=$(mktemp -d)
export INOCHI_CONFIG_PATH="$work/config"
xvfb-run -a python3 -I tools/verify-acp-agent.py --core out/rust/debug/soul2d-core \
  --njc out/rust/debug/njc --editor out/rust/debug/soul2d-editor --no-agent --out "$work/scripted"
```

For a live run on Unix, keep the same test environment. Replace `--no-agent` with
`--local-operator "$work/live" --model "name of the active operator"` and write into a fresh output
directory. To run one family add `--families history` or another row name. The existing agent can
read its prompt from a second terminal on the same account.

```sh
echo '{}' | python3 -I tools/acp-local-operator.py --connect "$work/live"
```

Supply one JSON object on stdin per connection. For example, use the returned turn value in
`{"turn":"...","method":"tools/call","params":{"name":"history_summary","arguments":{}}}`.
Read each result and send the next request. Answer with `{"turn":"...","done":"observed result"}`.
Each successive turn gets a different identity. Inspect `run-<family>.json` for the independent checks.
Without an existing operator, use `--no-agent`. Omitting both options selects the separately configured
Claude CLI and may incur charges.

The socket gives its holder the offered MCP access during the active turn. Use a new private directory
(mode 0700) in a trusted local account. The adapter accepts a single loopback endpoint and never forwards
its credentials to the operator. Do not put secrets or image bytes in final messages or transcripts.
The test host presets its own ACP command in isolated settings. Approval replies, enabling an image
provider, accepting recognition and accepting an automated split remain human controls in production.

Family checks exercise representative tasks. They do not demonstrate equivalence to every historical
menu item or every platform. Native editor operations added later have separate tests, including typed
Command Browser actions, revision-bound illustration drafts and the checks listed in the inventory.
