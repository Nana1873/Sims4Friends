import json
import os
import queue
import socket
import sys
import tempfile
import time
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

from sims4friends_mod import link, proto                  # noqa: E402

TIMEOUT = 5.0
# What the launcher sends right after it accepted a ModHello (sims4friends-net ipc.rs).
IDLE_SESSION = proto.encode_frame(proto.KIND_SESSION, b'{"role":"idle","peer_id":0,"peers":[],"save_slot":""}')
REJECT = proto.encode_frame(proto.KIND_REJECT, b'{"code":"bad_auth","message":"no"}')


class FakeLauncher(object):
    """In-process stand-in for the launcher's IPC bridge (port 0)."""

    def __init__(self):
        self.listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(4)
        self.listener.settimeout(TIMEOUT)
        self.port = self.listener.getsockname()[1]

    def accept(self):
        conn, _addr = self.listener.accept()
        conn.settimeout(TIMEOUT)
        return Conn(conn)

    def close(self):
        self.listener.close()


class Conn(object):
    def __init__(self, sock):
        self.sock = sock
        self.reader = proto.FrameReader()
        self.frames = []

    def read_frame(self):
        while not self.frames:
            data = self.sock.recv(65536)
            if not data:
                raise EOFError("closed")
            self.frames.extend(self.reader.feed(data))
        return self.frames.pop(0)

    def send(self, data):
        self.sock.sendall(data)

    def close(self):
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.sock.close()


class LinkTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.launcher = FakeLauncher()
        self.link = None

    def tearDown(self):
        if self.link is not None:
            self.link.stop()
            self.link._thread.join(TIMEOUT)
            self.assertFalse(self.link._thread.is_alive())
        self.launcher.close()
        self.tmp.cleanup()

    def write_config(self, port, token="secret-token"):
        with open(os.path.join(self.tmp.name, "sims4friends.json"), "w") as handle:
            json.dump({"ipc_port": port, "token": token}, handle)

    def start(self):
        self.link = link.Link(self.tmp.name, "0.1.0", backoff_min=0.02, backoff_max=0.05, connect_timeout=1.0)
        self.link.start()
        return self.link

    def next_item(self):
        return self.link.inbound.get(timeout=TIMEOUT)

    def accept_mod(self):
        """Accepts the mod like the launcher: reads ModHello, answers with the session."""
        conn = self.launcher.accept()
        hello = conn.read_frame()
        conn.send(IDLE_SESSION)
        self.assertEqual(self.next_item(), ("up",))
        self.assertEqual(self.next_item()[:2], ("frame", proto.KIND_SESSION))
        conn.hello = hello
        return conn

    def wait_for(self, condition):
        deadline = time.time() + TIMEOUT
        while not condition():
            self.assertLess(time.time(), deadline)
            time.sleep(0.005)

    def wait_send(self, frame):
        deadline = time.time() + TIMEOUT
        while not self.link.send(frame):
            self.assertLess(time.time(), deadline)
            time.sleep(0.005)

    def test_hello_session_ping_and_game_both_ways(self):
        self.write_config(self.launcher.port)
        self.start()
        conn = self.launcher.accept()
        kind, payload = conn.read_frame()
        self.assertEqual(kind, proto.KIND_MOD_HELLO)
        self.assertEqual(json.loads(payload.decode("utf-8")),
                         {"mod_version": "0.1.0", "game_version": "", "token": "secret-token"})
        # Not "up" before the launcher answered: it may still refuse the mod.
        self.assertFalse(self.link.connected)
        self.assertTrue(self.link.inbound.empty())
        self.assertFalse(self.link.send(proto.encode_frame(proto.KIND_PING)))

        session = b'{"role":"client","peer_id":2,"peers":[{"id":0,"name":"H"},{"id":2,"name":"C"}],"save_slot":""}'
        conn.send(proto.encode_frame(proto.KIND_SESSION, session))
        self.assertEqual(self.next_item(), ("up",))
        self.assertEqual(self.next_item(), ("frame", proto.KIND_SESSION, session))
        self.assertTrue(self.link.connected)

        # Ping is answered by the link thread and never reaches the game thread.
        conn.send(proto.encode_frame(proto.KIND_PING))
        self.assertEqual(conn.read_frame(), (proto.KIND_PONG, b""))
        conn.send(proto.encode_frame(proto.KIND_PONG))

        # launcher -> mod (peer = source), split across two TCP writes
        frame = proto.game_frame(0, proto.CH_STREAM, b"hello-from-host")
        conn.send(frame[:7])
        conn.send(frame[7:] + proto.encode_frame(0xEE, b"future") + proto.encode_frame(proto.KIND_NOTICE, b'{"text":"x"}'))
        kind, payload = self.next_item()[1:]
        self.assertEqual((kind, proto.parse_game(payload)), (proto.KIND_GAME, (0, 1, b"hello-from-host")))
        self.assertEqual(self.next_item(), ("frame", 0xEE, b"future"))
        self.assertEqual(self.next_item(), ("frame", proto.KIND_NOTICE, b'{"text":"x"}'))

        # mod -> launcher (peer = destination), order preserved
        for i in range(50):
            self.assertTrue(self.link.send_game(proto.HOST_PEER, proto.CH_COMMAND, b"cmd%d" % i))
        for i in range(50):
            kind, payload = conn.read_frame()
            self.assertEqual((kind, proto.parse_game(payload)), (proto.KIND_GAME, (0, 2, b"cmd%d" % i)))
        self.assertTrue(self.link.inbound.empty())
        conn.close()

    def test_reconnects_and_rereads_config(self):
        # No config yet, then a config pointing at a closed port: the thread keeps trying.
        self.start()
        self.assertFalse(self.link.send(proto.encode_frame(proto.KIND_PING)))
        dead = socket.socket()
        dead.bind(("127.0.0.1", 0))
        dead_port = dead.getsockname()[1]
        dead.close()
        self.write_config(dead_port, "old")
        time.sleep(0.1)
        self.assertFalse(self.link.connected)
        # The launcher starts and rewrites port and token.
        self.write_config(self.launcher.port, "first")
        conn = self.accept_mod()
        self.assertIn(b'"token":"first"', conn.hello[1])
        # New launcher run: new token (written before the old connection ends,
        # so the reconnect cannot race the rewrite); the mod comes back by itself.
        self.write_config(self.launcher.port, "second")
        conn.close()
        self.assertEqual(self.next_item()[0], "down")
        conn = self.accept_mod()
        self.assertIn(b'"token":"second"', conn.hello[1])
        self.wait_send(proto.game_frame(5, 4, b"chat"))
        self.assertEqual(proto.parse_game(conn.read_frame()[1]), (5, 4, b"chat"))
        self.assertGreaterEqual(self.link.connects, 2)
        conn.close()

    def test_reject_and_bad_length_close_the_connection(self):
        self.write_config(self.launcher.port)
        self.start()
        conn = self.accept_mod()
        conn.send(REJECT)                       # e.g. the launcher shuts the session down
        self.assertEqual(self.next_item(), ("down", "refused"))
        conn.close()
        conn = self.accept_mod()
        conn.send(b"\x00\x00\x00\x00")
        item = self.next_item()
        self.assertEqual(item[0], "down")
        self.assertIn("protocol error", item[1])
        conn.close()

    def test_refused_or_unanswered_attempts_back_off_quietly(self):
        # Stale token in sims4friends.json, or some other program on the port: the
        # mod must not hammer it twice a second and flood log and queue.
        self.write_config(self.launcher.port, "stale")
        self.link = link.Link(self.tmp.name, "0.1.0", backoff_min=0.01, backoff_max=0.08, connect_timeout=1.0,
                              hello_timeout=0.05)
        self.link.start()
        silent = self.launcher.accept()         # accepts, reads, never answers: given up after hello_timeout
        silent.read_frame()
        for attempt in range(4):
            conn = self.launcher.accept()
            conn.read_frame()
            if attempt % 2:
                conn.send(REJECT)
            conn.close()                        # even attempts: hung up without a word
        silent.close()
        self.wait_for(lambda: self.link.retry_delay == 0.08)     # doubled up to the maximum, never reset
        self.assertEqual(self.link.connects, 0)
        self.assertFalse(self.link.connected)
        self.assertTrue(self.link.inbound.empty())               # no up/down pairs for the game thread
        self.assertFalse(self.link.send(proto.encode_frame(proto.KIND_PING)))
        # A real launcher appears: connected, and the next loss retries quickly again.
        self.write_config(self.launcher.port, "fresh")
        while True:
            conn = self.launcher.accept()
            if b'"token":"fresh"' in conn.read_frame()[1]:
                break
            conn.close()
        conn.send(IDLE_SESSION)
        self.assertEqual(self.next_item(), ("up",))
        self.assertEqual(self.link.connects, 1)
        conn.close()
        self.wait_for(lambda: self.link.retry_delay == 0.01)

    def test_send_never_blocks_when_queue_is_full(self):
        self.write_config(self.launcher.port)
        self.link = link.Link(self.tmp.name, "0.1.0", backoff_min=0.02, backoff_max=0.05, outbound_max=3)
        self.link.start()
        conn = self.accept_mod()
        big = proto.encode_frame(proto.KIND_GAME, bytes(4 * 1024 * 1024))
        started = time.time()
        results = [self.link.send(big) for _ in range(40)]   # launcher does not read
        self.assertLess(time.time() - started, 2.0)
        self.assertIn(False, results)
        conn.close()

    def test_everything_waiting_goes_out_in_one_call(self):
        """Seen in the game: one call per frame left the stream seconds behind."""
        calls, out = [], queue.Queue()
        for item in (b"a", b"b", b"c", link._CLOSE):
            out.put(item)

        class Sock(object):
            sendall = staticmethod(calls.append)
        link.Link(self.tmp.name, "0.1.0")._write_loop(Sock, out)
        self.assertEqual(calls, [b"abc"])
        big = b"x" * link.WRITE_BYTES
        for item in (big, b"d", link._CLOSE):
            out.put(item)
        link.Link(self.tmp.name, "0.1.0")._write_loop(Sock, out)
        self.assertEqual([len(c) for c in calls[1:]], [len(big), 1])

    def test_inbound_overflow_is_reported_not_silent(self):
        self.write_config(self.launcher.port)
        self.link = link.Link(self.tmp.name, "0.1.0", backoff_min=0.02, backoff_max=0.05, inbound_max=4)
        self.link.start()
        conn = self.launcher.accept()
        conn.read_frame()
        conn.send(b"".join(proto.game_frame(0, 1, b"%d" % i) for i in range(20)))
        deadline = time.time() + TIMEOUT
        seen_down = False
        while time.time() < deadline and not seen_down:
            try:
                seen_down = self.link.inbound.get(timeout=0.05)[0] == "down"
            except queue.Empty:
                pass
        self.assertTrue(seen_down)
        conn.close()


if __name__ == "__main__":
    unittest.main()
