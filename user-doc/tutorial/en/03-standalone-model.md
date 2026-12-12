English | [日本語](../ja/03-standalone-model.md)

# Make and animate a model in Soul2D

Start with a layered PSD and save your work as an INX project. The example
below creates an original eight-Part character, turns the face, moves the
hair and exports a looping GIF. It uses the local editor engine, with no
Cubism installation, network service or image upload.

## Try the finished project

From the repository root, build the editor and run the example with a new
output directory.

```sh
./tools/build-rust-core.sh --locked --features gui
python3 tools/verify-model-workflow.py --output out/model-demo
./out/rust/debug/soul2d-editor
```

Choose **File > Open** and select `out/model-demo/model.inx`. Open the
**Turn** animation. Frame 0 turns the face one way, frame 6 passes through
the neutral pose, frame 12 turns it the other way and frame 24 returns to
the start. Compare the playback with `turn.gif` in the same directory.
The example moves the source to `detached.psd` before reopening the INX
in another process. You can move the INX on its own.

## Start from your own layers

Choose a PSD with at least one pixel layer. If only the flattened preview
is available, import stops and keeps the current document and its Undo
history. A hidden layer still counts as a layer.

1. Separate the artwork into Parts that can move independently. Give
   left and right eyes distinct names. Keep a copy of the original PSD.
2. Use **File > Import > Import PSD...**. Check the layer order and
   transparency. A one-pixel-wide feature should still be visible.
   See [Model structuring](01-model-structuring.md).
3. Add mesh vertices where the artwork should bend. Put a grid deformer
   above the face and another above the front hair. Add the standard
   parameters from the root node's Inspector. Check their ranges in
   [Parameter definition](02-parameter-definition.md).
4. Set the left, center and right poses on the face deformer. Set the
   two extremes and the resting pose for the hair. Scrub each control
   independently and check the combined pose.
5. Save under a new `.inx` name. Reopen it, adjust a key and try Undo
   before animating the parameters. Add a Camera that includes the hair
   at both extremes before exporting.

Automatic rigging starts inside the closest group shared by the selected
Parts. Fit one group at a time if the selection crosses hidden or offscreen
groups. If fitting would change the stacking order of overlapping Parts,
set distinct draw orders and retry. Use at least two grid divisions on
each axis for a face turn.

## Repeat the example through MCP

The [example script](../../../tools/verify-model-workflow.py) starts a
private HTTP host and uses the shipped `njc` client. Its values refer to
this fixture. Use the returned IDs and your own model's bounds.

| Step | Tools and checks |
|---|---|
| Import | `import_psd` with `keepStructure` enabled. Compare the rest render with the layers. |
| Rig | `automesh_generate` on the face, torso and front hair. Pass a reviewed map of role names to Part IDs to `deformer_generate_humanoid`. Check the children of each generated grid and the list of missing roles. |
| Key | `parameter_create_standard`, then `deformer_generate_face_turn` on the face grid with `ParamAngleX` and `deformer_generate_sway` on the front hair grid with `ParamHairFront`. The example replaces keys only on new grids. |
| Animate | `animation_create`, `animation_set` and `animation_key_set` create 25 frames at 24 fps. Face values are −30, 30, −30 and hair values are 1, −1, 1 at frames 0, 12 and 24. |
| Deliver | `node_create` adds a Camera. `node_property_set` sets its viewport. After `save`, `open` and `animation_seek`, compare `render` at four frames and write `export_gif`. |

## Build from individual PNGs

Run `python3 tools/verify-model-objects.py --output out/object-demo`
and open `objects.inx`. The example starts with a blank project. It
groups three PNGs, clips the ribbon to a mask, and adjusts the group's
opacity as a single offscreen layer. Compare `inside.png` with
`outside.png` to see how inverting the mask changes the visible area.
Move **Angle** to rotate the ribbon. A weld connects one of its corners
to the blue Part. The saved INX contains all three textures.

When sharing a session, pass the document's current `revision` as
`expectedRevision` on MCP tools that offer it. A conflict means someone
edited the model since you read it. Read the Part again before retrying.

## Start from an existing runtime model

Use **File > Import > Import Live2D model...** and select a
`.model3.json` that you have permission to edit. Its `.moc3` and PNGs
must be available in the same directory or a subdirectory. **File > Open**
points you to the import menu if you select either runtime file there.
Over MCP, use `import_model3` for an editable copy or `live2d_model_attach`
for a preview in the current CAN3. Both take the `.model3.json` path.

Under **Two-axis poses**,
start with **Add midpoints**. For a turn or expression that changes too
abruptly between keys, try **Add quarter steps**. It increases the
number of editable poses and the file size. **Original keys** samples
key combinations without adding intermediate points. **Independent axes**
keeps the sliders separate and can change the pose when both move.

Inspect the end poses and halfway points, check the import warnings,
then save a new INX. Deformation is sampled into editable keys. The
original controller hierarchy, physics and external motions are outside
this import. See the [conversion report](../../../doc/format-conversion-map.md).
For a Part or offscreen group with imported blend settings, the Inspector
shows the original color and alpha modes. For independent alpha control,
choose `MULTIPLY_R2` or `ADD_R2`. Switch alpha back to `OVER` before
selecting legacy `MULTIPLY` or `ADD`.

## Save a model and its animation together

Open the CAN3 or [make a linked animation](03-animation-media.md#animate-a-runtime-model-without-a-cmo3).
In **Live2D native preview**, attach a `.model3.json` or CMO3 to the intended resource.
Open **Animated INX copy**. Choose how densely to sample two-axis poses and click **Check conversion**.
Check the lane count, skipped scenes and **Conversion details**. Finish pending edits, select an unused
`.inx` path and click **Export animated INX**. The current document stays open.

The copy embeds the model, textures and the selected resource's motion, including applied changes
you have not saved. It samples parameter and supported Part opacity curves on whole frames. Other
model resources, media, controllers, events and physics stay out of the copy. Check the timing,
Part visibility and intermediate poses when you reopen it. Keep the original files for further editing.

To check the copy on its own, open the INX and select the clip in **INX runtime preview**.
Set **Seek frame** to 0 and click **Seek**. Repeat near the middle and at the last frame.
Select **Loop** and click **Play**, then **Pause**. If drawing a frame takes an entire loop,
the editor advances one frame per screen update. The preview runs slowly in that case.
The saved keys, frame rate and export timing stay unchanged.
