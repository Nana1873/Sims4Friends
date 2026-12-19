"""Plays a recording of the host stream (sims4friends_record-<time>.bin, made with the
cheat command sims4friends.record on|off) into a running game, for tests with a
single game instance.

The tool stands in for the launcher of a player and for the host behind it:
it listens on the IPC port the mod reads from sims4friends.json, accepts the
mod's ModHello, gives it the role "client", answers its "ready" like a host
mod would ("hello" with the recorded save, then "assign"), plays the recorded
batches with their original timing (scaled by --speed) and logs everything the
mod sends back. Like a host mod it refuses a player who loaded another save or
lot than the recorded one, unless --any-save is given.

Commands are only logged, with one exception: dragging an object is answered
the way the game does, so that the player's side of it can be tried. The
object itself stays where it is.

Normal Python 3, no dependencies. Usage:
    python replay_host.py --config <Mods>/Sims4Friends/sims4friends.json --record sims4friends_record-<time>.bin
    python replay_host.py --port 27462 --token <token> --record sims4friends_record-<time>.bin --speed 2 --log replay.log
"""
import argparse
import json
import os
import select
import socket
import sys
import time

sys.dont_write_bytecode = True     # never leave a __pycache__ inside sims4friends_mod
MOD_DIR = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
if MOD_DIR not in sys.path:
    sys.path.insert(0, MOD_DIR)

from sims4friends_mod import gamehooks, pbwire, proto, record, runtime, wire   # noqa: E402

HOST_NAME = "Recording"
PLAYER_ID = 1
PLAYER_NAME = "Me"
INVENTORY_ITEM_UPDATE = 172     # DistributorOps operation
POLL = 0.5            # longest blocking wait, so that Ctrl+C is noticed


class Log(object):
    """Timestamped lines to stdout and optionally to a file."""

    def __init__(self, path=None, echo=True):
        self.path = path
        self.echo = echo
        self.lines = []

    def __call__(self, text):
        line = "%s %s" % (time.strftime("%H:%M:%S"), text)
        self.lines.append(line)
        if self.echo:
            try:
                print(line, flush=True)
            except UnicodeEncodeError:      # console code page without e.g. an emoji from the chat
                print(line.encode("ascii", "backslashreplace").decode("ascii"), flush=True)
        if self.path:
            with open(self.path, "a", encoding="utf-8") as handle:
                handle.write(line + "\n")


def item_definitions(recording):
    """{object id: definition id} of everything that came into an inventory
    during the recording (InventoryItemUpdate.object_id and .add_data)."""
    found = {}
    view_update = gamehooks.ids().view_update
    for _millis, _seq, records in recording.batches:
        for msg_id, data in records:
            if msg_id != view_update:
                continue
            for operation, _entry in pbwire.view_update_operations(data):
                if pbwire.operation_type(operation) != INVENTORY_ITEM_UPDATE:
                    continue
                try:
                    update = {n: v for n, _w, v, _s, _e in pbwire.fields(
                        {n: v for n, _w, v, _s, _e in pbwire.fields(operation)}[2])}
                    if 4 in update:
                        found[update[3]] = next(v for n, _w, v, _s, _e in pbwire.fields(update[4]) if n == 1)
                except (KeyError, ValueError, StopIteration):
                    continue
    return found


class ReplayHost(object):
    def __init__(self, recording, token, port=0, speed=1.0, log=None, any_save=False, test_channel=False):
        if not speed > 0:
            raise ValueError("speed must be > 0")
        self.recording = recording
        self.token = token
        self.speed = float(speed)
        self.log = log or Log()
        self.save = recording.meta.get("save") or {}
        self.any_save = any_save
        self.test_channel = test_channel    # the launcher's developer switch (testchannel.py)
        self.listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.listener.bind(("127.0.0.1", port))
        self.listener.listen(4)
        self.port = self.listener.getsockname()[1]
        self.sock = None
        self.streaming = False
        self.epoch = None
        self.index = 0        # next recorded batch to send
        self.seq = 0          # next stream seq towards the mod
        self.started = 0.0
        self.finished = False
        self.stopped = False
        self.definitions = None     # read from the recording when the first object is dragged

    def stop(self):
        """Ends run() within POLL seconds (from another thread)."""
        self.stopped = True

    # ------------------------------------------------------------ connection

    def run(self):
        """Serves one mod connection until the mod hangs up. 0 = every
        recorded batch was played, 1 = the mod left before the end."""
        try:
            self.sock = self._accept_mod()
            if self.sock is not None:
                self._loop()
        finally:
            if self.sock is not None:
                self.sock.close()
            self.listener.close()
        return 0 if self.finished else 1

    def _accept_mod(self):
        self.log("Waiting for the mod on 127.0.0.1:%d ..." % self.port)
        self.listener.settimeout(POLL)     # lets Ctrl+C through on Windows
        while not self.stopped:
            try:
                sock, _addr = self.listener.accept()
            except socket.timeout:
                continue
            try:
                if self._welcome(sock):
                    return sock
            except (OSError, proto.ProtoError) as exc:
                self.log("Sign-in of the mod failed: %s" % exc)
            sock.close()
        return None

    def _welcome(self, sock):
        """Checks the ModHello like the launcher's bridge and gives the mod its
        session. True if the mod was accepted."""
        kind, payload = _read_first_frame(sock)
        if kind != proto.KIND_MOD_HELLO:
            self.log("No sign-in from the mod, connection closed")
            return False
        hello = proto.parse_json(payload, "ModHello")
        if hello.get("token") != self.token:
            self.log("Mod with a wrong token turned away (sims4friends.json does not match)")
            sock.sendall(proto.json_frame(proto.KIND_REJECT, {"code": "bad_auth", "message": "wrong token"}))
            return False
        self.log("Mod connected: version %s" % hello.get("mod_version"))
        sock.settimeout(None)
        session = proto.Session(proto.ROLE_CLIENT, PLAYER_ID, [proto.PeerInfo(proto.HOST_PEER, HOST_NAME),
                                                              proto.PeerInfo(PLAYER_ID, PLAYER_NAME)],
                                test_channel=self.test_channel)
        sock.sendall(proto.json_frame(proto.KIND_SESSION, session.to_obj()))
        return True

    def _loop(self):
        reader = proto.FrameReader()
        while not self.stopped:
            try:
                self._send_due()
                # The socket stays blocking (a send must never stop half-way);
                # select() does the waiting until the next batch is due.
                readable, _w, _x = select.select([self.sock], [], [], self._wait_time())
                if not readable:
                    continue
                data = self.sock.recv(65536)
                if not data:
                    self.log("The mod closed the connection.")
                    return
                for kind, payload in reader.feed(data):
                    self._on_frame(kind, payload)
            except (OSError, proto.ProtoError) as exc:
                self.log("Connection to the mod lost: %s" % exc)
                return

    # ------------------------------------------------------------ stream

    def _due(self, index):
        return self.started + self.recording.batches[index][0] / 1000.0 / self.speed

    def _wait_time(self):
        if not self.streaming or self.index >= len(self.recording.batches):
            return POLL
        return min(POLL, max(0.001, self._due(self.index) - time.monotonic()))

    def _send_due(self):
        batches = self.recording.batches
        while self.streaming and self.index < len(batches) and self._due(self.index) <= time.monotonic():
            _millis, _seq, records = batches[self.index]
            self._send(proto.CH_STREAM, wire.encode_batch(self.seq, records))
            self.index += 1
            self.seq += 1
        if self.streaming and self.index == len(batches) and not self.finished:
            self.finished = True
            self.log("Recording played completely (%d batches%s)." % (
                len(batches), ", the end of the file was damaged" if self.recording.truncated else ""))

    def _send(self, channel, data):
        self.sock.sendall(proto.game_frame(proto.HOST_PEER, channel, data))

    def _control(self, kind, **fields):
        self._send(proto.CH_CONTROL, wire.encode_control(kind, **fields))

    # ------------------------------------------------------------ from the mod

    def _on_frame(self, kind, payload):
        if kind == proto.KIND_GAME:
            try:
                peer, channel, data = proto.parse_game(payload)
            except proto.ProtoError as exc:
                self.log("Broken Game message: %s" % exc)
                return
            self._on_game(peer, channel, data)
        elif kind == proto.KIND_MOD_STATE:
            self.log("ModState: %s" % bytes(payload).decode("utf-8", "replace"))
        elif kind == proto.KIND_PING:
            self.sock.sendall(proto.encode_frame(proto.KIND_PONG))
        elif kind != proto.KIND_PONG:
            self.log("Message kind 0x%02x (%d bytes)" % (kind, len(payload)))

    def _on_game(self, peer, channel, data):
        try:
            if channel == proto.CH_CONTROL:
                message = wire.decode_control(data)
                self.log("Control to %d: %s" % (peer, json.dumps(message, ensure_ascii=False, sort_keys=True)))
                self._on_control(message)
            elif channel == proto.CH_COMMAND:
                seq, name, args = wire.decode_command(data)
                self.log("Command no. %d: %s %s" % (seq, name, " ".join(str(a) for a in args)))
                self.last_seq = seq
                self._answer_drag(name, args)
            elif channel == proto.CH_CHAT:
                self.log("Chat: %s" % wire.decode_chat(data))
            else:
                self.log("Channel %d to %d: %d bytes" % (channel, peer, len(data)))
        except wire.WireError as exc:
            self.log("Unreadable message on channel %d: %s" % (channel, exc))

    def _answer_drag(self, name, args):
        ids = gamehooks.ids()
        try:
            if name == "live_drag.start":
                obj_id, op_type = int(str(args[0]), 0), ids.values["LIVE_DRAG_START"]
                more = pbwire.varint_field(2, int(str(args[1]), 0)) + pbwire.varint_field(5, 1)      # sell value
            elif name == "live_drag.canceled":
                obj_id, op_type, more = int(str(args[0]), 0), ids.values["LIVE_DRAG_CANCEL"], b""
            elif name in (wire.DROP_COMMAND, "live_drag.end", "live_drag.sell"):
                obj_id = wire.decode_drop(args)[0] if name == wire.DROP_COMMAND else int(str(args[0]), 0)
                op_type, more = ids.values["LIVE_DRAG_END"], b""
            else:
                return
        except (IndexError, ValueError, wire.WireError) as exc:
            self.log("Drag not answered: %s" % exc)
            return
        if not self.streaming:
            return
        # Like HostCtl._tell_drag: what is dragged from now on.
        if self.definitions is None:
            self.definitions = item_definitions(self.recording)
        dragged = name == "live_drag.start" and obj_id in self.definitions
        self._control("drag", things=[[obj_id, self.definitions[obj_id], 0]] if dragged else [])
        update = pbwire.build_view_update(0, 0, op_type, pbwire.fixed64_field(1, obj_id) + more)
        self._send(proto.CH_STREAM, wire.encode_batch(self.seq, [(ids.view_update, update)]))
        self.seq += 1
        self.log("Answered with op %d for object %d" % (op_type, obj_id))

    def _on_control(self, message):
        """Answers like HostCtl.on_control / _on_ready of a real host mod."""
        kind = message["t"]
        if kind == "hello":
            if message.get("req"):
                self._control("hello", save=self.save, req=False, version="replay")
        elif kind == "ready":
            problem = "" if self.any_save else runtime.save_mismatch(self.save, message.get("save") or {})
            if problem:
                self.streaming = False
                self._control("refused", reason=problem)
                self.log("Mod refused: %s (to play anyway: --any-save)" % problem)
                return
            epoch = message.get("epoch")
            if self.streaming and epoch is not None and epoch == self.epoch:
                # Repeated "ready" of the same activation: confirm, keep the numbering.
                self._control("assign", sim_id=None, sim_name="", shared=False, dirty=False,
                              accepted=True, seq=self.seq)
                return
            # A new activation: the mod starts over, so does the recording.
            self.epoch = epoch
            self.streaming = True
            self.index = 0
            self.seq = 0
            self.started = time.monotonic()
            self._control("hello", save=self.save, req=False, version="replay")
            self._control("assign", sim_id=None, sim_name="", shared=False, dirty=False, accepted=True, seq=0)
            self.log("Mod is ready: playing %d batches (speed %g)." % (len(self.recording.batches), self.speed))
        elif kind == "unready":
            self.streaming = False
            self.log("Mod is not ready any more (%s), playback stopped." % message.get("reason", ""))
        elif kind == "ping":
            self._control("pong", id=message.get("id"))


def _read_first_frame(sock, timeout=10.0):
    sock.settimeout(timeout)
    reader = proto.FrameReader()
    try:
        while True:
            data = sock.recv(65536)
            if not data:
                return None, b""
            frames = reader.feed(data)
            if frames:
                return frames[0]
    except (OSError, proto.ProtoError):
        return None, b""


def parse_args(argv):
    """-> argparse namespace with port and token resolved (config file
    first, --port/--token override it)."""
    parser = argparse.ArgumentParser(
        description="Plays an Sims4Friends recording as the host into a running game.")
    parser.add_argument("--config", help="path of sims4friends.json (port and token)")
    parser.add_argument("--port", type=int, help="IPC port (instead of the one in sims4friends.json)")
    parser.add_argument("--token", help="token (instead of the one in sims4friends.json)")
    parser.add_argument("--record", required=True, help="recording (sims4friends_record-<time>.bin)")
    parser.add_argument("--player", type=int, help="play what this player of the recorded round got: "
                        "the shared stream and what the host sent to it alone (a host's recording)")
    parser.add_argument("--speed", type=float, default=1.0, help="speed factor, e.g. 2 = twice as fast")
    parser.add_argument("--any-save", action="store_true",
                        help="play even if another save or another lot is loaded")
    parser.add_argument("--log", help="log to this file as well")
    args = parser.parse_args(argv)
    port, token = None, None
    if args.config:
        try:
            port, token = proto.read_mod_config(args.config)
        except Exception as exc:
            parser.error("%s is unreadable: %s" % (args.config, exc))
    if args.port is not None:
        port = args.port
    if args.token is not None:
        token = args.token
    if port is None or token is None:
        parser.error("port and token missing: give --config or --port and --token")
    if not 0 < port < 65536:
        parser.error("invalid port %d" % port)
    if not args.speed > 0:
        parser.error("--speed must be greater than 0")
    args.port, args.token = port, token
    return args


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    log = Log(args.log)
    try:
        recording = record.read(args.record, args.player)
    except (OSError, record.RecordError, proto.ProtoError) as exc:
        log("Recording unreadable: %s" % exc)
        return 2
    log("Recording: %d batches, %s" % (len(recording.batches), json.dumps(recording.meta, ensure_ascii=False)))
    if recording.truncated:
        log("Note: the end of the recording is cut off; everything before it is played.")
    try:
        host = ReplayHost(recording, args.token, args.port, args.speed, log, args.any_save)
    except OSError as exc:
        log("Port %d is in use (is the launcher still running?): %s" % (args.port, exc))
        return 2
    try:
        return host.run()
    except KeyboardInterrupt:
        log("Stopped.")
        return 1


if __name__ == "__main__":
    sys.exit(main())
