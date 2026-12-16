import gc
import json
import os
import queue
import socket
import sys
import tempfile
import threading
import time
import unittest

# Works as "python -I -m unittest" (from mod/, package "tests") and as
# "python -I -m unittest discover -s tests" (top-level modules): mod/, tests/
# and tools/ are put on sys.path here and nothing is imported relatively. No
# bytecode either: a sims4friends_mod/__pycache__ would end up in the .ts4script.
sys.dont_write_bytecode = True
_HERE = os.path.dirname(os.path.abspath(__file__))
for _path in (_HERE, os.path.dirname(_HERE), os.path.join(os.path.dirname(_HERE), "tools")):
    if _path not in sys.path:
        sys.path.insert(0, _path)

from sims4friends_mod import gamehooks, link, proto, record, runtime, wire   # noqa: E402

import fakegame                                     # noqa: E402
import replay_host                                  # noqa: E402

TIMEOUT = 5.0
VIEW = 11
SAVE = {"guid": 1234, "slot_id": 1, "slot_name": "Slot_00000001", "zone": 77}


def write_recording(path, batches, save=SAVE):
    """batches: [(seconds after the start, [(msg_id, data)])]."""
    now = [100.0]
    rec = record.Recorder(path, {"mod_version": "test", "save": save}, lambda: now[0])
    for offset, records in batches:
        now[0] = 100.0 + offset
        rec.write_batch(records)
    rec.close()


class HostLink(object):
    """Launcher stand-in for a host Runtime that only records."""

    def __init__(self):
        self.inbound = queue.Queue()

    def send_game(self, peer, channel, data=b""):
        return True

    def send(self, frame):
        return True


class ReplayAgainstTheModTest(unittest.TestCase):
    """The tool against the real mod (Link + Runtime) in the fake game."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.fake = fakegame.install()
        self.addCleanup(fakegame.uninstall)
        gamehooks.reset_caches()
        self.notes = []
        original = gamehooks.show_notification
        self.addCleanup(setattr, gamehooks, "show_notification", original)
        gamehooks.show_notification = lambda text, title="Sims4Friends": self.notes.append(text) or True
        self.assertIsNone(gamehooks.install_hooks())
        self.link = link.Link(self.tmp.name, "test", backoff_min=0.02, backoff_max=0.05, connect_timeout=1.0)
        self.rt = runtime.Runtime(self.link, version="test")
        self.rt.budget_clock = lambda: 0.0
        self.rt.attach()
        gamehooks.register_console_commands(self.rt.console_commands())
        self.replay = None
        self.thread = None

    def tearDown(self):
        self.link.stop()
        if self.link._thread is not None:
            self.link._thread.join(TIMEOUT)
        if self.replay is not None:
            self.replay.stop()
            self.thread.join(TIMEOUT)
            self.assertFalse(self.thread.is_alive())
        gamehooks.reset_caches()
        gc.collect()

    def start_replay(self, batches, speed=1000.0, save=SAVE, path=None, any_save=False):
        if path is None:
            path = os.path.join(self.tmp.name, "aufnahme.bin")
            write_recording(path, batches, save)
        self.log = replay_host.Log(echo=False)
        self.replay = replay_host.ReplayHost(record.read(path), "tok", port=0, speed=speed, log=self.log,
                                             any_save=any_save)
        with open(os.path.join(self.tmp.name, "sims4friends.json"), "w") as handle:
            json.dump({"ipc_port": self.replay.port, "token": "tok"}, handle)
        self.result = []
        self.thread = threading.Thread(target=lambda: self.result.append(self.replay.run()))
        self.thread.daemon = True
        self.thread.start()
        self.link.start()

    def run_game_until(self, condition):
        deadline = time.monotonic() + TIMEOUT
        while not condition():
            self.assertLess(time.monotonic(), deadline, "\n".join(self.log.lines))
            self.fake.tick()
            time.sleep(0.002)

    def logged(self, fragment):
        return any(fragment in line for line in self.log.lines)

    def injected(self):
        return [(m, d) for _s, m, d in self.fake.sent if m != 41]

    def test_plays_the_recording_into_a_client_and_logs_what_comes_back(self):
        recorded = [(0.0, [(40, b"a"), (VIEW, b"b")]), (0.5, [(VIEW, b"c")]), (2.0, [(23, b"d")])]
        self.fake.finish_loading()                                  # the player is in the world already
        self.start_replay(recorded)
        self.run_game_until(lambda: len(self.injected()) >= 4)
        self.assertEqual(self.injected(), [(40, b"a"), (VIEW, b"b"), (VIEW, b"c"), (23, b"d")])
        self.assertEqual((self.rt.role, self.rt.client.accepted, self.rt.stats["stream_gaps"]), ("client", True, 0))
        self.assertTrue(self.rt.client.active)
        self.assertTrue(self.notes and any("You are watching" in n for n in self.notes))
        self.assertFalse(any("The save loaded is not the same" in n for n in self.notes))
        # the player's own input goes to the "host" and is logged there
        self.fake.execute("interactions.choices", "555")
        self.fake.execute("sims4friends.say", "Hello")
        self.run_game_until(lambda: self.logged("Command no. 1: interactions.choices 555") and self.logged("Chat: Hello"))
        self.assertTrue(self.logged('"t": "ready"'))
        self.assertTrue(self.logged('ModState: {"in_world":true,"slot_name":"Slot_00000001","packs":["EP01","GP02","SP01"]}'))
        self.assertTrue(self.logged("Recording played completely (3 batches)"))
        self.assertEqual(self.fake.executed, [])                    # nothing ran in the muted local game
        self.link.stop()                                            # the game quits: the tool ends by itself
        self.thread.join(TIMEOUT)
        self.assertEqual(self.result, [0])
        self.assertTrue(self.logged("The mod closed the connection"))

    def test_what_the_host_mod_recorded_plays_into_a_client(self):
        # Host side: the real Runtime in the host role records in the fake game.
        host_link = HostLink()
        host = runtime.Runtime(host_link, version="test", base_dir=self.tmp.name)
        host.budget_clock = lambda: 0.0
        host.attach()
        host_link.inbound.put(("frame", proto.KIND_SESSION, proto.json_bytes(
            {"role": "host", "peer_id": 0, "peers": [{"id": 0, "name": "Hanna"}], "save_slot": ""})))
        self.fake.tick()
        self.fake.finish_loading()
        self.assertIn("Recording is running", host.start_recording().english())
        moved = fakegame.view_update([fakegame.entry(1, 5, [fakegame.op(3, b"moved")])])
        self.fake.game_send(40, b"dialog")
        self.fake.game_send(VIEW, moved)
        self.fake.tick()
        path = host.recorder.path
        host.stop_recording()
        # Client side: a fresh game with the same save, driven by the tool.
        fakegame.uninstall()
        self.fake = fakegame.install()
        gamehooks.reset_caches()
        self.assertIsNone(gamehooks.install_hooks())
        self.rt.attach()
        self.fake.finish_loading()
        self.start_replay(None, path=path)
        self.run_game_until(lambda: len(self.injected()) >= 2)
        self.assertEqual(self.injected(), [(40, b"dialog"), (VIEW, moved)])
        self.assertFalse(any("The save loaded is not the same" in n for n in self.notes))

    def test_another_save_is_refused_until_the_right_one_is_loaded(self):
        self.start_replay([(0.0, [(40, b"a")])])
        self.fake.save_guid, self.fake.slot_name = 999, "Other"
        self.fake.finish_loading()
        self.run_game_until(lambda: self.logged('"t": "unready"'))
        self.fake.tick(3)
        self.assertEqual(self.injected(), [])
        self.assertFalse(self.rt.client.active)                     # like with a real host: plays on locally
        self.assertTrue(self.logged("The save loaded is not the same"))
        self.assertTrue(any("does not let you play" in n for n in self.notes))
        self.fake.leave_zone()
        self.fake.save_guid, self.fake.slot_name = 1234, "Slot_00000001"
        self.fake.zone = sys.modules["zone"].Zone(77)
        self.fake.finish_loading()
        self.run_game_until(lambda: self.injected() == [(40, b"a")])

    def test_any_save_waits_for_the_world_and_warns_about_another_save(self):
        self.start_replay([(0.0, [(40, b"a")])], save=dict(SAVE, guid=999, slot_name="Other"), any_save=True)
        self.run_game_until(lambda: self.logged("ModState"))
        self.fake.tick(3)
        self.assertEqual(self.injected(), [])                       # nothing before the world is loaded
        self.assertFalse(self.logged('"t": "ready"'))
        self.fake.finish_loading()
        self.run_game_until(lambda: self.injected() == [(40, b"a")])
        self.assertTrue(any("The save loaded is not the same" in n for n in self.notes))


class ReplayHandshakeTest(unittest.TestCase):
    """The host side of the handshake, without a game: frames over a socket pair."""

    def setUp(self):
        path = os.path.join(tempfile.mkdtemp(), "r.bin")
        self.addCleanup(lambda: (os.remove(path), os.rmdir(os.path.dirname(path))))
        write_recording(path, [(0.0, [(40, b"a")]), (0.0, [(41, b"b")])])
        self.replay = replay_host.ReplayHost(record.read(path), "tok", log=replay_host.Log(echo=False))
        self.addCleanup(self.replay.listener.close)
        self.replay.sock, self.mod = socket.socketpair()
        self.addCleanup(self.replay.sock.close)
        self.addCleanup(self.mod.close)
        self.mod.settimeout(TIMEOUT)
        self.reader = proto.FrameReader()

    def control(self, kind, **fields):
        self.replay._on_frame(proto.KIND_GAME, proto.game_payload(proto.HOST_PEER, proto.CH_CONTROL,
                                                                   wire.encode_control(kind, **fields)))

    def received(self, count):
        frames = []
        while len(frames) < count:
            frames.extend(self.reader.feed(self.mod.recv(65536)))
        out = []
        for kind, payload in frames:
            self.assertEqual(kind, proto.KIND_GAME)
            peer, channel, data = proto.parse_game(payload)
            self.assertEqual(peer, proto.HOST_PEER)
            if channel == proto.CH_CONTROL:
                out.append(wire.decode_control(data))
            else:
                out.append(wire.decode_batch(data))
        return out

    def test_ready_assign_repeat_and_restart(self):
        self.control("hello", save=SAVE, req=False)
        self.control("ready", save=SAVE, epoch="x-1", ran=False)
        hello, assign = self.received(2)
        self.assertEqual((hello["t"], hello["save"], hello["req"]), ("hello", SAVE, False))
        self.assertEqual((assign["t"], assign["accepted"], assign["seq"], assign["sim_id"]), ("assign", True, 0, None))
        self.replay._send_due()
        self.assertEqual(self.received(2), [(0, [(40, b"a")]), (1, [(41, b"b")])])
        # the same activation again (crossed hello): confirmed with the current numbering
        self.control("ready", save=SAVE, epoch="x-1", ran=False)
        (again,) = self.received(1)
        self.assertEqual((again["t"], again["seq"]), ("assign", 2))
        # a new activation starts the recording over
        self.control("ready", save=SAVE, epoch="x-2", ran=True)
        _hello, assign = self.received(2)
        self.assertEqual(assign["seq"], 0)
        self.replay._send_due()
        self.assertEqual([seq for seq, _r in self.received(2)], [0, 1])
        # a hello request is answered, a ping too; "unready" stops the playback
        self.control("hello", save=SAVE, req=True)
        self.control("ping", id=7)
        hello, pong = self.received(2)
        self.assertEqual((hello["t"], hello["req"], pong["t"], pong["id"]), ("hello", False, "pong", 7))
        self.control("unready", reason="left the world")
        self.assertFalse(self.replay.streaming)
        self.assertEqual(self.replay._wait_time(), replay_host.POLL)


    def test_an_empty_recording_counts_as_played(self):
        self.replay.recording.batches = []
        self.replay._send_due()
        self.assertFalse(self.replay.finished)                      # nobody is ready yet
        self.control("ready", save=SAVE, epoch="x-1", ran=False)
        self.replay._send_due()
        self.assertTrue(self.replay.finished)


class ReplayArgumentsTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.config = os.path.join(self.tmp.name, "sims4friends.json")
        with open(self.config, "w") as handle:
            json.dump({"ipc_port": 27999, "token": "aus-datei"}, handle)

    def test_port_and_token_from_the_config_or_the_command_line(self):
        args = replay_host.parse_args(["--config", self.config, "--record", "r.bin"])
        self.assertEqual((args.port, args.token, args.speed, args.log), (27999, "aus-datei", 1.0, None))
        args = replay_host.parse_args(["--config", self.config, "--token", "x", "--record", "r.bin",
                                       "--speed", "4", "--log", "l.txt"])
        self.assertEqual((args.port, args.token, args.speed, args.log), (27999, "x", 4.0, "l.txt"))
        args = replay_host.parse_args(["--port", "1234", "--token", "t", "--record", "r.bin"])
        self.assertEqual((args.port, args.token, args.any_save), (1234, "t", False))
        self.assertTrue(replay_host.parse_args(["--port", "1", "--token", "t", "--record", "r", "--any-save"]).any_save)

    def test_bad_arguments_are_refused(self):
        devnull = open(os.devnull, "w")
        self.addCleanup(devnull.close)
        stderr, sys.stderr = sys.stderr, devnull
        self.addCleanup(setattr, sys, "stderr", stderr)
        for argv in (["--record", "r.bin"], ["--port", "1", "--record", "r.bin"],
                     ["--config", os.path.join(self.tmp.name, "fehlt.json"), "--record", "r.bin"],
                     ["--config", self.config, "--record", "r.bin", "--speed", "0"],
                     ["--config", self.config]):
            with self.assertRaises(SystemExit, msg=argv):
                replay_host.parse_args(argv)

    def test_an_unreadable_recording_ends_with_a_message(self):
        bad = os.path.join(self.tmp.name, "kaputt.bin")
        with open(bad, "wb") as handle:
            handle.write(b"nope")
        log_path = os.path.join(self.tmp.name, "replay.log")
        stdout, sys.stdout = sys.stdout, open(os.devnull, "w")
        try:
            code = replay_host.main(["--config", self.config, "--record", bad, "--log", log_path])
        finally:
            sys.stdout.close()
            sys.stdout = stdout
        self.assertEqual(code, 2)
        with open(log_path, encoding="utf-8") as handle:
            self.assertIn("Recording unreadable", handle.read())


if __name__ == "__main__":
    unittest.main()
