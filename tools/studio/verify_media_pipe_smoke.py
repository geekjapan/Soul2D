"""Run the Linux inspection pipe against Chromium with generated local fixtures.

With the project's Playwright dependency and its Chromium headless shell installed:
    python3 -I tools/studio/verify_media_pipe_smoke.py
For a separate local Chromium build, add --executable /absolute/path/to/chrome.
This exercises the adapter used by verify_media.py on Linux --embedded --both.
The adapter uses the Playwright driver's internal argument builder so its flags
follow that installation. Re-run this check when updating Playwright.
"""
import argparse
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_media_pipe import Pipe, PipeError, launch


DESK = """<!doctype html><input id=text><button id=output>Open viewer</button>
<button id=face>Start face worker</button><button id=body>Start body worker</button>
<script>
document.querySelector('#output').onclick = () => window.open('viewer.html', '_blank', 'noopener');
for (const group of ['face', 'body']) document.getElementById(group).onclick = () => {
  const worker = new Worker(URL.createObjectURL(new Blob([
    'onmessage = e => { postMessage(e.data); setTimeout(() => { throw Error("fixture"); }, 0); };'
  ], {type:'text/javascript'})));
  worker.onmessage = () => { document.body.dataset.worker = group; };
  worker.postMessage(group);
};
</script>"""
VIEWER = '<!doctype html><canvas id="stage"></canvas>'
EXCEPTION = 'setTimeout(() => { throw Error("fixture"); }, 0)'


def run_scenario(root, chrome, scenario):
    launches = []
    scratch = []
    spawn, batch = subprocess.Popen, Pipe.batch

    def own_process(*args, **kwargs):
        process = spawn(*args, **kwargs)
        if kwargs.get("start_new_session"):
            launches.append(process)
            scratch.append(Path(kwargs["env"]["TMPDIR"]))
        return process

    def verify_commands(self, commands, session, **kwargs):
        if any(method.startswith(("Network.", "Fetch.", "Debugger.")) for method, _ in commands):
            raise AssertionError("Inspection attempted to subscribe to a prohibited domain")
        return batch(self, commands, session, **kwargs)

    expected = {"desk": "Uncaught exception in inspection desk/viewer page",
                "viewer": "Uncaught exception in inspection desk/viewer page",
                "face": "Uncaught exception in inspection worker",
                "body": "Uncaught exception in inspection worker",
                "crash": "Chromium closed its inspection pipe"}
    with tempfile.TemporaryDirectory(dir=root) as profiles, \
            patch("verify_media_pipe.subprocess.Popen", side_effect=own_process), \
            patch.object(Pipe, "batch", verify_commands):
        try:
            with launch([], profiles, executable=chrome) as browser, \
                    browser.new_context({"width": 1440, "height": 1080}) as context:
                dispatch = browser.pipe.event

                def verify_event(message):
                    if message.get("method", "").startswith(("Network.", "Fetch.", "Debugger.")):
                        raise AssertionError("Inspection received an event from a prohibited domain")
                    dispatch(message)

                browser.pipe.event = verify_event
                desk = context.new_page()
                desk.goto((root / "desk.html").as_uri())
                assert desk.evaluate("async()=>await (await fetch('data:text/plain,fixture')).text()") == "fixture"
                desk.fill("#text", "keyboard")
                with desk.expect_popup() as popup:
                    desk.click("#output")
                viewer = popup.value
                viewer.wait_for_selector("#stage")
                desk.bring_to_front()
                if scenario == "normal":
                    viewer.close()
                elif scenario == "crash":
                    launches[0].send_signal(signal.SIGKILL)
                    desk.wait_for_timeout(1000)
                elif scenario in ("face", "body"):
                    desk.click("#" + scenario)
                    desk.wait_for_timeout(1000)
                else:
                    target = desk if scenario == "desk" else viewer
                    target.evaluate(EXCEPTION)
                    target.wait_for_timeout(1000)
        except PipeError as error:
            if str(error) != expected.get(scenario):
                raise
        else:
            if scenario in expected:
                raise AssertionError(f"Inspection accepted {scenario} failure")
        assert len(launches) == 1 and launches[0].returncode is not None, "Chromium was not reaped"
        assert not scratch[0].exists(), "Owned scratch directory was not removed"
        assert not list(Path(profiles).iterdir()), "Owned profile was not removed"
    print(f"{scenario}: passed", flush=True)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--executable", type=Path, help="Use an explicitly selected Chromium")
    parser.add_argument("--scenario", action="append", choices=("normal", "desk", "viewer", "face", "body", "crash"))
    args = parser.parse_args(argv)
    if sys.platform != "linux":
        parser.error("The inspection pipe is Linux-only")
    with tempfile.TemporaryDirectory(prefix="verify-media-pipe-") as folder:
        root = Path(folder)
        (root / "desk.html").write_text(DESK)
        (root / "viewer.html").write_text(VIEWER)
        for scenario in args.scenario or ("normal", "desk", "viewer", "face", "body", "crash"):
            try:
                run_scenario(root, args.executable, scenario)
            except PipeError as error:
                raise SystemExit(f"{scenario}: {error}") from None


if __name__ == "__main__":
    main()
