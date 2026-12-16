import os
import shutil
import sys

# Stray __pycache__ files inside sims4friends_mod would end up in the .ts4script
# (and the game's importer would even try to import them). unittest discovery
# imports the sims4friends_mod package before this one, so clean up after it.
sys.dont_write_bytecode = True
_PKG = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "sims4friends_mod")
for _dirpath, _dirnames, _filenames in os.walk(_PKG):
    if "__pycache__" in _dirnames:
        shutil.rmtree(os.path.join(_dirpath, "__pycache__"), ignore_errors=True)
        _dirnames.remove("__pycache__")
