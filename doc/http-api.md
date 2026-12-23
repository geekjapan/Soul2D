# HTTP API

Soul2D answers plain HTTP on your own computer. Every tool that an MCP client can call is also one `POST` with a JSON
body. You can use it from a shell script, a browser extension, a stream deck or any programming language.

Tools are listed in [commands.manifest.json](commands.manifest.json) and, for the live avatar, in
[studio-api.md](studio-api.md). `njc` does the same from the command line without any of the steps below; see
[commands.md](commands.md).

## Start a host

| Host | Command | Offers |
| --- | --- | --- |
| Core, no window | `soul2d-core --mcp-port 0 --project model.inx` | the document tools and the `studio_*` tools |
| Editor | `soul2d-editor --mcp-port 0 model.inx` | the same and the `editor_*` tools |
| VTuber Studio | `soul2d-core --studio --headless --mcp-http model.inx` | the `studio_*` tools without `studio_start` |

`0` picks a free port. The Studio picks one unless you pass `--port`. A Studio that the core or the editor started with
`studio_start` also has its own address.

## Find the address and the token

A host that listens writes these files into the config directory and removes them on a clean exit, such as `njc stop`. The
next host, or `njc hosts`, removes what a killed host left:

- `mcp-<port>.token`: the address on line 1, the bearer token on line 2. Only you can read it.
- `mcp-<port>.json`: kind, process, address and title. It holds no secret.
- `mcp-<port>.desk`: only for a headless Studio, the address of its desk with its secret. `njc open studio` reads it and
  opens the desk in your browser.

The config directory is `~/.config/soul2d` on Linux (or `$XDG_CONFIG_HOME/soul2d`), `~/Library/Application Support/soul2d`
on macOS and `%AppData%\.soul2d` on Windows. `INOCHI_CONFIG_PATH` names another one. An installation that began with
`~/.config/.soul2d` or `~/Library/Application Support/.soul2d` keeps that folder. `njc hosts` lists what runs.

```bash
CONFIG="${INOCHI_CONFIG_PATH:-${XDG_CONFIG_HOME:-$HOME/.config}/soul2d}"
njc hosts --json
FILE="$CONFIG/mcp-18088.token"
BASE="http://$(sed -n 1p "$FILE")"
AUTH="Authorization: Bearer $(sed -n 2p "$FILE")"
```

Every route but `/health` needs the token. `SOUL2D_MCP_BEARER` in the environment of the core or editor sets your own
token; then no token file is written. `--no-auth` of the core and the editor turns the check off, on loopback only. Such a
host refuses every request that has an `Origin`, so no web page can use it.
Hosts listen on `127.0.0.1`. `--mcp-host` of the core and the editor names another address, which needs
`SOUL2D_MCP_BEARER`. The host also checks `Host` and `Origin`, so a web page from elsewhere cannot call it.

## Routes

| Route | Reply |
| --- | --- |
| `GET /health` | `{"service":"soul2d","kind":"core","version":"…","pid":1}` |
| `GET /api` | the tools that this host offers, with their arguments |
| `GET /api/<tool>` | the definition of one tool |
| `POST /api/<tool>` | runs the tool. The body is its arguments as one JSON object; no body means `{}` |
| `GET /openapi.json` | the same definitions as OpenAPI 3.1 |
| `GET /api/events` | events as they happen. Core and editor only; the Studio has `studio_wait` |
| `POST /mcp` | one JSON-RPC message of MCP |

`?tools=core` on `/api`, `/openapi.json` and `/mcp` of the core and the editor lists only the everyday tools. The others
stay callable. Both `GET /api` routes answer `{"ok":true,"result":…}`; the list is `result.tools`.

## Call a tool

```bash
curl -s "$BASE/health"
curl -s -H "$AUTH" "$BASE/api/node_rename"
curl -s -H "$AUTH" -X POST "$BASE/api/nodes_list"
curl -s -H "$AUTH" -d '{"id":2,"name":"Head"}' "$BASE/api/node_rename"
curl -s -H "$AUTH" -d '{"values":{"ParamAngleX":0.5}}' "$BASE/api/values_set"
```

A success is

```json
{"ok": true, "result": {"uuid": 2, "name": "Head", "type": "Part", "revision": 2, "poseRevision": 2},
 "revision": 2, "poseRevision": 2}
```

The core and the editor also put `revision` and `poseRevision` beside `result`. `revision` counts edits, `poseRevision`
also counts preview values. Replies are brief: they leave out the model and shorten long lists, and a list comes as
`{"items":[…]}`. Add `"reply":"full"` to the arguments for everything. A read above 256 KiB is refused with
`result_too_large` until you do.

### Pictures

A tool that returns pictures adds `"images":[{"mimeType","data"}]` with base64 data. The core and the editor send the
picture itself when you ask for its type:

```bash
curl -s -H "$AUTH" -H 'Accept: image/png' -o head.png \
  -d '{"width":400,"height":400,"bounds":[-100,-100,100,100]}' "$BASE/api/render"
```

`X-Soul2D-Revision` in the head of that reply is the revision that was drawn. `Accept: image/jpeg` does the same for
`studio_picture`.

### Edit without surprises

A person or another program may change the document between two of your calls. Send the revision that you last read:

```bash
curl -s -H "$AUTH" -d '{"id":2,"name":"Face","expectedRevision":2}' "$BASE/api/node_rename"
```

A stale number is refused with `revision_conflict`, `details` holds `expected` and `actual`, and nothing changes.
Put a change of several steps into one `edit_batch`. It is one undo step, or nothing happens:

```bash
curl -s -H "$AUTH" -d '{
  "label": "Group the head",
  "edits": [
    {"tool": "node_create", "arguments": {"className": "Node", "name": "Head group"}, "as": "group"},
    {"tool": "node_move", "arguments": {"nodes": [2], "parent": {"$ref": "group", "path": "/created/0/uuid"}}}
  ]
}' "$BASE/api/edit_batch"
curl -s -H "$AUTH" -d "{\"path\":\"$PWD/model.inx\"}" "$BASE/api/save"
```

Paths are absolute paths on the computer of the host.

## Perform the avatar

Through the core or the editor, `studio_start` starts a Studio for the open saved document. Then use the `studio_*`
tools on the same address:

```bash
curl -s -H "$AUTH" -d '{}' "$BASE/api/studio_start"
curl -s -H "$AUTH" -d '{}' "$BASE/api/studio_status"
curl -s -H "$AUTH" -d '{"actor":1,"look":{"x":0.5,"y":0.1},"id":"look1"}' "$BASE/api/studio_pose"
curl -s -H "$AUTH" -d '{"actor":1,"gesture":"nod","wait":"ended"}' "$BASE/api/studio_motion"
curl -s -H "$AUTH" -H 'Accept: image/jpeg' -d '{"after":"look1"}' -o now.jpg "$BASE/api/studio_picture"
curl -s -H "$AUTH" -d '{}' "$BASE/api/studio_quit"
```

[The performance guide for agents](../.cursor/skills/operate-soul2d/families/studio.md) explains timing, speech, ids and
grants.

## Errors

```json
{"ok": false, "error": {"code": "revision_conflict", "message": "model edit revision conflict",
  "details": {"expected": 2, "actual": 3}}}
```

Decide by `code`. `message` is for people and may change.

| Status | Codes |
| --- | --- |
| 400 | `bad_request`, `invalid_argument`, `unsupported_protocol` |
| 401 | `unauthorized` |
| 403 | `forbidden_origin`, `approval_required`, `approval_denied`, `person_only`, `grant_required`, `paused_by_operator`, `held_by_operator` |
| 404 | `unknown_tool`, `not_found`, `unknown_name`, `unknown_actor` |
| 405 | `method_not_allowed` |
| 408 | `request_timeout`: the request was not complete after ten seconds |
| 409 | `revision_conflict`, `identity_conflict`, `id_conflict`, `unsaved_changes`, `draft_open`, `dialog_open`, `no_document`, `wrong_format`, `cancelled`, and the refusals of the Studio in [studio-api.md](studio-api.md#error-codes) |
| 411, 413, 431 | `length_required`; `too_large`, `result_too_large`; `headers_too_large` |
| 422 | `operation_failed` |
| 429 | `rate_limited` |
| 500, 501 | `internal_error`; `needs_editor`: this host has no window |
| 503 | `busy`, `desk_offline`, `studio_offline`, `studio_starting`, `studio_closing` |
| 504 | `timeout` |

An argument that the tool does not declare is refused with `invalid_argument`, and the message names the nearest one.
`unsaved_changes` means that the call would throw away work. Save first, or send `"discardUnsaved":true` with the
matching `expectedRevision`. Repeat a call only after `busy`, `studio_starting` or `timeout`; give Studio commands an `id`,
so that a repeated one acts once.

## Events

`GET /api/events` of the core and the editor stays open and sends server-sent events.

```bash
curl -sN -H "$AUTH" "$BASE/api/events?since=0"
```

```
id: 2
event: document
data: {"client":"curl","modified":true,"op":"edit.batch","poseRevision":3,"revision":2,"seq":2,"type":"document"}
```

`client` is the program that made the change, and `op` what it did. Types are `document`, `pose`, `selection`,
`playback`, `dialog`, `draft`, `job` and `studio`. After a lost connection, send `?since=<last id>` or the header
`Last-Event-ID`. The host keeps the last 512 events. When you missed some, the first event is `reset`: read the state
again. A comment line comes every 15 seconds. A host serves 16 such connections.

`wait_for_change` is the same as one call. It answers `{seq, events, reset, timedOut}`; send `seq` as the next `sinceSeq`:

```bash
curl -s -H "$AUTH" -d '{"sinceSeq":0,"timeoutMs":5000}' "$BASE/api/wait_for_change"
```

In the Studio, use `studio_wait` with the returned `cursor` as the next `after`.

## Cancel

Close the connection. The core and the editor then drop a call that waits, and stop a running export; it removes the
files it had made. Over `/mcp`, send `notifications/cancelled` with the `requestId`. The call answers with the code
`cancelled`. An edit that already ran is not taken back; use `undo`. Studio commands go on when you disconnect; use
`studio_stop`.

## MCP over HTTP

`POST /mcp` takes one JSON-RPC message and answers with JSON. There is no session to keep.

```bash
curl -s -H "$AUTH" -H 'Content-Type: application/json' -H 'MCP-Protocol-Version: 2025-11-25' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"nodes_list","arguments":{}}}' "$BASE/mcp"
```

A tool that fails still answers with HTTP 200. Look at `result.isError` and `result.structuredContent.error`. Protocol
versions 2024-11-05, 2025-03-26, 2025-06-18 and 2025-11-25 are accepted. A client that starts programs can use
`soul2d-core --mcp`, or `njc bridge` for a host that already runs.

## Limits

- The core and the editor hold 64 connections; the next one gets 503 with `Retry-After: 1`. Connections stay open for the
  next request and close after 60 idle seconds. Send `Connection: close` if you read until the end.
- Send `Content-Length`. Chunked bodies are refused.
- A body has at most 8 MiB, at the Studio 1 MiB.
- The Studio takes 120 commands a second.
