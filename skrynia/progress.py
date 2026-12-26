"""Console progress for long one-off operations (the label migration).

Each step prints a line when it starts and when it ends, with its own and the total elapsed time.
While a single SQLite statement runs, a progress handler prints a heartbeat line so that a long step
is visibly alive and the last line always names the step that is running.
"""

import sys
import time
from contextlib import contextmanager


def _print(msg):
    print(msg, flush=True)


def _seconds(value):
    if value < 60:
        return f"{value:.1f} с"
    minutes, seconds = divmod(int(value), 60)
    if minutes < 60:
        return f"{minutes} хв {seconds:02d} с"
    hours, minutes = divmod(minutes, 60)
    return f"{hours} год {minutes:02d} хв"


class Progress:
    """Numbered steps with timings. ``total`` may be set after creation, once it is known."""

    # SQLite calls the handler after this many virtual machine instructions; the handler itself only
    # compares the clock, so the overhead is negligible.
    HANDLER_OPS = 200_000

    def __init__(self, out=_print, *, total=None, heartbeat=10.0, clock=time.monotonic):
        self.out = out
        self.total = total
        self.heartbeat = heartbeat
        self.clock = clock
        self.started = clock()
        self.number = 0
        self._step_started = None
        self._last_beat = self.started
        self._title = None

    def elapsed(self):
        return self.clock() - self.started

    def note(self, message):
        self.out(f"      {message}")

    @contextmanager
    def step(self, title, con=None):
        self.number += 1
        count = f"{self.number}/{self.total}" if self.total else str(self.number)
        self._title = title
        self._step_started = self._last_beat = self.clock()
        self.out(f"[{count}] {title}…")
        if con is not None:
            con.set_progress_handler(self._beat, self.HANDLER_OPS)
        try:
            yield self
        finally:
            if con is not None:
                con.set_progress_handler(None, 0)
        now = self.clock()
        self.out(f"      готово за {_seconds(now - self._step_started)} (від початку {_seconds(now - self.started)})")

    def _beat(self):
        now = self.clock()
        if now - self._last_beat >= self.heartbeat:
            self._last_beat = now
            self.out(f"      ще триває «{self._title}»: {_seconds(now - self._step_started)}")
        return 0  # a non-zero value would abort the statement

    def count(self, done, total, what):
        """Rate-limited 'done of total' line for loops in Python."""
        now = self.clock()
        if done == total or now - self._last_beat >= self.heartbeat:
            self._last_beat = now
            self.out(f"      {what}: {done} з {total}")


class Silent(Progress):
    """The default for callers that do not report progress (tests, the web page)."""

    def __init__(self):
        super().__init__(lambda _msg: None, heartbeat=float("inf"))

    @contextmanager
    def step(self, title, con=None):
        yield self


SILENT = Silent()


def stdout_ready():
    """Windows consoles may default to a legacy code page; Ukrainian text must not crash the output."""
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(errors="replace", line_buffering=True)
        except (AttributeError, ValueError):
            pass
