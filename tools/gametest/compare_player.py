# compare_player.py <sims4friends.json> <recording> <log> [speed]: the player's half of the comparison (testchannel.py).
# Plays the host's recording to the game as player, with the developer switch on, and keeps a table of its own of
# what it sent: started with what the player's mod says its client has (asked before the first batch), then fed with
# every batch. Every 15 s and at the end it asks like a host ("look") and holds the player's answer against that
# table with the host's own comparer. So it shows whether the player's table starts from its real world and follows
# what is played into its client, message for message. The last line of the log says "all there" or "WRONG".
import sys, time, types, collections
sys.path.insert(0, "mod/tools"); sys.dont_write_bytecode = True
import replay_host as rh
from sims4friends_mod import gamehooks, pbwire, proto, record, testchannel, wire

LOOK_EVERY = 15.0


class Comparing(rh.ReplayHost):
    table = None            # testchannel.Shown: what this host sent, on top of what the player started with
    held = None             # the player's "ready", until its table is known
    asked = None            # (number, time) of the "look" the player has not answered yet
    answers = None
    looks = wrong = 0
    last_look = 0.0
    done = False

    def _ask(self, key, **request):
        self.sock.sendall(proto.json_frame(proto.KIND_TEST, dict(request, id=key)))

    def _on_frame(self, kind, payload):
        if kind != proto.KIND_TEST:
            return super()._on_frame(kind, payload)
        answer = proto.parse_json(payload, "Test")
        self.answers[answer.get("id")] = answer
        if self.held is not None and "state" in self.answers and "objects" in self.answers:
            state, things = self.answers["state"], self.answers["objects"].get("objects") or []
            hooks = types.SimpleNamespace(objects_shown=lambda: state.get("shown") or (),
                                          lend_things=lambda ids: [[t[0], t[1], 0, [None, t[2]]] for t in things])
            self.table = testchannel.Shown(hooks, state)
            self.log("The player's table at the start: %d objects, %d with a place, money %s (role %s)" % (
                len(self.table.places), len(things), state.get("money"), state.get("role")))
            if state.get("error") or self.answers["objects"].get("error") or not self.table.places:
                self._wrong("the player's mod does not answer the test channel: %s" % (self.answers,))
            ready, self.held = self.held, None
            super()._on_control(ready)
        elif answer.get("id") == "end":
            # a tool at the player reads the table, not the player's own world that stands still
            ok = answer.get("money") == self.table.money and answer.get("shown") == sorted(self.table.places)
            self.log("State at the player through the test channel: money %s, %d objects: %s" % (
                answer.get("money"), len(answer.get("shown") or ()), "as sent" if ok else "NOT as sent"))
            self.wrong += 0 if ok else 1
            self.log("comparison at the player: %s" % ("WRONG (%d)" % self.wrong if self.wrong else "all there"))

    def _wrong(self, text):
        self.wrong += 1
        self.log("WRONG: %s" % text)

    def _on_control(self, message):
        kind = message["t"]
        if kind == "ready" and not (self.streaming and message.get("epoch") == self.epoch):
            # A new activation: the player's mod has just made its table. Ask for it before anything is played.
            self.streaming, self.held, self.answers, self.asked = False, message, {}, None
            self._ask("state", get="state")
            self._ask("objects", get="objects")
        elif kind == "seen":
            self._on_seen(message)
        else:
            super()._on_control(message)

    def _send(self, channel, data):
        if channel == proto.CH_STREAM and self.table is not None:
            for msg_id, update in wire.decode_batch(data)[1]:
                if msg_id == gamehooks.ids().view_update:
                    self.table.note(bytes(update))
        super()._send(channel, data)

    def _send_due(self):
        if self.asked is not None:
            if time.monotonic() - self.asked[1] > 20:
                self._wrong("no answer to look %d" % self.asked[0])
                self.asked = None
            return      # nothing is sent while the player is asked: its answer is about what was sent before
        super()._send_due()
        if self.streaming and not self.done and (self.finished or time.monotonic() - self.last_look > LOOK_EVERY):
            self.looks += 1
            self.last_look = time.monotonic()
            self.asked = (self.looks, self.last_look)
            self.done = self.finished
            self._control("look", id=self.looks)

    def _on_seen(self, message):
        if self.asked is None or message.get("id") != self.asked[0]:
            return
        waited, self.asked = time.monotonic() - self.asked[1], None
        table = self.table
        mine = {"ids": set(table.places), "money": table.money,
                "things": dict((i, [i, None, place]) for i, place in table.places.items() if place is not None)}
        found = testchannel._differences(mine, message)
        theirs = dict((int(i), place) for i, place in message.get("objects") or ())
        unknown = sorted(i for i, place in table.places.items() if place is not None and theirs.get(i) is None)
        self.log("look %d after %d of %d batches, answer after %d ms: %d objects, %d with a place, money %s: %s" % (
            message["id"], self.index, len(self.recording.batches), waited * 1000, len(theirs),
            sum(1 for place in theirs.values() if place is not None), message.get("money"),
            "differs: %s" % str(found)[:1500] if found else "same"))
        if found:
            self.wrong += 1
        if unknown:
            self._wrong("places the player's table lacks: %s" % unknown[:20])
        if self.done:
            self._ask("end", get="state")


def summary(recording):
    """What the recording does to the table, for the log: objects made and removed, the last money."""
    count, money = collections.Counter(), None
    for _millis, _seq, records in recording.batches:
        for msg_id, data in records:
            if msg_id != gamehooks.ids().view_update:
                continue
            for op, _entry in pbwire.view_update_operations(data):
                kind = pbwire.operation_type(op)
                count[kind] += 1
                if kind == pbwire.SET_MONEY:
                    money = testchannel._first(testchannel._first(op, 2), 1)
    return "%d objects made, %d removed, %d places, last money %s" % (
        count[pbwire.OBJECT_CREATE], count[pbwire.OBJECT_DELETE], count[pbwire.SET_LOCATION], money)


if __name__ == "__main__":
    port, token = proto.read_mod_config(sys.argv[1])
    rec = record.read(sys.argv[2])
    log = rh.Log(sys.argv[3], echo=False)
    log("The recording: %s" % summary(rec))
    Comparing(rec, token, port=port, speed=float(sys.argv[4]) if sys.argv[4:] else 1.0, log=log, any_save=True, test_channel=True).run()
