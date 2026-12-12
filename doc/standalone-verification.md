# Standalone Live2D workflow checks

On 12 December 2026 we tested creation, posing, playback and re-editing in Soul2D without
installing Cubism Editor or its SDK. The deliverable for an artist is an editable INX project.
The [acceptance scope](acceptance-scope.md) separates that goal from recreating a vendor project
or matching the output of a second application. The checks below use synthetic data or the
attributed CC0 examples linked from each report. No private model is needed.

Start with [layered artwork or a runtime model](../user-doc/tutorial/en/03-standalone-model.md),
[a single illustration](../user-doc/tutorial/en/05-illustration.md) or
[a stroke](../user-doc/tutorial/en/04-brush-strokes.md).

## Reproduce the checks

From the repository root, fetch dependencies once. The following build and tests then run offline.

```sh
cargo fetch --locked --manifest-path rust/Cargo.toml
./tools/build-rust-core.sh --locked --all-targets --features gui
cargo test --locked --offline --manifest-path rust/Cargo.toml --target-dir out/rust --features gui --no-fail-fast
python3 -I tools/verify-model-workflow.py
python3 -I tools/verify-model-objects.py
python3 -I tools/verify-strokes.py
python3 -I tools/measure-linked-conversion.py --check-limit
python3 -I tools/verify-animation-media.py --core out/rust/debug/soul2d-core --njc out/rust/debug/njc --check-video
python3 -I tools/verify-physics3-edit.py --core out/rust/debug/soul2d-core --njc out/rust/debug/njc
./tools/verify-command-manifest.sh
```

Use FFmpeg for the audio and video check. Run the extra desktop tests under X11 with Xvfb,
Xauth, Mesa and ImageMagick. Use a new output directory. The [Rust workflow](../.github/workflows/rust-core.yml)
also runs the four-color source, Forms panel and native preview checks.

```sh
xvfb-run -a -s '-screen 0 1600x1000x24' python3 -I tools/verify-editor-inx.py --output out/inx-window
```

The [integration tests](../rust/tests/core.rs) include source edits and negative cases.
To rerun one group, append a name filter such as `--test core -- native_deformer_reparent`
to the Cargo test command. Run the four capacity tests separately and sequentially.
The five encoder tests need both FFmpeg and ffprobe.

```sh
cargo test --locked --offline --manifest-path rust/Cargo.toml --target-dir out/rust --features gui --test core -- --ignored --test-threads=1
cargo test --locked --offline --manifest-path rust/Cargo.toml --target-dir out/rust --features gui --test export --test animation_audio real_ffmpeg -- --ignored
```

Two other ignored tests require specific licensed CAN3 and physics files. Those corpora
were unavailable. They are excluded from these results. See the linked sections for live ACP,
the two illustration references and source/runtime comparisons. A scripted result, a window
capture and a live agent run answer different questions. Each report identifies which ran.

## Models and artwork

### 3 and 19. Split and recognize an illustration

[All 27 before and after scores](illustration-quality.md) include the early prototype, the current
automatic split, the reviewed split and the two naming passes on anonymized meshes. The minimum
reviewed visible-mask IoU was **98.77%** for the bust and **92.80%** for the full body. Reassembly
changed zero of 363,168 RGBA pixels. The neutral pose, head rotation, face turn and hair motion
survived reopening. Only these two examples were scored. Corrections used operator inspection and
feedback. Approval was simulated on controlled fixtures. Applying a change in the product still
requires explicit review. The local provider needs host consent and makes no network or paid calls.
Reordering a plan checks the cost of the new overlay before replacing the draft.
The rig checks include hidden ancestors, drawing order at tied depths and a refusal
when a one-cell grid cannot produce the requested face turn.

### 4. Build a model from individual images

[The object check](../tools/verify-model-objects.py) starts with an empty INX document. It adds
three PNGs and a group, creates a grid under a pivot, keys rotation and links two corners with a
reciprocal weld. It checks changed geometry, stale and invalid edits, removal, Undo and Redo.
Another process reads the saved project after the source PNGs move and compares both renders.
Use the INX weld controls to create a connection. Imported Glue is evaluated separately.
The refusal checks include a cycle through a Composite mask, removal of a mask
source still in use and a copied Part whose texture slot changed after Undo.

### 5. Change a base pose and preserve a blend target

The `native_blend_shape_base_edits` and `native_morph_grid_edits` tests change the default form,
recalculate the delta to the same authored target, edit an independent axis and check the sampled
pose on disk. They protect the default and last keys, enforce parameter limits and test history.
Moving the default to another stored key allows removal of the previous default in
the same edit session. A form shared by multiple grid cells cannot be edited in isolation.
Legacy linear grids can be edited. Ambiguous target relationships and unsupported generated data
remain protected. See [native editing](live2d-authoring.md#native-session-editing).

### 6 and 11. See composition and stroke edits in the editor

The [object](../tools/verify-model-objects.py) and [stroke](../tools/verify-strokes.py) checks
compare pixels with independent color and shape expectations. [The X11 replay](../tools/verify-editor-inx.py)
also sends the edits over MCP to two fresh production editors. At zoom 12 it compares uniform
regions against the corresponding rendered PNG over the window background. It evaluates the
gradient independently at 88 window pixel centers to account for the different render sizes.
The tolerance is two levels per RGB channel.

| Views | Samples | Foreground samples | Largest channel difference |
| --- | ---: | ---: | ---: |
| 11 model poses and material settings | 10,273 | 3,203 | 0 |
| 11 stroke views | 11,244 | 1,276 | 1 |

After the mask threshold fix, the interpolated brush pose had 168 uniform foreground
samples, up from 134. Across all stroke views, 11,188 samples matched exactly and
56 gradient samples differed by one level in this local X11 run.

The views cover multiply and screen colors, opacity, alpha composition, mask inversion, offscreen
grouping, a keyed rotation, stroke interpolation, vertex motion, a scaled image brush and masks
on a traced Part after manual point replacement. A temporary pose uses the live parameter
controls. Restoring the values must reproduce the complete prior snapshot. These screen
samples do not check every edge or every button.
The separate stroke test checks linked and repeating controls and an exact alpha
threshold. Two poses match after INP export and reopen with a hidden mask source
and a brush image. Both also match when a separate Part is packed into an atlas.
[INX strokes](../user-doc/tutorial/en/04-brush-strokes.md) are editable.
A stored source ArtPath has separate point and brush editing limits and no native stroke renderer.

### 10. Start with a layered PSD

[The model workflow](../tools/verify-model-workflow.py) compares the original layer composite
with the initial render, including odd layer sizes. It generates the meshes, face and hair controls,
and a 25-frame clip. It detaches the PSD, opens the INX in another process and verifies four
frames and the exported loop. The neutral frame matches the input pixels both after
rigging and after reopening. Separate import tests exercise hidden and translucent
groups, a two-pixel-wide layer and refusal of a file without usable pixel layers.
The [tutorial](../user-doc/tutorial/en/03-standalone-model.md)
includes the GUI steps and the command to keep a copy of the project and GIF.

## Animation and pose editing

### 7. Build an animation from scratch

[The media check](../tools/verify-animation-media.py) creates keyed geometry, image motion,
a guide and a WAV with volume changes. It verifies the sampled channels, Undo/Redo, reopening
and decoded video and audio. A second document exercises linked image, guide and sound tracks.
Across two local runs before and after the preview changes, the decoded RGB bytes
of all 60 frames at 128 × 64 matched, as did the 8,192 decoded mono samples at 8 kHz.
This compares the two exports on one host. Vorbis itself is lossy.
[Playback and export](live2d-authoring.md#animation-editing-without-cubism) distinguish editor
guides from delivered frames. Linked-project volume keys belong to Soul2D. Imported CAN3 sound
tracks retain fixed volume.
The fractional timing check advances the timeline by 7 frames at 60 fps and
55 frames at 16 ms per frame. In the second export the rate rounds to 62 fps.
The audio level changes at sample 7,097 of the 8 kHz recording.

The [CAN3 track check](../tools/verify-can3-tracks.py) removes an effect stored separately
when only one track owns it. It compares the saved XML byte for byte with the expected deletion.
An extra reference or a shared ancestor blocks deletion and leaves the document, history and
file unchanged. Linux CI also exercises [scenes](../tools/verify-can3-scenes.py),
[parameter curves](../tools/verify-can3-curves.py) and [part curves](../tools/verify-can3-part-curves.py).

### 8. Import a model and its animation

[The conversion report](format-conversion-map.md) describes source and runtime readers,
hierarchy and mask handling, sampling limits and omitted effects. At quarter-step density,
all 198 stored face and mouth combinations matched the runtime vertices in the reopened INX.
The other 518 poses had maximum differences of 0.941583 and 0.152117 model units for the two
pairs. All ten selected images matched. [The animation check](../tools/verify-model-animation.py)
links a model explicitly, edits two controls and a Part opacity, then converts 17 frames.
Separate runs with a runtime package and a CMO3 each produced three lanes and 51 keys.
The largest vertex difference was 0.623168 units. All five images per run matched the
corresponding input. Inspect the loss report before exporting. Keep the source
for unconverted behavior such as physics, controller logic and events. The check
also inspects the loop and tag record and the two lists of unbound Part curves.

[The desktop replay](../tools/verify-editor-model3.py) opens the exported file by itself.
In both the debug and release editors, all 42,197 opaque samples across four views
matched the CPU render within one RGB level. Returning to frame zero restored the
entire viewport. Each run captured three distinct images during playback and twice
read the same image after pausing.
The project bytes, history and clean state were unchanged. This exercises the transport
and visible poses. It does not measure sustained frame rate.

### 12. Change a deformer parent

The `native_deformer_reparent` tests cover detaching to the canvas, reflected chains, keyed
and nested warps, descendant poses, Glue, failure recovery and subsequent edits. The
[editing contract](live2d-authoring.md#native-session-editing) uses a per-coordinate
tolerance of 0.000001 at stored poses. The nonlinear triangle test also compares rendered
pixels. Both stored keys matched exactly. The largest intermediate position difference was
1.25 units. Undo and a separate reopen reproduced all five pre-edit and post-edit samples
respectively. Where a child has additional keys or a near-singular parent, the
move must preserve its stored coordinates or leave the entire model unchanged.
Check the motion between keys.

### 13 and 15. Bend or reflect a key

The [path controls](cubism-feature-ledger.md#geo19-model-editing-contract) act on a chosen
ArtMesh or Warp form. INX supports reusable path deformers. The [reflection controls](cubism-feature-ledger.md#reflect-motion-between-stored-keys-par20)
use explicit keys and centers. The `keyed_warp_bends` test moves two selected points, reflects
the result vertically into another cell and mirrors a rotation around a sibling's origin.
It checks three Undo and Redo steps and compares the entire saved XML to the expected edits.
The `native_path_bend`, `form_bend_drag` and `reflect_motion` tests cover pinned ends,
controller preservation, preview, asymmetric keys and wrong-space refusals.
They include the first segment of a two-point path and endpoint selection on a
self-intersecting path.

### 16. Set up physics and check motion

[Physics editing over HTTP MCP](../tools/verify-physics3-edit.py) and the `physics3_` tests
exercise first-group creation, shared settings, presets, guarded edits and export. They check
both editable components of private translation scales. For a source translation output the
X value becomes the exported Angle scale and the Y value remains in the source.
The `physics_y_inputs` test checks Y inputs through editing, export and reopening.
The `physics3_created_strand` test loads the exported file back into Soul2D and checks the
measured angle against the rendered triangle.
Shared translation vectors can be detached for X and Y outputs. The tests check
that reapplying an identical value creates no Undo step and that conflicting
edits and ambiguous element identities preserve the original data.

The [Arch-chan physics check](moc3-layout.md#physics-with-and-without-the-source-project)
also matched all exported JSON fields to the original file. Four combinations of readers
and settings produced the same four output values throughout 30 steps. The runtime-only
editor matched 35,524 opaque samples across four views and returned to the initial pose
on reset. This CC0 example is separate from the licensed corpus test.

## Import, preview and limits

### 1 and 14. Handle format and interpolation boundaries

The [release review](cubism-53-research.md#release-check-on-2026-12-12) and
[successor ledger](cubism-feature-ledger.md#successor-feature-backlog) record the public
evidence and separate missing and untested behavior. `future_source_versions` uses synthetic
unknown CMO3 and CAN3 fields and incompatible structures. It checks preservation and refusal.
It does not claim support for a new schema. The reviewed manuals supplied no complete ellipse
or SNS generation equations. `unsupported_extended_interpolation` checks metadata access
and safe failure during evaluation, rendering and conversion. INX bindings provide independent
Nearest, Linear and Cubic choices. No extrapolated vendor cache is written.
Inserting a key in a linear grid preserves the original text and unknown attributes
of the existing keys. Deleting a referenced element is refused.

### 9. Measure workloads and refuse oversized input

[The capacity measurements](authoring-capacity.md#standalone-linux-measurements-on-2026-12-12)
cover two rounds of 35 fresh release processes and ten desktop runs on the specified
Linux host. A 20,000-key animation peaked at 909.113 MiB in the first round and
909.848 MiB in the [repeat after the preview changes](authoring-capacity.md#repeat-after-the-preview-changes).
Peak desktop playback memory increased. All measured operations met their time and
memory budgets. Refusal kept unsaved work available for recovery. A
[separate conversion check](authoring-capacity.md#linked-animation-conversion)
compared every reopened key up to 20,000. A two-key input exercised the 200,000-key
preview and the refusal of 200,001 output keys.
These are measurements of the listed synthetic inputs. Mixed projects can reach other
limits sooner.

### 18 and 20. Preview a runtime package without the source project

[The regression cases](live2d-authoring.md#soul2d-preview-regression-cases) isolate reflections,
warp extrapolation, shared Glue vertices, fractional ties and wrapped or closely spaced keys.
[The paired check](moc3-layout.md) compares 77 Arch-chan poses in two readers. All 29 drawable IDs,
indices and orders matched. Maximum displacement was 0.000460 model units. The straight RGBA
images differed by up to 36 levels in a channel. Composited over black or white the largest
difference was two. With the same atlas and unchanged runtime geometry, only 8–11 pixels per
image differed and the maximum channel difference fell to one. In 32 static renders with
that atlas, swapping both vertex positions and UVs reproduced the remaining differences
exactly. Switching opacities changed no pixels. The separate runtime-only editor check
sampled 34,102 opaque points across four captures, played, looped and paused the scene,
and refused invalid reattachments. Tests for duplicate Part, deformer and drawable
identifiers and a cyclic parent chain check that failed replacement preserves the
active attachment and the rendered frame.
See [the conversion measurements](format-conversion-map.md#measure-an-imported-model)
for the independently editable INX comparison.

## Desktop and automation

### 2. Operate the shared document

[The operation audit](../tools/verify-operation-inventory.py) reconciled 1,932 rows against 633
manifest tools. There were 1,399 routes, 108 limited mappings, 419 reference entries, two containers,
three human actions and one resource. A route can cover multiple rows. The count measures inventory
coverage and makes no claim of an individual agent test per row.

[The live operator report](standalone-automation.md) lists all 23 operating families,
302 completed requests, negative controls and the separate desktop runs. The production
Command Browser and playback checks exercise shared state, draft and revision guards,
approvals, Undo and clock readback. The editor retains human control over approvals.
Native window close and save check outstanding media, stroke and role drafts,
including panel edits made after opening a confirmation dialog.
The [workspace check](../tools/verify-editor-workspaces.py) restores panel visibility and sizes
after a restart. It waits for the camera to settle after panel changes and checks that a refused
command leaves the full editor state and settings unchanged.
