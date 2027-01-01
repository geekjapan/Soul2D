"""Local process ownership and cancellation for the Linux media checks."""
from contextlib import contextmanager, ExitStack, suppress
import os
import signal
import subprocess
import time


@contextmanager
def interruptions(*, include_sigint=False):
    """Unwind resources once, then restore the invoking process's handlers."""
    pending = None
    delivered = False
    protected = False
    previous = {}

    def check():
        nonlocal delivered
        if pending is not None and not delivered and not protected:
            delivered = True
            raise SystemExit(128 + pending)

    def interrupt(number, _frame):
        nonlocal pending
        if pending is None:
            pending = number
        check()

    @contextmanager
    def protect(manager):
        # Once __enter__ starts, delay cancellation until the resource has
        # either been acquired or its own failed-enter cleanup has finished.
        nonlocal protected
        inherited = protected
        protected = True
        try:
            with ExitStack() as stack:
                value = stack.enter_context(manager)
                try:
                    protected = inherited
                    check()
                    yield value
                finally:
                    protected = True
        finally:
            protected = inherited
        check()

    numbers = (signal.SIGTERM, signal.SIGHUP, signal.SIGINT) if include_sigint else (signal.SIGTERM, signal.SIGHUP)
    try:
        for number in numbers:
            handler = signal.getsignal(number)
            # Preserve nohup's inherited SIGHUP disposition.
            if number == signal.SIGHUP and handler == signal.SIG_IGN:
                continue
            if handler is None:
                raise RuntimeError("Inspection cannot restore the existing native signal handler")
            previous[number] = signal.signal(number, interrupt)
        yield protect
    finally:
        protected = True
        for number, handler in previous.items():
            signal.signal(number, handler)
        protected = False
    check()


@contextmanager
def owned_process(command, *, wait_for_group=False, **kwargs):
    """Use a new group and terminate it on unwinding before reaping its leader."""
    process = subprocess.Popen(command, start_new_session=True, **kwargs)
    try:
        yield process
    finally:
        if process.returncode is None:
            try:
                # WNOWAIT leaves the numeric group ID anchored, even if its
                # leader exited just before its context began unwinding.
                wait = os.WEXITED | os.WNOHANG | os.WNOWAIT
                os.waitid(os.P_PID, process.pid, wait)
            except ChildProcessError:
                pass  # Already reaped. The number is no longer ours to signal.
            else:
                with suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGTERM)
                # The sampler may own a wrapper which exits before verify_media
                # finishes its bounded browser startup and cancellation cleanup.
                deadline = time.monotonic() + (60 if wait_for_group else 5)
                while time.monotonic() < deadline:
                    if not wait_for_group and os.waitid(os.P_PID, process.pid, wait) is not None:
                        break
                    time.sleep(0.05)
                with suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=5)
        if process.stdout is not None:
            process.stdout.close()
