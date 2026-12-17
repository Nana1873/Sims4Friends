"""Mod-to-mod payloads carried inside Game frames (opaque to the launcher).

Channel 1 (host -> one client), a batch of game messages in send order:
    [u8 version=1][u32 LE seq] then per message [u32 LE msg_id][u32 LE len][data]
  seq counts batches per destination peer, so a client notices a lost batch.
Channel 2 (client -> host): JSON {"q": seq, "n": command name, "a": [raw args]}
Channel 3 (both ways): JSON {"t": type, ...}
Channel 4: chat text, UTF-8.
"""
import json
import struct

from . import lang
from . import proto

BATCH_VERSION = 1
BATCH_HEADER = 5
RECORD_HEADER = 8
# Flush threshold for one batch; far below proto.MAX_FRAME (8 MiB).
BATCH_SOFT_CAP = 256 * 1024
# A single game message larger than this cannot be transported at all.
RECORD_HARD_CAP = proto.MAX_FRAME - 64
MAX_CHAT_CHARS = 500
MAX_COMMAND_BYTES = 64 * 1024

# The result of a player's command in the host's "done" message. Always
# English; a player sees one only after a refused buy mode, through
# lang.received.
DONE = "done"
REFUSED = "refused: "            # then the reason (gamehooks.BuyRefused, English)
NOT_READY = lang.wire("not ready")
UNREADABLE = lang.wire("unreadable")
RULE = lang.wire("rule")
SIM_CHANGED = lang.wire("Sim changed")
UNKNOWN = lang.wire("unknown")
NO_SIM = lang.wire("no Sim")
HOST_WAITS = lang.wire("host is waiting")
OTHERS_WINDOW = lang.wire("somebody else's window")
FAILED = lang.wire("failed")


class WireError(Exception):
    pass


def encode_batch(seq, records):
    """records: iterable of (msg_id, data)."""
    parts = [struct.pack("<BI", BATCH_VERSION, seq & 0xFFFFFFFF)]
    for msg_id, data in records:
        parts.append(struct.pack("<II", msg_id & 0xFFFFFFFF, len(data)))
        parts.append(bytes(data))
    return b"".join(parts)


def decode_batch(data):
    """-> (seq, [(msg_id, data), ...]). Raises WireError on malformed input."""
    if len(data) < BATCH_HEADER:
        raise WireError("batch shorter than header")
    version, seq = struct.unpack_from("<BI", data, 0)
    if version != BATCH_VERSION:
        raise WireError("unknown batch version %d" % version)
    pos = BATCH_HEADER
    size = len(data)
    records = []
    while pos < size:
        if size - pos < RECORD_HEADER:
            raise WireError("truncated record header")
        msg_id, length = struct.unpack_from("<II", data, pos)
        pos += RECORD_HEADER
        if size - pos < length:
            raise WireError("truncated record")
        records.append((msg_id, bytes(data[pos:pos + length])))
        pos += length
    return seq, records


def split_batches(records, soft_cap=BATCH_SOFT_CAP):
    """Groups (msg_id, data) records into lists of at most ~soft_cap bytes,
    never reordering; a record bigger than the cap travels alone."""
    groups = []
    current = []
    size = 0
    for record in records:
        need = RECORD_HEADER + len(record[1])
        if current and size + need > soft_cap:
            groups.append(current)
            current, size = [], 0
        current.append(record)
        size += need
    if current:
        groups.append(current)
    return groups


def _plain(value):
    # Raw command arguments are strings (ASSUMED, see gamehooks); keep simple
    # JSON types as they are and stringify anything else.
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    return str(value)


def encode_command(seq, name, args):
    data = proto.json_bytes({"q": int(seq), "n": str(name), "a": [_plain(a) for a in args]})
    if len(data) > MAX_COMMAND_BYTES:
        raise WireError("command too large")
    return data


# Dropping an object in the world is no command in the game; it travels as this one.
DROP_COMMAND = "sims4friends.drop"


def encode_drop(obj_id, surface, transform, parent_id, joint, slot_hash):
    """surface: 3 numbers or None, transform: 7 numbers or None -> the command's only argument."""
    return json.dumps([obj_id, surface, transform, parent_id, joint, slot_hash], separators=(",", ":"))


def _numbers(value, count, kind):
    if value is None:
        return None
    if not isinstance(value, list) or len(value) != count:
        raise WireError("malformed drop")
    for number in value:
        # abs(x) <= limit is false for NaN and infinity
        if isinstance(number, bool) or not isinstance(number, kind) or not abs(number) <= 2 ** 64:
            raise WireError("malformed drop")
    return value


def decode_drop(args):
    """Reverse of encode_drop. Raises WireError."""
    try:
        obj_id, surface, transform, parent_id, joint, slot_hash = json.loads(args[0])
    except (IndexError, TypeError, ValueError):
        raise WireError("malformed drop")
    for number in (obj_id, parent_id, slot_hash):
        if isinstance(number, bool) or not isinstance(number, int):
            raise WireError("malformed drop")
    if joint is not None and (isinstance(joint, bool) or not isinstance(joint, (int, str))):
        raise WireError("malformed drop")
    transform = _numbers(transform, 7, (int, float))
    if transform is None:
        raise WireError("drop without a place")
    return obj_id, _numbers(surface, 3, int), transform, parent_id, joint, slot_hash


BUY_COMMAND = "sims4friends.buy"
BUY_KINDS = ("create", "place", "move", "funds", "destroy", "store", "take", "look")
MAX_BUY_STEPS = 64
# the program reports changes of the household inventory: (zone, household, object id, definition id)
STOCK_CALLS = ("c_api_house_inv_obj_added", "c_api_house_inv_obj_removed")


def encode_buy(steps):
    """A player's buy mode for the host, as the command's only argument. steps:
    ["create", obj_id, definition_id, state, location_type, content_source],
    ["place", obj_id, surface, transform, parent_id, parent_type, slot_hash],
    ["move", ...] with the same values (after the game moved it itself),
    ["funds", amount, reason], ["destroy", obj_id],
    ["store", obj_id, data] into the household inventory (data: "" for an object of the world, else its saved
    data as base64), ["take", obj_id] out of it, ["look", obj_id, definition_id] another colour. surface: 3 numbers or None, transform: 7 numbers."""
    return json.dumps(steps, separators=(",", ":"))


def _int(value):
    if isinstance(value, bool) or not isinstance(value, int) or not abs(value) <= 2 ** 64:
        raise WireError("malformed buy")
    return value


def decode_buy(args):
    """Reverse of encode_buy, checked. Raises WireError."""
    try:
        steps = json.loads(args[0])
    except (IndexError, TypeError, ValueError):
        raise WireError("malformed buy")
    if not isinstance(steps, list) or not 0 < len(steps) <= MAX_BUY_STEPS:
        raise WireError("malformed buy")
    out = []
    for step in steps:
        if not isinstance(step, list) or not step or step[0] not in BUY_KINDS:
            raise WireError("malformed buy")
        kind = step[0]
        try:
            if kind == "create":
                _k, obj_id, definition, state, location_type, source = step
                out.append([kind] + [_int(v) for v in (obj_id, definition, state, location_type, source)])
            elif kind in ("place", "move"):
                _k, obj_id, surface, transform, parent_id, parent_type, slot_hash = step
                if not isinstance(parent_type, list) or len(parent_type) > 4:
                    raise WireError("malformed buy")
                place = _numbers(transform, 7, (int, float))
                if place is None:
                    raise WireError("buy without a place")
                out.append([kind, _int(obj_id), _numbers(surface, 3, int), place, _int(parent_id),
                            [_int(v) for v in parent_type], _int(slot_hash)])
            elif kind in ("funds", "look"):
                _k, first, second = step
                out.append([kind, _int(first), _int(second)])
            elif kind == "store":
                _k, obj_id, saved = step
                if not isinstance(saved, str):
                    raise WireError("malformed buy")
                out.append([kind, _int(obj_id), saved])
            else:
                _k, obj_id = step
                out.append([kind, _int(obj_id)])
        except ValueError:
            raise WireError("malformed buy")
    return out


def decode_command(data):
    """-> (seq, name, args tuple)."""
    if len(data) > MAX_COMMAND_BYTES:
        raise WireError("command too large")
    obj = _json(data)
    name, args = obj.get("n"), obj.get("a", [])
    if not isinstance(name, str) or not isinstance(args, list):
        raise WireError("malformed command")
    for arg in args:
        if not (arg is None or isinstance(arg, (bool, int, float, str))):
            raise WireError("malformed command argument")
    return int(obj.get("q", 0)), name, tuple(args)


def encode_control(kind, **fields):
    obj = {"t": kind}
    obj.update(fields)
    return proto.json_bytes(obj)


def decode_control(data):
    obj = _json(data)
    if not isinstance(obj.get("t"), str):
        raise WireError("control message without type")
    return obj


def encode_chat(text):
    return str(text)[:MAX_CHAT_CHARS].encode("utf-8")


def decode_chat(data):
    return bytes(data).decode("utf-8", "replace")[:MAX_CHAT_CHARS]


def _json(data):
    try:
        obj = json.loads(bytes(data).decode("utf-8"))
    except Exception as exc:
        raise WireError("malformed JSON: %s" % exc)
    if not isinstance(obj, dict):
        raise WireError("JSON is not an object")
    return obj
