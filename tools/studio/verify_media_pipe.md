# Linux Studio media inspection

[日本語](verify_media_pipe.ja.md)

On Linux, `verify_media.py --embedded --both` uses a CDP pipe to inspect its own Chromium process. Other modes use their existing Playwright path. The adapter uses the internal Chromium argument builder from Playwright 1.66.0. When updating Playwright, run the lightweight tests and the Chromium smoke test. The smoke fixtures cover two pages, two workers, Chromium termination, and the absence of Network, Fetch, and Debugger subscriptions.

The inspection and sampler honor an inherited ignored SIGHUP, as with `nohup`. Any other SIGHUP and SIGTERM interrupt the check and initiate cleanup.

```sh
python3 -I -m unittest discover -s tools/studio -p 'test_verify_media_*py'
python3 -m playwright install chromium --only-shell
python3 -I tools/studio/verify_media_pipe_smoke.py
python3 -I tools/studio/verify_media_pipe_smoke.py --executable /absolute/path/to/chrome
```

## One-hour memory check

Use Python 3.10 or later and a Linux kernel that exposes `Pss` and `Pss_Anon` in `smaps_rollup`. Use a short, private TMPDIR for Chromium. Set `BIN` to the local Studio binaries, `MODEL` to a model you can use for the test, and `OUTPUT_ROOT` to an existing private directory. Set `INPUTS` to a directory containing `portrait.jpg`, `pose.jpg`, and `right_hands.jpg`, and `ASSETS` to the matching Studio vision assets. Acquire any shared test lock before launching the sampler.

The two candidate runs exercise body tracking and schedule 72 markers each at 512/30 and 384/60. Their JSON and media paths must be new.

```sh
umask 077
measure() {
  revision=$1
  verifier=$2
  size=$3
  fps=$4
  python3 -I tools/studio/verify_media_pss.py --output "$OUTPUT_ROOT/pss-$revision-$size-$fps.json" -- \
    python3 -I "$verifier" --embedded --both --body \
    --inputs "$INPUTS" --assets "$ASSETS" --bin "$BIN" \
    --height 1080 --size "$size" --fps "$fps" --workers 4 --seconds 3600 --markers 72 \
    --output "$OUTPUT_ROOT/media-$revision-$size-$fps" "$MODEL"
}
measure candidate tools/studio/verify_media.py 512 30
measure candidate tools/studio/verify_media.py 384 60
```

For the old Playwright observation path, set `BASELINE` to a new checkout path. Run the sampler from the candidate checkout and point it at the old verifier. Use the same binaries, Playwright and its Chromium build, model, assets, and inputs. Run the four trials serially with the same test lock.

```sh
git worktree add --detach "$BASELINE" 23e7beb9
measure baseline "$BASELINE/tools/studio/verify_media.py" 512 30
measure baseline "$BASELINE/tools/studio/verify_media.py" 384 60
```

The sampler launches one command and follows its Linux process tree. It reads only process metadata and Chromium's proportional set size (PSS) and anonymous PSS, summing each metric over Chromium processes. The output contains numeric samples in MiB, with one sample scheduled every minute from command start, and a verdict. The sampler discards child stdout and stderr. To combine it with another sampler that consumes verify_media stdout, run that sampler and its child command inside this outer command so its regular output files still work.

The provisional gate applies to **both** metrics. Discard minutes 1–5. Calculate the median of each consecutive five-minute window from minutes 6–60. The largest rise from an earlier running minimum to a later window median must be at most **128 MiB**. Fit a least-squares line to minutes 31–60 using actual elapsed minutes. Its slope must be at most **1 MiB/min**. These limits apply to the total of the observed Chromium processes.

Keep the samples from the first five minutes for context. A one-time increase while the old Playwright observation initializes can produce a higher starting level without producing a rising late slope. Compare the startup step, the post-warm-up rise, and the minutes 31–60 slope separately. The baseline can exceed the provisional limits and still be a useful comparison.

The program exits 0 for a passing hour, 1 for a failed child or a limit exceeded, and 2 for incomplete evidence. A missing, late, or shortened sample, disappearing process, PID reuse, or change in the observed Chromium cohort prevents a pass. A cohort is compared at the minute checkpoints using PID and process start time. The result cannot characterize transient processes that both start and exit between checkpoints.

## Forced RTMP disconnect

The ordinary simultaneous recording and broadcast test requires zero reconnects. To exercise a reconnect, run `verify_live.py` separately under the same test lock. It interrupts a loopback RTMP receiver and checks the streams before and after the reconnect. Set `RECONNECT_OUTPUT` to a new output path.

```sh
python3 -I tools/studio/verify_live.py --embedded --bin "$BIN" \
  --height 1080 --size 384 --workers 4 --inputs "$INPUTS" --assets "$ASSETS" \
  --output "$RECONNECT_OUTPUT" "$MODEL"
```
