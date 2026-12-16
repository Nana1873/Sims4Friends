"""Writes sims4friends_mod/_autoload.pyc: an empty module as Python 3.7 bytecode.

Why: inside a .ts4script the game only auto-imports entries matching
`.+\\.py[co]$` (sims4.importer.utils.module_names_gen). Importing
`sims4friends_mod._autoload` makes Python import the package `sims4friends_mod` first,
whose plain .py sources zipimport can load. The stub is built by hand
because the build machine has no Python 3.7.

Layout (PEP 552, 3.7): magic 3394 + b"\\r\\n", u32 flags=0, u32 mtime=0,
u32 source size=0, then marshal of a code object equal to compiling "".
"""
import os
import struct
import sys


def _short_ascii(text):
    data = text.encode("ascii")
    return b"z" + bytes([len(data)]) + data          # TYPE_SHORT_ASCII


def _bytes(data):
    return b"s" + struct.pack("<i", len(data)) + data  # TYPE_STRING


def build():
    code = bytes([100, 0, 83, 0])        # LOAD_CONST 0 (None); RETURN_VALUE
    body = b"c"                          # TYPE_CODE
    body += struct.pack("<iiiii", 0, 0, 0, 1, 64)   # argcount, kwonly, nlocals, stacksize, flags=NOFREE
    body += _bytes(code)
    body += b")" + bytes([1]) + b"N"     # consts: small tuple (None,)
    body += b")" + bytes([0])            # names
    body += b")" + bytes([0])            # varnames
    body += b")" + bytes([0])            # freevars
    body += b")" + bytes([0])            # cellvars
    body += _short_ascii("sims4friends_mod/_autoload.py")
    body += _short_ascii("<module>")
    body += struct.pack("<i", 1)         # firstlineno
    body += _bytes(b"")                  # lnotab
    header = struct.pack("<H", 3394) + b"\r\n" + struct.pack("<III", 0, 0, 0)
    return header + body


if __name__ == "__main__":
    target = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                          "sims4friends_mod", "_autoload.pyc")
    if len(sys.argv) > 1:
        target = sys.argv[1]
    with open(target, "wb") as handle:
        handle.write(build())
    print(target)
