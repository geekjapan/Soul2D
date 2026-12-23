# VTuber Studio implementation plan

[Specification](vtuber-studio-spec.md) · [Documentation](README.md)

Start with the existing Rust Session and the editor's INX deliverable. A local Studio host runs isolated
core processes for saved models. A browser provides device permissions, a control desk and a transparent
program view. Use the same production pipeline for live and emulated inputs. Leave project files untouched.

| Step | Work | Exit check |
| --- | --- | --- |
| 1. Stage | Launch from the editor and CLI, load saved models, map controls and frame a transparent view. | A real INX produces different decoded frames at two poses. Original bytes stay unchanged. |
| 2. Input | Add local face, pose and hand inference, microphone analysis, neutral capture, smoothing, prediction and loss recovery. | Drive browser media APIs with synthetic devices. Check numeric signals and loss without physical hardware. |
| 3. Performance | Combine automatic blink and breath, spring motion, expressions, shortcuts, away mode and timed animation. | Exercise a timed trace and check ranges, independent eyes and reset. Test playback separately from tracking. |
| 4. Output and integration | Provide OBS browser output, chroma key, optional virtual camera, local external controls, phone tracker relay, events, controller input and two performers. | Separate operator, agent and viewer privileges. Replay local packets and test concurrent views, stage composition and device output with a sink. |
| 5. Release checks | Run Rust checks, emulator, private browser and packaged smoke tests, document limits and provide a repeatable demo. | Record measurements, failures, exclusions and the deferred device matrix. |

## Emulator results (Linux x86_64, 2026-12-13)

- Built the release GUI and core. Ran 805 library tests, 1,109 editor tests and 403 integration tests
  from `core`, `solo_render`, `parameter_nested_group` and `animation_blink`. All 2,317 passed.
  Five additional Rust tests were ignored. This is a targeted run. All five Studio Python tests passed.
- Exercised the embedded host via Chromium with Arch-Stage and Kenney-bust-Layered. A synthetic
  microphone and a virtual camera cycling through three still images reached the audio meter and
  face, hand and shoulder detectors. Checked neutral capture, tracking loss in a synthetic trace,
  profile round-trip, emulated controller, clip playback and pause, local events and actor isolation.
  Confirmed transparency, green output, viewer access restrictions, WebM capture, device release,
  clean process exit and unchanged model hashes. A loopback sender exercised the phone relay.
  A test sink accepted virtual-camera frames. OBS and OS camera drivers await hardware validation.
- Replayed 24 poses twice per build in the release core. Median 384 × 384 render time fell from
  95.5 to 46.2 ms with identical output. These times exclude browser inference and compositing.
  The two-actor desk fell to about 3 fps under competing test and recording workloads. Treat
  real-time frame rate, sustained throughput and motion accuracy as open hardware checks.

### Single-model measurements

Tested release commit `23d045c` with Arch-Stage.inx on a shared Linux host with eight logical
CPUs (AMD EPYC 7763). Headless Chromium 160.0.8195.19 drew a 960 × 540 transparent canvas at a
30 fps target. Render size below is the side length of the square avatar layer.

| Input | Size (px) | Frames | Mean fps | Median interval (ms) | p95 interval (ms) | Face detections/s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Demo | 384 | 538 | 26.86 | 36.6 | 46.1 | — |
| Face and microphone | 256 | 591 | 29.51 | 33.4 | 40.4 | 23.40 |
| Face and microphone | 384 | 559 | 27.99 | 34.6 | 43.9 | 27.10 |
| Face and microphone | 512 | 449 | 22.47 | 44.2 | 53.1 | 25.55 |
| Face and microphone with shoulders and hands enabled | 384 | 584 | 29.20 | 33.4 | 41.2 | 7.75 |

To repeat, use the [browser test setup](vtuber-studio-spec.md#reproduce) with one model, a
1440 × 1024 viewport and the same portrait repeated in all three virtual camera slots. Keep
the synthetic microphone and disable recording. Run the rows in order and then in reverse.
Allow 2.2 seconds to settle before each 10-second sample. Timestamp each completed stage
`drawImage` call with `performance.now()` and count worker messages containing a face matrix.
Pool within-sample intervals across both passes and divide 1,000 by their mean to obtain fps.
Divide the total face count by 20 seconds.

Enabling the extra detectors reduced face updates even while the canvas refreshed frequently.
The repeated portrait does not exercise moving hands, live tracking latency or OBS capture.
Shared CPU load varied between passes.

## Production checks (Linux x86_64, 2026-12-19)

The first three changes cover program rendering and tracking (#35), editable recordings (#36) and
opt-in RTMP or RTMPS broadcasting (#37). For the comparison below, run
[`benchmark.py`](../tools/studio/benchmark.py) with `--embedded --baseline-bin OLD --bin NEW`,
`--repeat 5 --seconds 12 --height 1080 --size 384 --workers 4 --fps 60`, local tracking assets and
test inputs. Use a single portrait. Alternate the baseline at f32cc06 with the new build. Both use
the same 384 px avatar layer. The new program scales that layer to twice the output width and height.

| Inputs | Program | Viewer fps | p95 gap, ms | Face Hz | Body Hz | CPU % | RSS MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Face and mic | 540p baseline | 39.25 | 48.9 | 24.32 | — | 491 | 2934 |
| Face and mic | 1080p | 41.08 | 42.2 | 22.91 | — | 435 | 2611 |
| Face, body, hands and mic | 540p baseline | 41.92 | 44.3 | 4.16 | 4.16 | 549 | 3199 |
| Face, body, hands and mic | 1080p | 39.39 | 42.0 | 22.23 | 4.67 | 506 | 2875 |

Each cell is the median across five runs. Count completed viewer draws, including all layers. Measure
detector callbacks separately. The baseline ran all enabled detectors in one worker. The new split
keeps face tracking responsive with body and hand tracking. Face-only updates were slower here.
Sum CPU across descendants with one core at 100%. Summed end-of-run RSS can count shared pages twice.
The shared machine used software graphics, Chromium 160, virtual media devices and no concurrent
recording or broadcast. The browser, host load, hardware and model affect these results.

In separate runs, a 512 px layer reached 35.17 viewer fps with face and microphone over 60 seconds.
Rendering at 1080 px reached 17.05 fps over 20 seconds. At 384 px with a 1080p program, the median
time from sending local UDP to a visible halfway mouth transition was 101 ms with one worker and
121 ms with four over 16 transitions per setting. This includes filtering and the browser draw.
Test both throughput and responsiveness when selecting worker count.

For the same portrait, a 150-second 1080p recording with a virtual camera and microphone produced
three decoded audio offsets of +14, −50 and +65 ms relative to the program flashes. The viewer ran
at 21–22 fps during that recording. A separate local 1080p RTMP test recovered after a forced
interruption. Decoding both captures confirmed the avatar and microphone and the change of background.
See the [reproduction commands](vtuber-studio-spec.md#reproduce).

### Camera frame reuse (#72)

With a 25 fps virtual camera, disabling `requestVideoFrameCallback` on the desk selected the
animation frame fallback. The video clock advanced even when the image stayed the same. In two
eight-second trials at 3424690, face detection processed 436 and 441 images with only 201 distinct
camera timestamps in each trial. On a 10 fps input it repeated 368 samples in each trial.

Read `VideoFrame.timestamp` just before `createImageBitmap(video)` in the test harness and match each
request to its worker response. Use the same 640 × 480 input with only the Y4M rate field changed.
Check the fallback at 10 and 25 fps, then re-enable camera callbacks at 60 fps with the face worker
alone and with the body worker. Count each timestamp once per worker. Also check loss and recovery
when a live video clock advances without new frames.

The corrected detectors sample the browser's total frame count independently when copying the image.
Chromium 160 marked frames as dropped on the detached camera element even as the input advanced.
Subtracting the dropped count left the tracker stuck after one sample. With the total alone, the
fallback trials processed 80 and 200 distinct inputs respectively. A ten-second simultaneous
60 fps trial processed 539 face images and 97 body and hand images without a repeated timestamp.
These are processing counts on virtual input. They do not measure tracking accuracy.

### Camera status during a stall (#73)

Keep a canvas capture track open in Chromium and stop requesting frames after tracking starts.
At b1251d2 the pose expired but the desk kept showing **Face live** during four stalls on the
native video callback path. No more callbacks were available to refresh the label.

Repeat with and without a microphone, on both the native and animation frame paths. Pause
twice for about 0.9 s per case, interrupt the microphone before the second pause, then stop
and restart capture. The correction showed **Face lost** 450.0–453.4 ms after the last sample
across eight pauses. Each recovered on new pictures. The microphone warning persisted when
appropriate, and the stopped desk remained **Off**.

### Tracking progress during long takes (#93)

In a macOS trial at a 30 fps display target, the viewer continued to draw around 29 fps.
At each minute boundary from minute 48 through 60 the desk showed **Face 0 Hz**. The WebM
and the RTMP receiver still passed every A/V timing check. Those samples alone cannot identify
where tracking stopped.

To isolate possible causes, use a repeating 25 Hz virtual camera with a live test microphone.
Suppress one camera callback, delay a bitmap for ten seconds, or withhold one face worker reply.
On the build from #91, new pictures arrived in all three cases but the detector was still at
0 Hz after 7.8 seconds. With the recovery logic, each case processed new images again while
keeping the same camera and microphone stream. Check both that stale poses expire and that
recovery uses fresh input. Repeated hangs must not spawn workers indefinitely.

Use `verify_media.py --inputs` with the test pictures to monitor actual pose consumption.
Include `--drop-face-reply` to test recovery during recording. Check the cumulative counters
and the longest gap alongside the A/V result. An occasional low rate and a missing face while
the hand test picture is on screen are different from a detector that has stopped responding.

### Camera input and playback (#101)

On Windows at e29a805, the video element reported 27,248 pictures at minutes 19 and 20.
The face worker answered all 27,195 requests. The viewer still drew 32–33 fps. Inspect
`source_frames` and `delivered_frames` on browsers with track statistics, plus `camera_muted`,
`paused`, `video_frames`, worker requests and replies and actual pose use in each interval.
The original run lacked track statistics, so its counters alone cannot establish the cause.

Use two independent faults with a virtual microphone. Pause only the video element while the
camera continues to deliver pictures. Then, in a new session, stop requesting pictures on a
canvas capture track while it remains live. Require pose expiry, a camera warning after two
seconds, no extra device request, uninterrupted microphone input and recovery on new frames.
Keep the pose gap limit of 12 seconds and all recording and receiver sync checks.

Also test the file-backed Chromium camera outside Studio. On macOS with Chromium 160, holding
15 video frames for about 1.3 seconds twice stopped the source, even after releasing every frame.
Using shared memory for the virtual camera let the source keep advancing in both trials.
The Windows and Linux tests held four frames and recovered on both paths. Use
`--disable-video-capture-use-gpu-memory-buffer` for the Y4M fixture. Leave the renderer, camera
driver and normal Studio launch settings unchanged.

### Virtual camera picture rate (#95)

Use Fenn-Live with Demo, a 512 px layer, four workers, green background and a 30 fps target.
Measure desk paints, completed uploads and new RGB buffers consumed by a simulated 30 Hz device
separately. Test both resolutions in alternating order on the two builds. Check color and full-width
rows, effects, interruption, Away and shutdown.

On Windows, also capture the installed OBS Virtual Camera using a separate DirectShow reader.
At 7cd814f, both 20.033 s captures decoded 601 frames. During 3.7 s of movement, 18 of 111
adjacent pairs at 1080p and 47 at 540p showed substantial motion. Scale to 480 × 270 luma, then
check the 156 × 176 rectangle at (162, 32). Count pairs with at least 0.75% of pixels changing by
15 levels or more. Exclude transitions and static cards. This estimates visible motion. Check
the actual device clock, repeated pictures and post-disconnect black separately.

### Sender backlog with a 60 fps preview (#96)

On Windows, run the 1080p recording and loopback broadcast together at a 60 fps viewer target
with four workers, a 384 px layer and Fenn-Live. Use the virtual face video and tone. At 7cd814f
the RTMP receiver stopped at 332.565 s in one run and 76.654 s in a second. In the second run,
the receiver fell over six seconds behind before the connection closed. In a separate replay
of 12 s of test footage, transcoding to FLV took about 0.8 s, and delivery through the loopback
receiver took 8–9 s including the transcode. Measure both parts before attributing a delay to drawing.

The preview limit alone passed ten minutes but lost the Windows stream at 494.826 s in a longer
run on 6d0cf21. Compare the variable and average video modes on the same input. Keep the
3,200 kb/s video setting, 1080p resolution, 30 fps output and audio. Measure decoded similarity
inside the face and performer crops so a flat background cannot conceal lost detail. Check the
selected mode after reconnect and verify that an older request still gets the average target.

Repeat with a two-second or longer pause in a disposable copy of the host's FFmpeg writer. Check
the 30 fps render limit, return to the selected target and cancellation on stop. Verify that an
uninterrupted one-hour capture preserves every audio and video marker. Report any limit intervals
alongside measured display speed. Keep the hard queue bounds and reconnect checks.

### Last signal before stopping the receiver (#100)

In a 180 s Windows trial with simultaneous recording, broadcasting and a simulated 1080p
RGB camera, the recording contained all 12 markers. The desk drew a 13th marker after
recording stopped. The last received video timestamp was 181.521 s, shortly before that
marker would have appeared at about 181.58 s. A fixed delay before Stop can end the
test while the last marker is still queued.

Delay one FFmpeg input write after the recording stops. Check that the test keeps sending
until the receiver passes the final signal, then stops without reconnecting. Check the
received file for all 13 flashes and tones in the 180 s case and keep the 80 ms sync
limit. Separately verify that a stalled receiver fails within the test deadline and that
pressing Stop still cancels pending sends.

### Slow live encoders (#69)

With two logical CPUs sharing one core and a 1080 px layer, a 15-second combined run at 8bfa023
drew 4.27 frames per second. The local recording had all 12 markers. The receiver decoded 13 flashes
and 12 tones, missing the final tone after the recording stopped. Reducing the layer to 384 px on
the same CPUs preserved all 12 local and 13 receiver markers. Both trials used four workers, virtual
camera input, a test tone, a 1080p30 program and a loopback receiver. Use `verify_media.py` with
`--both --height 1080 --fps 30 --seconds 15 --markers 12 --workers 4` and vary `--size`.

With low-delay decoding the 1080 px retest also drew 4.27 fps. All 12 local and 13 receiver
markers were present, with peak absolute offsets of 19.854 ms and 21.333 ms. This is one run.
An overloaded host can still miss a marker or lose the connection. In a separate 384 px run,
pausing only the test transcoder raised the backlog warning in 1.02 seconds. It cleared on
recovery without interrupting the local recording.

In a separate pipe test, feed the same 4 fps VP9 and Opus data to FFmpeg, leave its input open
and inspect the last emitted FLV packets. Across five alternating pairs, the gap from the latest
audio input timestamp (3.494 s) to the latest audio output fell from 252 to 17 ms with low-delay
decoding. The video gap fell from 246 to 46 ms. These are media timestamp gaps inside the
transcoder. Network and player buffering add delay. The warning measures the host input queue,
so check the receiver before stopping even when the warning is clear.

### Slow recording storage (#70 and #71)

Exercise the Python host and the release renderer in Chromium with a loopback RTMP receiver.
Use Navi-light, 1080p30, a 384 px layer, four workers, virtual camera input and the sync tone.
Inject one wait per trial and inspect stage publication, the viewer, the journal and both decoded
videos. Repeat with the same wait after moving pose capture off the file lock.

| Operation held | Duration | Before | After |
| --- | ---: | --- | --- |
| Open the recording folder | 1.45 s | Zero frames published during the wait | 44 published. Away also passed a separate concurrent request test. |
| Flush the WebM file after two seconds | 1.45 s | 1,482.5 ms viewer gap, 9/10 local and 10/11 received markers | 41.0 ms maximum gap, 10/10 and 11/11 markers |
| Sync the final file with independent pose capture enabled | 22.5 s | The browser timed out. The take appeared on disk without a download button. | Save confirmed in 22.57 s. The downloaded WebM matched the file and all 248 pose timestamps were in order. |

For the flush trial use `verify_media.py --both --seconds 12 --markers 10`. Repeat without
`--both` for the local-only case. The local-only test also recovered its missing marker. The
delays above were injected at the file operations. A separate 26-second run at 660407d on busy
storage missed a pulse without instrumentation. Its cause was not independently established.
Sustained slow storage can still exceed the upload or pose limits. Check capacity and write speed
on the intended recording volume.

## Portrait checks

Use a reviewed guide for each image. Test frontal portraits, an oblique face, glasses, braids and
hair across an eye. The five guides for #38 use 1254 × 1254 or 1024 × 1536 inputs. They create
27–33 layers and 24–25 parameter controls. Compare the original, the reopened neutral pose and
the imported PSD at source resolution with premultiplied color. Check the layer order, offsets
and visibility with an independent PSD reader. Repeat at 2048 × 3072 using a resampled image as
a size check. Keep the original artwork and corrected guide together.

Perform each new INX in Studio, first with synthetic gestures and then with virtual devices.
Check webcam and microphone input, a simultaneous local receiver, reconnection and editable takes.
Keep the physical camera, phone, OBS and remote service tests in the final hardware session.

### Results after portrait and output fixes

The five reviewed projects produced 135 pose previews. After correcting the eyelids, the mean
displacement along their outer skin edge during a partial blink fell from 19.480 to 0.035 source
pixels. All 1,592,352 sampled mesh triangles retained their orientation. Some fine hair strands
and shadows still stretch. An additional costume and glove rig has 45 parts and 57 controls.
Rebuilding all seven projects from the extracted images, guides and retouch files reproduced
60 output files byte for byte. The larger input tests size handling only. PSD checks cover the
layered artwork and its neutral appearance in Soul2D. Cubism acceptance is tracked in #27.

With OBS Studio 32.2.2 Browser Source on a virtual display, a mid-cue blank affected eight of
182 frames before the viewer change. The transparent and chroma-key checks each passed all
182 frames afterward. Three more recordings with two performers had no missing faces in the
measured intervals and retained all 147 sampled Away cards. The software renderer reported
12.4% and 50.5% rendering lag for the two single-portrait runs. OBS sometimes terminated
abnormally after closing the file with the browser source still active. Switching to an empty
scene after stopping the recording let OBS exit cleanly in three runs.

### Edited take export

Using the same 917-frame INX and local FFmpeg build, a 1080p export took 340.45 seconds
before removing repeated snapshots and 185.80 seconds afterward. These are single runs on
the shared Linux host. MP4 and decoded video and audio hashes matched. A second take with
57 lanes and 32,547 keys previously stopped at frame 54 when the model tilted. After locking
the generated camera, editing one mouth key at frame 285 and reopening the project, all 571
frames and the audio decoded. Both exports of this corrected take also matched byte for byte.

## Performance composition

Use a reviewed portrait with mouth width, rounding, cheek, eye and torso controls. Create a sway
animation that also keys the mouth and one eye closed. In Studio select only its torso lane, load
the saved profile and trigger the cue with a cheek expression over stdio MCP. Confirm the recorded
torso moves both ways while eyes and speech continue, then fade the cue out and reopen the editable
take. Use sustained synthetic vowels, silence and a rising sung phrase, followed by one test with
the virtual camera. Exercise camera and microphone loss independently. Check full-clip playback,
cue replay during a fade, actor isolation and refused actions on the read-only output.

## Hands, outfits and props

Open a generated portrait with both gloves. Check each side and the hand-raise clip after reopening.
Compare the neutral image with a generation without gloves. Check digit travel, finger thickness,
occlusion, alpha, prop projection and ordering in Rust. Run `verify_wardrobe.py` with two instances
of the same file. Send different finger values to each. Exercise outfit switches and a prop
attached to a moving palm, reload the profile and reject an invalid embedded image.
Use `--headed` on X11 with xdotool and a window manager to check the foreground window before
and after OSC, UDP JSON and MCP actions. Verify the output pixels. Exercise an open-palm gesture
with a local camera fixture. Keep real finger accuracy and rapid turns for the hardware session.

## Remote guest checks

Start two independent hosts and browser contexts. Keep their models and recordings in separate
directories. Invite, reply, accept and start sharing. Prove that the guest can move only the
second performer. Compare parameter values and output pixels. Inspect the on-wire application
data for its fixed schema. Reject a different invitation's reply, expired and reused codes,
malformed messages and stale or repeated samples. Pause and resume, interrupt the channel,
revoke from both desks, reconnect with a new invitation and close each host in turn. Confirm no
unsolicited device start, no recording or broadcast and no changes to source files. Use a loopback
TURN relay to confirm the negotiated route. Check that old packets delayed across a connection
interruption cannot restore movement. Keep physical cross-network traversal for the final hardware session.

### Simulated device and guest results

In three runs on Linux, a browser gamepad fixture and local phone and VMC senders drove head,
eye and mouth values. On input loss, the next sampled neutral pose appeared within 0.24 seconds
for the gamepad and 0.73 seconds for the local senders. OSC and key presses alternated Away
and return. A substitute RGB driver sent the 1080p output to a separate FFmpeg process. It decoded
234, 231 and 237 frames and verified that the output went black after the source closed. Selecting
an installed virtual camera in another application still needs an OS driver.

Two Studio hosts recorded the same 22-second interval using different local models. The guest
sent motion only after consent. The host's second model mirrored the head turn, wink and mouth
movement and returned to idle on pause, packet loss and disconnect. In this loopback sample the
host reported signal loss about 424 ms after the interruption. This test does not measure
internet latency. A separate relay-only test verified three connections using a local TURN server.

## Final hardware session

Run these together after emulator validation. Record OS, browser, CPU/GPU, camera resolution, microphone,
avatar and frame time. For each case retain only consented output. Mark unsupported combinations explicitly.

1. Use a webcam under bright and dim lighting. Calibrate, look left/right, wink each eye, nod, leave the frame
   and return. Cover the lens, deny permission, disconnect and reconnect. Check device indicators after Stop.
2. Test quiet speech, loud speech, background noise and mute. Compare mouth timing with simultaneous camera
   tracking. Check latency, jitter, dropouts and a sustained 60-minute run with a private destination.
   Test both 30 and 60 fps targets. Compare the receiver with the local recording at three timestamps.
3. Test supported phone bridge channels, hands, shoulders, a game controller, keyboard and Stream Deck.
   Interrupt the sender and confirm the model recovers without stale gestures.
4. Capture a transparent browser source over white and black in OBS, check chroma key, two avatars and
   a scene change. Verify virtual camera selection in a second application and cleanup after exit.
5. Compare a live performance with a recording on each target OS. Confirm privacy, model integrity and
   absence of unintended persistent storage. Report remaining platform-specific issues separately.
6. Place a guest on a different network. Test direct and relayed connections, swap applications and
   interrupt the network. Check the live program, caller consent, fresh invitations and device release.
