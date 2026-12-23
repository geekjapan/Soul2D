"""Threads that already run and wait for work.

On Windows under load a new thread took up to three seconds to begin, and Thread.start() waits for that. The host then
accepted nobody, or held the lock of a broadcast, until the page gave the broadcast up. Hand work that something waits
for to run() instead. Only the hirer waits for new threads.
"""
import queue
import sys
import threading

SPARE = 12  # Threads that wait for work. A desk uses six connections, a broadcast three threads.
_jobs = queue.SimpleQueue()
_change = threading.Condition()
_idle = 0
_hirer = None


def run(function, *args):
    """Call a function in another thread. Returns an event that is set once it has ended."""
    global _idle, _hirer
    done = threading.Event()
    with _change:
        _idle -= 1
        first, _hirer = _hirer is None, _hirer or threading.Thread(target=_hire, daemon=True)
        _change.notify()
    _jobs.put((function, args, done))
    if first:
        _hirer.start()
    return done


def _hire():
    global _idle
    while True:
        with _change:
            _change.wait_for(lambda: _idle < SPARE)
            _idle += 1
        threading.Thread(target=_work, daemon=True).start()


def _work():
    global _idle
    while True:
        function, args, done = _jobs.get()
        try:
            function(*args)
        except Exception:
            threading.excepthook(threading.ExceptHookArgs((*sys.exc_info(), threading.current_thread())))
        # What it worked on must not live on in a thread that waits.
        function = args = None
        with _change:
            _idle += 1
        done.set()
        done = None
