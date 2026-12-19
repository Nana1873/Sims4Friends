import base64
import gc
import importlib
import json
import os
import queue
import sys
import tempfile
import time
import types
import unittest
from unittest import mock
import weakref

# Works as "python -I -m unittest" (from mod/, package "tests") and as
# "python -I -m unittest discover -s tests" (top-level modules): mod/ and
# tests/ are put on sys.path here and nothing is imported relatively. No
# bytecode either: a sims4friends_mod/__pycache__ would end up in the .ts4script.
sys.dont_write_bytecode = True
_HERE = os.path.dirname(os.path.abspath(__file__))
for _path in (_HERE, os.path.dirname(_HERE)):
    if _path not in sys.path:
        sys.path.insert(0, _path)

from sims4friends_mod import boot, gamehooks, log, pbwire, proto, record, rules, runtime, wire   # noqa: E402

import fakegame                                     # noqa: E402
from fakegame import entry, op, view_update         # noqa: E402

VIEW = 11
PIE = 6


class FakeLink(object):
    busy = False        # crowded(): the queue to the launcher is more than half full
    def crowded(self):
        return self.busy

    def __init__(self):
        self.inbound = queue.Queue()
        self.out = []
        self.frames = []          # other frames to the launcher (ModState)
        self.order = []           # ("game", channel) / ("frame",) in send order
        self.fail = False

    def send_game(self, peer, channel, data=b""):
        if self.fail:
            return False
        self.out.append((peer, channel, bytes(data)))
        self.order.append(("game", channel))
        return True

    def send(self, frame):
        if self.fail:
            return False
        self.frames.append(bytes(frame))
        self.order.append(("frame",))
        return True

    # helpers for the tests
    def session(self, role, peer_id, peers, locked=False, expected=(), **more):
        obj = {"role": role, "peer_id": peer_id,
               "peers": [{"id": i, "name": n} for i, n in peers], "save_slot": "",
               "locked": locked, "expected": list(expected)}
        obj.update(more)
        self.inbound.put(("frame", proto.KIND_SESSION, proto.json_bytes(obj)))

    def mod_states(self):
        """ModState frames sent so far, decoded; clears them."""
        states = []
        for frame in self.frames:
            reader = proto.FrameReader()
            (kind, payload), = reader.feed(frame)
            assert kind == proto.KIND_MOD_STATE, kind     # nothing else goes this way
            states.append(json.loads(payload.decode("utf-8")))
        self.frames = []
        return states

    def game(self, source, channel, data):
        self.inbound.put(("frame", proto.KIND_GAME, proto.game_payload(source, channel, data)))

    def control(self, source, kind, **fields):
        self.game(source, proto.CH_CONTROL, wire.encode_control(kind, **fields))

    def take(self, channel=None, peer=None):
        hit = [m for m in self.out if (channel is None or m[1] == channel) and (peer is None or m[0] == peer)]
        self.out = [m for m in self.out if m not in hit]
        return hit

    def controls(self, peer=None, kind=None):
        found = [(p, json.loads(d.decode("utf-8"))) for p, c, d in self.out
                 if c == proto.CH_CONTROL and (peer is None or p == peer)]
        return [(p, m) for p, m in found if kind is None or m["t"] == kind]


class GameCase(unittest.TestCase):
    def setUp(self):
        self.fake = fakegame.install()
        self.addCleanup(fakegame.uninstall)     # also when setUp itself fails
        gamehooks.reset_caches()
        self.notes = []
        self._orig_notification = gamehooks.show_notification

        def show_notification(text, title="Sims4Friends"):
            # like the real one: ends up in omega.send for the local client
            self.notes.append(text)
            sys.modules["omega"].send(self.fake.client.id, 41, text.encode("utf-8"))
            return True
        gamehooks.show_notification = show_notification
        self.assertIsNone(gamehooks.install_hooks())
        self.link = FakeLink()
        self.rt = runtime.Runtime(self.link, version="test")
        self.rt.budget_clock = lambda: 0.0      # a slow PC must not change what one tick handles
        self.rt.attach()
        gamehooks.register_console_commands(self.rt.console_commands())

    def tearDown(self):
        gamehooks.show_notification = self._orig_notification
        fakegame.uninstall()
        gamehooks.reset_caches()
        self.fake = None
        self.rt = None
        gc.collect()

    def sent_ids(self):
        return [m[1] for m in self.fake.sent]

    def noted(self, fragment):
        return any(fragment in n for n in self.notes)


class HookTest(GameCase):
    def test_idle_passes_everything_through(self):
        fake = self.fake
        self.assertEqual(self.rt.role, "idle")
        fake.tick(3)
        self.assertEqual(fake.ticks, 3)
        fake.game_send(VIEW, b"vu")
        self.assertEqual(fake.sent, [(1, VIEW, b"vu")])
        fake.execute("interactions.choices", "55")
        fake.execute("persistence.save_game")
        self.assertEqual([e[0] for e in fake.executed], ["interactions.choices", "persistence.save_game"])
        self.assertEqual(fake.zone.on_loading_screen_animation_finished(), "original-result")
        self.assertEqual(self.link.out, [])
        self.assertNotIn("send", gamehooks.state()["handlers"])
        self.assertNotIn("parse_args", gamehooks.state()["handlers"])
        self.assertEqual(fake.game_clock.clock_speed, 1)
        fake.sent[:] = []
        self.assertEqual(fake.leave_zone([(VIEW, b"bye")]), "teardown-result")
        self.assertEqual(fake.sent, [(1, VIEW, b"bye")])
        self.assertEqual(self.link.out, [])

    def test_the_time_budget_of_a_tick(self):
        """SEEN (16.12.): measured with a clock of 15.6 ms steps, a tick stopped after its first message at random."""
        self.assertLess(time.get_clock_info("perf_counter").resolution, 0.0001)
        self.assertIs(runtime.Runtime.budget_clock, time.perf_counter)
        now, handled = [0.0], []
        self.rt.budget_clock = lambda: now[0]

        def handle(item):
            handled.append(item)
            now[0] += runtime.DRAIN_BUDGET * 0.4
        self.rt._handle = handle
        for number in range(5):
            self.link.inbound.put(number)
        self.fake.tick()
        self.assertEqual(handled, [0, 1, 2])            # over the budget: the rest waits, in order
        self.fake.tick()
        self.assertEqual(handled, [0, 1, 2, 3, 4])

    def test_idle_role_does_not_scan_the_games_objects(self):
        # Without a session the mod must not cost anything: the pass over all
        # objects of the game (gc) only happens once a role is taken.
        scans = []
        original = gamehooks.scan_commands

        def counting(refreeze=False):
            scans.append(self.rt.role)
            return original(refreeze)
        gamehooks.scan_commands = counting
        self.addCleanup(setattr, gamehooks, "scan_commands", original)
        self.fake.finish_loading()
        self.fake.tick()
        self.assertEqual((self.rt.role, self.rt.world_ready, scans), ("idle", True, []))
        self.link.session("host", 0, [(0, "Hanna"), (1, "Ben")])
        self.fake.tick()
        self.assertEqual(scans, ["host"])                   # role taken in a loaded world
        self.fake.zone = sys.modules["zone"].Zone(78)
        self.fake.finish_loading()
        self.assertEqual(scans, ["host", "host"])           # and once per world load
        self.link.session("idle", 0, [])
        self.fake.tick()
        self.fake.zone = sys.modules["zone"].Zone(79)
        self.fake.finish_loading()
        self.assertEqual(scans, ["host", "host"])

    def test_hooks_install_exactly_once_even_after_reload(self):
        fake = self.fake
        first = sys.modules["omega"].send
        self.assertIsNone(gamehooks.install_hooks())
        self.assertIs(sys.modules["omega"].send, first)
        importlib.reload(gamehooks)
        gamehooks.show_notification = lambda text, title="Sims4Friends": True
        self.assertIsNone(gamehooks.install_hooks())
        self.assertIs(sys.modules["omega"].send, first)
        self.assertFalse(hasattr(first._sims4friends_original, "_sims4friends_hook"))
        for module, attr in (("game_services", "on_tick"), ("sims4.commands", "parse_args"),
                             ("sims4.commands", "is_command_available")):
            wrapper = getattr(sys.modules[module], attr)
            self.assertTrue(hasattr(wrapper, "_sims4friends_hook"))
            self.assertFalse(hasattr(wrapper._sims4friends_original, "_sims4friends_hook"))
        for attr in ("on_loading_screen_animation_finished", "on_teardown"):
            wrapper = getattr(sys.modules["zone"].Zone, attr)
            self.assertTrue(hasattr(wrapper, "_sims4friends_hook"))
            self.assertFalse(hasattr(wrapper._sims4friends_original, "_sims4friends_hook"))
        fake.tick()
        self.assertEqual(fake.ticks, 1)
        fake.game_send(VIEW, b"x")
        self.assertEqual(len(fake.sent), 1)
        # the handlers set before the reload are still the ones in use
        self.assertEqual(gamehooks.state()["handlers"]["tick"], self.rt.on_tick)

    def test_handler_errors_never_reach_the_game(self):
        fake = self.fake
        calls = []

        def boom(*args, **kwargs):
            calls.append(args)
            raise RuntimeError("handler broken")
        for key in ("send", "tick", "parse_args", "world_ready", "world_lost"):
            gamehooks.set_handler(key, boom)
        fake.tick()
        self.assertEqual(fake.ticks, 1)
        fake.game_send(VIEW, b"vu")
        self.assertEqual(fake.sent, [(1, VIEW, b"vu")])
        fake.execute("interactions.choices", "7")
        self.assertEqual(fake.executed[0][:2], ("interactions.choices", (7,)))
        self.assertEqual(fake.zone.on_loading_screen_animation_finished(), "original-result")
        self.assertEqual(fake.zone.loading_finished, 1)
        self.assertEqual(fake.leave_zone(), "teardown-result")
        self.assertEqual(fake.zone.teardowns, 1)
        self.assertGreaterEqual(len(calls), 5)
        self.assertEqual(set(gamehooks.state()["errors"]),
                         {"send", "tick", "parse_args", "world_ready", "world_lost"})

    def test_original_errors_propagate_once(self):
        fake = self.fake
        gamehooks.set_handler("send", lambda *a: True)
        count = []
        real = sys.modules["omega"]._send

        def counting(session_id, msg_id, data):
            count.append(session_id)
            return real(session_id, msg_id, data)
        sys.modules["omega"]._send = counting
        with self.assertRaises(KeyError):
            fake.game_send(VIEW, b"x", session_id=99)     # unknown session, like the game
        self.assertEqual(count, [99])
        with self.assertRaises(RuntimeError):
            fake.execute("broken.command")
        # a local command whose arguments do not parse fails exactly like without the mod
        gamehooks.set_handler("parse_args", lambda *a: None)
        with self.assertRaises(ValueError):
            fake.execute("interactions.choices", "not-a-number")
        self.assertIsNone(gamehooks.state()["pending"])
        self.assertEqual(fake.executed, [])
        # a forwarded (vetoed) one is the host's business: no local error, no local execution
        seen = []
        gamehooks.set_handler("parse_args", lambda spec, args, account: seen.append(args) or True)
        self.assertIsNone(fake.execute("interactions.choices", "not-a-number"))
        self.assertEqual(seen, [("not-a-number",)])
        self.assertEqual(fake.executed, [])
        self.assertIsNone(gamehooks.state()["pending"])
        # leaving the role drops a veto that was never consumed
        gamehooks.state()["pending"] = True
        gamehooks.set_handler("parse_args", None)
        fake.execute("camera.focus")
        self.assertEqual([e[0] for e in fake.executed], ["camera.focus"])

    def test_failing_handler_is_switched_off(self):
        def boom(*args):
            raise RuntimeError("x")
        gamehooks.set_handler("send", boom)
        for _ in range(gamehooks._ERROR_LIMIT + 5):
            self.fake.game_send(VIEW, b"x")
        self.assertNotIn("send", gamehooks.state()["handlers"])
        self.assertEqual(len(self.fake.sent), gamehooks._ERROR_LIMIT + 5)

    def test_command_hook_is_reapplied_when_the_game_overwrites_it(self):
        commands = sys.modules["sims4.commands"]
        seen = []

        def games_own(command_type):      # what server_commands/__init__ installs on import
            seen.append(command_type)
            return True
        commands.is_command_available = games_own
        self.fake.tick()
        self.assertEqual(getattr(commands.is_command_available, "_sims4friends_hook", None), "command_available")
        self.assertIs(commands.is_command_available._sims4friends_original, games_own)
        self.fake.tick(5)
        self.assertIs(commands.is_command_available._sims4friends_original, games_own)
        self.fake.execute("camera.focus")
        self.assertEqual(len(seen), 1)

    def test_missing_game_names_disable_the_mod(self):
        fakegame.uninstall()
        fake = fakegame.install()
        del sys.modules["omega"]._send
        original = sys.modules["omega"].send
        problem = gamehooks.install_hooks()
        self.assertIn("No hooks", problem)
        self.assertIs(sys.modules["omega"].send, original)
        self.assertFalse(hasattr(sys.modules["game_services"].on_tick, "_sims4friends_hook"))
        self.assertEqual(fake.ticks, 0)

    def test_command_scan_finds_commands_the_game_froze(self):
        # The real game freezes its start-up objects (gc.freeze), which hides
        # them from gc.get_objects(): seen on 1.130 as "0 Spielbefehle gefunden".
        import gc
        gamehooks._closures.clear()
        gamehooks._spec_names.clear()
        self.freeze()
        self.assertGreater(gamehooks.scan_commands(refreeze=True), 8)
        self.assertTrue(gamehooks.last_scan_info["thawed"])
        self.assertGreater(gc.get_freeze_count(), 0)                    # frozen again afterwards
        self.assertIsNotNone(gamehooks.command_closure("clock.request_pause"))

    def freeze(self):
        gc.freeze()
        self.addCleanup(gc.collect)     # runs after the unfreeze: drops this test's fake game
        self.addCleanup(gc.unfreeze)

    def register(self, name):
        commands = sys.modules["sims4.commands"]
        commands.Command(name, command_type=commands.CommandType.Live)(lambda _connection=None: None)

    def scan_lines(self):
        return [line for line in log.recent() if "game commands found" in line]

    def test_commands_registered_after_the_freeze_do_not_prevent_the_thaw(self):
        self.freeze()
        self.register("late.command")
        gamehooks.scan_commands()
        self.assertIsNotNone(gamehooks.command_closure("late.command"))
        self.assertIsNotNone(gamehooks.command_closure("clock.request_pause"))

    def test_scan_in_the_menu_keeps_the_world_collectable(self):
        class Node(object):
            pass
        self.freeze()
        zone, self.fake.zone = self.fake.zone, None                # main menu
        self.link.session("host", 0, [(0, "Hanna")])
        self.fake.tick()
        self.assertIsNotNone(gamehooks.command_closure("clock.request_pause"))
        self.assertGreater(gc.get_freeze_count(), 1000)            # the start-up objects are frozen again
        self.register("late.command")
        self.fake.zone = zone
        world = Node()
        world.me = world
        alive = weakref.ref(world)
        self.fake.finish_loading()
        self.assertIsNotNone(gamehooks.command_closure("late.command"))
        line = self.scan_lines()[-1]                               # known ones are not reported as lost
        self.assertIn(" %d game commands found (new 1, " % len(gamehooks._closures), line)
        self.assertIn("functions", line)
        self.assertIn("frozen", line)
        self.assertIn("thawed False", line)
        del world
        gc.collect()
        self.assertIsNone(alive())

    def test_scan_in_a_loaded_or_loading_world_does_not_freeze_it(self):
        self.freeze()
        log._recent.clear()                                        # a ring buffer: count from here
        self.link.session("host", 0, [(0, "Hanna")])               # the zone exists, loading is not finished
        self.fake.tick()
        self.assertEqual(self.scan_lines(), [])
        self.fake.finish_loading()
        self.assertEqual(gc.get_freeze_count(), 0)
        self.assertIsNotNone(gamehooks.command_closure("clock.request_pause"))
        self.assertIn("thawed True", self.scan_lines()[-1])

    def test_rescans_for_unknown_commands_are_throttled(self):
        walks = []
        original = gamehooks._scan_tracked
        self.addCleanup(setattr, gamehooks, "_scan_tracked", original)
        gamehooks._scan_tracked = lambda: walks.append(1) or (0, 0)
        for tenth in range(600):                                   # one minute, nothing is ever found
            gamehooks.command_name(object(), 1.0 + tenth / 10.0)
            gamehooks.command_closure("no.such", 1.0 + tenth / 10.0)
        self.assertLess(len(walks), 7)
        self.assertGreater(len(walks), 1)
        gamehooks._scan_tracked = original
        self.assertIsNotNone(gamehooks.command_closure("clock.request_pause", 200.0))

    def test_command_scan_finds_registered_commands(self):
        self.assertGreater(gamehooks.scan_commands(), 8)
        closure = gamehooks.command_closure("clock.request_pause")
        self.assertIs(closure, self.fake.commands["clock.pause"])       # alias shares the closure
        self.assertIsNone(gamehooks.command_closure("debug.hidden"))    # DebugOnly is never registered
        self.assertIsNotNone(gamehooks.command_closure("sims4friends.status"))


class BootTest(unittest.TestCase):
    def setUp(self):
        self.fake = fakegame.install()
        self.addCleanup(fakegame.uninstall)
        gamehooks.reset_caches()
        self.tmp = tempfile.TemporaryDirectory()
        self.module_file = os.path.join(self.tmp.name, "sims4friends.ts4script", "sims4friends_mod", "__init__.py")

    def tearDown(self):
        link = gamehooks.state().get("link")
        if link is not None:
            link.stop()
            link._thread.join(5)
        log.configure(None)
        fakegame.uninstall()
        gamehooks.reset_caches()
        self.tmp.cleanup()
        gc.collect()

    def test_base_dir(self):
        self.assertEqual(boot.base_dir(self.module_file), os.path.abspath(self.tmp.name))
        self.assertEqual(boot.base_dir(os.path.join(self.tmp.name, "x.zip", "sims4friends_mod", "__init__.pyc")),
                         os.path.abspath(self.tmp.name))
        self.assertEqual(boot.base_dir(os.path.join(self.tmp.name, "sims4friends_mod", "__init__.py")),
                         os.path.abspath(self.tmp.name))

    def test_kill_switch_installs_nothing(self):
        open(os.path.join(self.tmp.name, "sims4friends.off"), "w").close()
        original = sys.modules["omega"].send
        self.assertEqual(boot.start(self.module_file, "t"), "off")
        self.assertIs(sys.modules["omega"].send, original)
        self.assertFalse(hasattr(sys.modules["game_services"].on_tick, "_sims4friends_hook"))
        self.assertNotIn("sims4friends.status", self.fake.commands)
        self.assertIsNone(gamehooks.state().get("link"))
        with open(os.path.join(self.tmp.name, "sims4friends_mod.log"), encoding="utf-8") as handle:
            self.assertIn("switched off", handle.read())

    def test_start_installs_hooks_commands_and_log_once(self):
        self.assertEqual(boot.start(self.module_file, "t"), "started")
        wrapper = sys.modules["omega"].send
        self.assertEqual(wrapper._sims4friends_hook, "send")
        self.assertEqual(boot.start(self.module_file, "t"), "already")
        self.assertIs(sys.modules["omega"].send, wrapper)
        for name in ("sims4friends.status", "sims4friends.say", "sims4friends.ping", "sims4friends.go", "sims4friends.record"):
            self.assertIn(name, self.fake.commands)
        self.assertEqual(gamehooks.state()["runtime"].base_dir, os.path.abspath(self.tmp.name))   # for the recording
        self.assertTrue(os.path.isfile(os.path.join(self.tmp.name, "sims4friends_mod.log")))
        self.fake.tick()
        self.fake.execute("sims4friends.status")
        text = "\n".join(line for line, _ctx in self.fake.console)
        self.assertIn("no session", text)
        self.assertIn("not connected", text)

    def test_start_never_raises(self):
        # a patched game without an expected name: a message in the log, nothing hooked
        del sys.modules["zone"].Zone
        original = sys.modules["omega"].send
        self.assertEqual(boot.start(self.module_file, "t"), "incompatible")
        self.assertIs(sys.modules["omega"].send, original)
        with open(os.path.join(self.tmp.name, "sims4friends_mod.log"), encoding="utf-8") as handle:
            self.assertIn("The game does not fit this Sims4Friends version", handle.read())
        log.configure(None)
        fakegame.uninstall()
        self.assertEqual(boot.start(self.module_file, "t"), "no-game")
        self.assertEqual(boot.start(None, "t"), "no-game")

    def test_log_is_size_capped(self):
        log.configure(self.tmp.name, max_bytes=2000)
        for i in range(400):
            log.info("Line %d %s" % (i, "x" * 50))
        path = os.path.join(self.tmp.name, "sims4friends_mod.log")
        self.assertLess(os.path.getsize(path), 2300)
        self.assertLess(os.path.getsize(path + ".1"), 2300)
        self.assertEqual(sorted(os.listdir(self.tmp.name)), ["sims4friends_mod.log", "sims4friends_mod.log.1"])


class HostCase(GameCase):
    PEERS = [(0, "Hanna"), (1, "Ben"), (2, "Cem"), (3, "Dana")]

    def become_host(self, ready=(1, 2, 3)):
        self.link.session("host", 0, self.PEERS)
        self.fake.tick()
        self.fake.finish_loading()
        for peer in ready:
            self.make_ready(peer)
        self.fake.tick()

    def make_ready(self, peer, guid=1234, zone=77, activation=1, ran=False):
        save = {"guid": guid, "slot_id": 1, "slot_name": "Slot_00000001", "zone": zone}
        self.link.control(peer, "hello", save=save, req=False)
        self.link.control(peer, "ready", save=save, epoch="p%d-%d" % (peer, activation), ran=ran)
        self.fake.tick()

    def command(self, peer, name, *args):
        self.link.game(peer, proto.CH_COMMAND, wire.encode_command(1, name, args))
        self.fake.tick()

    def expect(self, *ids, peers=None):
        """Session of a locked lobby: the host launcher lists who is not in the world yet."""
        self.link.session("host", 0, peers or self.PEERS, locked=True, expected=ids)
        self.fake.tick()


    def waits(self):
        return sum(1 for n in self.notes if n.startswith("Game paused: waiting for"))

    WORLD_CHANGE = view_update([entry(1, 5, [op(3, b"moved")])])
    IDLE = view_update([entry(0, 0, [op(86, b"time"), op(523),             # clock, heartbeat
                                        op(88), op(181), op(1215)])])           # rest of loading

    def batches(self, peer):
        out = []
        for _p, _c, data in self.link.take(proto.CH_STREAM, peer):
            out.append(wire.decode_batch(data))
        return out


class HostTest(HostCase):
    def test_join_handshake_pause_and_sim_assignment(self):
        fake = self.fake
        self.expect(1, 2, 3)
        self.assertEqual(fake.game_clock.clock_speed, 1)          # nothing loaded yet: no pause
        fake.finish_loading()
        hellos = self.link.controls(kind="hello")
        self.assertEqual(sorted(p for p, _m in hellos), [1, 2, 3])
        self.assertEqual(hellos[0][1]["save"], {"guid": 1234, "slot_id": 1, "slot_name": "Slot_00000001", "zone": 77})
        self.assertTrue(hellos[0][1]["req"])
        self.assertEqual(fake.game_clock.clock_speed, 0)          # host waits paused
        self.assertTrue(self.noted("waiting for Ben, Cem, Dana"))
        self.make_ready(1)
        self.make_ready(2)
        self.expect(3)                                            # the launchers of 1 and 2 report "in the world"
        self.assertEqual(fake.game_clock.clock_speed, 0)          # one player still loading
        self.make_ready(3)
        self.assertEqual(fake.game_clock.clock_speed, 0)          # the mod's "ready" alone lifts nothing
        self.expect()
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.assertTrue(self.noted("The Sims4Friends pause is lifted"))
        assigns = dict((p, m) for p, m in self.link.controls(kind="assign"))
        self.assertEqual(sorted(assigns), [1, 2, 3])
        sims = [assigns[p]["sim_id"] for p in (1, 2, 3)]
        self.assertEqual(len(set(sims)), 3)
        self.assertNotIn(100, sims)                               # 100 is the host's own active sim
        self.assertTrue(all(m["accepted"] and not m["dirty"] and not m["shared"] for m in assigns.values()))
        self.assertEqual(assigns[1]["sim_name"], "Sim1 Test")

    def test_more_players_than_sims_share(self):
        fakegame.uninstall()
        self.fake = fakegame.install(sim_count=2)
        gamehooks.reset_caches()
        gamehooks.install_hooks()
        self.rt.attach()
        self.become_host()
        assigns = dict((p, m) for p, m in self.link.controls(kind="assign"))
        self.assertEqual(assigns[1]["sim_id"], 101)
        self.assertFalse(assigns[1]["shared"])
        self.assertTrue(assigns[2]["shared"] and assigns[3]["shared"])

    def test_a_new_player_alone_gets_the_queues_and_the_sim_bar(self):
        # What its game restored from the save has other numbers than at the
        # host and would stay on the screen for ever.
        fake = self.fake
        self.become_host(ready=(2,))
        fake.client.selectable_sims[3].here = False
        fake.client.selectable_sims[2].hidden = True              # at work: its queue is emptied all the same
        bar = view_update([entry(4, 1, [op(120, b"sel")])])
        fake.interface(bar)
        self.link.take()
        fake.sent[:] = []
        self.make_ready(1)
        self.assertEqual(self.batches(2), [])
        self.assertEqual([m for m in fake.sent if m[1] != 41], [])   # nor the host's own client (41: our notice)
        got = [r for _seq, records in self.batches(1) for r in records]
        wanted = []
        for sim in (100, 101, 102):
            wanted += [(26, b"clear %d" % sim), (22, b"queue %d" % sim)]
        self.assertEqual(got, wanted + [(VIEW, bar)])
        fake.game_send(23, b"interaction")                        # afterwards everybody again
        fake.tick()
        self.assertEqual(len(self.batches(2)), 1)
        self.assertEqual(len(self.batches(1)), 1)

    def test_a_cancelled_entry_the_sim_has_no_more_is_removed_at_that_player(self):
        # Seen with real players: the entry stayed with its X for good, the host knew nothing to cancel.
        fake = self.fake
        self.become_host()
        for sim in fake.client.selectable_sims:
            sim.queue = [types.SimpleNamespace(id=8099)]
        self.link.take()
        self.link.game(1, proto.CH_COMMAND, wire.encode_command(1, "interactions.cancel_si", ("8099", "154")))
        fake.tick()
        self.assertEqual(self.batches(1) + self.batches(2), [])   # the Sim has it: the game's cancel answers
        self.link.game(1, proto.CH_COMMAND, wire.encode_command(2, "interactions.cancel_si", ("7893", "156")))
        fake.tick()
        got = [r for _seq, records in self.batches(1) for r in records]
        self.assertEqual([(msg, data[:16]) for msg, data in got], [(25, b"remove 7893 from")])
        self.assertEqual(self.batches(2), [])

    def test_stream_is_batched_filtered_and_sent_to_every_ready_peer(self):
        fake = self.fake
        self.become_host()
        self.link.take()
        fake.sent[:] = []
        update = view_update([entry(1, 500, [op(3, b"loc"), op(21, b"act")]), entry(4, 1, [op(120, b"sel")])])
        fake.game_send(40, b"dialog")
        fake.game_send(23, b"interaction")
        self.assertEqual(self.link.out, [])                       # batched until the tick's ViewUpdate
        fake.game_send(VIEW, update)
        # the host's own client gets everything, unmodified
        self.assertEqual(fake.sent, [(1, 40, b"dialog"), (1, 23, b"interaction"), (1, VIEW, update)])
        # the sim bar (120) has no owner: everybody sees who is at work
        shared = view_update([entry(1, 500, [op(3, b"loc")]), entry(4, 1, [op(120, b"sel")])])
        for peer in (1, 2, 3):
            self.assertEqual(self.batches(peer), [(0, [(40, b"dialog"), (23, b"interaction"), (VIEW, shared)])])
        # a ViewUpdate with only personal ops is not sent at all; others flush on the next tick
        fake.game_send(VIEW, view_update([entry(4, 1, [op(21, b"x")])]))
        fake.game_send(VIEW, view_update([entry(0, 0, [op(1331, b"autosave")])]))     # only the host saves
        fake.game_send(41, b"note")
        self.assertEqual(self.link.out, [])
        fake.tick()
        for peer in (1, 2, 3):
            self.assertEqual(self.batches(peer), [(1, [(41, b"note")])])
        # host-only messages and the host player's own pie menu stay local
        fake.game_send(225, b"options")
        fake.game_send(PIE, b"host-menu")
        fake.tick()
        self.assertEqual(self.link.out, [])
        self.assertEqual(fake.sent[-2:], [(1, 225, b"options"), (1, PIE, b"host-menu")])
        # garbage that is not a ViewUpdate is forwarded unmodified rather than dropped
        fake.game_send(VIEW, b"\x0a\x05abc")
        self.assertEqual(self.batches(1), [(2, [(VIEW, b"\x0a\x05abc")])])

    def test_large_output_is_split_below_the_frame_limit_in_order(self):
        self.become_host(ready=(1,))
        self.rt.host.stop_waiting()
        self.link.take()
        blob = bytes(100 * 1024)
        for i in range(10):
            self.fake.game_send(300 + i, blob)
        self.fake.game_send(VIEW, view_update([entry(1, 5, [op(3)])]))
        frames = self.link.take(proto.CH_STREAM, 1)
        self.assertGreater(len(frames), 2)
        self.assertTrue(all(len(d) < 600 * 1024 for _p, _c, d in frames))
        decoded = [wire.decode_batch(d) for _p, _c, d in frames]
        self.assertEqual([seq for seq, _r in decoded], list(range(len(frames))))
        self.assertEqual([m for _s, records in decoded for m, _d in records], list(range(300, 310)) + [VIEW])
        self.assertEqual(self.link.take(proto.CH_STREAM), [])      # peers 2 and 3 are not ready: nothing

    def test_remote_commands_run_as_that_player_and_replies_are_private(self):
        fake = self.fake
        self.become_host()
        self.rt.clock = lambda: 1000.0     # both commands in one tick, however slow this machine is
        sim = dict((p.id, p.identity.sim_id) for p in self.rt.host.peers.values())
        self.link.take()
        fake.sent[:] = []
        self.link.game(2, proto.CH_COMMAND, wire.encode_command(1, "interactions.choices", ("555",)))
        self.link.game(3, proto.CH_COMMAND, wire.encode_command(1, "interactions.choices", ("666",)))
        fake.tick()
        self.assertEqual(fake.executed, [("interactions.choices", (555,), {}, sim[2]),
                                         ("interactions.choices", (666,), {}, sim[3])])
        # the pie menus went to their players only, not to the host's screen, not to player 1
        self.assertEqual(self.batches(2), [(0, [(PIE, b"pie:555")])])
        self.assertEqual(self.batches(3), [(0, [(PIE, b"pie:666")])])
        self.assertEqual(self.batches(1), [])
        self.assertEqual(fake.sent, [])
        # the host's own identity is back
        self.assertEqual(fake.client._active_sim_info.sim_id, 100)
        self.assertIsNone(fake.client._choice_menu)
        self.assertEqual(fake.client._interaction_parameters, {})
        self.assertIsNone(self.rt.host.remote_peer)
        # each player keeps an own choice menu between commands
        self.link.game(2, proto.CH_COMMAND, wire.encode_command(2, "interactions.select", ("1",)))
        self.link.game(3, proto.CH_COMMAND, wire.encode_command(2, "interactions.select", ("1",)))
        fake.tick()
        self.assertEqual(fake.executed[2][1], (1, ("menu-for", sim[2], 555)))
        self.assertEqual(fake.executed[3][1], (1, ("menu-for", sim[3], 666)))
        # the host player's own command is untouched by all this
        fake.execute("interactions.choices", "9")
        self.assertEqual(fake.executed[4], ("interactions.choices", (9,), {}, 100))
        self.assertEqual(fake.sent, [(1, PIE, b"pie:9")])
        fake.tick()
        self.assertEqual(self.link.take(proto.CH_STREAM), [])

    def test_remote_command_policy(self):
        fake = self.fake
        self.become_host(ready=(1, 2))
        self.rt.host.stop_waiting()                                # player 3 never loads
        self.link.take()

        def remote(peer, name, *args):
            self.link.game(peer, proto.CH_COMMAND, wire.encode_command(1, name, args))
            fake.tick()
        remote(1, "persistence.save_game")
        remote(1, "sims4friends.go")
        remote(1, "camera.focus")
        remote(1, "debug.hidden")
        remote(1, "no.such.command")
        remote(1, "clock.request_pause", "Layout Manager Set Modal Visible")
        remote(1, "clock.setspeed", "paused", "Dialog Manager Set Dialog Visible")
        remote(3, "clock.setspeed", "three")                       # player 3 is not ready
        # Create-a-Sim and game options would hit the HOST player (client_cheat / host settings)
        remote(1, "sims.modify_in_cas")
        remote(2, "burglar.set_burglar_enabled", "false")
        self.assertEqual(fake.executed, [])
        remote(1, "clock.setspeed", "three")                       # anybody may change the speed
        remote(2, "clock.request_pause")
        self.assertEqual([e[:2] for e in fake.executed], [("clock.setspeed", ("three", "From Command")),
                                                          ("clock.request_pause", ("From Command",))])
        # a failing command neither propagates nor leaves the swap in place
        remote(1, "broken.command")
        self.assertIsNone(self.rt.host.remote_peer)
        self.assertEqual(fake.client._active_sim_info.sim_id, 100)
        self.assertEqual(fake.ticks > 0 and self.rt.stats["commands_run"], 2)
        # malformed payloads are logged, not raised
        self.link.game(1, proto.CH_COMMAND, b"\xff\xfe")
        fake.tick()

    def test_a_players_interaction_does_not_send_the_host_into_create_a_sim(self):
        # The interaction runs the command in the host's game, as the host's own.
        fake = self.fake
        self.become_host(ready=(1,))
        self.link.take()
        self.link.game(1, proto.CH_COMMAND, wire.encode_command(1, "interactions.select", ("7", "1")))
        fake.tick()
        fake.executed[:] = []
        mirror, wardrobe = types.SimpleNamespace(guid64=139512), types.SimpleNamespace(guid64=139600)
        fake.client.selectable_sims[1].si_state.append(mirror)              # the player's Sim (101) at the mirror
        fake.execute("sims.modify_gender_in_cas", "139512.0")
        self.assertEqual(fake.executed, [])
        notes = [m["text"] for p, m in self.link.controls(kind="note") if p == 1]
        self.assertEqual(notes, ["That only works at the host in multiplayer (sims.modify_gender_in_cas)."])
        self.link.take()
        fake.client.selectable_sims[0].queue.append(wardrobe)               # the host player's own Sim: as before
        fake.execute("sims.modify_gender_in_cas", "139600.0")
        fake.execute("sims.modify_in_cas")                                  # and without any interaction
        self.assertEqual([e[0] for e in fake.executed], ["sims.modify_gender_in_cas", "sims.modify_in_cas"])
        self.assertEqual(self.link.controls(kind="note"), [])
        # both at a mirror: they cannot be told apart, so the player's decides and the host does not leave the world
        fake.executed[:] = []
        fake.client.selectable_sims[0].si_state.append(mirror)
        fake.execute("sims.modify_gender_in_cas", "139512.0")
        self.assertEqual(fake.executed, [])

    def test_remote_player_switches_sim(self):
        self.become_host(ready=(1, 2))
        peers = self.rt.host.peers
        taken = peers[2].identity.sim_id
        free = [s for s in (101, 102, 103) if s not in (peers[1].identity.sim_id, taken)][0]
        self.link.take()
        self.link.game(1, proto.CH_COMMAND, wire.encode_command(1, "sims.set_active", (str(taken),)))
        self.fake.tick()
        given = self.link.controls(1, "assign")[-1][1]              # a click on a portrait always works
        self.assertEqual((given["sim_id"], given["shared"]), (taken, True))
        self.link.take()
        self.link.game(1, proto.CH_COMMAND, wire.encode_command(1, "sims.set_active", (str(taken),)))
        self.fake.tick()
        self.assertEqual(self.link.controls(1, "note"), [])        # the own sim once more: nothing to say
        self.link.game(1, proto.CH_COMMAND, wire.encode_command(2, "sims.set_active", (str(free),)))
        self.fake.tick()
        self.assertEqual(peers[1].identity.sim_id, free)
        self.assertEqual(self.link.controls(1, "assign")[-1][1]["sim_id"], free)
        self.assertEqual(self.fake.executed, [])                   # never changes the host's own active sim
        # a repeated "ready" of the same activation (crossed hello) confirms
        # again without restarting the stream numbering and without a warning
        self.fake.game_send(VIEW, view_update([entry(1, 5, [op(3)])]))
        self.link.take()
        self.make_ready(1)
        again = self.link.controls(1, "assign")[-1][1]
        self.assertEqual((again["accepted"], again["seq"], again["sim_id"], again["dirty"]), (True, 1, free, False))
        self.assertEqual(peers[1].seq, 1)
        self.assertFalse(self.noted("reconnected"))
        self.assertEqual(self.fake.client._active_sim_info.sim_id, 100)

    def test_routing_rejects_wrong_sources_and_channels(self):
        fake = self.fake
        self.become_host()
        self.link.take()
        fake.sent[:] = []
        self.link.game(1, proto.CH_STREAM, wire.encode_batch(0, [(VIEW, b"evil")]))   # stream towards the host
        self.link.game(0, proto.CH_COMMAND, wire.encode_command(1, "clock.setspeed", ("three",)))
        self.link.game(9, proto.CH_COMMAND, wire.encode_command(1, "clock.setspeed", ("three",)))   # unknown peer
        self.link.game(9, proto.CH_CONTROL, wire.encode_control("ready"))
        self.link.game(1, 77, b"?")
        fake.tick()
        self.assertEqual(fake.sent, [])
        self.assertEqual(fake.executed, [])
        self.assertEqual(self.rt.stats["game_rejected"], 3)
        self.assertEqual(self.link.out, [])

    def test_save_mismatch_is_refused_and_reported(self):
        self.become_host(ready=(1,))
        self.expect(2, 3)
        self.make_ready(2, guid=999)
        refused = self.link.controls(2, "refused")
        self.assertEqual(len(refused), 1)
        self.assertIn("The save loaded is not the same", refused[0][1]["reason"])
        self.assertTrue(self.noted("Cem cannot play"))
        self.assertFalse(self.rt.host.peers[2].ready)
        self.make_ready(3, zone=5)
        self.assertIn("lot", self.link.controls(3, "refused")[0][1]["reason"])
        self.assertEqual(self.fake.game_clock.clock_speed, 0)      # the launcher still lists 2 and 3
        self.assertFalse(self.noted("stays paused"))            # no promise the mod cannot keep
        self.fake.execute("sims4friends.go")
        self.assertEqual(self.fake.game_clock.clock_speed, 1)
        self.assertIn("Cem, Dana", self.fake.console[-1][0])

    def test_late_joiner_is_told_that_state_was_not_synchronised(self):
        fake = self.fake
        self.expect(peers=self.PEERS[:2])
        fake.finish_loading()
        self.make_ready(1)
        fake.tick(3)                                              # the game runs unpaused
        self.assertTrue(self.rt.world_ran)
        self.link.inbound.put(("frame", proto.KIND_PEER_EVENT,
                               b'{"change":"joined","peer":{"id":4,"name":"Emil"}}'))
        fake.tick()
        self.assertEqual(fake.game_clock.clock_speed, 1)          # a peer event alone pauses nothing
        self.expect(4, peers=self.PEERS[:2] + [(4, "Emil")])
        self.assertEqual(fake.game_clock.clock_speed, 0)          # paused again: the launcher waits for Emil
        self.assertTrue(self.noted("waiting for Emil"))
        self.assertEqual(self.link.controls(4, "hello")[0][1]["req"], True)
        self.make_ready(4)
        assign = self.link.controls(4, "assign")[0][1]
        self.assertTrue(assign["dirty"])
        self.assertTrue(self.noted("after the game had started"))
        self.expect(peers=self.PEERS[:2] + [(4, "Emil")])
        self.assertEqual(fake.game_clock.clock_speed, 1)
        # and leaves again
        self.link.inbound.put(("frame", proto.KIND_PEER_EVENT, b'{"change":"left","peer":{"id":4,"name":"Emil"}}'))
        fake.tick()
        self.assertNotIn(4, self.rt.host.peers)

    def test_lost_frames_are_counted_as_gaps_not_hidden(self):
        self.become_host(ready=(1,))
        self.rt.host.stop_waiting()
        self.link.take()
        self.link.fail = True
        self.fake.game_send(VIEW, view_update([entry(1, 5, [op(3)])]))
        self.link.fail = False
        self.fake.game_send(VIEW, view_update([entry(1, 5, [op(3)])]))
        self.assertEqual([seq for seq, _r in self.batches(1)], [1])     # seq 0 was lost: the client will notice
        self.assertEqual(self.rt.stats["stream_gaps"], 1)
        self.link.control(1, "gap", why="test")
        self.fake.tick()
        self.assertTrue(self.noted("out of sync"))

    def travel_message(self, zone, *sims):
        return pbwire.fixed64_field(1, zone) + pbwire.bytes_field(2, b"".join(
            sim.to_bytes(8, "little") for sim in sims)) + pbwire.fixed64_field(3, sims[0])

    def test_players_travel_with_the_host_and_are_waited_for_on_the_new_lot(self):
        fake = self.fake
        self.become_host(ready=(1, 2))                     # Dana is not in the world
        sims = dict((p, m["sim_id"]) for p, m in self.link.controls(kind="assign"))
        self.link.take()
        fake.sent[:] = []
        travel = self.travel_message(78, 101, 102)
        fake.game_send(239, travel)
        fake.tick()
        self.assertEqual(fake.sent, [(1, 239, travel)])               # the host's own game travels
        self.assertEqual(self.link.take(proto.CH_STREAM), [])         # the others are not sent it ...
        told = self.link.controls(kind="travel")
        self.assertEqual(sorted(p for p, _m in told), [1, 2])        # ... but told to travel along
        self.assertEqual((told[0][1]["zone"], told[0][1]["sims"]), (78, [101, 102]))
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.assertEqual([p for p, _m in self.link.controls(kind="host_away")], [3])
        self.assertFalse(self.rt.mod_state()[5])                     # a travel: the round goes on
        self.assertTrue(self.rt.mod_state()[6])                      # on the way
        self.link.take()
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        fake.tick()
        self.assertEqual(sorted(p for p, m in self.link.controls(kind="hello") if m["req"]), [1, 2, 3])
        self.assertEqual(fake.game_clock.clock_speed, 0)             # time stands on the new lot ...
        self.assertTrue(self.noted("Game paused: waiting for Ben, Cem."))
        fake.game_send(VIEW, self.WORLD_CHANGE)            # the game sends a lot on arrival
        fake.tick()
        self.make_ready(1, zone=78, activation=2)
        self.assertEqual(fake.game_clock.clock_speed, 0)
        self.make_ready(2, zone=78, activation=2)
        self.assertEqual(fake.game_clock.clock_speed, 1)             # ... until everybody is there
        assigned = self.link.controls(kind="assign")
        self.assertEqual(dict((p, m["sim_id"]) for p, m in assigned), sims)   # each keeps its sim
        self.assertEqual([m["dirty"] for _p, m in assigned], [False, False])   # and is not warned
        self.assertEqual(self.link.controls(kind="refused"), [])

    def test_the_host_back_in_the_main_menu_tells_its_launcher(self):
        fake = self.fake
        self.become_host(ready=(1,))
        self.assertFalse(self.rt.mod_state()[5])
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.assertTrue(self.rt.mod_state()[5])                      # no travel: everybody loads anew
        self.assertFalse(self.rt.mod_state()[6])
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        fake.tick()
        self.assertFalse(self.rt.mod_state()[5])                     # in a world again

    def test_nobody_waits_after_a_travel_for_who_left_the_round(self):
        fake = self.fake
        self.become_host(ready=(1, 2))
        fake.game_send(239, self.travel_message(78, 101, 102))
        fake.tick()
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        fake.tick()
        self.assertTrue(self.noted("Game paused: waiting for Ben, Cem."))
        self.link.session("host", 0, self.PEERS, left=[1])      # Ben closed the game on the way
        fake.tick()
        self.assertEqual(self.rt.host.waiting_ids(), [2])
        self.make_ready(2, zone=78, activation=2)
        self.assertEqual(fake.game_clock.clock_speed, 1)              # Cem was the last one waited for

    def test_the_host_waits_after_a_travel_until_the_loading_screens_are_gone(self):
        fake = self.fake
        self.become_host(ready=(1, 2))
        fake.game_send(239, self.travel_message(78, 101, 102))
        fake.tick()
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.expect(1, 2)                                             # their launchers: on the way
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        fake.tick()
        self.make_ready(1, zone=78, activation=2)                     # from behind their loading screens
        self.make_ready(2, zone=78, activation=2)
        self.assertEqual(self.link.controls(kind="refused"), [])
        self.assertEqual(fake.game_clock.clock_speed, 0)
        self.expect(2)                                                # Ben's is gone
        self.assertEqual(fake.game_clock.clock_speed, 0)
        self.assertTrue(self.noted("Game paused: waiting for Cem."))
        self.expect()
        self.assertEqual(fake.game_clock.clock_speed, 1)

    def test_a_player_who_does_not_arrive_can_be_left_behind(self):
        fake = self.fake
        self.become_host(ready=(1, 2))
        fake.game_send(239, self.travel_message(78, 101))
        fake.tick()
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        fake.tick()
        self.assertEqual(fake.game_clock.clock_speed, 0)
        fake.execute("sims4friends.go")
        fake.tick()
        self.assertEqual(fake.game_clock.clock_speed, 1)
        fake.game_send(VIEW, self.WORLD_CHANGE)
        fake.tick()
        self.make_ready(1, zone=78, activation=2)                  # late: its world differs
        self.assertTrue(self.link.controls(1, "assign")[-1][1]["dirty"])
        # the next travel does not wait for the one who never arrived
        self.link.take()
        fake.game_send(239, self.travel_message(79, 101))
        fake.tick()
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.assertEqual([p for p, _m in self.link.controls(kind="host_away")], [2, 3])
        fake.zone = sys.modules["zone"].Zone(79)
        fake.finish_loading()
        fake.tick()
        self.assertEqual(self.rt.host.waiting_ids(), [1])
        self.make_ready(1, zone=79, activation=3)
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.link.session("host", 0, [p for p in self.PEERS if p[0] != 2])    # or the player is gone
        fake.tick()
        self.assertEqual(self.rt.host.waiting_ids(), [])

    def test_a_player_arriving_before_the_host_keeps_its_sim_shared_with_the_host(self):
        fake = self.fake
        self.become_host(ready=(1,))
        sim = self.link.controls(1, "assign")[-1][1]["sim_id"]
        fake.game_send(239, self.travel_message(78, sim))
        fake.tick()
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.make_ready(1, zone=78, activation=2)          # its game is faster than the host's
        self.assertEqual(self.link.controls(kind="refused"), [])
        self.link.take()
        fake.zone = sys.modules["zone"].Zone(78)
        with mock.patch.object(gamehooks, "active_sim_id", return_value=sim):   # only its sim travelled
            fake.finish_loading()
            fake.tick()
            self.assertEqual(fake.game_clock.clock_speed, 0)
            self.make_ready(1, zone=78, activation=2)      # answers the host's hello again
        assigned = self.link.controls(1, "assign")[-1][1]
        self.assertEqual((assigned["sim_id"], assigned["shared"], assigned["dirty"]), (sim, True, False))
        self.assertEqual(fake.game_clock.clock_speed, 1)

    def test_a_player_whose_travel_does_not_start_is_not_waited_for(self):
        fake = self.fake
        self.become_host(ready=(1, 2))
        fake.game_send(239, self.travel_message(78, 101))
        fake.tick()
        self.link.control(2, "unready", reason="travel not started")
        fake.tick()
        self.assertTrue(self.noted("Cem could not travel along."))
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.assertEqual(sorted(p for p, _m in self.link.controls(kind="host_away")), [2, 3])
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        fake.tick()
        self.assertEqual(self.rt.host.waiting_ids(), [1])

    def test_own_notifications_are_not_streamed_and_zone_change_resets(self):
        fake = self.fake
        self.become_host()
        self.link.take()
        self.rt.notify("only for the host")
        fake.tick()
        self.assertEqual(self.link.take(proto.CH_STREAM), [])
        self.assertEqual(fake.sent[-1], (1, 41, "only for the host".encode("utf-8")))
        # the host travels: nobody is ready any more, nothing is streamed
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.assertFalse(self.rt.world_ready)
        self.assertEqual(sorted(p for p, _m in self.link.controls(kind="host_away")), [1, 2, 3])
        fake.game_send(VIEW, view_update([entry(1, 5, [op(3)])]))
        fake.tick()
        self.assertEqual(self.link.take(proto.CH_STREAM), [])
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.link.take()
        # new zone loaded: players are asked again, and the launcher waits for them
        self.expect(1, 2, 3)
        self.assertEqual(fake.game_clock.clock_speed, 1)          # no pause outside a world
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        self.assertEqual(sorted(p for p, _m in self.link.controls(kind="hello")), [1, 2, 3])
        self.assertEqual(fake.game_clock.clock_speed, 0)
        # session ends: pause released, hooks back to pass-through
        self.link.session("idle", 0, [])
        fake.tick()
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.assertNotIn("send", gamehooks.state()["handlers"])


    def test_reconnected_player_starts_over_and_both_sides_are_told(self):
        # A player's mod lost its launcher (or the game was restarted) while
        # the network session stayed up: no "unready" ever reached the host.
        fake = self.fake
        self.become_host()
        sim = self.rt.host.peers[1].identity.sim_id
        for _ in range(3):
            fake.game_send(VIEW, self.WORLD_CHANGE)
        self.assertEqual(self.rt.host.peers[1].seq, 3)
        self.link.take()
        self.make_ready(1, activation=2)                           # a new activation of the same player
        assign = self.link.controls(1, "assign")[-1][1]
        self.assertEqual((assign["accepted"], assign["seq"], assign["dirty"], assign["sim_id"], assign["shared"]),
                         (True, 0, True, sim, False))
        self.assertTrue(self.noted("Ben reconnected and missed data"))
        self.assertEqual(fake.game_clock.clock_speed, 1)           # nobody is paused for it
        self.link.take()
        fake.game_send(VIEW, self.WORLD_CHANGE)
        self.assertEqual([seq for seq, _r in self.batches(1)], [0])    # numbering restarted for this player only
        self.assertEqual([seq for seq, _r in self.batches(2)], [3])
        # a mod that sends no epoch at all is never continued silently either
        self.link.control(2, "ready", save={"guid": 1234, "zone": 77})
        fake.tick()
        assign = self.link.controls(2, "assign")[-1][1]
        self.assertEqual((assign["seq"], assign["dirty"]), (0, True))

    def test_staggered_join_holds_commands_until_everybody_is_ready(self):
        fake = self.fake
        self.expect(1, 2, peers=self.PEERS[:3])
        fake.finish_loading()
        self.make_ready(1)
        self.expect(2, peers=self.PEERS[:3])
        self.assertEqual(fake.game_clock.clock_speed, 0)           # still waiting for Cem
        self.link.take()
        # clock/heartbeat updates of the paused game change nothing
        fake.game_send(VIEW, self.IDLE)
        self.assertEqual(self.batches(1), [(0, [(VIEW, self.IDLE)])])
        self.assertFalse(self.rt.host.dirty)
        # Ben already clicks around: nothing may run that Cem would miss
        self.command(1, "interactions.choices", "5")
        self.command(1, "clock.setspeed", "three")
        self.assertEqual(fake.executed, [])
        self.assertEqual(self.rt.stats["commands_held"], 2)
        notes = self.link.controls(1, "note")
        self.assertEqual(len(notes), 1)                            # told once
        self.assertIn("still waiting for players", notes[0][1]["text"])
        self.make_ready(2)
        assign = self.link.controls(2, "assign")[0][1]
        self.assertEqual((assign["accepted"], assign["dirty"], assign["seq"]), (True, False, 0))
        self.assertFalse(self.noted("The world of Cem differs"))
        self.expect(peers=self.PEERS[:3])
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.command(1, "interactions.choices", "5")
        self.assertEqual([e[0] for e in fake.executed], ["interactions.choices"])

    def test_staggered_join_after_the_world_changed_is_reported(self):
        fake = self.fake
        self.expect(2, peers=self.PEERS[:3])
        fake.finish_loading()
        self.make_ready(1)
        self.link.take()
        # the host player acts in the pause (queues an interaction, builds):
        # the game sends something that only Ben receives
        fake.game_send(22, b"queue add")
        fake.game_send(VIEW, self.WORLD_CHANGE)
        self.assertEqual(self.batches(1), [(0, [(22, b"queue add"), (VIEW, self.WORLD_CHANGE)])])
        self.assertEqual(fake.game_clock.clock_speed, 0)           # the clock never ran
        self.assertFalse(self.rt.world_ran)
        self.make_ready(2)
        assign = self.link.controls(2, "assign")[0][1]
        self.assertEqual((assign["accepted"], assign["dirty"]), (True, True))
        self.assertTrue(self.noted("The world of Cem differs"))
        # from now on waiting would not keep anybody in sync: commands run
        self.command(1, "interactions.choices", "5")
        self.assertEqual(len(fake.executed), 1)

    def test_world_change_before_anybody_is_ready_counts_too(self):
        fake = self.fake
        self.link.session("host", 0, self.PEERS[:2])
        fake.tick()
        fake.finish_loading()
        fake.game_send(VIEW, self.WORLD_CHANGE)                    # nobody is streamed to yet
        self.assertEqual(self.link.take(proto.CH_STREAM), [])
        self.make_ready(1)
        self.assertTrue(self.link.controls(1, "assign")[0][1]["dirty"])
        # a new world load starts clean again
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        self.link.take()
        self.make_ready(1, zone=78, activation=2)
        self.assertFalse(self.link.controls(1, "assign")[0][1]["dirty"])

    def test_host_leaving_the_zone_tells_the_players_and_streams_no_teardown(self):
        fake = self.fake
        self.become_host()
        self.link.take()
        fake.sent[:] = []
        fake.game_send(40, b"dialog")                              # waits for the tick's flush
        # travel / main menu / quit: one native call, no tick in between
        fake.leave_zone([(VIEW, self.WORLD_CHANGE), (41, b"teardown")])
        self.assertEqual(fake.sent, [(1, 40, b"dialog"), (1, VIEW, self.WORLD_CHANGE), (1, 41, b"teardown")])
        self.assertEqual(self.link.take(proto.CH_STREAM), [])
        self.assertEqual(sorted(p for p, _m in self.link.controls(kind="host_away")), [1, 2, 3])
        self.assertFalse(self.rt.world_ready)
        fake.tick()
        self.assertEqual(self.link.take(proto.CH_STREAM), [])
        self.assertEqual(len(self.link.controls(kind="host_away")), 3)     # told once
        self.assertFalse(any(p.ready for p in self.rt.host.peers.values()))
        self.command(1, "interactions.choices", "5")
        self.assertEqual(fake.executed, [])
        # a teardown that sends nothing at all is announced right away too
        fake.zone = sys.modules["zone"].Zone(79)
        fake.finish_loading()
        self.link.take()
        fake.leave_zone()
        self.assertEqual(sorted(p for p, _m in self.link.controls(kind="host_away")), [1, 2, 3])
        self.link.take()
        # without the teardown hook (a patched game) the send hook notices it by itself
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        for peer in (1, 2, 3):
            self.make_ready(peer, zone=78, activation=2)
        self.link.take()
        fake.zone.is_zone_shutting_down = True
        fake.game_send(VIEW, self.WORLD_CHANGE)
        self.assertEqual(self.link.take(proto.CH_STREAM), [])
        self.assertEqual(sorted(p for p, _m in self.link.controls(kind="host_away")), [1, 2, 3])

    def test_player_leaving_or_refused_mid_game_pauses_only_when_the_launcher_waits(self):
        fake = self.fake
        self.become_host()
        self.expect()                                              # locked lobby, everybody in the world
        self.assertTrue(self.rt.host.dirty)                        # the game is running
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.link.control(3, "unready", reason="left the world")   # main menu, travel, crash handling
        fake.tick()
        self.assertFalse(self.rt.host.peers[3].ready)
        self.assertEqual(fake.game_clock.clock_speed, 1)           # the mod's own message decides nothing
        self.assertTrue(self.noted("Dana left the world"))
        self.assertEqual(self.waits(), 0)
        self.expect(3)                                             # ... the launcher does
        self.assertEqual(fake.game_clock.clock_speed, 0)
        self.assertTrue(self.noted("waiting for Dana"))
        self.make_ready(3, guid=999, activation=2)                 # comes back with the wrong save
        self.assertEqual(len(self.link.controls(3, "refused")), 1)
        self.assertTrue(self.noted("Dana cannot play"))
        self.make_ready(3, activation=3)                           # and with the right one: joins, is warned
        self.assertTrue(self.link.controls(3, "assign")[-1][1]["dirty"])
        self.expect()
        self.assertEqual(fake.game_clock.clock_speed, 1)
        # restarted game with the wrong save while its launcher says "in the world": no pause
        self.make_ready(2, guid=999, activation=2)
        self.assertEqual(len(self.link.controls(2, "refused")), 1)
        self.assertFalse(self.rt.host.peers[2].ready)
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.assertTrue(self.noted("Cem cannot play"))
        self.fake.execute("sims4friends.status")
        self.assertIn("waiting (pause) = no", "\n".join(line for line, _ctx in fake.console))

    def test_unlocked_lobby_never_pauses(self):
        # Before the lobby is locked `expected` is not final; the old trigger
        # (players who did not report "ready") pauses nothing any more.
        fake = self.fake
        self.link.session("host", 0, self.PEERS, locked=False, expected=(1, 2, 3))
        fake.tick()
        fake.finish_loading()
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.assertEqual(self.waits(), 0)
        self.make_ready(1)
        self.command(1, "interactions.choices", "5")               # nobody is waited for: commands run
        self.assertEqual(len(fake.executed), 1)
        self.expect()                                              # locked, nobody missing
        self.assertEqual(fake.game_clock.clock_speed, 1)

    def test_waiting_is_told_once_per_change_and_lifts_only_the_mods_pause(self):
        fake = self.fake
        self.expect(1, 2, 3)
        fake.finish_loading()
        fake.tick(5)
        self.expect(1, 2, 3)                                       # the launcher repeats its Session
        self.link.inbound.put(("frame", proto.KIND_PEER_EVENT, b'{"change":"joined","peer":{"id":3,"name":"Dana"}}'))
        fake.tick(3)
        self.assertEqual(self.waits(), 1)
        self.expect(3, 1)
        self.assertEqual(self.waits(), 2)
        self.assertTrue(self.notes[-1].startswith("Game paused: waiting for Ben, Dana."))
        self.expect(1, 3)                                          # same players, other order
        self.assertEqual(self.waits(), 2)
        self.assertEqual(len(fake.game_clock.requests[0]), 1)      # one pause of the mod, never stacked
        # the host player paused the game himself meanwhile: that pause stays
        own = fake.game_clock.push_speed(0, source=2, reason="player")
        self.expect()
        self.assertEqual(fake.game_clock.requests[0], [])
        self.assertEqual(fake.game_clock.requests[2], [own])
        self.assertEqual(fake.game_clock.clock_speed, 0)
        # an id the session does not know (yet) is still waited for, under a placeholder name
        self.expect(7)
        self.assertTrue(self.noted("waiting for Player 7"))

    def test_go_overrides_until_the_next_world_load(self):
        fake = self.fake
        self.expect(1, 2)
        fake.finish_loading()
        self.assertEqual(fake.game_clock.clock_speed, 0)
        fake.execute("sims4friends.go")
        self.assertIn("Ben, Cem", fake.console[-1][0])
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.expect(2, 1)                                          # repeated Session: still not waited for
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.expect(1, 3)                                          # but somebody new is
        self.assertEqual(fake.game_clock.clock_speed, 0)
        self.assertTrue(self.notes[-1].startswith("Game paused: waiting for Dana."))
        fake.execute("sims4friends.go")
        fake.zone = sys.modules["zone"].Zone(78)                   # a fresh load waits for everybody again
        fake.finish_loading()
        self.assertEqual(fake.game_clock.clock_speed, 0)
        self.assertTrue(self.notes[-1].startswith("Game paused: waiting for Ben, Dana."))

    def test_go_survives_a_launcher_reconnect_in_the_same_world(self):
        fake = self.fake
        self.expect(1, 2)
        fake.finish_loading()
        fake.execute("sims4friends.go")
        self.link.inbound.put(("down", "test"))
        fake.tick()
        self.link.inbound.put(("up",))
        self.expect(1, 2)
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.expect(1, 2, peers=[(0, "Hanna"), (1, "Eva"), (2, "Cem")])   # somebody else under an old id
        self.assertEqual(fake.game_clock.clock_speed, 0)
        self.assertTrue(self.notes[-1].startswith("Game paused: waiting for Eva."))
        fake.execute("sims4friends.go")
        # a world loaded while the launcher is away counts as the next load
        self.link.inbound.put(("down", "test"))
        fake.tick()
        fake.leave_zone()
        fake.zone = sys.modules["zone"].Zone(77)
        fake.finish_loading()
        self.link.inbound.put(("up",))
        self.expect(2)
        self.assertEqual(fake.game_clock.clock_speed, 0)

    def test_lost_players_are_waited_for_by_name(self):
        self.expect()
        self.fake.finish_loading()
        self.expect(3, peers=self.PEERS[:3])                       # expected, but no longer connected
        self.assertTrue(self.notes[-1].startswith("Game paused: waiting for Dana."))
        self.fake.execute("sims4friends.go")
        self.assertIn("Dana", self.fake.console[-1][0])

    def test_a_pause_whose_broadcast_failed_can_still_be_lifted(self):
        clock = self.fake.game_clock
        self.expect(1)
        clock.broadcast_error = RuntimeError("no client")
        self.fake.finish_loading()
        self.assertEqual(len(clock.requests[0]), 1)
        clock.broadcast_error = None
        self.expect(1)
        self.assertEqual(len(clock.requests[0]), 1)                # not stacked
        clock.broadcast_error = RuntimeError("no client")
        self.fake.execute("sims4friends.go")
        self.assertEqual(clock.requests[0], [])
        # refused before anything was added: an error as before
        clock.push_speed = lambda *args, **kwargs: 1 / 0
        with self.assertRaises(ZeroDivisionError):
            gamehooks.pause_push("x")

    def test_private_reply_queued_for_the_next_process_still_reaches_its_player(self):
        fake = self.fake
        self.become_host()
        self.link.take()
        fake.sent[:] = []
        # Earlier in this tick the game queued (immediate=False) an answer to
        # the HOST player's own hover and a message for everybody.
        fake.distributor.add_event(5, b"interactable:host")
        fake.distributor.add_event(40, b"dialog")
        # Cem holds shift over an object: has_choices answers with immediate=False.
        self.command(2, "interactions.has_choices", "7", "1")
        self.assertEqual(fake.executed[0][:2], ("interactions.has_choices", (7, 1)))
        self.assertEqual(fake.sent, [(1, 5, b"interactable:host"), (1, 40, b"dialog")])
        self.assertEqual(self.batches(2), [(0, [(40, b"dialog"), (5, b"interactable:7")])])
        self.assertEqual(self.batches(1), [(0, [(40, b"dialog")])])
        self.assertEqual(self.batches(3), [(0, [(40, b"dialog")])])
        self.assertEqual(fake.distributor.events, [])
        # the host player's own shift-hover is answered on the host's screen only
        fake.sent[:] = []
        fake.execute("interactions.has_choices", "9", "1")
        fake.tick()
        self.assertEqual(fake.sent, [(1, 5, b"interactable:9")])
        self.assertEqual(self.link.take(proto.CH_STREAM), [])


def dialog(dialog_id, owner=0, target=0, buttons=True):
    """UiDialogMessage as far as the mod reads it."""
    out = pbwire.varint_field(1, dialog_id)
    if buttons:
        out += pbwire.bytes_field(2, b"")
    out += pbwire.bytes_field(3, b"text") + pbwire.varint_field(5, owner)
    return out + (pbwire.varint_field(6, target) if target else b"")


def running_sim(sim_id):
    """Operation.additional_channels as Journal.add fills it for a Sim's interaction."""
    return pbwire.bytes_field(5, pbwire.bytes_field(1, pbwire.varint_field(1, 1) + pbwire.varint_field(2, sim_id))
                              + pbwire.tag(2, 5) + b"\xff\xff\xff\xff")


class WindowTest(HostCase):
    """Dialogs, notifications and panels open at the player who controls the sim."""
    RING, CLOSE, SHOW = 183, 157, 40
    NOTICE, UI_UPDATE, INVENTORY = 166, 16, 175

    def setUp(self):
        HostCase.setUp(self)
        self.become_host()
        self.sim = dict((p.id, p.identity.sim_id) for p in self.rt.host.peers.values())
        self.sim[0] = 100
        self.assertEqual(len(set(self.sim.values())), 4)
        self.clear()

    def clear(self):
        self.fake.tick()
        self.link.take()
        self.fake.sent[:] = []
        self.fake.executed[:] = []

    def got(self, player):
        """Messages that reached a player since the last look."""
        if player == 0:
            out = [(m, d) for _s, m, d in self.fake.sent]
            self.fake.sent[:] = []
            return out
        return [record for _seq, records in self.batches(player) for record in records]

    def everybody(self):
        self.fake.tick()
        return [self.got(player) for player in range(4)]

    def test_a_question_opens_only_at_the_player_of_its_sim(self):
        for player in range(4):
            question = dialog(50 + player, self.sim[player])
            self.fake.game_send(self.SHOW, question)
            self.assertEqual(self.everybody(), [[(self.SHOW, question)] if i == player else [] for i in range(4)])
            call = pbwire.varint_field(1, 1) + pbwire.bytes_field(2, dialog(60 + player, self.sim[player]))
            self.fake.game_send(self.RING, call)
            self.assertEqual(self.everybody(), [[(self.RING, call)] if i == player else [] for i in range(4)])

    def test_a_question_about_nobodys_sim_goes_to_the_host_or_the_target(self):
        question = dialog(50, 999)
        self.fake.game_send(self.SHOW, question)
        self.assertEqual(self.everybody(), [[(self.SHOW, question)], [], [], []])
        question = dialog(51, 999, self.sim[2])       # an NPC asks Cem's sim
        self.fake.game_send(self.SHOW, question)
        self.assertEqual(self.everybody(), [[], [], [(self.SHOW, question)], []])

    def test_somebody_who_plays_two_sims_is_asked_for_both(self):
        first, host_sim = self.sim[3], 100
        self.link.session("host", 0, [p for p in self.PEERS if p[0] != 2])       # Cem leaves, his sim is free
        self.fake.tick()
        self.command(3, "sims.set_active", str(self.sim[2]))
        self.clear()
        for number, sim in enumerate((first, self.sim[2])):
            question = dialog(50 + number, sim)
            self.fake.game_send(self.SHOW, question)
            self.assertEqual(self.everybody(), [[], [], [], [(self.SHOW, question)]])
        # whoever selects the sim next gets its windows
        self.command(1, "sims.set_active", str(first))
        self.clear()
        question = dialog(52, first)
        self.fake.game_send(self.SHOW, question)
        self.assertEqual(self.everybody(), [[], [(self.SHOW, question)], [], []])
        # the host too, also after selecting another sim
        self.fake.client._active_sim_info = self.fake.sim_infos[self.sim[1]]
        self.fake.tick()
        question = dialog(53, host_sim)
        self.fake.game_send(self.SHOW, question)
        self.assertEqual(self.everybody(), [[(self.SHOW, question)], [], [], []])

    def test_only_the_asked_player_can_answer(self):
        self.fake.game_send(self.SHOW, dialog(50, self.sim[2]))
        self.clear()
        self.command(3, "ui.dialog.respond", "50", "1")
        self.assertEqual(self.fake.executed, [])
        self.command(2, "ui.dialog.respond", "50", "1")
        self.assertEqual([e[:2] + e[3:] for e in self.fake.executed], [("ui.dialog.respond", (50, 1), self.sim[2])])
        # the window is closed where it was open, and is forgotten
        close = (self.CLOSE, pbwire.varint_field(1, 50))
        self.assertEqual(self.everybody(), [[], [], [close], []])
        self.assertEqual(len(self.rt.host.open_windows), 0)
        # a dialog the mod knows nothing about is answered as before
        self.command(3, "ui.dialog.respond", "77", "1")
        self.assertEqual(self.fake.executed[-1][1], (77, 1))

    def ask(self, number, sim):
        """Players who are asked a question about `sim`."""
        self.clear()
        self.fake.game_send(self.SHOW, dialog(number, sim))
        return [i for i, got in enumerate(self.everybody()) if got]

    def order(self, player):
        if player:
            self.command(player, "interactions.select", "1")
        else:
            self.fake.execute("interactions.select", "1")

    def test_a_question_for_a_shared_sim_goes_to_whoever_gave_the_last_order(self):
        for player in (2, 3):
            self.command(player, "sims.set_active", "100")        # the host's sim
        self.assertEqual(self.ask(50, 100), [0])
        self.order(2)
        self.assertEqual(self.ask(51, 100), [2])
        self.command(3, "interactions.choices", "7")              # only looking
        self.assertEqual(self.ask(52, 100), [2])
        self.order(0)
        self.assertEqual(self.ask(53, 100), [0])
        self.order(3)
        self.assertEqual(self.ask(54, 100), [3])
        self.leave(3)
        self.assertEqual(self.ask(55, 100), [0])

    def test_clicking_through_the_sims_does_not_take_their_questions(self):
        sim = self.sim[2]
        self.link.session("host", 0, [p for p in self.PEERS if p[0] != 2])       # Cem leaves, his sim is free
        self.fake.tick()
        self.command(3, "sims.set_active", str(sim))
        self.assertEqual(self.ask(50, sim), [3])                  # selected right now
        self.command(3, "sims.set_active", str(self.sim[3]))
        self.assertEqual(self.ask(51, sim), [0])                  # but never told to do anything
        self.command(3, "sims.set_active", str(sim))
        self.order(3)
        self.command(3, "sims.set_active", str(self.sim[3]))
        self.assertEqual(self.ask(52, sim), [3])

    def test_an_open_question_is_never_lost_with_its_player(self):
        question = (self.SHOW, dialog(50, self.sim[2]))
        self.fake.game_send(*question)
        self.clear()
        self.leave(2)
        self.assertIn(question, self.got(0))
        self.assertEqual(self.rt.host.open_windows[50].players, {0})
        # the launcher drops a player
        question = (self.SHOW, dialog(51, self.sim[1]))
        self.fake.game_send(*question)
        self.clear()
        self.link.session("host", 0, [p for p in self.PEERS if p[0] != 1])
        self.fake.tick()
        self.assertIn(question, self.got(0))
        # the player reloads the world: its window is gone there
        question = (self.SHOW, dialog(52, self.sim[3]))
        self.fake.game_send(*question)
        self.clear()
        self.make_ready(3, activation=2)
        self.assertNotIn(question, self.got(0))
        self.assertIn(question, self.got(3))
        # a question sent into the void
        question = (self.SHOW, dialog(53, self.sim[3]))
        self.link.fail = True
        self.fake.game_send(*question)
        self.fake.tick()
        self.link.fail = False
        self.assertIn(question, self.got(0))
        self.assertEqual(self.rt.host.open_windows[53].players, {0, 3})

    def leave(self, player):
        self.link.session("host", 0, [p for p in self.PEERS if p[0] != player])
        self.fake.tick()

    def test_a_question_waits_for_its_player(self):
        question, branch = (self.SHOW, dialog(50, self.sim[2])), self.branches(2)
        self.fake.game_send(*question)
        self.clear()
        self.link.control(2, "unready", reason="x")      # in the main menu
        self.fake.tick()
        later = (self.SHOW, dialog(51, self.sim[2]))     # asked while nobody is there
        self.fake.game_send(*later)
        self.fake.game_send(self.CLOSE, pbwire.varint_field(1, 50))     # the game gave up on this one
        seen = self.everybody()
        self.assertFalse({question, branch, later} & set(seen[0]))
        self.assertEqual(seen[2], [])
        self.make_ready(2, activation=2)
        self.assertEqual(self.rt.host.peers[2].identity.sim_id, self.sim[2])
        self.assertEqual([m for m in self.got(2) if m[0] != 41], [branch, later])
        self.command(2, "ui.dialog.respond", "51", "1")
        self.assertEqual(len(self.ran()), 1)

    def test_a_question_survives_a_lost_connection(self):
        """A locked lobby goes on listing the player it lost."""
        others = [p for p in self.PEERS if p[0] != 2]
        for comes_back in (True, False):
            choice = self.branches(2)
            self.clear()
            self.expect(2, peers=others)
            self.assertNotIn(choice, self.got(0))
            if not comes_back:
                break
            self.expect(2)
            self.make_ready(2, activation=2)
            self.expect()
            self.assertEqual(self.rt.host.peers[2].identity.sim_id, self.sim[2])
            self.assertIn(choice, self.got(2))
            self.assertNotIn(choice, self.got(0))
        self.rt.host.stop_waiting()                      # sims4friends.go: they will not come back
        self.assertIn(choice, self.got(0))

    def test_end_of_the_session_hands_the_questions_to_the_host(self):
        question = (self.SHOW, dialog(50, self.sim[2]))
        self.fake.game_send(*question)
        self.clear()
        self.link.session("idle", 0, [])
        self.fake.tick()
        self.assertIn(question, self.got(0))

    def test_leaving_the_world_forgets_the_windows(self):
        self.fake.game_send(self.SHOW, dialog(50, self.sim[2]))
        self.clear()
        self.fake.leave_zone()
        self.assertEqual(len(self.rt.host.open_windows), 0)
        self.assertNotIn(self.SHOW, [m for m, _d in self.got(0)])

    def test_notifications_are_taken_out_of_the_common_stream(self):
        move = op(3, b"loc")
        mine = [op(self.NOTICE, dialog(70 + p, self.sim[p], buttons=False)) for p in range(4)]
        news = op(self.NOTICE, dialog(80, 999, buttons=False))
        self.fake.game_send(VIEW, view_update([entry(1, self.sim[1], [move, mine[1], op(21, b"act")]),
                                               entry(0, 0, [news, mine[0], mine[2]])]))
        host, ben, cem, dana = self.everybody()
        self.assertEqual(host, [(VIEW, view_update([entry(1, self.sim[1], [move, op(21, b"act")]),
                                                    entry(0, 0, [news, mine[0]])]))])
        shared = (VIEW, view_update([entry(1, self.sim[1], [move]), entry(0, 0, [news])]))
        self.assertEqual(ben, [shared, (VIEW, view_update([entry(1, self.sim[1], [mine[1]])]))])
        self.assertEqual(cem, [shared, (VIEW, view_update([entry(0, 0, [mine[2]])]))])
        self.assertEqual(dana, [shared])
        self.assertEqual(len(self.rt.host.open_windows), 0)      # nothing to answer
        # an update that holds nothing but somebody else's notification does not reach the host at all
        self.fake.game_send(VIEW, view_update([entry(0, 0, [mine[3]])]))
        self.assertEqual([len(m) for m in self.everybody()], [0, 0, 0, 1])

    def test_a_notification_with_buttons_is_answered_by_its_player_but_never_taken_over(self):
        self.fake.game_send(VIEW, view_update([entry(0, 0, [op(self.NOTICE, dialog(70, self.sim[2]))])]))
        self.clear()
        self.command(1, "ui.dialog.respond", "70", "1")
        self.assertEqual(self.fake.executed, [])
        self.link.control(2, "unready", reason="x")
        self.fake.tick()
        self.assertNotIn(VIEW, [m for m, _d in self.got(0)])

    def test_panels_open_at_whoever_asked_for_them(self):
        tree = view_update([entry(0, 0, [op(199, b"tree")])])
        self.command(2, "genealogy.show_family_tree", "5")
        self.assertEqual(self.everybody(), [[], [], [(VIEW, tree)], []])
        self.fake.execute("genealogy.show_family_tree", "5")
        self.assertEqual(self.everybody(), [[(VIEW, tree)], [], [], []])

    def test_panels_of_a_running_interaction_open_at_the_player_of_that_sim(self):
        inventory = view_update([entry(0, 0, [op(self.INVENTORY, b"inv") + running_sim(self.sim[3])])])
        self.fake.game_send(VIEW, inventory)
        self.assertEqual(self.everybody(), [[], [], [], [(VIEW, inventory)]])

    def test_photo_notebook_spellbook_and_enrollment_open_at_the_player_of_their_sim(self):
        for number in (262, 252, 900, 950):
            for player in range(4):
                panel = view_update([entry(1, self.sim[player], [op(number, b"panel")])])
                self.fake.game_send(VIEW, panel)
                self.assertEqual(self.everybody(), [[(VIEW, panel)] if i == player else [] for i in range(4)], number)

    def test_the_community_board_names_its_sim(self):
        board = view_update([entry(0, 0, [op(1000, pbwire.varint_field(1, self.sim[2]))])])
        self.fake.game_send(VIEW, board)
        self.assertEqual(self.everybody(), [[], [], [(VIEW, board)], []])

    def test_the_answer_to_a_command_reaches_only_whoever_gave_it(self):
        for number in (119, 157, 188):
            self.fake.command_op = number
            answer = view_update([entry(0, 0, [op(number, b"tree")])])
            self.command(2, "genealogy.show_family_tree", "5")
            self.assertEqual(self.everybody(), [[], [], [(VIEW, answer)], []], number)
            self.fake.game_send(VIEW, answer)           # nobody asked: everybody, as before
            self.assertEqual(self.everybody(), [[(VIEW, answer)]] * 4, number)
        # the moon's effect on the asking player's Sim; the host's own stays at the host
        self.fake.command_op = 1208
        moon = view_update([entry(0, 0, [op(1208, b"tree")])])
        self.command(2, "genealogy.show_family_tree", "5")
        self.assertEqual(self.everybody(), [[], [], [(VIEW, moon)], []])
        self.fake.game_send(VIEW, moon)
        self.assertEqual(self.everybody(), [[(VIEW, moon)], [], [], []])

    def test_the_list_of_travel_groups_stays_with_everybody(self):
        self.fake.command_op = 197
        groups = view_update([entry(0, 0, [op(197, b"tree")])])
        self.command(2, "genealogy.show_family_tree", "5")
        self.assertEqual(self.everybody(), [[(VIEW, groups)]] * 4)

    def test_the_travel_map_is_a_question(self):
        def fixed64(number, value):
            return pbwire.tag(number, 1) + value.to_bytes(8, "little")
        op_map = op(self.UI_UPDATE, fixed64(1, self.sim[1]) + pbwire.varint_field(3, 90)) + pbwire.varint_field(3, 233)
        view = view_update([entry(0, 0, [op_map])])
        self.fake.game_send(VIEW, view)
        self.assertEqual(self.everybody(), [[], [(VIEW, view)], [], []])
        self.leave(1)
        self.assertIn((VIEW, view), self.got(0))
        # other UI updates stay part of the world
        other = view_update([entry(1, self.sim[1], [op(self.UI_UPDATE, b"") + pbwire.varint_field(3, 402)])])
        self.fake.game_send(VIEW, other)
        self.assertEqual([len(m) for m in self.everybody()], [1, 0, 1, 1])

    def test_a_question_during_a_command_is_not_mistaken_for_the_hosts(self):
        """While a player's command runs the game's active sim is that player's."""
        def ask(*_args, _session_id=0):
            for owner in (self.sim[2], self.sim[0], 999):
                self.fake.distributor.add_event(self.SHOW, dialog(owner, owner), immediate=True)
        self.rt.hooks._closures["test.ask"] = ask
        self.command(2, "test.ask")
        cem, host, npc = [(self.SHOW, dialog(o, o)) for o in (self.sim[2], self.sim[0], 999)]
        self.assertEqual(self.everybody(), [[host], [], [cem, npc], []])

    # ---- jobs

    CLOSE_REPORT = "careers.on_career_event_scoring_dialog_close"

    def report(self, player):
        """The report after a job event, the way CareerBase sends it."""
        self.fake.career_service._save_lock = object()
        view = view_update([entry(3, self.sim[player], [op(253, b"report")])])
        self.fake.game_send(VIEW, view)
        return VIEW, view

    def branches(self, player):
        career = self.fake.sim_infos[self.sim[player]].career_tracker.careers[900]
        career._pending_promotion = True
        choice = pbwire.varint_field(1, self.sim[player]) + pbwire.varint_field(3, 1)
        view = view_update([entry(3, self.sim[player], [op(151, choice)])])
        self.fake.game_send(VIEW, view)
        return VIEW, view

    def ran(self):
        done = [(name, args[0]) for name, args, _kw, _sim in self.fake.executed]
        self.fake.executed[:] = []
        return done

    def test_the_report_after_a_job_event_belongs_to_one_player(self):
        report = self.report(2)
        self.assertEqual(self.everybody(), [[], [], [report], []])
        sim = self.sim[2]
        self.command(1, self.CLOSE_REPORT, str(sim))             # would send Cem's sim home
        self.assertEqual(self.ran(), [])
        self.command(2, self.CLOSE_REPORT, str(sim))
        self.assertEqual(self.ran(), [(self.CLOSE_REPORT, sim)])
        self.command(2, self.CLOSE_REPORT, str(sim))             # once is enough
        self.assertEqual(self.ran(), [])
        self.assertEqual(len(self.rt.host.open_windows), 0)
        report = self.report(0)
        self.assertEqual(self.everybody(), [[report], [], [], []])

    def test_the_branch_of_a_promotion_is_chosen_once_by_its_player(self):
        choice = self.branches(1)
        self.assertEqual(self.everybody(), [[], [choice], [], []])
        self.rt.host.peers[3].identity.sim_id = self.sim[1]
        args = ("careers.select", str(self.sim[1]), "900", "7", "0", "0", "0")
        self.command(2, *args)
        self.assertEqual(self.ran(), [])
        self.command(1, *args)
        self.assertEqual(len(self.ran()), 1)
        self.command(3, *args)                                    # shares the sim, was too late
        self.assertEqual(self.ran(), [])
        # taking a new job and quitting one are not answers to it
        self.command(1, "careers.select", str(self.sim[1]), "901", "7", "0", "0", "0")
        self.command(1, "careers.select", str(self.sim[1]), "900", "7", "0", "0", "1")
        self.assertEqual(len(self.ran()), 2)

    def test_a_branch_the_host_chose_does_not_block_the_next_job(self):
        self.branches(2)
        self.link.control(2, "unready", reason="x")
        self.fake.tick()
        sim = str(self.sim[2])
        self.make_ready(2, activation=2)
        self.assertEqual(self.rt.host.peers[2].identity.sim_id, self.sim[2])
        self.command(2, "careers.select", sim, "900", "7", "0", "0", "0")
        self.clear()                                     # still open: it is the player's again
        self.fake.execute("careers.select", sim, "900", "7", "0", "0", "0")
        self.clear()
        self.command(2, "careers.select", sim, "901", "7", "0", "0", "0")
        self.assertEqual(len(self.ran()), 1)

    def test_taking_another_job_does_not_answer_the_open_branch(self):
        choice = self.branches(2)
        self.clear()
        self.command(2, "careers.select", str(self.sim[2]), "901", "7", "0", "0", "0")
        self.assertEqual(len(self.ran()), 1)
        self.clear()
        self.leave(2)
        self.assertIn(choice, self.got(0))

    def test_job_windows_are_never_lost_with_their_player(self):
        report, choice = self.report(2), self.branches(2)
        self.clear()
        self.link.control(2, "unready", reason="x")
        self.fake.tick()
        seen = self.got(0)
        self.assertIn(report, seen)                      # it blocks saving and asks nothing
        self.assertNotIn(choice, seen)
        self.leave(2)
        seen = self.got(0)
        self.assertIn(choice, seen)
        self.assertNotIn(report, seen)
        # what has been answered meanwhile does not come back
        self.rt.host.peers[3].identity.sim_id = self.sim[1]
        self.report(1)
        self.fake.career_service._save_lock = None
        self.clear()
        self.link.control(1, "unready", reason="x")
        self.link.control(3, "unready", reason="x")
        self.fake.tick()
        self.assertNotIn(VIEW, [m for m, _d in self.got(0)])

    def slam(self, player):
        return VIEW, view_update([entry(3, self.sim[player], [op(16, b"") + pbwire.varint_field(3, 207)])])

    def test_the_event_planner_opens_at_the_player_of_the_planning_sim(self):
        # MSG_SITUATION_PREPARE and answers to the planner's commands, then the answer of the recipes' picker
        for context in (196, 197, 198, 231, 1228):
            planner = VIEW, view_update([entry(3, self.sim[2], [op(16, b"") + pbwire.varint_field(3, context)])])
            self.fake.game_send(*planner)
            self.assertEqual(self.everybody(), [[], [], [planner], []])
        for op_type in (238, 320):                      # the family tree's content, an info sign
            sign = VIEW, view_update([entry(3, self.sim[2], [op(op_type, b"")])])
            self.fake.game_send(*sign)
            self.assertEqual(self.everybody(), [[], [], [sign], []])

    def test_a_promotion_is_celebrated_at_its_player(self):
        slam = sys.modules["ui.screen_slam"].ScreenSlam()
        for player in range(4):
            slam.send_screen_slam_message(self.fake.sim_infos[self.sim[player]], "title")
            self.fake.distributor.process()
            self.assertEqual(self.everybody(), [[self.slam(player)] if i == player else [] for i in range(4)])
            self.assertTrue(slam.active_sim_only)
        # nobody else plays: exactly the game's own behaviour
        for peer in (1, 2, 3):
            self.link.control(peer, "unready", reason="x")
        self.fake.tick()
        self.clear()
        slam.send_screen_slam_message(self.fake.sim_infos[self.sim[1]], "title")
        self.fake.distributor.process()
        self.assertEqual(self.got(0), [])

    def test_the_medal_of_a_job_event_goes_to_those_who_took_part(self):
        Slam = sys.modules["ui.screen_slam"].ScreenSlam
        infos = self.fake.sim_infos
        medal, promotion = Slam(), Slam()
        event = sys.modules["situations.base_situation"].BaseSituation([infos[self.sim[2]], infos[self.sim[3]]])
        event.screen_slam_gold = types.SimpleNamespace(        # a snippet, as in the game's tuning
            value=medal, send_screen_slam_message=medal.send_screen_slam_message)
        event.on_remove()
        self.fake.distributor.process()
        self.assertEqual(self.everybody(), [[], [], [self.slam(2)], [self.slam(3)]])
        # a promotion that happens while the event ends stays with its sim
        event.on_score = lambda: promotion.send_screen_slam_message(infos[100], "title")
        event.on_remove()
        self.fake.distributor.process()
        self.assertEqual(self.everybody(), [[self.slam(0)], [], [self.slam(2)], [self.slam(3)]])

    def test_a_reached_goal_is_told_to_the_player_who_reached_it(self):
        infos = self.fake.sim_infos
        Goal = sys.modules["situations.situation_goal"].SituationGoal
        event = sys.modules["situations.base_situation"].BaseSituation([infos[self.sim[3]]])
        for goal, player in ((Goal(infos[self.sim[2]], None), 2), (Goal(None, event), 3), (Goal(infos[100], event), 0),
                             (Goal(None, None), 0)):
            goal._display_goal_completed_dialogs()
            question = (self.SHOW, pbwire.varint_field(1, 60) + pbwire.varint_field(5, self.sim[player]))
            self.assertEqual(self.everybody(), [[question] if i == player else [] for i in range(4)])
            self.assertEqual(self.rt.hooks.active_sim_id(), 100)

    def test_a_question_about_the_other_sim_goes_to_its_player(self):
        """Seen in a round (17.12.): the player whose Sim had talked was asked what the host's Sim likes."""
        infos, Moment = self.fake.sim_infos, sys.modules["interactions.utils.adventure"].AdventureMoment
        nobodys = types.SimpleNamespace(id=999)
        for target, subjects, player in ((infos[100], ["TargetSim"], 0), (infos[self.sim[3]], ["TargetSim"], 3),
                                         (infos[100], ["Actor"], 2), (infos[100], ["Actor", "TargetSim"], 2),
                                         (infos[100], [], 2), (nobodys, ["TargetSim"], 2), (None, ["TargetSim"], 2)):
            Moment(infos[self.sim[2]], target, subjects).run_adventure()
            question = (self.SHOW, pbwire.varint_field(1, 60) + pbwire.varint_field(5, self.sim[player]))
            self.assertEqual(self.everybody(), [[question] if i == player else [] for i in range(4)])

    def test_a_conversation_waits_for_another_players_busy_sim(self):
        """Seen in the game (17.12.): after ten minutes of the game the order was gone."""
        Social = sys.modules["interactions.social.social_super_interaction"].SocialSuperInteraction
        mine, theirs = self.fake.sim_infos[self.sim[2]], self.fake.sim_infos[100]
        nobodys = types.SimpleNamespace(id=999)
        for sim in (mine, theirs, nobodys):
            sim.si_state, sim.queue = [], []
        for target, busy, source, waits in ((theirs, "menu", "menu", True), (theirs, "autonomy", "menu", False),
                                            (theirs, None, "menu", False), (theirs, "menu", "autonomy", False),
                                            (nobodys, "menu", "menu", False)):
            target.si_state[:] = [Social(target, None, busy)] if busy else []
            order = Social(mine, target, source)
            mine.queue[:] = [order]
            for _ in range(5):
                self.fake.sim_now += 8
                order._check_target_status()
            self.assertEqual(order.is_finishing, not waits, (busy, source))

    def test_an_order_does_not_end_what_another_player_still_wants_to_say(self):
        """Seen in the game (17.12.): the other one's orders in the conversation were gone at once."""
        Social = sys.modules["interactions.social.social_super_interaction"].SocialSuperInteraction
        Queue = sys.modules["interactions.interaction_queue"].InteractionQueue
        mine, theirs = self.fake.sim_infos[self.sim[2]], self.fake.sim_infos[100]
        nobodys = types.SimpleNamespace(id=999)
        for other, says, source, by, stays in ((theirs, 1, "menu", theirs, True), (theirs, 0, "menu", theirs, False),
                                               (theirs, 1, "autonomy", theirs, False),
                                               (theirs, 1, "menu", mine, False),       # only my own sentence, answered
                                               (nobodys, 1, "menu", nobodys, False)):
            group = [mine, other]
            sides = []
            for sim, target in ((mine, other), (other, mine)):
                side = Social(sim, target)
                side.social_group, sim.si_state, sim.queue = group, [side], Queue(sim)
                sides.append(side)
            other.queue.extend([Social(by, mine, source)] * says)
            order, answer = Social(mine, None), Social(mine, other)
            mine.queue._on_user_driven_action(order)
            self.assertEqual(order.get_sims_with_invalid_paths(), {mine} if stays else set())       # it waits
            self.assertEqual(answer.get_sims_with_invalid_paths(), set())
            self.assertEqual(sides[0].is_finishing, not stays, (says, source))
            self.assertTrue(sides[0].cancel_on_user_directed_action)      # afterwards as the game has it

    def test_a_renamed_game_class_costs_only_its_own_hook(self):
        module = sys.modules["situations.situation_goal"]
        del module.SituationGoal
        self.rt.hooks.install_world_hooks()
        self.test_a_promotion_is_celebrated_at_its_player()

    def test_damaged_windows_go_to_everybody(self):
        self.fake.game_send(self.SHOW, b"dialog")
        self.assertEqual(self.everybody(), [[(self.SHOW, b"dialog")]] * 4)
        broken = view_update([entry(0, 0, [op(self.NOTICE, b"\x0a\x7f")])])
        self.fake.game_send(VIEW, broken)
        self.assertEqual(self.everybody(), [[(VIEW, broken)]] * 4)

    def test_without_other_players_everything_stays_with_the_host(self):
        self.link.session("host", 0, self.PEERS[:1])
        self.fake.tick()
        self.clear()
        question = (self.SHOW, dialog(50, self.sim[2]))
        self.fake.game_send(*question)
        self.assertEqual(self.everybody(), [[question], [], [], []])


class DragTest(HostCase):
    """Inventories: every player drags, drops and sells on their own."""
    START, END, CANCEL = 168, 169, 170

    def setUp(self):
        HostCase.setUp(self)
        self.become_host()
        self.clear()

    clear, got, everybody = WindowTest.clear, WindowTest.got, WindowTest.everybody

    def shown(self):
        """Per player: the drag operations that arrived, as (type, object)."""
        out = []
        for records in self.everybody():
            seen = []
            for msg_id, data in records:
                if msg_id == VIEW:
                    for operation, _entry in pbwire.view_update_operations(data):
                        payload = dict((n, v) for n, _w, v, _s, _e in pbwire.fields(operation))[2]
                        seen.append((pbwire.operation_type(operation), int.from_bytes(next(pbwire.fields(payload))[2], "little")))
            out.append(seen)
        return out

    def drop(self, peer, obj_id, x=1.5):
        place = wire.encode_drop(obj_id, [77, 1, 0], [x, 0.0, -2.25, 0.0, 1.0, 0.0, 0.0], 0, None, 0)
        self.command(peer, wire.DROP_COMMAND, place)

    def test_a_drag_shows_only_at_the_player_and_lands_where_it_was_dropped(self):
        self.command(1, "live_drag.start", "501", "1")
        self.assertEqual(self.shown(), [[], [(self.START, 501)], [], []])
        self.drop(1, 501)
        self.assertEqual(self.shown(), [[], [(self.END, 501)], [], []])
        zone, surface, transform, parent, joint, slot = self.fake.things[501].location
        self.assertEqual((zone, tuple(surface), parent, joint, slot), (77, (77, 1, 0), 0, None, 0))
        self.assertEqual(tuple(transform.translation) + tuple(transform.orientation),
                         (1.5, 0.0, -2.25, 0.0, 1.0, 0.0, 0.0))
        self.assertFalse(self.fake.things[501].reserved)
        self.assertEqual(self.rt.host.drags, {})
        self.drop(1, 501, x=9.0)                           # not dragging it any more
        self.assertEqual(self.fake.things[501].location[2].translation.x, 1.5)
        self.assertEqual(self.shown(), [[], [(self.CANCEL, 501)], [], []])

    def test_where_the_host_put_a_players_object_is_logged(self):
        self.command(1, "live_drag.start", "501", "1")
        lines = []
        with mock.patch.object(runtime.log, "info", side_effect=lines.append), \
                mock.patch.object(runtime.log, "warn", side_effect=lines.append), \
                mock.patch.object(gamehooks, "object_place",
                                  return_value={"pos": [1.5, 0.0, -2.25], "level": 0, "parent": 0}):
            self.drop(1, 501)
        self.assertIn("Host: object 501 of Ben stands at [1.5, 0.0, -2.25], level 0, on - "
                      "(wanted [1.5, 0.0, -2.25], on -)", lines)

    def test_the_player_learns_what_it_drags(self):
        def told():
            found = [(peer, m["things"]) for peer, m in self.link.controls(kind="drag")]
            self.link.take()
            return found
        told()
        self.command(1, "live_drag.start", "501", "1")
        self.assertEqual(told(), [(1, [[501, 9501, 0, None]])])           # in an inventory
        self.drop(1, 501)
        self.assertEqual(told(), [(1, [])])
        fake, m, r = self.fake, sys.modules["sims4.math"], sys.modules["routing"]
        fake.things[501].location = m.Location(
            m.Transform(m.Vector3(1.0, 2.0, 3.0), m.Quaternion(0.0, 0.5, 0.0, 1.0)), r.SurfaceIdentifier(77, 0, 0))
        self.command(1, "live_drag.start", "501", "1")
        self.assertEqual(told(), [(1, [[501, 9501, 0, [[77, 0, 0], [1.0, 2.0, 3.0, 0.0, 0.5, 0.0, 1.0]]]])])
        self.drop(1, 501)
        told()
        fake.things[501].location = None
        self.command(1, "live_drag.start", "501", "1")
        self.command(1, "live_drag.sell", "501", "0")
        told()
        self.command(1, "ui.dialog.respond", "90", "1")
        self.assertEqual(told(), [(1, [])])

    def test_all_players_drag_at_the_same_time(self):
        self.fake.execute("live_drag.start", "503", "1")                 # the host player
        self.command(1, "live_drag.start", "501", "1")
        self.command(2, "live_drag.start", "502", "1")
        self.assertEqual(self.shown(), [[(self.START, 503)], [(self.START, 501)], [(self.START, 502)], []])
        self.assertEqual([o.id for o in self.fake.client._live_drag_objects], [503])
        self.drop(2, 502)
        self.assertEqual([self.fake.things[i].reserved for i in (501, 502, 503)], [True, False, True])
        self.command(1, "live_drag.canceled", "501")
        self.fake.execute("live_drag.canceled", "503")
        self.assertEqual(self.shown(), [[(self.CANCEL, 503)], [(self.CANCEL, 501)], [(self.END, 502)], []])
        self.assertFalse(any(thing.reserved for thing in self.fake.things.values()))

    def test_nobody_can_grab_what_somebody_else_is_dragging(self):
        self.command(1, "live_drag.start", "501", "1")
        self.shown()
        self.command(2, "live_drag.start", "501", "1")
        self.fake.execute("live_drag.start", "501", "1")                 # nor can the host
        self.assertEqual(self.shown(), [[(self.CANCEL, 501)], [], [(self.CANCEL, 501)], []])
        self.drop(1, 501)
        self.assertEqual(self.shown(), [[], [(self.END, 501)], [], []])
        self.assertIsNotNone(self.fake.things[501].location)
        # the other way round
        self.fake.execute("live_drag.start", "502", "1")
        self.command(1, "live_drag.start", "502", "1")
        self.assertEqual(self.shown(), [[(self.START, 502)], [(self.CANCEL, 502)], [], []])
        self.assertTrue(self.fake.things[502].reserved)

    def test_the_game_ends_the_right_drag(self):
        self.fake.execute("live_drag.start", "503", "1")
        self.command(1, "live_drag.start", "501", "1")
        self.shown()
        self.fake.client.cancel_live_drag(self.fake.things[501])              # e.g. the object is destroyed
        self.assertEqual(self.shown(), [[], [(self.CANCEL, 501)], [], []])
        self.assertEqual([self.fake.things[i].reserved for i in (501, 503)], [False, True])
        self.assertEqual([o.id for o in self.fake.client._live_drag_objects], [503])

    def test_selling_asks_the_player_who_sells(self):
        self.command(1, "live_drag.start", "501", "1")
        self.command(1, "live_drag.sell", "501", "0")
        asked = [[m for m, _d in records if m == 40] for records in self.everybody()]
        self.assertEqual(asked, [[], [40], [], []])
        self.command(2, "ui.dialog.respond", "90", "1")
        self.assertFalse(self.fake.things[501].sold)
        self.command(1, "ui.dialog.respond", "90", "1")
        self.assertTrue(self.fake.things[501].sold)
        self.assertEqual(self.shown(), [[], [(self.END, 501)], [], []])

    def test_a_player_who_leaves_lets_go(self):
        self.command(1, "live_drag.start", "501", "1")
        self.command(1, "live_drag.sell", "501", "0")
        self.command(2, "live_drag.start", "502", "1")
        self.clear()
        self.link.control(1, "unready", reason="x")
        self.link.session("host", 0, [p for p in self.PEERS if p[0] != 2])
        self.fake.tick()
        self.assertFalse(any(thing.reserved or thing.sold for thing in self.fake.things.values()))
        self.assertNotIn(40, [m for m, _d in self.got(0)])               # no sale question for the host
        self.assertEqual((self.rt.host.drags, dict(self.rt.host.open_windows), self.fake.dialogs), ({}, {}, {}))
        self.command(3, "live_drag.start", "501", "1")                   # free again
        self.assertTrue(self.fake.things[501].reserved)

    def test_a_stack_goes_on_with_its_next_object(self):
        self.command(1, "live_drag.start", "501", "1")
        self.shown()
        end = pbwire.fixed64_field(1, 501) + pbwire.fixed64_field(4, 502)
        self.fake.game_send(VIEW, view_update([entry(0, 0, [op(self.END, end)])]))
        self.assertEqual(self.shown(), [[], [(self.END, 501)], [], []])
        self.assertEqual(self.rt.host.drags, {502: 1})

    def test_a_drop_that_fails_lets_go_of_the_object(self):
        for text in (wire.encode_drop(501, [77, 1, 9], [0.0] * 7, 0, None, 0), "[]"):     # no such surface; unreadable
            self.command(1, "live_drag.start", "501", "1")
            self.shown()
            self.command(1, wire.DROP_COMMAND, text)
            self.assertEqual(self.shown(), [[], [(self.CANCEL, 501)], [], []])
            self.assertFalse(self.fake.things[501].reserved)
            self.assertIsNone(self.fake.things[501].location)

    def test_a_players_buy_mode_happens_in_the_hosts_world(self):
        fake = self.fake
        number = [2.0, 0.0, 3.0, 0.0, 0.0, 0.0, 1.0]
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["create", 777, 443087, 0, 1, 0],
                                                         ["place", 777, [77, 0, 1], number, 0, [0, 0], 0],
                                                         ["funds", -160, 5]]))
        self.assertEqual(fake.buy_calls, [("create", 777, 443087), ("place", 777, 0, (0, 0), 0),
                                          ("funds", -160, 4242, 5)])
        self.assertEqual(fake.funds, 840)
        self.assertEqual(fake.things[777].location.transform.translation.x, 2.0)
        self.assertEqual(fake.things[777].household_owner_id, 4242)        # the household owns it
        fake.buy_calls[:] = []
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["move", 501, [77, 0, 1], number, 0, [0, 0], 0],
                                                         ["funds", 72, 6], ["destroy", 777]]))
        self.assertEqual(fake.buy_calls, [("place", 501, 0, (0, 0), 0), ("reset", 501), ("funds", 72, 4242, 6), ("destroy", 777)])
        self.assertEqual(fake.things[501].location.transform.translation.x, 2.0)
        self.assertNotIn(777, fake.things)
        for text in ("[]", "[[\"create\",1]]", "[[\"steal\",1]]", "[[\"funds\",1.5,5]]", "x"):
            self.command(1, wire.BUY_COMMAND, text)
        self.assertEqual(len(fake.buy_calls), 4)
        fake.buy_calls[:] = []
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["create", 778, 1, 0, 1, 0], ["funds", -5000, 5]]))
        self.assertEqual(fake.buy_calls, [])                                # too dear: nothing at all
        self.assertNotIn(778, fake.things)
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["create", 779, 1, 0, 1, 0], ["destroy", 999]]))
        self.assertEqual(fake.buy_calls, [])                                # 999 is not there: nothing either
        self.assertNotIn(779, fake.things)

    def test_a_player_gives_an_object_another_colour(self):
        fake = self.fake
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["look", 501, 3]]))
        self.assertEqual((fake.buy_calls, fake.things[501].definition.id), ([("look", 501, 3)], 3))
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["look", 501, 4], ["look", 999, 1]]))
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["look", 501, 100000000]]))     # no such definition
        self.assertEqual(fake.things[501].definition.id, 3)                 # 999 is not there: nothing at all

    def stock_told(self):
        return [m for _p, m in self.link.controls(1, "stock")]

    def test_the_household_inventory_in_a_players_buy_mode(self):
        """Seen in the game (16.12.): what a player put away was only destroyed at the host, and what it took out
        stayed in the host's inventory as well."""
        fake = self.fake
        number = [2.0, 0.0, 3.0, 0.0, 0.0, 0.0, 1.0]
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["store", 501, ""]]))
        self.assertNotIn(501, fake.things)
        self.assertEqual(fake.stock, {501: b"501:moved"})
        fake.tick()
        told = self.stock_told()
        self.assertEqual([(i, base64.b64decode(d)) for i, d in told[0]["things"]], [(501, b"501:moved")])
        self.assertEqual(told[0]["gone"], [])
        self.link.take()
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["create", 501, 9501, 0, 1, 0],
                                                         ["place", 501, [77, 0, 1], number, 0, [0, 0], 0], ["take", 501]]))
        self.assertEqual(fake.stock, {})
        self.assertEqual(fake.things[501].attributes, b"501:moved")     # comes out as it went in
        fake.tick()
        self.assertEqual([(m["things"], m["gone"]) for m in self.stock_told()], [([], [501])])
        # something the host's world does not have: with its data; sold from the inventory: only out of it
        saved = base64.b64encode(b"900:quality").decode("ascii")
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["store", 900, saved]]))
        self.assertEqual(fake.stock, {900: b"900:quality"})
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["take", 900], ["funds", 16, 6]]))
        self.assertEqual((fake.stock, fake.funds), ({}, 1016))
        for steps in ([["take", 900], ["funds", 16, 6]], [["store", 999, ""]]):       # not there: nothing at all
            self.command(1, wire.BUY_COMMAND, wire.encode_buy(steps))
        self.assertEqual((fake.stock, fake.funds), ({}, 1016))

    def test_what_stands_on_sold_furniture_goes_into_the_household_inventory(self):
        fake = self.fake
        gone = types.SimpleNamespace(id=504, is_sim=False)      # stood on 502 and went along with it
        fake.things[501].on_it = [fake.things[502], fake.things[503], gone]
        before = fake.funds
        # the player's game put away the thing it knows (503) and sold the furniture; it has no copy of 502
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["store", 503, ""], ["funds", 72, 6], ["destroy", 501]]))
        self.assertEqual(fake.funds - before, 72)
        self.assertEqual(sorted(fake.stock), [502, 503])
        self.assertNotIn(501, fake.things)

    def test_a_sale_that_is_undone_brings_the_object_back_as_it_was(self):
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["funds", 72, 6], ["destroy", 501]]))
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["create", 501, 9501, 0, 1, 0], ["funds", -72, 3]]))
        self.assertEqual(self.fake.things[501].attributes, b"501:as it was")

    def test_windows_during_a_players_buy_go_to_whom_they_concern(self):
        """What the game shows while a player's buy runs must not cost anybody the objects in the same message."""
        fake, notice = self.fake, 166
        during = view_update([entry(1, 501, [op(3, b"moved")]), entry(0, 0, [op(notice, dialog(70))]),
                              entry(0, 0, [op(notice, dialog(71, owner=100))])])
        funds = sys.modules["build_buy"].c_api_modify_household_funds

        def funds_and_window(*args):
            fake.game_send(VIEW, during)
            return funds(*args)
        with mock.patch.object(sys.modules["build_buy"], "c_api_modify_household_funds", funds_and_window):
            self.command(1, wire.BUY_COMMAND, wire.encode_buy([["funds", 72, 6]]))
        seen = [[t for m, data in records if m == VIEW for t in pbwire.view_update_op_types(data)]
                for records in self.everybody()]
        self.assertEqual(seen, [[3, notice], [3, notice], [3], [3]])    # 70 at the buyer, 71 at the host

    def test_an_object_moved_by_somebody_else_is_shown_anew(self):
        """Seen in the game (17.12.): whoever held it in the own buy mode did not see it any more."""
        bb = sys.modules["build_buy"]
        move = wire.encode_buy([["move", 501, [77, 0, 1], [2.0, 0.0, 3.0, 0.0, 0.0, 0.0, 1.0], 0, [0, 0], 0]])

        def renew(ids):
            self.fake.game_send(VIEW, view_update([entry(1, 101, [op(1, b"anew")])]))
            return len(ids)

        def got():
            return [b"anew" in b"".join(d for _seq, records in self.batches(i) for _m, d in records) for i in (1, 2)]
        with mock.patch.object(gamehooks, "renew_objects", side_effect=renew) as anew:
            self.command(1, wire.BUY_COMMAND, move)
            anew.assert_not_called()                                # the host has no buy mode open
            bb.c_api_buildbuy_session_begin(77, 1)
            self.command(1, wire.BUY_COMMAND, move)
            anew.assert_called_once_with([501])                     # the host player may hold it, alone
            self.fake.tick()
            self.assertEqual(got(), [False, False])
            self.assertIn(b"anew", b"".join(d for _s, _m, d in self.fake.sent))
            self.assertEqual(self.link.controls(None, "lend"), [])  # nothing is new or gone
            bb.c_api_buildbuy_session_end(77, 1, None)
            self.command(1, wire.BUY_COMMAND, move)
            self.assertEqual(anew.call_count, 1)
            self.fake.tick()
            self.link.take()
            self.fake.sent[:] = []
            self.link.control(2, "renew", ids=[501])                # a player asks for it
            self.fake.tick()
        self.assertEqual(anew.call_args, mock.call([501]))
        self.assertEqual(got(), [False, True])
        self.assertNotIn(b"anew", b"".join(d for _s, _m, d in self.fake.sent))

    def test_players_get_copies_of_what_the_hosts_world_made(self):
        fake = self.fake
        number = [2.0, 0.0, 3.0, 0.0, 0.0, 0.0, 1.0]
        self.command(1, wire.BUY_COMMAND, wire.encode_buy([["create", 777, 443087, 0, 1, 0],
                                                         ["place", 777, [77, 0, 1], number, 0, [0, 0], 0]]))
        fake.game_send(VIEW, view_update([entry(1, 777, [op(41)]), entry(1, 502, [op(1)])]))
        fake.tick()
        lends = [m for p, m in self.link.controls(1, "lend")]
        self.assertEqual(len(lends), 1)
        self.assertEqual([t[:3] for t in lends[0]["things"]], [[777, 443087, 0]])
        self.assertEqual(lends[0]["things"][0][3][1][:3], [2.0, 0.0, 3.0])
        self.assertEqual(lends[0]["gone"], [502])

    def test_malformed_drops_are_ignored(self):
        for text in ("", "[]", "[501,null,null,0,null,0]", '[501,null,[NaN,0,0,0,0,0,1],0,null,0]',
                     '["501",null,[0,0,0,0,0,0,1],0,null,0]', '[501,[1],[0,0,0,0,0,0,1],0,null,0]'):
            self.command(1, wire.DROP_COMMAND, text)
        self.command(1, wire.DROP_COMMAND)
        self.assertIsNone(self.fake.things[501].location)


class OnlyOnePlayerTest(HostCase):
    """With a single remote player nobody is left to stream to once it goes."""
    PEERS = [(0, "Hanna"), (1, "Ben")]

    def leave_while_selling(self, leave):
        self.become_host(ready=(1,))
        self.command(1, "live_drag.start", "501", "1")
        self.command(1, "live_drag.sell", "501", "0")
        self.fake.tick()
        self.fake.sent[:] = []
        leave()
        self.fake.tick()
        self.assertEqual([m for _s, m, _d in self.fake.sent if m == 40], [])     # no question for the host
        self.assertEqual(self.fake.dialogs, {})
        self.assertFalse(self.things_reserved_or_sold())
        self.assertEqual((dict(self.rt.host.open_windows), self.rt.host.drags), ({}, {}))

    def things_reserved_or_sold(self):
        return any(thing.reserved or thing.sold for thing in self.fake.things.values())

    def test_leaving_the_world_while_selling(self):
        self.leave_while_selling(lambda: self.link.control(1, "unready", reason="x"))

    def test_leaving_the_session_while_selling(self):
        self.leave_while_selling(lambda: self.link.session("host", 0, self.PEERS[:1]))

    def test_a_newcomer_gets_a_sim_that_is_at_home(self):
        self.fake.sim_infos[101].here = False
        self.become_host(ready=(1,))
        self.assertEqual(self.rt.host.peers[1].identity.sim_id, 102)


    def test_a_question_waits_for_the_only_player(self):
        self.become_host(ready=(1,))
        sim = self.rt.host.peers[1].identity.sim_id
        question = (40, dialog(50, sim))
        self.fake.game_send(*question)
        self.fake.tick()
        self.link.control(1, "unready", reason="x")
        self.fake.tick()
        later = (40, dialog(51, sim))
        self.fake.game_send(*later)
        self.fake.tick()
        self.assertEqual([m for _s, m, _d in self.fake.sent if m == 40], [])
        self.link.take()
        self.make_ready(1, activation=2)
        self.assertEqual(self.rt.host.peers[1].identity.sim_id, sim)
        got = [record for _seq, records in self.batches(1) for record in records]
        self.assertEqual([m for m in got if m[0] == 40], [question, later])
        self.link.session("host", 0, self.PEERS[:1])
        self.fake.tick()
        self.assertEqual([(m, d) for _s, m, d in self.fake.sent if m == 40], [question, later])


class LagLogTest(HostCase):
    """What the log says about standstills, round trips and a player behind."""

    def setUp(self):
        super().setUp()
        self.now = 1000.0
        self.rt.clock = lambda: self.now
        self.lines = []
        for name in ("info", "warn"):
            patcher = mock.patch.object(runtime.log, name, side_effect=self.lines.append)
            patcher.start()
            self.addCleanup(patcher.stop)

    def logged(self, fragment):
        return [line for line in self.lines if fragment in line]

    def test_a_standstill_in_the_world_is_logged_but_not_the_loading_screen(self):
        self.link.session("host", 0, self.PEERS)
        self.fake.tick()
        self.now += 30                                     # loading, no world yet
        self.fake.finish_loading()
        self.fake.tick()
        self.assertEqual(self.logged("stand"), [])
        self.now += 3.5
        self.fake.tick()
        self.assertEqual(self.logged("stood still"), ["The game stood still for 3.5 s (no tick in the world)"])

    def test_ready_players_are_pinged_and_who_does_not_answer_is_named(self):
        self.link.inbound.put(("up",))
        self.become_host(ready=(1, 2))
        self.link.take()
        self.now += runtime.STATUS_INTERVAL + 1
        self.fake.tick()
        pings = self.link.controls(kind="ping")
        self.assertEqual(sorted(p for p, _m in pings), [1, 2])
        self.now += 0.7
        self.link.control(1, "pong", id=pings[0][1]["id"] if pings[0][0] == 1 else pings[1][1]["id"])
        self.fake.tick()
        self.assertEqual(self.logged("Ping to"), ["Ping to Ben: 700 ms"])
        self.now += runtime.STATUS_INTERVAL
        self.fake.tick()
        self.assertEqual(len(self.logged("No answer from Cem")), 1)

    def test_a_player_logs_silence_from_the_host(self):
        self.link.session("client", 2, self.PEERS)
        self.fake.tick()
        self.fake.finish_loading()
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False, accepted=True)
        self.fake.tick()
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, [(VIEW, b"a")]))
        self.fake.tick()
        self.now += 1
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(1, [(VIEW, b"b")]))
        self.fake.tick()
        self.now += 5
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(2, [(VIEW, b"c")]))
        self.fake.tick()
        self.assertEqual(self.logged("nothing came"), ["Player: nothing came from the host for 5.0 s"])
        # The host announced that it saves: the next pause is no fault.
        self.link.control(0, "saving")
        self.fake.tick()
        self.now += 4
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(3, [(VIEW, b"d")]))
        self.fake.tick()
        self.now += 4
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(4, [(VIEW, b"e")]))
        self.fake.tick()
        self.assertEqual(self.logged("nothing came"), ["Player: nothing came from the host for 5.0 s",
                                                       "Player: the host saved, nothing came for 4.0 s",
                                                       "Player: nothing came from the host for 4.0 s"])

    def test_a_player_logs_falling_behind_and_catching_up(self):
        self.link.session("client", 2, self.PEERS)
        self.fake.tick()
        self.fake.finish_loading()
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False, accepted=True)
        self.fake.tick()
        with mock.patch.object(runtime, "INJECT_MAX", 1):
            self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, [(VIEW, b"a"), (VIEW, b"b"), (VIEW, b"c")]))
            self.fake.tick()
            self.now += 3
            self.fake.tick()
            self.assertEqual(self.logged("behind"), ["Player: 3.0 s behind, 1 messages waiting"])
            self.now += 1
            self.fake.tick()
        self.assertEqual(self.logged("cleared"), ["Player: backlog cleared after 4.0 s"])

    def test_every_command_of_a_player_gets_its_result_and_time(self):
        self.become_host(ready=(1,))
        self.link.take()
        self.command(1, "interactions.choices", "1")
        self.command(1, "no.such.command")
        done = [m for _p, m in self.link.controls(1, "done")]
        self.assertEqual([(m["seq"], m["result"]) for m in done], [(1, "done"), (1, "unknown")])

    def test_a_player_logs_the_round_trip_of_its_command(self):
        self.link.session("client", 2, self.PEERS)
        self.fake.tick()
        self.fake.finish_loading()
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False, accepted=True)
        self.fake.tick()
        self.fake.execute("interactions.choices", "1")
        seq = wire.decode_command(self.link.take(proto.CH_COMMAND)[-1][2])[0]
        self.now += 0.25
        self.link.control(0, "done", seq=seq, result="done", ms=4)
        self.fake.tick()
        self.assertEqual(self.logged("at the host"),
                         ["Player: 'interactions.choices' at the host done after 250 ms (4 ms there)"])

    def test_saving_is_logged_with_its_length(self):
        self.become_host(ready=())
        with mock.patch.object(gamehooks, "is_saving", return_value=True):
            self.fake.tick()
            self.now += 4
            self.fake.tick()
        self.fake.tick()
        self.assertEqual(self.logged("is saving") + self.logged("Saving done"),
                         ["The game is saving (the simulation stands still meanwhile)", "Saving done after 4.0 s"])
        self.assertEqual([p for p, _m in self.link.controls(kind="saving")], [proto.BROADCAST_PEER])

    def test_a_player_logs_how_long_a_menu_took(self):
        self.link.session("client", 2, self.PEERS)
        self.fake.tick()
        self.fake.finish_loading()
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False, accepted=True)
        self.fake.tick()
        self.fake.execute("interactions.choices", "1")
        self.now += 0.3
        with mock.patch.object(runtime, "INJECT_MAX", 1):
            self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, [(VIEW, b"x"), (6, b"menu")]))
            self.fake.tick()                               # arrives, waits behind the other message
            self.now += 0.4
            self.fake.tick()
        self.assertEqual(self.logged("menu shown"), [
            "Player: menu shown 700 ms after the click (there from the host after 300 ms, waited here 400 ms)"])

    def test_what_a_player_loaded_on_its_own_is_compared_with_the_host(self):
        self.become_host(ready=())
        host = {"money": 13878, "time": "10:15:00.000 day:2 week:0", "sims": {"101": [3.0, 4.0], "102": [1.0, 1.0]}}
        view = {"money": 12613, "time": "10:15:00.000 day:2 week:0", "sims": {"101": [3.2, 4.1], "103": [0.0, 0.0]}}
        save = {"guid": 1234, "slot_id": 1, "slot_name": "Slot_00000001", "zone": 77}
        with mock.patch.object(gamehooks, "world_snapshot", return_value=host):
            self.link.control(1, "hello", save=save, req=False)
            self.link.control(1, "ready", save=save, epoch="p1-1", ran=False, view=view)
            self.fake.tick()
            self.link.control(2, "hello", save=save, req=False)
            self.link.control(2, "ready", save=save, epoch="p2-1", ran=False, view=host)
            self.fake.tick()
        self.assertEqual(self.logged("Comparison"), [
            "Comparison with Ben: differs: money host 13878 / Ben 12613; Sim 102 only at the host; Sim 103 only at Ben",
            "Comparison with Cem: same (money, sims, time)"])

    def test_a_player_who_was_loading_gets_the_hosts_household_inventory(self):
        """What the host put away or took out while a player was loading, travelling or away reached nobody."""
        self.become_host(ready=())
        self.fake.stock.update({700: b"700:same", 701: b"701:new", 702: b"702:" + b"x" * 100})
        save = {"guid": 1234, "slot_id": 1, "slot_name": "Slot_00000001", "zone": 77}

        def ready(peer, epoch, view):
            self.link.take()
            self.link.control(peer, "ready", save=save, epoch=epoch, ran=False, view=view)
            self.fake.tick()
            return [(p, [[i, base64.b64decode(d)[:5]] for i, d in m["things"]], m["gone"])
                    for p, m in self.link.controls(kind="stock")]
        self.assertEqual(ready(1, "p1-1", {"stock_ids": [700, 650]}),
                         [(1, [[701, b"701:n"], [702, b"702:x"]], [650])])
        self.assertEqual(ready(2, "p2-1", {"stock_ids": [702, 701, 700]}), [])      # the same: nothing
        self.assertEqual(ready(3, "p3-1", {"money": 1}), [])                       # could not be read: nothing
        with mock.patch.object(runtime, "STOCK_PART", 20):                          # much of it: several messages
            self.assertEqual(ready(1, "p1-2", {"stock_ids": [650]}),
                             [(1, [[700, b"700:s"]], [650]), (1, [[701, b"701:n"]], []), (1, [[702, b"702:x"]], [])])

    def test_a_player_sends_what_its_game_shows_with_ready(self):
        self.link.session("client", 2, self.PEERS)
        self.fake.tick()
        with mock.patch.object(gamehooks, "world_snapshot", return_value={"money": 5}):
            self.fake.finish_loading()
            self.fake.tick()
        self.assertEqual(self.link.controls(0, "ready")[-1][1]["view"], {"money": 5})


    def travel(self, zone, *sims):
        travel = pbwire.fixed64_field(1, zone) + pbwire.bytes_field(2, b"".join(
            sim.to_bytes(8, "little") for sim in sims)) + pbwire.fixed64_field(3, sims[0])
        self.fake.game_send(239, travel)
        self.fake.tick()
        self.fake.zone.is_zone_shutting_down = True
        self.fake.tick()
        self.fake.zone = sys.modules["zone"].Zone(zone)

    def test_after_a_players_travel_the_host_keeps_its_own_sim(self):
        self.become_host(ready=(1,))
        host = self.rt.host
        host.remote_peer, host.own_sim = host.peers[1], 900      # the travel runs as Ben's command
        self.travel(78, 101, 900)
        host.remote_peer = None
        with mock.patch.object(gamehooks, "active_sim_id", return_value=101), \
                mock.patch.object(gamehooks, "sims_here", return_value=frozenset([900, 101])), \
                mock.patch.object(gamehooks, "set_host_active_sim", return_value=True) as setter:
            self.fake.finish_loading()
            self.fake.tick()
        setter.assert_called_once_with(900)
        self.assertEqual(self.logged("own Sim"), ["Host: own Sim after the travel again 900 (the game had chosen 101)"])

    def test_a_host_sim_left_behind_is_not_forced(self):
        self.become_host(ready=(1,))
        with mock.patch.object(gamehooks, "active_sim_id", return_value=900):
            self.travel(78, 101)
        with mock.patch.object(gamehooks, "active_sim_id", return_value=101), \
                mock.patch.object(gamehooks, "sims_here", return_value=frozenset([101])), \
                mock.patch.object(gamehooks, "set_host_active_sim") as setter:
            self.fake.finish_loading()
            self.fake.tick()
        setter.assert_not_called()

    def test_a_player_who_travelled_gets_the_hosts_world_alone(self):
        self.become_host(ready=(1,))
        self.travel(78, 101)
        self.fake.finish_loading()
        self.fake.tick()
        self.link.take()
        self.fake.sent[:] = []

        def copy(theirs):
            self.fake.game_send(VIEW, view_update([entry(1, 101, [op(3, b"here")])]))
            return len(theirs), 3
        save = {"guid": 1234, "slot_id": 1, "slot_name": "Slot_00000001", "zone": 78}
        with mock.patch.object(gamehooks, "copy_world", side_effect=copy) as sender:
            self.link.control(1, "hello", save=save, req=False)
            self.link.control(1, "ready", save=save, epoch="p1-2", ran=False, view={"object_ids": [555, 101, 7]})
            self.fake.tick()
        sender.assert_called_once_with([7, 101, 555])
        batches = self.batches(1)
        got = [record for _seq, records in batches for record in records]
        self.assertIn(b"here", b"".join(d for _m, d in got))                  # Ben gets it ...
        self.assertNotIn(b"here", b"".join(d for _s, _m, d in self.fake.sent))   # ... the host's own game not
        copied = self.link.controls(1, "copied")
        self.assertEqual(len(copied), 1)
        self.assertEqual(copied[0][1]["seq"], max(seq for seq, _r in batches))   # the copy ends there
        self.assertEqual(self.logged("world sent"), [
            "Host: world sent to Ben in 0 ms: 3 objects removed, 3 created, money"])

    def test_a_player_gets_the_data_of_sims_its_game_does_not_know(self):
        self.fake.sim_infos[440] = fakegame.SimInfo(440, "Burglar")     # made in the round, in no player's save
        self.become_host(ready=(1,))
        self.link.take()
        self.fake.sent[:] = []
        save = {"guid": 1234, "slot_id": 1, "slot_name": "Slot_00000001", "zone": 77}
        known = sorted(sim_id for sim_id in self.fake.sim_infos if sim_id != 440)
        self.link.control(1, "ready", save=save, epoch="p1-2", ran=False, view={"sim_ids": known})
        self.fake.tick()
        got = b"".join(data for _seq, records in self.batches(1) for _msg_id, data in records)
        self.assertIn(b"sim 440", got)                                               # Ben gets the burglar ...
        self.assertNotIn(b"sim %d" % known[0], got)                                  # ... not whom his game knows,
        self.assertNotIn(b"sim 440", b"".join(d for _s, _m, d in self.fake.sent))    # and the host's game nothing
        self.assertEqual(self.logged("does not know"), ["Host: Ben gets the data of 1 Sims its game does not know"])

    def test_a_player_without_a_list_gets_no_copy(self):
        self.become_host(ready=(1,))
        self.travel(78, 101)
        self.fake.finish_loading()
        self.fake.tick()
        self.link.take()
        save = {"guid": 1234, "slot_id": 1, "slot_name": "Slot_00000001", "zone": 78}
        with mock.patch.object(gamehooks, "copy_world") as sender:
            self.link.control(1, "hello", save=save, req=False)
            self.link.control(1, "ready", save=save, epoch="p1-2", ran=False, view={})
            self.fake.tick()
        sender.assert_not_called()
        self.assertEqual(len(self.link.controls(1, "copied")), 1)     # its loading screen need not wait

    def test_without_travel_nothing_is_sent_again(self):
        self.become_host(ready=())
        with mock.patch.object(gamehooks, "copy_world") as sender:
            self.make_ready(1)
        sender.assert_not_called()
        self.assertEqual(self.link.controls(1, "copied"), [])


class ClientTest(GameCase):
    PEERS = [(0, "Hanna"), (2, "Cem"), (3, "Dana")]

    def become_client(self, accepted=True):
        self.link.session("client", 2, self.PEERS)
        self.fake.tick()
        self.fake.finish_loading()
        if accepted:
            self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False, accepted=True)
            self.fake.tick()

    def test_everything_stays_local_until_the_world_is_loaded(self):
        fake = self.fake
        self.link.session("client", 2, self.PEERS)
        fake.tick()
        fake.game_send(VIEW, b"loading")
        fake.execute("interactions.choices", "5")
        self.assertEqual(fake.sent[0], (1, VIEW, b"loading"))
        self.assertEqual(len(fake.executed), 1)
        self.assertEqual(self.link.out, [])
        self.assertEqual(fake.game_clock.clock_speed, 1)
        # stream data arriving too early is not injected
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, [(VIEW, b"early")]))
        fake.tick()
        self.assertNotIn((1, VIEW, b"early"), fake.sent)

    def test_world_ready_freezes_mutes_and_announces(self):
        fake = self.fake
        self.become_client(accepted=False)
        self.assertEqual(fake.game_clock.clock_speed, 0)
        self.assertEqual(fake.game_clock.requests[0][0].speed, 0)   # SITUATION source outranks UI and gameplay
        kinds = [(p, m["t"]) for p, m in self.link.controls()]
        self.assertEqual(kinds, [(0, "hello"), (0, "ready")])
        self.assertEqual(self.link.controls(kind="ready")[0][1]["save"]["guid"], 1234)
        fake.sent[:] = []
        fake.game_send(VIEW, b"local-sim-output")
        fake.game_send(86, b"local-time")
        self.assertEqual(fake.sent, [])                             # the local simulation is muted
        self.rt.notify("Hello")
        self.assertEqual(fake.sent, [(1, 41, b"Hello")])            # the mod's own notices still show
        self.assertTrue(self.noted("Waiting to be let in"))

    def test_the_own_camera_is_not_sent_to_the_host(self):
        self.become_client()
        self.link.take()
        self.assertEqual(rules.client_verdict("update.camera.information"), rules.LOCAL)
        self.assertNotEqual(rules.host_verdict("update.camera.information", ()), rules.RUN)

    def test_a_drop_is_left_to_the_host(self):
        fake = self.fake
        held = sys.modules["server_commands.live_drag_commands"].c_api_live_drag_end     # the program may keep it
        self.become_client()
        self.link.take()
        math, routing = sys.modules["sims4.math"], sys.modules["routing"]
        fake.client._live_drag_objects.append(fake.things[501])
        args = (77, 501, routing.SurfaceIdentifier(77, 1, routing.SurfaceType.SURFACETYPE_WORLD),
                math.Transform(math.Vector3(1.5, 0.0, -2.25), math.Quaternion(0.0, 1.0, 0.0, 0.0)), 0, None, 0)
        self.assertIs(held(*args), fake.things[501])
        self.assertIsNone(fake.things[501].location)                # not moved here
        sent = [wire.decode_command(d) for _p, ch, d in self.link.take() if ch == proto.CH_COMMAND]
        self.assertEqual([name for _q, name, _a in sent], [wire.DROP_COMMAND])
        self.assertEqual(wire.decode_drop(sent[0][2]),
                         (501, [77, 1, 0], [1.5, 0.0, -2.25, 0.0, 1.0, 0.0, 0.0], 0, None, 0))
        self.link.session("idle", 0, [])                            # alone again: the game's own function
        fake.tick()
        held(*args)
        self.assertIsNotNone(fake.things[501].location)

    def test_a_move_within_the_world_reaches_the_host_as_a_drop(self):
        """Seen in the game: the program moves the object itself and only says live_drag.end <id> 0 2."""
        fake, m, r = self.fake, sys.modules["sims4.math"], sys.modules["routing"]

        def at(x):
            return m.Location(m.Transform(m.Vector3(x, 0.0, 2.0), m.Quaternion(0.0, 0.0, 0.0, 1.0)),
                              r.SurfaceIdentifier(77, 0, 1))

        def sent():
            return [(name, args) for _q, name, args in
                    (wire.decode_command(d) for _p, ch, d in self.link.take() if ch == proto.CH_COMMAND)]
        self.become_client()
        self.link.take()
        fake.things[501].location = at(1.0)
        fake.execute("live_drag.start", "501", "2")
        fake.things[501].location = at(4.0)                         # the program moved it
        fake.execute("live_drag.end", "501", "0", "2")
        (start, _a), (name, args) = sent()
        self.assertEqual((start, name), ("live_drag.start", wire.DROP_COMMAND))
        self.assertEqual(wire.decode_drop(args), (501, [77, 0, 1], [4.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0], 0, None, 0))
        fake.execute("live_drag.start", "501", "2")                 # put down where it was: nothing to move
        fake.execute("live_drag.end", "501", "0", "2")
        self.assertEqual([name for name, _a in sent()], ["live_drag.start", "live_drag.end"])
        fake.execute("live_drag.start", "501", "2")                 # onto something else: the game's own way
        fake.things[501].location = at(5.0)
        fake.execute("live_drag.end", "501", "503", "2")
        self.assertEqual([name for name, _a in sent()], ["live_drag.start", "live_drag.end"])
        place = [[77, 0, 1], [1.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0]]   # one lent by the host, moved
        self.link.control(0, "drag", things=[[700, 9700, 0, place]])
        fake.tick()
        fake.things[700].location = at(1.0)
        fake.execute("live_drag.end", "700", "0", "2")
        self.assertEqual([name for name, _a in sent()], ["live_drag.end"])          # not moved
        self.link.control(0, "drag", things=[[701, 9701, 0, place]])
        fake.tick()
        fake.things[701].location = at(3.0)
        fake.execute("live_drag.end", "701", "0", "2")
        self.assertEqual([name for name, _a in sent()], [wire.DROP_COMMAND])

    def buy_sent(self):
        return [wire.decode_buy(args) for _q, name, args in
                (wire.decode_command(d) for _p, ch, d in self.link.take() if ch == proto.CH_COMMAND)
                if name == wire.BUY_COMMAND]

    def test_the_buy_modes_calls_are_logged_in_the_world_of_a_round(self):
        bb, lines, calls = sys.modules["build_buy"], [], []

        def buy(name, original, args):
            calls.append(name)
            return original(*args)

        def begin():
            del calls[:], lines[:]
            bb.c_api_buildbuy_session_begin(77, 1)
            return len(calls), len([line for line in lines if line.startswith("Trace: ")])
        with mock.patch.object(log, "info", lines.append):
            self.assertEqual(begin(), (0, 0))                      # no round
            self.become_client()
            gamehooks.set_handler("buy", buy)
            self.assertEqual(begin(), (1, 1))
            self.assertEqual(lines, ["Trace: build_buy.c_api_buildbuy_session_begin(77, 1) -> True"])
            ours = bb.c_api_buildbuy_session_begin                 # another mod puts its own on top
            bb.c_api_buildbuy_session_begin = lambda *args: ours(*args)
            gamehooks.install_world_hooks()
            self.assertEqual(begin(), (1, 1), "set twice")
            self.rt.world_ready = False                            # the loading screen
            self.assertEqual(begin(), (1, 0))

    def test_the_own_buy_mode_goes_to_the_host(self):
        """Seen in the game (16.12.): buying calls create, place, money; moving only reset; selling money, destroy."""
        fake, bb, system = self.fake, sys.modules["build_buy"], sys.modules["objects.system"]
        m, r = sys.modules["sims4.math"], sys.modules["routing"]
        surface = r.SurfaceIdentifier(77, 0, 1)
        here = m.Transform(m.Vector3(2.0, 0.0, 3.0), m.Quaternion(0.0, 0.0, 0.0, 1.0))
        self.become_client()
        self.link.take()
        system.c_api_reset_object(77, 501)                          # outside the buy mode: the game's own
        fake.tick()
        self.assertEqual(self.buy_sent(), [])
        bb.c_api_buildbuy_session_begin(77, 1)
        obj = system.c_api_create_object(77, 443087, 0, 0, 1, 0)
        bb.c_api_set_object_location_ex(77, obj.id, surface, here, 0, (0, 0), 0)
        self.assertTrue(bb.c_api_modify_household_funds(-160, 4242, 5, 77))
        self.assertEqual(fake.funds, 1000)                           # the money comes from the host
        fake.tick()
        number = [2.0, 0.0, 3.0, 0.0, 0.0, 0.0, 1.0]
        self.assertEqual(self.buy_sent(), [[["create", obj.id, 443087, 0, 1, 0],
                                            ["place", obj.id, [77, 0, 1], number, 0, [0, 0], 0], ["funds", -160, 5]]])
        fake.things[501].location = m.Location(here, surface)        # the program moved it itself
        fake.things[501].parent_type_info = (3, 12)                  # onto a wall
        system.c_api_reset_object(77, 501)
        bb.c_api_modify_household_funds(72, 4242, 6, 77)
        system.c_api_destroy_object(77, 502)
        fake.tick()
        self.assertEqual(self.buy_sent(), [[["funds", 72, 6], ["destroy", 502],
                                            ["move", 501, [77, 0, 1], number, 0, [3, 12], 0]]])
        fake.things[501].set_definition(2, False)                   # another colour
        obj = system.c_api_create_object(77, 443087, 0, 0, 1, 0)
        obj.set_definition(5, False)                                # before it is placed
        bb.c_api_set_object_location_ex(77, obj.id, surface, here, 0, (0, 0), 0)
        fake.tick()
        self.assertEqual([[s[:4] for s in steps] for steps in self.buy_sent()],
                         [[["look", 501, 2], ["create", obj.id, 5, 0], ["place", obj.id, [77, 0, 1], number]]])
        self.link.session("idle", 0, [])                            # alone again: the game's own functions
        fake.tick()
        bb.c_api_modify_household_funds(-10, 4242, 5, 77)
        self.assertEqual(fake.funds, 990)

    def test_the_household_inventory_after_loading(self):
        fake = self.fake
        fake.stock.update({700: b"700:a", 650: b"650:b"})
        self.rt.client.lend_inbox = [{"t": "stock", "things": [], "gone": [700]}]       # from the last world
        self.become_client()
        ready = [m for _p, m in self.link.controls(0, "ready")]
        self.assertEqual(ready[-1]["view"]["stock_ids"], [650, 700])
        self.assertEqual(fake.stock, {700: b"700:a", 650: b"650:b"})
        self.link.take()
        new = base64.b64encode(b"701:c").decode("ascii")
        self.link.control(0, "stock", things=[[701, new]], gone=[650])
        fake.tick()
        self.assertEqual(fake.stock, {700: b"700:a", 701: b"701:c"})
        self.assertEqual(self.buy_sent(), [])           # nothing of it goes back to the host

    def test_the_household_inventory_goes_to_the_host_and_comes_from_it(self):
        fake, bb, system = self.fake, sys.modules["build_buy"], sys.modules["objects.system"]
        self.become_client()
        bb.c_api_buildbuy_session_begin(77, 1)
        self.link.take()
        system.c_api_destroy_object(77, 501)                        # put away
        fake.stock[501] = b"501:mine"
        bb.c_api_house_inv_obj_added(77, 4242, 501, 9501)
        fake.tick()
        self.assertEqual(self.buy_sent(), [[["store", 501, ""]]])
        bb.c_api_house_inv_obj_removed(77, 4242, 501, 9501)         # sold from there
        bb.c_api_modify_household_funds(16, 4242, 6, 77)
        fake.tick()
        self.assertEqual(self.buy_sent(), [[["take", 501], ["funds", 16, 6]]])
        bb.c_api_house_inv_obj_added(77, 4242, 501, 9501)           # and that undone
        fake.tick()
        saved = base64.b64encode(b"501:mine").decode("ascii")
        self.assertEqual(self.buy_sent(), [[["store", 501, saved]]])
        # the host tells: 501 is there already, 900 is new, 501 goes; nothing of it is sent back
        other = base64.b64encode(b"900:other").decode("ascii")
        self.link.control(0, "stock", things=[[501, saved], [900, other]], gone=[])
        fake.tick()
        self.assertEqual(fake.stock, {501: b"501:mine", 900: b"900:other"})
        self.link.control(0, "stock", things=[], gone=[501, 12345])
        fake.tick()
        self.assertEqual(fake.stock, {900: b"900:other"})
        self.assertEqual(self.buy_sent(), [])

    def test_a_refused_buy_is_shown_to_the_player(self):
        fake, bb, system = self.fake, sys.modules["build_buy"], sys.modules["objects.system"]
        self.become_client()
        self.link.take()
        bb.c_api_buildbuy_session_begin(77, 1)
        bb.c_api_modify_household_funds(-160, 4242, 5, 77)
        fake.tick()
        seqs = [q for q, name, _a in (wire.decode_command(d) for _p, ch, d in self.link.take() if ch == proto.CH_COMMAND)
                if name == wire.BUY_COMMAND]
        self.assertEqual(len(seqs), 1)
        self.link.control(0, "done", seq=seqs[0], result="done", ms=1)
        fake.tick()
        self.assertFalse(any("does not work" in n for n in self.notes))
        obj = system.c_api_create_object(77, 443087, 0, 0, 1, 0)
        m = sys.modules["sims4.math"]
        bb.c_api_set_object_location(77, obj.id, sys.modules["routing"].SurfaceIdentifier(77, 0, 1),
                                     m.Transform(m.Vector3(1.0, 0.0, 1.0), m.Quaternion(0.0, 0.0, 0.0, 1.0)))
        bb.c_api_modify_household_funds(-160, 4242, 5, 77)
        fake.tick()
        seq = [q for q, name, _a in (wire.decode_command(d) for _p, ch, d in self.link.take() if ch == proto.CH_COMMAND)
               if name == wire.BUY_COMMAND][0]
        self.link.control(0, "done", seq=seq, result="refused: Not enough money (160 §, there is 10 §)", ms=1)
        fake.tick()
        self.assertTrue(any("That does not work: Not enough money" in n for n in self.notes))
        self.assertNotIn(obj.id, fake.things)                       # the player's own copy is gone again
        gone = pbwire.build_view_update(1, obj.id, 1, gamehooks.OBJECT_DELETE_DATA)
        self.assertIn((1, VIEW, gone), fake.sent)                    # ... also on the player's screen
        bb.c_api_buildbuy_session_end(77, 1, 0)
        bb.c_api_modify_household_funds(-5, 4242, 5, 77)              # outside the buy mode: the game's own
        fake.tick()
        self.assertEqual(self.buy_sent(), [])

    def test_a_dragged_object_only_the_host_knows_is_borrowed(self):
        """Seen in the game: an object made after loading could not be let go."""
        fake, here = self.fake, self.fake.things
        self.become_client()
        place = [[77, 0, 0], [1.0, 2.0, 3.0, 0.0, 0.5, 0.0, 1.0]]
        self.link.control(0, "drag", things=[[501, 9501, 0], [700, 9700, 2], [702, 9702, 0, place],
                                             [703, 9703, 0, [[1, 2], "bad"]]])
        fake.tick()
        self.assertEqual([(here[i].definition.id, here[i].state_index) for i in (501, 700)], [(9501, 0), (9700, 2)])
        self.assertEqual(here[700].loc_type, 3)                     # into an inventory, as before
        self.assertEqual((here[702].loc_type, here[702].location.transform.translation.z,
                          here[702].location.routing_surface.primary_id), (1, 3.0, 77))   # where it stands
        self.assertEqual(here[703].loc_type, 3)                     # a broken place: inventory
        self.assertEqual({here[i].household_owner_id for i in (700, 702, 703)}, {4242})   # nothing to buy
        self.link.control(0, "drag", things=[])
        fake.tick()
        self.assertEqual(sorted(here), [501, 502, 503])              # its own one stays
        self.link.control(0, "drag", things=[[701, 9701, 0]])
        fake.tick()
        self.assertIn(701, here)
        self.link.session("idle", 0, [])                             # alone again
        fake.tick()
        self.assertEqual(sorted(here), [501, 502, 503])

    def test_what_others_move_during_the_own_buy_mode_is_asked_for_anew(self):
        bb, system = sys.modules["build_buy"], sys.modules["objects.system"]
        self.become_client()
        update = view_update([entry(1, 501, [op(80), op(3)]), entry(1, 502, [op(80)]), entry(1, 503, [op(7)])])

        def from_host(number):
            self.link.game(0, proto.CH_STREAM, wire.encode_batch(number, [(VIEW, update)]))
            self.fake.tick()
            return [m["ids"] for _p, m in self.link.controls(0, "renew")]
        self.assertEqual(from_host(0), [])                          # buy mode closed
        bb.c_api_buildbuy_session_begin(77, 1)
        m, r = sys.modules["sims4.math"], sys.modules["routing"]
        self.fake.things[501].location = m.Location(
            m.Transform(m.Vector3(2.0, 0.0, 3.0), m.Quaternion(0.0, 0.0, 0.0, 1.0)), r.SurfaceIdentifier(77, 0, 1))
        system.c_api_reset_object(77, 501)                          # moved by this player
        self.fake.tick()
        self.assertEqual(from_host(1), [])                          # the host's answer to that
        self.assertEqual(from_host(2), [[501, 502]])                # somebody else

    def test_copies_of_the_hosts_objects_wait_for_the_world_and_go_again(self):
        fake, here = self.fake, self.fake.things
        self.become_client()
        place = [[77, 0, 1], [1.0, 2.0, 3.0, 0.0, 0.5, 0.0, 1.0]]
        before = here[501]
        self.link.control(0, "lend", things=[[880, 9880, 1, place], [501, 9501, 0, place], [881, 9881, 0, None]],
                          gone=[])
        fake.tick()
        self.assertIn(880, here)                                    # stands where the host has it, owned
        self.assertEqual((here[880].definition.id, here[880].state_index, here[880].household_owner_id),
                         (9880, 1, 4242))
        self.assertNotIn(881, here)                                 # not standing in the world: no copy
        self.assertIs(here[501], before)                            # known here already: left alone
        self.link.control(0, "lend", things=[], gone=[880, 502])
        fake.tick()
        self.assertNotIn(880, here)
        self.assertNotIn(502, here)                                 # removed at the host: away here too

    def test_host_stream_is_injected_in_order(self):
        fake = self.fake
        self.become_client()
        # the assignment switched the local UI to the player's sim
        self.assertIn((1, VIEW, pbwire.build_set_sim_active(1, 102)), fake.sent)
        self.assertTrue(self.noted("You now control: Sim2 Test"))
        fake.sent[:] = []
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, [(40, b"a"), (VIEW, b"b")]))
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(1, [(VIEW, b"c")]))
        self.link.game(3, proto.CH_STREAM, wire.encode_batch(2, [(VIEW, b"from-another-client")]))
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(2, [(VIEW, b"d")]))
        fake.tick()
        self.assertEqual(fake.sent, [(1, 40, b"a"), (1, VIEW, b"b"), (1, VIEW, b"c"), (1, VIEW, b"d")])
        self.assertEqual(self.rt.stats["game_rejected"], 1)
        self.assertEqual(self.rt.stats["stream_gaps"], 0)
        # a second confirmation from the host must not throw away queued data or the numbering
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(3, [(VIEW, b"e")]))
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False,
                          accepted=True, seq=4)
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(4, [(VIEW, b"f")]))
        fake.tick()
        self.assertEqual(fake.sent[-2:], [(1, VIEW, b"e"), (1, VIEW, b"f")])
        self.assertEqual(self.rt.stats["stream_gaps"], 0)

    def test_clock_messages_of_the_host_are_translated_to_this_machine(self):
        """Seen in the game: an old serial number is ignored, and a foreign
        server_time puts the clock (and every walking Sim) far off."""
        fake = self.fake
        clock = sys.modules["clock"]
        clock.g_set_game_time_serial_number = 70        # this game has sent 70 of its own already

        def command(server_time, serial):
            return (pbwire.varint_field(1, 1) + b"\x15\x00\x00\x80\x3f" + pbwire.varint_field(3, server_time)
                    + pbwire.varint_field(4, 216923414) + pbwire.varint_field(5, 5940) + pbwire.varint_field(7, serial))

        def update(server_time, serial):
            return view_update([entry(1, 5, [op(3, b"moved")]),
                                entry(0, 0, [op(86, command(server_time, serial)), op(523)])])
        fake.server_ticks = 1234567
        fake.sent[:] = []
        self.assertTrue(gamehooks.inject(VIEW, update(448897463071, 43)))
        fake.server_ticks = 1239567
        self.assertTrue(gamehooks.inject(VIEW, update(448897468071, 44)))
        self.assertEqual(fake.sent, [(1, VIEW, update(1234567, 71)), (1, VIEW, update(1239567, 72))])
        self.assertEqual(clock.g_set_game_time_serial_number, 72)   # our own next message counts on from there
        # anything without a clock message, or unreadable, passes unchanged
        fake.sent[:] = []
        plain = view_update([entry(1, 5, [op(3, b"moved"), op(523)])])
        broken = b"\x08\x56\x0a\x05abc"
        for data in (plain, broken):
            self.assertTrue(gamehooks.inject(VIEW, data))
        self.assertEqual(fake.sent, [(1, VIEW, plain), (1, VIEW, broken)])

    def test_injection_is_bounded_per_tick_and_keeps_order(self):
        fake = self.fake
        self.become_client()
        fake.sent[:] = []
        total = runtime.INJECT_MAX * 2 + 10
        records = [(VIEW, b"%d" % i) for i in range(total)]
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, records))
        fake.tick()
        self.assertLessEqual(len(fake.sent), runtime.INJECT_MAX)
        self.assertGreater(len(fake.sent), 0)
        for _ in range(200):
            if len(fake.sent) >= total:
                break
            fake.tick()
        self.assertEqual([d for _s, _m, d in fake.sent], [d for _m, d in records])

    def test_gap_is_detected_reported_and_shown(self):
        fake = self.fake
        self.become_client()
        self.link.take()
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, [(VIEW, b"a")]))
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(2, [(VIEW, b"c")]))    # 1 is missing
        self.link.game(0, proto.CH_STREAM, b"\x09garbage")
        fake.tick()
        self.assertEqual(len(self.link.controls(0, "gap")), 1)                      # reported once
        self.assertTrue(self.noted("out of sync"))
        self.assertEqual(self.rt.stats["stream_gaps"], 2)
        self.assertIn((1, VIEW, b"c"), fake.sent)

    def test_local_commands_are_forwarded_blocked_or_kept_local(self):
        fake = self.fake
        self.become_client()
        self.link.take()
        fake.execute("interactions.choices", "555")
        fake.execute("clock.pause", "Layout Manager Set Modal Visible")           # alias of clock.request_pause
        fake.execute("sims.set_active", "103")
        self.assertEqual(fake.executed, [])                                        # nothing ran locally
        sent = [(p, wire.decode_command(d)) for p, _c, d in self.link.take(proto.CH_COMMAND)]
        self.assertEqual(sent, [(0, (1, "interactions.choices", ("555",))),
                                (0, (2, "clock.request_pause", ("Layout Manager Set Modal Visible",))),
                                (0, (3, "sims.set_active", ("103",)))])
        fake.execute("camera.focus")
        self.assertEqual([e[0] for e in fake.executed], ["camera.focus"])          # presentation stays local
        fake.execute("persistence.save_game")
        fake.execute("persistence.save_game")
        self.assertEqual(len(fake.executed), 1)                                    # saving: host only
        self.assertEqual(self.link.take(proto.CH_COMMAND), [])
        self.assertEqual(sum(1 for n in self.notes if "only works at the host" in n), 1)
        fake.execute("sims.modify_in_cas")                                         # Create-a-Sim: host only
        self.assertEqual(len(fake.executed), 1)
        self.assertEqual(self.link.take(proto.CH_COMMAND), [])
        self.assertTrue(self.noted("only works at the host in multiplayer (sims.modify_in_cas)"))
        fake.execute("zone.trigger_test_event")                                    # the game's own UI, not the player
        self.assertEqual(len(fake.executed), 1)
        self.assertEqual(self.link.take(proto.CH_COMMAND), [])
        self.assertFalse(self.noted("trigger_test_event"))
        fake.execute("sims4friends.status")
        text = "\n".join(line for line, _ctx in fake.console)
        self.assertIn("Role: player", text)
        self.assertIn("Sim2 Test", text)
        self.assertEqual(self.link.take(proto.CH_COMMAND), [])

    def test_leaving_the_zone_or_losing_the_link_unfreezes(self):
        fake = self.fake
        self.become_client()
        self.link.take()
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.assertEqual(fake.game_clock.requests[0], [])
        self.assertEqual([m["t"] for _p, m in self.link.controls(0)], ["unready"])
        fake.sent[:] = []
        fake.game_send(VIEW, b"local-again")
        fake.execute("interactions.choices", "1")
        self.assertEqual(fake.sent[0], (1, VIEW, b"local-again"))
        self.assertEqual(len(fake.executed), 1)
        # next zone: frozen again, announces again
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        self.assertEqual(fake.game_clock.clock_speed, 0)
        self.assertEqual(self.link.controls(0, "ready")[-1][1]["save"]["zone"], 78)
        # launcher gone: back to idle, local game continues
        self.link.inbound.put(("down", "test"))
        fake.tick()
        self.assertEqual(self.rt.role, "idle")
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.assertNotIn("send", gamehooks.state()["handlers"])
        fake.game_send(VIEW, b"x")
        self.assertEqual(fake.sent[-1], (1, VIEW, b"x"))
        # launcher back while the world is loaded: joins again without reloading
        self.link.inbound.put(("up",))
        self.link.session("client", 2, self.PEERS)
        fake.tick()
        self.assertEqual(fake.game_clock.clock_speed, 0)

    def test_own_teardown_messages_reach_the_local_client(self):
        # Main menu / travel of this player: the game saves, tears the zone
        # down and flushes its final messages in one native call. They must
        # not be swallowed until the next tick notices the zone change.
        fake = self.fake
        self.become_client()
        self.link.take()
        fake.sent[:] = []
        fake.game_send(VIEW, b"muted-while-playing")
        self.assertEqual(fake.sent, [])
        fake.leave_zone([(VIEW, b"client-delete"), (181, b"save-complete"), (30, b"last")])
        self.assertEqual(fake.sent, [(1, VIEW, b"client-delete"), (1, 181, b"save-complete"), (1, 30, b"last")])
        self.assertFalse(self.rt.client.active)
        self.assertEqual(fake.game_clock.requests[0], [])
        self.assertEqual([m["t"] for _p, m in self.link.controls(0)], ["unready"])
        # the same without the teardown hook: the send hook checks the zone itself
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        self.assertTrue(self.rt.client.active)
        fake.sent[:] = []
        fake.zone.is_zone_shutting_down = True
        fake.game_send(VIEW, b"client-delete")
        self.assertEqual(fake.sent, [(1, VIEW, b"client-delete")])
        self.assertFalse(self.rt.client.active)

    def test_a_player_back_in_the_main_menu_tells_its_launcher(self):
        fake = self.fake
        self.become_client()
        self.assertTrue(self.rt.client.active)
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.assertTrue(self.rt.mod_state()[5])
        self.assertEqual([m["reason"] for _p, m in self.link.controls(0, "unready")], ["left the world"])

    def test_the_player_travels_along_with_the_host(self):
        fake = self.fake
        self.become_client()
        self.link.take()
        with mock.patch.object(gamehooks, "travel_here") as travel:
            self.link.control(0, "travel", zone=78, sims=[101, 102])
            fake.tick()
        travel.assert_called_once_with(78, [101, 102])
        self.assertFalse(self.rt.client.active)
        self.assertEqual(fake.game_clock.clock_speed, 1)              # the own game may leave its zone
        self.assertEqual(self.link.controls(0, "unready"), [])         # the host waits for it anyway
        fake.sent[:] = []
        fake.game_send(239, b"travel")
        self.assertEqual(fake.sent, [(1, 239, b"travel")])            # its own travel reaches its client
        self.link.control(0, "hello", save={"guid": 1234, "zone": 78}, req=True)   # the host is there first
        fake.tick()
        self.assertFalse(self.rt.client.active)
        self.assertFalse(self.noted("not the same"))
        fake.zone.is_zone_shutting_down = True
        fake.tick()
        self.assertFalse(self.rt.mod_state()[5])                     # a travel: the round goes on
        self.assertTrue(self.rt.mod_state()[6])                      # on the way
        self.link.take()
        fake.zone = sys.modules["zone"].Zone(78)
        fake.finish_loading()
        fake.tick()
        self.assertTrue(self.rt.client.active)
        self.assertFalse(self.rt.mod_state()[6])
        ready = self.link.controls(0, "ready")[-1][1]
        self.assertEqual(ready["save"]["zone"], 78)
        self.assertFalse(ready["ran"])

    def test_a_travel_that_cannot_start_here_is_told(self):
        self.become_client()
        with mock.patch.object(gamehooks, "travel_here", side_effect=ValueError("kaputt")):
            self.link.control(0, "travel", zone=78, sims=[101])
            self.fake.tick()
        self.assertTrue(self.noted("The host's travel could not start in your game"))
        self.assertEqual(self.link.controls(0, "unready")[-1][1]["reason"], "travel not started")
        self.link.control(0, "travel", zone="x", sims=[101])         # unreadable: ignored
        self.fake.tick()

    def logged(self, fragment):
        return [line for line in self.lines if fragment in line]

    def arrive(self):
        """Travels along with the host to zone 78 up to the new lot's spin-up."""
        self.lines = []
        for name in ("info", "warn"):
            patcher = mock.patch.object(runtime.log, name, side_effect=self.lines.append)
            patcher.start()
            self.addCleanup(patcher.stop)
        self.become_client()
        self.link.take()
        with mock.patch.object(gamehooks, "travel_here"):
            self.link.control(0, "travel", zone=78, sims=[101, 102])
            self.fake.tick()
        self.fake.zone.is_zone_shutting_down = True
        self.fake.tick()
        self.link.take()
        self.fake.zone = sys.modules["zone"].Zone(78)
        self.fake.sent[:] = []
        self.now = 1000.0
        self.rt.clock = lambda: self.now

    def host_copies(self, seq=0):
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False,
                          accepted=True, seq=0)
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(seq, [(VIEW, b"copy")]))
        self.link.control(0, "copied", seq=seq)

    def test_the_loading_screen_waits_for_the_hosts_world(self):
        self.arrive()
        steps = []

        def between(step):
            steps.append(step)
            if step == 40:
                ready = self.link.controls(0, "ready")
                self.assertEqual(len(ready), 1)                       # announced from the loading screen
                self.assertEqual(ready[0][1]["view"]["object_ids"], [5, 6])
                self.assertNotIn((1, VIEW, b"own"), self.fake.sent)    # the own world's changes stay back
                self.assertFalse(self.fake.marks_hit)                 # still loading
                self.host_copies()
            if step == 41:
                self.assertNotIn((1, VIEW, b"copy"), self.fake.sent)  # kept until the sims hit their marks
                self.assertFalse(self.fake.marks_hit)
            if step == 35:
                self.fake.game_send(VIEW, b"own")
        with mock.patch.object(gamehooks, "world_snapshot", return_value={"object_ids": [5, 6]}):
            done = self.fake.spin_up(between=between)
        self.assertTrue(self.fake.marks_hit)
        self.assertGreater(done, 40)
        sent = self.fake.sent
        self.assertIn((1, VIEW, b"copy"), sent)                      # the host's world is in before the screen goes
        self.assertLess(sent.index((1, VIEW, b"own")), sent.index((1, VIEW, b"copy")))   # own load state first
        # after the marks the own game makes its panels: shown are those the host does not send, a route is not
        late = view_update([entry(1, 102, [op(172, b"inv"), op(211, b"plumbbob"), op(35, b"route")])])
        self.fake.game_send(VIEW, late)
        self.assertNotIn((1, VIEW, late), self.fake.sent)
        self.assertTrue(self.logged("host's world played in"))
        self.fake.finish_loading()
        self.fake.tick()
        self.assertIn((1, VIEW, view_update([entry(1, 102, [op(211, b"plumbbob")])])), self.fake.sent)   # not op 172
        self.assertEqual(len(self.link.controls(0, "ready")), 1)       # no second start
        self.assertEqual(self.fake.game_clock.clock_speed, 0)          # frozen like any player
        self.assertTrue(self.noted("You now control: Sim2 Test"))
        self.fake.sent[:] = []
        self.fake.game_send(VIEW, b"own")
        self.assertEqual(self.fake.sent, [])                          # muted as always

    def test_the_loading_screen_waits_for_a_host_that_comes_later(self):
        self.arrive()

        def between(step):
            if step == 30:
                self.link.control(0, "hello", save={"guid": 1234, "zone": 78}, req=True)   # host is there now
            if step == 35:
                self.assertEqual(len(self.link.controls(0, "ready")), 2)                  # asked again
                self.host_copies()
        with mock.patch.object(gamehooks, "world_snapshot", return_value={"object_ids": [5]}):
            done = self.fake.spin_up(between=between)
        self.assertGreater(done, 35)
        self.assertIn((1, VIEW, b"copy"), self.fake.sent)

    def test_the_loading_screen_gives_up_when_the_host_does_not_come(self):
        self.arrive()

        def between(step):
            self.now += 1
        done = self.fake.spin_up(limit=400, between=between)
        self.assertIsNotNone(done)
        self.assertGreater(done, runtime.COPY_WAIT)
        self.assertTrue(self.logged("did not come within"))
        panel = view_update([entry(1, 102, [op(172, b"inv")])])
        self.fake.game_send(VIEW, view_update([entry(1, 102, [op(172, b"inv"), op(86, b"time"), op(35, b"route")])]))
        self.fake.finish_loading()
        self.fake.tick()
        self.assertNotIn((1, VIEW, panel), self.fake.sent)             # the host may still come
        self.assertTrue(self.rt.client.active)                         # still waits for the host as before
        return panel

    def test_a_host_that_comes_after_the_loading_screen_brings_the_panels(self):
        panel = self.test_the_loading_screen_gives_up_when_the_host_does_not_come()
        self.link.control(0, "hello", save={"guid": 1234, "zone": 78}, req=True)
        self.fake.tick()
        self.host_copies()
        self.fake.tick()
        self.link.control(0, "bye")
        self.fake.tick()
        self.assertNotIn((1, VIEW, panel), self.fake.sent)             # the host's are shown

    def test_the_own_panels_are_shown_when_the_host_never_comes(self):
        panel = self.test_the_loading_screen_gives_up_when_the_host_does_not_come()
        self.link.control(0, "bye")
        self.fake.tick()
        self.assertIn((1, VIEW, panel), self.fake.sent)                # and no time or route of back then

    def test_the_own_games_changes_are_held_until_the_loading_screen_goes(self):
        self.arrive()
        self.fake.spin_up(between=lambda step: self.host_copies() if step == 40 else None)
        self.assertIn((1, VIEW, b"copy"), self.fake.sent)
        for wait in (0, 60):                                           # however long it takes
            self.now += wait
            self.fake.game_send(VIEW, b"late")
            self.assertNotIn((1, VIEW, b"late"), self.fake.sent)
        self.link.take()
        self.fake.execute("interactions.choices", "1")
        self.assertEqual(self.link.take(proto.CH_COMMAND), [])         # still the own game's loading
        self.fake.finish_loading()
        self.fake.tick()
        self.assertEqual(self.fake.game_clock.clock_speed, 0)          # frozen like any player
        self.assertTrue(self.noted("You now control: Sim2 Test"))
        self.fake.sent[:] = []
        self.fake.game_send(VIEW, b"own")
        self.assertEqual(self.fake.sent, [])

    def test_the_own_world_is_complete_when_the_host_leaves_during_loading(self):
        self.arrive()

        def between(step):
            if step == 35:
                self.fake.game_send(VIEW, b"own")
                self.assertNotIn((1, VIEW, b"own"), self.fake.sent)
            if step == 40:
                self.link.control(0, "bye")
        self.assertLess(self.fake.spin_up(between=between), 60)
        self.assertFalse(self.rt.client.active)
        self.assertIn((1, VIEW, b"own"), self.fake.sent)

    def test_a_host_that_starts_over_during_loading_copies_its_world_anew(self):
        self.arrive()

        def between(step):
            if step == 35:                                             # "copied" is there, its packet is not
                self.link.control(0, "copied", seq=0)
                self.link.control(0, "hello", save={"guid": 1234, "zone": 78}, req=True)
            if step == 40:
                self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=False,
                                  accepted=True, seq=1)
            if step == 45:
                self.assertFalse(self.fake.marks_hit)                  # the old number does not count
                self.link.game(0, proto.CH_STREAM, wire.encode_batch(1, [(VIEW, b"copy")]))
                self.link.control(0, "copied", seq=1)
        self.assertGreater(self.fake.spin_up(between=between), 45)
        self.assertIn((1, VIEW, b"copy"), self.fake.sent)

    def test_a_normal_load_does_not_wait(self):
        self.lines = []
        patcher = mock.patch.object(runtime.log, "info", side_effect=self.lines.append)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.become_client()
        self.assertLess(self.fake.spin_up(), 40)
        self.assertFalse(self.logged("loading screen waits"))

    def test_host_away_unfreezes_with_a_notice_until_the_host_is_back(self):
        fake = self.fake
        self.become_client()
        self.link.take()
        self.link.control(0, "host_away")
        fake.tick()
        self.assertTrue(self.noted("The host left their world"))
        self.assertFalse(self.rt.client.active)
        self.assertEqual(fake.game_clock.clock_speed, 1)
        fake.sent[:] = []
        fake.game_send(VIEW, b"local")
        fake.execute("interactions.choices", "1")
        self.assertEqual(fake.sent[0], (1, VIEW, b"local"))
        self.assertEqual(len(fake.executed), 1)                    # commands are local again, not dropped
        self.assertEqual(self.link.take(proto.CH_COMMAND), [])
        self.link.take()
        fake.tick()
        # the host loaded a world again and asks
        self.link.control(0, "hello", save={"guid": 1234, "zone": 77}, req=True)
        fake.tick()
        self.assertTrue(self.rt.client.active)
        self.assertEqual(fake.game_clock.clock_speed, 0)
        ready = self.link.controls(0, "ready")[-1][1]
        self.assertTrue(ready["ran"])                              # the local game ran in between
        # ... but not into a different save
        self.link.control(0, "host_away")
        self.link.control(0, "hello", save={"guid": 4321, "zone": 77}, req=True)
        fake.tick()
        self.assertFalse(self.rt.client.active)
        self.assertTrue(self.noted("The host is back in the game. The save loaded is not the same"))

    def test_every_activation_announces_a_new_epoch(self):
        # The host tells a repeated "ready" (crossed hello) from a player that
        # starts over (link lost, zone change) by this value.
        fake = self.fake
        self.become_client()
        first = self.link.controls(0, "ready")[-1][1]
        self.assertFalse(first["ran"])
        self.link.take()
        self.link.control(0, "hello", save={"guid": 1234, "zone": 77}, req=False)
        fake.tick()
        self.assertEqual(self.link.controls(0, "ready"), [])       # a plain hello needs no answer
        self.link.inbound.put(("down", "test"))                    # the mod loses its launcher ...
        fake.tick()
        fake.tick()                                                # ... the local game runs on ...
        self.link.take()
        self.link.inbound.put(("up",))                             # ... and comes back
        self.link.session("client", 2, self.PEERS)
        fake.tick()
        second = self.link.controls(0, "ready")[-1][1]
        self.assertNotEqual(second["epoch"], first["epoch"])
        self.assertTrue(second["ran"])
        self.assertFalse(self.rt.client.accepted)
        # the host's answer restarts the numbering and carries the warning
        self.link.control(0, "assign", sim_id=102, sim_name="Sim2 Test", shared=False, dirty=True,
                          accepted=True, seq=0)
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, [(VIEW, b"f")]))
        fake.tick()
        self.assertTrue(self.noted("Your world may"))
        self.assertEqual(self.rt.stats["stream_gaps"], 0)

    def test_refusal_and_mismatch_are_shown_and_unfreeze(self):
        fake = self.fake
        self.become_client(accepted=False)
        self.link.control(0, "hello", save={"guid": 999, "slot_name": "Slot_00000009", "zone": 77}, req=False)
        fake.tick()
        self.assertTrue(self.noted("The save loaded is not the same"))
        self.link.control(0, "refused", reason="The save loaded is not the same.")
        fake.tick()
        self.assertTrue(self.noted("does not let you play"))
        self.assertEqual(fake.game_clock.clock_speed, 1)
        self.assertFalse(self.rt.client.active)
        # stream that still arrives is ignored
        fake.sent[:] = []
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, [(VIEW, b"x")]))
        fake.tick()
        self.assertEqual(fake.sent, [])

    def test_host_reload_restarts_the_handshake(self):
        self.become_client()
        self.link.take()
        self.link.game(0, proto.CH_STREAM, wire.encode_batch(0, [(VIEW, b"a")]))
        self.link.control(0, "hello", save={"guid": 1234, "zone": 77}, req=True)
        self.fake.tick()
        self.assertEqual([m["t"] for _p, m in self.link.controls(0)], ["hello", "ready"])
        self.assertFalse(self.rt.client.accepted)
        self.link.control(0, "assign", sim_id=None, sim_name="", shared=False, dirty=True, accepted=True)
        self.fake.tick()
        self.assertTrue(self.noted("You are watching"))
        self.assertTrue(self.noted("Your world may"))
        self.assertEqual(self.rt.client.expect_seq, 0)


class ChatAndPingTest(GameCase):
    def test_chat_both_ways(self):
        self.link.session("host", 0, [(0, "Hanna"), (1, "Ben")])
        self.fake.tick()
        self.fake.finish_loading()
        self.fake.execute("sims4friends.say", "Hello", "everybody")
        self.assertEqual(self.link.take(proto.CH_CHAT), [(0xFFFF, 4, b"Hello everybody")])
        self.assertTrue(self.noted("Hanna: Hello everybody"))
        self.link.game(1, proto.CH_CHAT, "Greetings".encode("utf-8"))
        self.fake.tick()
        self.assertTrue(self.noted("Ben: Greetings"))
        self.fake.execute("sims4friends.say")
        self.assertIn("Usage", self.fake.console[-1][0])

    def test_say_and_ping_without_session(self):
        self.fake.execute("sims4friends.say", "x")
        self.assertIn("No multiplayer session", self.fake.console[-1][0])
        self.fake.execute("sims4friends.ping")
        self.assertIn("No multiplayer session", self.fake.console[-1][0])
        self.fake.execute("sims4friends.go")
        self.assertIn("Only the host", self.fake.console[-1][0])
        self.assertEqual(self.link.out, [])

    def test_ping_pong(self):
        self.link.session("client", 2, [(0, "Hanna"), (2, "Cem")])
        self.fake.tick()
        self.fake.execute("sims4friends.ping")
        (peer, message), = self.link.controls(kind="ping")
        self.assertEqual(peer, 0)
        self.link.control(0, "pong", id=message["id"])
        self.link.control(0, "ping", id=5)
        self.fake.tick()
        self.assertRegex(self.fake.console[-1][0], r"^Pong from Hanna: \d+ ms$")
        self.assertEqual(self.link.controls(0, "pong")[0][1]["id"], 5)

    def test_notices_before_the_world_is_loaded_are_shown_later(self):
        self.link.inbound.put(("frame", proto.KIND_NOTICE, proto.json_bytes({"text": "Ben joined"})))
        self.fake.tick()
        self.assertEqual(self.notes, [])
        self.fake.finish_loading()
        self.assertEqual(self.notes, ["Ben joined"])


PACKS = ["EP01", "GP02", "SP01"]     # what fakegame's running game has available


class ModStateTest(GameCase):
    def setUp(self):
        super().setUp()
        self.now = 1000.0
        self.rt.clock = lambda: self.now

    def state(self, in_world, slot="", packs=PACKS):
        return {"in_world": in_world, "slot_name": slot, "packs": packs}

    def launcher_up(self):
        self.link.inbound.put(("up",))
        self.link.session("idle", 0, [])                           # always the launcher's first frame

    def test_sent_after_hello_on_world_changes_and_only_when_something_changed(self):
        fake = self.fake
        fake.tick()
        self.assertEqual(self.link.mod_states(), [])               # nothing before the launcher accepted the mod
        self.launcher_up()
        fake.tick()
        self.assertEqual(self.link.mod_states(), [self.state(False)])
        self.now += 60
        fake.tick(3)
        self.assertEqual(self.link.mod_states(), [])               # unchanged: not repeated
        fake.finish_loading()
        self.assertEqual(self.link.mod_states(), [self.state(True, "Slot_00000001")])
        fake.slot_name = "My save"                         # e.g. "save as"
        fake.tick()
        self.assertEqual(self.link.mod_states(), [])               # checked at most every few seconds
        self.now += runtime.MOD_STATE_POLL
        fake.tick()
        self.assertEqual(self.link.mod_states(), [self.state(True, "My save")])
        fake.leave_zone()
        self.assertEqual(self.link.mod_states(), [self.state(False)])
        # a new launcher connection gets the state again, even if unchanged
        self.link.inbound.put(("down", "test"))
        self.launcher_up()
        fake.tick()
        self.assertEqual(self.link.mod_states(), [self.state(False)])

    def menu(self, answers):
        """The main menu, with a loader that gives these answers."""
        self.fake.zone = None
        asked = []

        class Loader(object):
            def step(self, now):
                asked.append(now)
                return answers.pop(0)

            def close(self):
                pass
        self.rt.loader = Loader()
        self.link.inbound.put(("up",))
        return asked

    def test_loads_from_the_menu_once_and_only_when_asked(self):
        for answer in (True, False):
            asked = self.menu([None, answer])
            self.rt.loading = None
            self.link.session("host", 0, [(0, "Hanna")])
            self.fake.tick(3)
            self.assertEqual(asked, [])
            self.link.mod_states()
            self.link.session("host", 0, [(0, "Hanna")], resume=True)
            self.fake.tick(5)
            self.assertEqual(len(asked), 2)
            states = self.link.mod_states()
            self.assertEqual([s.get("loading") for s in states], [answer])

    def test_does_not_load_over_a_world(self):
        asked = self.menu([True])
        self.fake.zone = sys.modules["zone"].Zone(78)
        self.link.session("host", 0, [(0, "Hanna")], resume=True)
        self.fake.tick()
        self.fake.zone = None
        self.fake.tick(3)
        self.assertEqual(asked, [])

    def test_link_up_in_a_loaded_world_announces_ready_before_the_state(self):
        self.fake.finish_loading()
        self.link.inbound.put(("up",))
        self.fake.tick()
        self.assertEqual(self.link.order, [])                      # the Session is still on its way
        self.link.session("client", 2, ClientTest.PEERS)
        self.fake.tick()
        self.assertEqual(self.link.order, [("game", proto.CH_CONTROL), ("game", proto.CH_CONTROL), ("frame",)])
        self.assertEqual(self.link.mod_states(), [self.state(True, "Slot_00000001")])

    def test_state_is_sent_without_a_session_too(self):
        self.link.inbound.put(("up",))
        self.fake.tick()
        self.assertEqual(self.link.mod_states(), [])
        self.now += runtime.SESSION_GRACE
        self.fake.tick()
        self.assertEqual(self.link.mod_states(), [self.state(False)])

    def test_a_failed_send_is_repeated(self):
        self.link.fail = True
        self.launcher_up()
        self.fake.tick()
        self.link.fail = False
        self.fake.tick()
        self.assertEqual(self.link.mod_states(), [])
        self.now += runtime.MOD_STATE_POLL
        self.fake.tick()
        self.assertEqual(self.link.mod_states(), [self.state(False)])

    def test_packs_come_from_the_running_game(self):
        common = sys.modules["sims4.common"]
        self.assertEqual(gamehooks.running_packs(), PACKS)         # BASE_GAME and unavailable packs left out
        common.unloaded_packs.add(common.Pack.name_to_value["GP02"])
        self.assertEqual(gamehooks.running_packs(), ["EP01", "SP01"])
        self.fake.available_packs = {"BASE_GAME"}
        self.assertEqual(gamehooks.running_packs(), [])            # base game only: known, and empty
        self.fake.available_packs = set()
        self.assertIsNone(gamehooks.running_packs())               # not even the base game: no answer yet

        def broken(pack):
            raise RuntimeError("native")
        common.is_available_pack = broken
        self.assertIsNone(gamehooks.running_packs())
        del sys.modules["sims4.common"]
        del sys.modules["sims4"].common
        self.assertIsNone(gamehooks.running_packs())
        self.launcher_up()
        self.fake.tick()
        self.assertEqual(self.link.mod_states(), [self.state(False, packs=None)])

    def test_a_client_announces_ready_to_the_host_before_its_launcher_hears_in_world(self):
        # The host launcher shrinks `expected` when this player's ModState
        # arrives; the host mod should have the "ready" by then.
        self.link.inbound.put(("up",))
        self.link.session("client", 2, ClientTest.PEERS)
        self.fake.tick()
        self.link.order = []
        self.fake.finish_loading()
        self.assertEqual(self.link.order, [("game", proto.CH_CONTROL), ("game", proto.CH_CONTROL), ("frame",)])
        self.assertEqual([m["t"] for _p, m in self.link.controls(0)], ["hello", "ready"])
        self.assertTrue(self.link.mod_states()[-1]["in_world"])


class GameLogTest(GameCase):
    """sims4friends.gamelog: the game's empty Logger.warn/error write into our log."""

    def setUp(self):
        super().setUp()
        recent = mock.patch.object(log, "_recent", type(log._recent)(maxlen=200))
        recent.start()
        self.addCleanup(recent.stop)
        self.game_log = sys.modules["sims4.log"]
        self.logger = self.game_log.Logger("Careers", default_owner="tester")

    def tearDown(self):
        gamehooks.set_game_log(False)       # before the fake game goes
        super().tearDown()

    def console(self, *args):
        self.fake.execute("sims4friends.gamelog", *args)
        return self.fake.console[-1][0]

    def game_lines(self):
        return [line.split("] ", 1)[1] for line in log.recent() if "] Game warn " in line or "] Game error " in line]

    def test_off_by_default_and_silent_again_afterwards(self):
        self.logger.warn("before {}", 1)
        self.assertIn("Usage", self.console())
        self.assertIn("on", self.console("on"))
        self.assertIn("off", self.console("off"))
        self.logger.warn("after {}", 2)
        self.assertEqual([], self.game_lines())

    def test_warnings_and_errors_with_the_games_formatting(self):
        self.console("on")
        self.assertIsNone(self.logger.warn("No career {} for {}", 7, "Bella"))
        self.logger.error("Broken", owner="someone")
        self.logger.log("Too quiet", level=self.game_log.LEVEL_INFO)
        self.logger.log("Loud {}", "x", level=self.game_log.LEVEL_ERROR)
        self.game_log.warn("Zone", "Module {0}", "warn")
        self.logger.warn("Bad {} {}", 1)               # does not fit: text and args as they are
        self.assertEqual(["Game warn [Careers]: [tester] No career 7 for Bella",
                          "Game error [Careers]: [someone] Broken",
                          "Game error [Careers]: [tester] Loud x",
                          "Game warn [Zone]: Module warn",
                          "Game warn [Careers]: [tester] Bad {} {} (1,)"], self.game_lines())

    def test_a_repeating_message_is_counted_after_a_few(self):
        self.console("on")
        for number in range(gamehooks.GAME_LOG_REPEATS + 5):
            self.logger.warn("Again {}", number)
        lines = self.game_lines()
        self.assertEqual(gamehooks.GAME_LOG_REPEATS, len(lines))
        self.assertIn("only counted", lines[-1])
        self.console("off")
        self.assertTrue(any("Game messages: %d x [Careers] Again {}" % (gamehooks.GAME_LOG_REPEATS + 5) in line
                            for line in log.recent()))

    def test_a_message_that_logs_while_being_formatted_does_not_loop(self):
        logger = self.logger

        class Loud(object):
            def __format__(self, spec):
                logger.warn("inside")
                return "loud"
        self.console("on")
        logger.warn("Value {}", Loud())
        self.assertEqual(["Game warn [Careers]: [tester] Value loud"], self.game_lines())


class RecordTest(GameCase):
    def setUp(self):
        super().setUp()
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.rt.base_dir = self.tmp.name
        self.addCleanup(self.rt.stop_recording)     # runs before the folder is removed

    @property
    def path(self):
        files = self.files()
        self.assertLessEqual(len(files), 1)
        return files[0] if files else os.path.join(self.tmp.name, record.FILE_PREFIX + "-test.bin")

    def files(self):
        return sorted(os.path.join(self.tmp.name, n) for n in os.listdir(self.tmp.name)
                      if n.startswith(record.FILE_PREFIX))

    def console(self, *args):
        self.fake.execute("sims4friends.record", *args)
        return self.fake.console[-1][0]

    def host(self, peers=((0, "Hanna"),)):
        self.link.session("host", 0, list(peers))
        self.fake.tick()
        self.fake.finish_loading()

    def test_records_the_shared_stream_without_players(self):
        fake = self.fake
        self.host()
        self.assertIn("Recording is running", self.console("on"))
        update = view_update([entry(1, 500, [op(3, b"loc"), op(21, b"act")])])
        fake.game_send(40, b"dialog")
        fake.game_send(225, b"options")                            # concerns the host's own instance only
        fake.game_send(PIE, b"host-menu")                          # the host player's own menu
        fake.game_send(VIEW, update)
        fake.game_send(23, b"interaction")
        fake.game_send(30, b"queued")                              # not flushed yet when recording stops
        self.assertIn("Recording ended", self.console("off"))
        self.assertEqual(self.link.out, [])                        # nobody to stream to
        rec = record.read(self.path)
        self.assertFalse(rec.truncated)
        self.assertEqual((rec.meta["format"], rec.meta["mod_version"], rec.meta["save"]["guid"]), (1, "test", 1234))
        shared = view_update([entry(1, 500, [op(3, b"loc")])])
        self.assertEqual([(seq, records) for _ms, seq, records in rec.batches],
                         [(0, [(40, b"dialog"), (VIEW, shared)]), (1, [(23, b"interaction"), (30, b"queued")])])
        # off again: nothing is queued at all
        fake.game_send(41, b"later")
        self.assertEqual(self.rt.host.pending, [])
        self.assertEqual(len(record.read(self.path).batches), 2)

    def test_what_one_player_gets_alone_is_recorded_with_the_player(self):
        self.host(HostTest.PEERS[:3])
        for peer in (1, 2):
            save = {"guid": 1234, "slot_id": 1, "slot_name": "Slot_00000001", "zone": 77}
            self.link.control(peer, "ready", save=save, epoch="e%d" % peer)
        self.fake.tick()
        self.console("on")
        self.link.take()
        self.link.game(2, proto.CH_COMMAND, wire.encode_command(1, "interactions.choices", ("555",)))
        self.fake.tick()
        self.fake.game_send(40, b"dialog")
        self.fake.tick()
        self.console("off")
        mine = [wire.decode_batch(d)[1] for _p, _c, d in self.link.take(proto.CH_STREAM, 2)]
        self.assertEqual(mine, [[(PIE, b"pie:555")], [(40, b"dialog")]])
        self.assertEqual([records for _ms, _seq, records in record.read(self.path).batches], [[(40, b"dialog")]])
        self.assertEqual([(player, records) for _ms, player, records in record.read(self.path).alone],
                         [(2, [(PIE, b"pie:555")])])
        for player, got in ((2, mine), (1, [[(40, b"dialog")]])):     # played back: what that player got, in its order
            self.assertEqual([records for _ms, _seq, records in record.read(self.path, player).batches], got)

    def test_only_the_host_records_and_only_in_a_world(self):
        self.assertIn("only works at the host", self.console("on"))
        self.assertIn("Usage", self.console())
        self.assertIn("Usage", self.console("an"))
        self.link.session("host", 0, [(0, "Hanna")])
        self.fake.tick()
        self.assertIn("load a save first", self.console("on"))
        self.assertIn("No recording", self.console("off"))
        self.fake.finish_loading()
        self.console("on")
        self.assertIn("already running", self.console("on"))
        self.fake.execute("sims4friends.status")
        self.assertIn("Recording: running", "\n".join(line for line, _ctx in self.fake.console))
        self.assertFalse(os.path.exists(os.path.join(self.tmp.name, "sims4friends_mod")))

    def test_leaving_the_world_or_the_host_role_ends_the_recording(self):
        self.host()
        self.console("on")
        self.fake.game_send(40, b"a")
        self.fake.tick()
        self.fake.game_send(41, b"not flushed before the teardown")     # dropped like the stream
        self.fake.leave_zone()
        self.assertIsNone(self.rt.recorder)
        first = self.path
        self.assertEqual(len(record.read(first).batches), 1)
        self.fake.zone = sys.modules["zone"].Zone(78)
        self.fake.finish_loading()
        self.assertIsNotNone(self.rt.recorder)                     # it goes on by itself, in a new file
        self.assertNotEqual(self.rt.recorder.path, first)
        self.assertIn("already running", self.console("on"))
        self.link.session("idle", 0, [])
        self.fake.tick()
        self.assertIsNone(self.rt.recorder)
        self.assertTrue(self.noted("Recording ended (role change)"))
        files = self.files()
        self.assertEqual(len(files), 2)
        self.assertEqual(len(record.read(first).batches), 1)       # the first one is kept
        self.assertEqual(record.read([f for f in files if f != first][0]).batches, [])
        self.link.session("host", 0, [(0, "Hanna")])               # a new session records only when asked again
        self.fake.tick()
        self.fake.leave_zone()
        self.fake.zone = sys.modules["zone"].Zone(79)
        self.fake.finish_loading()
        self.assertIsNone(self.rt.recorder)

    def test_off_ends_the_recording_for_later_worlds_too(self):
        self.host()
        self.console("on")
        self.console("off")
        self.fake.leave_zone()
        self.fake.zone = sys.modules["zone"].Zone(78)
        self.fake.finish_loading()
        self.assertIsNone(self.rt.recorder)
        self.assertEqual(len(self.files()), 1)

    def test_a_write_error_stops_the_recording_without_hurting_the_game(self):
        self.host()
        self.console("on")

        class Full(object):
            def write(self, data):
                raise OSError("disk full")

            def close(self):
                pass
        self.rt.recorder._handle.close()
        self.rt.recorder._handle = Full()
        self.fake.game_send(40, b"a")
        self.fake.tick()
        self.assertIsNone(self.rt.recorder)
        self.assertTrue(self.noted("disk full"))
        self.assertEqual(self.fake.sent[0], (1, 40, b"a"))          # the host's own game got it anyway

    def test_size_limit(self):
        clock = [0.0]
        rec = record.Recorder(self.path, {}, lambda: clock[0], max_bytes=200)
        self.assertTrue(rec.write_batch([(40, b"x" * 50)]))
        self.assertFalse(rec.write_batch([(40, b"x" * 200)]))
        self.assertIn("size", rec.error)
        rec.close()
        self.assertEqual(len(record.read(self.path).batches), 1)

    def test_reader_stops_cleanly_at_a_cut_or_damaged_tail(self):
        clock = [10.0]
        rec = record.Recorder(self.path, {"save": {"guid": 1}}, lambda: clock[0])
        for i in range(3):
            clock[0] += 0.25
            rec.write_batch([(40 + i, b"data%d" % i)])
        rec.close()
        with open(self.path, "rb") as handle:
            data = handle.read()
        whole = record.read(self.path)
        self.assertEqual([(ms, seq) for ms, seq, _r in whole.batches], [(250, 0), (500, 1), (750, 2)])
        self.assertFalse(whole.truncated)
        for cut in (1, 4, 6, 12):                                  # crash in the middle of the last record
            with open(self.path, "wb") as handle:
                handle.write(data[:-cut])
            part = record.read(self.path)
            self.assertEqual(([r for _ms, _s, r in part.batches], part.truncated),
                             ([[(40, b"data0")], [(41, b"data1")]], True), cut)
        with open(self.path, "wb") as handle:                      # an impossible length field
            handle.write(data + b"\xff\xff\xff\xff\x02rest")
        self.assertEqual((len(record.read(self.path).batches), record.read(self.path).truncated), (3, True))
        with open(self.path, "wb") as handle:                      # a batch that does not decode
            handle.write(data + proto.encode_frame(record.KIND_BATCH, b"\x00\x00\x00\x00\x09"))
        self.assertEqual((len(record.read(self.path).batches), record.read(self.path).truncated), (3, True))
        for bad in (b"", b"PK\x03\x04 not a recording", record.MAGIC, record.MAGIC + b"\x05\x00"):
            with open(self.path, "wb") as handle:
                handle.write(bad)
            with self.assertRaises(record.RecordError):
                record.read(self.path)


class RulesTest(unittest.TestCase):
    def test_tables(self):
        self.assertEqual(rules.client_verdict("sims4friends.say"), rules.LOCAL)
        self.assertEqual(rules.client_verdict("camera.focus_on_position"), rules.LOCAL)
        self.assertEqual(rules.client_verdict("interactions.choices"), rules.FORWARD)
        self.assertEqual(rules.client_verdict("travel.travel_sims_to_zone"), rules.FORWARD)
        self.assertEqual(rules.client_verdict("bb.something"), rules.DROP)
        self.assertEqual(rules.host_verdict("sims4friends.go", ()), rules.DROP)
        self.assertEqual(rules.host_verdict("persistence.save_game", ()), rules.DROP)
        self.assertEqual(rules.host_verdict("clock.setspeed", ("two",)), rules.RUN)
        self.assertEqual(rules.host_verdict("clock.setspeed", ("paused", rules.MODAL_HANDLES[1])), rules.DROP)
        self.assertEqual(rules.host_verdict("clock.unpause", (rules.MODAL_HANDLES[0],)), rules.DROP)
        self.assertEqual(rules.host_verdict("sims.set_next", ()), rules.SET_NEXT)

    def test_create_a_sim_and_game_options_are_host_only(self):
        # Every Live command of the game's cas_commands module (most are named
        # "sims.*") plus the one in custom_schedule: they open CAS through a
        # native client_cheat call for whoever runs them - on the host that
        # is the host player.
        cas = ("sims.modify_in_cas", "sims.modify_outfit_in_cas", "sims.modify_in_cas_with_householdId",
               "sims.modify_career_outfit_in_cas", "sims.modify_small_business_outfit_in_cas",
               "sims.modify_disguise_in_cas", "sims.modify_gender_in_cas", "sims.modify_preferences_in_cas",
               "sims.modify_sim_customization_options_in_cas", "sims.modify_tattoos",
               "custom_schedule.exit_to_cas", "cas.modify_mannequin", "cas.plan_batuu_outfit",
               "sims.modify_future_thing_in_cas")
        options = ("burglar.set_burglar_enabled", "festival_notification_options.sync_option",
                   "misc_options.set_ailments_enabled", "autonomy.set_autonomy_infants_caregiver_disabled",
                   "sims.set_aging_enabled_option", "weather.set_weather_option", "testingcheats")
        for name in cas + options:
            self.assertEqual(rules.client_verdict(name), rules.DROP, name)
            self.assertEqual(rules.host_verdict(name, ()), rules.DROP, name)
        # what players do with their sims stays possible
        for name in ("sims.set_next", "sims.travel_to_friend", "custom_schedule.get_schedule",
                     "autonomy.something_else", "careers.set_follow_enabled", "ui.dialog.respond"):
            self.assertEqual(rules.client_verdict(name), rules.FORWARD, name)
            self.assertNotEqual(rules.host_verdict(name, ()), rules.DROP, name)
        # reading the options is answered by the own instance
        self.assertEqual(rules.client_verdict("sims.send_gameplay_options_to_client"), rules.LOCAL)
        self.assertEqual(rules.host_verdict("sims.send_gameplay_options_to_client", ()), rules.DROP)



class HostWindowPauseTest(HostCase):
    MODAL = "Dialog Manager Set Dialog Visible"

    def ran(self):
        return [e[0] for e in self.fake.executed]

    def test_a_window_of_the_host_does_not_stop_the_players(self):
        self.become_host(ready=(1,))
        self.fake.execute("clock.pause", self.MODAL)
        self.fake.execute("clock.setspeed", "paused", "Layout Manager Set Modal Visible")
        self.fake.execute("clock.request_pause", "travelMap")
        self.assertEqual(self.ran(), [])
        self.fake.execute("clock.unpause", self.MODAL)                  # taking it back always runs
        self.fake.execute("clock.setspeed", "one", "Layout Manager Set Modal Visible")
        self.fake.execute("clock.pause")                                # the host's own pause button
        self.assertEqual(self.ran(), ["clock.unrequest_pause", "clock.setspeed", "clock.request_pause"])
        self.assertEqual(self.rt.stats["host_window_pauses"], 3)

    def test_without_players_a_window_pauses_as_usual(self):
        self.become_host(ready=())
        self.fake.execute("clock.pause", self.MODAL)
        self.assertEqual(self.ran(), ["clock.request_pause"])


class HostLogTest(HostCase):
    def setUp(self):
        super().setUp()
        self.lines = []
        for name in ("info", "warn"):
            patcher = mock.patch.object(runtime.log, name, side_effect=self.lines.append)
            patcher.start()
            self.addCleanup(patcher.stop)

    def test_the_host_players_own_menu_is_timed(self):
        self.become_host(ready=(1,))
        self.fake.execute("interactions.choices", "555")
        self.assertTrue(any(line.startswith("Host: own menu after") for line in self.lines))

    def test_routine_commands_are_logged_once_and_counted(self):
        self.become_host(ready=(1,))
        for _ in range(3):
            runtime.log_command(self.rt, "Host: own command", "animation.arb_started", (699,))
        runtime.log_command(self.rt, "Host: own command", "interactions.choices", (5,))
        self.assertEqual([line for line in self.lines if line.startswith("Host: own command")],
                         ["Host: own command: animation.arb_started 699 (more of these only counted)",
                          "Host: own command: interactions.choices 5"])
        self.assertEqual(self.rt.stats["routine_commands"], 3)


if __name__ == "__main__":
    unittest.main()
