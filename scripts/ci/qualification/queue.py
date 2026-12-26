"""One visible, FIFO build queue across checkouts of the same host user."""
import json
import os
from contextlib import contextmanager
from pathlib import Path
import tempfile
import threading
import time


def capacity():
    try:
        override = int(os.getenv("KRONN_WORKER_MAX_CONCURRENT_BUILDS", "0"))
        if override > 0:
            return override
    except ValueError:
        pass
    return min(2, max(1, (os.cpu_count() or 1) // 4))


def acquire(handle):
    """The OS releases the lock on exit, even if the owner crashed."""
    handle.seek(0)
    if os.name == "nt":
        import msvcrt
        try:
            msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError as error:
            if error.errno != 13:
                raise
            return False
    else:
        import fcntl
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return False
    return True


@contextmanager
def locked(path):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with path.open("a+b") as handle:
        if not acquire(handle):
            raise RuntimeError(f"qualification already running in this checkout ({path})")
        yield


def describe(row):
    since = time.strftime("%Y-%m-%d %H:%M:%S %Z", time.localtime(row["since"]))
    return f"{row['branch']} {row['check']} (PID {row['pid']}, since {since})"


class Queue:
    def __init__(self, directory=None):
        self.validation_slot = threading.Lock()
        self.directory = directory or Path.home() / ".cache/kronn/build-queue"
        self.directory.mkdir(mode=0o700, parents=True, exist_ok=True)

    @contextmanager
    def guard(self):
        with (self.directory / "admission").open("a+b") as handle:
            while not acquire(handle):
                time.sleep(0.05)
            yield

    def active(self):
        """Read under the admission lock. Byte zero belongs to the lease."""
        rows = []
        for path in sorted(self.directory.glob("*.ticket")):
            with path.open("r+b") as handle:
                stale = acquire(handle)
                if not stale:
                    handle.seek(1)
                    rows.append((path, json.load(handle)))
            if stale:
                path.unlink()
        return rows

    def status(self):
        with self.guard():
            return [row for _, row in self.active()]

    @contextmanager
    def slot(self, branch, check, stop=None):
        # A validation can run qualification directly. Its one existing slot
        # admits only one heavy check at a time, even with multiple lanes.
        inherited = os.environ.get("KRONN_VALIDATION_TICKET")
        if inherited:
            with self.validation_slot:
                with self.guard():
                    admitted = any(path.name == inherited and row["state"] == "running"
                                   and row["check"] == "integration validation"
                                   for path, row in self.active())
                if admitted:
                    if stop is not None and stop.is_set():
                        raise RuntimeError("build wait cancelled")
                    yield
                    return
        row = dict(pid=os.getpid(), branch=branch, check=check, limit=capacity(),
                   state="waiting", since=time.time())
        with self.guard():
            ticket = tempfile.NamedTemporaryFile(
                dir=self.directory, prefix=f"{time.time_ns():020d}-",
                suffix=".ticket", delete=False)
            path = Path(ticket.name)
            if not acquire(ticket):
                ticket.close()
                raise RuntimeError("could not lock new build ticket")
            self.write(ticket, row)
        try:
            announced = None
            while True:
                with self.guard():
                    rows = self.active()
                    limit = min(r["limit"] for _, r in rows)
                    running = sum(r["state"] == "running" for _, r in rows)
                    first = next(p for p, r in rows if r["state"] == "waiting")
                    if running < limit and first == path:
                        row.update(state="running", since=time.time())
                        self.write(ticket, row)
                        break
                    holders = ", ".join(describe(r) for _, r in rows if r["state"] == "running")
                    reason = holders or "earlier request has priority"
                    if announced != reason:
                        print(f"WAIT {check} — {running}/{limit} build slots in use, {reason}",
                              flush=True)
                        announced = reason
                if stop is None:
                    time.sleep(0.25)
                elif stop.wait(0.25):
                    raise RuntimeError("build wait cancelled")
            yield
        finally:
            with self.guard():
                ticket.close()
                path.unlink(missing_ok=True)

    @staticmethod
    def write(handle, row):
        handle.seek(1)
        handle.write(json.dumps(row).encode())
        handle.truncate()
        handle.flush()
