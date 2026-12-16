"""Which script mods the game could not load (completely).

The game imports every module of every archive and only logs what fails
(GAME_API 4.2). Python keeps a module in sys.modules only
if its import worked. So whatever is in an archive but not there has failed,
no matter in which order the mods were loaded."""
import os
import sys
import time
import zipfile

from . import log

SUFFIX = ".ts4script"
# Never opened, not even to look inside.
SKIP = ("s4mp",)


def module_of(entry):
    """'pkg/sub.pyc' -> 'pkg.sub'; None for names no import statement can name,
    like the caches some mods pack by mistake ('sub.cpython-37.pyc'): the game
    reports an error for each of them, but nothing is missing."""
    stem, suffix = os.path.splitext(entry.replace("\\", "/"))
    if suffix.lower() not in (".pyc", ".pyo"):
        return None
    parts = stem.split("/")
    if parts[-1] == "__init__":
        parts.pop()
    if not parts or not all(p.isidentifier() for p in parts):
        return None
    return ".".join(parts)


def archives():
    """The script mods the running game has loaded from. It imports by name, so
    Python must have found each archive through sys.path (the cache still knows
    those that were taken out again)."""
    found = {}
    for entry in list(sys.path) + list(sys.path_importer_cache):
        path = str(entry)
        parts = path.lower().replace("\\", "/").split("/")
        if parts[-1].endswith(SUFFIX) and not any(p.startswith(SKIP) for p in parts) and os.path.isfile(path):
            found.setdefault("/".join(parts), path)
    return list(found.values())


class Check:
    def __init__(self):
        self._left = None       # archive name -> modules not loaded at the last look
        self._told = ()

    def failed(self):
        """Names of the archives with modules that did not load, sorted. A
        module that turns up later is taken off the list."""
        try:
            return self._look()
        except Exception:
            if self._left is None:
                log.exception("Script mods could not be checked")
                self._left = {}
            return ()

    def _look(self):
        first = self._left is None
        if first:
            self._left = self._read()
        for name, modules in list(self._left.items()):
            missing = [m for m in modules if m not in sys.modules]
            if missing:
                self._left[name] = missing
            else:
                del self._left[name]
        if first:
            return ()       # the game may still be loading: told only if it stays like this
        failed = tuple(sorted(self._left))
        if failed != self._told:
            self._told = failed
            for name in failed:
                modules = self._left[name]
                log.warn("Script mod %s: %d modules did not load: %s" % (name, len(modules), ", ".join(modules[:10])))
        return failed

    def _read(self):
        began, found, modules = time.perf_counter(), {}, 0
        for path in archives():
            name = os.path.basename(path)
            try:
                with zipfile.ZipFile(path) as archive:
                    names = {module_of(entry) for entry in archive.namelist()} - {None}
            except Exception as exc:
                log.warn("Script mod %s cannot be read: %s" % (name, exc))
                names = {"(%s)" % name}       # the game could not load it either
            modules += len(names)
            found[name] = sorted(names)
        log.info("Script mods: %d archives with %d modules, read in %.0f ms" % (
            len(found), modules, (time.perf_counter() - began) * 1000))
        return found
