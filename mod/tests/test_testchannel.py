"""The test channel (testchannel.py): a tool reads the game's state, compares host and players and triggers a
buy mode."""
import json
import os
import struct
import sys
import tempfile
import types
import unittest

sys.dont_write_bytecode = True
_HERE = os.path.dirname(os.path.abspath(__file__))
for _path in (_HERE, os.path.dirname(_HERE)):
    if _path not in sys.path:
        sys.path.insert(0, _path)

from sims4friends_mod import gamehooks, pbwire, proto, record, runtime, testchannel, wire   # noqa: E402
import test_roles                    # noqa: E402

PLACE = [2.0, 0.0, 3.0, 0.0, 0.0, 0.0, 1.0]
ARMCHAIR = [["create", 777, 443087, 0, 1, 0], ["place", 777, [77, 0, 1], PLACE, 0, [0, 0], 0], ["funds", -160, 5]]




def location(x, y, z, parent=0):
    """The data of a SET_LOCATION as the game sends it (see testchannel._place)."""
    place = b"".join(pbwire.tag(n, pbwire.WT_FIXED32) + struct.pack("<f", v) for n, v in ((1, x), (2, y), (3, z)))
    surface = pbwire.varint_field(1, 77) + pbwire.varint_field(2, 0) + pbwire.varint_field(3, 1)
    return (pbwire.bytes_field(1, pbwire.bytes_field(1, place)) + pbwire.varint_field(5, parent) +
            pbwire.bytes_field(6, surface))


def created(obj_id, definition, x, y, z):
    first = pbwire.varint_field(1, pbwire.SET_LOCATION) + pbwire.bytes_field(2, location(x, y, z))
    data = pbwire.bytes_field(2, pbwire.bytes_field(1, first)) + pbwire.varint_field(3, definition)
    return pbwire.build_view_update(pbwire.MGR_OBJECT, obj_id, pbwire.OBJECT_CREATE, data)


def moved(obj_id, x, y, z, parent=0):
    return pbwire.build_view_update(pbwire.MGR_OBJECT, obj_id, pbwire.SET_LOCATION, location(x, y, z, parent))


def deleted(obj_id, manager=pbwire.MGR_OBJECT):
    return pbwire.build_view_update(manager, obj_id, pbwire.OBJECT_DELETE, b"\x0d\x00\x00\x00\x00")


def money(amount, household=4242):
    return pbwire.build_view_update(7, household, pbwire.SET_MONEY, pbwire.varint_field(1, amount) + pbwire.varint_field(2, 5))


def queue(kind, sim_id, *numbers):
    """A message about a Sim's queue as the game sends it (see testchannel.queue_changes)."""
    if kind == testchannel.QUEUE_REMOVE:
        entries = pbwire.bytes_field(2, b"".join(pbwire.write_varint(number) for number in numbers))
    else:
        entries = b"".join(pbwire.bytes_field(2, pbwire.varint_field(1, number)) for number in numbers)
    body = pbwire.varint_field(1, sim_id) + entries
    if kind == testchannel.QUEUE_VIEW:
        body = pbwire.bytes_field(1, body)
    operation = pbwire.varint_field(1, testchannel.UI_UPDATE) + pbwire.bytes_field(2, body) + pbwire.varint_field(3, kind)
    target = pbwire.bytes_field(1, pbwire.varint_field(1, pbwire.MGR_OBJECT) + pbwire.varint_field(2, sim_id))
    return pbwire.bytes_field(1, target + pbwire.bytes_field(2, pbwire.bytes_field(1, operation)))


class ChannelCase(test_roles.GameCase):
    def setUp(self):
        super().setUp()
        self.now = 100.0
        self.rt.clock = lambda: self.now
        # the fake world has no object manager: everything in it stands in the world and is shown
        services = sys.modules["services"]
        things = self.fake.things

        class Manager(object):
            def get_all(self):
                return list(things.values())
            values = get_all

            def __len__(self):
                return len(things)
        for thing in things.values():
            thing.visible_to_client = True
        services.object_manager = lambda: Manager()
        # what a Sim carries: the client has it, the world's manager does not
        self.carried = type("Carried", (), {"id": 601, "visible_to_client": True})()
        services.inventory_manager = lambda: type("Inventory", (), {"get_all": lambda self_: [self.carried]})()

    def send(self, payload=None, **request):
        """A tool's request -> the answers that came of it in this tick."""
        self.link.frames = []
        self.link.inbound.put(("frame", proto.KIND_TEST, proto.json_bytes(request) if payload is None else payload))
        return self.answers()

    def answers(self):
        self.fake.tick()
        found = [json.loads(data.decode("utf-8")) for frame in self.link.frames
                 for kind, data in proto.FrameReader().feed(frame) if kind == proto.KIND_TEST]
        self.link.frames = []
        return found

    def ask(self, payload=None, **request):
        answers = self.send(payload, **request)
        self.assertEqual(len(answers), 1, answers)
        return answers[0]


class CompareTest(ChannelCase):
    PEERS = [(0, "Hanna"), (1, "Ben"), (2, "Cem")]

    def become_host(self):
        self.link.session("host", 0, self.PEERS, test_channel=True)
        self.fake.tick()
        self.fake.finish_loading()
        save = {"guid": 1234, "slot_id": 1, "slot_name": "Slot_00000001", "zone": 77}
        for peer in (1, 2):
            self.link.control(peer, "hello", save=save, req=False)
            self.link.control(peer, "ready", save=save, epoch="p%d-1" % peer, ran=False)
            self.fake.tick()
        self.link.take()

    def test_the_host_asks_the_players_and_names_what_differs(self):
        self.become_host()
        self.rt.hooks.buy_closure([["create", 777, 443087, 0, 1, 0],
                                   ["place", 777, [77, 0, 1], [2.0, 0.0, 3.0, 0.0, 0.0, 0.0, 1.0], 0, [0, 0], 0]])()
        self.fake.things[777].visible_to_client = True
        self.fake.funds = 840
        self.fake.things[502].routing_component = object()      # walks by itself: its place is not compared
        self.fake.things[502].location = self.fake.things[777].location
        self.fake.client.selectable_sims[0].queue = Queue([types.SimpleNamespace(guid64=13378, id=7)])
        self.assertEqual(self.send(id=5, get="compare"), [])                  # the players are asked first
        asked = self.link.controls(kind="look")
        self.assertEqual([peer for peer, _m in asked], [1, 2])
        number = asked[0][1]["id"]
        self.assertIn("a comparison is running", self.ask(get="compare")["error"])
        same = {"objects": [[501, None], [502, [9.0, 9.0, 9.0]], [503, None], [601, None], [777, [2.0, 0.0, 3.0000001]]],
                "money": 840,
                "queues": [[100, [7, 2 ** 64 - 2]], [999, [5]]],      # the routing entry and a Sim not asked about
                "stream": {"gaps": 0, "not_taken": 0, "unread": 0}}
        self.link.control(1, "seen", id=number, **same)
        self.assertEqual(self.answers(), [])                                  # Cem has not answered yet
        self.link.control(2, "seen", id=number - 1, objects=[], money=1)      # an old answer does not count
        self.link.control(2, "seen", id=number, objects=[[501, None], [777, [2.0, 0.0, 9.0]], [888, None]],
                          money=1000, queues=[[100, [7, 8]]], stream={"gaps": 1, "not_taken": 0, "unread": 0})
        answer, = self.answers()
        self.assertEqual(answer, {"id": 5, "same": False, "zone": 77, "clock": True, "windows": [], "players": {"Ben": {}, "Cem": {
            "only_host": [[502, None], [503, None], [601, None]], "only_player": [888],
            "place": [[777, [2.0, 0.0, 3.0], [2.0, 0.0, 9.0]]], "money": [840, 1000], "queue": [[100, 8]],
            "stream": {"gaps": 1}}}})

    def test_the_host_records_by_itself_once_a_player_is_ready(self):
        with tempfile.TemporaryDirectory() as folder:
            self.rt.base_dir = folder
            self.become_host()
            recorder = self.rt.recorder
            self.assertTrue(os.path.basename(recorder.path).startswith(record.FILE_PREFIX))
            self.fake.game_send(self.rt.hooks.ids().view_update, created(777, 443087, 2.0, 0.0, 3.0))
            self.rt.stop_recording("test")
            made = [(obj_id, value) for _millis, _seq, records in record.read(recorder.path).batches
                    for _msg_id, data in records for kind, obj_id, value in testchannel.changes(data)
                    if kind == pbwire.OBJECT_CREATE]
        self.assertEqual(made, [(777, (443087, [2.0, 0.0, 3.0]))])

    def test_a_tool_has_told_for_a_while_what_happens_and_reads_the_state_of_the_hooks(self):
        self.become_host()
        hooks = self.ask(get="hooks")["hooks"]
        self.assertIn("parse_args", hooks["set"])
        self.assertIn("parse_args", hooks["active"])
        self.assertEqual((hooks["missing"], hooks["errors"]), ({}, {}))
        self.rt.hooks._install([("gone", "no.such.module", "", "f", None)])     # a hook a game patch took away
        self.rt.hooks._hook_error(self.rt.hooks.state(), "social_wait")
        hooks = self.ask(get="hooks")["hooks"]
        self.assertIn("ModuleNotFoundError", hooks["missing"].pop("gone"))
        self.assertEqual((hooks["missing"], hooks["errors"]), ({}, {"social_wait": 1}))
        self.rt.hooks.state()["missing"].clear()
        self.rt.hooks.state()["errors"].clear()

        self.assertIn("unknown events: dreams", self.ask(get="events", kinds=["dreams"])["error"])
        self.assertEqual(self.ask(id=3, get="events", kinds=["command", "message", "window"], seconds=9999),
                         {"id": 3, "events": ["command", "message", "window"], "seconds": testchannel.EVENTS_MAX})
        self.link.game(2, proto.CH_COMMAND, wire.encode_command(1, "interactions.choices", ("555",)))
        self.fake.tick()
        self.fake.game_send(40, b"dialog")
        self.fake.tick()
        events = [answer for answer in self.answers() if "event" in answer]
        self.assertIn({"event": "command", "who": "Cem", "text": "interactions.choices 555"}, events)
        self.assertIn({"event": "message", "to": 2, "msg": test_roles.PIE, "bytes": 7, "ops": []}, events)   # to Cem alone
        self.assertIn({"event": "message", "to": None, "msg": 40, "bytes": 6, "ops": []}, events)
        self.link.busy = True                                                   # the players' stream comes first
        self.fake.game_send(40, b"dialog")
        self.fake.tick()
        self.assertEqual([answer for answer in self.answers() if "event" in answer], [])
        self.link.busy = False
        self.now += testchannel.EVENTS_MAX + 1                                  # over by itself
        self.fake.game_send(40, b"dialog")
        self.fake.tick()
        self.assertEqual(self.answers(), [])
        self.assertIsNone(self.rt.events)
        self.ask(get="events", kinds=["message"])
        self.assertEqual(self.ask(get="events"), {"id": None, "events": [], "seconds": 0})      # off on request
        self.assertIsNone(self.rt.events)

    def test_who_has_the_switch_off_or_does_not_answer_is_named(self):
        self.become_host()
        self.send(id=1, get="compare")
        number = self.link.controls(kind="look")[0][1]["id"]
        self.link.control(1, "seen", id=number, off=True)
        self.assertEqual(self.answers(), [])
        self.now += testchannel.COMPARE_WAIT + 1
        answer, = self.answers()
        self.assertEqual(answer["players"], {"Ben": {"off": True}, "Cem": {"error": "no answer"}})
        self.assertFalse(answer["same"])
        self.link.take()
        self.send(id=2, get="compare")                                        # the next one is asked anew
        self.assertEqual(self.link.controls(kind="look")[0][1]["id"], number + 1)

    def test_alone_there_is_nobody_to_compare_with_and_a_player_does_not_compare(self):
        self.link.session("host", 0, [(0, "Hanna")], test_channel=True)
        self.fake.tick()
        self.fake.finish_loading()
        self.assertEqual(self.ask(id=1, get="compare"), {"id": 1, "players": {}, "same": True, "zone": 77, "clock": True, "windows": []})
        self.link.session("client", 2, [(0, "Hanna"), (2, "Cem")], test_channel=True)
        self.fake.tick()
        self.assertIn("only the host compares", self.ask(get="compare")["error"])


class ShownTest(ChannelCase):
    """What a player's client was given: the table behind a player's answers."""
    PEERS = [(0, "Hanna"), (2, "Cem")]

    def become_client(self, test_channel=True):
        self.link.session("client", 2, self.PEERS, test_channel=test_channel)
        self.fake.tick()
        self.fake.finish_loading()
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False, accepted=True)
        self.fake.tick()
        self.link.take()

    def stream(self, *messages):
        self.seq = getattr(self, "seq", -1) + 1
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(self.seq, [(test_roles.VIEW, m) for m in messages]))
        self.fake.tick()

    def seen(self):
        self.link.control(0, "look", id=9)
        self.fake.tick()
        (peer, message), = self.link.controls(kind="seen")
        self.link.take()
        self.assertEqual((peer, message["id"]), (0, 9))
        return message

    def test_the_table_starts_with_the_own_world_and_follows_the_hosts_stream(self):
        self.fake.client.selectable_sims[1].queue = Queue([types.SimpleNamespace(guid64=1, id=5)])
        self.become_client()
        self.assertEqual(self.seen()["objects"], [[501, None], [502, None], [503, None], [601, None]])
        self.stream(created(777, 443087, 2.0, 0.0, 3.0), deleted(502), deleted(503, manager=7), money(840),
                    money(20609, household=5555))       # another household's money, as after the host's travel map
        seen = self.seen()
        self.assertEqual(seen["objects"], [[501, None], [503, None], [601, None], [777, [2.0, 0.0, 3.0]]])
        self.assertEqual((seen["money"], seen["stream"]), (840, {"gaps": 0, "not_taken": 0, "unread": 0}))
        self.link.control(0, "hello", save=self.rt.hooks.save_info(), req=True)     # the host loaded anew:
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False, accepted=True)
        self.fake.tick()                                                            # the table is kept
        self.link.take()
        self.stream(moved(777, 5.0, 0.0, 3.0), moved(999, 1.0, 1.0, 1.0), moved(501, 0.0, 0.0, 0.0, parent=503))
        self.assertEqual(self.seen()["objects"], [[501, None], [503, None], [601, None], [777, [5.0, 0.0, 3.0]]])
        self.stream(created(777, 443088, 6.0, 0.0, 3.0), b"\x0a\x05broken")   # shown anew; the rest is counted
        seen = self.seen()
        self.assertEqual((seen["objects"][3], seen["stream"]["unread"]), ([777, [6.0, 0.0, 3.0]], 1))
        self.assertIn((1, test_roles.VIEW, b"\x0a\x05broken"), self.fake.sent)  # and still goes to the client
        view, add, update, remove, empty = (testchannel.QUEUE_VIEW, testchannel.QUEUE_ADD, testchannel.QUEUE_UPDATE,
                                            testchannel.QUEUE_REMOVE, testchannel.QUEUE_EMPTY)
        self.assertEqual(seen["queues"], [[101, [5]]])                         # the own game's until the host sends it
        self.stream(queue(empty, 101), queue(view, 101, 7, 8), queue(add, 102, 9), queue(update, 102, 9),
                    queue(add, 101, 2 ** 64 - 2), queue(remove, 101, 8, 2 ** 64 - 2), queue(add, 103, 4))
        self.assertEqual(self.seen()["queues"], [[101, [7]], [102, [9]], [103, [4]]])
        self.stream(queue(empty, 102), queue(remove, 103, 4))
        self.assertEqual(self.seen()["queues"], [[101, [7]]])
        self.rt.client._lend([], [501])                 # what the mod itself takes from the client's screen
        self.assertEqual([obj_id for obj_id, _place in self.seen()["objects"]], [503, 601, 777])
        self.stream(created(501, 1, 0.0, 0.0, 0.0))
        # a tool at the player reads the same table, not the own world that stands still
        state = self.ask(get="state")
        self.assertEqual((state["role"], state["money"], state["shown"]), ("client", 840, [501, 503, 601, 777]))
        self.assertEqual(self.ask(get="objects", ids=[777, 503])["objects"], [[777, None, [6.0, 0.0, 3.0]]])

    def test_the_table_and_a_recording_beside_it_last_as_long_as_the_world(self):
        with tempfile.TemporaryDirectory() as folder:
            self.rt.base_dir = folder
            self.become_client()
            path = self.rt.recorder.path
            self.stream(created(777, 443087, 2.0, 0.0, 3.0))
            self.fake.execute("interactions.choices", "55")             # the player's own clicks are kept too,
            self.fake.execute("interactions.has_choices", "55")         # the routine ones of the mouse are not
            self.assertEqual([text for _millis, text in record.read(path).commands], ["interactions.choices 55"])
            self.link.inbound.put(("down", "launcher gone"))            # the launcher is gone for a moment
            self.fake.tick()
            self.assertEqual(self.rt.role, proto.ROLE_IDLE)
            self.seq = -1
            self.become_client()                                        # and back: the client still shows the armchair
            self.assertIn([777, [2.0, 0.0, 3.0]], self.seen()["objects"])
            self.assertEqual(self.rt.recorder.path, path)
            self.stream(moved(777, 5.0, 0.0, 3.0))
            self.rt._world_lost()                                       # a new world: a new table, the file is closed
            self.assertEqual((self.rt.client.shown, self.rt.recorder), (None, None))
            kept = [change for _millis, _seq, records in record.read(path).batches for _msg_id, data in records
                    for change in testchannel.changes(data)]
        self.assertEqual(kept, [(pbwire.OBJECT_CREATE, 777, (443087, [2.0, 0.0, 3.0])),
                                (pbwire.SET_LOCATION, 777, [5.0, 0.0, 3.0])])

    def test_the_answer_waits_until_all_that_came_before_is_played_in(self):
        self.become_client()
        self.rt.client.loading = "waiting"              # as behind a loading screen: the stream is not played in yet
        self.stream(created(777, 443087, 2.0, 0.0, 3.0))
        self.link.control(0, "look", id=3)
        self.fake.tick()
        self.assertEqual(self.link.controls(kind="seen"), [])
        self.rt.client.loading = None
        self.fake.tick()
        self.fake.tick()
        self.assertIn([777, [2.0, 0.0, 3.0]], self.link.controls(kind="seen")[0][1]["objects"])

    def test_without_the_switch_a_player_keeps_no_table_and_says_so(self):
        self.become_client(test_channel=False)
        self.stream(created(777, 443087, 2.0, 0.0, 3.0))
        self.assertIsNone(self.rt.client.shown)
        self.assertEqual(self.seen(), {"t": "seen", "id": 9, "off": True})
        self.assertEqual(self.send(get="state"), [])    # and its mod answers no tool


class Queue(list):
    running = None


class TestChannelTest(ChannelCase):
    def load(self, peers):
        self.link.session("host", 0, peers, test_channel=True)
        self.fake.tick()
        self.fake.finish_loading()

    def test_a_tool_reads_what_the_sims_run_and_have_queued(self):
        self.load([(0, "Hanna")])
        sims = self.fake.client.selectable_sims
        eat, mirror, wave = (types.SimpleNamespace(guid64=kind, id=number) for kind, number in ((13378, 7), (139512, 8), (9, 9)))
        sims[0].si_state.append(eat)
        sims[0].queue = Queue([mirror, wave])
        sims[0].queue.running = mirror                            # on its way to it: in the queue, as the running one
        sims[1].hidden = True                                     # at work: still asked
        got = self.ask(get="queues")["queues"]
        self.assertEqual(got[str(sims[0].sim_id)], [["runs", 13378, 7, "SimpleNamespace"], ["runs", 139512, 8, "SimpleNamespace"],
                                                    ["queued", 9, 9, "SimpleNamespace"]])
        self.assertEqual(got[str(sims[1].sim_id)], [])
        self.assertEqual(self.ask(get="queues", ids=[sims[1].sim_id])["queues"], {str(sims[1].sim_id): []})
        # what the block for Create a Sim asks: who runs it comes before who only has it queued
        sims[2].queue = Queue([types.SimpleNamespace(guid64=139512, id=20)])
        self.assertEqual(gamehooks.interaction_sims([139512]), [sims[0].sim_id])
        self.assertEqual(gamehooks.interaction_sims([9]), [sims[0].sim_id])
        self.assertEqual(gamehooks.interaction_sims([1]), [])

    def test_alone_a_tool_buys_moves_and_sells_and_reads_what_came_of_it(self):
        self.load([(0, "Hanna")])
        state = self.ask(id=1, get="state")
        self.assertEqual([state[key] for key in ("id", "role", "world", "zone", "money")], [1, "host", True, 77, 1000])

        self.rt.host.open_windows[13] = runtime.OpenWindow({0}, "question", 1, b"")   # what can hold a round up
        state = self.ask(get="state")
        self.assertEqual((state["clock"], state["windows"]), (True, [["13", "question", ["Hanna"]]]))
        del self.rt.host.open_windows[13]

        bought = self.ask(id=2, do="buy", steps=ARMCHAIR)
        self.assertEqual((bought["id"], bought.get("error")), (2, None))
        self.assertIn("777 created", bought["done"])
        self.assertEqual(self.ask(get="state")["money"], 840)
        self.assertEqual(self.ask(get="objects", ids=[777, 999])["objects"], [[777, 443087, PLACE[:3]]])

        there = [5.0] + PLACE[1:]
        self.assertIn("777 moved", self.ask(do="buy", steps=[["move", 777, [77, 0, 1], there, 0, [0, 0], 0]])["done"])
        self.assertEqual(self.ask(get="objects", ids=[777])["objects"][0][2], there[:3])

        self.ask(do="buy", steps=[["funds", 128, 6], ["destroy", 777]])
        self.assertEqual(self.ask(get="objects", ids=[777])["objects"], [])
        self.assertEqual(self.ask(get="state")["money"], 968)

    def test_what_cannot_be_done_is_answered_with_the_reason(self):
        self.load([(0, "Hanna")])
        self.fake.buy_calls[:] = []
        dear = self.ask(id=7, do="buy", steps=[["create", 778, 1, 0, 1, 0], ["funds", -5000, 5]])
        self.assertEqual(dear["id"], 7)
        self.assertIn("Not enough money", dear["error"])
        self.assertIn("malformed buy", self.ask(do="buy", steps=[["steal", 1]])["error"])
        self.assertIn("unknown request", self.ask(do="dance")["error"])
        self.assertIn("unknown request", self.ask(get="secrets")["error"])
        self.assertEqual(self.ask(payload=b"no json")["id"], None)
        self.assertEqual(self.fake.buy_calls, [])

    def test_with_others_in_the_session_a_tool_only_reads(self):
        self.load([(0, "Hanna"), (1, "Ben")])
        self.fake.buy_calls[:] = []
        self.assertIn("read only, others are in the session: Ben", self.ask(do="buy", steps=ARMCHAIR)["error"])
        self.assertEqual(self.fake.buy_calls, [])
        self.assertEqual(self.ask(get="state")["money"], 1000)
        self.assertIn("read only", self.ask(do="command", text="sims.modify_in_cas")["error"])
        self.link.session("host", 0, [(0, "Hanna"), (1, "Ben")], test_channel=True, simulated=True)   # a test's script
        self.fake.tick()
        self.assertNotIn("error", self.ask(do="buy", steps=[["funds", -10, 5]]))
        self.assertEqual(self.ask(get="state")["money"], 990)

    def test_a_tool_runs_a_command_as_the_host_players_own_and_reads_which_sims_are_there(self):
        self.load([(0, "Hanna")])
        self.assertEqual(self.ask(do="command", text="sims.modify_gender_in_cas 139512"), {"id": None, "done": "None"})
        self.assertEqual(self.fake.executed[-1][:2], ("sims.modify_gender_in_cas", ("139512",)))
        self.assertIn("unknown command: no.such", self.ask(do="command", text="no.such 1")["error"])
        self.assertIn("unknown command", self.ask(do="command")["error"])
        sims = self.fake.client.selectable_sims
        sims[1].hidden = True
        sims[2].situations = [types.SimpleNamespace()]
        there = dict((sim_id, facts) for sim_id, _name, facts in self.ask(get="sims")["sims"])
        self.assertEqual(self.ask(get="sims")["sims"][0][:2], [100, "Sim0 Test"])
        self.assertEqual(there[101], {"household": True, "hidden": True, "situations": []})
        self.assertEqual(there[102], {"household": True, "hidden": False, "situations": ["SimpleNamespace"]})

    def test_a_player_only_reads_and_without_a_world_there_is_little_to_read(self):
        self.assertEqual(self.send(get="state"), [])                       # no launcher with the switch on
        self.link.session("idle", 0, [], test_channel=True)
        self.assertEqual(self.ask(get="state"), {"id": None, "role": "idle", "world": False, "zone": None})
        self.assertIn("no world is loaded", self.ask(get="objects")["error"])
        self.assertIn("no world is loaded", self.ask(do="buy", steps=ARMCHAIR)["error"])
        self.fake.finish_loading()                                         # playing alone, without a session
        self.assertIn("read only, this game is not the host", self.ask(do="buy", steps=ARMCHAIR)["error"])
        self.link.session("client", 2, [(2, "Cem")], test_channel=True)    # whatever the list of players says
        self.fake.tick()
        self.assertIn("read only, this game is not the host", self.ask(do="buy", steps=ARMCHAIR)["error"])
        self.assertEqual(self.ask(get="state")["role"], "client")
        self.assertEqual(self.fake.buy_calls, [])


if __name__ == "__main__":
    unittest.main()
