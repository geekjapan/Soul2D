English | [日本語](../ja/04-brush-strokes.md)

# Draw a brush stroke

Use an INX project to make a line that changes shape, color and width with a parameter. A stroke is
a Part, so you can move it under a deformer, change its layer order and use it as a clipping source.
The project stores the brush image. You can reopen the drawing without the original file.

## Draw or trace

1. Open **Outline > Brush strokes > New stroke** and name the Part. Two points start a horizontal line.
2. Drag either point, click an empty spot to extend the line or use **Insert point** to divide a segment.
   The little canvas shows the center line. Use **Path zoom** to bring distant points into view.
3. Select a point and set its X, Y, width, opacity and color. The origin is the parent's center.
   X increases rightward and Y downward. Opacity ranges from 0 to 1.
4. Open **Brush and image**. Set a brush name, choose straight or smooth segments and try round caps.
   **Width scale** multiplies every point width. A solid brush uses the point colors. An embedded texture
   or local image tints them. Image scales below 1 shrink the visible image around its center.
5. Choose **Create stroke**. Inspect the actual shading in the viewport. To revise the line, select
   the new Part in **Nodes**, choose **Edit selected stroke**, make the changes and choose **Apply stroke**.

For automatic construction, enable **Trace texture alpha** and choose an embedded texture slot and
sample count. Use a single band of paint on a transparent background. Soul2D measures alpha across
the long axis, fits a center and width to each occupied band and joins them in order. Disconnected
shapes can be joined. Use separate slots for separate strokes. The trace and brush can use different images.

## Animate the line

1. Create a scalar parameter in the range −1 to 1 with a default of 0. In **Stroke keys** choose that parameter.
2. Enter 1 as the key value and click **Add stroke key**. Move a point and change its width and color.
   Select **Base stroke** to return to the default pose. You can add a second key at −1.
3. Choose **Linear**, **Smooth**, **Nearest** or **Stepped**. Apply, then move the parameter or key it
   in an animation. Between keys, position, width, opacity and RGB all follow the selected interpolation.

Each pose has the same number of points. Clear the keys before tracing or adding or removing points.
To delete the parameter, first clear the keys and select **Unbound**. A stroke with vertex bindings,
welds, depth, skinning or form keys can retain its topology while its center line changes.

## Clip and save

Linked controls drive the stroke in previews and playback. When repeat is on,
the maximum wraps to the minimum. For example, a range of −1 to 1 shows
the −1 pose at 1.

Use the usual Part mask controls. A stroke can be the source or the target of a normal or inverted mask.
The source uses the brush alpha and per-point opacity. Apply or discard the draft before saving.
An intervening document edit makes the draft stale. Reopen it from the current Part to continue.

An INP export keeps each stroke's original brush image and UV coordinates
so Soul2D can rebuild the line when you reopen it. The export report lists
these Parts under `skippedParts`. Atlas packing and atlas watermarks apply
only to the packed textures. A disabled mask source stays in the file if
a visible Part uses it.

These controls edit Soul2D strokes. Imported CMO3 ArtPaths retain their own brush and point records
in the source document. The native renderer and INX conversion do not reconstruct those strokes.
Use a separate raster layer for tracing if an ArtPath must appear in an INX project. Generated ellipse
and SNS forms remain protected. Other INX readers may show only the rest mesh and embedded image,
without Soul2D's stroke colors, brush or keys.
