# The `.moc3` layout Soul2D reads

Soul2D reads Cubism runtime models (`.moc3`) with a clean-room reader (`rust/src/moc3.rs`, ADR 0004 point 5). Every
fact below was derived from the four sample models in the private verification set (versions 1, 3, 5 and 6) by
cross-checking each section against the CMO3 the model was exported from. Version 2 was added later from five
runtime models of one official sample: they store exactly the slots version 3 files store (the same 102 sections, slot
101 included, and the same zero slots), and Cubism Core's geometry for them is the comparison. Nothing was taken from
vendor SDK source or documentation. The tables mark sections the reader skips as unread.
`live2d.model.attach` warns when it omits blend shapes for an object without a keyform at its
parameters' default values, or when no parameter owns a binding entry. Those warnings remain visible
when the attached model is rendered.

Numbers are little-endian. "i32" and "f32" are 4-byte values; an "id" is 64 bytes, NUL padded.

## File

| Offset | Content |
| --- | --- |
| 0 | `MOC3`, then the version byte (1, 2, 3, 5 or 6), then zeros to 0x40 |
| 0x40 | u32 offsets, one per slot (480 in every sample); the first offset is the counts table; a slot is 0 when the file has no such section |
| sections | 64-byte aligned, in slot order; a trailing empty section may sit at the file end |

## Counts table (slot 0, u32 each)

| Entry | Count of | Entry | Count of |
| --- | --- | --- | --- |
| 0 | Parts | 11 | parameter bindings |
| 1 | deformers | 12 | keyform bindings |
| 2 | warp deformers | 13 | key tables |
| 3 | rotation deformers | 14 | keys |
| 4 | drawables | 15 | UV floats |
| 5 | parameters | 16 | triangle indices |
| 6 | Part keyforms | 17 | mask references |
| | | 19 | draw-sequence units: drawables plus draw-order-group Parts (Natori 178 for 176 drawables, Ren 226 for 198) |
| 7 | warp keyforms | 20 | Glues |
| 8 | rotation keyforms | 21 | Glue records (one bound vertex each) |
| 9 | drawable keyforms | 23 | version 5 and 6: colour keyforms (warp, rotation, drawable and offscreen keyforms together; only the drawables' grid entries are read, Mao's blend-shape entries hold differences below zero) |
| 10 | keyform floats | 25, 26 | version 5 and 6: blend-shape entries; blend-shape bindings |
| | | 27, 28, 32, 33 | version 5 and 6: warp, drawable, Part and rotation blend-shape sources |
| | | 29, 30, 31 | version 5 and 6: constraint group references; constraint groups; constraint points |
| | | 35, 36 | version 6: offscreen Parts; their keyforms |

Versions 1 to 3 stop the table before entry 25; the reader bounds the table by its section size.

Parameter ranges, defaults and keys are read as the shortest decimal with the same single-precision value (Natori's eye
range ends at 1.3, not 1.2999999523), the number the CMO3 held.

## Slots

| Slot | Per | Content |
| --- | --- | --- |
| 1 | file | f32 ×5: pixels per unit, origin x, origin y, width, height |
| 3 | Part | id |
| 4, 5, 6 | Part | keyform binding; keyform begin and count |
| 7, 8 | Part | 1 in every sample |
| 9 | Part | parent Part, -1 under the root |
| 11 | deformer | id |
| 13, 14 | deformer | 1 in every sample |
| 15 | deformer | parent Part |
| 16 | deformer | parent deformer, -1 at the root |
| 17 | deformer | type: 0 warp, 1 rotation |
| 18 | deformer | index within its type |
| 19, 20, 21 | warp | keyform binding; keyform begin and count |
| 22, 23, 24 | warp | vertices = (rows + 1)(columns + 1); rows; columns |
| 25, 26, 27 | rotation | keyform binding; keyform begin and count |
| 28 | rotation | f32 base angle (degrees) |
| 33 | drawable | id |
| 34, 35, 36 | drawable | keyform binding; keyform begin and count |
| 37, 38 | drawable | 1 in every sample |
| 39, 40 | drawable | parent Part; parent deformer, -1 at the root |
| 41 | drawable | texture index into the `.model3.json` texture list |
| 42 | drawable | flag byte: 4 always; 8 inverted mask; before version 6, 1 additive and 2 multiplicative blend |
| 43, 44 | drawable | vertex count; UV float begin (slot 78) |
| 45, 46 | drawable | index begin (slot 79) and count |
| 47, 48 | drawable | mask begin (slot 80) and count |
| 50 | parameter | id |
| 51, 52, 53, 54 | parameter | f32 maximum, minimum, default; repeat flag |
| 56, 57 | parameter | key table begin and count (-1, 0 for a parameter without key tables) |
| 58 | Part keyform | f32 draw order |
| 59, 60 | warp keyform | f32 opacity; float begin of the grid positions in slot 71 |
| 61, 62 | rotation keyform | f32 opacity; angle (degrees) |
| 63, 64, 65 | rotation keyform | origin x, y; scale |
| 66, 67 | rotation keyform | reflect x, y (nonzero = reflected) |
| 68, 69, 70 | drawable keyform | f32 opacity; draw order; float begin of the positions in slot 71 |
| 71 | file | f32 keyform floats |
| 72 | parameter binding | key table index |
| 73, 74 | keyform binding | parameter binding begin and count |
| 75, 76 | key table | key begin and count (slot 77) |
| 77 | file | f32 keys, ascending within a table |
| 78 | file | f32 UVs, one pair per vertex, drawables concatenated |
| 79 | file | u16 triangle indices |
| 80 | file | i32 mask drawable indices |
| 86, 87 | draw unit | draw sequence over counts entry 19 units: kind 0 drawable, 1 draw-order-group Part, in every version (Natori, version 1, has two Part units); unit index, bottom first (slot 88 numbers the Part units, unread) |
| 89 | Glue | 8 bytes, zero in every sample (unread) |
| 90 | Glue | id |
| 91, 92, 93 | Glue | keyform binding; keyform begin and count |
| 94, 95 | Glue | drawable A; drawable B |
| 96, 97 | Glue | record begin and count |
| 98 | Glue record | f32 weight |
| 99 | Glue record | u16 vertex index, even records in drawable A, odd records in drawable B |
| 100 | Glue keyform | f32 intensity |
| 101 | warp | quad transform flag; Rice (version 3) sets it on 50 deformers, so it is read whenever the slot has an offset |
| 107 | drawable | version 5 and 6: colour keyform begin of the drawable's grid keyforms |
| 108, 109, 110 | colour keyform | version 5 and 6: f32 multiply red, green, blue |
| 111, 112, 113 | colour keyform | version 5 and 6: f32 screen red, green, blue |
| 114 | parameter | version 5 and 6: 1 for a blend-shape parameter |
| 115, 116 | parameter | version 5 and 6: blend-shape entry begin and count (-1, 0 without) |
| 117, 118 | blend-shape entry | key begin and count (slot 77) |
| 119 | blend-shape entry | index of key 0 within the entry (unread) |
| 120 | blend-shape binding | entry |
| 121, 122 | blend-shape binding | keyform begin and count, after the grid keyforms of the source's type |
| 123, 124 | blend-shape binding | constraint group reference begin and count (slot 131) |
| 125, 126, 127 | warp blend source | warp index; binding begin and count |
| 128, 129, 130 | drawable blend source | drawable index; binding begin and count |
| 131 | constraint group reference | constraint group |
| 132 | constraint group | constraining parameter |
| 133, 134 | constraint group | point begin and count |
| 135, 136 | constraint point | f32 parameter value; blend weight |
| 143, 144, 145 | Part blend source | Part index; binding begin and count (Mao's PartRabbit: a draw-order difference of -900; zundamon_ja and ren_ja have no rows, so these slots share the offset of slot 146 there) |
| 146, 147, 148 | rotation blend source | rotation index; binding begin and count (slot 146, not 143: Cubism Core moves Mao's Rotation3 about its own origin) |
| 153 | drawable | version 6: blend word, colour composition in the low byte (0 NORMAL, 4 ADD_R2, 6 MULTIPLY_R2, 14 HARDLIGHT, 17 HSL_COLOR), alpha composition above (0 OVER, 1 ATOP, 2 OUT) |
| 152 | Part | version 6: offscreen index, -1 without |
| 155 | offscreen Part | version 6: Part index |
| 156 | offscreen Part | version 6: flag byte as a drawable's (8 inverted mask) |
| 157 | offscreen Part | version 6: blend word as slot 153, alpha compositions 3 CONJOINT and 4 DISJOINT included |
| 158, 159 | offscreen Part | version 6: mask begin (slot 80) and count |
| 160, 162, 163 | offscreen Part | version 6: unread |
| 161 | offscreen Part keyform | version 6: f32 opacity, the Parts' keyforms in list order |

## Keyforms

A keyform binding lists the parameters a source depends on; the keys of each come from the parameter's key table.
A source stores one keyform per combination, the first parameter varying fastest.

Coordinates: a source whose target deformer is the root stores normalized canvas coordinates, pixel = value ×
pixels per unit + origin. A source inside a deformer stores that deformer's local coordinates as they are. A
rotation deformer stores its scale divided by the pixels per unit unless a rotation deformer lies above it. Part
keyform opacity is stored only for offscreen Parts (slot 161).

## Blend shapes (versions 5 and 6)

A blend-shape parameter owns a run of entries (slots 115, 116), each a key list in slot 77; zundamon_ja's
ParamArmCross owns two (`[0, 1]` and `[-1, 0, 1]`). A binding (slots 120 to 124) ties one entry to a run of keyforms
stored after the grid keyforms of the same object type, one per key, holding the difference from the source's
default-cell keyform: positions and rotation origins as root-level normalized differences (× pixels per unit, no
origin), opacity, draw order, angle and scale as differences. The Cubism Editor's insert points become extra keys. A
binding's constraint groups (slot 131 into slots 132 to 136) limit its weight by another parameter's value. Soul2D
projects each nonzero key to a morph target Form and each point to a blend weight constraint; the CMO3 of both
samples matched exactly (118 of 118 constraints on zundamon_ja).

## Draw sequence

Slot 87 lists the drawables bottom first, in the CMO3 traversal order (Soul2D's evaluation order), which is the
reverse of each Part's `childGuids`. Soul2D sorts siblings by their first place in the sequence, topmost first;
hiyori_free, hiyori_pro and zundamon_ja reproduce their CMO3 exactly. Slot 86 identifies drawable units
(kind 0) and draw-order-group Parts (kind 1). Natori (version 1) has 176 drawable units and two Part units.
Ren (version 6) has 198 drawable units and 28 Part units. Reading all 226 entries covers every Ren drawable.
All 39 distinct sample files examined across header versions 1, 2, 3, 5 and 6 contained a sequence
covering every drawable.

For a sequence that omits a drawable, Soul2D warns on attachment. Among drawable siblings in the same Part,
the omitted drawables rank above the listed ones for ties, with higher indices above lower ones. The Part
hierarchy also affects the final painter order. Synthetic fixtures
exercise this fallback. Vendor ordering for such omissions is unverified. Unknown unit kinds, out-of-range
unit indices and repeated drawable entries are refused. When the sequence itself is absent, the reader
preserves the original sibling order.

## Glue

A Glue names two drawables and a run of records; the records alternate between a vertex of drawable A and a
vertex of drawable B, each with its weight, and the Glue's keyforms carry its intensity (one keyform without
parameters in every sample). That is the CMO3 `bindVertexUids` and `weights` order exactly; the 53 Glues of the
four samples matched. Runtime drawables get vertex UIDs equal to their vertex indices plus one so the Glue binds.
Core applies the Glues in file order (zundamon_ja binds one vertex to two); the native evaluator applies Glue
sources from the last to the first, so the runtime scene lists them in reverse. With that, all four runtime models
match a local Cubism Core 6.0.1 capture within 0.012 px (`tools/compare-cubism-core.py --runtime`), and five of
the eight runtime-only Cubism SDK sample models within 0.02 px; `doc/live2d-authoring.md` lists the residuals of
the other three.

## Offscreen Parts (version 6)

Slot 155 lists the Parts the CMO3 marks `useOffscreen`; each composes with a blend word and flag byte like a
drawable's, a mask run in slot 80 (the mask list starts with the Part masks) and an opacity per Part keyform, Parts
in list order. ren_ja's 24 offscreen Parts, their masks, blends and opacities matched its CMO3.

## Attachment refusal checks

Inspection, attachment and import require the integer 3 when a `.model3.json` declares
`Version`. A missing field remains accepted for older unversioned packages. The manifest
version is independent of the version in the referenced binary.

The reader accepts header version bytes 1, 2, 3, 5 and 6. Any other value, including 4, produces an
error identifying the supplied version and the supported versions. An unsuccessful attachment preserves
the active model and timeline frame.

Runtime attachment accepts at most 16,384 texture slots, 128 MiB of compressed data per slot, and 512 MiB of
compressed data across slots. Before texture decoding, it checks the PNG header against the existing image
limits of 8192 pixels per side and 16,777,216 pixels per image. A separate 512 MiB allowance bounds the sum of
`width × height × 4` across every listed slot. Repeated paths count separately because each slot is decoded
separately. Both aggregate allowances accept their exact boundary.

The RGBA allowance bounds declared decoded workload. It does not bound peak process memory, retained compressed
data, the previous attachment, decoder and encoder temporaries, or later rendering allocations. PNG headers that
pass preflight still require successful decoding.

The synthetic Session test `refused_runtime_attachments_preserve_the_previous_model_and_session`
attaches an owned runtime model and changes its preview parameter. It then refuses header version 4, missing Moc or texture files,
escaping references, an empty texture list, invalid PNG data, excessive texture slots, oversized dimensions, and
excess aggregate RGBA workload. Each refusal preserves
the complete snapshot, evaluated geometry, CPU-rendered PNG and input files. Reattaching the valid model succeeds
and resets its preview values without editing the CAN3 document. These checks do not establish native-window
appearance or vendor rendering parity.

`runtime_texture_rgba_budget_and_dimensions_preflight_each_slot` checks independent compressed and RGBA
allowances with small valid PNGs. Header-only fixtures exercise dimension boundaries and the aggregate RGBA
refusal before decoding, without allocating large images. They do not prove successful decoding at maximum size.

## Paired source and desktop measurements

The two checks below use the [CC0 Arch-chan package](https://github.com/LunaTheFoxgirl/archlive2d/tree/31664b6e5dbdb32fddb7c253b1b559259ed483d2/Live2D)
and Soul2D alone. Keep the referenced files together. Use new output directories.
The desktop check requires Linux, Xvfb, xauth and ImageMagick. It captures only its private X display.

```sh
./tools/build-rust-core.sh --locked --features gui
model="Live2D/arch chan model0.model3.json"
physics="Live2D/Arch Chan Model0.physics3.json"
python3 -I tools/verify-model-pair.py "Live2D/cmo3/Arch Chan Model0.cmo3" "$model" \
    --check-arch --pixels --atlas-control --physics "$physics" --output out/paired
xvfb-run -a -s '-screen 0 1600x1000x24' python3 -I tools/verify-editor-model3.py \
    "$model" --physics "$physics" --output out/runtime-desktop
```

The paired check opens the author's CMO3 and attaches the runtime model to a generated animation
in a second process. It matches drawable IDs, triangle indices, vertex counts and drawing order.
The 2026-12-12 run tested the default pose, both limits of each of 32 parameters and 12 seeded joint
poses. Across 77 poses with 29 drawables and 3,246 vertices each, the largest position difference
was 0.000460 model units and the largest opacity difference was below 0.000000071. Order and zSort
matched throughout. The test limits for this pair are 0.02 model units, 0.00001 opacity and exact order.
At 240 × 480, the default, first two limits and last joint pose differed at 783, 806, 754 and 745
RGBA pixels respectively. The largest straight-channel difference was 36. One pixel reaching that
maximum in all four pairs was (149, 239), with samples `[0, 0, 36, 1]` and `[0, 36, 36, 1]`. Opaque pairs differed
by at most one level. The maximum alpha differences were 1, 1, 1 and 2. Compositing the straight
8-bit samples over black gave maximum differences of 1, 2, 2 and 2. Over white the maximum was 2
in every image. These are separate measurements in encoded RGB, rounded to the nearest byte.
The command above requires four distinct renders per input, a maximum difference of one
level on opaque pairs and at most two levels for alpha and for both background composites.
The report records straight-channel differences separately, including faint edge pixels.

The optional `--atlas-control` check isolates one input to the renderer. It verifies the hashes
of this CC0 example, copies the runtime files into a temporary directory and uses the CMO3
atlas there. It leaves both originals in place. All 29 Parts use slot 0. The two 2,048 × 2,048
premultiplied textures used by the renderer differed at 8,261 texels, including 2,381 with
different alpha. After the swap the runtime texture matched the source texture byte for byte.
All four runtime geometry snapshots were identical before and after the swap.

| Pose | Original source vs runtime | Runtime before vs after texture swap | Source vs runtime using the same atlas |
| --- | ---: | ---: | ---: |
| Default | 783 | 773 | 10 |
| First parameter minimum | 806 | 795 | 11 |
| First parameter maximum | 754 | 743 | 11 |
| Last joint sample | 745 | 737 | 8 |

Each count is the number of differing RGBA pixels out of 115,200. Changing the texture alone
reproduced the 36-level peak. With the same atlas the maximum difference was one level in
each image. The runtime-only workflow requires no source atlas or CMO3.

The same check isolates the remaining differences using static INX copies. It holds the source
atlas, topology, draw order and materials fixed. It substitutes the runtime vertex positions,
texture coordinates (UVs) or both, then repeats each combination with the runtime opacities.
After reopening each copy it checks the mesh, evaluated positions and opacity before drawing.
The largest absolute difference in a normalized UV component was 0.000000029794.

| Pose | Positions only | UVs only | Positions and UVs |
| --- | ---: | ---: | ---: |
| Default | 8 | 3 | 10 |
| First parameter minimum | 14 | 6 | 11 |
| First parameter maximum | 8 | 8 | 11 |
| Last joint sample | 11 | 10 | 8 |

These counts compare each variant with the source render. The two substitutions interact,
so the columns do not add. In all four poses, using the source coordinates reproduced the
original source PNG bytes. Replacing both sets of coordinates reproduced the runtime PNG
bytes with the shared atlas. Switching opacities changed no pixels in the 16 paired comparisons.
The first three poses had identical opacities. The fourth differed by up to 0.000000030.
This isolates the visible effects on these four images. It does not establish how the
coordinate differences arose in the original files or generalize to other models.

The desktop check needs only the runtime package. It opens a generated CAN3, attaches the package
and seeks to frames 0, 5, 10 and 0. In the recorded run all 34,102 sampled opaque interior pixels
matched the scaled CPU renders within one level per channel. The first two transitions changed
5,889 and 5,842 viewport pixels by more than eight levels. Returning to zero reproduced the first
viewport. The check also exercises playback, looping, pause and failed reattachment by path and GUID.
It does not compare translucent edges or measure playback frame rate.

A second run used an isolated package with only six files. It contained the manifest, MOC3,
one texture, the display information, one expression and the physics data. The folder had
no CMO3. All four viewport hashes and four CPU render hashes matched the first run. After
pausing and checking the document history, all six inputs still matched their original bytes.

The CPU preview keeps up to 64 MiB of decoded textures and mip levels per immutable scene. Replacing
the scene drops them. Unused levels yield space to current draws within the renderer's 640 MiB
accounting limit. On Linux, the debug core rendered frames 0, 5, 10, 1, 6, 8 and 0 at 240 × 480
with identical PNGs before and after caching. The first render took 3.30 and 3.27 CPU seconds
respectively. Median CPU time for the six following renders fell from 3.235 to 0.32 seconds
(user plus system time from the core process in `/proc`, excluding seek). The four desktop
viewport hashes also matched across builds. See [import measurements](format-conversion-map.md#measure-an-imported-model)
for comparisons against editable INX.

### Physics with and without the source project

The optional `--physics` checks above use Arch-chan's original physics3 file. The paired
check also exports the settings from the CMO3. All parsed JSON fields matched, including
three groups, five inputs, four outputs and seven vertices. The test starts a fresh process
for each combination of reader and settings. It holds `ParamAngleZ`, `ParamAngleY`,
`ParamAngleX`, `ParamEyeBallX` and `ParamEyeBallY` at 20, −20, 30, 1 and −1, respectively.
It then takes 30 steps of 1/60 second.

All four runs had identical `Hair1`, `Hair2`, `MouseX` and `MouseY` values at the initial
pose and every step. In each reader, switching settings files preserved all four sampled
PNG hashes. Reset restored the initial values and image with the five inputs still set.
At 240 × 480 the two readers produced different images, consistent with the separate
texture and coordinate checks above.

| Step | Changed from initial CMO3 | Changed from initial runtime | CMO3 vs runtime |
| ---: | ---: | ---: | ---: |
| 0 | 0 | 0 | 789 |
| 5 | 1,195 | 1,195 | 769 |
| 12 | 1,125 | 1,121 | 778 |
| 30 | 1,195 | 1,190 | 778 |

Each count covers all 115,200 RGBA pixels. Between readers the largest straight difference
was 36 channel levels, one on opaque pairs and two when composited over black or white.

The desktop check starts a second editor with only the runtime package and generated
animation. It attaches the physics file explicitly and checks steps 0, 5 and 12, then
resets the simulation. Both debug and release editors matched all 35,524 opaque samples
in four views within one RGB level. The first two transitions changed 264 and 312 screen
pixels by more than eight levels. Reset reproduced the initial viewport. The four output
values at each stop matched the core runs. Revision, history and saved data were unchanged.
These checks cover Soul2D's native preview. Exporting the animated INX still omits this rig.
