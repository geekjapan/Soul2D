# Authoring capacity measurements

The capacity workflow measures synthetic CMO3 and CAN3 operations in isolated
test processes and in the Linux desktop editor. The results apply to the
specified workloads and hosts. They leave all product limits in place.

## Workloads

Each workload constructs an owned synthetic CAFF file and checks successful
operations and values. The fixtures use generated XML and PNGs; no proprietary
model or texture is required or uploaded.

| Test | Work performed |
| --- | --- |
| `a_pro_size_cmo3_opens_edits_saves_and_reopens` | 2,000 added ArtMeshes, 1,000 added parameters and a 100x100 warp; vertex edit, save and reopened model equality |
| `a_pro_size_cmo3_with_many_textures_and_deformers_opens_edits_saves_and_reopens` | 1,000 added textures/ArtMeshes, 500 warps and 500 rotations; both deformer edits and save/reopen equality. Images are 1x1 and establish object-count capacity only. |
| `a_pro_size_can3_curve_opens_edits_saves_and_reopens` | One 20,000-key curve; key edit, save and reopened model equality |
| `a_pro_size_cmo3_large_textures_render_and_roundtrip` | Four 2048x2048 RGBA textures, 64 MiB decoded pixels; actual rendering with a distinct checked colour in each region, opacity edit, undo/redo, save/reopen, unchanged PNG entries and source bytes |
| `a_pro_size_cmo3_keyed_parameters_and_dense_forms_roundtrip` | 512 meshes with two independent three-key axes each, plus one mesh with three nine-key axes. All 1,027 parameters are sampled together across 5,337 forms; checked interpolated positions/weights, two vertex edits, undo/redo, stale-edit refusal, new-session save/reopen and unchanged image/opaque data. |
| `a_capacity_native_texture_limits_refuse_without_state_changes` | Valid PNGs at 8193x1 and 4097x4096 exercise dimension and decoder-allocation refusal. State/history/source remain unchanged; a normal file still opens and renders afterward. |
| `a_capacity_native_source_limits_preserve_unsaved_edits` | With an unsaved opacity edit, try to open seven over-budget documents and request two oversized renders. Check each refusal, the complete session snapshot, and the original bytes. Render a smaller preview, undo, redo, save a copy and reopen it. |

The last four tests are ignored in the ordinary parallel suite and run explicitly
and sequentially in capacity CI. Large images are decoded during rendering;
opening a file or counting its texture records alone would not prove that work.

## Reusable four-texture fixture

Generate the fixed, owned four-color CMO3 used by the large-texture regression:

```sh
cargo run --locked --offline --manifest-path rust/Cargo.toml --target-dir out/rust \
  --example four-color-cmo3 -- /existing/directory/four-color.cmo3
```

The destination's parent must exist. The producer takes exactly one destination and refuses existing
files, directories and symlinks. A failed write can leave a partial new file. It shares the regression's
XML, four 2048×2048 RGBA textures and CAFF encoder; it adds no product API or configurable limits.
Both desktop workloads below use this fixture.

Rust CI explicitly checks the example and original ignored render/edit/history/save/reopen case on
all three supported platforms. `tools/verify-four-color-fixture.py` independently decodes the actual
CLI output, checks deterministic generation, Unicode paths, argument errors and overwrite refusal,
and emits a JSON receipt. CI uploads that receipt only. Generated CMO3 files and executables are excluded.
Byte identity across platforms requires matching the three receipts' fixture hashes.

## Native preview window correctness

Rust CI also runs `tools/verify-editor-native-preview.py` in a fresh Linux Xvfb display, using
the unchanged fixture produced by the example. It captures the actual production editor window
through the compositor. The six stages separately present the four colors, a camera pan, its return,
an opacity edit, a refused stale edit and Undo. Two matching captures are required per stage;
the edited frame must appear before Undo is requested. Document snapshots bracket the captures.

The unique viewport background anchors the screen coordinates and checks the requested scale1.
At camera zoom12, each triangle has 24-point legs. The predicate checks core colors, absolute
positions, background exclusion and half-coverage triangle extents and row spans, with fixed
allowances for the source's 768-pixel preview cap, linear interpolation and shader dithering.
Its pure selftest exercises phased, rounded and dithered triangles plus blank, swapped, stale,
wrong-scale, square, rectangle and sparse-outline controls on all three supported platforms.
These finite tests are not a proof of every sampling phase. The existing Texture Viewer pixel
thresholds, fixture geometry and product limits are unchanged.

The receipt retains source, fixture, executable and settings hashes, identified MCP traffic,
failed and successful PNG captures, the last accepted Quit and the owned process's natural exit0.
Forced cleanup leaves a failed result. CI uploads JSON, JSONL, logs and PNGs only; the CMO3 and
executables remain excluded. Reproduce after building the GUI and example:

```sh
xvfb-run -a -s '-screen 0 1600x1000x24' \
  python -I tools/verify-editor-native-preview.py \
  --editor ./out/rust/debug/soul2d-editor --example ./out/rust/debug/examples/four-color-cmo3 \
  --out /existing/evidence-directory
```

This witness checks synthetic Linux window correctness. Native preview composites
the four source images on the CPU and presents one preview texture. The capacity
check below measures this same presentation path. Neither check establishes
four independent GPU uploads or behavior on other desktop platforms.

## Desktop capacity check

The Linux leg of the manual workflow measures two operations on the same
four-texture model. Each run starts the production editor with a new settings
directory. Each command goes through the editor's stdio MCP connection.

- **Model editing** pans the camera by 12 pixels, changes one mesh's opacity
  to 0.5, rejects an edit with a stale revision, and undoes the change.
- **Linked animation** attaches a generated CAN3 to the active CMO3 by
  resource GUID. The scene has 20,000 frames at 60 fps. A linear Part opacity
  curve has one key per frame. A separate two-key parameter curve targets
  `ParamTest`. The check seeks to frames 0, 19,999, and 10,000.5. The expected
  Part opacities are 0.5, 1, and 0.75. It then rejects an attachment whose CAFF
  header declares 100,001 entries. The active pose must remain unchanged,
  and a second seek to frame 0 must still work.

The driver alternates the two cases for five rounds. It checks actual X11
pixels at each step with the [preview check](#native-preview-window-correctness)
above. It also checks camera and document state, parameter values, Part
opacity, input hashes, and normal editor exit. Each reported stage needs a
matching screen capture. The separate Rust CI correctness check still requires
two consecutive matching frames.

### Desktop budgets

These are engineering limits for one open model on a Linux x86-64 VM with
four logical CPUs, at least 15 GiB RAM, a 1600×1000 Xvfb screen, and software
OpenGL. The goal is visible feedback within one second for a typical edit
or seek. Each command can take up to three seconds on a busy runner.
Launch initializes the window and preview. Attaching a project parses and
binds the animation before the first seek. The check allows five seconds
for a typical load and up to ten for the slowest. The editor's memory
allowance is one eighth of a nominal 16 GiB runner.

| Measurement | Median of five | Maximum of five |
| --- | ---: | ---: |
| Launch and configure the view, or attach CAN3 and seek to frame 0 | 5 seconds | 10 seconds |
| Each subsequent command, including refusals | 1 second | 3 seconds |
| Peak editor RSS per case | Reported | 2 GiB |

Every stage must meet its own limits. A wrong image, failed operation, forced
shutdown, missing sample, or budget overrun fails the check. The report
retains failures. A budget overrun does not change the file reader's limits.

Wall time starts before launch or command dispatch. It ends when the driver
receives the first matching raw RGB capture. This includes the command reply,
an editor-state read, and X11 capture. The report also gives reply and
capture times separately. Encoding and checking the accepted PNG happen
after the timer stops. Earlier rejected attempts count toward elapsed time.
The timings describe end-to-end checks on a virtual display. They do not
measure mouse input latency, continuous playback frame rate, or a physical GPU.

The driver reads `VmHWM` in `/proc/<editor-pid>/status` after the final frame
and before Quit. This covers the editor since executable startup. It excludes
the Python driver, ImageMagick, the X server, and shutdown. On Linux,
`wait4` can retain a high-water mark inherited from the launcher. Each
run records that separate value after exit.

### Repeat the desktop check

Use Python 3.12, a stable Rust toolchain, Xvfb, xauth, ImageMagick, and the
Linux GUI libraries listed in [the workflow](../.github/workflows/capacity.yml).
Fetch the locked crates once. Choose a new output directory for each run.

```sh
python3 -I tools/test-measure-editor-capacity.py
python3 -I tools/verify-editor-native-preview.py --self-test
./tools/build-rust-core.sh --locked --release --features gui --bin soul2d-editor \
  --example four-color-cmo3 --message-format=json-render-diagnostics > editor-build.jsonl
xvfb-run -a -s '-screen 0 1600x1000x24' python3 -I tools/measure-editor-capacity.py \
  --editor out/rust/release/soul2d-editor --example out/rust/release/examples/four-color-cmo3 \
  --build-receipt editor-build.jsonl --out out/editor-capacity
```

`result.json` records the machine, build, source hashes, limits, per-run
measurements, and summaries. `referenceHardware` requires four logical CPUs
on the VM, all four available to the process, and at least 15 GiB of RAM.
Limiting CPU affinity on a larger VM does not meet this condition.
Each run directory contains the editor log, MCP transcript,
screenshots, image checks, and exit status. CI retains only JSON, JSONL, logs,
and PNGs for 14 days. The generated documents stay local.

## Batch reproduction and evidence

Run the **Authoring capacity** GitHub Actions workflow with `workflow_dispatch`,
or `gh workflow run capacity.yml --repo geekjapan/Soul2D --ref main`.
The matrix is Linux x64, Windows x64 and macOS ARM64. Intel macOS and Win32 are
outside the target set. Heavy measurement is deliberately separate from normal
push CI.

The workflow builds `rust/tests/core.rs` with locked dependencies and the release
profile before measurement. The measurement tool checks the executable's matching
Cargo JSON artifact and requires optimization level 3 without debug assertions.
It launches one exact test in a fresh process, with one test thread, five times.
Cases alternate between rounds. An exit failure, timeout, missing peak counter
or zero selected tests fails the workflow. The measurement self-check verifies
independent child high-water values, a failed exit and a killed timeout.

To repeat the batch on Linux with the locked crates available locally, use
a fresh output directory.

```sh
python3 -I tools/test-measure-authoring-capacity.py
cargo test --locked --offline --release --manifest-path rust/Cargo.toml \
  --target-dir out/rust --test core --no-run --message-format=json-render-diagnostics > core-build.jsonl
exe="$(python3 -I - <<'PY'
import json
with open("core-build.jsonl") as receipt:
    [binary] = [r["executable"] for r in map(json.loads, receipt)
                if r.get("executable") and r["target"]["name"] == "core" and r["profile"]["test"]]
print(binary)
PY
)"
python3 -I tools/measure-authoring-capacity.py --executable "$exe" \
  --build-receipt core-build.jsonl --out out/batch-capacity --repeats 5
```

Artifacts contain raw logs, commands, exit codes, repeated wall times and memory
high-water values, median/min/max, commit and executable/source/lock hashes,
Rust/Cargo versions, runner image, CPU model, logical CPUs, physical RAM and load
average where the OS provides one. The Cargo build receipt is retained separately.
Linux/macOS use `wait4` child resource usage. The Linux driver records its own
peak before each launch. It fails the measurement if the child's peak does
not exceed that value. Windows uses the owned process
handle's `GetProcessMemoryInfo` peak working set. These OS counters differ; do
not rank platforms by treating them as identical memory measurements.

Wall time includes child startup, fixture construction, operations, assertions
and cleanup. Peak memory likewise includes the test host, source construction
and assertion snapshots. Printed phase timings start after construction and
cover only the phases named in each log. Neither is GUI-only or product-only
memory. Compilation, the Python measurement driver and other matrix jobs are
outside the measured child. No speedup, bottleneck or recommended latency claim
is made from these results.

## Standalone Linux measurements on 2026-12-12

The commands above ran at `da0135ac9b6e9542b20388a36907ae8c1d06815c` with
Rust and Cargo 1.95.0, Ubuntu 24.04.5 x86-64, eight logical CPUs on an AMD EPYC
7763 and 62.739 GiB RAM. The Xvfb screen was 1600×1000×24. This was a shared
machine with other builds running. The initial batch load averages were
19.56, 17.08 and 14.00. Treat the times as observations on this host.
It differs from the four-CPU reference runner.

All 35 release test processes passed. The table reports the median and
`[min, max]` of five fresh processes per case, including fixture construction.

| Workload | Elapsed seconds | Peak resident MiB |
| --- | --- | --- |
| 2,000 additional meshes, 1,000 parameters, 100×100 warp | 8.758 [7.789, 10.329] | 384.555 [384.355, 385.070] |
| 1,000 textures and meshes, 500 warps and 500 rotations | 11.671 [10.847, 16.956] | 502.301 [501.980, 502.516] |
| 20,000-key CAN3 curve | 28.039 [22.867, 28.693] | 908.797 [908.434, 909.113] |
| Four 2048×2048 textures | 1.705 [1.448, 2.417] | 91.707 [91.570, 91.781] |
| 1,027 keyed parameters, 5,337 forms | 31.475 [25.711, 40.589] | 600.020 [599.750, 600.418] |
| Texture refusal and recovery | 0.223 [0.187, 0.292] | 75.781 [75.648, 75.863] |
| Seven source and two render refusals with an unsaved edit | 4.143 [3.215, 6.711] | 267.867 [267.738, 267.977] |

The ten fresh editor processes also passed. The edit workload used 218.328
[217.715, 220.512] MiB and playback used 343.988 [343.805, 351.039] MiB.
The following times include the capture that verified the expected pixels.
Each pair gives the median and maximum in seconds for five repetitions.

| Edit operation | Median / max | Playback operation | Median / max |
| --- | --- | --- | --- |
| Open | 1.328 / 1.481 | Open | 1.445 / 1.986 |
| Pan | 0.376 / 0.582 | Attach and seek | 2.048 / 3.344 |
| Opacity | 0.641 / 0.868 | Last frame | 0.363 / 0.472 |
| Refuse stale edit | 0.399 / 0.601 | Intermediate frame | 0.358 / 0.531 |
| Undo | 0.550 / 0.778 | Refuse invalid attachment | 0.267 / 0.483 |
| | | First frame | 0.369 / 0.529 |

The two receipts had no budget failures. Recalculation from individual runs
confirmed all minima, medians and maxima, and all 166 recorded source hashes
matched the measured tree. No vendor editor or third-party model was used.

### Repeat after the preview changes

On the same host and date we repeated both checks at
`eb94252a0907e7015a4ff1cd96f66ef66df48010`. The desktop command was unchanged.
For the batch we added `--features gui` to the release test build and used
`--message-format=json`. The batch started at load averages 12.47, 13.42 and
18.49. The desktop check started at 10.01, 13.81 and 19.57. The host load and
the enabled features differed between runs. Times do not isolate the effect
of a code change.

All 35 batch runs passed. Each cell gives the median and range across five runs.

| Workload | Elapsed seconds | Peak resident MiB |
| --- | --- | --- |
| 2,000 additional meshes, 1,000 parameters, 100×100 warp | 3.590 [2.544, 5.291] | 385.559 [385.383, 385.734] |
| 1,000 textures and meshes, 500 warps and 500 rotations | 4.160 [3.635, 6.732] | 503.145 [502.895, 503.320] |
| 20,000-key CAN3 curve | 9.461 [7.034, 11.670] | 909.418 [901.891, 909.848] |
| Four 2048×2048 textures | 0.709 [0.571, 0.859] | 92.484 [92.352, 92.594] |
| 1,027 keyed parameters, 5,337 forms | 13.361 [8.480, 14.553] | 600.633 [600.445, 600.992] |
| Texture refusal and recovery | 0.103 [0.081, 0.164] | 76.730 [76.637, 77.051] |
| Seven source and two render refusals with an unsaved edit | 2.342 [1.796, 3.250] | 268.781 [268.473, 269.121] |

All ten fresh editors passed the desktop budgets. Peak RSS in MiB was 220.867
[219.508, 222.176] for editing and 408.297 [407.891, 408.410] for playback.
The median playback peak rose by 64.309 MiB. The native preview now retains up
to 64 MiB of decoded textures and mip levels between frames. This workload
includes four 2048×2048 RGBA textures. The process measurement includes other
allocations as well.

| Edit operation | Median / max seconds | Playback operation | Median / max seconds |
| --- | --- | --- | --- |
| Open | 0.386 / 1.113 | Open | 0.363 / 0.458 |
| Pan | 0.128 / 0.393 | Attach and seek | 1.051 / 1.533 |
| Opacity | 0.225 / 0.289 | Last frame | 0.099 / 0.134 |
| Refuse stale edit | 0.091 / 0.318 | Intermediate frame | 0.085 / 0.139 |
| Undo | 0.258 / 0.601 | Refuse invalid attachment | 0.076 / 0.104 |
| | | First frame | 0.095 / 0.099 |

Independent readback checked the 35 test logs, 55 screen capture hashes,
editor exits, both build receipts and their source hashes (eight batch,
177 desktop). The times and memory figures above agree with the individual
samples. The host still differs from the reference runner.

## Linked animation conversion

Run `python3 -I tools/measure-linked-conversion.py` after building the core. The harness
expands the synthetic CAN3 key fixture to one linear key per frame with alternating values,
attaches the repository's physics editor model and exports INX. It reopens each output and
checks every frame number and value. CI repeats the 1,500-key check without a timing threshold.

For a local boundary check add `--check-limit`. Two input keys yielded 200,000 keys
in the conversion preview. Extending the scene by one frame required 200,001 keys.
The export refused, left the session and source bytes unchanged and created no file.

The Linux debug core on 2026-12-12 reused verified bindings and ordered curve keys for the
duration of one conversion. The following times cover the `live2d.convert.inx` request including
writing the INX. Opening files, attaching the model and checking the output are separate.
The baseline is `616c3ce`. CPU time comes from Linux user and system ticks at 0.01 s resolution.

| Keys | Baseline CPU seconds | Updated CPU seconds | Updated wall seconds | Reopened keys checked |
| ---: | ---: | ---: | ---: | ---: |
| 500 | 0.27 | 0.02 | 0.039 | 500 |
| 1,500 | 2.27 | 0.06 | 0.131 | 1,500 |
| 20,000 | unmeasured | 0.68 | 1.349 | 20,000 |

For the two baseline cases the INX SHA-256 matched across builds. These are single-run
measurements for one channel on a small model. See [animated INX](format-conversion-map.md#active-can3-and-its-attached-model--animated-inx)
for a textured model with multiple channels.

Across the selected scenes one conversion allows 100 × 1,024² evaluation steps, 5,000,000
stored sample values and 200,000 emitted keys. Each sampled frame charges the scene count,
parameter count, number of model tracks in that scene and number of model curves on the chosen
resource. A stored column charges the full scene length. Unkeyed parameters need no column.
An explicitly keyed parameter keeps a lane even at its rest value. Flat stretches keep their
endpoints. Two input keys separated by 200,000 frames can require 200,001 output keys.
The limit applies to those emitted keys. The report records
`evaluationSteps`, `sampledValues` and `keyframes` under `animations`. A budget failure stops the
copy before file creation. These limits supplement the model sampling and parser limits.

## Completed measurements on 2026-10-27

[Run 40444207528](https://github.com/geekjapan/Soul2D/actions/runs/40444207528)
at `b0408afd39e547f43d2bf334b9381d4bfdea47f2` completed all six workloads on
all three targets, with five fresh processes per case and target. All 90 processes
passed their assertions. The earlier [75-process run](https://github.com/geekjapan/Soul2D/actions/runs/40439454235)
at `9b689c8` covered the original five workloads; its measurements are separate.

| Runner | CPU / logical CPUs | Physical RAM | Image version |
| --- | --- | --- | --- |
| Linux x64, Ubuntu 24.04 | AMD EPYC 7763 64-Core Processor / 4 | 15.619 GiB | `ubuntu24 / 20261023.334.3` |
| Windows x64, Server 2025 | AMD EPYC 7763 64-Core Processor / 4 | 15.995 GiB | `win25-vs2026 / 20261021.278.1` |
| macOS ARM64, 15.7.9 | Apple M1 (Virtual) / 3 | 7.000 GiB | `macos15 / 20260907.0337.1` |

Each cell below gives the median and `[min, max]` for five runs. MiB means
1,048,576 bytes. Memory is the OS counter described above, including fixture
construction and assertions. These are independent host observations, not a
platform ranking. Startup load averages were 1.000, 1.004 and 0.957 on Linux,
and 3.551, 2.539 and 5.395 on macOS. Windows does not supply this counter.

| Workload | Linux seconds / MiB | Windows seconds / MiB | macOS seconds / MiB |
| --- | --- | --- | --- |
| 2,000 added meshes, 1,000 added parameters, 100x100 warp | 2.031 [2.011, 2.051] / 385.320 [385.133, 385.457] | 3.014 [2.997, 3.569] / 355.383 [355.027, 355.793] | 1.261 [1.162, 1.843] / 408.547 [385.156, 424.172] |
| 1,000 added textures/meshes, 500 warps, 500 rotations | 3.177 [3.157, 3.221] / 502.113 [501.734, 503.102] | 4.587 [4.531, 4.638] / 449.605 [449.254, 449.934] | 2.040 [1.718, 2.746] / 514.203 [507.656, 525.719] |
| CAN3 20,000-key curve | 5.670 [5.594, 5.750] / 910.594 [910.266, 913.012] | 8.230 [8.201, 8.354] / 834.832 [834.762, 835.250] | 3.403 [3.083, 3.774] / 917.141 [896.344, 957.328] |
| Four 2048x2048 RGBA textures | 0.382 [0.382, 0.403] / 91.582 [91.328, 91.598] | 0.517 [0.504, 0.523] / 74.918 [74.805, 75.008] | 0.362 [0.300, 0.378] / 78.297 [77.359, 79.312] |
| 1,027 keyed parameters, 5,337 forms | 7.790 [7.724, 7.855] / 603.473 [601.750, 603.801] | 12.875 [12.808, 12.996] / 559.078 [558.645, 559.691] | 4.993 [4.828, 5.469] / 703.500 [694.297, 723.922] |
| Texture refusal and recovery | 0.041 [0.041, 0.041] / 75.578 [75.250, 75.738] | 0.049 [0.046, 0.062] / 72.645 [72.613, 72.656] | 0.067 [0.050, 0.164] / 74.500 [73.609, 74.859] |

All targets used Rust/Cargo 1.99.1. Independent artifact readback checked all
logs, exact test commands, summary arithmetic, source/lock hashes against the
pinned commit and optimized Cargo receipts. Each job log also confirms the
child-memory/failure/timeout self-check ran. The executable SHA-256 is recorded,
but executable bytes are not retained for independent hash recomputation.
Raw workflow artifacts expire after 14 days. No absolute wall-time or RSS
acceptance threshold was chosen from these observations.

## Defensive boundaries

| Boundary | Current behavior and coverage |
| --- | --- |
| CAFF input | 256 MiB maximum input; `CaffDocument::parse` refuses larger input before decoding |
| CAFF entries | At most 100,000; count/range/duplicate/truncation tests in `caff::tests` |
| Expanded XML | At most 64 MiB; ZIP size/inflate/CRC checks in `caff::tests` |
| XML nodes | CMO3 authoring 1,000,000; CAN3 2,000,000. This is a parser-node budget, not object count. |
| Projected scalar/text data | 5,000,000 scalar budget and 64 MiB copied-text budget; injected small-limit and shared-alias charging tests |
| Native PNG decoder | At most 8192 per edge and 64 MiB decoder allocation; explicit valid-PNG refusals above |
| Renderer | 16x1024x1024 pixels per texture/output, 100x1024x1024 raster work and 640 MiB accounted active memory |

Renderer accounting is not a whole-process RSS cap. Native preprocessing, CAFF
payloads, XML, document/history JSON and other allocations are outside it.
An OS OOM termination is a failure, not graceful refusal or a supported boundary.
The capacity workflow retains failure logs instead of labelling such cases PASS.

The source refusal test exercises a 256 MiB plus one byte input, a header
with 100,001 entries, 64 MiB plus one byte of expanded XML, and separate CMO3
and CAN3 node overruns. It also tries 5,000,002 position scalars and two
references to the same 32 MiB plus one byte name. Copied text is charged
per use even when the XML stores it once.

The edited model has two nested Parts with offscreen drawing. A 4097×4096
render exceeds the output pixel limit. At 4096×4096, the output meets that
limit, but the 256 MiB canvas and two 272 MiB layers would need 800 MiB.
The renderer refuses the second layer under the 640 MiB budget. Neither
refusal writes a PNG. The next 32×32 render must show half the original
alpha, within one byte of rounding after doubling each pixel's alpha.

## Scope

Passing sizes establish a tested range. Other layouts, combinations of
limits, and larger documents may fail earlier. A single dense CAN3 curve
does not exercise many simultaneous animation tracks. The desktop workloads
test a small set of visible triangles and deliberately stress texture
decoding and long-curve sampling. Compare desktop receipts only with the
same workload, hardware, and display settings. The [vendor comparison
contract](vendor-comparison-contract.md) is separate. These measurements
make no claim about Cubism Editor or proprietary models.
