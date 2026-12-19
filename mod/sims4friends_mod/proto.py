"""Sims4Friends wire protocol, byte-compatible with crates/sims4friends-proto.

Framing: [u32 LE len][u8 kind][payload], len = 1 + len(payload).
Only the parts the mod needs on the local IPC link are implemented.
"""
import json
import struct

PROTO_VERSION = 2
DEFAULT_IPC_PORT = 27462
MAX_FRAME = 8 * 1024 * 1024
HOST_PEER = 0
BROADCAST_PEER = 0xFFFF

KIND_REJECT = 0x05
KIND_PEER_EVENT = 0x09
KIND_GAME = 0x20
KIND_PING = 0x30
KIND_PONG = 0x31
KIND_NOTICE = 0x40
KIND_MOD_HELLO = 0x50
KIND_SESSION = 0x51
KIND_MOD_STATE = 0x52
KIND_TEST = 0x53         # a test tool's request and the answer to it (testchannel.py)
KIND_TEST_HELLO = 0x54   # sent by the test tools only

# GameMsg.channel values (see docs/ARCHITECTURE.md)
CH_STREAM = 1    # host -> client: game messages
CH_COMMAND = 2   # client -> host: commands
CH_CONTROL = 3   # control JSON
CH_CHAT = 4      # chat text

ROLE_IDLE = "idle"
ROLE_HOST = "host"
ROLE_CLIENT = "client"


class ProtoError(Exception):
    pass


def encode_frame(kind, payload=b""):
    """Header and payload in one buffer (one sendall per frame)."""
    length = 1 + len(payload)
    if length > MAX_FRAME:
        raise ProtoError("frame too large: %d bytes" % length)
    return struct.pack("<IB", length, kind) + bytes(payload)


def json_bytes(obj):
    """Compact UTF-8 JSON, the same bytes serde_json produces for the same field order."""
    return json.dumps(obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def json_frame(kind, obj):
    return encode_frame(kind, json_bytes(obj))


def parse_json(payload, what):
    try:
        value = json.loads(bytes(payload).decode("utf-8"))
    except Exception as exc:
        raise ProtoError("malformed %s message: %s" % (what, exc))
    if not isinstance(value, dict):
        raise ProtoError("malformed %s message: not an object" % what)
    return value


class FrameReader(object):
    """Incremental decoder: feed() bytes, get complete (kind, payload) tuples.

    Unknown kinds are returned as they are, so newer peers do not
    desynchronise the stream. A zero or oversized length raises ProtoError;
    the connection is unusable afterwards.
    """

    def __init__(self):
        self._buf = bytearray()

    def feed(self, data):
        self._buf += data
        frames = []
        buf = self._buf
        pos = 0
        while len(buf) - pos >= 4:
            (length,) = struct.unpack_from("<I", buf, pos)
            if length == 0 or length > MAX_FRAME:
                raise ProtoError("frame too large or empty: %d bytes" % length)
            if len(buf) - pos - 4 < length:
                break
            kind = buf[pos + 4]
            frames.append((kind, bytes(buf[pos + 5:pos + 4 + length])))
            pos += 4 + length
        if pos:
            del buf[:pos]
        return frames


# ---------------------------------------------------------------- GameMsg

def game_payload(peer, channel, data=b""):
    """Payload of a Game frame: [u16 LE peer][u8 channel][data]."""
    return struct.pack("<HB", peer & 0xFFFF, channel & 0xFF) + bytes(data)


def game_frame(peer, channel, data=b""):
    return encode_frame(KIND_GAME, game_payload(peer, channel, data))


def parse_game(payload):
    """-> (peer, channel, data). peer = source when delivered."""
    if len(payload) < 3:
        raise ProtoError("malformed Game message: shorter than 3 bytes")
    peer, channel = struct.unpack_from("<HB", payload, 0)
    return peer, channel, bytes(payload[3:])


# ---------------------------------------------------------------- JSON messages

def mod_hello_frame(mod_version, game_version, token):
    # Field order as in the Rust struct ModHello.
    return json_frame(KIND_MOD_HELLO, _ordered((
        ("mod_version", str(mod_version)),
        ("game_version", str(game_version)),
        ("token", str(token)),
    )))


def mod_state_frame(in_world, slot_name="", packs=None, loading=None, failed_mods=(), left_world=False,
                    travelling=False):
    """Mod -> launcher (Rust struct ModState). packs: list of codes like
    'EP01' as the running game reports them, or None if unknown.
    loading: the answer to Session.resume, left out until there is one.
    failed_mods: script mods the game could not load, left out if there are none.
    left_world: the game left the shared world without travelling (main menu), left out if not.
    travelling: out of the world on the way to the host's new lot, left out if not."""
    fields = [
        ("in_world", bool(in_world)),
        ("slot_name", str(slot_name or "")),
        ("packs", None if packs is None else sorted(str(p).upper() for p in packs)),
    ]
    if loading is not None:
        fields.append(("loading", bool(loading)))
    if failed_mods:
        fields.append(("failed_mods", [str(m) for m in failed_mods]))
    if left_world:
        fields.append(("left_world", True))
    if travelling:
        fields.append(("travelling", True))
    return json_frame(KIND_MOD_STATE, _ordered(fields))


def _ordered(pairs):
    # dicts keep insertion order in CPython 3.7 (language guarantee since 3.7)
    out = {}
    for key, value in pairs:
        out[key] = value
    return out


class PeerInfo(object):
    __slots__ = ("id", "name")

    def __init__(self, peer_id, name):
        self.id = int(peer_id)
        self.name = str(name)

    def to_obj(self):
        return _ordered((("id", self.id), ("name", self.name)))

    def __eq__(self, other):
        return isinstance(other, PeerInfo) and (self.id, self.name) == (other.id, other.name)

    def __repr__(self):
        return "PeerInfo(%d, %r)" % (self.id, self.name)


def _peer_info(obj):
    if not isinstance(obj, dict):
        raise ProtoError("malformed PeerInfo")
    try:
        return PeerInfo(obj["id"], obj["name"])
    except Exception as exc:
        raise ProtoError("malformed PeerInfo: %s" % exc)


class Session(object):
    """Launcher -> mod: current session state.
    locked: the lobby is locked, `expected` is final.
    expected: host role, ids of the players the game has to wait for.
    resume: load the newest save from the main menu (only sent if true).
    left: host role, ids of the players who left the round; nobody waits for them.
    test_channel: this launcher's developer switch is on (testchannel.py; only sent if true).
    simulated: the other players are a test's script (tools/gametest/fakehost.py); the launcher never sends it."""
    __slots__ = ("role", "peer_id", "peers", "save_slot", "locked", "expected", "resume", "left", "test_channel",
                 "simulated")

    def __init__(self, role=ROLE_IDLE, peer_id=0, peers=(), save_slot="", locked=False, expected=(),
                 resume=False, left=(), test_channel=False, simulated=False):
        self.role = role
        self.peer_id = int(peer_id)
        self.peers = list(peers)
        self.save_slot = save_slot
        self.locked = bool(locked)
        self.expected = [int(i) for i in expected]
        self.resume = bool(resume)
        self.left = [int(i) for i in left]
        self.test_channel = bool(test_channel)
        self.simulated = bool(simulated)

    def to_obj(self):
        fields = [
            ("role", self.role),
            ("peer_id", self.peer_id),
            ("peers", [p.to_obj() for p in self.peers]),
            ("save_slot", self.save_slot),
            ("locked", self.locked),
            ("expected", list(self.expected)),
        ]
        if self.resume:
            fields.append(("resume", True))
        if self.left:
            fields.append(("left", list(self.left)))
        if self.test_channel:
            fields.append(("test_channel", True))
        if self.simulated:
            fields.append(("simulated", True))
        return _ordered(fields)

    def peer_name(self, peer_id):
        for peer in self.peers:
            if peer.id == peer_id:
                return peer.name
        return "Player %d" % peer_id


def parse_session(payload):
    obj = parse_json(payload, "Session")
    role = obj.get("role")
    if role not in (ROLE_IDLE, ROLE_HOST, ROLE_CLIENT):
        raise ProtoError("malformed Session message: role %r" % (role,))
    try:
        peers = [_peer_info(p) for p in obj.get("peers", [])]
        return Session(role, obj["peer_id"], peers, str(obj.get("save_slot", "")),
                       bool(obj.get("locked", False)), obj.get("expected") or (),
                       bool(obj.get("resume", False)), obj.get("left") or (), bool(obj.get("test_channel", False)),
                       bool(obj.get("simulated", False)))
    except ProtoError:
        raise
    except Exception as exc:
        raise ProtoError("malformed Session message: %s" % exc)


def parse_peer_event(payload):
    """-> (change, PeerInfo) with change 'joined' or 'left'."""
    obj = parse_json(payload, "PeerEvent")
    change = obj.get("change")
    if change not in ("joined", "left"):
        raise ProtoError("malformed PeerEvent message: change %r" % (change,))
    return change, _peer_info(obj.get("peer"))


def parse_notice(payload):
    return str(parse_json(payload, "Notice").get("text", ""))


def parse_reject(payload):
    obj = parse_json(payload, "Reject")
    return str(obj.get("code", "")), str(obj.get("message", ""))


def read_mod_config(path):
    """Contents of sims4friends.json (ModConfig) -> (ipc_port, token)."""
    return read_mod_settings(path)[:2]


def read_mod_settings(path):
    """Contents of sims4friends.json (ModConfig) -> (ipc_port, token, language).
    language: the code the launcher wrote ("en", "de"), "" if there is none."""
    with open(path, "rb") as handle:
        obj = parse_json(handle.read(), "ModConfig")
    port = int(obj["ipc_port"])
    if not 0 < port < 65536:
        raise ProtoError("malformed ModConfig: port %d" % port)
    language = obj.get("language")
    return port, str(obj["token"]), language if isinstance(language, str) else ""
