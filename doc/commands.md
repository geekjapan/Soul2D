# Commands

Three ways to use Soul2D without its window:

- `njc` calls any tool of a host that runs, or of a file. See [njc](#njc).
- `soul2d-core convert`, `render`, `export` and `validate` do one job and end. See [One job](#one-job).
- `soul2d-core` without a command reads JSON lines. See [JSON lines](#json-lines).

`doc/commands.manifest.json` is the machine-readable list of the tools. It is generated from the tool registry in
`rust/src/mcp.rs` and must not be edited by hand. The live avatar tools are also in [studio-api.md](studio-api.md), and
plain HTTP is in [http-api.md](http-api.md). The result of a call is described in [command_palette.md](command_palette.md).

The programs are in `out/rust/debug/` after `./tools/build-rust-core.sh`.

## njc

```sh
njc start core -- --project "$PWD/model.inx"      # start a host in the background; also editor and studio
njc hosts                                         # what runs on this computer
njc call nodes_list                               # run a tool, print only its result
njc call node_rename id:=2 name=Head              # key=text; key:=number, true, false, list or object
njc call edit_batch --json @edits.json            # arguments from a file, from - (stdin) or as text
njc call bounds
njc call render width:=400 height:=400 bounds:='[-100,-100,100,100]' --save-image head.png
njc call save path="$PWD/model.inx"               # paths are absolute, on the computer of the host
```

Find a tool and its arguments:

```sh
njc tools search rename node
njc tools describe node_rename
```

End the host. It refuses while there are unsaved changes:

```sh
njc stop
```

Without a host, `--project` opens a file, runs one command and ends. `--save` writes the file, `--save-as FILE` another one:

```sh
njc --project model.inx call parameters_list filter=Angle
njc --project model.inx --save call node_rename id:=2 name=Head
```

| Command | What it does |
| --- | --- |
| `call TOOL [key=text] [key:=json] [--json OBJECT\|@FILE\|-]` | Runs a tool and prints its result. Replies are brief; `--full` asks for everything. |
| `tools list`, `tools describe NAME...`, `tools search WORDS...` | The tools of the host. |
| `tools call NAME [--json ...]` | The same as `call`, with the whole JSON-RPC response. |
| `resources list\|templates\|read URI`, `prompts list\|get NAME`, `find SELECTOR`, `read UUID` | MCP resources and prompts. |
| `wait [--types a,b]` | Returns when the document or the window changes. |
| `events [--types a,b]` | Prints one JSON event a line until you interrupt it. |
| `hosts [--json]` | The hosts that run on this computer. |
| `start core\|editor\|studio [-- ARGUMENTS]` | Starts a host in the background and prints its address. Its log is in `logs` in the config directory. |
| `stop` | Asks the host to end. It may refuse. Nothing is killed. |
| `bridge` | Serves MCP on stdin and stdout and passes it to the running host. |

**Which host.** `--port PORT`, else `--kind core|editor|studio`, else the host on port 8088, else the only one that runs.
A Studio is taken only when you ask for it or when nothing else runs. `njc` reads the token of the host by itself; see
[http-api.md](http-api.md#find-the-address-and-the-token).

**Exit status.** 0: the command succeeded. 1: the tool refused. 2: wrong command line. 3: no host, a lost connection, a
timeout or a wrong token. A refusal is on stderr with its code, details and a hint; `--json-errors` writes it as JSON.
`--ignore-tool-error` keeps status 0 for `tools call`. `--timeout SECONDS` limits the whole command. The default is 300.

### Perform the avatar

```sh
njc start studio -- --headless "$PWD/model.inx"
njc --kind studio call studio_status
njc --kind studio call studio_motion actor:=1 gesture=nod id=nod1
njc --kind studio call studio_picture after=nod1 --save-image now.jpg
njc --kind studio stop
```

Without `--headless` the desk opens in your browser. `njc open studio` opens the desk of a headless one, where a person can
watch, pause the agent and allow devices. More is in
[the performance guide for agents](../.cursor/skills/operate-soul2d/families/studio.md).

## One job

```sh
soul2d-core validate model.inx
soul2d-core convert model.inx model.glb
soul2d-core convert layers/ new.inx
soul2d-core convert avatar.iki edit.inx --report
soul2d-core convert edit.inx copy.iki --report
soul2d-core render model.inx face.png --width 800 --height 800 --value ParamAngleX=0.5
soul2d-core render model.inx frame.png --animation Sway --frame 10
soul2d-core export model.inx sway.mp4 --animation Sway
soul2d-core export model.inx frames/ --animation Sway --fps 10
```

| From | `convert` writes |
| --- | --- |
| `.inx`, `.inp`, `.iki` | `.inx`, `.inp`, `.iki`, `.gltf`, `.glb` |
| `.psd`, `.kra`, `.model3.json`, a folder of images | `.inx`, `.inp`, `.gltf`, `.glb` |
| `.cmo3` | `.inx`, `.inp`, `.gltf`, `.glb`, `.cmo3` |
| `.can3` | `.inx`, `.inp`, `.gltf`, `.glb` |

The [Iki guide](../user-doc/tutorial/en/08-iki.md) covers embedded textures, supported rig
features and loss reports. Use `import_iki` and `export_iki` on a running host.

`export` writes `.mp4`, `.webm`, `.mov`, `.gif` or a folder of PNG frames. Video needs `ffmpeg`.

| Option | Meaning |
| --- | --- |
| `--overwrite` | Replace the output. In a folder, only its `frame-N.png` files. |
| `--report` | For `convert`, `export` and `validate`: add everything the import and the conversion say. Without it the result has only `warnings`. |
| `--model FILE` | The `.cmo3` or `.model3.json` of a `.can3`. Default: the file it names, in the same folder. |
| `--units-per-metre N` | Canvas units in one metre of a `.gltf` or `.glb`. Default 1000. |
| `--acknowledge-rights` | Write a `.gltf` or `.glb` although the model carries rights data. |
| `--iki-prefer-keys` | When writing an `.iki` copy, omit springs and fully keyed chains that override motion or loop keys. The setting affects the whole copy. A partly keyed chain stops export. |
| `--width`, `--height` | Default 1024. `export` takes the size of the model's camera when it has one, and always even numbers. |
| `--value NAME=N[,N]` | A parameter by name, UUID or Live2D ID. |

The result is JSON on stdout and progress is on stderr. The exit status is 0 for success, 1 for a refusal and 2 for a wrong
command line. An output that exists is not replaced without `--overwrite`.

## JSON lines

`soul2d-core` without a command reads one JSON request a line and writes one reply a line:

```sh
printf '%s\n' '{"tools":"list"}' '{"tool":"nodes_list","arguments":{},"id":1}' | soul2d-core
```

`{"tools":"list"}` lists the tools. `{"tool":NAME,"arguments":{…},"id":…}` runs one with the names of the manifest, and
`id` comes back in the reply. `succeeded` says whether it worked, and `error` has `code`, `message` and `details`.
Save before the input ends: unsaved changes are gone then. The MCP and HTTP hosts keep a recovery snapshot instead.

## Editor settings

While no editor is open, `soul2d-editor --settings` reads and writes its settings without a window:

```sh
soul2d-editor --settings list
soul2d-editor --settings get MaxUndoHistory
soul2d-editor --settings set MaxUndoHistory 200
```

It exits with 1 for a refusal, also while an editor is open, and with 2 for a wrong command line.

## The manifest

### Regenerate and check

```sh
./tools/verify-command-manifest.sh
```

The script runs `soul2d-core --export-command-manifest doc/commands.manifest.json`,
runs it again with `--check` (exit 1 if the file differs from a fresh export), and
validates the JSON. It then runs `tools/verify-operating-skill.py`, `tools/verify-editor-dispatch.py`,
`tools/gen-gui-entries.py --check`, `tools/verify-operation-inventory.py`, `tools/gen-edit-ops.py --check`,
`tools/gen-op-arguments.py --check`, `tools/verify-documented-calls.py` and `tools/gen-studio-api.py --check`.
To only check, without writing:

```sh
cargo run --offline --manifest-path rust/Cargo.toml --target-dir out/rust --bin soul2d-core -- \
  --export-command-manifest doc/commands.manifest.json --check
```

### Shape

The file has two top-level keys:

- `generator`: the string `soul2d-core --export-command-manifest`.
- `commands`: an array sorted by `id`. Each entry has:

| Key | Meaning |
| --- | --- |
| `id` | Tool name, as listed by `njc tools list` (for example `NodeCommand_AddNode`). |
| `title` | A short name for people. |
| `description` | The tool description. |
| `annotations` | The MCP hints `readOnlyHint`, `destructiveHint`, `idempotentHint` and `openWorldHint`. |
| `inputSchema` | The JSON Schema of the tool arguments, inline (no `$defs`). |
| `scope` | Currently always `["global"]`. |
| `mcpExposed` | Currently always `true`; every listed tool is registered with MCP. |
| `headless_ok` | `true` when the tool runs in `soul2d-core` without a window. `false` for the `editor_*` tools other than `editor_state`, which set editor state: only `soul2d-editor` runs them, and `soul2d-core` refuses them (see "Editor State" in [mcp_api.md](mcp_api.md)). |
| `effect` | Slug for what the tool does, set by `effect_of` in `rust/src/manifest.rs`; see below. |
| `guiEntry` | Optional. Array of the Soul2D GUI entries that reach the tool, from `rust/src/manifest_gui_entries.rs`. A tool that `doc/gui-operation-inventory.md` does not name has no `guiEntry` key. |

`effect` values, in the order the exporter decides them:

- `-`: the tool reads and changes nothing (the `READ_ONLY` list).
- `project-reset`, `file-write`, `import`, `clipboard-write`: tools named in the lists of the same name.
- `application-lifecycle`: ends or starts a program: `editor_quit`, `host_shutdown`, `studio_start`, `studio_quit` and
  the tools that start, stop or send to the built-in coding agent. A `studio_*` tool takes its slug from
  `tools/studio/tools.json`.
- `document-edit`: the operation reaches a document-replacing sink
  (`rust/src/manifest_edit_ops.rs`, generated by `tools/gen-edit-ops.py`).
- `editor-state`: any other `editor_*` tool.
- `session-state`: the operation changes state the session holds without replacing the document (also from
  `manifest_edit_ops.rs`).

The exporter omits `effect` for a tool none of these rules reaches. The checked-in manifest has an `effect` on every
entry. The exporter code does not guarantee that, so do not rely on it.

### What it no longer records

The earlier manifest was generated by the D application from per-command
metadata. These fields have no Rust source and are no longer produced:
`runnable()`, `shortcutRunnable()`, hidden Command Browser arguments, the node
template switch, `guiDisplay`, and the `rustCore` support lists. The long
D-era table of command classes and their source files was removed with them. It
described `.d` files that no longer exist, and nothing can regenerate it.

## In the editor

In the editor's Command Browser, Enter or a double-click runs a tool at once when it needs no input. For the others, select
it, edit the JSON, then click **Run Command**. The template has the required fields only, so omitted fields keep their
defaults. The `studio_*` tools run over MCP and HTTP, not from the Command Browser.

See [mcp_api.md](mcp_api.md) for the MCP resources.
