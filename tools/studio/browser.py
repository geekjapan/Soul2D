"""The managed browser: a private Chromium that performs the desk while no person does."""
from collections import deque
import contextlib
import ctypes
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

from recording import OWN_GROUP

NAMES = ("chrome-headless-shell", "chromium", "chromium-browser", "google-chrome", "google-chrome-stable",
         "microsoft-edge")
FLAGS = ("--remote-debugging-pipe", "--autoplay-policy=no-user-gesture-required", "--no-first-run",
         "--no-default-browser-check", "--disable-extensions", "--disable-sync", "--disable-background-networking",
         "--disable-component-update", "--disable-background-timer-throttling", "--disable-renderer-backgrounding",
         "--disable-backgrounding-occluded-windows", "--window-size=1440,1024")
PREFIX = "soul2d-desk-"
SILENT = 5  # Seconds without a request after which a page counts as gone.
CONTACT = 20  # Seconds a new page has to answer for the first time.
FIRST = 60  # The same for the first browser. Reading the program from a slow disk took up to 23 s.
READY = 6  # Seconds after which a browser that still runs counts as started.
MAX_FAILURES, FAILURE_WINDOW = 5, 600


class BrowserError(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code, self.message = code, message


def installed():
    """Browsers outside PATH, in the order to try them."""
    if sys.platform == "darwin":
        for name in ("Google Chrome", "Chromium", "Microsoft Edge"):
            yield Path("/Applications", name+".app", "Contents/MacOS", name)
        cache = Path.home()/"Library/Caches"
    elif os.name == "nt":
        roots = [Path(os.environ[key]) for key in ("ProgramFiles", "ProgramFiles(x86)", "LocalAppData")
                 if os.environ.get(key)]
        for program in ("Google/Chrome/Application/chrome.exe", "Chromium/Application/chrome.exe",
                        "Microsoft/Edge/Application/msedge.exe"):
            yield from (root/program for root in roots)
        cache = Path(os.environ.get("LocalAppData") or Path.home()/"AppData/Local")
    else:
        cache = Path(os.environ.get("XDG_CACHE_HOME") or Path.home()/".cache")
    folders = cache.glob("ms-playwright/chromium_headless_shell-*")
    for folder in sorted(folders, key=lambda path: int("0"+path.name.rpartition("-")[2]), reverse=True):
        for pattern in ("*/chrome-headless-shell*", "*/headless_shell*"):
            yield from folder.glob(pattern)


def find(path=None):
    chosen = path or os.environ.get("SOUL2D_STUDIO_BROWSER")
    if chosen:
        found = shutil.which(chosen)
        if not found:
            raise BrowserError("browser_missing", "The browser chosen with --browser or SOUL2D_STUDIO_BROWSER is not a "
                               "program.")
        return Path(found)
    for name in NAMES:
        found = shutil.which(name)
        if found:
            return Path(found)
    for candidate in installed():
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return candidate
    raise BrowserError("browser_missing", "Install Chromium or Google Chrome, or name one with --browser or "
                       "SOUL2D_STUDIO_BROWSER. Without one, a person can open the desk.")


def answers(folder):
    """Whether the host that made this profile still runs."""
    page = folder/"desk.html"
    address = re.search(r"127\.0\.0\.1:(\d+)", page.read_text(encoding="utf-8")) if page.is_file() else None
    if not address:
        return time.time() - folder.stat().st_mtime < 60  # Another host may be writing it.
    try:
        # Windows takes about 2 s to refuse a connection to a closed port.
        socket.create_connection(("127.0.0.1", int(address[1])), 6 if os.name == "nt" else 1).close()
    except ConnectionRefusedError:
        return False
    except OSError:
        pass
    return True


def sweep():
    """Remove the profiles of hosts that were killed. Their page has closed itself, or its browser has ended."""
    for folder in Path(tempfile.gettempdir()).glob(PREFIX+"*"):
        with contextlib.suppress(OSError, ValueError):
            mine = os.name == "nt" or folder.lstat().st_uid == os.getuid()
            if mine and folder.is_dir() and not folder.is_symlink() and not answers(folder):
                shutil.rmtree(folder, ignore_errors=True)


class Limits(ctypes.Structure):
    """JOBOBJECT_EXTENDED_LIMIT_INFORMATION of Windows."""
    _fields_ = [("times", ctypes.c_int64*2), ("flags", ctypes.c_uint32), ("working_set", ctypes.c_size_t*2),
                ("processes", ctypes.c_uint32), ("affinity", ctypes.c_size_t), ("priority", ctypes.c_uint32*2),
                ("io", ctypes.c_uint64*6), ("memory", ctypes.c_size_t*4)]


def tie(process):
    """A Windows job that ends this process and its later children when the returned handle closes, so also when the
    host is killed. None if Windows refuses: the page then still closes itself."""
    kernel = ctypes.WinDLL("kernel32")
    kernel.CreateJobObjectW.restype = ctypes.c_void_p
    job = ctypes.c_void_p(kernel.CreateJobObjectW(None, None))
    limits = Limits(flags=0x2000)  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    if (job and kernel.SetInformationJobObject(job, 9, ctypes.byref(limits), ctypes.sizeof(limits)) and
            kernel.AssignProcessToJobObject(job, ctypes.c_void_p(int(process._handle)))):
        return job
    untie(job)


def untie(job):
    if job:
        ctypes.WinDLL("kernel32").CloseHandle(job)


class Browser:
    """One browser process with a profile of its own. It ends when its stdin closes, so also with a killed host. On
    Windows, which has no such pipe, a job does the same."""
    def __init__(self, url, devices=False, sandbox=True, path=None):
        self.url, self.devices, self.sandbox, self.path = url, devices, sandbox, path
        self.process = self.profile = self.job = None

    def command(self, exe, page):
        args = [str(exe), f"--user-data-dir={self.profile}", *FLAGS]
        if os.name == "nt":
            args.remove("--remote-debugging-pipe")
        if "headless-shell" not in exe.name and "headless_shell" not in exe.name:
            args.append("--headless=new")
        if self.devices:
            args.append("--use-fake-ui-for-media-stream")
        if not self.sandbox:
            args.append("--no-sandbox")
        args.append(page.as_uri())
        # The pipe is descriptors 3 and 4. Commands are never sent; its end is what matters.
        return args if os.name == "nt" else ["/bin/sh", "-c", 'exec 3<&0 4>/dev/null; exec "$@"', "x", *args]

    def start(self):
        exe = find(self.path)
        sweep()
        try:
            self.profile = Path(tempfile.mkdtemp(prefix=PREFIX))
            # The address holds the desk token. As an argument every account could read it.
            page = self.profile/"desk.html"
            with os.fdopen(os.open(page, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w", encoding="utf-8") as out:
                out.write(f"<!doctype html><script>location.replace({json.dumps(self.url)})</script>\n")
            self.process = subprocess.Popen(self.command(exe, page), stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                            stderr=subprocess.PIPE, **OWN_GROUP)
        except OSError:
            self.close()
            raise BrowserError("browser_missing", "The browser cannot be started. Check the program and the free space "
                               "in the temporary folder.") from None
        if os.name == "nt":
            self.job = tie(self.process)
        self.log = deque(maxlen=40)
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        with self.process.stderr as stream:
            while line := stream.readline(4096):
                self.log.append(line.decode("utf-8", "replace").strip())

    def alive(self):
        return self.process is not None and self.process.poll() is None

    def error(self):
        """Why the process ended."""
        self.reader.join(1)
        text = "\n".join(self.log)
        if self.sandbox and "sandbox" in text.lower():
            return BrowserError("browser_sandbox", "The browser's sandbox does not start on this system. Allow it with "
                                "an AppArmor profile, or run without it: --browser-no-sandbox, or "
                                "SOUL2D_STUDIO_NO_SANDBOX=1 in the environment. When a Soul2D host starts the Studio, "
                                "as for studio_start, that host needs the variable before it starts itself.")
        return BrowserError("operation_failed", f"The browser ended with status {self.process.returncode}.")

    def close(self):
        if self.process:
            self.process.stdin.close()
            if os.name == "nt":
                self.process.terminate()
            try:
                self.process.wait(3)
            except subprocess.TimeoutExpired:
                if os.name == "nt":
                    self.process.kill()
                else:
                    os.killpg(self.process.pid, signal.SIGKILL)
                self.process.wait()
        untie(self.job)
        if self.profile:
            for _ in range(10):
                shutil.rmtree(self.profile, ignore_errors=True)
                # The browser's helpers can write for a moment longer.
                if not self.profile.exists():
                    break
                time.sleep(.1)
        self.process = self.profile = self.job = None


class Supervisor:
    """Keeps a browser performing while no person does.

    launch() returns a started Browser. owner() gives the kind of page that performs, "headless" or "window", and the
    seconds since its last request, or two None. lost() ends what a dead page was recording and sending.
    event(code, text) tells what happened.
    ready() is called once, when the first browser runs; fatal(error) instead if it does not."""
    def __init__(self, launch, owner, lost, event, ready, fatal):
        self.launch, self.owner, self.lost, self.event = launch, owner, lost, event
        self.ready, self.fatal = ready, fatal
        self.browser = None
        self.failures = deque()
        self.restarts = 0
        self.retry = 0
        self.started = self.answered = False
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.run, daemon=True)

    def run(self):
        while not self.stopped.wait(.1):
            self.step()

    def close(self):
        self.stopped.set()
        if self.thread.is_alive():
            self.thread.join()
        self.end()

    def end(self):
        if self.browser:
            self.browser.close()
            self.browser = None

    def step(self):
        now = time.monotonic()
        owner, age = self.owner()
        # The page of an ended browser can still be the newest owner. It does not speak for the next one.
        if owner and (age > SILENT or self.browser and now-age < self.since):
            owner = None
        if owner == "window":
            self.end()
            self.failures.clear()
            self.retry = 0
            return self.begun()
        if self.browser:
            self.answered |= owner is not None
            if self.browser.alive() and (owner or not self.answered and now-self.since < (CONTACT if self.failures else FIRST)):
                if owner or now-self.since > READY:
                    self.begun()
                return
            self.fail(self.browser.error() if not self.browser.alive() else None, now)
        elif self.retry is not None and now >= self.retry:
            try:
                self.browser = self.launch()
            except BrowserError as error:
                return self.fail(error, now)
            self.since, self.answered = time.monotonic(), False
            if self.failures:
                self.restarts += 1
                self.event("restarted", f"Restart {self.restarts}.")

    def begun(self):
        if not self.started:
            self.started = True
            self.ready()

    def fail(self, error, now):
        self.end()
        if not self.started:
            self.stopped.set()
            return self.fatal(error)
        self.lost()
        self.failures.append(now)
        while now-self.failures[0] > FAILURE_WINDOW:
            self.failures.popleft()
        if len(self.failures) < MAX_FAILURES:
            self.retry = now + 2**(len(self.failures)-1)
        else:
            self.retry = None
            self.event("failed", "The browser failed five times. A person can open the desk.")
