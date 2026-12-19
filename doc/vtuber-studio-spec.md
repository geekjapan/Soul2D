# VTuber Studio specification

[Plan and device matrix](vtuber-studio-plan.md)

## Boundary

Studio is a performance mode for one or two saved INX or INP projects. Launching it does not save the
editor or discard drafts. Each performer uses its own Rust Session. Input modifies transient values only.
The browser cannot issue arbitrary core requests, open paths, write a project or start another program.
Use local loopback with per-run capabilities for the operator and read-only program output. Never place
device images, microphone samples or a control token in the program feed. Stop clears capture tracks.
Do not request media permission on page load. No cloud inference, analytics or automatic asset downloads.

## Input and motion

- Start in an explicit demonstration or idle state. Support synthetic traces, browser camera/microphone and
  local external signals. Process device samples locally. Load optional tracking assets only when selected.
- Track yaw, pitch, roll, individual eyelids, gaze, brows, mouth opening and shape. Derive shoulder movement
  and hand controls when supplied. Map normalized signals to discovered parameter ranges including
  asymmetric defaults. Ignore absent bindings and report unmapped channels. Allow manual re-mapping.
- Calibrate at a neutral pose. Apply time-based filtering and bounded prediction. Treat stale data as loss,
  relax to idle and reacquire. An active microphone can drive mouth opening independently of face loss.
  Expressions override selected signals. Away mode suspends live motion. Support repeatable, timed clips.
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

## Local protocol

The editor's `--studio` entry embeds the Python host, JavaScript and CSS. The operator and OBS viewer
receive separate random capabilities in URL fragments. POST requests use the corresponding Bearer value.
Only the operator can retrieve the model control schema, send poses or end the session. The viewer can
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

The optional `--osc-port PORT` listens on IPv4 loopback. One UDP datagram can contain a JSON object
of up to 8192 bytes. Values use the channel names in [motion.js](../tools/studio/motion.js).
Use 0 to 1 for openness, blink-free eyes (1 is open), breathing and hand openness. Use −1 to 1 for
other axes. Missing signals expire independently after 450 ms. Events expire after one second. Each
performer receives the latest event during a poll. Actor indices start at zero.

```json
{"actor":0,"values":{"yaw":0.45,"roll":-0.2,"eyeL":0,"eyeR":1,"mouth":0.6},"action":"heart"}
```

Use `neutral`, `smile`, `surprise`, `sad`, `wink`, `heart`, `confetti` or `away` for an action. External
events work even when tracking comes from another source. To connect a comment or donation service,
configure a local adapter to emit only these action names. No chat content or account credentials are needed.
OSC accepts `/studio/<channel>` or `/studio/<action>` with one float or integer. Use a positive value for
an action. The [VMC protocol](https://protocol.vmc.info/english.html) subset handles
`/VMC/Ext/Blend/Val` for blink, mouth, smile and brow aliases and `/VMC/Ext/Bone/Pos` for Head and Chest.
It maps local quaternion angles to 30° travel. Bone translations and bundle timing are ignored.
OSC and VMC target performer zero. This local socket trusts other processes on the same computer.

For an iPhone on a trusted private network, run the optional
[iFacialMocap v2](https://www.ifacialmocap.com/for-developer/) adapter separately. Use the actual device
address and the same port as Studio. This is the only helper that contacts a non-loopback device.
It sends the protocol start request, accepts UDP on the selected local interface on 49983 from that
address only, and forwards normalized expression values to Studio. IP filtering is not authentication.
Stop the helper with Ctrl+C and stop transmission on the phone.

```sh
python3 -I tools/studio/phone.py 192.168.1.7 --osc-port 39540 --actor 0
```

## Reproduce

Use a saved portrait with animated face parameters and a second INX with visible geometry. Run the unit
tests with Python 3.10+ and NumPy. The browser test needs Python Playwright, its Chromium build and FFmpeg.
It starts a private host, uses fake devices, checks the isolated output, then quits and verifies input hashes.
Omit both `--inputs` and `--assets` to skip the three camera detectors. The avatar and optional test
photographs must be legally usable. Do not include test photographs in a distributed bundle.

```sh
./tools/build-rust-core.sh --locked --release --features gui --bins
python3 -I tools/studio/test_studio.py
python3 -I tools/studio/fetch.py out/tracking
mkdir -p out/tracker-inputs
for name in portrait pose right_hands; do
    curl -fSL "https://storage.googleapis.com/mediapipe-assets/$name.jpg" -o "out/tracker-inputs/$name.jpg"
done
python3 -I tools/studio/verify.py --embedded --assets out/tracking --inputs out/tracker-inputs first.inx second.inx
python3 -I tools/studio/verify.py --embedded --workers 4 --benchmark --loopback first.inx
```

For a single performer, `--workers 1` through `--workers 4` start independent core processes.
The desk bounds the number of outstanding frames by the worker count. The host retires requests
in issue order, including failures. The viewer fetches the latest completed pose and can skip
intermediate frames. Measure throughput and input latency separately. Each worker holds its own
model and texture cache, so the default remains one. Use the same saved model for every worker.

`--benchmark` measures actual stage draws in the separate viewer over five seconds at size 384
and a 60 fps target before starting the virtual devices. Run once with one worker and once with
four. `--loopback` takes the captured WebM, supplies the synthetic microphone tone separately,
and checks video and audio decoding after MPEG-TS transport over loopback TCP.
This exercises local recording and transport. Physical acceptance still requires checking
tracking, unplugging and reconnecting each device, OBS transparency and lip sync, a private
stream to the intended destination, and release of both devices on shutdown.

The [tracking installer](../tools/studio/fetch.py) verifies the distribution archive for
[@mediapipe/tasks-vision](https://www.npmjs.com/package/@mediapipe/tasks-vision/v/0.10.21) and each
model by pinned hash. It selects specific archive entries. Review the terms of the
[face](https://ai.google.dev/edge/mediapipe/solutions/vision/face_landmarker/web_js),
[hand](https://ai.google.dev/edge/mediapipe/solutions/vision/hand_landmarker/web_js) and
[pose](https://ai.google.dev/edge/mediapipe/solutions/vision/pose_landmarker/web_js) models for your use.
