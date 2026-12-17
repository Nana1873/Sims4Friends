"""The pictures of photos (GAME_API 8.1).

A photo in the game is an object plus the number of a picture. The picture
itself, a JPEG, lies only in the program of whoever took it. So the mod of the
photographer reads it there and sends it ahead of the command that makes the
object; everybody else puts it into their own program before the object comes
(a picture that comes later is not shown any more). When the host saves, the
game takes the picture into the save like one of its own.

The game numbers pictures one after the other, so two PCs give the same number
to different pictures. A shared picture gets a number made from its content
instead: the same everywhere, and nobody can replace somebody else's picture.

The two places in the program are searched by the shape of the code, like in
native.py. If they are not found, photos stay as they are without the mod.
"""
import hashlib
import re
import struct

from . import log
from . import native

COMMAND = "photography.get_photo_list"
TYPE, GROUP = 0xE88DB35F, 0x800000
MAX_BYTES = 1024 * 1024         # seen: 15 to 91 KB
MAX_SIDE = 4096                 # seen: 512
SHAPE = 31 << 59                # these bits of a number say which way round the picture is

# Puts a filter on a picture: opens, reads and writes one. So it shows how all three are done.
_FILTER = re.compile(b"\x81\x7a\x08\x5f\xb3\x8d\xe8\x0f\x85.{4}\x3d\x00\x00\x80\x00\x0f\x84.{4}"
                     b"\x48\x8b\x49\x20\x48\x85\xc9\x0f\x84", re.DOTALL)
_STEPS = re.compile(b"\xff\x50\x68.{1,96}\xff\x50\x68.{1,96}\xff\x50\x30.{1,32}\xff\x52\x38.{1,32}\x4c\x8b\x49\x50"
                    b".{1,32}\x48\x8b\x41\x60.{1,96}\x48\x8b\x4f\x20\xe8(.{4}).{1,32}\xff\x50\x40.{1,96}\xff\x50\x10",
                    re.DOTALL)
# store = get_store(); if (store) filter(store, &key)
_USE = re.compile(b"\xe8(.{4})\x48\x85\xc0\x74.\x48\x8d\x55.\x48\x8b\xc8\xe8(.{4})", re.DOTALL)


class PhotoError(Exception):
    """Not a picture a photo of the game can have."""


def check(data):
    """Raises PhotoError unless `data` is a whole JPEG of a sensible size: it
    comes from another PC and goes into the program's own decoder."""
    if not 4 < len(data) <= MAX_BYTES:
        raise PhotoError("%d bytes" % len(data))
    if data[:2] != b"\xff\xd8" or data[-2:] != b"\xff\xd9":
        raise PhotoError("no JPEG")
    at, sized = 2, False
    while at + 4 <= len(data):
        mark, kind, length = struct.unpack_from(">BBH", data, at)
        if mark != 0xFF or kind < 0xC0 or 0xD0 <= kind <= 0xD9 or length < 2 or at + 2 + length > len(data):
            raise PhotoError("damaged JPEG")
        if 0xC0 <= kind <= 0xCF and kind not in (0xC4, 0xC8, 0xCC):
            if sized or length < 8 or kind > 0xC2:
                raise PhotoError("unusual JPEG")
            height, width = struct.unpack_from(">HH", data, at + 5)
            if not (0 < height <= MAX_SIDE and 0 < width <= MAX_SIDE):
                raise PhotoError("%d x %d pixels" % (width, height))
            sized = True
        at += 2 + length
        if kind == 0xDA:                # from here on the picture itself
            if not sized:
                break
            return
    raise PhotoError("damaged JPEG")


def number_for(data, number):
    """The number `data` is shared under; `number` is the one the game gave it."""
    return (number & SHAPE) | (int.from_bytes(hashlib.sha256(data).digest()[:6], "little") or 1)


class Store(native.Memory):
    """The pictures in the running program."""

    def __init__(self):
        super(Store, self).__init__()
        prototype, pointer, dword, boolean = self._types
        place, self._write_at = self._find()
        self._place = place             # where the program keeps the address of its store
        self._open = prototype(boolean, pointer, pointer, pointer, dword, dword, dword, pointer)
        self._ask = prototype(pointer, pointer)
        self._seek = prototype(boolean, pointer, pointer, dword)
        self._fetch = prototype(pointer, pointer, pointer, pointer)
        self._write = prototype(boolean, pointer, pointer, pointer, pointer, pointer, dword)

    def _find(self):
        code = self._parts()[0]
        place, write = find(self._memory(*code))
        return code[0] + place, code[0] + write

    def _number(self, address):
        return struct.unpack("<Q", self._memory(address, 8).raw)[0]

    def _database(self):
        store = self._number(self._place)
        database = store and self._number(store + 0x20)
        if not database:
            raise native.NativeError("the program has no pictures yet")
        return database

    def _method(self, thing, offset, form):
        return form(self._number(self._number(thing) + offset))

    def _key(self, number):
        return self._buffer(struct.pack("<QII", number, TYPE, GROUP))

    def read(self, number):
        """The picture, or None if there is none of that number."""
        database, key, found = self._database(), self._key(number), self._buffer(b"")
        if not self._method(database, 0x68, self._open)(
                database, self._address(key), self._address(found), 1, 6, 1, None):
            return None
        entry = self._number(self._address(found))
        if not entry:
            return None
        try:
            stream = self._method(entry, 0x30, self._ask)(entry)
            if not stream:
                return None
            try:
                size = self._method(stream, 0x38, self._ask)(stream) or 0
                if not 0 < size <= MAX_BYTES:
                    return None
                self._method(stream, 0x50, self._seek)(stream, None, 0)
                data = self._buffer(b"\0" * size)
                if self._method(stream, 0x60, self._fetch)(stream, self._address(data), size) != size:
                    return None
                return data.raw[:size]
            finally:
                self._method(entry, 0x40, self._ask)(entry)
        finally:
            self._method(entry, 0x10, self._ask)(entry)

    def write(self, number, data):
        key, content = self._key(number), self._buffer(data)
        self._write(self._write_at)(self._database(), self._address(key), self._address(content),
                                    len(data), len(data), 0)


def find(code):
    """-> offsets in `code`: where the address of the store is kept, the function that writes."""
    def target(match, group):
        return match.end(group) + struct.unpack("<i", match.group(group))[0]

    found = [m.start() for m in _FILTER.finditer(code)]
    if len(found) != 1:
        raise native.NativeError("pictures: found %d times" % len(found))
    steps = _STEPS.search(code, found[0], found[0] + 0x220)
    if steps is None:
        raise native.NativeError("pictures: used in another way")
    getters = set(target(m, 1) for m in _USE.finditer(code) if 0 < found[0] - target(m, 2) < 0x80)
    if len(getters) != 1:
        raise native.NativeError("pictures: %d ways to the store" % len(getters))
    getter = getters.pop()
    head = bytes(code[getter:getter + 8]) if getter >= 0 else b""
    if head[:3] != b"\x48\x8b\x05" or head[7:] != b"\xc3":      # mov rax, [store]; ret
        raise native.NativeError("pictures: the store is kept in another way")
    return getter + 7 + struct.unpack("<i", head[3:7])[0], target(steps, 1)


class Photos(object):
    """What this game shares and gets. Every method does without the program if it is not as expected."""
    KEEP_BYTES = 8 * 1024 * 1024    # of pictures kept for players who come (back) later. They get all of them at once,
                                    # and the launcher hangs up on who has 48 MiB waiting

    def __init__(self, store=Store):
        self._make = store
        self._store = None
        self.shared = {}        # number -> picture, oldest first

    def _program(self):
        """The store, None if it cannot be used."""
        if self._store is None and self._make is not None:
            try:
                self._store = self._make()
            except Exception as exc:
                self._make = None       # the next try would find the same
                log.warn("Photos: pictures cannot be shared: %s: %s" % (type(exc).__name__, exc))
        return self._store

    def _put(self, number, data):
        store = self._program()
        if store is None:
            return False
        if store.read(number) is None:
            store.write(number, data)
            if store.read(number) != data:
                raise native.NativeError("the program did not keep the picture")
        return True

    def _keep(self, number, data):
        self.shared[number] = data
        while sum(map(len, self.shared.values())) > self.KEEP_BYTES:
            del self.shared[next(iter(self.shared))]

    def share(self, args):
        """The game takes photos with these arguments of COMMAND: first the camera, then one per picture that
        starts with "number,type,". -> (arguments with the shared numbers, [(number, picture)])."""
        out, pictures = list(args), []
        for i, arg in enumerate(args[1:], 1):
            try:
                old, kind, rest = str(arg).split(",", 2)
                if int(kind) != TYPE or self._program() is None:
                    continue
                data = self._store.read(int(old))
                if data is None:
                    log.warn("Photos: no picture %s in the own game" % old)
                    continue
                check(data)
                number = number_for(data, int(old))
                self._put(number, data)
            except Exception as exc:
                log.warn("Photos: picture not shared: %s: %s" % (type(exc).__name__, exc))
                continue
            self._keep(number, data)
            pictures.append((number, data))
            out[i] = "%d,%s,%s" % (number, kind, rest)
        return tuple(out), pictures

    def receive(self, number, data):
        """A picture from another player. Raises PhotoError if it is none. -> whether the game has it now."""
        if not isinstance(number, int) or not 0 < number < 1 << 64:
            raise PhotoError("no number")
        check(data)
        if number != number_for(data, number):
            raise PhotoError("number of another picture")
        self._keep(number, data)
        try:
            return self._put(number, data)
        except Exception as exc:
            log.warn("Photos: picture %d not taken in: %s: %s" % (number, type(exc).__name__, exc))
            return False
