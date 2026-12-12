# Model conversion

The [model compatibility goal](acceptance-scope.md) is an editable INX
project with the intended poses and animation. Soul2D can also bring in
existing CMO3 models and explicitly linked CAN3 projects through
[lossy conversion](#cmo3--inx-lossy-mode). Inspect the loss report before
using a converted model. Keep the original files.

The table records differences between the formats. Its reverse direction
documents what an interchange writer would have to represent. Writing
Cubism projects is outside the product goal. Creating or animating a new
model in Soul2D requires no such conversion.

| Semantic feature | CMO3/CAN3 → INX obligation | INX → CMO3/CAN3 obligation | Present gate |
| --- | --- | --- | --- |
| Identity | Explicit GUID/attribute-suffix mapping to INX resource IDs | Stable inverse correspondence; no name-based binding | Binding metadata query exists; persistent conversion identity map unresolved |
| Hierarchy | Parts/deformers/meshes and nesting mapped without changing spaces | Reconstruct parent semantics, not merely matching labels | Native scene evaluation/rendering incomplete |
| Geometry | Topology, vertices, origins, transforms and UVs | Preserve drawable shape and editable topology | Coordinate correspondence and deformation mapping unverified |
| Texture assets | Preserve image content, dimensions, atlas/UV associations | Vendor-supported textures/atlas with correct UVs | Extraction is not atlas-authoring parity |
| Draw order | Preserve fractional/evaluated order and group semantics | Reconstruct order and grouped passes | No integer truncation or global-sort approximation |
| Masks | Normal/inverse masks and membership | Reconstruct masks at the correct pass boundary | Native/INX mask equivalence unverified |
| Offscreen | Nested part passes and keyed part colors/opacity | Reconstruct grouped offscreen parts | INX composite resemblance is not a proven mapping |
| Blend | Every COL/ALP obligation including legacy rules | Exact target mode and alpha behavior | Mode names/formulas must not be guessed |
| Parameters | Ranges, defaults, repeat, GUIDs, labels | Scalar/vector mapping with explicit identity | INX vector parameter may need multiple vendor scalar IDs |
| Keyforms | Coupled forms, interpolation, extended caches | Editable equivalent grids/curves and regenerated vendor caches | Linear bounded queries do not establish SNS/ellipse parity |
| Blend shapes | Additive deltas, normal baselines and constraints | Editable morph forms/constraints | No baking away editable morph semantics |
| Deformers | Warp/rotation hierarchy and nonlinear evaluation | Equivalent editable deformer graph | Grid/Path/Bone INX nodes have no approved universal mapping |
| Art paths/glue/skinning | Preserve authoring controls plus evaluated motion | Reconstruct corresponding controls and attachments | Dedicated mapping/probes missing |
| Clip time | Scene FPS, source frames, offsets, clip bounds | Explicit seconds/frame rational conversion | INX timestep is not automatically CAN3 FPS/offset semantics |
| Curves | Anchors, handles, interpolation modes and negative frames | Reconstruct curves without resampling away editable handles | Raw CAN3 key edits are not a curve converter |
| Multi-track project | Scenes, linked models, background/audio/group tracks | Reconstruct project and explicit asset links | INX animation map alone lacks a proven full-project representation |
| Form animation | Object-local animated geometry and exposure timing | Reconstruct editable FA tracks for each target object | Dedicated mapping missing |
| Controllers/fades/events | Controller targets, fade composition, events/bookmarks | Reconstruct project behavior and runtime export semantics | No silent dropping of editor-only structures |
| Physics/pose/MotionSync | Definitions, ordering, baking provenance | Vendor-equivalent configuration/evaluation | INX physics or Motion3 presence is not full vendor parity |
| Depth/bones/2.5D | Retain any representable incoming equivalent explicitly | Preserve INX-native depth/bone/constraint behavior | No approved lossless Cubism mapping; explicit refusal pending design |
| Unknown source fields | Retain opaque data and identify missing semantic support | Preserve extensions without presenting ignored data as implemented | Same-format byte preservation is necessary but insufficient |
| Editor state | Preserve required authoring workflow data where representable | Reconstruct editable workflow state, not screenshots | Separate UI workflow and persistence probes required |

## Verify a conversion

Hash the inputs. Convert to a fresh path and reopen the INX project in Soul2D.
Compare the mapped identities, poses and animation samples. Edit the converted
model, undo and redo the edit, save and reopen. Repeat the comparisons and
verify the original hashes. Keep the loss report with the results.

Same-format edits must retain unedited unknown XML, container sections, images,
opaque INX tails and unrelated key/control metadata. Do not use full-file equality
to reject documented vendor normalization, but do retain those raw diffs and
compare exact canonical semantics under a reviewed allowlist. Soul2D's own
untouched-byte claims remain byte-for-byte requirements.

Report unsupported content explicitly. Refuse an unsafe conversion before
publishing an output or changing the active document or history. Retain
save conflict checks and protect the original files.

## Runtime model to editable INX

Choose **File > Import > Import Live2D model...** or call
`import_model3 {path}` with the path of a `.model3.json`. The manifest,
the referenced `.moc3` and the PNGs are sufficient. Keep the referenced
files in the manifest's directory or subdirectories. The reader checks
resolved paths, supported versions and the [attachment limits](moc3-layout.md#attachment-refusal-checks)
before the session is replaced. An import has no project path. Save the
result under a new `.inx` name.

The project embeds the textures and editable Parts. The importer samples
the same scene evaluator used for runtime preview. This includes stored
blend-shape keys. The artist can change the resulting vertices, opacity
and drawing order or animate the imported parameters.

Inspect `imported.runtime.baked`, `warnings` and `notConverted` in the
tool response. `notConverted.runtimeReferences` names additional reference
categories such as Physics or Motions. The importer reads only Moc and
Textures. Use the [runtime preview](live2d-authoring.md) to check the
source rig independently. The imported model can be edited without any
source files or vendor software.

### Linked grids for combined poses

Runtime import enables `combineAxes` by default. The older
`live2d_convert_inx` operation keeps its independent-axis default.
Set `combineAxes` explicitly to select the same mode on either tool.

When two controls appear together on an authored two-axis grid, the
importer samples the combinations of their keys. It also samples the
midpoint of each interval if the expanded grid fits. With linked axes
enabled, use `gridSubdivisions` to request 1 (original keys), 2 (add
midpoints, the default) or 4 (add quarter steps) intervals per span.
The importer allocates the original grids first, then midpoints, then
quarter steps. A warning and `baked.linkedGrids[].subdivisions` identify
reduced sampling when a larger grid exceeds a budget. Points closer than
the normalized key tolerance remain a single key. Each original
control drives one axis of a new INX parameter. Editing or animating the
original controls drives the grid. Edit its cells to adjust the pose at
one combination. The other parameters stay at their defaults during
sampling.

Each parameter can join one pair. The most frequently used pairs take
priority, with parameter IDs breaking ties. A repeated axis, a conflicting
pair or a grid over budget falls back to separate sampling where possible.
`baked.linkedGrids` identifies the new parameters and dimensions.
`notConverted.unpairedAxes` lists skipped pairs and
`notConverted.higherOrderSources` counts grids with more than two axes.
Other simultaneous controls, nonlinear motion between samples, physics
and interactions between several color bindings can still produce
differences.

INX key editing supports up to 256 points per axis. To keep a small file
with many keys from expanding into an unbounded set of poses, conversion
allows up to 4,096 poses and 100 × 1,024² sampled scalar components
(vertex coordinates, opacity, draw order and both RGB colors). A single grid and the
resulting stored motion data each have a 5,000,000-component budget,
matching the order of the source parser's scalar allowance. An import
that cannot fit the required keys fails before replacing the document.

### Measure an imported model

Build the core and point these commands at a local copy of the
[CC0 Arch-chan package](https://github.com/LunaTheFoxgirl/archlive2d/tree/31664b6e5dbdb32fddb7c253b1b559259ed483d2/Live2D).
Keep the referenced files together. Each output directory must be new.

```sh
./tools/build-rust-core.sh --locked
model="Live2D/arch chan model0.model3.json"
python3 tools/verify-model-poses.py "$model" --independent --output out/independent
python3 tools/verify-model-poses.py "$model" --sweep --output out/face
python3 tools/verify-model-poses.py "$model" --sweep --axes ParamMouthForm ParamMouthOpenY \
    --x 1 --y 1 --output out/mouth
python3 tools/verify-model-poses.py "$model" --sweep --subdivisions 4 --pixels --output out/face-4
python3 tools/verify-model-poses.py "$model" --sweep --subdivisions 4 --pixels \
    --axes ParamMouthForm ParamMouthOpenY --x 1 --y 1 --output out/mouth-4
```

The verifier attaches the runtime package to a generated clip and checks
the sampled geometry at frames 0, 5 and 10 against direct parameter
values. It imports the model in another process, saves and reopens the
INX, then compares Part IDs, topology, positions, opacity and order.
`report.json` lists the individual poses and selected PNG comparisons.
The optional `--pixels` flag uses ImageMagick `convert` to compare decoded
RGBA values at 240 × 480. The reported file size includes embedded textures.
Both paths run in Soul2D.

On this package, the independent controls placed a vertex 75.7474 model
units from its runtime position at (30, 30). With linked controls all
3,246 vertices on 29 Parts matched there. Positions at the measured
intermediate poses still differed.

| Controls | Grid poses | Additional poses | Largest grid error | Largest additional error |
| --- | ---: | ---: | ---: | ---: |
| Angle X and Y | 25 | 56 | 0 | 1.114013 |
| Mouth form and opening | 35 | 84 | 0 | 0.552318 |

The order, zSort values and opacity matched for all 200 samples. Each
of four selected grid renders per pair had identical PNG bytes. One
intermediate face render differed. These figures describe this package,
with the other controls at their defaults.

Requesting four intervals per source span increased the total sampled
poses for the model from 176 to 426. The saved INX grew from 5,679,447
to 13,570,945 bytes. The denser sweeps gave the following results.

| Controls | Grid poses | Additional poses | Largest grid error | Largest additional error | Largest error on the original test poses |
| --- | ---: | ---: | ---: | ---: | ---: |
| Angle X and Y | 81 | 208 | 0 | 0.941583 | 0 |
| Mouth form and opening | 117 | 310 | 0 | 0.152117 | 0.080898 |

All 716 poses matched in order, zSort and opacity. Five render comparisons
per pair matched at every RGBA pixel, including the intermediate face pose
that previously differed at 55 of 115,200 pixels. There is still positional
error between keys. These sweeps exercise two controls at a time.

### Active CAN3 and its attached model → animated INX

Open the animation, choose its model resource and call `live2d_model_attach`
with a CMO3 or `.model3.json` and the chosen `resourceGuid`. In a new
Soul2D animation project, `live2d_animation_resource_add` accepts a runtime
package. Link it, create a track and attach it before adding curves.
For a new runtime curve, use the exact attached `modelPath`, the track on that
resource and an ID from `nativePlayback.parameters` or `nativePlayback.runtimeParts`.
Pass `nativePlayback.attachmentId` as `expectedAttachmentId`. The synthetic
root is excluded. Runtime-only channel identifiers are local to Soul2D
projects. They are never added to an imported CAN3 by this operation.

With a CAN3 active, call `live2d_convert_inx` without `animation`. It uses
the applied document edits and the already loaded model, including embedded
texture data. It ignores transient pose, expression, physics and playback state.
Runtime models default to linked axes. CMO3 defaults to independent axes.
Preview the report without `path`. To write an independent copy, pass an
unused path and the preview's `revision` and `attachmentId` as `expectedRevision`
and `expectedAttachmentId`. Reattaching even the same file changes the latter.
The document, its history, preview and source bytes stay intact.

The report uses the lossy mapping below. `animations.resourceGuid` identifies
the only model included. `animations.direction` is `model3+CAN3 -> INX` for a
runtime package. Inspect `animations.skippedScenes`, `lanes`, `partOpacityLanes`,
`animations.notConverted` and `notConverted.runtimeReferences` for omissions.
The `otherModelTracks` list identifies each skipped model track by scene, track and
resource GUID. See [conversion limits](authoring-capacity.md#linked-animation-conversion)
for the sampling and key budgets.
The `uninspected` categories list unsupported capabilities without asserting
their presence. Keep the source files for native hierarchy, deformer, controller,
event, media, physics and unknown data. No reverse writer is implied.

Use the [same CC0 example](#measure-an-imported-model) for two standalone HTTP MCP checks.
Either input works on its own. The runtime check uses the files referenced by the manifest
and never opens the CMO3.

```sh
python3 -I tools/verify-model-animation.py "$model" --pixels --output out/turn
python3 -I tools/verify-model-animation.py "Live2D/cmo3/Arch Chan Model0.cmo3" --pixels --output out/source-turn
```

On 2026-12-12 each run started a blank project and linked one model. It keyed
Angle X from −30 to 30, Angle Y from 30 to −30 and Eyes opacity from 1 to 0.5
over 17 frames at 24 fps. It undid and redid the last key, saved the CAN3 and
explicitly reattached the model in a second process. Conversion with coupled
axes and four intervals per source span yielded three editable lanes with 51 keys
in each case. Both reports flagged physics as omitted. The runtime report also
named the DisplayInfo, Expressions and Physics references.

A third process reopened each INX for comparison with its own input. For each
model, all 17 frames matched in topology, order, zSort and opacity across 29 Parts.
All 3,246 vertex positions matched on every even frame. The largest intermediate
difference rounded to 0.623168 model units in both runs. Frames 0, 4, 8, 12 and
16 had identical PNG bytes and identical decoded RGBA values at 240 × 480 in each
comparison. See the [paired model check](moc3-layout.md#paired-source-and-desktop-measurements)
for differences between the two inputs themselves.

With the INX from the runtime package, the core's one-line JSON replies for frames 0, 8 and
16 were 12,418,114, 12,418,112 and 12,418,115 bytes respectively. Adding
`compact:true` to `animation.seek` reduced these to 689, 687 and 690 bytes
with the same values, frame, revision and format. This measures the
JSONL response including its newline, before any HTTP or MCP framing.

For incremental playback of an INX, send `animation_advance` with `dt` in seconds
and `compact:true`. The response includes the same four fields when a clip is active.
The editor shares the unchanged model with the panels during playback. The regular INX
preview retains up to 64 MiB of decoded textures and mip levels while the texture section
is unchanged. It still evaluates the pose, masks and lighting each time. Replacing that
section, including through Undo or Redo, invalidates the decoded data on the next draw.

To check the exported file on Linux, run the following after the conversion above.
The editor test puts just `turn.inx` into a new directory, checks the visible poses at
frames 0, 8, 16 and 0, then plays and pauses the clip and checks the document history.
The [timing script](../tools/measure-inx-preview.py) runs five fresh core processes.
Pass `--reference /path/to/earlier/soul2d-core` to alternate builds and compare
the SHA-256 of all 17 JSONL replies per run, including six rendered PNGs.

```sh
./tools/build-rust-core.sh --locked --release --features gui --bins
xvfb-run -a -s '-screen 0 1600x1000x24' python3 -I tools/verify-editor-model3.py \
  --editor out/rust/release/soul2d-editor out/turn/turn.inx --output out/turn-window
python3 -I tools/measure-inx-preview.py out/turn/turn.inx
```

On 12 December 2026, the Linux x86-64 host in the [capacity report](authoring-capacity.md#standalone-linux-measurements-on-2026-12-12)
ran the release builds in alternating order. The input was the same 17-frame INX
in each process. All 17 replies per process matched byte for byte across the ten
runs, including full snapshots and six PNG replies at 759 × 410.

| Median of five processes | Before (`5ab29df`) | With shared previews |
| --- | ---: | ---: |
| CPU seconds for the first render alone | 0.14 | 0.18 |
| CPU seconds per subsequent render | 0.15 | 0.09 |
| CPU seconds from open through the first image | 1.76 | 1.06 |
| CPU seconds for all 17 requests | 3.93 | 2.21 |
| Peak core RSS in MiB | 352.609 | 306.977 |

The first render alone took longer in this run. Opening, reading bounds, taking
a snapshot and seeking to frame zero also contribute to the time through the first
image. Subsequent render times use the median within each process for frames
8, 16, 4, 12 and 0. CPU times sum the core's user and system ticks sampled
around each request at 100 Hz. Memory uses Linux `VmHWM` before exit.
These figures exclude the GUI and do not predict playback frame rate.

On a busy Linux host the 17-frame loop revealed a problem with slow redraws.
At `5ab29df`, seven of eight consecutive playback renders showed frame zero.
At 24 fps this clip lasts about 0.71 seconds. With delays of 1.1, 1.6, 1.3 and
1.1 seconds, each advance hit the loop boundary and reset to the beginning.
The window now advances by one frame when a redraw takes at least a complete
loop inside the active range. This lets an artist inspect the motion even
when the machine cannot play it in real time. Explicit `animation.advance`
steps and non-looping playback retain their timing rules.

## CMO3 → INX, lossy mode

Approved by the owner on 2026-10-20 (the standing instruction to follow the
recommendation that named this mapping), for this direction only. The owner was
told warp deformers would become MeshGroups; the implementation bakes every
deformer instead, because baking reproduces each single-parameter key exactly
with the evaluator the preview already has, and a MeshGroup mapping of Cubism
warp coordinates was unproven. `live2d.convert.inx {path?}` (`rust/src/native_convert.rs`):

- Nodes: the default-pose render model of the native scene, so Parts carry the
  canvas-space mesh, texture slot, draw order, blend mode, tints, opacity and
  masks the preview draws; offscreen Parts are Composites. Textures are the CMO3
  textures, premultiplied as every Soul2D INX stores them.
- Parameters: one one-axis INX parameter per native parameter, same range,
  default and repeat flag; axis points are 0, 1, the default and every key of
  every source. Each axis point holds a `deform` binding with the vertex offsets
  of the pose at that key, for every ArtMesh the key moves. A draw order or
  opacity that the key changes becomes a `zSort` or `opacity` binding of the
  same parameter: the evaluator adds zSort offsets to the node's draw order and
  multiplies opacity bindings into its opacity. A node keyed by one parameter
  gets tree opacity 1 and the absolute opacities as binding values; a node
  keyed by several gets the opacity ratios to its default, so those combined
  poses multiply.
- Color keys become editable RGB bindings on Parts and Composites.
  `tint.r`, `tint.g` and `tint.b` multiply the base channels just like
  opacity. `screenTint.r`, `screenTint.g` and `screenTint.b` add offsets
  to the base screen color. The report counts the resulting bindings in
  `colorBindings`. A zero base with multiple independent multipliers
  cannot express a nonzero result. Check `notConverted.tintKeyChanges`
  for omitted color bindings.
- Baked, so no longer editable as such: warp and rotation deformers, Glue,
  blend shapes. Combined poses add their offsets in INX, where Cubism nests
  them.
- Not converted, and counted in the answer: physics, blend-shape constraints,
  CAN3 animations, and keyed opacities of a node that is drawn at opacity 0 at
  the default pose and keyed by several parameters (`opacityKeyChanges`).
- Linked CAN3 (`animation` names the file): every scene that drives the model
  becomes an INX animation named after the scene, `length` the scene's frames
  and `timestep` 1/fps, with one Linear lane per keyed parameter whose
  keyframes are the CAN3 player's values at every frame after clamping or
  wrapping to the parameter range. Bezier handles are baked. Flat stretches
  keep both end frames, including a whole lane at the default value. Blank
  scene names fall back to the scene GUID or `Scene`. An unplayable time step
  or key value rejects conversion before writing the destination.
  A Part with opacity curves
  becomes a 0..1 parameter named after the Part, with one Forced Linear lane per
  scene and `opacity` bindings on every drawn node the Part fades. Soul2D's CAN3
  player replaces the Part's own opacity with the lane value, so the parameter
  default is the Part's opacity at the default pose and a node under the Part
  draws at value times its opacity with the Part at 1. Losses: a node whose
  Part opacity is also keyed by a parameter differs while the lane plays;
  several Part lanes multiply; a node drawn at opacity 0 at the default pose
  (its own form is 0, or another Part above it is at 0) is not faded by a Part
  lane; a Part that fades no drawn node stays counted in
  `notConverted.partOpacityLanes`, and so does a Part when a node it fades
  already has an opacity binding and is drawn at opacity 0 at the default pose.
  Inspect `animations.notConverted.unboundLegacyPartCurves` and
  `unboundUnderscorePartCurves` for unmatched Part identities. In the same
  object, `sceneSettings` records the source scene, loop flag and tag when
  present. Looping in the INX player is a separate playback option.
  Between keys the INX draw order interpolates linearly where the CMO3 rounds
  to whole draw orders, so ties between meshes can resolve differently
  mid-key.
- Linked CAN3 Image, Sound, and Guide tracks are omitted. Each projected track
  appears in `animations.notConverted.knownCan3Tracks`, including empty curves
  and tracks in skipped scenes, independently of the selected model resource.
  Each row has `feature` (`CAN3.imageTracks`, `CAN3.soundTracks`, or
  `CAN3.guideTracks`), `direction` (`CMO3+CAN3 -> INX`), and `owner` with
  `sceneGuid`, `sceneName`, `trackGuid`, `trackName`, and `resourceGuid`.
  Rows follow scene order, then Image, Sound, Guide, then projected family order.
  This does not reconstruct the original interleaving across track families.
  The array is empty when none of these projected tracks exists. It inventories
  only these known families, not unknown XML, form animation, controllers, or
  events. Linked assets are not loaded. Existing loss counters remain unchanged.
- The answer is the loss report; a conversion is never reported without it.

Measured on 2026-10-20 on the four local samples (`scene.geometry` of the INX
against the CMO3): the default pose and every single-parameter key are exact
(0.0 px over 86, 209, 195 and 215 poses). The twelve pseudo-random combined
poses of the Core capture differ by (worst / median) 37.8 / 13.0 px on
hiyori_free, 736 / 434 px on hiyori_pro, 3,062 / 2,617 px on ren_ja and
64.7 / 37.9 px on zundamon_ja: the cost of additive composition. The converted
INX takes a node edit, undo, save and reopen (`rust/tests/core.rs`,
`a_cmo3_converts_to_an_inx_whose_single_parameter_poses_match`). With the
samples' CAN3 files, every scene converted (8, 10, 8 and 23 scenes; 124 to 399
lanes; 8,570 to 20,850 keyframes) and the INX animation at every curve anchor
inside its scene matched the anchor value within 1.7e-6 (990, 1,582, 1,431 and
4,148 anchors; ren_ja has 354 anchors outside their track's span, which the
player never reaches). Measured again on 2026-10-21 with the opacity and zSort
bindings: the geometry, the combined poses and the CAN3 anchors give the same
numbers (CAN3 worst 1.7e-6). The conversions hold 4, 7, 19 and 146 opacity
bindings and 0, 4, 0 and 0 zSort bindings, and zundamon_ja counts 2 opacity key
changes as not converted. `render.packet` of the INX against the CMO3 at the
default pose and every single-parameter key shows the same opacities and the
same draw order on hiyori_free (1 pose changes an opacity), hiyori_pro (3) and
zundamon_ja (31), except one zundamon_ja drawable at 2 poses: the counted loss,
drawn at opacity 0 at the default pose and keyed by two parameters. ren_ja,
whose GPU packet refuses Cubism 5.3 blending, was compared through
`scene.geometry`, which lists each Part's evaluated opacity in painter order:
its 195 poses (10 change an opacity) show the same opacities and the same
painter order, and the other three samples give the same counts there, the
zundamon_ja loss included. The hiyori Part opacity curves, counted before, now
become 1 and 2 parameters with 8 and 20 lanes. No Cubism Editor or
nijigenerate opened the output; that acceptance stays NOT_RUN.

### Structural mapping, assessed on 2026-10-20 and not pursued

The recommendation the owner approved named warp deformers as MeshGroups. That
mapping, with rotation deformers as transform-bound Nodes, was measured against
the samples and the two evaluators before being built, and it cannot reproduce
Cubism's composition:

- A rotation deformer under a warp turns with the warp and keeps its size (the
  rule `a_rotation_under_a_warp_turns_with_the_warp_and_keeps_its_size` tests),
  while a MeshGroup moves every vertex of the Parts below it, whatever Node
  sits in between. 68 of 84, 123 of 140, 158 of 198 and 173 of 198 ArtMeshes of
  the samples have a rotation under a warp in their deformer chain.
- Every warp of ren_ja and zundamon_ja is a quad-transform (bilinear) warp; a
  MeshGroup is piecewise linear over triangles.
- ren_ja places 111 of its 198 ArtMeshes in offscreen or draw-order-group Parts
  whose deformers lie outside that Part, and INX has one tree for both.
- These four measurements predate linked grids. A linked pair samples
  the whole evaluated chain for those two controls. It cannot represent
  every combination with other parameters.

Baking therefore stays the mapping, with the combined-pose cost measured above.
An exact conversion of combined poses needs an INX node that evaluates Cubism
warps and rotation deformers, which nijigenerate would not read; that is a new
design decision, not a step of this issue.
