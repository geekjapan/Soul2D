# Agent control: the contract for MCP, CLI and HTTP

Status: implemented. This page is the contract between the hosts, their clients and the person at the screen. When the code and this page differ, fix one of them in the same commit. Clients read [http-api.md](http-api.md), [commands.md](commands.md) and [studio-api.md](studio-api.md).

An AI agent must be able to do everything Soul2D can do, and above all perform the VTuber avatar live, over MCP, the command line and a plain HTTP API. A person at the screen keeps the final say.

## 1. Two hosts, one connection

| Host | Owns | Tools |
|---|---|---|
| Soul2D core or editor | The document, its revision and history | Every document and editor tool, and every `studio_*` tool |
| VTuber Studio | The live performance | Every `studio_*` tool |

The core and the editor forward `studio_*` calls to the Studio they started, or one they were attached to. An agent therefore builds an avatar and performs it on one connection. The forwarding runs on the connection thread, never on the thread that owns the document, so a long `studio_wait` does not hold up an edit or freeze the window.

The Studio desk page stays the only performance engine. It holds the source, looks, mapping, motion state, composite, audio mix and encoders. The Studio host holds the command ledger, events, grants, files, secrets, tokens and a checkpoint of the desk. With no person present the host runs the same page in a headless Chromium.

## 2. One definition source per host

- Studio tools are defined in `tools/studio/tools.json`. Stdio MCP, HTTP MCP, `/api`, the core, the editor, the manifest and [studio-api.md](studio-api.md) are built from it.
- Core and editor tools are defined in `rust/src/mcp.rs` and the modules it calls. The manifest, OpenAPI, `njc tools describe` and `tool_search` are derived from them.
- Every input schema is closed. An argument that is not declared is refused before anything runs, with the nearest declared name as a suggestion.
- Every tool has annotations: `readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`.

## 3. HTTP

All hosts listen on loopback by default, and serve:

| Route | Reply |
|---|---|
| `POST /mcp` | One JSON-RPC message |
| `POST /api/<tool>` | Body is the arguments object. An empty body means `{}` |
| `GET /api`, `GET /api/<tool>` | Tool list, one definition |
| `GET /openapi.json` | OpenAPI 3.1 built from the definitions |
| `GET /health` | `{"service":"soul2d","kind":"core"\|"editor"\|"studio","version","pid"}`, no bearer |
| `GET /api/events` | Server-sent events. Core and editor only. The Studio has `studio_wait` |

Success is `{"ok":true,"result":…}`, with `images:[{mimeType,data}]` when the tool returns pictures. The core and the editor repeat `revision` and `poseRevision` of the result beside `ok`, and send the bytes of a single picture when `Accept` names its type. Failure is `{"ok":false,"error":{"code","message","details"}}`. MCP failures carry `isError:true` and the same `error` object in `structuredContent`.

| Status | Codes |
|---|---|
| 400 | `bad_request`, `invalid_argument`, `unsupported_protocol` |
| 401 | `unauthorized` |
| 403 | `forbidden_origin`, `approval_required`, `approval_denied`, `person_only`, `grant_required`, `paused_by_operator`, `held_by_operator` |
| 404 | `unknown_tool`, `not_found`, `unknown_name`, `unknown_actor` |
| 405, 408, 411, 413, 431 | `method_not_allowed`, `request_timeout`, `length_required`, `too_large` or `result_too_large`, `headers_too_large` |
| 409 | `revision_conflict`, `identity_conflict`, `id_conflict`, `unsaved_changes`, `draft_open`, `dialog_open`, `no_document`, `wrong_format`, `cancelled`, and every other Studio refusal |
| 422 | `operation_failed` |
| 429 | `rate_limited` |
| 500, 501 | `internal_error`, `needs_editor` |
| 503, 504 | `busy`, `desk_offline`, `studio_offline`, `studio_starting`, `studio_closing`; `timeout` |

Studio refusals with status 409: `audio_locked`, `browser_permission`, `unmapped_channels`, `unsupported_gesture`, `guest_controls_pose`, `clip_controls_pose`, `too_many_clips`, `limit_reached`, `file_refused`, `different_model`, `not_ready`, `program_locked`, `already_active`, `not_active`, `dependency_failed`, `render_refused`, `browser_missing`, `browser_sandbox`.

A message never repeats a value the caller sent beyond a name of 48 characters, and never carries a secret.

## 4. Finding a host

A host that listens writes these files in the config directory, mode 0600, and removes them on a clean exit. The next host, or `njc hosts`, removes the files of a killed one when its record names a process that is gone:

- `mcp-<port>.token`: address on line 1, bearer on line 2. This is the format `njc` already reads.
- `mcp-<port>.json`: `{"schema":1,"kind","pid","address","url","auth":"token-file"|"env"|"none","version","title","startedAt"}`. No secret.
- `mcp-<port>.desk`: only for a headless Studio, the desk URL with its secret. `njc open studio` opens it in the person's browser and never prints it.

`njc` chooses by `--port`, then `--kind`, then the live host on 8088, then the only live host. It takes a Studio only when asked for one or when it is the only host.

## 5. Studio commands

Every acting tool makes one command. `id`, `wait` and `timeoutMs` are optional on all of them.

- `id`: repeating an id with the same tool and arguments returns the first record and does nothing. The same id with other arguments is `id_conflict`.
- `wait`: `none`, `applied` (default), `settled` or `ended`.
- `start:{delayMs?,after?,at?}` on `studio_pose`, `studio_motion`, `studio_say` and `studio_play` schedules on the desk clock.

The reply is the record: `{id,seq,tool,actor,state,frame,data,notes}`. States are `queued`, `applied`, `settled`, `ended`, `refused`, `expired`, `replaced`, `cancelled` and `failed`. `applied` means the desk executed it, and `frame` is the first program frame that contains it. A call never reports success for something that did not happen.

Delivery: each `/render` reply carries `X-Studio-Commands: <latest seq>`. The desk fetches at once when it is behind. The 125 ms loop stays as a heartbeat. There is no long poll, because Chromium allows six connections per origin and rendering, recording and broadcasting already use them.

Everything an agent starts ends by itself. A pose has a lease, a motion has a length, speech has a duration. When the agent goes silent the avatar returns to its source, or to idle life with blinks, breath and small gaze changes.

## 6. Studio tools

`studio_start` starts or attaches to a Studio and exists in the core and the editor only. The other sixteen are `studio_status`, `studio_picture`, `studio_wait`, `studio_pose`, `studio_motion`, `studio_say`, `studio_stop`, `studio_play`, `studio_set`, `studio_library`, `studio_profile`, `studio_record`, `studio_broadcast`, `studio_devices`, `studio_guest` and `studio_quit`.

`studio_picture` returns a JPEG by default, or PNG on request, of one complete program frame. It never shows an avatar that is away, and it reports no pose for it.

## 7. Authority

| Class | What | When |
|---|---|---|
| Always | Reading, `studio_stop`, Away, muting or lowering, and stopping a recording, a broadcast, a device or a guest link | Also while paused |
| Perform | Everything else without a grant | Unless a person paused the agent |
| `record` | Start a recording, export takes | On by default. New files go only into the recordings folder, a folder of the models or one given with `--agent-files` |
| `devices`, `guest`, `broadcast` | Open a camera or microphone, connect a guest, go live | Only after a person granted it |

- A person grants at launch with `--agent-allow`, with `SOUL2D_STUDIO_ALLOW` in the environment of the core or editor, or with the checkboxes on the desk. No tool can grant.
- A stream key comes from a person: the desk's **Allow agent to use** button, or `SOUL2D_STREAM_SERVER` and `SOUL2D_STREAM_KEY` in the host's environment. An agent names the destination and never sees the server or the key. Nothing writes them to disk.
- What a person did with Away or mute, an agent does not undo: it can neither unmute nor raise the volume.
- The grants bound the tools. They are not isolation from an agent that has a shell under the same account.

## 8. When a client goes away

Losing the MCP client does not end the show. The agent's motion eases out and the recording and broadcast go on. `--exit-with-client` ends the Studio with its client. A core or editor that ends in an orderly way also ends the headless Studios it started, since nobody would see them, even while a person has the agent paused. Ctrl+C in the terminal of a core or an editor counts as orderly; a Studio with a person at its desk goes on. Every way of ending finishes the recording first. The Studio is gone within 17 s, or 47 s if an export runs when it is asked to quit. A Studio that nobody can reach, with no page of a person, no agent request for ten minutes and no output running, exits by itself.

## 9. Document edits

- One revision gate at the head of the session checks `expectedRevision` for every edit, undo, redo, history move and save. A stale value is `revision_conflict` and changes nothing.
- `poseRevision` counts preview changes, which do not move `revision`.
- `edit_batch` runs up to 256 edits on a fork and commits them as one undo step, or not at all.
- `values_set` sets many preview values with one refresh. `parameters_list` is the small way to find a parameter.
- Replies are `full` or `brief`. Callers on protocol 2025-06-18 and later, `/api` and `njc call` get `brief` unless they ask. Older callers see today's replies.
- A call that would discard unsaved work is refused with `unsaved_changes`, on the headless host too, unless it passes `discardUnsaved:true` with a matching `expectedRevision`.

## 10. Command line

`njc call TOOL [key=text] [key:=json] [--json JSON|@FILE|-]` calls any tool on any host. Exit status: 0 success, 1 the tool refused, 2 usage, 3 no host, connection lost or timeout. `njc hosts`, `start`, `open studio`, `stop`, `wait`, `events`, `bridge`, `tools describe` and `tools search` cover the rest, and `--project FILE` works with no host. `soul2d-core convert|render|export|validate` does one job and exits.

## 11. What stays with a person

Sharing one's own camera with a guest, stream keys and TURN credentials, granting, approving a permission request of the built-in coding agent, weakening autosave or the question before unsaved work is lost, deleting the autosaves that the editor offers to restore, and choosing which program runs as that agent.
