[日本語](../ja/portrait.md)

# Turn one PNG into an editable portrait

Start with an illustration on transparency, with both eyes visible and the mouth closed.
Keep a copy of the original. Each side must be at least 256 px and the longer side must be
512–4096 px. Leave room for the head to turn. The guide starts with approximate positions.
An artist or an agent must place the points and trace the overlaps.

## Mark the face

For a source build, run `./tools/build-rust-core.sh --locked --release --features gui` from the repository.
For an installed copy, substitute its editor path in the commands below.

```sh
./out/rust/release/soul2d-editor --portrait-guide guide.html
```

1. Open the HTML file in a desktop browser and choose **Open portrait PNG**. All editing happens locally.
   Use the wheel to zoom and drag empty space to pan. **Load JSON** restores an earlier guide.
2. In **Landmarks**, start on the viewer's left. Place the corners and the upper and lower rims
   along the visible opening of each eye. Move the iris center and its two radius handles.
   Shift-drag to move an eye and brow together. Disable a brow that is entirely behind hair.
3. Mark the two corners and the middle of the closed mouth, then the bottom of the chin.
   Reduce **Yaw**, **Pitch** or **Roll** for a view that is already turned.
4. In **Overlays**, trace the parts that cover the face. Press Enter to close each outline.
   Use **Add hole** for the inside of an eyeglass frame. Keep glasses fixed to the face.
   Give separate locks of hair distinct layer names and choose the direction of movement.
   The last layer draws on top. Keep polygons close to the artwork.
5. For an illustration without visible hands, optionally select **Hands** and **Add gloved hands**.
   Drag each wrist onto its sleeve and adjust **Palm width**. Left and right follow the character.
   This adds two drawn gloves with a cuff, palm and five independent fingers each. It leaves any hands
   in the source artwork in place. Keep this off if they would overlap.
6. Use **Save JSON**. For this example put the download beside the original as `guide.json`.

The gloves rest out of view. Play **Wave** in Studio or raise a hand with **Body & fingers** on.
To change the artwork, request plates such as `Glove.L.Palm`, `Glove.L.Index` or `Glove.R.Cuff`.
Keep each painted joint aligned with its guide. See [hands and shortcuts](06-vtuber-studio.md).

## Generate and check a draft

Check the [Studio prerequisites](06-vtuber-studio.md) before running the second command.

```sh
./out/rust/release/soul2d-editor --portrait art.png guide.json draft Head Closed.L
./out/rust/release/soul2d-editor --studio draft/portrait.inx
```

Choose a new directory for each draft. The optional names after it export up to eight
full-canvas PNGs for retouching. Open `draft/portrait.inx` in the editor for further changes.
Check the three previews saved from the reopened INX. In Studio try a slow turn, closing one eye
while talking and looking toward each edge. Inspect eyelashes, the rims of glasses, strands
crossing the brows, corners of the lips and the neckline.

In the editor, leave one eye open at 1. Move the other eye's `ParamEyeLOpen` or `ParamEyeROpen`
through 0.5 and 0.24 to 0. The lashes should meet without dragging nearby hair. Repeat on the other
side. If a strand crosses the lid, trace it as a separate foreground part and check the new draft.

| File | Use |
| --- | --- |
| `portrait.inx` | Edit the meshes, bindings and per-part shapes or perform in [Studio](06-vtuber-studio.md). |
| `neutral.png`, `wink.png`, `talk.png` | Compare the neutral, closed-eye and turned speaking poses. |
| `layers.psd` | Edit the individual RGBA layers, including alternate eyes, blush and mouth interior. The iris clips to the sclera below it. Keep them together when reordering. |
| `parts.csv`, `controls.csv` | Find layer names, canvas positions, draw order, visibility, parameter ranges and bindings. |
| `guide.json`, optional `edits/` | Rebuild using the original PNG. Keep these together when moving the guide. |
| Optional `plates/` | Paint the requested layers at their original positions. |

## Correct a layer

The colors under a moving part are estimates. Missing hair, lashes and skin can need drawing by hand.
Check a full blink and a half-open eye. If a lash stays in front, check whether a hair or glasses
outline includes it. Refine that outline or add a hole before painting the skin underneath.

1. Load the original PNG and the saved guide. In **Retouch** select **Head**, then
   **Open layer PNG** and choose `draft/plates/Head.png`.
2. Use **Pick color**, **Paint** and **Erase** to repair the region uncovered by blinking.
   Turn off the original underneath to inspect transparency. Preserve the canvas dimensions.
3. Use **Save PNG and link** and then **Save JSON**. Put the PNG beside the downloaded guide
   with the linked name. Keep any previous relative files. Use a fresh output directory.
   If you rename a layer, check the corresponding entry in `paints`.
4. For a precise foreground boundary choose the overlay mask. A linked mask overrides the outline.
   Soul2D keeps pixels with alpha of at least 128. A fully opaque mask uses the red channel instead.

### Restore fabric under a removable ribbon

1. Include `Body` and `Front.Ribbon` in `plateLayers` when you generate the draft. Replace
   `Ribbon` with your overlay name. In **Retouch**, open `plates/Body.png` as the **Body** layer.
2. Choose **Load stencil PNG** and open `plates/Front.Ribbon.png`. The highlight shows where
   **Paint**, **Erase** and **Clone** can change the layer. **Minimum stencil alpha** starts at 255,
   so only fully opaque pixels qualify. For a translucent ribbon, set it to the reported peak or
   lower, then load the stencil again. Turning off **Highlight editable pixels** only hides the tint.
3. Select **Clone**. Click intact fabric to set the source, then drag over the missing area.
   The crosshair shows the sample point. You can sample outside the stencil. Alt-click or choose
   **Set source** to resample. Turn on **Lock alpha** to preserve the layer's transparency.
4. Undo a stroke if the pattern does not line up. Use **Remove stencil** to work anywhere.
   Save the corrected PNG and guide, then rebuild. Check both looks in Studio. The stencil is
   temporary and does not change the overlay mask or become part of the guide.

Use the full-size PNG from Soul2D and a browser with Compression Streams support. For transparent
layers use non-interlaced 8-bit RGBA. The guide keeps the original colors in untouched pixels, even
where alpha is zero. It writes a new PNG without the original file's metadata.

## Automate with MCP

Send `portrait_generate` to the local core. Use absolute paths when the agent runs in a different
working directory. The open document, undo history and split draft are unchanged.

```json
{"path":"art.png","guidePath":"guide.json","output":"draft2","plateLayers":["Head","Closed.L"]}
```

Guide version 1 uses original pixel coordinates from the top left. A minimal guide for a 352 × 512
example looks like this.

```json
{
  "version":1, "size":[352,512],
  "eyes":[
    {"rim":[[90,174],[117,161],[145,178],[117,190]],"iris":[117,176,17,17],"brow":[[92,132],[118,125],[145,129]]},
    {"rim":[[205,178],[232,164],[260,174],[232,190]],"iris":[232,176,17,17]}
  ],
  "mouth":[[148,256],[176,256],[202,256]],"chin":[175,304],
  "angles":[1,1,1], "overlays":[], "paints":{}
}
```

- Each rim runs left, top, right, bottom. Iris values give the center and the two radii.
  Brow and mouth points run left to right. Angle multipliers run from 0 to 1.5.
- Up to 24 overlays take a unique `name`, `motion` (`fixed`, `front`, `left`, `right` or `cloth`),
  and an `outline` with optional `holes` or a `maskPath`. Each polygon has 3–512 points.
- `paints` maps names in `parts.csv` to full-size replacement PNGs. Use paths inside the guide
  folder for all corrections. The guide can use 1 MiB and its correction PNGs 128 MiB combined.

## Open the artwork in Cubism Editor

1. Open `layers.psd` and choose to create a new model. If an earlier PSD fails to open,
   regenerate from the original image, guide and corrections into a new folder. Keep the
   original INX with its Studio profile and preserve any hand-edited PSD separately.
2. Compare the layer stack with `parts.csv` (bottom to top). Check the transparent background,
   hidden closed eyes, blush and mouth interior. The neutral pose should have open eyes.
3. Check the **Clipping** field of each iris in the Inspector. On macOS, Cubism Editor
   5.3.04 FREE opened our 45-layer example but left that field empty. Copy the **ID** of
   `Sclera.L` from the Inspector into **Clipping** on `Iris.L`. Repeat for the right eye
   using `Sclera.R` and `Iris.R`. Use the IDs assigned to this model by Cubism.
4. Adjust the meshes and recreate parameters and physics using the two CSV files as references.

INX bindings stay in Soul2D. Use Cubism for the official runtime export and
[check the result in the target player](https://github.com/geekjapan/Soul2D/issues/27).
See [the format decision](../../../doc/adr/0004-no-moc3-writer.md).

Agents read the full format in `resource://soul2d/guides/portrait` (`njc resources read`). To add hands, give
`"gloves":{"left":[292,346],"right":[60,346],"width":50}`: the wrists of the character's own left and right hand, so left is
on the right of the picture, and the palm width in pixels (24 to 512).
