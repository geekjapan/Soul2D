# VTuber Studio specification

[Plan and device matrix](vtuber-studio-plan.md)

## Boundary

Studio is a performance mode for one or two saved INX or INP projects. Launching it does not save the
editor or discard drafts. Each performer uses its own Rust Session. Input modifies transient values only.
The browser cannot issue arbitrary core requests or choose local paths or executables.
The operator, or an agent with the `record` grant, can ask the host to create a recording or convert it into
new project files. The host itself reads and writes the files an agent names; the browser never sees a path.
Use local loopback with per-run capabilities for the operator and read-only program output. Never place
device images, microphone samples or a control token in the program feed. Stop clears capture tracks.
Do not request media permission on page load. An agent may start a camera or microphone only with the
`devices` grant. No cloud inference, analytics or automatic asset downloads.

## Reviewed artwork

The [portrait guide](../user-doc/tutorial/en/portrait.md) and its optional retouch PNGs belong to the
authoring step. The editor and `portrait_generate` use an independent Session, create a new directory
and leave the open document, the split draft and the inputs untouched. The editor's coding agent asks
for approval to create that directory. Studio receives only the saved model.

The guide supplies a pair of eye contours, iris positions and radii, optional brows, a closed lip
curve, a chin pivot, separate yaw, pitch and roll multipliers and foreground masks in source pixels.
Clip each moving iris to its eye opening. Keep foreground masks separate from both eyelids.
Fit the eyelid cut to both corners and the iris. Estimate the skin gradient from nearby patches
and preserve hair color where the margins above and below a lash agree. Other holes use nearby
edges. An artist can supply full-canvas corrections.

During a partial blink, keep the lash strip with the eye opening and taper the displacement toward
the outer edge of each painted column. Use a finer grid on the two lids. Check each side independently
at 0.24 and 0.5, including a tilted eye, a foreground strand and the opposite eye at rest.
Preserve straight RGBA in the editable PSD layers and put the model's control assignments in CSV.
Both portrait writers include a 72 ppi ResolutionInfo resource for Cubism Editor 5.3.
Keep the channel payloads contiguous and even in length. Use PackBits literal packets on
odd pixel counts so readers that align each channel agree with those that read the next
compression word immediately. Keep the merged preview and the original layer bounds.
The [Cubism handoff](adr/0004-no-moc3-writer.md) requires reauthoring in the official tool.

Run `python3 tools/studio/verify_portrait.py --source art.png --guide guide.json out/new-rig` with
Pillow and the release core. The check uses stdio MCP, reopens the INX, compares the layer and
control tables, exercises each eye and the mouth, and renders 27 combined poses. Inspect the generated
images for cut edges, iris clipping, the lip seam and foreground motion. Different pixel hashes alone
do not establish visual quality.

In the guide, Clone reads from a snapshot of the layer at pointer down. An optional full-size RGBA
stencil limits edits to pixels with alpha at or above an integer threshold from 1 to 255. Start at
255. Show the peak alpha when no pixel qualifies. Keep the stencil local to that editing session.
A cancelled or fully protected stroke leaves the image and history unchanged.

Decode generated non-interlaced RGBA8 plates locally with Compression Streams. Bound the input at
128 MiB and the decompressed data at the expected scanline count. Check chunk order and checksums.
Preserve straight RGBA wherever the final preview matches the initial preview, even for fully
transparent pixels. Save a new PNG without ancillary metadata. Explicitly reject transparent layers
that require a lossy conversion. Keep the separate mask conversion rules.
Run `python3 tools/studio/verify_guide.py --editor out/rust/release/soul2d-editor` with Playwright
Chromium and Pillow to check the exported page, partial alpha, undo, masks and a 4096 px example.

## Input and motion

- Start in an explicit demonstration or idle state. Support synthetic traces, browser camera/microphone and
  local external signals. Process device samples locally. Load optional tracking assets only when selected.
- When the browser exposes a positive total frame count, check it just before each detector copies a
  camera image. Skip the same count twice in a row, even if the playback clock advances. A queued
  video element can change before the worker is ready. Keep the counters independent, reset them on
  restart and let stalled poses expire. If the count is unavailable, keep the existing timestamp checks.
- Track yaw, pitch, roll, individual eyelids, gaze, brows, mouth opening and shape. Derive shoulder movement
  and hand controls when supplied. Map normalized signals to discovered parameter ranges including
  asymmetric defaults. Ignore absent bindings and report unmapped channels. Allow manual re-mapping.
- Calibrate at a neutral pose. Apply time-based filtering and bounded prediction. Treat stale data as loss,
  relax to idle and reacquire. After a loss or an implausibly fast turn, use a face only once four pictures
  in a row agree. An active microphone can drive mouth opening independently of face loss.
  Expressions override selected signals. Away mode suspends live motion. Support repeatable, timed clips.
- Update the face indicator at the 450 ms sample deadline even if video callbacks cease. Keep at most
  one pending expiry check per capture. At wakeup, use the newest sample and ignore stopped sessions.
- After two seconds without a fresh picture, show **Camera stalled** and re-arm a missing video
  callback. When playback is paused and the original track is live, enabled and unmuted, try to play
  the same stream once per interruption. Keep the microphone running. Never open another device
  automatically. Only new camera pictures can clear the warning or supply new poses.
  If fresh pictures arrive while a bitmap copy or detector reply has been pending for two seconds,
  restart that detector once. Keep the stream, microphone and other detector running. Discard late
  results and close late bitmaps. Allow another restart only after a fresh response.
- Use idle breathing, automatic blinking and damped secondary movement. Distinguish procedural signals from
  authored physics. Keep per-model settings local. Each model can follow a different source.
- A keyboard or external event can select a preset or clear it. Accept only known channels and actions.
  Remote devices use a local bridge. External input is opt-in. Never expose a general network listener.

## Presentation and verification

Use a stable camera crop and aspect ratio. The program output contains avatars and selected background only.
Support transparent and solid backgrounds, a separate OBS browser source and optional virtual-camera output.
The consumer should receive the latest frame without an unbounded queue. Report achieved throughput
separately from target cadence. Expose failures in the operator UI. Do not promise sustained 60 fps.

Acceptance includes a real Rust core render with no source changes, deterministic motion checks, invalid
input and authorization failures, two-actor isolation, transparent image readback, browser device start/stop,
a local packet sender, and an emulated camera sink. Test model-specific limitations separately. A parameter
name alone cannot prove visible motion. Hardware sign-off follows the final matrix in the plan.

## Live performance

Each performer owns microphone calibration, a channel map, five springs, 16 named expressions and
16 named clip cues. A profile stores up to 64 KiB of settings with the model path and controls
fingerprint. Version 3 also accepts a byte-identical model by SHA-256 at a different location.
Loading validates the complete profile before replacing any settings. Keep explicit
version 1 mappings when a new channel would occupy the same axis. Exclude raw microphone samples,
camera data, device identities, network credentials and play state.

1. On local input, sample a 2048-point waveform. Choose camera mouth, microphone amplitude or a
   blend of five Japanese vowel shapes. The estimator measures broad bands of the spectrum and
   compares them to defaults and optional learned spectra. Keep one normalized 19-band vector for
   each learned vowel. Silence relaxes the mouth. Loss of microphone input releases it to the face
   without stopping the camera or other performers.
2. Apply neutral offsets, prediction and per-channel filtering. Solve damped oscillators in order.
   They follow head or torso velocity, individual rotation axes or earlier strands. An explicit
   external hair or cloth value takes precedence. Each output maps to a real parameter axis.
   Preserve neutral offsets when changing sources or restarting devices. Reset pose clears them.
3. Fade toward selected expression values or add their difference from rest. A new expression
   starts from the current weights, including during an interrupted fade. Preserve live axes left
   out of the expression.
4. Sample up to four ordered layers on the private Studio pipe. A layer names a clip, fractional
   frame, weight, blend mode, selected parameter axes and selected form nodes. Sample against
   the model defaults. Replace toward the sample or add its deviation from rest, clamping after
   each layer. Retain native local and world form order. A gesture can leave eye and speech lanes
   live even when the source clip keys those controls. A damaged clip falls back to live inputs or
   idle for that actor. Only the desk receives the failure signal.
5. Record the resolved live controls and keyed clip parameters with the displayed sequence.
   Keep unrelated model defaults out of the journal. Per-vertex form offsets remain in the
   original animation and are visible in program video.

## Hands, clothing and shortcuts

The portrait guide can include `"gloves":{"left":[852,949],"right":[172,949],"width":144}` on a
1024 × 1536 image. Coordinates are wrist positions in source pixels, named from the character's
perspective. Palm width ranges from 24 to 512 pixels. Both drawn gloves must fit the image.
Each has a cuff, palm and five separate digit meshes. The hidden resting pose preserves the neutral
image. An arm raise stretches the sleeve toward the wrist. A 90-frame Wave clip drives the left hand.

Use separate shoulder, upper arm, elbow, wrist, hand visibility, thumb, index, middle, ring, little
and pinch channels on each side. Derive lean and hips from pose landmarks. Keep the existing
openness and palm center signals. Compute joint angles from world points if present, otherwise
from aspect-corrected image points. Prefer the highest confidence detection per side. A mapped
pinch attenuates spread and index and thumb curl. A closed fist suppresses pinch.

Only fresh local camera samples can fire hand triggers. Require a held open palm, fist, peace sign,
point or pinch for 180 ms. Require a release or changed pose before repeating. A 500 ms cooldown
limits accidental repeats. Unassigned gestures leave the cooldown available to the other hand.
Loading a profile while holding a pose does not retrigger it. Each performer maps 10 gestures
and 16 local cues to a saved expression,
layered playback, stop layers, outfit, original visibility, prop toggle, visual effect or away toggle.
Importing a profile cannot start devices or transmit media.

Store up to 16 outfits of 1–256 boolean node overrides. Apply them on the evaluated frame copy.
Each performer has eight ordered PNG props, at most 1024 × 1024 and 6 MiB each. On add, removal
or profile import, the desk sends a single actor's set of straight RGBA buffers to `/props`.
Validate all lengths and unique slots before staging one replacement per actor. Activate it when
a frame or a later upload acknowledges its version. Keep the prior set available during the upload. Each render
worker caches up to 32 MiB per performer and uploads only changed images to its private core.
Limit render requests to 256 KiB per performer plus 4 KiB framing. A frame references a set
version and placements. With no anchor, coordinates use the square frame. Part attachments
follow the projected mesh bounds and model rotation, including form offsets, before weld adjustments.
Props can draw in front of or behind the model. Later props on each side cover earlier props.
Attached images follow their anchor's opacity and the opacity of containing composites. Disabled
ancestors hide attached images. Output clients receive only composited
pixels. Bad clips and invalid wardrobes recover independently. No node overrides or props are baked
into the editable parameter take. The profile includes sanitized PNG images, up to 48 MiB total
including encoded images and settings. Versions 1 and 2 restore without props.

Version 3 permits relocation when the model file's SHA-256 matches. In-place edits keep the
path-and-controls check. Portrait generation uses portable math for persisted deformations and
texture edges so that regenerating the same inputs with this build on another OS preserves the
file ID. A profile saved against an older export can still travel with its original INX.

## Local protocol

The editor's `--studio` entry embeds the Python host, JavaScript and CSS. The operator and OBS viewer
receive separate random capabilities in URL fragments. POST requests use the corresponding Bearer value.
Only the operator can retrieve the model control schema, send poses or end the session. An agent uses a
third token, which works on `/mcp`, `/api` and `/openapi.json` only. The viewer can
only poll the most recent rendered RGBA layers and display instructions. It clears the canvas when frames
are over three seconds old. No URL accepts a model path. Keep the operator tab open during capture.

The local `--studio-pipe` process writes one JSON reply per request. A successful render appends
`result.bytes` bytes of straight RGBA. The host publishes a separate JSON line with `seq`, `width`,
`height`, `size`, `background`, `effects`, and `phase`. One square RGBA layer follows for each visible
performer. An away card has no pixels. The host and desk discard superseded frames. A source or framing
change advances the minimum accepted sequence. Face and body tracking each allow one outstanding frame.
Input samples expire 450 ms after acquisition. Use 540 or 1080 lines of program output independently of
the square model size. The virtual camera locks the program resolution at launch.
Device APIs require a trustworthy browser context. Loopback HTTP is used for the local application.

If the connection breaks during a single `/render` request, the desk skips that picture. It never
replays the pose because the host may already have published it. A newer, complete picture clears
the interruption. A late failure for a superseded picture is ignored. A second interruption before
recovery or a render timeout stops the devices, recording and broadcast.

### Virtual camera output

With `--virtual-camera`, the desk reads the composited program canvas. Keep one upload in flight
and remember only whether a newer paint needs sending. Skip a pending paint after 450 ms, a stop
or invalidation. The viewer never reads back its canvas for this path.

Only the operator may POST `/camera/rows`. The fixed little-endian header contains the published
sequence (8 bytes), a corner RGB color (3 bytes) and version 1 (1 byte). For every program
row from top to bottom, write the first included column and pixel count as two unsigned 16-bit
integers. Append the indicated RGB spans in row order, including any gaps between performers.
Fill the omitted margins with the header color. The output has no alpha channel.

Reject out-of-bounds spans, short uploads and trailing bytes. Discard old sequences, frames from a
retired configuration and images invalidated by Away. The device ticks at 30 Hz. Repeat the latest
accepted image until three seconds after its original publication, then output black. On a new Away
request, immediately cover the hidden performer's square, including any overlap. Keep the rest of
the picture and its original expiry time until the fully composed Away frame is available.

### Local controls and phone input

The optional `--osc-port PORT` listens on IPv4 loopback. One UDP datagram can contain a JSON object
or an OSC message or bundle, up to the largest size UDP allows. Values use the channel names in
[motion.js](../tools/studio/motion.js).
Use 0 to 1 for openness, blink-free eyes (1 is open), breathing, hand openness, hand visibility,
elbow flexion, finger curl and pinch. Use −1 to 1 for signed axes. Head, gaze and torso values may
reach ±3, so that a neutral pose beyond the travel can be subtracted. The avatar still moves within
−1 to 1. Missing signals expire independently after 450 ms. Keep the last 16 events per performer.
Deliver one in order per poll and discard any older than one second. Actor indices start at zero.

```json
{"actor":0,"values":{"yaw":0.45,"roll":-0.2,"eyeL":0,"eyeR":1,"mouth":0.6},"action":"heart"}
```

Use `neutral`, `smile`, `surprise`, `sad`, `wink`, `heart`, `confetti`, `away` or `cue1`–`cue16`. External
events work even when tracking comes from another source. To connect a comment or donation service,
configure a local adapter to emit only these action names. No chat content or account credentials are needed.
OSC accepts `/studio/<channel>` or `/studio/<action>` with one float or integer. Use a positive value for
an action. Optionally put the actor index after the prefix, as in `/studio/1/wristR` or `/studio/1/cue4`.
The [VMC protocol](https://protocol.vmc.info/english.html) subset handles
`/VMC/Ext/Blend/Val` for blink, mouth, smile and brow aliases and `/VMC/Ext/Bone/Pos` for Head and Chest.
The vowels A, I, U, E and O open the mouth by as much as they do for the microphone.
When several aliases of one channel arrive, use the most closed eye and the largest other value. A sender
such as VSeeFace reports the expressions that it does not use as 0, and they must not undo the others.
It maps local quaternion angles to 30° travel, so that the avatar turns, nods and leans to the same side
of the picture as the sender's avatar seen from the front. Bone translations and bundle timing are ignored.
Unindexed OSC and VMC target performer zero. This local socket trusts other processes on the same computer.

For an iPhone on a trusted private network, run the optional
[iFacialMocap v2](https://www.ifacialmocap.com/for-developer/) adapter separately. Use the actual device
address and the same port as Studio. This is the only helper that contacts a non-loopback device.
It sends the protocol start request, accepts UDP on the selected local interface on 49983 from that
address only, and forwards normalized expression values to Studio. IP filtering is not authentication.
Stop the helper with Ctrl+C and stop transmission on the phone.

```sh
python3 -I tools/studio/phone.py 192.168.1.7 --osc-port 39540 --actor 0
```

## Agent control

An agent performs through sixteen `studio_*` tools, defined in [`tools.json`](../tools/studio/tools.json) and listed in
[studio-api.md](studio-api.md). `soul2d-core` and the editor forward them to a Studio that `studio_start` started or
joined. [agent-control.md](agent-control.md) is the contract for ids, states, grants and what happens when a client leaves.

The agent has its own token. It never gets the desk URL, the operator token, a stream address or a stream key.
The desk stays the only performance engine. The host keeps the commands, events, grants and secrets.

Start the endpoints with one of these. `soul2d-core --studio` and `soul2d-editor --studio` take the same options.

| Option | Meaning |
| --- | --- |
| `--mcp` | MCP on stdin and stdout, and the HTTP routes of `--mcp-http` |
| `--mcp-http` | `/mcp`, `/api` and `/openapi.json` on the Studio's port, for the agent token |
| `--headless` | Perform in a private Chromium without a window. Add `--mcp` or `--mcp-http` |
| `--browser PROGRAM` | The Chromium or Chrome for `--headless`; also `SOUL2D_STUDIO_BROWSER` |
| `--browser-no-sandbox` | Start that browser without its sandbox; also `SOUL2D_STUDIO_NO_SANDBOX=1` |
| `--agent-allow LIST` | Grants besides `record`: `devices`, `guest`, `broadcast`. `none` takes away what came before it. It overrides `SOUL2D_STUDIO_ALLOW` |
| `--agent-files DIR` | Let the agent name files in this folder only. Repeat it for more folders |
| `--exit-with-client` | End, with the recording saved, when the program that started the Studio closes stdin |
| `--announce` | Print one line of JSON with port and process. Not with `--mcp` |
| `--config-dir DIR` | Folder for `mcp-<port>.token` and `mcp-<port>.json` |
| `--no-browser` | Open no browser. With an agent, `--desk-file NEW_PATH` then receives the desk URL |

The file of `--desk-file` is private and new for each launch. It holds the operator URL for the lifetime of the session.

| Variable | Meaning |
| --- | --- |
| `SOUL2D_STREAM_SERVER`, `SOUL2D_STREAM_KEY` | A broadcast destination named `env`. The agent sees only the name |
| `SOUL2D_STUDIO_ICE` | STUN or TURN server for guests, as JSON with `url`, `user`, `password` and `relay` |
| `SOUL2D_STUDIO_ALLOW` | Grants, as in `--agent-allow` |

The host removes the stream and ICE variables from its environment before it starts another program.

Closing stdin does not end the show. Add `--exit-with-client` to end the Studio with its client; the recording is saved
first. A headless Studio ends after ten minutes without an agent request, unless a person has the desk open or a
recording or broadcast runs. This holds also while the program that started it is still connected.

A command that no desk takes within two seconds expires. At most 64 commands wait and 120 a second are accepted. A clip,
expression or other name is checked on the desk when the command runs. On the guest slot an agent cannot move the
performer while remote movement drives it: the command is refused with `guest_controls_pose`.

The person at the desk can pause the agent, take grants away and take over at any time. A pause ends the agent's
movement and speech and cancels its waiting commands. A clip, recording or broadcast goes on until the person stops it.

## Remote guest

Require deliberate setup on both desks. The host opens two performers and creates a single-use
invitation for performer 2. The guest prepares a reply and the host accepts it. The guest must then
choose to share movement from performer 1. Switching to the remote input stops the host's second
performer's devices. The host's first performer, capture and broadcast stay local. The guest cannot
use the connection to issue commands or trigger gestures on the host. Keep all existing HTTP servers
on loopback. Do not contact a network service at startup.

Exchange a complete offer and reply through a private, trusted channel. These temporary codes
contain WebRTC pairing information and can reveal network addresses. Check response type,
invitation identity and a five-minute deadline. Each side may explicitly configure a STUN or TURN
server for its own connection. Only offer relay-only mode with TURN. Exclude settings from copied
codes and profile saves. No network traversal service is configured by default.

Use one [WebRTC data channel](https://developer.mozilla.org/en-US/docs/Web/API/RTCPeerConnection/createDataChannel)
with unordered delivery and zero retransmissions. Reject media offers, extra channels, malformed
data, expired invitations and replies to a different invitation. The host sends only a six-byte
timing message every 100 ms. Include the version, message type and increasing 32-bit identifier.
Keep at most five issue times on the host and clear them during an interruption. The guest echoes
the most recent identifier with a version, pause flag and sequence number in a ten-byte header.
A motion packet also carries 62 signed 16-bit values for 134 bytes total. Sort channel names in ASCII
order. Normalize mapped parameter values after expressions. Keep each model's local clip layers,
wardrobe, devices, audio, identifiers and paths out of the packet. Send at most 30 samples per
second and discard superseded samples under backpressure. Unmapped channels use neutral values.

Revert to idle 450 ms after the echoed identifier was issued, on guest pause, on full clip playback
or on Away. Discard late packets even if their sequence number is new. Clocks need no synchronization
for pose freshness. Both systems need correct wall clocks for invitation expiry.
Only accept an invitation when the guest clock is in the five-minute window ending at the
host's expiry time. Include the start and exclude the expiry. For a well-formed data-only
invitation, distinguish a future start from an expired code and suggest checking both clocks.
Reject either case before starting WebRTC. Do not queue an automatic retry or echo the code.
Keep the receiver local during interruption. Allow a short recovery window, then require a fresh
invitation. Both sides can end the connection. Revoke codes, detach callbacks and drop queued
motion on disconnect, Quit and page exit.

When a reply was accepted but no connection opens within ten seconds, keep trying and tell the host to
check Local Network access and the connection settings on both computers. Give the same advice when the
attempt ends without a connection. A page without camera or microphone permission offers only `.local`
names, which need multicast DNS. macOS blocks that for a browser without Local Network access, and a
headless browser counts as the app that started the Studio.

## Direct broadcast

The operator starts a broadcast with an RTMP or RTMPS application URL, a separate key and a
400–16,000 kb/s video setting. With the `broadcast` grant an agent can start it at a destination that the operator
prepared with **Allow agent to use**, or that the environment of the host names. Preserve the program resolution and microphone choice until stop.
The desk defaults to `rateControl: "capped"`. For 1080p, use x264 CRF 24 with the medium preset to
reduce the data sent during full-body motion. If the host has at most four available logical CPUs or
the count is unknown, use veryfast at the same quality setting to leave time for tracking and rendering.
Check process affinity where supported. Keep veryfast at CRF 22 for 540p. These choices leave the
operator's resolution, bitrate limit and output cadence unchanged.
For `"average"` or an older request without this field, retain the ultrafast preset with a
video bitrate target. Reject other values before launching either process. Both modes use
the selected maximum video rate, two seconds of VBV buffer and zero-latency tuning. Instantaneous
transfer rates can include bursts, audio and container data. Lock rate control during the session
and retain it on retry. Leave local recording settings alone.
An upload carries a random handle, a connection attempt, a monotone index and up to 4 MiB of WebM.
FFmpeg reads from a pipe and transcodes the program to 30 fps H.264 with optional 48 kHz AAC.
Use low-delay input decoding. When frames arrive slowly, waiting one extra input frame can hold
back both FLV tracks. The output cadence can include duplicate frames. A separate sender receives
the destination and FLV through a private pipe. Never pass the stream key as a command argument
or log it. Retry uses the same transport and starts a new FLV stream.

Send RTMP and RTMPS through `soul2d-core --studio-publish` on all platforms. Negotiate a 4,096-byte outgoing
chunk size, independent of the peer's incoming messages. Write each serialized RTMP packet as
a unit to avoid excessive socket calls. Validate the FLV header and each tag, retain the original
audio and video timestamps, and report cumulative bytes only after a complete packet is written.
Process control traffic, including ping requests, while publishing. Drain final replies briefly
on EOF so closing the socket does not discard packets already written. The sender has a 200 ms
drain budget after the write half closes. The operator's Stop still discards pending uploads.
Test compressed H.264 and AAC stream hashes after a local remux, including a burst near EOF.

For RTMPS, use rustls with [native trust roots](https://docs.rs/rustls-native-certs/0.8.5/rustls_native_certs/fn.load_native_certs.html).
Verify the original DNS name or IP before sending any RTMP data. Use port 443 by default for RTMPS
and 1935 for RTMP. Never downgrade RTMPS on error or retry. Report a certificate failure without
revealing the endpoint or key. Flush encrypted records before reporting progress. On clean EOF send
and flush [close_notify](https://docs.rs/rustls/0.23.49/rustls/client/struct.ClientConnection.html#method.send_close_notify)
before the TCP half-close. Both legs of a test relay must consume pending replies before closing.
Run `python3 -I tools/studio/verify_rtmps.py --bin out/rust/debug` with OpenSSL and FFmpeg to check
an untrusted root, a wrong name, TLS shutdown and both compressed tracks. The temporary test root
is configured only in the test sender's environment.

Show the measured transfer rate and flag two seconds without progress. Limit the browser to five uploads
and 12 MiB pending. At capacity the browser can combine up to four consecutive inputs in its
last waiting slot, up to 4 MiB of media. At the host, queue at most 20 uploads and 20 MiB
for the transcoder, whichever limit comes first. Keep the active write immutable and release
the queue lock before writing to FFmpeg. If the browser loses a response, retry the same upload once after
900 ms or a network error. Repeat the last acknowledgement for an identical upload in this attempt
without queueing it twice or extending the session deadline. This includes a lost state with a full
queue if closing the encoder outlasts the first request. Forget the acknowledgement on reconnect.

If two or more writes are waiting when another arrives, include `backlog: true` and their count
in `pending` in the acknowledgement. Exclude the active write and the incoming upload. Display
a warning alongside the rate until the queue recovers. Limit rendering to 30 fps for seven seconds
after the latest warning. If six or more writes are waiting, limit rendering to 15 fps for three
seconds after the last such response. The longer 30 fps limit still applies after that.
Show the active limit beside the desk rate. Do not raise a lower target or change the selected
target, model size, program resolution or bitrate. Stop cancels both limits immediately.
The media test records `rate_control`, `video_kbps` and the number, minimum fps limit and cumulative
duration of limited intervals in `render_limit`. A change between limits belongs to the same interval.
Pass `--rate-control average` to repeat a run with the earlier preset.
When no more media fits, report
loss with the same flag. An exited process or expired progress deadline reports
ordinary loss even if that queue is full. Use the current attempt's reason in the retry message.
When delivery fails, discard the old upload queue and request a new container and connection.
Retry after 1, 2, 4, 8 and 8 seconds. Stop revokes all attempts for the session without waiting
for queued pictures to air. Twelve seconds without uploads releases both processes
and discards the key even if the browser disappeared. A destination prepared for the agent keeps its key in
the memory of the host until the Studio ends. It is never written to disk. The viewer has no broadcast capability.

## Recording and editable performances

After a change to the program size, framing, background or performance source, disable new recording
and broadcast starts until a matching program frame has reached the desk. Preserve the ability to
stop an active session while the next frame is pending. Run `verify.py --rapid` with the usual model
arguments and FFmpeg installed to decode twelve recordings after consecutive changes.

The operator selects inputs per performer and controls the program mix with gain and mute.
The pre-mix microphone drives mouth movement even when muted. The viewer receives neither
microphone audio nor the editable journal. A disconnected microphone contributes silence.

Bind a named microphone to the input ID accepted at **Start devices**. Staging the next selection
or switching performers leaves that binding intact. Some sound servers move an open track to a
default input without an ended event. For a named input, hold up to 50 audio blocks before analysis
and mixing. Check the browser device list every 40 ms after each batch. Release only the blocks
collected before the check, with their capture timestamps, while the ID is present and the track
reports no conflicting ID. Discard queued blocks and release the input on loss, error or a 500 ms
timeout. Keep the other performer and an active camera running. A device hidden behind an unchanged
OS or browser ID cannot be distinguished. The default microphone follows the OS route.
Use `verify_media.py --selected-mic --both` to check the named input's A/V sync on both outputs.

On Chromium, timestamp video and microphone samples against the same clock. On the operator
page, check [WebCodecs support](https://www.w3.org/TR/webcodecs/#dom-videoencoder-isconfigsupported)
for [VP9 profile 0](https://www.webmproject.org/vp9/mp4/#codecs-parameter-string) at 30 fps, for
1920 × 1080 at 8 Mbps and for 960 × 540 at 3.5 Mbps. Use VP9 for a new encoder only after a positive
result for its size. Keep VP8 while the check is pending, and when it is unavailable or unsuccessful.
FFmpeg shows dark parts of a VP8 file too dark, because it ignores the full colour range. Each
[WebM track](https://www.webmproject.org/docs/container/) must describe the active encoder,
including when the second output joins after the check completes.
Encode microphone audio with Opus. With one active 48 kHz mono or stereo microphone,
use its capture timestamps and apply the program gain and mute to the recorded channels.
Keep the level meter and mouth analysis active. Use the Web Audio mix when multiple inputs
are active or a device needs resampling. Each output subscribes separately and ignores
samples from before its start, the latest input change or unmute. When switching between one
microphone and the mix, discard whole blocks from before the switch before checking clock
continuity. Keep the one-second interruption limit for current audio. Trim partial input blocks
and supply silence if the first block starts late. An input still opening cannot opt a new
output into audio.

Hold up to one second of microphone blocks (100 blocks of 10 ms) for a page that stands still.
Allow up to 100 queued audio submissions per encoder, reserving room for a gap and a
microphone block. Wait for the encoder to free those slots for at most one second.
Saving drains delivered audio and video. Stopping a live broadcast cancels unsent media.
The [streaming WebM](https://www.matroska.org/technical/streaming.html)
has an unknown segment size, 1 ms timestamps and bounded interleaved clusters. Request a keyframe
every two seconds and when an output joins or reconnects. Simultaneous recording and live delivery
share one video encoder for the stage. Each output owns its microphone clone, audio encoder, start
time and WebM container. Target 30 fps for video even on a 60 fps desk. When a redraw arrives
early, schedule one capture of the latest visible stage at the next frame deadline, even if
the following render is delayed. A newer on-time render supersedes that capture. Cancel the
timer when the last output stops. Reserve space for pending renders. Keep at most one waiting
snapshot with its original capture time. During
normal operation, limit the encoder queue to two and track up to three submitted frames
until output. When capacity is reserved by renders, recheck after 100 ms. A full encoder
can delay a new render for up to 250 ms. If the browser silently drops the entire window
and the queue is empty, allow one recovery frame per second. Stop outputs independently
and exclude late frames from an earlier take.
A shared video encoder failure affects both outputs. A browser lacking the WebCodecs path can use separate
MediaRecorder instances when it supports WebM. Their encoders control the final frame timing.

Check program freshness before opening a recording directory. Keep the viewer and Away controls
responsive during that operation. Admit only frames issued after the directory opens.
Write chunks in sequence to the new directory under the configured recordings root. Allow up to
six uploads and 16 MiB pending. When all slots are busy, combine up to six consecutive encoder
packets in the last unsent upload. Preserve their byte and pose order. Limit queued uploads to
240 pose timestamps in total. During a lost response, retry the same upload once after a two-second
timeout or a network error. Acknowledge an exact repeat of the most recent committed upload without
appending it again. Never retry an explicit storage failure or a final save. Match each displayed
sequence to its resolved values in the last 240 renders. Snapshot the requested poses before writing.
Keep the pose cache available to the renderer while writing or syncing either file.
If a pose exceeds 128 KiB, reject the take on
the next authenticated recording request. Clear the cache between takes. Refuse missing poses,
interrupted chunks and out-of-order data. Publish `session.json` last.

Allow up to 60 seconds for the host to confirm final storage of the video and pose journal.
Ordinary requests retain their 20-second timeout. Do not retry a final write. Keep live output
independently stoppable while saving and enable download only after confirmation. A one-use
download ticket expires after 60 seconds and grants access to `program.webm` only.

Check the original project hashes before conversion. Resample the poses at 30 fps, holding through
gaps. Split the performance at 60 seconds or 250,000 axis keys, whichever comes first. Keep the same
boundaries for both performers. Each new INX contains a separate clip with editable linear lanes,
an optional linked 48 kHz mono WAV and the original model. Keep decoded audio on the program
timeline from zero. Preserve silence before a late input and exclude Opus decoder pre-roll.
Use the first framing to add a camera if
the original has none. Lock this camera to the original root so a body roll cannot tilt the camera
during export. Preserve cameras supplied by the artist. The exporter requires an axis-aligned,
unmirrored camera. Backgrounds, stage effects, props and framing changes remain in the program video.
The MCP tool `animation_take_import` adds one segment as a single undoable edit.

## Reproduce

Use a saved portrait with animated face parameters and a second INX with visible geometry. Run the unit
tests with Python 3.10+ and NumPy. The browser test needs Python Playwright, its Chromium build and FFmpeg.
It starts a private host, uses fake devices, checks the isolated output, then quits and verifies input hashes.
Omit both `--inputs` and `--assets` to skip the three camera detectors. The avatar and optional test
photographs must be legally usable. Do not include test photographs in a distributed bundle.
When running from an extracted build, use `--bin .` to select the binaries in the current directory.
The benchmark resolves both `--bin` and `--baseline-bin` relative to the working directory.

```sh
./tools/build-rust-core.sh --locked --release --features gui --bins
python3 -I -m unittest discover -s tools/studio -p 'test_*.py'
node --test tools/studio/test_*.mjs
python3 -I tools/verify-studio-redraw.py
python3 -I tools/studio/fetch.py out/tracking
mkdir -p out/tracker-inputs
for name in portrait pose right_hands; do
    curl -fSL "https://storage.googleapis.com/mediapipe-assets/$name.jpg" -o "out/tracker-inputs/$name.jpg"
done
python3 -I tools/studio/verify.py --embedded --assets out/tracking --inputs out/tracker-inputs first.inx second.inx
python3 -I tools/studio/verify.py --embedded --workers 4 --benchmark --loopback --take first.inx
python3 -I tools/studio/verify_performance.py --bin out/rust/release --assets out/tracking \
    --inputs out/tracker-inputs --output out/performance-check reviewed/portrait.inx
python3 -I tools/studio/verify_wardrobe.py --bin out/rust/release --assets out/tracking \
    --inputs out/tracker-inputs --output out/wardrobe-check with-gloves/portrait.inx
python3 -I tools/studio/verify_guest.py --bin out/rust/release --output out/guest-check \
    first.inx with-gloves/portrait.inx reviewed/portrait.inx
SOUL2D_STUDIO_NO_SANDBOX=1 python3 -I tools/studio/verify_agent.py --bin out/rust/release
python3 -I tools/studio/verify_live.py --embedded --height 1080 --assets out/tracking \
    --inputs out/tracker-inputs --output out/live-check first.inx
python3 -I tools/studio/verify_media.py --embedded --broadcast --seconds 15 --output out/rtmp-check first.inx
python3 -I tools/studio/verify_media.py --embedded --assets out/tracking --inputs out/tracker-inputs \
    --seconds 12 --output out/recording-check first.inx
python3 -I tools/studio/verify_media.py --embedded --assets out/tracking --inputs out/tracker-inputs \
    --both --drop-face-reply --drop-live-reply --drop-record-reply --drop-render-reply \
    --seconds 20 --output out/recovery-check first.inx
python3 -I tools/studio/verify_media.py --embedded --assets out/tracking --inputs out/tracker-inputs \
    --both --height 1080 --fps 30 --seconds 3600 --output out/combined-check first.inx
python3 -I tools/studio/verify_take.py --core out/rust/release/soul2d-core \
    --recording out/recording-check/Studio-* first.inx
```

`verify_agent.py` performs through all sixteen tools and measures the latency in about 40 seconds. It builds its own
performer and needs FFmpeg and Chromium, on Linux or macOS. Leave the variable out where Chromium's sandbox starts.

Use `--both` to check the same performance in a simultaneous recording and a loopback RTMP stream.
Use `--drop-record-reply` with recording or `--drop-live-reply` with broadcasting to withhold a real
chunk acknowledgement until timeout. The retry must receive the same reply for the same bytes.
Pass both flags with `--both` to exercise the two paths together.
Add `--drop-render-reply` to withhold one published picture from the desk and require it to display
a newer picture while capture continues.
The test decodes both files and saves the marker offsets in `sync.json` and `receiver-sync.json`.
Only the receiver must contain a fourth flash and tone after the recording stops.

The guest test uses two Studio instances and two Chromium processes. Use portraits with
`ParamMouthOpenY` for the second and third models. Repeat with `--host-quits` and a new output
directory to reverse the shutdown order. To test a loopback-only TURN server, create a
`studio-test` user on that test server, set `SOUL2D_TEST_TURN_PASSWORD` for the test process and
pass `--relay-port PORT`. This checks the selected candidate on both peers for each connection.

For a single performer, `--workers 1` through `--workers 4` start independent core processes.
The desk bounds the number of outstanding frames by the worker count. The host rejects superseded
results, including work from earlier scene changes. The viewer fetches the latest completed pose
and can skip intermediate frames. Measure throughput and input latency separately. Each worker holds
its own model and texture cache, so the default remains one. Use the same saved model for every worker.

The browser can reuse a local connection for successful render, view, recording chunk and live
chunk requests. Allow one second between requests, then close the idle connection. Check the
origin, authorization and length separately for each request, including when a client switches
between operator and viewer routes. Reject ambiguous body lengths. A dropped preconnection
before the request line has no effect on the desk or the output.

While an expression or input change is rendering, an existing viewer can keep a recent frame it
already holds (HTTP 204). Do not send the previous picture to a new viewer or start a recording
until a frame for the new settings has arrived. Clear on loss of access or when the displayed
frame reaches the three-second limit (HTTP 205). Repeated changes cannot extend this deadline.

On a new Away request, retire the old picture immediately. For a known recent frame, a 205
response can carry `X-Studio-Away`. Bit 0 hides the first performer, bit 1 the second. Erase the
specified local pixels, replace those layers with Away cards and redraw the unaffected performer.
Keep the frame sequence until a replacement arrives or the frame expires. A viewer without that
frame or without a valid mask clears the entire stage. Never send old pixels in a 205 response.
The host keeps at most 184 publication times and masks, covering three seconds at 60 fps and
four outstanding renders.

To check this in OBS, place two instances of the same Browser Source over black and white.
Use the full program dimensions and crop the same region in each instance. Switch from Idle to
Demo, trigger a smile, surprise and wink, and switch back. Decode the recording. The two opaque
face regions should match, while transparent corners show the two backgrounds. Repeat on green
with a chroma key, then switch OBS scenes during a two-performer show and exercise Away.

`verify-studio-redraw.py` runs Chromium with Playwright, a synthetic 48 kHz tone and a 1080p
canvas. It draws a flash about 12 ms after the preceding frame and delays the next draw by
105 ms. FFmpeg decodes both VP8 and VP9 recordings. Require every flash and tone to arrive
within 80 ms of each other. Use `--studio <unpacked-directory>/tools/studio` to check the
same JavaScript in an extracted release.

`--benchmark` measures actual stage draws in the separate viewer over five seconds at size 384
and a 60 fps target before starting the virtual devices. Run once with one worker and once with
four. `--loopback` checks video and microphone audio from the same WebM after MPEG-TS transport over
loopback TCP. `verify_media.py` uses simultaneous flashes and tones at the beginning, middle and
end. Use `--markers 16 --seconds 20` for frequent timing checks under load. Leave at least
one second between marks. With `--both` the stream has an additional signal after recording
stops. The loopback test checks the receiver's FFmpeg output timestamp before clicking Stop.
Measure from before the broadcast click to the final displayed marker plus 600 ms. This
covers the 440 ms flash and leaves a 160 ms margin. Wait up to 12 seconds for the receiver
to reach this position. Save the target, first and final receiver positions and the added
wait in `receiver_stop`. The operator's Stop still discards queued pictures immediately.
Count displayed signals, decoded flashes and tones separately. For each tone, use
the audio frame timestamp and the first 48 kHz sample over the detection threshold. Compare
against the video frame timestamp in milliseconds. Require offsets of at most 80 ms and
a difference of less than 250 ms between track ends. Set `--seconds 3600`
and use a fresh output directory for an endurance test.

The viewer draw clock is the viewer page's monotonic `performance.now()` in milliseconds.
The Stage canvas hook timestamps the return of the expected actor's `drawImage` call.
It does not measure screen
presentation, encoder timestamps, or receiver timestamps. The existing `runs` rows count
draws and divide by the measured browser duration of each sampling window for `fps`.
Their `p95_ms` (nearest rank) and `max_ms` still cover consecutive draws within that window,
with the existing rounding. Each window still requires at least two draws.
The capture-level `viewer_max_gap` reports the longest observed interval between consecutive
draws from the start of the first window through the end of the last. It includes draws
made between sampling windows while status and resources are being collected. Its
`start_ms` and `end_ms` are relative to the first window's start on the same viewer clock,
and `duration_ms` is the observed difference, with no rounding to a target cadence.
The first pair wins ties. With fewer than two observed draws there is no interval
(`null`); no interval is inferred before the first draw or after the last. The new
measurement adds no pass/fail threshold.

`timing.desk` records the desk page's `time_origin_ms` (`performance.timeOrigin`) and
`measurement_start_ms` (`fixture.start`, on that page's `performance.now()` clock).
Its `max_gap` timestamps display calls just after the Stage paint at the entry to
`Recorder.frame`, whether or not recording is active. The endpoints and `sampled_until_ms`
are relative to desk measurement start. The desk observation ends at the snapshot after
the last viewer window. A gap requires two desk draws. `timing.viewer_time_origin_minus_desk_ms`
is viewer `performance.timeOrigin` minus desk `performance.timeOrigin`, in milliseconds.
Add it to the viewer page's `viewer_window_start_ms` and subtract desk
`measurement_start_ms` to obtain `viewer_start_since_desk_measurement_ms`. Add that
offset to a viewer gap endpoint to express it relative to desk measurement start.

`timing.desk.recording.started_ms` observes `Recorder.started` on the desk page's
`performance.now()` clock. The WebCodecs recorder uses its encoder origin in
microseconds divided by 1,000; the MediaRecorder path samples the desk clock at
start. Recorded pose `ms` is relative to `Recorder.started`, rounded to milliseconds
with the first pose set to zero (`first_pose_ms`). A missing recording observation
is `null`. For the encoded picture, pair `pulses_ms` (desk white flash onsets
relative to `fixture.start`) with decoded `flashes` (video PTS in seconds) in order
within each output. Match the number of markers for that output first. The marker
correspondence does not establish per-draw encoder or receiver timestamps.

With `--inputs`, check that the desk uses new face poses throughout the recording. The virtual
camera repeats 90 pictures at a nominal 25 Hz, including stretches without a face.
Following #123 (0a46707), require use of a fresh pose after measurement starts and check
both bounds on the tracking gap: at most 300 source pictures and at most 60,000 ms.
The gap counters span measurement boundaries and include the leading and current trailing
gap. Each interval reports cumulative counts of pictures, requests, replies and distinct
poses used. `--drop-face-reply` withholds a result and requires use of a fresh pose after
the loss. Timing results are saved before this tracking check.

Add `--body` with `--inputs` to enable Body & fingers through the desk checkbox.
Each measurement interval must observe both a new shoulder signal and a new sample
with a visible hand and valid coordinates. They can come from different camera frames. In each
`runs[].body_tracking` entry, `shoulder` and `hand` report the latest observed signal
for that group. `sample_ms` is the detector's camera timestamp and `used_ms` is
the time when that sample completed desk motion processing, both in milliseconds
relative to `fixture.start` on the desk clock. `values` holds the input channels,
`motion` holds the resulting motion channels before rig mapping, and `count` counts
distinct valid timestamps for that group. A group unseen so far is `null`.
An unchanged timestamp from an earlier interval is insufficient, as are missing
values or a hidden hand. With `--body`, a final interval shorter than six
seconds borrows time from the preceding interval (61 seconds becomes 55 + 6).
The total stays the same, and complete minutes are unchanged on exact multiples
of 60. The last interval still requires new shoulder and hand signals. Other runs
keep their original intervals. This checks desk motion input and output. Pixel motion
and rig coverage are separate checks.

For a short recording and local RTMP check, point the verifier at the local
release, tracker assets, the virtual-camera image directory and the model:

```sh
python -I tools/studio/verify_media.py --embedded --bin "$release" --both \
  --height 1080 --size 704 --fps 30 --workers 4 --seconds 12 \
  --assets "$tracker_assets" --inputs "$tracker_images" --body \
  --output "$new_output" "$model"
```

### Studio frame pacing on Windows and Linux (#142)

On the physical Windows system in [#142](https://github.com/geekjapan/Soul2D/issues/142),
the packaged c785615 build ran on Windows 11 Pro with a Core i9-12900K, GeForce
RTX 3090 and Chrome 159. The table gives the observed range to expect for that
build and workload: a Fenn-class synthetic portrait, 1080p recording and local
broadcast together, face, body and hand tracking, and four render workers.
Each run lasted 10 minutes. The fps range spans the per-minute averages over the
last eight minutes. The p95 intervals are reported for the same eight minutes.

| Render size / target fps | Drawn fps | p95 draw interval (ms) |
| --- | ---: | ---: |
| 384 / 60 | 34.9–42.8 | 43–55 |
| 512 / 30 | 21.9–27.7 | 58–77 |
| 704 / 30 | 16.2–16.6 | 82–84 |

The render limit stayed inactive. These figures describe the measured Windows
configuration and build. In the separate 384 / 60 viewer-only benchmark, one
worker drew 20.4 fps and four workers drew 45.7 fps. [#116](https://github.com/geekjapan/Soul2D/issues/116)
records broadcast continuity and A/V sync on the packaged Windows build. To
repeat the simultaneous recording and local broadcast case, use
`verify_media.py --embedded --both --height 1080` with `--workers 4 --seconds 600`,
the size/fps pair and synthetic inputs above, and enable the body and hand
detectors. Record the executable versions and browser rendering backend.

#### Linux baseline: per-frame trace at dda81472

The [six-case diagnostic trace](https://github.com/geekjapan/Soul2D/issues/142#issuecomment-8277807930)
used an AMD EPYC 9V45, Chromium, the Fenn-Live portrait, synthetic camera and
audio inputs with face, body and hand inference, and simultaneous 1080p WebM
recording and local RTMP capped at 3,200 kb/s. Each size and worker count had
one 30-second measurement window, run in series. The core reported software
rendering in all six cases. The diagnostic build used the Python Studio host
with a traced core.

| Size / target fps | Workers | Deform | Collect/setup | Raster/composite | Cache | RGBA pack | Render subtotal | Props | Reply write | Core total | Browser fetch |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 384 / 60 | 1 | 0.995 | 0.070 | 6.668 | 0.004 | 0.598 | 7.350 | 0.000 | 0.232 | 8.659 | 12.0 |
| 384 / 60 | 4 | 1.406 | 0.106 | 8.346 | 0.004 | 0.602 | 9.088 | 0.000 | 0.246 | 10.791 | 14.0 |
| 512 / 30 | 1 | 1.324 | 0.133 | 10.334 | 0.004 | 1.062 | 11.569 | 0.000 | 0.446 | 13.369 | 19.3 |
| 512 / 30 | 4 | 1.433 | 0.156 | 10.971 | 0.005 | 1.061 | 12.203 | 0.000 | 0.422 | 14.158 | 19.8 |
| 704 / 30 | 1 | 1.412 | 0.232 | 15.097 | 0.005 | 2.006 | 17.432 | 0.000 | 0.831 | 19.766 | 29.3 |
| 704 / 30 | 4 | 1.451 | 0.253 | 15.314 | 0.005 | 1.997 | 17.582 | 0.000 | 0.814 | 19.952 | 29.1 |

All time columns are medians in milliseconds. Collect/setup includes scene
collection and raster setup. Raster/composite times `render_scope`, including
the CPU draw and compositing work. Cache and RGBA pack time the following
texture-cache retention and CPU pixel conversion. These stages are inside
the render subtotal. Props are timed after rendering; reply write includes
the JSON and pixel pipe write and flush. Core total starts after the
request line is read, before parsing, and ends after reply flush. It includes
deform, render, props and reply write, plus request and response bookkeeping.
Use the measured totals; summing the stage medians or adding the render
subtotal to its constituent stages would misstate the request time.

Browser fetch measures the desk's `/render` request from fetch start through
consumption of the response body. It overlaps the core request, includes
host/transfer time, and ends before display. Do not add fetch and core time
or infer a draw interval from either. The largest timed section within the
Linux core was raster/composite, with a ratio of stage median to core-total
median of 76.4–77.5%. Host load varied (sampled one-minute load average
1.39–6.52), so these are not controlled worker-count comparisons. The
diagnostic instrumentation and platform also differ from the Windows run;
this trace does not establish its bottleneck.

For this trace, use a diagnostic build with timers at the boundaries above in
`rust/src/render.rs` and `rust/src/studio.rs`, and time the desk fetch through
`arrayBuffer()`. Run `tools/studio/verify_media.py --both --body --height 1080
--seconds 30 --markers 3` with that binary directory, the Fenn-Live model,
tracking assets, virtual inputs, and the size, fps and worker count for each
row. Keep the diagnostic build separate from the release comparison.

#### Linux release candidate: short comparison and 600-second runs

The non-mip narrow-triangle candidate (diff SHA-256 prefix `c297ca75`) was
compared with the dda81472 release using the same Fenn-Live model, bounds
and pose sequence at each size. The core-pipe comparison excludes ten warm-up
frames and measures 180 subsequent frames per trial. Every compared raw RGBA
frame matched by SHA-256 at each size, in both orders, with and without CPU
affinity. This check covers those poses and the core output; it does not
compare every frame in the browser, recording or broadcast.

| Size | Same logical CPU, ABBA | Same logical CPU, BAAB | Unpinned, ABBA | Unpinned, BAAB |
| --- | ---: | ---: | ---: | ---: |
| 384 | -5.39% | -6.14% | -4.54% | -2.38% |
| 512 | -4.50% | -5.90% | +2.52% | -5.71% |
| 704 | -2.46% | -1.50% | +1.18% | -0.93% |

A is the baseline and B the candidate. Entries show the candidate change
relative to baseline, using the mean of the two trial medians for each
build in each order. A negative value is shorter. With the same logical CPU
for both builds the candidate was shorter in both orders. Without affinity
the 512 and 704 results changed sign with run order. A separate 45-second
704 / 30 four-worker browser ABBA check drew 29.93–29.98 fps on the baseline
and 29.98 fps on both candidate runs, with the limiter inactive.

The candidate also completed one 600-second run per size, with four workers,
synthetic face/body/hand input, 1080p WebM recording and simultaneous local
RTMP at 3,200 kb/s. The two range columns summarize the last eight one-minute
windows: the range of per-minute mean fps and the range of the per-window
p95 draw interval. Whole-run draw fps divides the total draws in all ten
sampling windows by their combined measured duration. The maximum viewer
draw gap covers the full observation, including the intervals between
windows; the maximum WebM gap is between adjacent video packet PTS over the
recording. They use different clocks.

| Size / target fps | Last-eight-minute viewer fps | Viewer p95 (ms) | Whole-run sampled draws / fps | Max viewer draw gap (ms) | Max WebM PTS gap (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 384 / 60 | 59.72–59.95 | 18.1–18.7 | 35,922 / 59.87 | 187.0 | 171 |
| 512 / 30 | 30.00–30.00 | 34.2–35.3 | 18,000 / 30.00 | 54.0 | 54 |
| 704 / 30 | 29.91–30.00 | 35.5–36.4 | 17,978 / 29.96 | 62.4 | 63 |

At 384 / 60 the longest viewer gap was 187 ms starting 236.743 s after
the first viewer window began. The largest WebM interval was 171 ms at
about 237 s on the recording clock. Decoded local FLV windows around the
aligned event contained 32 different frames in 32 samples, with some
adjacent frames changing very little. Neither the regular FLV packet
timestamps nor nonidentical decoded frames rule out a visible stall.

All three runs passed the tone/flash sync check (80 ms limit). The largest
absolute offset was 25.9 ms for WebM and 34.1 ms for local FLV across the
three runs. There were no broadcast retries or render-limit episodes.
The sampled one-minute host load average across the runs was 5.94–10.10;
the host load was not controlled. These measurements describe the Linux
configuration and duration above. They do not establish that the original
Windows build reaches its target, or that an external or longer broadcast
would show the same behavior.

To reproduce the 600-second checks, run the candidate release with
`tools/studio/verify_media.py --embedded --both --body --height 1080
--workers 4 --seconds 600 --markers 12`, supplying `--bin`, `--assets`,
`--inputs`, the model, each size/fps pair, and a separate `--output` per run.
For the short core comparison, replay the same pose sequence and bounds
through `soul2d-core --studio-pipe` for both versions, hash the complete
RGBA replies, and alternate order. Report CPU affinity and load separately.

#### Earlier Linux loopback results

The following historical results are from Linux loopback runs.

Tracking success and fixed-cadence FLV presentation timestamps do not establish that
the picture kept moving. Check viewer draw times for stalls and compare decoded pictures
for motion. #142's existing Linux loopback runs on f9e4 used real inference, 1080p
recording, four workers and 600 seconds per setting. These runs checked face tracking only:

| Render size / target fps | Viewer fps | In-window p95 (ms) | Largest in-window gap (ms) |
| --- | ---: | ---: | ---: |
| 384 / 60 | 58.65–59.93 | 18.7–21.7 | 52.6 |
| 512 / 30 | 26.60–29.97 | 34.8–49.6 | 708.8 |
| 704 / 30 | 29.67–29.96 | 36.6–40.9 | 295.8 |

The 512/30 run had high-load spikes. At separately tested default medium settings constrained to five CPUs,
the 45-second ABBA did not reproduce those rare long stops. Decoded FLV still showed
near-static pictures in the long-run spike windows despite regular PTS.
These historical maxima are within-window measurements. The original per-run
logs are unavailable. The table records the summary retained in this specification.

A separate #142 Linux run used verifier b67eeea5 (base 9577d487, f9e422bd
product binaries), Fenn-Live and real face, shoulder and hand inference from
synthetic input. Each setting ran for 600 seconds with four workers, 1080p
recording and simultaneous local RTMP at a capped 3,200 kb/s. Viewer fps and p95
draw intervals below are ranges across the last eight one-minute intervals.
The two longest gaps cover the full ten minutes and use separate clocks.

| Render size / target fps | Viewer fps | Viewer p95 (ms) | Longest viewer draw gap (ms) | Longest WebM video PTS gap (ms) |
| --- | ---: | ---: | ---: | ---: |
| 384 / 60 | 57.95–58.73 | 21.8–23.2 | 127.7 | 121 |
| 512 / 30 | 29.60–30.00 | 35.6–42.1 | 77.3 | 91 |
| 704 / 30 | 25.07–29.35 | 42.6–76.5 | 431.3 | 432 |

Host load was uncontrolled; the slowest 704/30 minute coincided with a load1
of 95.19. The earlier 20-second 704 body run failed with a live encoding error.
The three completed runs describe the observed Linux workloads. Repeatability
under other load remains unverified. Viewer draws describe the browser display;
recording PTS describe encoded frames. Regular FLV timestamps alone cannot
establish that the picture kept moving. The original logs are unavailable;
the reported values are the summary retained in this specification. For a new
Linux comparison use the same size, fps, duration and worker matrix, with
`--body --inputs`, a local RTMP receiver and an isolated output directory per run.
Keep the exact inputs and executable hashes and record host load with each run.

`verify_take.py` changes one mouth key on a
portrait with `ParamMouthOpenY`, reopens the project, compares all other lanes and exports an MP4.
It fails after 240 seconds without an increase in the completed frame count. It decodes both
streams and checks the number of video frames against the export plan. For a performance comparison,
open the same edited project in each build, time `export_video_start` through the finished status
and compare the decoded streams with FFmpeg's `streamhash` muxer.

The live tests publish only to a local receiver. Check two captures with distinct backgrounds before
and after a forced interruption, the simultaneous local recording and the absence of the dummy key
in logs, profiles, media and Linux process arguments. The listener accepts any stream name.
This exercises local recording and transport. Physical acceptance still requires checking
tracking, unplugging and reconnecting each device, OBS transparency and lip sync, a private
stream to the intended destination, and release of both devices on shutdown.

The [tracking installer](../tools/studio/fetch.py) verifies the distribution archive for
[@mediapipe/tasks-vision](https://www.npmjs.com/package/@mediapipe/tasks-vision/v/0.10.21) and each
model by pinned hash. It selects specific archive entries. Review the terms of the
[face](https://ai.google.dev/edge/mediapipe/solutions/vision/face_landmarker/web_js),
[hand](https://ai.google.dev/edge/mediapipe/solutions/vision/hand_landmarker/web_js) and
[pose](https://ai.google.dev/edge/mediapipe/solutions/vision/pose_landmarker/web_js) models for your use.
