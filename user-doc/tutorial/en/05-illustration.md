English | [日本語](../ja/05-illustration.md)

# Turn a front view into movable parts

Start with an upright, front-facing character on transparency. This workflow uses a new INX project
and runs in Soul2D. You can start with a PNG, TGA, JPEG or a PSD. The PSD importer flattens the
visible layers. Keep an editable copy of the original. On an opaque picture the background counts as
part of the character, so remove it or make a separate background mask first.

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
