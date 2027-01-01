"""Private Chromium pipe for the Linux embedded record-and-broadcast check."""
from contextlib import contextmanager, suppress
from importlib.resources import files
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import tempfile
import time
from types import SimpleNamespace


LIMIT = 8 * 1024 * 1024
TIMEOUT = 30
PAGE_FILTER = [{"type": "page"}, {"exclude": True}]
WORKER_FILTER = [{"type": "worker"}, {"exclude": True}]


class PipeError(RuntimeError):
    pass


def launch_settings(profile, media, executable=None):
    # Ask the installed driver for the exact defaults of chromium.launch(args=media).
    # Only compute its command line. No Playwright browser session is created.
    if os.getenv("PWDEBUG") not in (None, "", "0", "false", "console") or os.getenv("SELENIUM_REMOTE_URL"):
        raise PipeError("Inspection requires local headless Playwright launch settings")
    if executable is not None:
        executable = Path(executable)
        if not executable.is_absolute() or not executable.is_file() or not os.access(executable, os.X_OK):
            raise PipeError("Inspection executable must be an absolute path to an executable file")
    script = """
    const fs = require('node:fs'), path = require('node:path');
    const lib = process.argv[1];
    const bundle = path.join(lib, 'coreBundle.js');
    const {server, registry} = fs.existsSync(bundle) ? require(bundle) :
      {server: require(path.join(lib, 'server'))};
    const [profile, args, explicit] = JSON.parse(fs.readFileSync(0, 'utf8'));
    const chromium = server.createPlaywright({sdkLanguage: 'python'}).chromium;
    const options = {headless: true, chromiumSandbox: false, args, executablePath: explicit ?? undefined};
    (async () => {
      const selected = explicit ?? (registry ?? require(path.join(lib, 'server/registry')))
        .registry.findExecutable(chromium.getExecutableName(options)).executablePathOrDie('python');
      const flags = await chromium.defaultArgs(options, false, profile);
      process.stdout.write(JSON.stringify([selected, ...flags]));
    })().catch(() => { process.exitCode = 1; });
    """
    try:
        driver = files("playwright").joinpath("driver")
        node = os.getenv("PLAYWRIGHT_NODEJS_PATH") or str(driver.joinpath("node"))
        lib = str(driver.joinpath("package", "lib"))
        explicit = str(executable) if executable is not None else None
        result = subprocess.run([node, "-e", script, lib], input=json.dumps([profile, media, explicit]),
                                text=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                timeout=10, check=True)
        settings = json.loads(result.stdout)
        selected, *flags = settings
    except (ImportError, OSError, subprocess.SubprocessError, ValueError, TypeError):
        raise PipeError("Could not resolve the installed Playwright Chromium launch settings") from None
    required = (f"--user-data-dir={profile}", "--remote-debugging-pipe", "--no-startup-window")
    if (not isinstance(settings, list) or not all(isinstance(value, str) for value in settings)
            or not Path(selected).is_absolute() or (explicit is not None and selected != explicit)
            or tuple(flags[-3:]) != required or not all(flags.count(flag) == 1 for flag in required)
            or not {"--headless", "--no-sandbox"}.issubset(flags)
            or any(flag.partition("=")[0] == "--remote-debugging-port" for flag in flags)):
        raise PipeError("Unexpected Playwright Chromium launch settings")
    return settings


class Pipe:
    """Synchronous CDP with one bounded receive buffer and responses for active calls only."""

    def __init__(self, incoming, outgoing):
        self.incoming, self.outgoing = incoming, outgoing
        os.set_blocking(incoming, False)
        os.set_blocking(outgoing, False)
        self.buffer = bytearray()
        self.pending = {}
        self.serial = 0
        self.event = lambda message: None
        self.deadline = float("inf")

    def ready(self, deadline, *, write=False):
        remaining = min(deadline, self.deadline) - time.monotonic()
        if remaining <= 0:
            return False
        reads, writes, _ = select.select([] if write else [self.incoming],
                                         [self.outgoing] if write else [], [], remaining)
        return bool(reads or writes)

    def pump(self, deadline):
        while (end := self.buffer.find(0)) < 0:
            if time.monotonic() >= min(deadline, self.deadline) or not self.ready(deadline):
                return False
            capacity = LIMIT - len(self.buffer)
            if not capacity:
                raise PipeError("Chromium pipe frame exceeded its limit")
            chunk = os.read(self.incoming, min(65536, capacity))
            if not chunk:
                raise PipeError("Chromium closed its inspection pipe")
            self.buffer.extend(chunk)
        if time.monotonic() >= min(deadline, self.deadline):
            return False
        try:
            message = json.loads(self.buffer[:end])
        except ValueError:
            raise PipeError("Invalid Chromium pipe frame") from None
        del self.buffer[:end + 1]
        if not isinstance(message, dict):
            raise PipeError("Invalid Chromium pipe message")
        if "id" not in message:
            self.event(message)
        elif message["id"] in self.pending and self.pending[message["id"]] is None:
            self.pending[message["id"]] = message
        return True

    def call(self, method, params=None, session=None, *, timeout=TIMEOUT):
        return self.batch([(method, params or {})], session, timeout=timeout)[0]

    def batch(self, commands, session, *, timeout=TIMEOUT):
        if len(self.pending) + len(commands) > 32:
            raise PipeError("Too many nested Chromium commands")
        previous = self.deadline
        self.deadline = min(previous, time.monotonic() + timeout)
        sent = []
        try:
            for method, params in commands:
                self.serial += 1
                key = self.serial
                command = dict(id=key, method=method, params=params)
                if session:
                    command["sessionId"] = session
                data = memoryview(json.dumps(command).encode() + b"\0")
                if len(data) > LIMIT:
                    raise PipeError("Chromium pipe command exceeded its limit")
                self.pending[key] = None
                sent.append((key, method))
                while data:
                    if not self.ready(self.deadline, write=True):
                        raise PipeError(f"Chromium pipe write timed out ({method})")
                    data = data[os.write(self.outgoing, data):]
            results = []
            for key, method in sent:
                while self.pending[key] is None:
                    if not self.pump(self.deadline):
                        raise PipeError(f"Chromium pipe response timed out ({method})")
                response = self.pending[key]
                if "error" in response or response.get("sessionId") != session:
                    raise PipeError(f"Chromium command failed ({method})")
                results.append(response.get("result", {}))
            return results
        except OSError:
            raise PipeError("Chromium inspection pipe I/O failed") from None
        finally:
            for key, _ in sent:
                del self.pending[key]
            self.deadline = previous

    def wait(self, condition, timeout, label):
        deadline = time.monotonic() + timeout
        while not (value := condition()):
            if not self.pump(deadline):
                raise PipeError(f"Chromium timed out ({label})")
        return value


@contextmanager
def launch(media, folder, *, executable=None):
    # Chrome can leave Unix socket directories in TMPDIR after a crash.
    # Keep this launch's short scratch path separate from its user profile.
    with tempfile.TemporaryDirectory(prefix="c-") as scratch, \
            tempfile.TemporaryDirectory(prefix="inspect-chromium-", dir=folder) as profile:
        cmd = launch_settings(profile, media, executable)
        # Chromium reads fd 3 and writes fd 4. The shell only remaps owned pipes.
        shell = ["sh", "-c", 'exec 3<&0 4>&1 0</dev/null 1>/dev/null; exec "$@"', "inspect-chromium"]
        with subprocess.Popen(shell + cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, start_new_session=True,
                              env=dict(os.environ, TMPDIR=scratch)) as process:
            pipe = Pipe(process.stdout.fileno(), process.stdin.fileno())
            closed = False
            try:
                pipe.call("Browser.getVersion")
                yield Browser(pipe)
                pipe.call("Browser.close", timeout=5)
                # Leave the leader unreaped until its exit status is known so the
                # group can still be signaled if Chrome died with children alive.
                deadline = time.monotonic() + 5
                while (status := os.waitid(os.P_PID, process.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT)) is None:
                    if time.monotonic() >= deadline:
                        raise PipeError("Inspection Chromium did not exit")
                    time.sleep(0.05)
                if status.si_code != os.CLD_EXITED or status.si_status != 0:
                    raise PipeError("Inspection Chromium exited abnormally")
                if process.wait(timeout=5) != 0:
                    raise PipeError("Inspection Chromium exited abnormally")
                closed = True
            finally:
                if not closed:
                    # The process group was created for this launch and contains its children.
                    with suppress(ProcessLookupError):
                        os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=5)


class Browser:
    def __init__(self, pipe):
        self.pipe = pipe

    @contextmanager
    def new_context(self, viewport):
        pipe = self.pipe
        context = Context(pipe, viewport)
        pipe.event = context.event
        try:
            pipe.call("Target.setAutoAttach", auto_attach(PAGE_FILTER))
            yield context
            context.disposing = True
            pipe.call("Target.disposeBrowserContext", {"browserContextId": context.id})
            pipe.call("Browser.getVersion")  # Drain exception events queued during shutdown.
        finally:
            pipe.event = lambda message: None


def auto_attach(target_filter):
    return dict(autoAttach=True, waitForDebuggerOnStart=True, flatten=True, filter=target_filter)


class Context:
    def __init__(self, pipe, viewport):
        self.pipe, self.viewport = pipe, viewport
        self.id = pipe.call("Target.createBrowserContext", {"disposeOnDetach": True})["browserContextId"]
        self.sessions = {}
        self.arm = None
        self.callback = None
        self.disposing = False

    def on(self, event, callback):
        assert event == "weberror"
        self.callback = callback

    def event(self, message):
        method = message.get("method")
        session = message.get("sessionId")
        params = message.get("params", {})
        page = self.sessions.get(session)
        if method == "Target.attachedToTarget":
            self.attach(params, page)
        elif method == "Target.detachedFromTarget":
            detached = self.sessions.pop(params["sessionId"], None)
            if detached and detached.kind != "worker" and not (detached.closing or self.disposing):
                raise PipeError("Inspection page detached unexpectedly")
        elif method == "Runtime.exceptionThrown" and page:
            error = "Uncaught exception in inspection " + page.kind
            if self.callback:
                self.callback(SimpleNamespace(error=error))
            raise PipeError(error)
        elif method == "Inspector.targetCrashed" and page:
            raise PipeError("Inspection target crashed")
        elif method == "Page.lifecycleEvent" and page and params["name"] == "load" and params["frameId"] == page.id:
            page.loaded = params["loaderId"]
        elif method == "Page.windowOpen" and self.arm and page is self.arm.opener:
            if params.get("userGesture"):
                self.arm.url = params["url"]

    def attach(self, params, parent):
        info, session = params["targetInfo"], params["sessionId"]
        kind = info["type"]
        if kind == "page" and info.get("browserContextId") == self.id:
            name = "desk/viewer page"
            if self.arm:
                if self.arm.candidate:
                    raise PipeError("Multiple inspection popup candidates")
                self.arm.candidate = session
        elif kind == "worker" and parent:
            name = "worker"
        else:
            self.pipe.call("Runtime.runIfWaitingForDebugger", session=session)
            return
        if len(self.sessions) >= 16:
            raise PipeError("Too many inspection targets")
        target = Page(self, session, info, name)
        self.sessions[session] = target
        commands = [("Runtime.enable", {}), ("Target.setAutoAttach", auto_attach(WORKER_FILTER))]
        if kind == "page":
            commands = [("Page.enable", {}), ("Page.setLifecycleEventsEnabled", {"enabled": True}), *commands,
                        ("Emulation.setFocusEmulationEnabled", {"enabled": True}),
                        ("Emulation.setDeviceMetricsOverride", dict(
                            self.viewport, deviceScaleFactor=1, mobile=False, screenWidth=self.viewport["width"],
                            screenHeight=self.viewport["height"],
                            screenOrientation={"angle": 0, "type": "landscapePrimary"}))]
        # Enable exception events before resuming the paused target. Some renderer
        # commands only respond after the resume has been sent.
        commands.append(("Runtime.runIfWaitingForDebugger", {}))
        self.pipe.batch(commands, session)

    def new_page(self):
        result = self.pipe.call("Target.createTarget", {"url": "about:blank", "browserContextId": self.id})
        target = result["targetId"]
        return self.pipe.wait(lambda: next((p for p in self.sessions.values() if p.id == target), None),
                              TIMEOUT, "new page")


class Page:
    def __init__(self, context, session, info, kind):
        self.context, self.session, self.id = context, session, info["targetId"]
        self.opener, self.kind = info.get("openerId"), kind
        self.loaded = None
        self.closing = False

    def call(self, method, **params):
        return self.context.pipe.call(method, params, self.session)

    def evaluate(self, expression, arg=None):
        script = ("(() => { const value = (" + expression + "\n); return typeof value === 'function' "
                  "? value(" + json.dumps(arg) + ") : value; })()")
        result = self.context.pipe.call("Runtime.evaluate",
            dict(expression=script, returnByValue=True, awaitPromise=True, userGesture=True),
            self.session, timeout=75)  # The shared capture evaluates windows of up to 60 seconds.
        if "exceptionDetails" in result:
            raise PipeError("Inspection page evaluation failed")
        return result["result"].get("value")

    def add_init_script(self, source):
        self.call("Page.addScriptToEvaluateOnNewDocument", source=source)

    def goto(self, url):
        result = self.call("Page.navigate", url=url)
        if result.get("errorText") or not result.get("loaderId"):
            raise PipeError("Inspection navigation failed")
        self.context.pipe.wait(lambda: self.loaded == result["loaderId"], TIMEOUT, "page load")

    def wait_until(self, condition, label, timeout=TIMEOUT):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if value := condition():
                return value
            self.wait_for_timeout(50)
        raise PipeError(f"Chromium timed out ({label})")

    def wait_for_timeout(self, milliseconds):
        pipe = self.context.pipe
        deadline = time.monotonic() + milliseconds / 1000
        while pipe.pump(deadline):
            pass

    def current_url(self):
        frame = self.call("Page.getFrameTree")["frameTree"]["frame"]
        return frame["url"] + frame.get("urlFragment", "")

    def wait_for_url(self, url, timeout):
        self.wait_until(lambda: self.current_url() == url, "navigation", timeout / 1000)

    @contextmanager
    def expect_popup(self):
        ctx = self.context
        arm = SimpleNamespace(opener=self, candidate=None, url=None, value=None)
        ctx.arm = arm
        try:
            yield arm
            def popup():
                page = ctx.sessions.get(arm.candidate)
                if page and arm.url and page.opener in (self.id, None) and page.current_url() == arm.url:
                    return page
            # noopener links may omit openerId. Require the initiating page's user-gesture
            # windowOpen event and a fresh target in the owned context at that exact URL.
            arm.value = self.wait_until(popup, "desk popup")
        finally:
            ctx.arm = None

    def bring_to_front(self):
        self.call("Page.bringToFront")

    def close(self):
        self.call("Page.getFrameTree")
        self.closing = True
        result = self.context.pipe.call("Target.closeTarget", {"targetId": self.id})
        if not result.get("success"):
            raise PipeError("Could not close inspection page")

    def element(self, selector, body, *args):
        function = "([selector,...args])=>{const el=document.querySelector(selector); return el ? (" + body + ") : null}"
        return self.evaluate(function, [selector, *args])

    def wait_for_selector(self, selector):
        self.wait_until(lambda: self.element(selector, "!!el.getClientRects().length && "
                                              "getComputedStyle(el).visibility === 'visible'"), "visible element")

    def click(self, selector):
        point = self.wait_until(lambda: self.element(selector, """(()=>{
            if (el.matches(':disabled') || !el.getClientRects().length) return null;
            el.scrollIntoView({block:'center', inline:'center'});
            const r=el.getBoundingClientRect(), x=r.x+r.width/2, y=r.y+r.height/2;
            return el.contains(document.elementFromPoint(x,y)) ? {x,y} : null;
        })()"""), "clickable element")
        for event in ("mouseMoved", "mousePressed", "mouseReleased"):
            self.call("Input.dispatchMouseEvent", type=event, **point, button="none" if event == "mouseMoved" else "left",
                      clickCount=0 if event == "mouseMoved" else 1)

    def check(self, selector):
        if not self.element(selector, "el.checked"):
            self.click(selector)
            if not self.element(selector, "el.checked"):
                raise PipeError("Inspection click did not check the control")

    def select_option(self, selector, value):
        self.wait_until(lambda: self.element(selector, """(()=>{
            if (el.disabled || !Array.from(el.options).some(o=>o.value===args[0])) return false;
            el.value=args[0];
            el.dispatchEvent(new Event('input',{bubbles:true,composed:true}));
            el.dispatchEvent(new Event('change',{bubbles:true}));
            return true;
        })()""", value), "select option")

    def fill(self, selector, value):
        self.wait_until(lambda: self.element(selector, """(()=>{
            if (el.disabled || el.readOnly) return false;
            el.focus();
            return document.activeElement===el;
        })()"""), "editable element")
        for event in ("rawKeyDown", "keyUp"):
            self.call("Input.dispatchKeyEvent", type=event, modifiers=2, key="a", code="KeyA",
                      windowsVirtualKeyCode=65)
        self.call("Input.insertText", text=value)
        if self.input_value(selector) != value:
            raise PipeError("Inspection text input did not update the control")

    def input_value(self, selector):
        return self.element(selector, "el.value")

    def is_disabled(self, selector):
        return self.element(selector, "el.matches(':disabled')") is True

    def is_enabled(self, selector):
        return self.element(selector, "!el.matches(':disabled')") is True

    def inner_text(self, selector):
        return self.element(selector, "el.innerText")

    def get_attribute(self, selector, name):
        return self.element(selector, "el.getAttribute(args[0])", name)
