[日本語](../ja/portrait.md)

# Turn one PNG into an editable portrait

## Automatic rigging with Iki

For a source build, install Python 3, curl, Bun and Node 26 or later on your PATH. The bridge
requires Node's permission mode with network access denied. The tested platform is macOS with
Bun 1.3.12 and Node 26.15.1. PNG folders and PSD use no Swift and can also be built on Linux
and Windows (untested). Only macOS with Swift and Vision supports the single-image option.
If the Vision build fails or Swift is unavailable, setup installs the layer bridge and disables
any previous Vision helper in that output folder.
Run these commands from the repository root. Setup downloads the [pinned Iki sources](../../../THIRD_PARTY.md#optional-iki-auto-rig)
once and checks their digest. The editor runs both helpers locally without uploading artwork.

```sh
python3 -I tools/iki/setup.py
./tools/build-rust-core.sh --locked --features gui
SOUL2D_IKI_DIR="$PWD/out/iki" ./out/rust/debug/soul2d-editor
```

Open **Tools → Iki auto-rig** and paste an absolute path into **Iki input path**.

- **AI split + rig one PNG (macOS Vision)** reads an upright portrait with one face. Vision estimates the
  eye and lip outlines. Soul2D lifts the visible features, fills the gaps from nearby skin and uses
  the eye spacing and mouth position to estimate the head and jaw. The remaining image stays on
  one mesh. Motion fades across the neck and toward the edges. Use a transparent background, since
  nearby background pixels can move with the head. If the face detector misses
  a character, Vision also tries centered face boxes. It checks for dark eyes and a mouth against
  a lighter face. Off-center subjects, bangs or unusual proportions can cause missed or misplaced
  parts. Fully closed eyes expose the filled skin. This mode does not draw new eyelid lines.
  The mouth stretches within the estimated jaw. Check the closed eyes, open mouth and both turn
  directions before saving. If a lash touches a lock or a contour moves with the wrong part, use named layers.
- **Rig PNG folder or PSD** uses existing parts without AI. Supply equal-size transparent PNG canvases
  or an 8-bit RGB PSD with flat, visible Normal layers, without groups or clipping. Hidden pixel
  layers are skipped. Name the layers
  `face`, `eye_L`, `eye_R`, `mouth` (add `.png` for files). The character's left is on screen right.
  Paint the skin under the eyes and mouth. Optional roles include `nose`, `hair_front` and `hair_back`.
  Use regular PNG files. A symbolic link to the folder is allowed, but a linked PNG inside it stops import.
  Keep unrelated PNGs outside this folder. Limits are 48 layers, 8192 px per side and 64 million
  pixels across canvases (four canvases for one portrait).

Choose **Cancel Iki** to discard the result or **Import Iki rig** to replace the current document.
Canceling the unsaved-changes prompt keeps the prepared result available for another import attempt.
If a draft blocks import, apply or discard the draft and choose **Import Iki rig** again.
In **Parameters**, move `ParamEyeLOpen` and `ParamEyeROpen` from
1 to 0, `ParamMouthOpenY` from 0 to 1 and `ParamAngleX/Y/Z` through their ranges. Sliders preview.
Use **Arm** to edit keypoints. Save as a new INX. Reopening and editing need no helper.
The INX contains six independent axes with five samples each. Combined poses add the deformation
deltas, so they can differ from Iki. Other controls such as cheek opacity stay at their defaults.
Auto-rigging does not generate physics, motion clips or two-axis interactions.
Keep the generated INX for editing and Studio playback. A blink with nonlinear opacity
keys cannot be exported to `.iki`.
For an [existing Iki v1 model](08-iki.md), use **File > Import > Import Iki model**,
MCP `import_iki` or JSON Lines `import.iki` with the path to the `.iki` file.

To generate a rig from artwork, use MCP `import_inp` or JSON Lines `import.inp` with `path` and `iki` (`portrait` or `layers`).
The host must have `SOUL2D_IKI_DIR` set to the absolute path of a trusted build. Omitting `iki` keeps
the regular INP/INX import. To check the editor with the real helpers, run the following after setup.
The second test needs a locally owned portrait that Vision can detect.

```sh
export SOUL2D_IKI_DIR="$PWD/out/iki"
cargo test --locked --offline --manifest-path rust/Cargo.toml --target-dir out/rust --features gui --bin soul2d-editor iki_editor_layers -- --ignored
SOUL2D_IKI_PORTRAIT=/absolute/path/portrait.png cargo test --locked --offline --manifest-path rust/Cargo.toml --target-dir out/rust --features gui --bin soul2d-editor iki_editor_vision -- --ignored
```

## Guided portrait workflow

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
