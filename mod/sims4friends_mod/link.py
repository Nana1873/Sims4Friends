"""Connection to the launcher (127.0.0.1 only). Runs in daemon threads and
never touches game objects: received frames go into `inbound`, the game
thread drains it; frames to send go through `send()`.

Inbound queue items:
    ("up",)                  link established: the launcher accepted the ModHello
                             (its first frame arrived and was not a Reject)
    ("down", reason)         link lost (or inbound overflow)
    ("frame", kind, payload) one frame from the launcher (never Ping/Pong)
"""
import os
import queue
import socket
import threading

from . import lang
from . import log
from . import proto

CONFIG_NAME = "sims4friends.json"
INBOUND_MAX = 50000
OUTBOUND_MAX = 20000
WRITE_BYTES = 1 << 18      # at most about this much in one sendall
_CLOSE = object()
REFUSED = "refused"              # why a connection ended: the launcher sent a Reject
INBOUND_FULL = "inbound buffer full"


class Link(object):
    def __init__(self, base_dir, mod_version, game_version="",
                 backoff_min=0.5, backoff_max=10.0, connect_timeout=3.0,
                 send_timeout=15.0, hello_timeout=10.0, inbound_max=INBOUND_MAX, outbound_max=OUTBOUND_MAX):
        self.base_dir = base_dir
        self.mod_version = mod_version
        self.game_version = game_version
        self.inbound = queue.Queue(maxsize=inbound_max)
        self._outbound_max = outbound_max
        self._backoff_min = backoff_min
        self._backoff_max = backoff_max
        self._connect_timeout = connect_timeout
        self._send_timeout = send_timeout
        self._hello_timeout = hello_timeout   # the launcher answers a ModHello at once
        self._stop = threading.Event()
        self._lock = threading.Lock()
        self._out = None          # queue of the current connection, None while down
        self._sock = None
        self._thread = None
        self._throttle = log.Throttle(30.0)
        self.connected = False
        self.connects = 0
        self.attempts = 0         # TCP connections that got as far as sending ModHello
        self.retry_delay = backoff_min   # pause before the next attempt (doubles while failing)

    # ------------------------------------------------------------ public

    def start(self):
        with self._lock:
            if self._thread is not None:
                return
            self._thread = threading.Thread(target=self._run, name="sims4friends-link")
            self._thread.daemon = True
            self._thread.start()

    def stop(self):
        self._stop.set()
        self._close_current()

    def send(self, frame_bytes):
        """Queues one encoded frame. False if the link is down or the queue
        is full (the caller decides what a lost frame means). Never blocks."""
        out = self._out
        if out is None:
            return False
        try:
            out.put_nowait(frame_bytes)
            return True
        except queue.Full:
            return False

    def crowded(self):
        """True while the queue is more than half full: what can wait should."""
        out = self._out
        return out is not None and out.qsize() > self._outbound_max // 2

    def send_game(self, peer, channel, data=b""):
        try:
            return self.send(proto.game_frame(peer, channel, data))
        except proto.ProtoError:
            return False

    # ------------------------------------------------------------ thread

    def _run(self):
        delay = self._backoff_min
        while not self._stop.is_set():
            try:
                established = self._session()
            except Exception:
                established = False
                log.exception("Link: unexpected error")
            if established:
                delay = self._backoff_min
            # A launcher that refuses the mod (stale token) or something else
            # that listens on the port and hangs up is a failed attempt like
            # an unreachable port: keep backing off.
            self.retry_delay = delay
            if self._stop.wait(delay):
                break
            delay = min(self._backoff_max, delay * 2)

    def _read_config(self):
        """(port, token) from sims4friends.json, or None. Sets the language of the texts players see."""
        path = os.path.join(self.base_dir, CONFIG_NAME)
        try:
            port, token, language = proto.read_mod_settings(path)
        except Exception as exc:
            if self._throttle.ok("config"):
                log.warn("Link: %s unreadable (%s) - launcher started yet?" % (path, exc))
            return None
        before = lang.language()
        lang.set_language(language)
        if lang.language() != before:
            log.info("Link: language of the player texts: %s" % lang.language())
        return port, token

    def _session(self):
        """One connection attempt and its lifetime. True if it was established,
        i.e. the launcher answered the ModHello with anything but a Reject
        (it always sends its Session right away)."""
        config = self._read_config()   # re-read every time: port/token change per launcher run
        if config is None:
            return False
        port, token = config
        try:
            sock = socket.create_connection(("127.0.0.1", port), self._connect_timeout)
        except (OSError, socket.error) as exc:
            if self._throttle.ok("connect"):
                log.info("Link: launcher not reachable on port %d (%s)" % (port, exc))
            return False
        out = queue.Queue(maxsize=self._outbound_max)
        reason = "disconnected"
        try:
            try:
                sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            except (OSError, socket.error):
                pass
            sock.settimeout(self._send_timeout)
            sock.sendall(proto.mod_hello_frame(self.mod_version, self.game_version, token))
            # Something that accepts the connection but never answers must
            # not hold the link forever (the config is re-read per attempt).
            sock.settimeout(self._hello_timeout)
            with self._lock:
                self._sock = sock
            if self._stop.is_set():
                return False
            writer = threading.Thread(target=self._write_loop, args=(sock, out), name="sims4friends-link-write")
            writer.daemon = True
            writer.start()
            self.attempts += 1
            reason = self._read_loop(sock, out, port)
            return self.connected
        except (OSError, socket.error) as exc:
            reason = str(exc)
            return self.connected
        finally:
            was_connected = self.connected
            self.connected = False
            self._out = None
            try:
                out.put_nowait(_CLOSE)
            except queue.Full:
                pass
            with self._lock:
                if self._sock is sock:
                    self._sock = None
            _close(sock)
            if was_connected:
                log.info("Link: connection to the launcher ended (%s)" % reason)
                self._deliver(("down", reason))
            elif reason != REFUSED and self._throttle.ok("unanswered"):
                log.info("Link: port %d did not answer the mod's sign-in (%s)" % (port, reason))

    def _accepted(self, sock, out, port):
        """First frame of the launcher that is not a Reject: the link is up."""
        sock.settimeout(None)
        self._out = out
        self.connected = True
        self.connects += 1
        log.info("Link: connected to the launcher (port %d)" % port)
        return self._deliver(("up",))

    def _read_loop(self, sock, out, port):
        reader = proto.FrameReader()
        while not self._stop.is_set():
            try:
                data = sock.recv(65536)
            except (OSError, socket.error) as exc:
                return "read error: %s" % exc
            if not data:
                return "closed by the launcher"
            try:
                frames = reader.feed(data)
            except proto.ProtoError as exc:
                return "protocol error: %s" % exc
            for kind, payload in frames:
                if kind == proto.KIND_REJECT:
                    try:
                        code, message = proto.parse_reject(payload)
                    except proto.ProtoError:
                        code, message = "?", ""
                    if self.connected or self._throttle.ok("reject"):
                        log.error("Link: the launcher refuses the mod (%s): %s" % (code, message))
                    return REFUSED
                if not self.connected and not self._accepted(sock, out, port):
                    return INBOUND_FULL
                if kind == proto.KIND_PING:
                    try:
                        out.put_nowait(proto.encode_frame(proto.KIND_PONG))
                    except queue.Full:
                        return "send buffer full"
                elif kind == proto.KIND_PONG:
                    pass
                else:
                    if not self._deliver(("frame", kind, payload)):
                        return INBOUND_FULL
        return "stopped"

    def _write_loop(self, sock, out):
        while True:
            # All that is waiting goes out in one call. VERIFIED: the game lets
            # other threads run only about once per frame, so one call per
            # frame of ours meant some 33 a second, too few for two players.
            items, size = [out.get()], 0
            while items[-1] is not _CLOSE:
                size += len(items[-1])
                if size >= WRITE_BYTES:
                    break
                try:
                    items.append(out.get_nowait())
                except queue.Empty:
                    break
            closing = items[-1] is _CLOSE
            if closing:
                items.pop()
            try:
                if items:
                    sock.sendall(b"".join(items))
                if closing:
                    return
            except (OSError, socket.error):
                # wake the reader; it reports the loss
                _close(sock)
                return

    def _deliver(self, item):
        """False if the game thread is not draining (overflow)."""
        try:
            self.inbound.put_nowait(item)
            return True
        except queue.Full:
            # The stream has a hole now. Drop everything and report it once,
            # so the game side resets instead of continuing on a broken stream.
            log.error("Link: inbound buffer full - data stream dropped")
            try:
                while True:
                    self.inbound.get_nowait()
            except queue.Empty:
                pass
            try:
                self.inbound.put_nowait(("down", INBOUND_FULL))
            except queue.Full:
                pass
            return False

    def _close_current(self):
        with self._lock:
            sock = self._sock
        if sock is not None:
            _close(sock)


def _close(sock):
    try:
        sock.shutdown(socket.SHUT_RDWR)
    except Exception:
        pass
    try:
        sock.close()
    except Exception:
        pass
