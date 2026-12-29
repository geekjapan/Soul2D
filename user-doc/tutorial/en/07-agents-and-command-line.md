[日本語](../ja/07-agents-and-command-line.md)

# Work with an agent and the command line

An AI agent, a script or you in a terminal can use every tool of Soul2D: build and rig a model, animate it, export it and
perform it live. This page shows how to connect one. The commands use a release build. Run them from the repository.

```sh
./tools/build-rust-core.sh --locked --release --features gui
```

## Let an agent use your editor

You see every change in the window, and **Undo** takes it back.

Most agents start their tools from a small settings file. For an agent that reads `mcpServers`, use the absolute path of
the editor:

```json
{
  "mcpServers": {
    "soul2d": { "command": "/path/to/out/rust/release/soul2d-editor", "args": ["--mcp"] }
  }
}
```

The agent then opens the editor itself. To connect it to an editor that you opened, start the editor with a port. Then
the agent uses `njc` as its connection:

```sh
./out/rust/release/soul2d-editor --mcp-port 0 model.inx
```

```json
{
  "mcpServers": {
    "soul2d": { "command": "/path/to/out/rust/release/njc", "args": ["--kind", "editor", "bridge"] }
  }
}
```

`0` picks a free port. The editor listens on your own computer only and asks for a token, which `njc` finds by itself. You
can also switch the connection on in **Settings** under **MCP server (this editor)**.

An agent that works alone does not need the window. Use `soul2d-core` with `["--mcp"]` in the same way.

## What to expect

- The agent and you share one document. If you change something, the agent's next edit on the old state is refused and it
  has to look again.
- A larger change comes as one undo step.
- Unsaved work stays. Opening another file, or closing, is refused until the document is saved or the agent is told to
  give the changes up.
- What you are typing in a panel is a draft. Saving waits until it is applied or discarded.
- An open question of the editor, such as **Save** or **Discard**, can be answered by the agent. Tell it which you want.
- Some things stay with you: the address of the MCP server, the program of the built-in agent, stream keys and permissions
  in VTuber Studio.
- Copies of unsaved work are kept. After a crash the editor offers them; `soul2d-core` lists them with `recovery_list`.

Give the agent the [operating guide](../../../.cursor/skills/operate-soul2d/SKILL.md). It has the loop of looking, acting and
checking, and a table for each group of tools. Over MCP the agent can read it as
`resource://soul2d/skill/operate-soul2d`.

## Use it from a terminal

`njc` runs one tool and prints the result. `key=text` sends text and `key:=value` sends a number, true, false or a list.

```sh
./out/rust/release/njc start core -- --project "$PWD/model.inx"
./out/rust/release/njc call nodes_list
./out/rust/release/njc call node_rename id:=2 name=Head
./out/rust/release/njc call save path="$PWD/model.inx"
./out/rust/release/njc stop
```

To find a tool, ask with plain words:

```sh
./out/rust/release/njc --project model.inx tools search rename node
./out/rust/release/njc --project model.inx tools describe node_rename
```

For one job, no host is needed:

```sh
./out/rust/release/soul2d-core validate model.inx
./out/rust/release/soul2d-core convert model.inx model.inp
./out/rust/release/soul2d-core render model.inx face.png --width 800 --height 800
./out/rust/release/soul2d-core export model.inx clip.mp4
```

`convert` reads INX, INP, [Iki v1](08-iki.md), PSD, KRA, `.model3.json`, CMO3, CAN3 and a folder of images. An output that exists is kept unless
you add `--overwrite`. Video needs FFmpeg. [Commands](../../../doc/commands.md) has every option.

## Use it over HTTP

Any program can call the same tools with a `POST` request. [HTTP API](../../../doc/http-api.md) shows how, with examples.

## Next

- [Perform with an agent](06-vtuber-studio.md#perform-with-an-agent) in VTuber Studio.
- [Turn one PNG into an editable portrait](portrait.md), by hand or with `portrait_generate`.
