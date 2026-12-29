# Perform a live avatar

Status: run against a Studio started with `njc start studio -- --headless`, and through a core host with `studio_start`. Not run here: `studio_devices` with a real camera, `studio_guest`,
and a broadcast to a real server. The full argument list of every tool is [doc/studio-api.md](../../../../doc/studio-api.md).

The VTuber Studio shows one or two saved models live. You move them with timed commands. The Studio draws every frame, so a movement stays smooth however slow your connection is.
Everything you start ends by itself. Then the avatar idles with blinks, breath and small gaze changes.

## Start

Pick one way. The model must be a saved `.inx`, `.inp` or self-contained `.iki`.

- You already talk to `soul2d-core` or the editor: call `studio_start {models:["/abs/avatar.inx"]}`. The paths can also name an INP or self-contained Iki v1 file. The other sixteen tools then work on the same connection.
  In the editor and the core, `models` defaults to the open saved document. `headless: false` opens the desk in the person's browser instead of running without a window.
- A Studio already runs on this computer: `studio_start {attach: PORT}`, or talk to it directly. `njc hosts` shows it.
- Shell only: `njc start studio -- --headless /abs/avatar.inx`, then `njc --kind studio call studio_status`.
- An MCP client that starts programs itself: `soul2d-core --studio --headless --mcp /abs/avatar.inx`.

`studio_start` answers `ready`, or `starting` when it needs longer. Then call `studio_status` until `connected` is true.

`browser_missing`: install Chromium or Chrome, or name the program in `SOUL2D_STUDIO_BROWSER`. `browser_sandbox`: this system does not let Chromium start its sandbox.
Ask the person before you set `SOUL2D_STUDIO_NO_SANDBOX=1`; it takes away one layer of protection of that browser.

## The loop

1. **Status.** `studio_status {}`. Read `connected`, `agent {paused, grants, destinations}`, and for each performer `names` (gestures, expressions, clips, mixes, outfits, props, triggers).
   Use only names it returns; they must match exactly. `include:["channels"]` lists the channels this model really has, `include:["library"]` the axes, clips and part ids.
2. **Act.** Send a movement, a look or speech with an `id` of your own.
3. **Picture.** `studio_picture {after:"your-id"}` returns the frame the audience sees once that command shows. Look at it. The reply of a tool is not proof of what is on screen.
4. Repeat. Send a look or a small gesture every few seconds. Without any, the avatar only idles.

One round of a performance:

```
studio_status  {}
studio_play    {"actor":1,"action":"expression","name":"smile"}
studio_say     {"actor":1,"wav":"/abs/hello.wav","id":"line1"}
studio_motion  {"actor":1,"gesture":"nod","id":"nod1","start":{"after":"line1","at":"start","delayMs":200}}
studio_pose    {"actor":1,"look":{"x":0.4,"y":0.1},"holdMs":2500}
studio_picture {"after":"nod1"}
studio_say     {"actor":1,"wav":"/abs/second.wav","id":"line2","start":{"after":"line1"}}
studio_wait    {"ids":["line2"],"until":"ended"}
```

The same with `njc`: `njc --kind studio call studio_motion actor:=1 gesture=nod id=nod1 start:='{"after":"line1","at":"start","delayMs":200}'`.

## Directions and size

- `x`, `yaw`, `roll`, `gazeX`, `bodyX`: positive is picture right, as the viewer sees it. `y`, `pitch`, `gazeY`: positive is up. L and R in channel names follow the model's own names.
- Channel values are fractions of the model's range, -1 to 1 or 0 to 1. 0 is the rest pose; for `eyeL` and `eyeR` 1 is open. Small values look natural: 0.2 to 0.5 for the head.
- A prop is the exception: its `y` is positive downwards.
- Channels the model lacks are refused with `unmapped_channels` when none is left. Otherwise the rest moves, and a note `ignored_channels` names them.

## What ends by itself, and what stays

| Command | Ends |
| --- | --- |
| Pose | after `holdMs` (default 3 s, longest 120 s), then it eases back over `releaseMs`. Send it again to renew it; there is no jump. |
| Movement | after its last key or the length of the gesture (0.7 to 2.8 s) |
| Speech | with the WAV, or at the last cue |
| Heart, confetti | after 2.4 s |
| Mix | at the end of its clip, unless it was saved with `loop` |
| Expression, outfit, prop, Away | stay until you change them |
| Clip | loops until `studio_stop`, an expression or a mix. Meanwhile pose, movement and speech are refused with `clip_controls_pose`. |
| Recording, broadcast, device, guest link | run on until someone stops them, also after you leave |

A later pose or movement takes over only the channels it names, so a nod and a look run together. A new `studio_say` replaces the running one on the same performer.

## Ids, states and waits

- Every acting tool returns its record: `{id, seq, tool, actor, state, frame, data, notes}`. Read `notes`.
- `state` goes `queued`, `applied` (the desk executed it; `frame` is the first frame with it), `settled` (visibly complete), `ended`. It can also stop at `refused`, `expired`, `replaced`, `cancelled` or `failed`.
- `wait` is `none`, `applied` (default), `settled` or `ended`. A wait that runs out returns the record as it is, without an error. Read `state`.
- Give an `id` (`A-Z a-z 0-9 . _ : -`, at most 64). After a lost reply, send the same call again: it acts once and returns the first record. The same `id` with other arguments is `id_conflict`.
- `start: {delayMs, after, at}` works on pose, movement, speech and play. `after` names an earlier command and `at` is its `start` or `end` (default). The desk keeps this time, so it is exact to a frame.
  Send the next sentence while the present one still plays; then there is no gap. If the command in `after` fails, yours is refused with `dependency_failed`.
- `studio_wait {ids, until}` waits up to 25 s for commands. Without `ids` it waits for events: pass the returned `cursor` as the next `after`. `missed: true` means that events were lost: read the status again.
- A command that no desk takes within 2 seconds is `expired`. It was not executed.

## Speech

There is no text to speech in Soul2D. Make a WAV with a tool of your choice and pass its absolute path on the Studio's computer: PCM or float, 1 or 2 channels, 8 to 96 kHz, at most 64 MiB and 300 s.

- `wav` alone: the mouth follows the vowels it hears.
- `wav` with `cues`: the cues drive the mouth. Use them when your speech tool gives phoneme times.
- `cues` alone: the mouth moves in silence. `{"cues":[{"t":0,"vowel":"A"},{"t":200,"vowel":"I","level":0.6},{"t":420,"vowel":"N"}]}`. End with `N`, which closes the mouth.
- `data.audible: false`: the mix is muted or at volume 0. `audio_locked`: a person must click once on the desk page before a browser with a window may play sound. A headless Studio needs no click.
- The sound goes into the program, the recording and the broadcast. A person at the desk hears it only with `studio_set {audio:{monitor:true}}`.

## Grants and the person

- Reading, `studio_stop`, Away, muting, lowering the volume, and stopping a recording, broadcast, device or guest link always work, also while paused.
- `grant_required`: `details.grant` names what a person has to allow, `devices`, `guest` or `broadcast`. They tick it on the desk under Agent, or start the host with `--agent-allow` or
  `SOUL2D_STUDIO_ALLOW`. No tool can grant. Ask, and go on without it. For a Studio without a window, tell the person to
  run the command in `openDesk` of the `studio_start` reply (`njc open studio --port N`): it opens the desk in their browser. `record` is on from the start.
- A headless browser opens a camera or microphone only when the Studio was started with `--agent-allow devices`.
- `paused_by_operator`: a person took over. Stop sending movement, tell them you noticed, and watch `agent.paused` or wait for an event of kind `operator`.
- `held_by_operator`: a person pressed Away or mute. Leave it. Only they undo it.
- Going live makes the avatar public. Do it only when asked. You name the destination (`desk` or `env` from `agent.destinations`) and never see the address or the key.

## Tools

| Tool | Purpose and minimum arguments |
| --- | --- |
| `studio_start` | `{models?, headless?, attach?, grants?, exitWithClient?, recordings?, ...}` start a Studio, or join one with `attach`. Core and editor only. One per host: a second start is `already_active`. |
| `studio_status` | `{actor?, include?}` the live state and the names you may use. Never fails when the desk is offline: `connected` is false. |
| `studio_picture` | `{after?, afterFrame?, width?, format?, values?}` one program frame, JPEG by default. `values: true` adds the channel values of that frame. |
| `studio_wait` | `{ids?, until?, after?, kinds?, timeoutMs?}` wait for commands or events. |
| `studio_pose` | `{actor, look or values, holdMs?, easeMs?, releaseMs?, start?}` hold a gaze or channel values. |
| `studio_motion` | `{actor, gesture or keys, strength?, speed?, repeat?, start?}` one timed movement. `keys` is `[{"t":0,"values":{"yaw":0}},{"t":400,"values":{"yaw":0.4}}]`; `t` starts at 0 and rises. |
| `studio_say` | `{actor, wav or cues, gain?, start?}` speak. |
| `studio_stop` | `{actor?, scope?, fadeMs?}` calm everything, or one of `pose`, `motion`, `say`, `clips`, `effects`. Leaves the source, Away, outfit, devices, recording and broadcast alone. |
| `studio_play` | `{actor, action, name?, shown?, start?}` expression, clip, mix, outfit, prop, heart, confetti, away, return, or a trigger such as `cue1`. |
| `studio_set` | `{actor?, program?, audio?, framing?, motion?, source?, ...}` settings. Only what you name changes; if one part is wrong, nothing changes. |
| `studio_library` | `{actor, kind, operation, name, item?, rename?}` save or delete an expression, mix, outfit, prop or trigger. Values of an expression use the parameter's own units: `{"values":{"13:0":1}}`. |
| `studio_profile` | `{actor, operation, path}` keep a performer's settings and looks in a new `.json` file, or load one for the same model. |
| `studio_record` | `{operation, audio?, minutes?, take?}` `start`, `stop`, `export_inx`, `export_iki`, `export_clips`. Call `stop` with `wait:"settled"` to get the recording folder. `export_iki` returns `data.files` with the Iki paths. Recorded keys replace conflicting physics throughout each copy. Keep the adjacent INX, audio and `.iki.report.json`. |
| `studio_broadcast` | `{operation, destination?, bitrateKbps?, rateControl?, audio?}` go live at a destination a person prepared, or stop. |
| `studio_devices` | `{operation, actor?, camera?, microphone?, body?}` camera and microphone. They capture the person at that computer. You do not need them to perform. |
| `studio_guest` | `{operation, code?}` connect two Studios. Codes show network addresses: pass them on privately. If `guest.state` stays `connecting`, the system may block the local network for the app that started a headless Studio: tell the person. |
| `studio_quit` | `{finish?}` end the Studio for everybody, a running recording saved first. To stop only your movement use `studio_stop`. |

## Mistakes to avoid

- Sending a pose thirty times a second. Send one command with a length; the desk draws the frames in between. More than 120 commands a second are refused with `rate_limited`.
- Sleeping to follow speech. Use `start.after`, or `studio_wait` with `until: "ended"`.
- Taking the desk for broken because `studio_wait` timed out. A timeout is a normal reply.
- Guessing names. `Smile` is not `smile`, and `wave` works only for a model with an arm or hand.
- Playing a clip and then asking for a nod. Save the clip as a mix (`studio_library`) to layer it under live movement.
- Ending with `studio_quit` when a person still uses the desk.
- Leaving looks unsaved. They live until the Studio ends; `studio_profile {operation:"save"}` keeps them.
- Pausing too long. A headless Studio without an agent request for ten minutes ends by itself, unless a person has the desk open, or a recording or broadcast runs. Call `studio_start` again.
- Trusting that the show stops when you disconnect. The movement eases out, but a recording or broadcast goes on. Stop it yourself. Only the end of the core or editor that started a headless Studio ends it too, with its recording saved.

Check the tools against a real desk with `python3 -I tools/studio/verify_agent.py --bin out/rust/debug` (all sixteen, about 40 s; needs FFmpeg and Chromium).
