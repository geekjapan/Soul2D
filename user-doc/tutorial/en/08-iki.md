English | [日本語](../ja/08-iki.md)

# Edit an Iki model in Soul2D

Start with a self-contained [Iki](https://github.com/zeikar/iki) v1 `.iki` model. Keep the
original file and use INX for the editable project. The editor, core and Studio read the
model locally. No Iki installation, browser extension or upload is needed for conversion.

## Try the included example

After a [GUI build](../../../BUILD.md), run these commands from the repository root.
The example uses a solid rectangle with one control for the eyelid.

```sh
core=./out/rust/debug/soul2d-core
sample=rust/tests/fixtures/eye.iki
"$core" validate "$sample" --report
"$core" render "$sample" eye.png --value ParamEyeLOpen=0.25
"$core" convert "$sample" edit.inx --report
"$core" convert edit.inx returned.iki --report
"$core" validate returned.iki --report
```

Choose unused output names. The CLI replaces an existing file only with `--overwrite`.
The report lists imported features, warnings and anything left out under `notConverted`.

## Edit and return a copy

1. Choose **File > Import > Import Iki model**, drop the file on the editor, or run
   `./out/rust/debug/soul2d-editor --open rust/tests/fixtures/eye.iki`.
2. In Parameters, move `ParamEyeLOpen` between 0 and 1. The eye changes height.
   Other models expose their own parameter IDs. Paired warp controls may also have
   an auxiliary two-axis parameter. Edit the source controls to pose the model.
3. Save the untitled document as `edit.inx`. Reopen that file to keep working.
4. Choose **File > Export > Export Iki model** and give the copy a new name. The
   editor uses the `.iki` extension and keeps the current INX document open. Review
   the notice for omitted items, then import the copy to check its appearance.

On an MCP host use `import_iki` with a local `path` and `export_iki` with a different
`path`. The JSON lines operations are `import.iki` and `export.iki`. Save unsaved work
before replacing the document. A regular project save writes INX.

## Preview motion

An expression becomes a held clip named `Expression / <id>`. Each parameter has one
key at frame zero. The lane can add, multiply or replace the current value. A motion
uses its group name. A loop is named `Loop / <group>`. Additional variants have
suffixes such as `[2]`. Use the timeline or pass the exact clip name to
`render --animation` with `--frame`. Key times are in frames in the editor and
seconds in Iki. Unmoved keys retain their exact times until you change the frame rate.

A single motion preview fades against the current pose. A loop preview shows one pass
at full weight. Expression and loop transition times are kept for playback in Iki.
Use `physics.step` to advance spring and chain outputs, and `physics.reset` to return
to the initial state. Seeking a clip resets physics. Head tracking, microphone input
and procedural idle behavior are separate from the authored keys.

[VTuber Studio](06-vtuber-studio.md) accepts the original `.iki` or the saved INX.
In **Layered clips**, select an expression, check the controls it should affect and
enable **Loop until stopped** to hold it. With **Replace**, Iki blends the expression
or motion fade over your live pose and earlier layers. **Add from rest** applies
the difference from the default pose.

Turn on **Secondary motion** to drive the model's springs and chains from the live
pose. Recorded takes include the simulated values. A layer keyed on an output takes
priority over that simulation. **Animation** plays the stored keys directly.

When exporting a take, keep the same source files in the original performer order.
The take creates a new INX project. Export that project to Iki to share its motion
as `Studio Take`. The writer keeps ordinary INX parameter clips with linear keys and
forced lanes. `Idle` becomes an Iki loop and cannot key blinks, breathing or ambient
sway. The report names skipped clips under `skippedAnimations`. Linked audio stays
with the project and is counted under `notConverted.audioTracks`.

After **Stop recording**, choose **Make INX and Iki** in the Studio's **Recording**
section to export the last take. For a finished recording you can also run
`python3 -I tools/studio/takes.py --core out/rust/debug/soul2d-core --recording /path/to/Studio-take --iki model.iki`.
Append the second model path for a duet. Each actor and segment gets its own INX,
an Iki copy that prefers recorded keys and an `.iki.report.json` file. Read `motion`
for the exact clip name and `preferredKeys` for physics changes. If any segment
cannot carry the take, the export stops and removes its new folder. Omit `--iki`
to keep just the editable projects and any audio.

From a Studio client, call `studio_record` with `{"operation":"export_iki","wait":"ended"}`
after the recording finishes. This exports the last take. Use `take` for a named
recording. Check `data.files` for the Iki paths once the command ends.

### Keep recorded motion in an Iki player

An Iki player applies physics after motion and loop keys. By default the export
keeps the rig and lists affected parameter IDs under `physicsOverrides`. To play
the recorded values, check **Prefer motion keys over Iki physics** in the export
dialog and choose a new file. On the command line, write a separate copy with
`soul2d-core convert take.inx recorded.iki --iki-prefer-keys --report` or set
`preferKeys` to `true` in `export_iki`. This removes conflicting springs and fully
keyed chains from the entire copy, including when other clips play. Check
`preferredKeys` and `notConverted`. If any output on a conflicting chain has no
keys, the export stops. The original INX retains every driver.

## Check compatibility

- The reader accepts JSON up to 64 MiB with solid parts or embedded base64 PNG or JPEG
  textures. External files and URLs are never fetched. The writer embeds PNG textures.
- The original `generator` labels for the tool, rigger and plugin survive editing and export.
- The interchange includes textured triangle meshes, draw order, clips, animated
  occlusion, transforms, one- and two-axis warps, rectangular grids and matrix
  deformers. INX uses downward Y and radians. Iki uses upward Y and degrees.
- Several Iki parameters can add to one scale axis. Keep the editable INX or Iki
  copy for these rigs. A different INP player may multiply those factors instead.
- Use normal blending and linear parameter bindings. Unsupported node types,
  nonlinear transform bindings, unsupported links or protected rights metadata can
  prevent export. Preserve the INX project with its original metadata.
- Cameras, unrelated extension data and unsupported native animation tracks have no
  general Iki representation. Check `--report` before using the exported file.
  An INP conversion can also list unbaked deformers. Check the result in the intended
  player before distributing it.

## Verify interoperability offline

The optional [comparison script](../../../tools/verify-iki.cjs) uses the MIT-licensed
`@ikijs/editor@0.61.0`, `@ikijs/format@0.18.0` and `@ikijs/engine@0.17.2`. With those
exact packages available in a local Node module directory, run
`NODE_PATH=/path/to/node_modules node tools/verify-iki.cjs`. It builds a synthetic
rig, saves and reopens INX, exports Iki and checks vertex positions, clip samples
and physics against the reference packages. It requires no model assets or devices.

For a pixel comparison, set `SOUL2D_IKI_BROWSER` to a local Chromium executable
with WebGL2 support and run the same command. The [player check](../../../tools/verify-iki-player.cjs)
uses the official `IkiPlayer` to draw a coloured rig and a textured model with
clipping and animated occlusion. It compares all six frames before and after
the INX round trip. The browser uses a temporary profile and a local page.

To check recording and replay with the included eyelid sample, run
`python3 -I tools/studio/verify_iki.py` with the Studio Python dependencies and FFmpeg.
It compares the frames of the original performance and both exported copies.
