"""Sims4Friends in-game script mod (Python 3.7, game stdlib only).

The game imports this package at start-up. Importing must never raise, so
the whole bootstrap is wrapped; problems end up in
<Mods>/Sims4Friends/sims4friends_mod.log.
"""
__version__ = "0.1.0"

try:
    from . import boot as _boot
    _state = _boot.start(__file__, __version__)
except BaseException:   # never let the game see an import error
    _state = "error"
    try:
        from . import log as _log
        _log.exception("Sims4Friends mod: error while loading")
    except BaseException:
        pass
