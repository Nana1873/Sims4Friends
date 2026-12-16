import json
import os
import re
import struct
import sys
import tempfile
import unittest

# Works as "python -I -m unittest" (from mod/, package "tests") and as
# "python -I -m unittest discover -s tests" (top-level modules): mod/ and
# tests/ are put on sys.path here and nothing is imported relatively. No
# bytecode either: a sims4friends_mod/__pycache__ would end up in the .ts4script.
sys.dont_write_bytecode = True
_HERE = os.path.dirname(os.path.abspath(__file__))
for _path in (_HERE, os.path.dirname(_HERE)):
    if _path not in sys.path:
        sys.path.insert(0, _path)

from sims4friends_mod import pbwire, proto, wire          # noqa: E402

from fakegame import entry, op, view_update         # noqa: E402


LIB_RS = os.path.join(os.path.dirname(os.path.dirname(_HERE)), "crates", "sims4friends-proto", "src", "lib.rs")


@unittest.skipUnless(os.path.exists(LIB_RS), "only inside the repository")
class RustMirrorTest(unittest.TestCase):
    def setUp(self):
        with open(LIB_RS, encoding="utf-8") as handle:
            self.source = handle.read()

    def constant(self, name):
        text = re.search(r"pub const %s: \w+ = ([^;]+);" % name, self.source).group(1)
        value = 1
        for factor in text.split("*"):
            value *= int(factor.strip(), 0)
        return value

    def test_version_and_constants(self):
        for name in ("PROTO_VERSION", "DEFAULT_IPC_PORT", "MAX_FRAME", "HOST_PEER", "BROADCAST_PEER"):
            self.assertEqual(getattr(proto, name), self.constant(name), name)

    def test_kinds(self):
        body = re.search(r"pub enum Kind \{(.*?)\n\}", self.source, re.S).group(1)
        rust = dict((name, int(value, 16)) for name, value in re.findall(r"(\w+) = (0x[0-9A-Fa-f]+),", body))
        mine = [name for name in dir(proto) if name.startswith("KIND_")]
        self.assertGreaterEqual(len(mine), 9)
        for name in mine:
            camel = "".join(part.capitalize() for part in name[len("KIND_"):].split("_"))
            self.assertEqual(getattr(proto, name), rust.get(camel), name)


class FrameTest(unittest.TestCase):
    # Mirrors the unit tests in crates/sims4friends-proto/src/lib.rs.

    def test_frame_roundtrip_and_layout(self):
        data = proto.encode_frame(proto.KIND_GAME, bytes([1, 2, 3]))
        self.assertEqual(list(data), [4, 0, 0, 0, 0x20, 1, 2, 3])
        self.assertEqual(proto.FrameReader().feed(data), [(0x20, bytes([1, 2, 3]))])
        self.assertEqual(list(proto.encode_frame(proto.KIND_PING)), [1, 0, 0, 0, 0x30])
        self.assertEqual(list(proto.encode_frame(proto.KIND_PONG)), [1, 0, 0, 0, 0x31])

    def test_rejects_bad_lengths(self):
        with self.assertRaises(proto.ProtoError):
            proto.FrameReader().feed(bytes([0, 0, 0, 0]))
        with self.assertRaises(proto.ProtoError):
            proto.FrameReader().feed(struct.pack("<I", proto.MAX_FRAME + 1))
        with self.assertRaises(proto.ProtoError):
            proto.encode_frame(proto.KIND_GAME, bytes(proto.MAX_FRAME))
        self.assertEqual(len(proto.encode_frame(proto.KIND_GAME, bytes(proto.MAX_FRAME - 1))), 4 + proto.MAX_FRAME)

    def test_unknown_kind_is_preserved(self):
        self.assertEqual(proto.FrameReader().feed(bytes([2, 0, 0, 0, 0xEE, 7])), [(0xEE, bytes([7]))])

    def test_incremental_feed(self):
        stream = proto.encode_frame(0x20, b"abc") + proto.encode_frame(0x30) + proto.encode_frame(0x40, b"{}")
        reader = proto.FrameReader()
        got = []
        for i in range(len(stream)):
            got.extend(reader.feed(stream[i:i + 1]))
        self.assertEqual(got, [(0x20, b"abc"), (0x30, b""), (0x40, b"{}")])

    def test_game_binary_layout(self):
        payload = proto.game_payload(0xFFFF, 2, bytes([9, 8]))
        self.assertEqual(list(payload), [0xFF, 0xFF, 2, 9, 8])
        self.assertEqual(proto.parse_game(payload), (0xFFFF, 2, bytes([9, 8])))
        self.assertEqual(list(proto.game_payload(0x0102, 1)), [2, 1, 1])
        with self.assertRaises(proto.ProtoError):
            proto.parse_game(bytes([1]))
        self.assertEqual(list(proto.game_frame(3, 4, b"x")), [5, 0, 0, 0, 0x20, 3, 0, 4, ord("x")])

    def test_json_names_are_stable(self):
        # serde_json output of the Rust test json_names_are_stable
        rust = b'{"role":"client","peer_id":2,"peers":[],"save_slot":"","locked":false,"expected":[]}'
        session = proto.parse_session(rust)
        self.assertEqual((session.role, session.peer_id, session.peers, session.save_slot), ("client", 2, [], ""))
        self.assertEqual(proto.json_bytes(session.to_obj()), rust)
        full = b'{"role":"host","peer_id":0,"peers":[{"id":0,"name":"J\xc3\xb6rg"},{"id":1,"name":"B"}],"save_slot":"Slot_00000002"}'
        session = proto.parse_session(full)
        self.assertEqual(session.peers, [proto.PeerInfo(0, "J\u00f6rg"), proto.PeerInfo(1, "B")])
        self.assertEqual(session.peer_name(1), "B")
        self.assertEqual(proto.json_bytes(session.to_obj()), full[:-1] + b',"locked":false,"expected":[]}')   # an old launcher omits the two new fields
        # #[serde(default)] save_slot may be missing
        self.assertEqual(proto.parse_session(b'{"role":"idle","peer_id":0,"peers":[]}').save_slot, "")

    def test_mod_hello_bytes(self):
        frame = proto.mod_hello_frame("0.1.0", "", "t\u00f6k\"en")
        (kind, payload), = proto.FrameReader().feed(frame)
        self.assertEqual(kind, 0x50)
        self.assertEqual(payload, '{"mod_version":"0.1.0","game_version":"","token":"t\u00f6k\\"en"}'.encode("utf-8"))

    def test_peer_event_notice_reject(self):
        self.assertEqual(proto.parse_peer_event(b'{"change":"joined","peer":{"id":3,"name":"C"}}'),
                         ("joined", proto.PeerInfo(3, "C")))
        self.assertEqual(proto.parse_peer_event(b'{"change":"left","peer":{"id":3,"name":"C"}}')[0], "left")
        self.assertEqual(proto.parse_notice(b'{"text":"Hello"}'), "Hello")
        self.assertEqual(proto.parse_reject(b'{"code":"bad_auth","message":"x"}'), ("bad_auth", "x"))
        for bad in (b"", b"[]", b'{"change":"x","peer":{"id":1,"name":"a"}}', b"\xff"):
            with self.assertRaises(proto.ProtoError):
                proto.parse_peer_event(bad)
        with self.assertRaises(proto.ProtoError):
            proto.parse_session(b'{"role":"king","peer_id":0,"peers":[]}')

    def test_mod_config(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "sims4friends.json")
            with open(path, "w") as handle:
                # serde_json::to_vec_pretty layout
                handle.write('{\n  "ipc_port": 27462,\n  "token": "abc"\n}')
            self.assertEqual(proto.read_mod_config(path), (27462, "abc"))
            with open(path, "w") as handle:
                handle.write('{"ipc_port": 0, "token": "abc"}')
            with self.assertRaises(proto.ProtoError):
                proto.read_mod_config(path)

    def test_kind_values(self):
        self.assertEqual((proto.KIND_REJECT, proto.KIND_PEER_EVENT, proto.KIND_GAME, proto.KIND_PING, proto.KIND_PONG,
                          proto.KIND_NOTICE, proto.KIND_MOD_HELLO, proto.KIND_SESSION),
                         (0x05, 0x09, 0x20, 0x30, 0x31, 0x40, 0x50, 0x51))
        self.assertEqual((proto.MAX_FRAME, proto.HOST_PEER, proto.BROADCAST_PEER, proto.DEFAULT_IPC_PORT),
                         (8 * 1024 * 1024, 0, 0xFFFF, 27462))


class WireTest(unittest.TestCase):
    def test_batch_layout_and_roundtrip(self):
        data = wire.encode_batch(7, [(11, b"ab"), (6, b"")])
        self.assertEqual(list(data), [1, 7, 0, 0, 0, 11, 0, 0, 0, 2, 0, 0, 0, 97, 98, 6, 0, 0, 0, 0, 0, 0, 0])
        self.assertEqual(wire.decode_batch(data), (7, [(11, b"ab"), (6, b"")]))
        for bad in (b"", b"\x02\x00\x00\x00\x00", data[:-1], data[:9]):
            with self.assertRaises(wire.WireError):
                wire.decode_batch(bad)

    def test_split_keeps_order_and_sends_oversized_alone(self):
        records = [(1, b"a" * 40), (2, b"b" * 40), (3, b"c" * 500), (4, b"d")]
        groups = wire.split_batches(records, soft_cap=100)
        self.assertEqual([[r[0] for r in g] for g in groups], [[1, 2], [3], [4]])
        self.assertEqual([r for g in groups for r in g], records)
        self.assertLess(wire.BATCH_SOFT_CAP * 8, proto.MAX_FRAME)

    def test_command_and_control(self):
        data = wire.encode_command(3, "interactions.choices", ("123", "5", 7, None, True, object))
        seq, name, args = wire.decode_command(data)
        self.assertEqual((seq, name, args[:5]), (3, "interactions.choices", ("123", "5", 7, None, True)))
        self.assertIsInstance(args[5], str)
        for bad in (b"{}", b'{"n":1}', b'{"n":"x","a":[[1]]}', b'{"n":"x","a":{}}', b"x"):
            with self.assertRaises(wire.WireError):
                wire.decode_command(bad)
        message = wire.decode_control(wire.encode_control("hello", save={"guid": 1}, req=True))
        self.assertEqual(message, {"t": "hello", "save": {"guid": 1}, "req": True})
        with self.assertRaises(wire.WireError):
            wire.decode_control(b'{"x":1}')
        self.assertEqual(wire.decode_chat(wire.encode_chat("Gr\u00fc\u00df dich")), "Gr\u00fc\u00df dich")
        self.assertEqual(len(wire.decode_chat(wire.encode_chat("x" * 9999))), wire.MAX_CHAT_CHARS)


class PbWireTest(unittest.TestCase):
    def test_varint(self):
        for value in (0, 1, 127, 128, 300, 2 ** 32, 2 ** 64 - 1):
            encoded = pbwire.write_varint(value)
            self.assertEqual(pbwire.read_varint(encoded, 0), (value, len(encoded)))
        self.assertEqual(pbwire.write_varint(300), b"\xac\x02")
        with self.assertRaises(pbwire.WireError):
            pbwire.read_varint(b"\x80", 0)

    def test_filter_drops_only_personal_ops(self):
        update = view_update([
            entry(1, 500, [op(3, b"loc"), op(21, b"\x08\x01"), op(34, b"arb")]),
            entry(4, 1, [op(120, b"sel"), op(50, b"cc")]),
            entry(0, 0, [op(86, b"time")]),
        ])
        self.assertEqual(pbwire.view_update_op_types(update), [3, 21, 34, 120, 50, 86])
        out, dropped = pbwire.filter_view_update(update, {21, 50, 120})
        self.assertEqual(dropped, 3)
        self.assertEqual(pbwire.view_update_op_types(out), [3, 34, 86])
        self.assertEqual(out, view_update([entry(1, 500, [op(3, b"loc"), op(34, b"arb")]),
                                           entry(0, 0, [op(86, b"time")])]))
        same, dropped = pbwire.filter_view_update(update, {999})
        self.assertEqual((same, dropped), (update, 0))
        self.assertEqual(pbwire.filter_view_update(view_update([entry(4, 1, [op(21)])]), {21}), (b"", 1))
        with self.assertRaises(pbwire.WireError):
            pbwire.filter_view_update(b"\x0a\x05abc", {21})

    def test_build_set_sim_active(self):
        data = pbwire.build_set_sim_active(1, 0x1234567890)
        self.assertEqual(data, view_update([entry(4, 1, [op(21, pbwire.varint_field(1, 0x1234567890))])]))
        self.assertEqual(pbwire.view_update_op_types(data), [21])


if __name__ == "__main__":
    unittest.main()
