"""Size-capped log file. Never raises; safe to call from any thread."""
import collections
import os
import threading
import time
import traceback

MAX_BYTES = 8 * 1024 * 1024
LOG_NAME = "sims4friends_mod.log"

_lock = threading.Lock()
_path = None
_max_bytes = MAX_BYTES
_recent = collections.deque(maxlen=200)   # also readable by tests / sims4friends.status


def configure(directory, max_bytes=MAX_BYTES):
    """Write to <directory>/sims4friends_mod.log from now on. None = memory only."""
    global _path, _max_bytes
    with _lock:
        _max_bytes = max_bytes
        _path = os.path.join(directory, LOG_NAME) if directory else None


def path():
    return _path


def recent():
    with _lock:
        return list(_recent)


def _write(level, text):
    try:
        line = "%s [%s] %s" % (time.strftime("%Y-%m-%d %H:%M:%S"), level, text)
        with _lock:
            _recent.append(line)
            if _path is None:
                return
            try:
                if os.path.getsize(_path) > _max_bytes:
                    # keep exactly one old generation
                    old = _path + ".1"
                    if os.path.exists(old):
                        os.remove(old)
                    os.rename(_path, old)
            except OSError:
                pass
            with open(_path, "a", encoding="utf-8", errors="replace") as handle:
                handle.write(line + "\n")
    except Exception:
        pass


def info(text):
    _write("INFO", text)


def warn(text):
    _write("WARN", text)


def error(text):
    _write("ERROR", text)


def exception(text):
    """Logs text plus the current traceback."""
    try:
        detail = traceback.format_exc()
    except Exception:
        detail = "<no traceback>"
    _write("ERROR", "%s\n%s" % (text, detail))


class Throttle(object):
    """Lets a repeating message through at most once per interval."""

    def __init__(self, interval=5.0):
        self._interval = interval
        self._last = {}

    def ok(self, key):
        now = time.time()
        last = self._last.get(key)
        if last is not None and now - last < self._interval:
            return False
        self._last[key] = now
        return True
