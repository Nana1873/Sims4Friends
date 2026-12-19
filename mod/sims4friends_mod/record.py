"""Recording of the host's data stream (sims4friends.record on|off), and the
reader that mod/tools/replay_host.py uses to play it back.

File sims4friends_record-YYYYMMDD-HHMMSS.bin next to sims4friends.ts4script, one
per recording (one loaded world); older recordings stay:

    magic   8 bytes  b"S4TREC\\r\\n"
    then records, each framed like the launcher protocol (proto.encode_frame):
            [u32 LE len][u8 kind][payload], len = 1 + len(payload)
    kind 1  META   (first record) UTF-8 JSON object:
                   {"format": 1, "mod_version": str, "started": "YYYY-MM-DD HH:MM:SS",
                    "save": {"guid", "slot_id", "slot_name", "zone"} of the host}
    kind 2  BATCH  [u32 LE milliseconds since the recording started]
                   [one channel-1 stream batch exactly as wire.encode_batch builds it;
                    its seq counts the recorded batches from 0]
    kind 3  ONE    [u32 LE milliseconds][u8 player][one stream batch, seq 0]
    kind 4  OWN    [u32 LE milliseconds][UTF-8 text of a command]

A BATCH holds what the host sent to every player in that moment (the shared
stream), a ONE what it sent to that player alone (a reply, a window, the
queues and bars of a player who got ready), in the order of sending. A
player's own recording has BATCHes, all that was played into its client, and
OWNs: the commands its game sent to the host (a click, a choice; the routine
ones left out), which no stream brings back.
Every record is written with one write() and flushed: if the game crashes in the
middle of one, the reader returns everything before it and reports the
truncated tail instead of failing.
"""
import os
import struct
import time

from . import lang
from . import log
from . import proto
from . import wire

FILE_PREFIX = "sims4friends_record"
MAGIC = b"S4TREC\r\n"
FORMAT = 1
KIND_META = 1
KIND_BATCH = 2
KIND_ONE = 3
KIND_OWN = 4
MAX_BYTES = 512 * 1024 * 1024     # recording stops by itself beyond this


class RecordError(Exception):
    pass


class Recorder(object):
    """Writes one recording. Never raises from write_batch(); after an IO
    error `error` holds the reason and nothing more is written."""

    def __init__(self, path, meta, clock, max_bytes=MAX_BYTES):
        self.path = path
        self.clock = clock
        self.max_bytes = max_bytes
        self.started = clock()
        self.batches = 0
        self.messages = 0
        self.size = 0
        self.error = None
        self._handle = open(path, "wb")   # raises: the caller reports it
        try:
            obj = {"format": FORMAT}
            obj.update(meta)
            self._write(MAGIC + proto.encode_frame(KIND_META, proto.json_bytes(obj)))
        except Exception:
            self.close()
            raise

    def _write(self, data):
        self._handle.write(data)
        self._handle.flush()
        self.size += len(data)

    def write_batch(self, records, player=None):
        """records: [(msg_id, data)] in send order; player: the one player
        they went to, None for all. False once recording has failed or
        reached max_bytes (the caller then stops it)."""
        def frames():
            for group in wire.split_batches(records):
                if player is None:
                    yield KIND_BATCH, wire.encode_batch(self.batches, group)
                else:
                    yield KIND_ONE, bytes(bytearray([player])) + wire.encode_batch(0, group)
                self.batches += player is None
                self.messages += len(group)
        return self._keep(frames())

    def write_command(self, text):
        """A command the player's own game sent. Returns like write_batch."""
        return self._keep([(KIND_OWN, text.encode("utf-8"))])

    def _keep(self, frames):
        """Writes (kind, payload) frames with the time of now in front."""
        if self._handle is None:
            return False
        millis = struct.pack("<I", int((self.clock() - self.started) * 1000) & 0xFFFFFFFF)
        try:
            for kind, payload in frames:
                frame = proto.encode_frame(kind, millis + payload)
                if self.size + len(frame) > self.max_bytes:
                    self.error = lang.wire("size of %d MB reached") % (self.max_bytes // (1024 * 1024))
                    return False
                self._write(frame)
            return True
        except Exception as exc:
            self.error = str(exc) or type(exc).__name__
            log.exception("Recording: writing failed")
            return False

    def close(self):
        handle, self._handle = self._handle, None
        if handle is not None:
            try:
                handle.close()
            except Exception:
                log.exception("Recording: file could not be closed")


class Recording(object):
    """A recording read back. batches: [(millis, seq, [(msg_id, data), ...])];
    alone: [(millis, player, [(msg_id, data), ...])], what went to one player;
    commands: [(millis, text)], what a player's own game sent."""

    def __init__(self, meta, batches, truncated, alone=(), commands=()):
        self.commands = list(commands)
        self.meta = meta
        self.batches = batches
        self.truncated = truncated
        self.alone = list(alone)


def read(path, player=None):
    """Reads a recording. With a player, batches is what that player got:
    the shared stream and, where it was sent, what went to it alone. Raises
    RecordError if the file is not one; a damaged or cut-off tail only sets
    Recording.truncated."""
    with open(path, "rb") as handle:
        data = handle.read()
    if not data.startswith(MAGIC):
        raise RecordError("not an Sims4Friends recording: %s" % path)
    frames, truncated = _frames(data, len(MAGIC))
    if not frames or frames[0][0] != KIND_META:
        raise RecordError("recording without a header: %s" % path)
    meta = proto.parse_json(frames[0][1], "recording")
    batches, alone, commands = [], [], []
    for kind, payload in frames[1:]:
        if kind == KIND_OWN and len(payload) >= 4:
            commands.append((struct.unpack_from("<I", payload, 0)[0], payload[4:].decode("utf-8", "replace")))
        if kind not in (KIND_BATCH, KIND_ONE):
            continue      # unknown kinds of a newer format are skipped
        head = 4 if kind == KIND_BATCH else 5
        try:
            if len(payload) < head:
                raise wire.WireError("record shorter than its time stamp")
            (millis,) = struct.unpack_from("<I", payload, 0)
            seq, records = wire.decode_batch(payload[head:])
        except wire.WireError:
            truncated = True
            break
        if kind == KIND_ONE:
            alone.append((millis, bytearray(payload)[4], records))
        if kind == KIND_BATCH or alone[-1][1] == player:
            batches.append((millis, seq, records))
    return Recording(meta, batches, truncated, alone, commands)


def _frames(data, pos):
    """-> ([(kind, payload)], truncated). Stops at the first record that is
    cut off or whose length field is impossible."""
    frames = []
    while pos < len(data):
        if len(data) - pos < 5:
            return frames, True
        (length,) = struct.unpack_from("<I", data, pos)
        if length == 0 or length > proto.MAX_FRAME or len(data) - pos - 4 < length:
            return frames, True
        frames.append((data[pos + 4], bytes(data[pos + 5:pos + 4 + length])))
        pos += 4 + length
    return frames, False


def start(directory, meta, clock):
    """Opens a new file <directory>/sims4friends_record-<time>.bin; earlier
    recordings are kept. Raises OSError/RecordError."""
    if not directory:
        raise RecordError("mod folder unknown")
    full = dict(meta)
    full.setdefault("started", time.strftime("%Y-%m-%d %H:%M:%S"))
    stamp = time.strftime("%Y%m%d-%H%M%S")
    path = os.path.join(directory, "%s-%s.bin" % (FILE_PREFIX, stamp))
    number = 2
    while os.path.exists(path):
        path = os.path.join(directory, "%s-%s-%d.bin" % (FILE_PREFIX, stamp, number))
        number += 1
    return Recorder(path, full, clock)
