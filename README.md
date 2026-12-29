# Soul2D

English | [日本語](README.ja.md)

Soul2D is an experimental 2D model editor with a Rust editing core.
The project was previously named VSoul25D. The executables are `soul2d-core`
(headless CLI and MCP host), `njc` (MCP client) and `soul2d-editor` (experimental
GUI). C ABI symbols, MCP resource identifiers, and the legacy settings directory
keep their earlier names for compatibility.
It develops the code and workflows inherited from
[nijigenerate](https://github.com/nijigenerate/nijigenerate) and
[Inochi2D](https://github.com/Inochi2D/inochi-creator).

**Development status: incomplete. Binary distribution is stopped.**
This repository is available for source review and development. There is no
supported release, installer, Nightly build, or Flatpak distribution.
The repository starts from a new Git history; earlier development history is not published.

## Current scope

The Rust Session owns document state, revisions, undo/redo, and persistence.
Clients are a JSONL CLI, stdio and HTTP MCP, the `njc` MCP client, and an
experimental Rust GUI with an ACP agent panel. The earlier D application has
been removed; [the migration map](doc/rust-module-migration-map.md) lists what
replaced each D module and the gaps that remain.

Current work includes INP/INX editing, scene previews, parameter and deformer
operations, and bounded inspection and editing of CMO3/CAN3 source files.
Use an INX project to build, rig, pose, animate and save an editable model
in Soul2D. You do not need to install Cubism Editor or its SDK.
[Model compatibility](doc/acceptance-scope.md) concerns how the model looks
and moves. Cubism project file interchange is outside that goal.
The [standalone modeling tutorial](user-doc/tutorial/en/03-standalone-model.md)
starts with a layered PSD, individual PNGs or an existing Live2D runtime
model (`.model3.json`, `.moc3` and textures). For a single flat image,
[review the proposed Parts](user-doc/tutorial/en/05-illustration.md) before
rigging. Save the INX and reopen it to keep editing.
Support varies by format and operation. Reading or saving a source file does
not establish correct rendering or playback in another editor.

In an INX clip, open **Timeline > Media tracks** to animate images and guides or
set WAV volume keys alongside the model's parameter and vertex animation.
Preview the motion in Soul2D and hear the mix in an exported video.

In **CAN3 source / edit anchors**, place an Image, Guide or Sound track using a linked resource.
You can add missing Image channels in supported layouts and edit scalar keys,
handles, interpolation and position keys. Only linked projects created by Soul2D
support volume keys. Imported CAN3 Sound tracks keep their fixed volume.

The following work remains incomplete:

- Packaging: `build-aux/osx/BuildUniversal.sh` builds an unsigned macOS app
  bundle from the Rust binaries (universal `x86_64 arm64` build run on an arm64 host; the `x86_64` slice was
  only smoke-started under Rosetta; the DMG was built and mounted). The Flatpak manifest and the WiX project
  are built only by `.github/workflows/packaging.yml`; neither package was installed on a user's machine, and
  nothing is signed. See [BUILD.md](BUILD.md).
- Broader editor interaction testing. Checks include a create/undo/save/reopen flow on macOS
  and image and sound key edits under a virtual Linux display.
- Live2D runtime data export beyond the display information and the physics settings: `live2d.cdi3.export` writes
  `.cdi3.json` and `live2d.physics3.export` writes `.physics3.json`, while `.model3.json`, `.pose3.json`, `.exp3.json`
  and `.moc3` are not written.
- Native ArtPath evaluation and drawing, Glue creation and editing, and the
  deformer cases no sample could measure. Stored ArtPath control points can be edited; this does not
  establish native drawing support (see [doc/live2d-authoring.md](doc/live2d-authoring.md)).
- Production validation of Windows, macOS, and GPU backends such as Metal,
  CUDA, Vulkan, and ROCm.

Use copies of your models for experiments.

## Documentation

- [Tutorials](user-doc/tutorial/en/01-model-structuring.md): structure a model and
  [define its parameters](user-doc/tutorial/en/02-parameter-definition.md).
- [Animate images, guides and sound](user-doc/tutorial/en/03-animation-media.md) in an INX clip.
- [Draw, trace, animate and clip brush strokes](user-doc/tutorial/en/04-brush-strokes.md) in an INX model.
- [Split an illustration, review part roles and add face and hair controls offline](user-doc/tutorial/en/05-illustration.md).
- [Build an editable portrait from one PNG](user-doc/tutorial/en/portrait.md) with separate eyes, lips and foreground layers.
- [VTuber Studio](user-doc/tutorial/en/06-vtuber-studio.md) performs a saved model with local tracking and an OBS output.
- [Work with an agent and the command line](user-doc/tutorial/en/07-agents-and-command-line.md).
- [Edit an Iki v1 model, preview a pose and export an Iki copy](user-doc/tutorial/en/08-iki.md).
- [Command Browser](user-doc/command-browser.md): run actions and tools inside the editor.
- [CMO3 and CAN3 capacity](doc/authoring-capacity.md) lists tested editing workflows and file limits.
  If a render exceeds the 640 MiB working-memory limit, try smaller output dimensions.
- [Build from source](BUILD.md) and [translate the editor](TRANSLATING.md).
- [Developer documentation index](doc/README.md): [architecture](doc/ARCHITECTURE.md),
  [MCP API](doc/mcp_api.md), and [format conversion map](doc/format-conversion-map.md).

English is the canonical language of the documentation. Japanese versions exist for user-facing pages and
link back to the English text.

## Build from source

See [BUILD.md](BUILD.md) for prerequisites and build commands.

For the Rust core and CLI, after installing Rust and Cargo:

```sh
cargo fetch --locked --manifest-path rust/Cargo.toml
./tools/build-rust-core.sh --locked
printf '%s\n' '{"op":"new"}' | ./out/rust/debug/soul2d-core
```

The CLI returns a JSON response. To use stdio MCP:

```sh
./out/rust/debug/soul2d-core --mcp
```

For the experimental Rust GUI:

```sh
./tools/build-rust-core.sh --locked --features gui
./out/rust/debug/soul2d-editor
```

A graphical desktop and OpenGL are required for the GUI.

## Use it from an agent, a terminal or HTTP

An AI agent or a script can use every tool of Soul2D and perform a live avatar. An open editor can be driven too:
`./out/rust/debug/soul2d-editor --mcp-port 0` serves MCP and HTTP on a free port, and `--mcp` serves MCP on stdin and
stdout. While no editor is open, `soul2d-editor --settings` with `list`, `get KEY` or `set KEY VALUE` reads and writes its
settings.

- [Work with an agent and the command line](user-doc/tutorial/en/07-agents-and-command-line.md) is the start.
- [Perform with an agent](user-doc/tutorial/en/06-vtuber-studio.md#perform-with-an-agent) in VTuber Studio.
- Reference: [commands](doc/commands.md), [HTTP API](doc/http-api.md), [Studio tools](doc/studio-api.md).

## Continuous integration

CI runs on pull requests targeting `main`, pushes to `main`, and manual dispatches.

- [Rust CI](.github/workflows/rust-core.yml) builds and tests the core, CLI and GUI on Linux, Windows
  and macOS. Linux also runs the editor on headless X11 and Wayland and checks media exports with FFmpeg.
- [Packaging](.github/workflows/packaging.yml) builds the Flatpak bundle and the Windows MSI and smoke-tests
  them, when the files they are assembled from change.

CI leaves signing and publication to the release process. Check the fixtures and limits in the
[acceptance notes](doc/acceptance-scope.md) when assessing support for your files.

## Contribute and report issues

Report Soul2D problems in
[this repository's issue tracker](https://github.com/geekjapan/Soul2D/issues).
Include your commit hash, platform, build command, and reproduction steps.
Remove credentials, personal paths, and model data from logs and screenshots.
Do not attach third-party models without redistribution permission.

Keep changes focused, preserve unknown source data when editing formats, and
verify the behavior you change. Manual checks and optional automated tests are
described in [BUILD.md](BUILD.md).

## License and acknowledgements

Project code is licensed under [BSD-2-Clause](LICENSE).
The original Inochi2D and nijigenerate copyright notices and
[contributor credits](CONTRIBUTORS.md) are retained.

Project artwork is self-authored and generated by
`tools/generate-project-artwork.py` (see [res/ARTWORK.md](res/ARTWORK.md));
inherited artwork was replaced under the BSD-2-Clause project terms.
Bundled fonts, vendored code, and external dependencies have their own
notices and terms. See [THIRD_PARTY.md](THIRD_PARTY.md).
The BSD license does not grant rights to third-party models, branding, or
trademarks. Live2D and Cubism names identify formats and compatibility targets;
Soul2D is an independent project and is not affiliated with Live2D Inc.

Current third-party notices and publication limits are in [THIRD_PARTY.md](THIRD_PARTY.md).
