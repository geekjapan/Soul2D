English | [日本語](../ja/05-illustration.md)

# Turn a front view into movable parts

Start with an upright, front-facing character on transparency. This workflow uses a new INX project
and runs in Soul2D. You can start with a PNG, TGA, JPEG or a PSD. The PSD importer flattens the
visible layers. Keep an editable copy of the original. On an opaque picture the background counts as
part of the character, so remove it or make a separate background mask first.

## Build a portrait with MCP

For a centered, symmetrical bust with visible shoulders, use an even square transparent PNG
between 512 and 2048 pixels. The optional helper requires Python 3.10+ and Pillow. Specify the center
of the eye on the viewer's left (X Y), brow Y and mouth Y in pixels from the top left.
These example coordinates fit the 1254 px Navi portrait. Choose a new output directory.

```sh
python3 tools/studio/portrait.py Navi.png take1 --core ./out/rust/release/soul2d-core \
  --eye 487 548 --brow 444 --mouth 743 --psd --verify
```

Inspect `masks.png`, `neutral.png`, `wink.png` and `talk.png`. Adjust the coordinates if the lids
pull in nearby hair. Open `portrait.inx` in Studio for 17 controls, including independent blinks,
gaze, brows, mouth, torso and hair. The helper mirrors the eye location and estimates rectangular
cuts. Use opaque artwork around the eyes. In the INX, the helper estimates the skin behind each eye
from nearby colors and stores it in `Skin.L` and `Skin.R`. Closing the eye hides its artwork and shows
the lash even when gaze changes. Before performing, close each eye halfway and then all the way.
If hair crosses the eye or the estimated skin needs corrections, use the [detailed guide](portrait.md)
to trace the contours, separate the fringe and repaint individual layers.

`--verify` checks individual controls, reopening, coverage and whether the eye layer disappears at full
closure as gaze changes. It also checks the opaque interior at 384 px. The INX overlaps solid pixels
along cuts to prevent gaps at smaller sizes. For an older model, rebuild from the source in a new folder.

`--psd` adds 11 non-overlapping raster layers in `layers.psd` for further authoring. With both flags Soul2D reimports the PSD and compares
the visible pixels. Rig bindings and generated strokes stay in INX. We opened an 11-layer export in
Cubism Editor 5.3.04 FREE on macOS. If an older PSD fails to open, repeat the command with the original
image and landmarks in a fresh output folder. Keep your existing projects and edited artwork.
Compile runtime files in Cubism Editor after editing and rigging the layers there.

## Propose a split

1. Open **Part split review** in the Outline. Enter the image path and click **Open split source**.
2. Check **Allow local-v1 for this session**. This allows local processing for both splitting and
   recognition until you turn it off or quit. It needs no downloads, account or billable service.
   A separate coding agent can access project data. Only start one you trust.
3. Choose **Propose bust parts** or **Propose full body parts**. The proposals assume a single
   character. Left and right refer to the image. A full body includes hands, feet and the pelvis.
4. Select **Preview all parts**. Check the eyes, jaw, hairline and joints. Select one part and click
   the overlay to move its nearest white marker. Check **Add a marker** to include a second area.
   Use distinct visible pixels. Recheck the preview after each change.

The local provider accepts up to 4,194,304 pixels and 256 markers. To reduce gaps under an overlapping
part, set **Extend behind opaque parts** before proposing. This copies nearby color under fully opaque
layers. Magenta marks newly generated pixels in the preview. Inspect them again after moving the front
part. Use the default of zero when the hidden shape is unknown.

## Apply and check

Check **Mesh each new part** to create a grid for each proposed region. The grid covers the full
texture, including translucent edges. Manual masks without region steps or edge extension use the
contour mesher, which can trim edge pixels. Tiny manual parts may retain their quad.
Click **Preview all parts** again and **Apply reviewed split**. One Undo removes the entire split.
Redo restores it. Check the neutral view against your picture and save an INX copy. The project keeps
the applied parts. To reuse the draft, keep the source file and export the plan with
`split_plan` before closing the source. The [split guide](../../../doc/part-split.md) covers exact grid
meshing, plan replay and the supported front view of a glTF model.

## Fit a face and hair

1. Open **Part recognition**. Check **Full body** for a whole character. Use **Ignore existing part names**
   to try a proposal from mesh positions alone. Click **Propose part roles**.
2. Check each original name and role. Use **Skip part** for uncertain matches. Names such as `Head`,
   `Eye.L`, `Mouth`, `Chest` and `UpperArm.R` can be used in the skeleton workflow. Renaming is optional
   and needs unique names.
3. Check **Add face turn and hair sway controls** for the available face and hair targets. Click
   **Apply reviewed roles** once. If the model changed during review, discard the proposal and inspect again.
4. Preview `Face::Turn X` and `Hair::Sway` individually. Return each slider to zero and reopen the saved
   model to check the rest pose. The fitted grids and controls share one Undo. You can also use the
   [manual modeling workflow](03-standalone-model.md) with local processing turned off.

For a single picture, keep **Extend behind opaque parts** at zero and use the default grid.
When the selected parts cover the whole picture without overlaps, reviewing the entire set together
with face and hair controls creates a shared **Split portrait** grid. The controls bend the picture
across the cuts to keep adjoining pixels together. For independently moving layers, supply the
hidden artwork or use edge extension and check what is revealed. Reapply the split from the source
to get shared seams on projects created before this feature.

## Check the result

Compare the neutral pose with the original at the same size. Then move the limbs and look for
gaps at the joints. A perfect neutral image can still have pixels assigned to the wrong part.
For example, the full-body test initially assigned 1,041 pixels from other parts to the pelvis
and missed 365 pelvis pixels. After review those counts fell to 45 and 121. Overlap with the
artist's visible region (IoU) went from 57.41% to 92.80%.

The [before and after table](../../../doc/illustration-quality.md) covers seven bust and twenty
full-body regions. Each reached at least 90% IoU after review and both neutral renders matched the
original RGBA pixels exactly. These results apply to the two examples. Other poses, clothes and
overlaps may need different corrections.
