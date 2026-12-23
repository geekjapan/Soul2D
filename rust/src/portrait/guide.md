# Portrait guide: the file behind guidePath of portrait_generate

`portrait_generate` turns one PNG of a face into a model that blinks, talks and turns its head. It does not find the face by itself: a JSON file says where the eyes, the mouth and the chin are. Look at the picture, write the file, generate, look at the previews and correct the numbers.

## The picture

- PNG, one character seen from the front, both eyes open and visible, mouth closed. A transparent background is best.
- Each side has at least 256 px, the longer side 512 to 4096 px.

## Coordinates

- Pixels of the picture at its full size. [0, 0] is the top left corner, x grows to the right and y grows down. Decimals are allowed. Every point is `[x, y]` inside the picture.
- Left and right are those of the picture as you see it. Only `gloves` differs: there they are the character's own.
- If you looked at a scaled-down picture, multiply back.

## Complete example

For a picture of 704 x 1024 px:

```json
{
  "version": 1,
  "size": [704, 1024],
  "eyes": [
    {"rim": [[180, 348], [234, 322], [290, 356], [234, 380]], "iris": [234, 352, 34, 34],
      "brow": [[184, 264], [236, 250], [290, 258]]},
    {"rim": [[410, 356], [464, 328], [520, 348], [464, 380]], "iris": [464, 352, 34, 34],
      "brow": [[410, 258], [464, 250], [516, 264]]}
  ],
  "mouth": [[296, 512], [352, 512], [404, 512]],
  "chin": [350, 608],
  "angles": [1, 1, 1],
  "overlays": [
    {"name": "Hair.Left", "motion": "left", "outline": [[8, 0], [72, 16], [100, 656], [20, 684]],
      "holes": [[[36, 52], [46, 56], [46, 138], [30, 140]]]}
  ],
  "paints": {},
  "gloves": {"left": [584, 692], "right": [120, 692], "width": 100}
}
```

`version`, `size`, `eyes`, `mouth` and `chin` are required. An unknown field is refused.

## Fields

| Field | Value |
| --- | --- |
| `version` | `1` |
| `size` | `[width, height]` of the picture in pixels, exactly |
| `eyes` | Two eyes. The first is the one on the left of the picture; its layers and parameters end in L (`Iris.L`, `ParamEyeLOpen`), those of the second in R. |
| `eyes[].rim` | Four points on the edge of the eye opening, in this order: left corner, highest point of the upper lid, right corner, lowest point of the lower lid. Lashes stay outside. |
| `eyes[].iris` | Four numbers, not points: `[centre x, centre y, radius x, radius y]` of the whole coloured iris, with the part that a lid hides. The radii are half the width and half the height. |
| `eyes[].brow` | Optional. Three points along the middle of the eyebrow: left end, middle, right end. Leave it out when hair hides the brow. |
| `mouth` | Three points on the line where the closed lips meet: left corner, middle, right corner |
| `chin` | The lowest point of the chin. Everything from a little below it becomes the layer `Body`. |
| `angles` | Optional `[yaw, pitch, roll]`, each 0 to 1.5: how strongly the head turns, nods and tilts. Default `[1, 1, 1]`. Use less for a head that is already turned. |
| `overlays` | Optional, up to 24. What lies in front of the face: locks of hair, glasses, a ribbon. Each is cut out into a layer `Front.<name>`, and the picture behind it is filled in. The last one is drawn on top. |
| `paints` | Optional, up to 64. Layer name to a PNG that replaces the layer: `{"Head": "head.png"}` |
| `gloves` | Optional. Adds two drawn hands, hidden until they are raised, and the animation `Wave`. For a picture without visible hands. |

### Overlays

- `name`: its own ASCII name, up to 48 letters, digits or `.` `_` `-`, the first a letter.
- `motion`: `fixed` (glasses; only follows the head), `front` (fringe; parameter Hair1), `left` or `right` (hair at that side; Hair2 with ParamHairSideL or ParamHairSideR) or `cloth` (ribbon, collar; ParamCloth).
- `outline`: a polygon of 3 to 512 points. It closes by itself. Keep it close to the drawn edge.
- `holes`: optional, up to 16 polygons that are left out, such as the inside of a glasses frame.
- `maskPath`: a PNG of the size of the picture instead of the outline. Pixels with alpha 128 or more belong to the overlay; in a PNG without transparency, those with red 128 or more.

An overlay must not cover the lashes or the lids, or they stay when the eye closes.

### Paints

The PNG has the size of the picture, with the layer at its place and the rest transparent. Get one to start from with `plateLayers: ["Head"]`. Paths in `paints` and `maskPath` are relative to the guide and stay in its folder. The guide may have 1 MiB, its PNGs 128 MiB together.

### Gloves

- `left` and `right` are the wrists of the character's own hands. The left hand is on the right of the picture.
- `width` is the width of the palm, 24 to 512 px. The whole hand must fit into the picture: from the wrist 2.35 widths up, 0.98 down, 1.1 to the side of the thumb (the middle of the picture) and 0.85 to the other side.

## Limits

- Iris centres: at least 24 px and 4.5 % of the width of the picture apart.
- In `rim`, `brow` and `mouth`, x grows by at least 2 px from left to middle and from middle to right. An eye is at least 10 px wide and 4 px high, a mouth 10 px wide.
- The iris centre lies between the rim points. Its radius x is 1 to the width of the eye, its radius y 1 to twice the height.
- The eyes are above the middle of the mouth, the chin is below it.

## What you get

`output` is a new folder with `portrait.inx` (open it to edit, or give it to `studio_start`), `layers.psd`, the previews `neutral.png`, `wink.png` and `talk.png`, `parts.csv`, `controls.csv`, and a copy of the guide. The result names every layer (`layerNames`), parameter (`parameterNames`) and animation (`animations`).

Layers, back to front: `Body`, `Head`; for each eye X = L, R: `Sclera.X`, `Iris.X`, `UpperLid.X`, `LowerLid.X`, `Closed.X`, `Blush.X`, `Brow.X`; `Mouth`, `Tongue`, `Teeth`, `Lip.Top`, `Lip.Bottom`; `Front.<name>`; for each hand `Glove.X.Palm`, `Cuff`, `Little`, `Ring`, `Middle`, `Index`, `Thumb`.

## Check and correct

1. `neutral.png` must look like the picture. A seam or a smear shows an outline that misses the edge.
2. `wink.png` closes the eye on the left. Dark rests above or below it: move the rim to the edge of the opening, or take the lashes out of an overlay.
3. `talk.png` opens the mouth and turns the head. A split at the lips: put `mouth` exactly on the line between them.
4. Generate into another new folder. The output folder must not exist yet.

## Usual errors

| Message | Cause |
| --- | --- |
| `size must be [w, h]` | The numbers were read from a scaled picture. |
| `x must grow by at least 2 px` | The points of a rim run around the eye in another order, or from right to left. |
| `the eye on the left of the picture comes first` | The eyes are swapped, or a centre is wrong. |
| `the radii must be` | `iris` holds a diameter or a second point. |
| `unknown field` | A misspelled or invented key. |
| `Layer Iris.L contains no visible pixels` | The point is on a transparent or covered place. |
| `gloves.left: at width N the wrist must have x from … to …` | The hand would leave the picture. Move the wrist or use a smaller width. |
