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
| 4. Output and integration | Provide OBS browser output, chroma key, optional virtual camera, local external controls, phone tracker relay, events, controller input and two performers. | Separate operator and viewer privileges. Replay local packets and test concurrent views, stage composition and device output with a sink. |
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

## Final hardware session

Run these together after emulator validation. Record OS, browser, CPU/GPU, camera resolution, microphone,
avatar and frame time. For each case retain only consented output. Mark unsupported combinations explicitly.

1. Use a webcam under bright and dim lighting. Calibrate, look left/right, wink each eye, nod, leave the frame
   and return. Cover the lens, deny permission, disconnect and reconnect. Check device indicators after Stop.
2. Test quiet speech, loud speech, background noise and mute. Compare mouth timing with simultaneous camera
   tracking. Check latency, jitter, dropouts and a sustained 30-minute run at 30 and 60 fps targets.
3. Test supported phone bridge channels, hands, shoulders, a game controller, keyboard and Stream Deck.
   Interrupt the sender and confirm the model recovers without stale gestures.
4. Capture a transparent browser source over white and black in OBS, check chroma key, two avatars and
   a scene change. Verify virtual camera selection in a second application and cleanup after exit.
5. Compare a live performance with a recording on each target OS. Confirm privacy, model integrity and
   absence of unintended persistent storage. Report remaining platform-specific issues separately.
