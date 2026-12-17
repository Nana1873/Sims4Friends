"""Loads the newest save straight into its household from the main menu.

The scripts of the game have no way to do this, its program does: the menu
registers functions by name ("can the game go directly to live mode?", "go").
This module finds the program's own "call a registered function by name" and
uses it. The place is searched in memory at every start by the shape of the
code, so it does not depend on one version; if it is not found exactly once,
nothing is called.

This is only the spare way: normally the launcher presses the button of the
menu, because only the button keeps the loading screen up until the house is
complete (seen in the game).

Nothing of the game is changed: its memory is only read, then one function
is called the way the game calls it.

The menu belongs to the thread of the game's window, the scripts run on
another one. So the call is handed over: Windows lets that thread run a few
bytes of our own (a message hook, see _relay) when it fetches its next
message, i.e. while it is busy with nothing else. These bytes are no Python
on purpose: the window must never wait for the scripts.
"""
import re
import struct

from . import log

CAN_GO = b"MainMenu_CanGoDirectToLiveMode"
GO = b"MainMenu_GoToLiveMode"

# bool call(const char* name, Value* args, Value* result, void* context)
_HEAD = bytes.fromhex("48895c240848896c2410488974241857" "4883ec30" "498bd9498bf8488bf2488be9" "e8")
_TAIL = bytes.fromhex(
    "4885c0742c" "4c8b10488bc841ff5268" "4885c0741d" "488b104c8bcf4c8bc648895c2420488bc84c8b5218488bd541ffd2"
    "eb0232c0" "488b5c2440488b6c2448488b7424504883c4305fc3")
_CALL = re.compile(re.escape(_HEAD) + b"[\\x00-\\xff]{4}" + re.escape(_TAIL))

WH_GETMESSAGE, WM_NULL = 3, 0
IDLE, ASKED, RUNNING, ANSWERED = range(4)
VALUE_SIZE = 64      # a Value is smaller; all zero means "empty"
TYPE_BOOL = 2


class NativeError(Exception):
    """The program is not as expected: leave it alone."""


def sections(header):
    """PE header -> {name: (offset, size)} of the parts in memory."""
    if header[:2] != b"MZ":
        raise NativeError("no program header")
    pe = struct.unpack_from("<I", header, 0x3C)[0]
    if header[pe:pe + 4] != b"PE\0\0":
        raise NativeError("no program header")
    count, optional = struct.unpack_from("<H", header, pe + 6)[0], struct.unpack_from("<H", header, pe + 20)[0]
    out = {}
    for i in range(count):
        at = pe + 24 + optional + 40 * i
        size, offset = struct.unpack_from("<II", header, at + 8)
        out.setdefault(bytes(header[at:at + 8]).rstrip(b"\0"), (offset, size))
    return out


def find_call(code, texts):
    """Offset of the function in `code`. `texts` is the read-only data: both
    names must be in there, or the menu no longer works like this."""
    for name in (CAN_GO, GO):
        if re.search(b"\0" + re.escape(name) + b"\0", texts) is None:
            raise NativeError("%s is not there" % name.decode("ascii"))
    found = [m.start() for m in _CALL.finditer(code)]
    if len(found) != 1:
        raise NativeError("found %d times" % len(found))
    return found[0]


def _relay(order):
    """Machine code of the hook. `order` is the address of these fields:
       +0 state, +4 returned, +8 name, +16 args, +24 result, +32 function to
       call, +40 CallNextHookEx. Does, whenever the thread gets a message:
           if state == ASKED: state = RUNNING
               returned = function(name, args, result, NULL); state = ANSWERED
           return CallNextHookEx(NULL, code, wparam, lparam)"""
    load = b"\x49\xba" + struct.pack("<Q", order)                        # mov r10, order
    call = (b"\x49\x8b\x4a\x08" b"\x49\x8b\x52\x10" b"\x4d\x8b\x42\x18"   # rcx, rdx, r8 = [r10+8], [+16], [+24]
            b"\x45\x31\xc9" b"\x41\xff\x52\x20"                         # r9 = 0; call [r10+32]
            + load +
            b"\x0f\xb6\xc0" b"\x41\x89\x42\x04"                         # [r10+4] = al
            b"\x41\xc7\x02" + struct.pack("<I", ANSWERED))             # [r10] = ANSWERED
    return (b"\x53\x56\x57" b"\x48\x83\xec\x30"                         # push rbx, rsi, rdi; sub rsp, 48
            b"\x48\x89\xcb" b"\x48\x89\xd6" b"\x4c\x89\xc7"             # rbx, rsi, rdi = rcx, rdx, r8
            + load +
            b"\xb8" + struct.pack("<I", ASKED) + b"\xb9" + struct.pack("<I", RUNNING) +
            b"\xf0\x41\x0f\xb1\x0a"                                     # lock cmpxchg [r10], ecx
            b"\x75" + struct.pack("B", len(call)) + call +              # jne past the call
            load +
            b"\x31\xc9" b"\x48\x89\xda" b"\x49\x89\xf0" b"\x49\x89\xf9"    # rcx = 0; rdx, r8, r9 = rbx, rsi, rdi
            b"\x41\xff\x52\x28"                                         # call [r10+40]
            b"\x48\x83\xc4\x30" b"\x5f\x5e\x5b\xc3")                     # add rsp, 48; pop rdi, rsi, rbx; ret


_kept = []      # what the window's thread may still touch: never freed


class Memory(object):
    """The running game's program: reading its memory, calling its functions.
    Used on the script thread only."""

    def __init__(self):
        import _ctypes      # the only part of it that the game ships
        base = _ctypes.CFuncPtr

        class Pointer(_ctypes._SimpleCData):
            _type_ = "P"

        class Dword(_ctypes._SimpleCData):
            _type_ = "L"

        class Bool(_ctypes._SimpleCData):
            _type_ = "?"

        class Char(_ctypes._SimpleCData):
            _type_ = "c"

        def prototype(result, *args):
            return type("Function", (base,), {"_flags_": _ctypes.FUNCFLAG_CDECL, "_restype_": result, "_argtypes_": args})

        class Library(object):
            def __init__(self, name):
                self._handle = _ctypes.LoadLibrary(name)

        self._address = _ctypes.addressof
        self._char = Char
        self._types = prototype, Pointer, Dword, Bool
        self._library = Library
        self._start = prototype(Pointer, Pointer)(("GetModuleHandleW", Library("kernel32.dll")))(None)
        if not self._start:
            raise NativeError("program not found")

    def _parts(self):
        """-> (address, size) of the code and of the read-only data."""
        parts = sections(self._memory(self._start, 4096).raw)
        if b".text" not in parts or b".rdata" not in parts:
            raise NativeError("program parts missing")
        return [(self._start + at, size) for at, size in (parts[b".text"], parts[b".rdata"])]

    def _memory(self, address, size):
        return (self._char * size).from_address(address)

    def _buffer(self, data):
        out = (self._char * max(len(data), VALUE_SIZE))()
        out[:len(data)] = data
        return out


class Program(Memory):
    """The menu of the program and the thread of its window."""

    def __init__(self):
        super(Program, self).__init__()
        prototype, Pointer, Dword, _bool = self._types
        kernel, user = self._library("kernel32.dll"), self._library("user32.dll")
        self._thread_id = prototype(Dword)(("GetCurrentThreadId", kernel))
        self._process_id = prototype(Dword)(("GetCurrentProcessId", kernel))
        self._next_window = prototype(Pointer, Pointer, Pointer, Pointer, Pointer)(("FindWindowExW", user))
        self._window_owner = prototype(Dword, Pointer, Pointer)(("GetWindowThreadProcessId", user))
        self._visible = prototype(Dword, Pointer)(("IsWindowVisible", user))
        self._reserve = prototype(Pointer, Pointer, Pointer, Dword, Dword)(("VirtualAlloc", kernel))
        self._protect = prototype(Dword, Pointer, Pointer, Dword, Pointer)(("VirtualProtect", kernel))
        self._set_hook = prototype(Pointer, Dword, Pointer, Pointer, Dword)(("SetWindowsHookExW", user))
        self._unhook = prototype(Dword, Pointer)(("UnhookWindowsHookEx", user))
        self._post = prototype(Dword, Dword, Dword, Pointer, Pointer)(("PostThreadMessageW", user))
        next_hook = prototype(Pointer, Pointer, Dword, Pointer, Pointer)(("CallNextHookEx", user))
        self._next_hook = Pointer.from_address(self._address(next_hook)).value
        self._dword = Dword
        self._hook = None
        self._order = self._relay_at = self._thread = None
        self.last = None        # (returned, type, value) of the last call, for the log
        self._target = self._find()

    def _find(self):
        code, texts = self._parts()
        return code[0] + find_call(self._memory(*code), self._memory(*texts))

    def threads(self):
        """(this thread, thread of the game's window or None)"""
        window, pid, mine = None, self._buffer(b""), self._process_id()
        for _ in range(10000):
            window = self._next_window(None, window, None, None)
            if not window:
                break
            thread = self._window_owner(window, self._address(pid))
            if struct.unpack_from("<I", pid.raw)[0] == mine and self._visible(window):
                return self._thread_id(), thread
        return self._thread_id(), None

    def _ready(self, thread):
        if self._hook is not None:
            return
        self._order = self._buffer(b"")
        code = _relay(self._address(self._order))
        at = self._reserve(None, 4096, 0x3000, 0x04)        # reserve and commit, writable
        if not at:
            raise NativeError("no memory")
        self._memory(at, len(code))[:] = code
        before = self._buffer(b"")
        if not self._protect(at, 4096, 0x20, self._address(before)):    # from now on only executable
            raise NativeError("memory not executable")
        _kept.append(self._order)
        self._hook = self._set_hook(WH_GETMESSAGE, at, None, thread) or None
        if self._hook is None:
            raise NativeError("the window's thread cannot be reached")
        self._thread = thread

    def ask(self, name, thread):
        """Has the window's thread call a registered function without
        arguments. answer() tells when it is done."""
        self._ready(thread)
        parts = [self._buffer(name + b"\0"), self._buffer(b""), self._buffer(b"")]
        _kept.extend(parts)
        self._result = parts[2]
        self._order[8:48] = struct.pack("<5Q", *([self._address(p) for p in parts] + [self._target, self._next_hook]))
        self._state().value = ASKED         # last: from here on it belongs to the other thread
        self.nudge()

    def _state(self):
        return self._dword.from_address(self._address(self._order))

    def nudge(self):
        """An empty message, in case the window gets no other."""
        self._post(self._thread, WM_NULL, None, None)

    def answer(self):
        """(done, answer). The answer is True/False, None if the function is
        not registered or says something else."""
        if self._state().value != ANSWERED:
            return False, None
        returned = struct.unpack_from("<I", self._order.raw, 4)[0]
        kind, _, value = struct.unpack_from("<IIB", self._result.raw)
        self.last = (returned, kind, value)
        return True, (bool(value) if returned and kind == TYPE_BOOL else None)

    def close(self):
        if self._hook is not None:
            self._unhook(self._hook)
            self._hook = None


class Loader(object):
    """One try per start of the game; step() until it says something."""
    PAUSE = 0.5         # seconds between questions
    PATIENCE = 8.0      # seconds the menu may answer "no" (it may still be reading the saves)
    SILENCE = 120.0     # seconds the window's thread may take to answer at all (it is busy while the game starts)

    def __init__(self, program=Program):
        self._make = program
        self._program = None
        self._due = 0.0
        self._open = None       # (function, time) it has been asked for
        self._no_since = None   # time of the first "no"
        self._seen = None       # last answer written to the log

    def step(self, now):
        """None: not yet. True: the household is loading. False: not this way."""
        try:
            done = self._step(now)
        except Exception as exc:
            log.warn("Loading directly does not work: %s: %s" % (type(exc).__name__, exc))
            done = False
        if done is not None:
            self.close()
        return done

    def close(self):
        if self._program is not None:
            self._program.close()

    def _step(self, now):
        if self._open is not None:
            return self._wait(now)
        if now < self._due:
            return None
        self._due = now + self.PAUSE
        # Each step is logged before it is done, so that a crash can be told apart.
        if self._program is None:
            log.info("Loading directly: searching the program")
            self._program = self._make()
            log.info("Loading directly: place found")
        here, window = self._program.threads()
        if window is None:
            return None
        if self._seen is None:
            self._seen = ()
            log.info("Loading directly: asking thread %s from thread %s" % (window, here))
        self._ask(CAN_GO, window, now)
        return None

    def _ask(self, name, thread, now):
        self._program.ask(name, thread)
        self._open = (name, now, thread)

    def _wait(self, now):
        name, since, thread = self._open
        done, answer = self._program.answer()
        if not done:
            if now - since > self.SILENCE:
                raise NativeError("no answer")
            self._program.nudge()
            return None
        self._open = None
        if name == GO:
            log.info("Loading directly: the household is loading, answer %s" % (self._program.last,))
            return True
        if self._program.last != self._seen:
            self._seen = self._program.last
            log.info("Loading directly: answer %s" % (self._seen,))
        if answer is None:
            return None         # the menu is not there yet
        if answer:
            log.info("Loading directly: call")
            self._ask(GO, thread, now)
            return None
        if self._no_since is None:
            self._no_since = now
        if now - self._no_since < self.PATIENCE:
            return None
        raise NativeError("the game cannot go directly to the household")
