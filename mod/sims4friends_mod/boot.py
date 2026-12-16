"""Start-up of the mod inside the game. Called once from __init__."""
import os
import sys

from . import gamehooks
from . import log

KILL_SWITCH = "sims4friends.off"
_ARCHIVE_SUFFIXES = (".ts4script", ".zip")


def base_dir(module_file):
    """Folder that holds sims4friends.ts4script (and sims4friends.json, sims4friends.off, the log).

    Inside the game __file__ looks like
    <Mods>/Sims4Friends/sims4friends.ts4script/sims4friends_mod/__init__.py(c); for a loose
    folder it is <root>/sims4friends_mod/__init__.py."""
    path = os.path.abspath(module_file)
    probe = path
    while True:
        parent = os.path.dirname(probe)
        if parent == probe:
            break
        if probe.lower().endswith(_ARCHIVE_SUFFIXES):
            return parent
        probe = parent
    return os.path.dirname(os.path.dirname(path))


def start(module_file, version):
    """Never raises. Returns a short state string (for tests and the log)."""
    try:
        return _start(module_file, version)
    except BaseException:
        log.exception("The Sims4Friends mod could not be started")
        return "error"


def _start(module_file, version):
    if not gamehooks.game_present():
        # Not inside the game (unit tests, tools): do nothing at all.
        return "no-game"
    st = gamehooks.state()
    if st.get("runtime") is not None:
        return "already"
    directory = base_dir(module_file)
    log.configure(directory)
    log.info("Sims4Friends mod %s starts (Python %s)" % (version, sys.version.split()[0]))
    if os.path.exists(os.path.join(directory, KILL_SWITCH)):
        log.warn("File %s found: the mod is switched off, no hooks are set." % KILL_SWITCH)
        return "off"
    problem = gamehooks.install_hooks()
    if problem:
        # e.g. after a game patch: say so and leave the game alone
        log.error(problem)
        return "incompatible"
    from . import link as link_module
    from . import runtime as runtime_module
    link = link_module.Link(directory, version)
    runtime = runtime_module.Runtime(link, version=version, base_dir=directory)
    st["runtime"] = runtime
    st["link"] = link
    runtime.attach()
    try:
        gamehooks.register_console_commands(runtime.console_commands())
    except Exception:
        log.exception("Console commands could not be registered")
    link.start()
    log.info("Hooks set, waiting for the launcher.")
    return "started"
