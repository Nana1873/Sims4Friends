# Player-role buy test: plays the host's recording (buy.bin) and answers the player's buy mode like a host
# would: for a bought object it sends the host's OBJECT_CREATE and the following ops of the armchair the host
# bought in the recording, under the player's object id. Shows whether the buyer's game takes the host's create
# for an id it made itself. Arguments: sims4friends.json recording log [armchair id in the recording]
import struct
import sys, os; sys.path.insert(0, "mod/tools"); sys.dont_write_bytecode = True
import replay_host as rh
from sims4friends_mod import record, proto, wire, pbwire as p, gamehooks
port, token = proto.read_mod_config(sys.argv[1]); rec = record.read(sys.argv[2])
ARMCHAIR = int(sys.argv[4]) if len(sys.argv) > 4 and sys.argv[4] else None    # default: the first object made


def channel_object(entry):
    for n, w, v, _s, _e in p.fields(entry):
        if n == 1 and w == p.WT_BYTES:
            for n2, w2, v2, _a, _b in p.fields(v):
                if n2 == 1 and w2 == p.WT_BYTES:
                    return dict((a, b) for a, _w, b, _x, _y in p.fields(v2)).get(2)


def first_created():
    for _ms, _seq, records in rec.batches:
        for msg_id, data in records:
            for op, entry in p.view_update_operations(data):
                if p.operation_type(op) == 41:
                    return channel_object(entry)
    return None


def armchair_ops():
    """The armchair's first batch of operations in the recording: (type, data) in order."""
    for _ms, _seq, records in rec.batches:
        found = []
        for msg_id, data in records:
            for op, entry in p.view_update_operations(data):
                if channel_object(entry) == ARMCHAIR:
                    fields = dict((n, v) for n, _w, v, _s, _e in p.fields(op))
                    found.append((p.operation_type(op), bytes(fields.get(2, b""))))
        if any(t == 41 for t, _d in found):
            return found
    return []


if ARMCHAIR is None:
    ARMCHAIR = first_created()
OPS = armchair_ops()
if not OPS:
    sys.exit("buy_answer: the host creates nothing in %s (run buy_test.sh with sims4friends.record on first)" % sys.argv[2])


def _floats(data):
    return [struct.unpack("<f", struct.pack("<I", v) if isinstance(v, int) else bytes(v))[0]
            for _n, _w, v, _s, _e in p.fields(data)]


def armchair_kind_and_place():
    """The armchair's object type (field 3 of its OBJECT_CREATE) and its last place in the recording."""
    kind = next((v for t, d in OPS if t == 41 for n, _w, v, _s, _e in p.fields(d) if n == 3), 443087)
    place = [491.0413, 150.2508, 479.1026, 0.0, -0.382683, 0.0, 0.92388]
    for _ms, _seq, records in rec.batches:
        for msg_id, data in records:
            for op, entry in p.view_update_operations(data):
                if channel_object(entry) == ARMCHAIR and p.operation_type(op) == 3:
                    fields = dict((n, v) for n, _w, v, _s, _e in p.fields(op))
                    where = dict((n, v) for n, _w, v, _s, _e in p.fields(bytes(fields.get(2, b""))))
                    transform = dict((n, v) for n, _w, v, _s, _e in p.fields(where[1]))
                    place = _floats(transform[1]) + (_floats(transform[2]) if 2 in transform else [0.0, 0.0, 0.0, 1.0])
    return kind, place


KIND, PLACE = armchair_kind_and_place()
print("recorded armchair: %s" % ARMCHAIR, flush=True)
print("armchair type %s at %s" % (KIND, [round(x, 4) for x in PLACE]), flush=True)


def _host_ops(path, wanted, obj_id=37180694367043999):
    """The operations buy_test.sh's host sent for its armchair, in the first update that has `wanted` among them."""
    try:
        b = open(path, "rb").read()
    except OSError:
        return []
    i = 0
    while i < len(b):
        n = struct.unpack("<I", b[i:i + 4])[0]
        d = b[i + 4:i + 4 + n]
        i += 4 + n
        ops = [(p.operation_type(op), bytes(dict((f, v) for f, _w, v, _s, _e in p.fields(op)).get(2, b"")))
               for op, entry in p.view_update_operations(d) if p.entry_object_id(entry) == obj_id]
        if any(kind == wanted for kind, _d in ops):
            return ops
    return []


_ANSWERS = os.path.join(os.path.dirname(sys.argv[2]), "buy-host-answer.bin")
MOVE_OPS = _host_ops(_ANSWERS, 80)                    # OBJECT_RESET
GONE_OPS = _host_ops(_ANSWERS, 1) or [(1, b"")]       # OBJECT_DELETE
print("answer to a move: %s" % [k for k, _d in MOVE_OPS], flush=True)


def _place(surface, numbers):
    """A SET_LOCATION (3) as the host's world sends it: the place from a buy step."""
    f32 = lambda n, v: p.tag(n, 5) + struct.pack("<f", v)
    transform = p.bytes_field(1, b"".join(f32(i + 1, numbers[i]) for i in range(3))) + \
        p.bytes_field(2, b"".join(f32(i + 1, numbers[3 + i]) for i in range(4)))
    return p.bytes_field(1, transform) + p.varint_field(5, 0) + p.bytes_field(
        6, p.varint_field(1, surface[0]) + p.varint_field(2, surface[1]) + p.varint_field(3, surface[2]))


class R(rh.ReplayHost):
    def _on_control(self, message):
        super()._on_control(message)
        if message.get("t") == "ready":
            self._lend()

    def _answer_drag(self, name, args):
        self._lend()
        if name != wire.BUY_COMMAND:
            return super()._answer_drag(name, args)
        self._answer_buy(args)

    def _lend(self):
        if not getattr(self, "lent", False):
            # As the host does for what its world made (HostCtl._tell_objects): the recorded armchair, so that
            # the player's buy mode can move and sell it. At its recorded place.
            self.lent = True
            zone = int(os.environ["HOME_ZONE"])
            self._control("lend", things=[[ARMCHAIR, KIND, 0, [[zone, 0, 1], PLACE]]], gone=[])
            self.log("armchair %s reported for buy mode" % ARMCHAIR)

    def _answer_buy(self, args):
        steps = wire.decode_buy(args)
        self.log("buy mode of the player: %s" % steps)
        vid = gamehooks.ids().view_update
        if any(s[0] == "create" for s in steps):
            self.buys = getattr(self, "buys", 0) + 1
        if getattr(self, "buys", 0) == 2 and any(s[0] == "create" for s in steps):
            # The second purchase: refused, as a host does when the money is not enough.
            self._control("done", seq=self.last_seq, result=wire.REFUSED + "Not enough money (test)", ms=0)
            self.log("answer: refused")
            return
        self._control("done", seq=self.last_seq, result=wire.DONE, ms=0)
        for step in steps:
            if step[0] == "move":
                # As a real host's world answers a move: the object's new place (SET_LOCATION, 3).
                obj_id = step[1]
                place = _place(step[2], step[3])
                # The whole answer of a real host to a move (buy_test.sh records it), the place from the step.
                ops = MOVE_OPS or [(3, place)]
                data = b"".join(p.build_view_update(1, obj_id, kind, place if kind == 3 else d) for kind, d in ops)
                self._send(proto.CH_STREAM, wire.encode_batch(self.seq, [(vid, data)]))
                self.seq += 1
                self.log("answer: new place of %d" % obj_id)
            if step[0] == "destroy":
                # Without it the sold object comes back on the screen, unknown to the game ("object not found").
                data = b"".join(p.build_view_update(1, step[1], kind, d) for kind, d in GONE_OPS)
                self._send(proto.CH_STREAM, wire.encode_batch(self.seq, [(vid, data)]))
                self.seq += 1
                self.log("answer: %d deleted" % step[1])
            if step[0] == "create":
                obj_id = step[1]
                # The recorded armchair's operations, but at the place the player chose, as a real host answers.
                spot = next((_place(s[2], s[3]) for s in steps if s[0] == "place" and s[1] == obj_id), None)
                data = b"".join(p.build_view_update(1, obj_id, t, spot if (t == 3 and spot) else d) for t, d in OPS)
                self._send(proto.CH_STREAM, wire.encode_batch(self.seq, [(vid, data)]))
                self.seq += 1
                self.log("answer: %d operations of the armchair under %d (%s)" % (len(OPS), obj_id, [t for t, _d in OPS]))


R(rec, token, port=port, speed=1.0, log=rh.Log(sys.argv[3], echo=False), any_save=True).run()
