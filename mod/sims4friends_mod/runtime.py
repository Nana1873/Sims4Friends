"""Role logic. Everything here runs on the game thread (tick hook and the
other hooks); the link thread only feeds `link.inbound`.

Roles (from the launcher's Session message):
  idle   - all hooks pass through untouched
  host   - capture the game's client-bound messages and stream them to the
           ready players (and to sims4friends_record-*.bin while recording);
           run their commands; keep the game paused while the launcher of a
           locked lobby still expects players (Session.expected)
  client - after the world is loaded: freeze and mute the local simulation,
           play the host's stream into the local client, forward commands
"""
import base64
import collections
import contextlib
import os
import queue
import time

from . import gamehooks
from . import lang
from . import log
from . import native
from . import pbwire
from . import photos
from . import proto
from . import record
from . import rules
from . import scripts
from . import testchannel
from . import windows
from . import wire
from .lang import Text

DRAIN_MAX_ITEMS = 2000
STATUS_INTERVAL = 30.0  # seconds between two lines about the state in the log
DRAIN_BUDGET = 0.010        # seconds of inbound handling per tick
INJECT_MAX = 1000           # host messages played into the client per tick
INJECT_BUDGET = 0.008
LIVE_DRAG_BUILD_BUY = 2     # LiveDragLocation.BUILD_BUY: the drag ended in the world
INBOX_MAX_MESSAGES = 200000
STALL_WARN = 2.0            # seconds without a game tick in a world: the game stood still
SLOW_TICK = 0.5             # seconds the mod itself may take in one tick before it is logged
# Operations of the own game that its client needs to end the loading screen
# (SEEN IN THE GAME 16.12.: with all of them held back it stayed up):
# HEARTBEAT, SET_GAME_TIME, FOCUS_CAMERA. Everything else of the own world is
# held back while the host's world comes in.
EARLY_PASS_OPS = frozenset((523, 86, 186))
# The loading screen of a player who travels along (ClientCtl.loading), in this
# order; None before and after it.
LOAD_WAITING = "waiting"    # for the host's world: what comes stays in the inbox, the own world's changes are held
LOAD_SHOWN = "shown"        # the host's world is in, the screen is about to go; the own changes are still held
# What the own game says about its household after the host's world was put in
# (it makes that only when the sims hit their marks): panels and badges, no
# object, place or route. Shown, so that inventory, relationships, traits,
# buffs and aspirations are there as before; SEEN IN THE GAME 16.12.:
# inventory 172, voice 181, plumbbob 211, relationships 121, traits 88,
# milestones 283, goals 138/146, aspirations 137/1266, buffs 133, whims 99,
# hovertips 277, phone badge 1215, ui metadata 57 (heartbeat 523 went
# through already).
LATE_SHOW_OPS = frozenset((172, 181, 211, 121, 88, 283, 138, 146, 137, 1266, 133, 99, 277, 1215, 57))
# Of these the host's world brings its own (gamehooks._send_panels): the own game
# stood still during the round, what it says about them is from before.
HOST_PANEL_OPS = frozenset((172, 121, 88, 133, 99, 137, 138, 1266, 283))
OBJECT_CREATE, OBJECT_DELETE = pbwire.OBJECT_CREATE, pbwire.OBJECT_DELETE
OP_RESET = 80                # of an object; every move in a buy mode ends with one
STOCK_PART = 1024 * 1024     # so much saved data in one "stock" message (a frame holds 8 MB)
MAX_STOCK_DATA = 48 * 1024   # saved data (base64) of one object a player may send; a command holds 64 kB
COPY_WAIT = 120             # seconds a player's loading screen waits for the host's world after a travel
BEHIND_WARN = 2.0           # seconds a player may be behind or hear nothing from the host
SLOW_PING = 500             # milliseconds of a round trip that are logged as a warning
# Commands the game's UI sends all the time (seen on 15.12. in 30 minutes: 5500
# route updates, 3300 camera updates, 2000 hovers): logged once each, then only counted.
ROUTINE_PREFIXES = ("animation.", "update.camera", "interactions.has_choices", "ui.create_hovertip",
                    "lighting.", "ui.check_for_phone_notification")
SLOW_COMMAND = 200          # milliseconds the host may need for a player's command before it is logged
INBOX_MAX_BYTES = 128 * 1024 * 1024
PENDING_NOTICES = 8
MAX_OPEN_WINDOWS = 500      # notifications with buttons are never reported as closed
MOD_STATE_POLL = 5.0        # seconds between checks whether the ModState changed
SESSION_GRACE = 1.0         # seconds the first ModState waits for the launcher's Session


class Runtime(object):
    # For the budgets of a few milliseconds. VERIFIED: time.monotonic moves in steps of 15.6 ms on Windows
    # (Python 3.7); with it a budget was used up now and then after the first message.
    budget_clock = staticmethod(time.perf_counter)

    def __init__(self, link, hooks=gamehooks, version="?", clock=time.monotonic, base_dir=None):
        self.link = link
        self.hooks = hooks
        self.version = version
        self.clock = clock
        self.base_dir = base_dir     # mod folder (sims4friends_record.bin goes there)
        self.recorder = None         # record.Recorder while sims4friends.record is on
        self.record_wanted = False   # on: every world the host loads gets its own recording
        self._mod_state = None       # last ModState the launcher accepted, as a tuple
        self.scripts = scripts.Check()
        self._mod_state_due = 0.0
        self._mod_state_hold = None  # link is up, Session not seen yet: no ModState before this time
        self.loader = native.Loader()   # None once tried, or a world was loaded in another way
        self.loading = None          # what came of it (ModState.loading)
        self.compare = None          # testchannel: the comparison with the players a test tool waits for
        self.events = None           # testchannel: (kinds, until) while a test tool has events sent (tell)
        self.role = proto.ROLE_IDLE
        self.session = None
        self.link_up = False
        self.world_ready = False
        self.world_left_at = None   # time.time() of the last world loss, for the load time in the log
        self.left_world = False     # the shared world was left without travelling (main menu), ModState.left_world
        self.world_ready_at = None
        self.zone_id = None
        self.world_ran = False       # local clock seen running since the world was loaded
        self.local_only = 0          # >0 while the mod itself sends to the local client
        self.host = HostCtl(self)
        self.client = ClientCtl(self)
        self.photos = photos.Photos()
        self.throttle = log.Throttle(10.0)
        self._status_due = 0.0
        self._notices = collections.deque(maxlen=PENDING_NOTICES)
        self._pings = {}
        self._ping_id = 0
        self._console = None
        self._auto_pings = {}        # id -> (peer, sent): the regular pings for the log
        self._last_tick = None
        self._ping_due = None
        self._saving_since = None    # clock() since when the game saves
        self.stats = collections.Counter()

    # ------------------------------------------------------------ wiring

    def attach(self):
        """Registers the handlers that are needed in every role."""
        self.hooks.set_handler("tick", self.on_tick)
        self.hooks.set_handler("world_ready", self.on_world_ready)
        self.hooks.set_handler("world_lost", self._world_lost)
        self._apply_role_handlers()

    def _apply_role_handlers(self):
        # In the idle role the send/command wrappers find no handler and go
        # straight to the game's original function.
        active = self.role != proto.ROLE_IDLE
        self.hooks.set_handler("send", self.on_send if active else None)
        self.hooks.set_handler("parse_args", self.on_parse_args if active else None)
        self.hooks.set_handler("tracing", (lambda: self.world_ready) if active else None)   # not while loading
        self.hooks.set_handler("players_sims", self.host.players_sims if self.role == proto.ROLE_HOST else None)
        self.hooks.set_handler("drag_holders", self.host.drag_holders if self.role == proto.ROLE_HOST else None)
        self.hooks.set_handler("drop", self.client.on_drop if self.role == proto.ROLE_CLIENT else None)
        client = self.role == proto.ROLE_CLIENT
        self.hooks.set_handler("buy", self.client.on_buy if client else
                               self.host.on_buy_call if self.role == proto.ROLE_HOST else None)
        self.hooks.set_handler("spin_up_wait", self.client.spin_up_wait if client else None)
        self.hooks.set_handler("copy_begin", self.client.copy_begin if client else None)
        self.hooks.set_handler("copy_wait", self.client.copy_wait if client else None)
        self.hooks.set_handler("copy_apply", self.client.copy_apply if client else None)
        if active and self.world_ready:
            self.hooks.install_world_hooks()

    def controller(self):
        if self.role == proto.ROLE_HOST:
            return self.host
        if self.role == proto.ROLE_CLIENT:
            return self.client
        return None

    def my_id(self):
        return self.session.peer_id if self.session is not None else 0

    def my_name(self):
        return self.session.peer_name(self.my_id()) if self.session is not None else "?"

    # ------------------------------------------------------------ hooks

    def on_tick(self):
        began = self.clock()
        if self.world_ready and self._last_tick is not None and began - self._last_tick > STALL_WARN:
            log.warn("The game stood still for %.1f s (no tick in the world)" % (began - self._last_tick))
        self._last_tick = began
        try:
            self._tick()
        finally:
            took = self.clock() - began
            if took > SLOW_TICK and self.throttle.ok("slow_tick"):
                log.warn("The mod took %.2f s in one tick" % took)

    def _watch_saving(self):
        """Saving stops the simulation: logged with its length, in every role."""
        saving = self.hooks.is_saving()
        if saving and self._saving_since is None:
            self._saving_since = self.clock()
            log.info("The game is saving (the simulation stands still meanwhile)")
            if self.role == proto.ROLE_HOST:
                # Sent before the standstill: the players do not take the silence for a fault.
                self.send_control(proto.BROADCAST_PEER, "saving")
        elif not saving and self._saving_since is not None:
            took = self.clock() - self._saving_since
            self._saving_since = None
            (log.warn if took > STALL_WARN else log.info)("Saving done after %.1f s" % took)

    def _tick(self):
        self._watch_saving()
        self.hooks.ensure_command_hook()
        self.drain()
        self._watch_zone()
        self._load_household()
        if self.world_ready and not self.world_ran and not self.client.active and self.hooks.clock_running():
            # Remembered in every role: a player whose own simulation ran
            # (alone, or between two activations) no longer has the loaded state.
            self.world_ran = True
        ctl = self.controller()
        if ctl is not None:
            ctl.tick()
        if self.compare is not None:
            testchannel.tick(self)
        if ctl is not None and self.clock() >= self._status_due:
            self._status_due = self.clock() + STATUS_INTERVAL
            log.info("State: " + " | ".join(lang.english(line).strip() for line in self.status_lines()[2:-1]))
        if self._ping_due is None:
            self._ping_due = self.clock() + STATUS_INTERVAL
        elif ctl is not None and self.clock() >= self._ping_due:
            self._ping_due = self.clock() + STATUS_INTERVAL
            self._auto_ping()
        if self.link_up and self.clock() >= self._mod_state_due:
            self._send_mod_state()

    def _load_household(self):
        """In the main menu, if the launcher asked for it: once per start of the game."""
        if self.loader is None or self.session is None or not self.session.resume:
            return
        if self.world_ready or self.hooks.zone_info() is not None:
            self._drop_loader()      # the player was faster
            return
        done = self.loader.step(self.clock())
        if done is not None:
            self.loader = None
            self.loading = done
            self._mod_state_due = 0.0

    def _drop_loader(self):
        if self.loader is not None:
            self.loader.close()
            self.loader = None

    def on_world_ready(self, zone=None):
        info = self.hooks.zone_info()
        zone_id = info["id"] if info else None
        if self.world_ready and zone_id == self.zone_id:
            return   # the game may run this more than once per zone
        self.zone_id = zone_id
        self.world_ready = True
        self.left_world = False
        self._drop_loader()
        self.world_ran = False
        self.host.skipped.clear()    # sims4friends.go holds until here, in every role
        loaded = ""
        if self.world_left_at is not None:
            loaded = ", %.1f s after leaving the last world" % (time.time() - self.world_left_at)
        self.world_ready_at = time.time()
        self._last_tick = None           # the loading screen is no standstill
        log.info("World ready (zone %s), role %s%s" % (self.zone_id, self.role, loaded))
        if self.role != proto.ROLE_IDLE:
            self.hooks.install_world_hooks()
            self._scan_commands()
        ctl = self.controller()
        if ctl is not None:
            ctl.on_world_ready()     # a client announces "ready" to the host first ...
        while self._notices:
            self.notify(self._notices.popleft())
        self._send_mod_state()       # ... then its launcher learns it is in the world

    def _scan_commands(self):
        # Only with a session (the idle role must not cost anything), and
        # then right away rather than on the first click: one pass over all
        # objects of the game takes a moment. In the menu the game's frozen
        # objects can be frozen again afterwards, with a world they cannot.
        try:
            self.hooks.scan_commands(refreeze=not self.world_ready and self.hooks.zone_info() is None)
            info = self.hooks.last_scan_info
            log.info("%d game commands found (new %d, functions %s, frozen %s, thawed %s)" % (
                info["known"], info["new"], info["functions"], info["frozen"], info["thawed"]))
        except Exception:
            log.exception("Command table could not be built")

    def on_send(self, session_id, msg_id, data):
        if self.local_only:
            return True
        ctl = self.controller()
        if ctl is None:
            return True
        if self.world_ready and not self._zone_alive():
            # Leaving the zone is noticed here and now, not on the next tick:
            # the game sends its final messages before another tick happens.
            self._world_lost()
        return ctl.on_send(session_id, msg_id, data)

    def on_parse_args(self, spec, args, account):
        if self.role == proto.ROLE_HOST:
            return self.host.on_own_command(spec, args)
        if self.role != proto.ROLE_CLIENT:
            return None
        return self.client.on_local_command(spec, args, account)

    # ------------------------------------------------------------ inbound

    def drain(self):
        """Handles what the launcher sent (also from inside a loading screen)."""
        deadline = self.budget_clock() + DRAIN_BUDGET
        inbound = self.link.inbound
        for _ in range(DRAIN_MAX_ITEMS):
            try:
                item = inbound.get_nowait()
            except queue.Empty:
                return
            try:
                self._handle(item)
            except Exception:
                log.exception("Error while handling a message from the launcher")
            if self.budget_clock() > deadline:
                return

    def _handle(self, item):
        what = item[0]
        if what == "frame":
            self._handle_frame(item[1], item[2])
        elif what == "up":
            # The launcher accepted the ModHello and sends its Session next.
            # on_tick tells it what the game knows once that is handled: a
            # client in a loaded world announces "ready" to the host first.
            self.link_up = True
            self._mod_state = None
            self._mod_state_hold = self._mod_state_due = self.clock() + SESSION_GRACE
        elif what == "down":
            self.link_up = False
            self._mod_state = None
            if self.role != proto.ROLE_IDLE:
                self.notify("Connection to the Sims4Friends launcher lost. Multiplayer is on hold.")
            self._set_session(None)

    def _handle_frame(self, kind, payload):
        if kind == proto.KIND_GAME:
            peer, channel, data = proto.parse_game(payload)
            self._handle_game(peer, channel, data)
        elif kind == proto.KIND_SESSION:
            self._set_session(proto.parse_session(payload))
            if self._mod_state_hold is not None:
                self._mod_state_hold = None
                self._mod_state_due = self.clock()      # sent at the end of this tick
        elif kind == proto.KIND_PEER_EVENT:
            change, peer = proto.parse_peer_event(payload)
            self._peer_event(change, peer)
        elif kind == proto.KIND_NOTICE:
            self.notify(lang.Received(proto.parse_notice(payload)))
        elif kind == proto.KIND_TEST:
            testchannel.on_request(self, payload)
        # unknown kinds are skipped

    def _handle_game(self, peer, channel, data):
        """Checks source and role for every channel before acting on a frame."""
        self.stats["game_in"] += 1
        if channel == proto.CH_STREAM:
            if self.role == proto.ROLE_CLIENT and peer == proto.HOST_PEER:
                self.client.on_stream(data)
                return
        elif channel == proto.CH_COMMAND:
            if self.role == proto.ROLE_HOST and peer != proto.HOST_PEER:
                self.host.on_command(peer, data)
                return
        elif channel == proto.CH_CONTROL:
            if self.role == proto.ROLE_HOST and peer != proto.HOST_PEER:
                self.host.on_control(peer, wire.decode_control(data))
                return
            if self.role == proto.ROLE_CLIENT and peer == proto.HOST_PEER:
                self.client.on_control(wire.decode_control(data))
                return
        elif channel == proto.CH_CHAT:
            if self.role != proto.ROLE_IDLE and peer != self.my_id():
                self.notify(lang.Plain("%s: %s" % (self.session.peer_name(peer), wire.decode_chat(data))))
                return
        self.stats["game_rejected"] += 1
        if self.throttle.ok(("reject", channel)):
            log.warn("Game frame dropped: channel %d from player %d in role %s" % (channel, peer, self.role))

    def _set_session(self, session):
        old_role = self.role
        new_role = session.role if session is not None else proto.ROLE_IDLE
        if new_role != old_role:
            old = self.controller()
            if old is not None:
                old.deactivate(lang.wire("role change"))
            log.info("Role: %s -> %s" % (old_role, new_role))
        if session is not None and new_role == proto.ROLE_IDLE:
            self.photos.shared.clear()      # the round is over, not just the launcher gone for a moment
        if session is not None and new_role != proto.ROLE_CLIENT:
            self.client.forget_shown(lang.wire("role change"))
        self.session = session
        self.role = new_role
        self._apply_role_handlers()
        if new_role != old_role and new_role != proto.ROLE_IDLE \
                and (self.world_ready or self.hooks.zone_info() is None):
            self._scan_commands()    # while a zone is loading: on_world_ready does it
        ctl = self.controller()
        if ctl is not None:
            ctl.on_session(session, new_role != old_role)

    def _peer_event(self, change, peer):
        if self.session is not None:
            peers = [p for p in self.session.peers if p.id != peer.id]
            if change == "joined":
                peers.append(peer)
            self.session.peers = peers
        if self.role == proto.ROLE_HOST:
            self.host.on_session(self.session, False)

    def _zone_alive(self):
        info = self.hooks.zone_info()
        return info is not None and not info["shutting_down"] and info["id"] == self.zone_id

    def _watch_zone(self):
        # Fallback for the teardown hook and the check in on_send.
        if self.world_ready and not self._zone_alive():
            self._world_lost()

    def _world_lost(self, zone=None):
        """Also the teardown hook: the zone is about to be left (travel, main menu, quit)."""
        if not self.world_ready:
            return
        self.world_ready = False
        self.world_left_at = time.time()
        log.info("World left (zone %s)" % (self.zone_id,))
        self.client.forget_shown(lang.wire("left the world"))    # in every role: the client is built anew
        ctl = self.controller()
        if ctl is not None:
            ctl.on_world_lost()
        self._send_mod_state()

    # ------------------------------------------------------------ mod state

    def mod_state(self):
        """(in_world, slot_name, packs, loading, failed_mods, left_world, travelling) as the launcher gets it
        in ModState."""
        slot = ""
        if self.world_ready:
            slot = self.hooks.save_info().get("slot_name") or ""
        ctl = self.controller()
        travelling = not self.world_ready and ctl is not None and ctl.on_the_way()
        return (self.world_ready, slot, self.hooks.running_packs(), self.loading, self.scripts.failed(),
                self.left_world and not self.world_ready, travelling)

    def _send_mod_state(self):
        """Sends ModState if it differs from the last one the launcher got.
        A failed send is repeated with the next check."""
        if self._mod_state_hold is not None:
            if self.clock() < self._mod_state_hold:
                return
            self._mod_state_hold = None
        self._mod_state_due = self.clock() + MOD_STATE_POLL
        if not self.link_up:
            return
        state = self.mod_state()
        if state == self._mod_state:
            return
        if self.link.send(proto.mod_state_frame(*state)):
            self._mod_state = state
            log.info("State to the launcher: in the world = %s, save = %r, packs = %s" % (
                "yes" if state[0] else "no", state[1],
                "unknown" if state[2] is None else (",".join(state[2]) or "none")))

    # ------------------------------------------------------------ services

    def send(self, peer, channel, data):
        ok = self.link.send_game(peer, channel, data)
        self.stats["game_out" if ok else "game_out_failed"] += 1
        return ok

    def send_control(self, peer, kind, **fields):
        return self.send(peer, proto.CH_CONTROL, wire.encode_control(kind, **fields))

    def send_photo(self, peer, number, data):
        return self.send_control(peer, "photo", id=number, jpeg=base64.b64encode(data).decode("ascii"))

    def take_photo(self, message, name):
        """The picture of a photo arrived from `name` -> (number, picture), None if it is none."""
        number = message.get("id")
        try:
            data = base64.b64decode(message.get("jpeg") or "", validate=True)
            kept = self.photos.receive(number, data)
        except (photos.PhotoError, TypeError, ValueError) as exc:
            log.warn("Photo of %s refused: %s" % (name, exc))
            return None
        log.info("Photo of %s: picture %d with %d bytes%s" % (
            name, number, len(data), "" if kept else ", cannot be shown here"))
        return number, data

    def notify(self, template, *args):
        """A notice for the local player: an English template with its values,
        or a lang.Text. The log gets it in English, the player in its
        language; without a world it waits for one."""
        text = template if isinstance(template, Text) else Text(template, *args)
        log.info("Notice: %s" % text.english())
        if not self.world_ready:
            self._notices.append(text)
            return False
        shown = text.local()
        self.local_only += 1
        try:
            self.hooks.show_notification(shown)
            return True
        except Exception:
            if self.throttle.ok("notify"):
                log.exception("Notification could not be shown")
            self.hooks.console_output("[Sims4Friends] " + shown)
            return False
        finally:
            self.local_only -= 1

    def console(self, connection, template, *args):
        """An answer in the cheat console, in the player's language (like notify)."""
        text = template if isinstance(template, Text) else Text(template, *args)
        self.hooks.console_output(text.local(), connection)

    # ------------------------------------------------------------ console commands

    def console_commands(self):
        return {
            "sims4friends.status": self.cmd_status,
            "sims4friends.say": self.cmd_say,
            "sims4friends.ping": self.cmd_ping,
            "sims4friends.go": self.cmd_go,
            "sims4friends.record": self.cmd_record,
            "sims4friends.window": self.cmd_window,
            "sims4friends.items": self.cmd_items,
            "sims4friends.gamelog": self.cmd_gamelog,
        }

    def status_lines(self):
        """lang.Texts: in the player's language for the console, in English for the log."""
        roles = {"idle": Text("no session"), "host": Text("host"), "client": Text("player")}
        lines = [Text("Sims4Friends mod %s", self.version),
                 Text("Launcher: %s", self._connected()),
                 Text("Role: %s", roles[self.role]),
                 Text("World ready: %s", yes_no(self.world_ready))]
        if self.session is not None:
            lines.append(Text("Players: %s", lang.Joined(", ", [
                Text("%s (%d) [me]", p.name, p.id) if p.id == self.my_id() else "%s (%d)" % (p.name, p.id)
                for p in self.session.peers])))
        ctl = self.controller()
        if ctl is not None:
            lines.extend(ctl.status_lines())
        if self.recorder is not None:
            lines.append(Text("Recording: running, %d packets, %d KB -> %s",
                              self.recorder.batches, self.recorder.size // 1024, self.recorder.path))
        if self.stats["routine_commands"]:
            lines.append(Text("Routine commands (only counted): %d", self.stats["routine_commands"]))
        errors = self.hooks.state()["errors"]
        if errors:
            lines.append(Text("Hook errors: %s", ", ".join("%s=%d" % kv for kv in sorted(errors.items()))))
        lines.append(Text("Log: %s", log.path() or Text("(memory only)")))
        return lines

    def _connected(self):
        return Text("connected") if self.link_up else Text("not connected")

    def cmd_status(self, args, connection):
        self.hooks.console_output("\n".join(lang.local(line) for line in self.status_lines()), connection)

    def cmd_say(self, args, connection):
        text = " ".join(str(a) for a in args).strip()
        if not text:
            self.console(connection, "Usage: sims4friends.say <text>")
            return
        if self.role == proto.ROLE_IDLE:
            self.console(connection, "No multiplayer session active.")
            return
        if self.send(proto.BROADCAST_PEER, proto.CH_CHAT, wire.encode_chat(text)):
            self.notify(lang.Plain("%s: %s" % (self.my_name(), text)))
        else:
            self.console(connection, "The message could not be sent.")

    def cmd_ping(self, args, connection):
        if self.role == proto.ROLE_IDLE:
            self.console(connection, "No multiplayer session active. Launcher: %s.", self._connected())
            return
        self._console = connection
        self._ping_id += 1
        self._pings = {self._ping_id: self.clock()}
        if self.role == proto.ROLE_CLIENT:
            targets = [proto.HOST_PEER]
        else:
            targets = sorted(self.host.peers)
        if not targets:
            self.console(connection, "No players connected.")
            return
        for peer in targets:
            self.send_control(peer, "ping", id=self._ping_id)
        self.console(connection, "Ping sent to %d players ...", len(targets))

    def _auto_ping(self):
        """A ping to everybody with every status line: the round trip goes to
        the log, and who does not answer within one interval is named."""
        for ping_id, (peer, sent) in sorted(self._auto_pings.items()):
            log.warn("No answer from %s to the ping %.0f s ago" % (self._peer_label(peer), self.clock() - sent))
        self._auto_pings.clear()
        if not self.link_up:
            return
        if self.role == proto.ROLE_CLIENT:
            targets = [proto.HOST_PEER] if self.client.active else []
        else:
            targets = sorted(i for i, p in self.host.peers.items() if p.ready)
        for peer in targets:
            self._ping_id += 1
            ping_id = "auto-%d" % self._ping_id
            self._auto_pings[ping_id] = (peer, self.clock())
            self.send_control(peer, "ping", id=ping_id)

    def _peer_label(self, peer):
        if self.session is not None and self.session.peer_name(peer):
            return self.session.peer_name(peer)
        return "Host" if peer == proto.HOST_PEER and self.role == proto.ROLE_CLIENT else str(peer)

    def on_pong(self, peer, message):
        auto = self._auto_pings.pop(message.get("id"), None)
        if auto is not None:
            millis = int((self.clock() - auto[1]) * 1000)
            (log.warn if millis > SLOW_PING else log.info)("Ping to %s: %d ms" % (self._peer_label(peer), millis))
            return
        started = self._pings.get(message.get("id"))
        if started is None:
            return
        millis = int((self.clock() - started) * 1000)
        text = Text("Pong from %s: %d ms", self.session.peer_name(peer) if self.session else peer, millis)
        log.info(text.english())
        self.console(self._console, text)

    def cmd_go(self, args, connection):
        if self.role != proto.ROLE_HOST:
            self.console(connection, "Only the host can stop waiting.")
            return
        skipped = self.host.stop_waiting()
        self.console(connection, "No longer waiting for: %s", ", ".join(skipped) if skipped else Text("nobody"))

    def cmd_window(self, args, connection):
        """Diagnosis: opens a question and a notification for a player's sim."""
        sim_id, name = self._player_named(args, connection)
        if sim_id is not None:
            self.hooks.open_test_window(sim_id, Text("Test window for %s", name).local())
            self.console(connection, "Test window opened for: %s", name)

    def cmd_gamelog(self, args, connection):
        """Diagnosis: the game's own warnings and errors into our log (on|off)."""
        what = str(args[0]).lower() if args else ""
        if what not in ("on", "off"):
            self.console(connection, "Usage: sims4friends.gamelog on|off")
            return
        count, seen = self.hooks.set_game_log(what == "on")
        if what == "off":
            for (group, text), times in sorted(seen.items(), key=lambda item: -item[1]):
                if times > self.hooks.GAME_LOG_REPEATS:
                    log.info("Game messages: %d x [%s] %s" % (times, group, text))
            log.info("Game messages off: %d in all, %d different" % (sum(seen.values()), len(seen)))
        else:
            log.info("Game messages on (%d functions)" % count)
        self.console(connection, "Game warnings in the log: %s", Text("on") if what == "on" else Text("off"))

    def cmd_items(self, args, connection):
        """Diagnosis: logs what a player's sim carries."""
        sim_id, name = self._player_named(args, connection)
        if sim_id is not None:
            for line in self.hooks.describe_items(sim_id):
                log.info("Inventory %s: %s" % (name, line))
            self.console(connection, "The inventory of %s is in the log.", name)

    def _player_named(self, args, connection):
        """-> (sim id, player name) for a command's optional player name; (None, "") after saying why not."""
        if self.role != proto.ROLE_HOST or not self.world_ready:
            self.console(connection, "That only works at the host in a loaded world.")
            return None, ""
        wanted = " ".join(str(a) for a in args).strip().lower()
        sim_id, name = self.hooks.active_sim_id(), self.my_name()
        for peer in self.host.peers.values():
            if wanted and peer.name.lower() == wanted and peer.ready:
                sim_id, name = peer.identity.sim_id, peer.name
                break
        else:
            if wanted and wanted != name.lower():
                self.console(connection, "There is no such player, or they are not ready: %s", wanted)
                return None, ""
        return sim_id, name

    # ------------------------------------------------------------ recording

    def cmd_record(self, args, connection):
        what = str(args[0]).lower() if args else ""
        if what == "on":
            text = self.start_recording()
            if self.recorder is not None:
                self.record_wanted = True
        elif what == "off":
            self.record_wanted = False
            if self.role == proto.ROLE_HOST:
                self.host.flush()    # what this tick queued so far belongs in the recording
            text = self.stop_recording()
        else:
            text = Text("Usage: sims4friends.record on|off")
        self.console(connection, text)

    def start_recording(self):
        """Starts recording the host stream; returns the answer (a lang.Text)."""
        if self.role != proto.ROLE_HOST:
            return Text("Recording only works at the host (start the launcher with \"sims4friends host\").")
        if not self.world_ready:
            return Text("Please load a save first, then start the recording.")
        if self.recorder is not None:
            return Text("The recording is already running: %s", self.recorder.path)
        try:
            self.recorder = record.start(self.base_dir, {"mod_version": self.version,
                                                     "save": self.hooks.save_info()}, self.clock)
        except Exception as exc:
            log.exception("Recording could not be started")
            return Text("The recording could not be started: %s", str(exc))
        log.info("Recording started: %s" % self.recorder.path)
        return Text("Recording is running: %s (it goes on after travelling; stop it with sims4friends.record off)",
                    self.recorder.path)

    def stop_recording(self, why=""):
        """Ends a running recording; returns the answer (a lang.Text). why: English (lang.wire)."""
        recorder, self.recorder = self.recorder, None
        if recorder is None:
            return Text("No recording is running.")
        recorder.close()
        if why:
            text = Text("Recording ended (%s): %d packets, %d KB in %s", lang.Received(why), recorder.batches,
                        recorder.size // 1024, recorder.path)
        else:
            text = Text("Recording ended: %d packets, %d KB in %s", recorder.batches, recorder.size // 1024,
                        recorder.path)
        log.info(text.english())
        return text


# ====================================================================== host

class HostPeer(object):
    def __init__(self, peer_id, name):
        self.id = peer_id
        self.name = name
        self.ready = False
        self.seq = 0
        self.epoch = None            # the client's activation this stream belongs to
        self.hello = None
        self.identity = gamehooks.PeerIdentity()
        self.told_drag = False         # its game was told last that it drags something
        self.gap_reported = False
        self.hold_told = False
        self.travelling = False        # told to travel with the host, not ready on the new lot yet


class OpenWindow(object):
    """A dialog the game waits for an answer to."""
    __slots__ = ("players", "kind", "msg_id", "data", "sale")

    def __init__(self, players, kind, msg_id, data):
        self.players = set(players)
        self.kind = kind
        self.msg_id = msg_id         # the message that opens it, to show it to somebody else
        self.data = bytes(data)
        self.sale = False            # "sell this?" while dragging: means nothing to another player


class HostCtl(object):
    def __init__(self, runtime):
        self.rt = runtime
        self.peers = {}
        self.pending = []            # (target peer id or None, msg_id, data) in send order
        self.pending_bytes = 0
        self.remote_peer = None      # player whose command is running right now
        self.wait_pause = None
        self.wait_told = None        # ids the host player was last told about
        self.names = {}              # id -> name of everybody seen; lost players are not in Session.peers
        self.sims = {}               # player -> sim it plays or played last
        self.skipped = {}            # id -> name (None = unknown) not waited for any more (sims4friends.go)
        self.touched = False         # the world changed since it was loaded (besides the clock)
        self.diag_left = 3000
        self.diag_ops = {}
        self.open_windows = collections.OrderedDict()    # dialog id -> OpenWindow
        self.only_for = None           # peer number (also the host's) that alone gets what is sent right now
        self.stock_now = {}            # changes of the household inventory this tick: object id -> went in
        self.made_now = set()          # objects the host's world made / removed this tick (players get copies)
        self.gone_now = set()
        self.drags = {}                # id of an object being dragged -> player
        self.remote_command = None     # the command running for remote_peer
        self.last_used = {}          # sim id -> player who gave it an order last
        self.own_sim = None          # the host player's sim while a remote command runs
        self.host_sim = None         # the host player's sim when the travel started, made active again on arrival
        self.travel = None           # zone the host's game travels to, until it is loaded
        self.own_menu_asked = None   # clock() of the host player's own click for a menu

    @property
    def dirty(self):
        """True once a player who becomes ready now no longer gets everything:
        the simulation ran, a remote command was executed, or the game sent
        out something that changes the world."""
        return self.touched or self.rt.world_ran

    def _diag(self, data):
        """Counts the operation types of the first view updates of a world and
        logs them twice: what the game sends by itself is what "changed"
        has to be told apart from."""
        self.diag_left -= 1
        for op_type in self.rt.hooks.op_types(data):
            self.diag_ops[op_type] = self.diag_ops.get(op_type, 0) + 1
        if self.diag_left in (0, 2700):
            log.info("Diagnosis: op types of the first %d world messages: %s" % (
                3000 - self.diag_left, sorted(self.diag_ops.items())))

    def _touch(self, why):
        if not self.touched:
            self.touched = True
            log.info("Host: world changed since loading (%s) - whoever gets ready only now "
                     "is not in step" % why)

    # ---------------- session / peers

    def on_session(self, session, role_changed):
        wanted = {}
        if session is not None:
            for peer in session.peers:
                self.names[peer.id] = peer.name
                if peer.id != session.peer_id and peer.id != proto.HOST_PEER:
                    wanted[peer.id] = peer.name
        for peer_id in list(self.peers):
            if peer_id not in wanted:
                gone = self.peers[peer_id]
                self._player_away(gone)
                del self.peers[peer_id]
                log.info("Host: player %s (%d) is gone" % (gone.name, peer_id))
        for peer_id, name in wanted.items():
            peer = self.peers.get(peer_id)
            if peer is None:
                self.peers[peer_id] = HostPeer(peer_id, name)
                log.info("Host: player %s (%d) is new" % (name, peer_id))
                if self.rt.world_ready:
                    self._send_hello(peer_id, True)
            else:
                peer.name = name
        self._settle_windows()
        self._update_wait()

    def on_the_way(self):
        """The own game travels to a new lot (the lobby shows it as playing)."""
        return self.travel is not None

    def on_world_ready(self):
        if not any(peer.travelling for peer in self.peers.values()):
            self.sims.clear()        # who travelled along keeps its sim if it came too
        self.travel = None
        self.touched = False
        self.last_used.clear()
        self._restore_host_sim()
        self.open_windows.clear()
        for peer in self.peers.values():
            peer.ready = False
            peer.hold_told = False
            self._send_hello(peer.id, True)
        self._update_wait()
        if self.rt.record_wanted and self.rt.recorder is None:
            log.info(self.rt.start_recording().english())     # after a travel: the next file

    def _restore_host_sim(self):
        """After a travel the game makes the first travelling sim active, which
        is a player's sim when a player started it. The host keeps its own."""
        wanted, self.host_sim = self.host_sim, None
        if wanted is None:
            return
        now = self.rt.hooks.active_sim_id()
        if now == wanted:
            return
        if wanted not in self.rt.hooks.sims_here():
            log.info("Host: own Sim %s did not travel along, stays with %s" % (wanted, now))
            return
        done = self.rt.hooks.set_host_active_sim(wanted)
        log.info("Host: own Sim after the travel %s (the game had chosen %s)" % (
            "again " + str(wanted) if done else "%s cannot be set" % wanted, now))

    def on_world_lost(self):
        # Without a travel of the host the round's world is gone for good (main
        # menu): its launcher has everybody load anew (user, 17.12.).
        self.rt.left_world = self.travel is None
        # Travel, main menu, quit. Nothing of the teardown is streamed, and
        # every player is told: without this they would stay frozen and
        # muted, with their commands silently dropped. Players who travel
        # along already know (_travel) and come back on the new lot.
        self._clear_pending()
        self.open_windows.clear()
        self.drags.clear()
        for peer in self.peers.values():
            peer.identity.drag = None        # the objects went with the world
            peer.ready = False
            if not (self.travel is not None and peer.travelling):
                peer.travelling = False
                self.rt.send_control(peer.id, "host_away")
                log.info("Host: %s gets host_away" % peer.name)
        self._release_wait()
        if self.rt.recorder is not None:
            self.rt.stop_recording(lang.wire("left the world"))     # one recording = one loaded world, the next starts there

    def deactivate(self, reason):
        for peer in self.peers.values():
            if peer.ready:
                self.rt.send_control(peer.id, "bye", reason=reason)
        for peer_id in list(self.peers):
            self._release_drag(peer_id)
        self.peers.clear()
        self._settle_windows(everybody=True)
        self.sims.clear()
        self.open_windows.clear()
        self._clear_pending()
        self._release_wait()
        self.remote_peer = None
        self.rt.record_wanted = False
        if self.rt.recorder is not None:
            self.rt.notify(self.rt.stop_recording(reason))

    def _travel(self, data):
        """The host's game travels: MSG_TRAVEL_SIMS_TO_ZONE goes to its own
        client only. Every ready player's game makes the same travel, and the
        host waits for them on the new lot (waiting_ids)."""
        info = self.rt.hooks.travel_info(data)
        if info is None:
            log.warn("Host: travel unreadable, the players do not travel along")
            return
        zone_id, sim_ids = info
        self.travel = zone_id
        # A player's travel runs as that player: the game would make its sim the host's on arrival.
        self.host_sim = self.own_sim if self.remote_peer is not None else self.rt.hooks.active_sim_id()
        log.info("Host: travel to zone %s with Sims %s, started by %s" % (
            zone_id, list(sim_ids), self.remote_peer.name if self.remote_peer is not None else "host/game"))
        for peer in self.peers.values():
            peer.travelling = peer.ready         # who did not arrive last time is not waited for again
            log.info("Host: %s %s (Sim %s)" % (peer.name, "travels along" if peer.ready else "not ready, stays behind",
                                              peer.identity.sim_id))
            if peer.ready:
                self.rt.send_control(peer.id, "travel", zone=zone_id, sims=list(sim_ids))

    def _send_hello(self, peer_id, request):
        self.rt.send_control(peer_id, "hello", save=self.rt.hooks.save_info(), req=bool(request),
                             version=self.rt.version)

    # ---------------- waiting for players (host stays paused)

    def waiting_ids(self):
        """Players the host keeps the game paused for: what the launcher lists
        in Session.expected of a locked lobby (everybody not in the world yet,
        after a travel until the loading screen is gone) and who travelled
        along and is not ready on the new lot yet (lobby not locked), without
        those who left the round (Session.left: game closed during the trip)
        and those the host player stopped waiting for (sims4friends.go)."""
        session = self.rt.session
        if not self.rt.world_ready:
            return []
        waiting = set(i for i, peer in self.peers.items() if peer.travelling and not peer.ready)
        if session is not None and session.locked:
            waiting.update(session.expected)
        own = session.peer_id if session is not None else proto.HOST_PEER
        left = set(session.left) if session is not None else set()
        return sorted(i for i in waiting if i != own and i not in left and not self._is_skipped(i))

    def _is_skipped(self, peer_id):
        # With the name: after a launcher restart an id can be somebody else.
        return peer_id in self.skipped and self.skipped[peer_id] in (None, self.names.get(peer_id))

    def waiting_for(self):
        session = self.rt.session
        return [self.names.get(i) or (session.peer_name(i) if session is not None else str(i))
                for i in self.waiting_ids()]

    def _update_wait(self):
        waiting = self.waiting_ids()
        if not waiting:
            if self.wait_pause is not None:
                self._release_wait()
                if self.rt.world_ready:
                    self.rt.notify("Nobody is waited for any more. The Sims4Friends pause is lifted.")
            return
        if self.wait_pause is None:
            try:
                self.wait_pause = self.rt.hooks.pause_push("Sims4Friends waits for players")
            except Exception:
                self.wait_pause = None
                if self.rt.throttle.ok("wait_pause"):
                    log.exception("Host: pause could not be set")
                return
        if tuple(waiting) != self.wait_told:
            # Told when the pause starts and whenever somebody arrives or
            # leaves again, not with every Session the launcher repeats.
            self.wait_told = tuple(waiting)
            self.rt.notify("Game paused: waiting for %s. (To play on without them: sims4friends.go in the "
                           "cheat console)", ", ".join(self.waiting_for()))

    def _release_wait(self):
        """Removes the pause the mod set (and only that one)."""
        self.wait_told = None
        if self.wait_pause is not None:
            self.rt.hooks.pause_remove(self.wait_pause)
            self.wait_pause = None

    def stop_waiting(self):
        names = self.waiting_for()
        self.skipped.update((i, self.names.get(i)) for i in self.waiting_ids())
        self._settle_windows()
        self._update_wait()
        return names

    # ---------------- control channel

    def on_control(self, peer_id, message):
        peer = self.peers.get(peer_id)
        if peer is None:
            return
        kind = message["t"]
        if kind == "hello":
            peer.hello = message.get("save") or {}
            if self.rt.world_ready and message.get("req"):
                self._send_hello(peer_id, False)
        elif kind == "ready":
            self._on_ready(peer, message)
        elif kind == "unready":
            if peer.travelling:
                peer.travelling = False          # its game did not travel along
                self.rt.notify("%s could not travel along.", peer.name)
                if self.rt.world_ready:
                    self._update_wait()
            if peer.ready:
                log.info("Host: %s is not ready any more" % peer.name)
                if self.rt.world_ready:
                    # Whether the game waits for the player again is the
                    # launcher's call (Session.expected), not this message's.
                    self.rt.notify("%s left the world.", peer.name)
            self._player_away(peer)
        elif kind == "gap":
            log.error("Host: %s reports a gap in the data stream" % peer.name)
            if not peer.gap_reported:
                peer.gap_reported = True
                self.rt.notify("%s missed data and is out of sync. Best: save and load anew together.", peer.name)
        elif kind == "photo":
            photo = self.rt.take_photo(message, peer.name) if peer.ready else None
            if photo is not None:
                self._send_photos([photo], but=peer)
        elif kind == "renew":
            if peer.ready:
                self._renew(message.get("ids") or (), peer.id, peer.name)
        elif kind == "ping":
            self.rt.send_control(peer_id, "pong", id=message.get("id"))
        elif kind == "pong":
            self.rt.on_pong(peer_id, message)
        elif kind == "seen":
            testchannel.on_seen(self.rt, peer, message)

    def _renew(self, obj_ids, peer_id, name):
        """Objects somebody else moved during a buy mode: whoever held one there does not see it any more."""
        try:
            with self._only_to(peer_id, "renew"):
                count = self.rt.hooks.renew_objects(obj_ids)
            if count:
                log.info("Host: %d objects shown anew to %s" % (count, name))
        except Exception:
            log.exception("Host: objects could not be shown anew to %s" % name)

    def _send_photos(self, pictures, but=None):
        """Always ahead of the photos that show them."""
        for peer in self.peers.values():
            if peer.ready and peer is not but:
                for number, data in pictures:
                    self.rt.send_photo(peer.id, number, data)

    def _on_ready(self, peer, message):
        if "save" in message:
            peer.hello = message.get("save") or {}
        if not self.rt.world_ready:
            return   # the peer is asked again (hello req) once the host's world is loaded
        problem = save_mismatch(self.rt.hooks.save_info(), peer.hello or {})
        if problem:
            self.rt.send_control(peer.id, "refused", reason=problem)
            peer.ready = False
            # No promise to wait here: whether the game stays paused is up to
            # Session.expected, and that player's launcher reports "in the world".
            self.rt.notify("%s cannot play: %s", peer.name, lang.Received(problem))
            return
        epoch = message.get("epoch")
        if peer.ready and epoch is not None and epoch == peer.epoch:
            # Repeated "ready" of the same activation (answer to a hello
            # request that crossed): the client lost nothing. Confirm again,
            # but do not restart the stream numbering.
            self.rt.send_control(peer.id, "assign", sim_id=peer.identity.sim_id,
                                 sim_name=peer.identity.sim_name, shared=False, dirty=False,
                                 accepted=True, seq=peer.seq)
            return
        travelled, peer.travelling = peer.travelling, False
        self._compare_view(peer, message.get("view"))
        # A new activation. If the peer still counted as ready, its mod lost
        # the launcher or the game was restarted without an "unready" reaching
        # us: it starts over like a newcomer and is told what it missed.
        rejoined = peer.ready
        self._player_away(peer)                  # its windows went with its world
        self.flush()                             # nothing from before counts for the new start
        # A player who travelled along loaded the new lot together with the
        # host; what the host's game sent on arrival its own game made itself.
        # Unless the host went on without it (sims4friends.go).
        dirty = (self.dirty and not (travelled and not self._is_skipped(peer.id))) or bool(message.get("ran"))
        peer.ready = True
        peer.seq = 0
        peer.epoch = epoch
        if self.rt.session.test_channel and not self.rt.record_wanted:
            # Looking back (testchannel.py): what the players get from here on is kept, world after world.
            self.rt.record_wanted = True
            log.info(self.rt.start_recording().english())
        peer.gap_reported = False
        peer.hold_told = False
        for number, data in self.rt.photos.shared.items():
            # Not in its save yet, and a travel throws away what its own world does not show.
            self.rt.send_photo(peer.id, number, data)
        if rejoined and peer.identity.sim_id is not None:
            peer.identity.choice_menu = None     # keeps its sim, loses the open menu
            peer.identity.interaction_parameters = {}
            shared = False
        else:
            peer.identity = gamehooks.PeerIdentity()
            before = self.sims.get(peer.id)      # somebody who comes back goes on with the same sim
            if travelled and before not in self.rt.hooks.sims_here():
                log.info("Host: Sim %s of %s did not travel along" % (before, peer.name))
                before = None                    # it stayed behind
            # If only its sim travelled, the host's game made that one its own
            # active sim on arrival; the player keeps it all the same.
            shared = self._assign_sim(peer, before, share=travelled) if before is not None else None
            if shared is None:
                shared = self._assign_sim(peer, None)
        self.rt.send_control(peer.id, "assign", sim_id=peer.identity.sim_id, sim_name=peer.identity.sim_name,
                             shared=shared, dirty=dirty, accepted=True, seq=0)
        if peer.identity.sim_id is not None and not shared:
            self.last_used.setdefault(peer.identity.sim_id, peer.id)
        log.info("Host: %s is %sready, Sim %s%s" % (peer.name, "again " if rejoined else "",
                                                   peer.identity.sim_id,
                                                   ", state not in step" if dirty else ""))
        self._resend_interface(peer)
        self._lend_sims(peer, message.get("view"))
        if travelled:
            self._copy(peer, message.get("view"))
        self._compare_stock(peer, message.get("view"))
        self._show_again(peer)
        if dirty and rejoined:
            self.rt.notify("%s reconnected and missed data. The world of %s differs. "
                           "Best: save and load anew together.", peer.name, peer.name)
        elif dirty:
            self.rt.notify("%s joined after the game had started. The world of %s differs. "
                           "Best: save and load anew together.", peer.name, peer.name)
        elif peer.identity.sim_name:
            self.rt.notify("%s is ready and controls %s.", peer.name, peer.identity.sim_name)
        else:
            self.rt.notify("%s is ready.", peer.name)
        if travelled:
            log.info("Host: %s travelled along, arrived %.1f s after the host, Sim %s%s, waiting after that: %s" % (
                peer.name, time.time() - (self.rt.world_ready_at or time.time()), peer.identity.sim_id,
                " (shared)" if shared else "", self.waiting_for()))
            self._update_wait()          # nobody else lifts the pause on the new lot

    def _compare_view(self, peer, view):
        """Logs where what the player's game loaded on its own differs from
        the host's world: money, time, objects, where the household stands.
        The host's stream replaces only what changes from now on."""
        if not isinstance(view, dict):
            return
        mine = self.rt.hooks.world_snapshot()
        found = []
        for key, label in (("money", "money"), ("time", "clock"), ("objects", "objects")):
            if key in mine and key in view and mine[key] != view[key]:
                found.append("%s host %s / %s %s" % (label, mine[key], peer.name, view[key]))
        here, there = mine.get("sims") or {}, view.get("sims") or {}
        for sim_id in sorted(set(here) | set(there)):
            a, b = here.get(sim_id), there.get(sim_id)
            if a is None or b is None:
                found.append("Sim %s only %s" % (sim_id, "at the host" if b is None else "at " + peer.name))
            elif abs(a[0] - b[0]) + abs(a[1] - b[1]) > 1.0:
                found.append("Sim %s stands at %s at the host, at %s at %s" % (sim_id, a, b, peer.name))
        if found:
            log.info("Comparison with %s: differs: %s" % (peer.name, "; ".join(found)))
        else:
            log.info("Comparison with %s: same (%s)" % (peer.name, ", ".join(sorted(mine)) or "nothing readable"))

    @contextlib.contextmanager
    def _only_to(self, peer_id, name):
        """While this is open, what the game sends goes to this peer alone."""
        self._flush_output(name)
        self.flush()
        self.only_for = peer_id
        try:
            yield
            self.rt.hooks.flush_output()
        finally:
            self.only_for = None
            self.flush()

    def _copy(self, peer, view):
        """A player who travelled loaded the new lot from its own state: other
        objects, sims elsewhere in other outfits, the money from the start.
        Its game gets the host's world instead, to it alone, and then
        "copied" with the last stream number of the copy: its loading screen
        waits for that. Without the player's list of objects (older mod)
        nothing is replaced."""
        view = view if isinstance(view, dict) else {}
        theirs = sorted(set(int(i) for i in (view.get("object_ids") or ())))
        result = None
        began = self.rt.clock()
        if theirs:
            try:
                with self._only_to(peer.id, "copy"):
                    result = self.rt.hooks.copy_world(theirs)
            except Exception:
                log.exception("Host: world could not be sent to %s" % peer.name)
        if result is not None:
            removed, created = result
            log.info("Host: world sent to %s in %d ms: %d objects removed, %d created, money" % (
                peer.name, int((self.rt.clock() - began) * 1000), removed, created))
        elif not theirs:
            log.warn("Host: %s sent no list of objects, its world stays as loaded" % peer.name)
        self.rt.send_control(peer.id, "copied", seq=(peer.seq - 1) & 0xFFFFFFFF)
        if theirs:
            try:
                known = set(theirs)
                things = [t for t in self.rt.hooks.lend_things() if t[0] not in known]
                self.rt.send_control(peer.id, "lend", things=things, gone=[])
                log.info("Host: %s gets %d objects only the host has, for the buy mode" % (peer.name, len(things)))
            except Exception:
                log.exception("Host: objects for the buy mode of %s not described" % peer.name)

    def _lend_sims(self, peer, view):
        """A player's game knows the Sims of the save it loaded, not those made in the round since:
        it gets their data, before anything creates their bodies."""
        theirs = view.get("sim_ids") if isinstance(view, dict) else None
        if not theirs:
            return
        try:
            with self._only_to(peer.id, "sims"):
                made = self.rt.hooks.lend_sim_infos([int(i) for i in theirs])
            if made:
                log.info("Host: %s gets the data of %d Sims its game does not know" % (peer.name, made))
        except Exception:
            log.exception("Host: data of Sims for %s could not be sent" % peer.name)

    def _forget_gone(self, peer, args):
        """A player cancels a queue entry its Sim has no more: its game shows one the host cannot
        take away later, so it is taken away now, at that player alone."""
        try:
            number = int(args[0])
            with self._only_to(peer.id, "gone entry"):
                if self.rt.hooks.forget_interaction(peer.identity.sim_id, number):
                    log.info("Host: %s cancels entry %d that Sim %s has no more: removed at that player" % (
                        peer.name, number, peer.identity.sim_id))
        except Exception:
            log.exception("Host: entry cancelled by %s not looked up" % peer.name)

    def _resend_interface(self, peer):
        """Replaces what the player's game still shows from loading on its own."""
        try:
            with self._only_to(peer.id, "interface"):
                self.rt.hooks.resend_interface()
        except Exception:
            log.exception("Host: queues and Sim bar for %s could not be sent" % peer.name)

    # ---------------- sims

    def _assign_sim(self, peer, wanted, share=False):
        """Gives `peer` a sim of the host household. Returns True if the sim
        is shared with somebody else: more players than sims, or `share` and
        the player asked for exactly this one."""
        sims = self.rt.hooks.household_sims()
        names = dict(sims)
        host_sim = self.rt.hooks.active_sim_id()
        usage = collections.Counter(p.identity.sim_id for p in self.peers.values()
                                    if p is not peer and p.ready and p.identity.sim_id is not None)
        if host_sim is not None:
            usage[host_sim] += 1
        choice = None
        if wanted is not None and wanted in names and (share or not usage[wanted]):
            choice = wanted
        elif wanted is None and sims:
            # who is here (not at work or left behind) first, then least used, then household order
            here = self.rt.hooks.sims_here()
            kept = set(sim for i, sim in self.sims.items() if i != peer.id and self._belongs(i))
            # a sim that is not on the lot cannot do anything: present first, then least used
            choice = min(sims, key=lambda s: (s[0] not in here, usage[s[0]], s[0] in kept))[0]
        if choice is None:
            if wanted is not None:
                return None
            peer.identity.sim_id, peer.identity.sim_name = None, ""
            return False
        peer.identity.sim_id = choice
        peer.identity.sim_name = names.get(choice, str(choice))
        self.sims[peer.id] = choice
        return usage[choice] > 0

    def _reassign(self, peer, wanted):
        if wanted is None:   # next free sim after the current one
            sims = [s[0] for s in self.rt.hooks.household_sims()]
            if not sims:
                return
            start = sims.index(peer.identity.sim_id) + 1 if peer.identity.sim_id in sims else 0
            order = sims[start:] + sims[:start]
        elif wanted == peer.identity.sim_id:
            return   # a click on the portrait of the own sim
        else:
            order = [wanted]
        for sim_id in order:
            if sim_id == peer.identity.sim_id:
                continue
            # A click on a portrait always works, as it does for the host.
            shared = self._assign_sim(peer, sim_id, share=wanted is not None)
            if shared is not None:
                peer.identity.choice_menu = None
                log.info("Host: %s controls Sim %s now%s" % (
                    peer.name, peer.identity.sim_id, " (shared)" if shared else ""))
                self.rt.send_control(peer.id, "assign", sim_id=peer.identity.sim_id,
                                     sim_name=peer.identity.sim_name, shared=shared, dirty=False, accepted=False)
                return
        self.rt.send_control(peer.id, "note", text=lang.wire("All other Sims are already controlled."))

    # ---------------- remote commands

    def on_command(self, peer_id, data):
        peer = self.peers.get(peer_id)
        if peer is None:
            return
        seq, name, args = wire.decode_command(data)
        began = self.rt.clock()
        result = self._on_command(peer, name, args) or wire.DONE
        millis = int((self.rt.clock() - began) * 1000)
        if millis > SLOW_COMMAND:
            log.warn("Host: command '%s' of %s took %d ms" % (name, peer.name, millis))
        # The player logs the round trip; after the flush, so it comes behind what the command sent.
        self.rt.send_control(peer.id, "done", seq=seq, result=result, ms=millis)

    def _not_now(self, peer):
        """Why nothing can be done for this player at the moment, or None."""
        if peer.identity.sim_id is None:
            self.rt.stats["commands_dropped"] += 1
            return wire.NO_SIM
        if not self.dirty and self.waiting_for():
            # Still waiting for players in an untouched world: a command run
            # now would be missing for everybody who is not ready yet.
            self.rt.stats["commands_dropped"] += 1
            self.rt.stats["commands_held"] += 1
            return wire.HOST_WAITS
        return None

    @contextlib.contextmanager
    def _acting(self, peer, name):
        """While this is open, what the game sends counts as caused by `peer`
        (command `name`), so that replies and windows find their way."""
        # What the game queued earlier in this tick belongs to the host player
        # or to everybody: send it before the swap ...
        self._flush_output(name)
        self._touch("command '%s' of %s" % (name, peer.name))
        self.own_sim = self.rt.hooks.active_sim_id()
        self.remote_peer = peer
        self.remote_command = name
        try:
            yield
        finally:
            try:
                # ... and what was queued meanwhile while the player is still known.
                self._flush_output(name)
            finally:
                self.remote_peer = None

    def _on_command(self, peer, name, args):
        """Runs a player's command; returns why not, or None."""
        peer_id = peer.id
        self.rt.stats["commands_in"] += 1
        if not peer.ready or not self.rt.world_ready:
            self.rt.stats["commands_dropped"] += 1
            return wire.NOT_READY
        if name == wire.BUY_COMMAND:
            return self._on_buy(peer, args)
        dropped = None
        if name == wire.DROP_COMMAND:
            try:
                place = wire.decode_drop(args)
                dropped = self.rt.hooks.drop_closure(place)
            except wire.WireError as exc:
                self.rt.stats["commands_dropped"] += 1
                log.warn("Host: drop of %s unreadable (%s)" % (peer.name, exc))
                self._release_drag(peer_id)
                return wire.UNREADABLE
            args = ()
        verdict = rules.host_verdict(name, args) if dropped is None else rules.RUN
        if verdict == rules.DROP:
            self.rt.stats["commands_dropped"] += 1
            if self.rt.throttle.ok(("drop", name)):
                log.info("Host: command '%s' of %s not run (rule)" % (name, peer.name))
            return wire.RULE
        if verdict == rules.SET_ACTIVE:
            try:
                wanted = int(str(args[0]), 0)
            except Exception:
                return wire.UNREADABLE
            self._reassign(peer, wanted)
            return wire.SIM_CHANGED
        if verdict == rules.SET_NEXT:
            self._reassign(peer, None)
            return wire.SIM_CHANGED
        closure = dropped or self.rt.hooks.command_closure(name, self.rt.clock())
        if closure is None:
            self.rt.stats["commands_dropped"] += 1
            if self.rt.throttle.ok(("unknown", name)):
                log.warn("Host: unknown command '%s' of %s" % (name, peer.name))
            return wire.UNKNOWN
        refused = self._not_now(peer)
        if refused == wire.HOST_WAITS and not peer.hold_told:
            peer.hold_told = True
            self.rt.send_control(peer.id, "note", text=lang.wire(
                "The host is still waiting for players. What you do only counts once everybody is ready."))
        if refused is not None:
            return refused
        dialog_id = windows.answered_dialog(name, args)
        if dialog_id is not None:
            window = self.open_windows.get(dialog_id)
            if window is not None and peer.id not in window.players:
                self.rt.stats["commands_dropped"] += 1
                log.info("Host: answer of %s to a window of %s dropped" % (
                    peer.name, self._names(window.players)))
                return wire.OTHERS_WINDOW
        form = windows.answered_form(name, args)
        if form is not None and not self._may_answer(peer, form, args):
            self.rt.stats["commands_dropped"] += 1
            log.info("Host: '%s' of %s dropped (somebody else's window or answered already)" % (name, peer.name))
            return wire.OTHERS_WINDOW
        text = command_text(name, args if dropped is None else place)
        log.info("Host: command of %s (Sim %s): %s" % (peer.name, peer.identity.sim_id, text))
        testchannel.tell(self.rt, "command", who=peer.name, text=text)
        if name == "interactions.cancel_si":
            self._forget_gone(peer, args)
        result = None
        try:
            with self._acting(peer, name):
                if is_order(name):
                    self.last_used[peer.identity.sim_id] = peer.id
                self.rt.hooks.run_as_peer(peer.identity, closure, args)
                self.rt.stats["commands_run"] += 1
                if form is not None:
                    self._forget_answered(form)
        except Exception:
            # The game's own closure reports errors itself; this is for ours.
            result = wire.FAILED
            if self.rt.throttle.ok(("cmdfail", name)):
                log.exception("Host: command '%s' of %s failed" % (name, peer.name))
        if dropped is not None or name.startswith("live_drag."):
            log.info("Host: %s drags now: %s" % (peer.name, self.rt.hooks.describe_drag(peer.identity)))
        if dropped is not None and self.rt.hooks.is_dragging(peer.identity, place[0]):
            # Whatever went wrong: do not leave the object reserved and the player's cursor stuck.
            log.warn("Host: object %s of %s could not be dropped" % (place[0], peer.name))
            self._release_drag(peer_id)
        elif dropped is not None:
            self._log_placed(peer, place)
        if dropped is not None or name.startswith("live_drag.") or peer.told_drag:
            self._tell_drag(peer)           # an answered sale ends a drag as well
        self.flush()   # the player's menu should not wait for the next tick
        return result

    def _on_buy(self, peer, args):
        """A player's buy mode: what it bought, moved or sold happens in the
        host's world, with the program's own functions; the stream brings it to
        everybody, the buyer included."""
        try:
            steps = wire.decode_buy(args)
        except wire.WireError as exc:
            self.rt.stats["commands_dropped"] += 1
            log.warn("Host: buy mode of %s unreadable (%s)" % (peer.name, exc))
            return wire.UNREADABLE
        refused = self._not_now(peer)
        if refused is not None:
            return refused
        buy = self.rt.hooks.buy_closure(steps)
        result = None
        try:
            with self._acting(peer, wire.BUY_COMMAND):
                did = self.rt.hooks.run_as_peer(peer.identity, lambda _session_id=None: buy(), ())
                self.rt.stats["commands_run"] += 1
                log.info("Host: buy mode of %s: %s" % (peer.name, did))
            if self.rt.hooks.in_build_buy():        # the host player may hold it; the others ask for themselves
                self._renew([s[1] for s in steps if s[0] in ("move", "place")], proto.HOST_PEER, "the host")
        except self.rt.hooks.BuyRefused as exc:
            # What came before stays done; the player's own world keeps the rest.
            result = wire.REFUSED + str(exc)
            log.warn("Host: buy mode of %s stopped: %s (%s)" % (peer.name, exc, steps))
        except Exception:
            result = wire.FAILED
            log.exception("Host: buy mode of %s failed (%s)" % (peer.name, steps))
        self.flush()
        return result

    def _log_placed(self, peer, place):
        """Where the host's game really put a player's object: if a sim cannot
        reach it later, this is where to look."""
        obj_id, _surface, transform, parent_id = place[0], place[1], place[2], place[3]
        where = self.rt.hooks.object_place(obj_id)
        if where is None:
            log.warn("Host: object %s of %s is not in the world after the drop" % (obj_id, peer.name))
            return
        wanted = [round(float(v), 2) for v in transform[:3]]
        off = sum(abs(a - b) for a, b in zip(where["pos"], wanted))
        text = "Host: object %s of %s stands at %s, level %s, on %s (wanted %s, on %s)" % (
            obj_id, peer.name, where["pos"], where["level"], where["parent"] or "-", wanted, parent_id or "-")
        (log.warn if off > 0.05 or (where["parent"] or 0) != (parent_id or 0) else log.info)(text)

    def _tell_drag(self, peer):
        """Which objects the player drags now; see ClientCtl._borrow. Goes out
        before the game's own answer, which starts the drag over there."""
        try:
            things = self.rt.hooks.dragged_things(peer.identity)
            self.rt.send_control(peer.id, "drag", things=things)
            peer.told_drag = bool(things)
        except Exception:
            if self.rt.throttle.ok("tell_drag"):
                log.exception("Host: %s does not learn what is dragged" % peer.name)

    def _flush_output(self, name):
        try:
            self.rt.hooks.flush_output()
        except Exception:
            if self.rt.throttle.ok("flush_output"):
                log.exception("Host: waiting messages could not be sent first (command '%s')" % name)

    # ---------------- windows: each at the player who controls the sim

    def _may_answer(self, peer, form, args):
        """Job windows without a dialog id: only whoever was asked, and only
        once. A second answer would promote or travel again."""
        self._forget_answered(form)
        window = self.open_windows.get(windows.form_id(*form))
        if window is not None and peer.id not in window.players:
            return False
        return self._form_waits(form[0], form[1], args)

    def _forget_answered(self, form):
        """The game sends nothing when a job window is answered, by whomever."""
        key = windows.form_id(*form)
        if key in self.open_windows and not self._form_waits(*form):
            del self.open_windows[key]

    def _form_waits(self, form, sim_id, args=()):
        try:
            return self.rt.hooks.form_waits(form, sim_id, args)
        except Exception:
            if self.rt.throttle.ok(("form", form)):
                log.exception("Host: state of the job window unreadable")
            return True

    def players_sims(self):
        """Ids of the Sims players control, the host's included; empty if nobody else plays."""
        if not self.rt.world_ready or not self.streaming():
            return frozenset()
        return frozenset(self._controllers())

    def on_own_command(self, spec, args):
        """The host player did something (players' commands pass here as well).
        Returns True to keep the game from executing it, or other arguments for it."""
        if self.remote_peer is not None:
            return None
        name = self.rt.hooks.known_command_name(spec)
        if name == photos.COMMAND:               # also before the first player is there: it gets them later
            args, pictures = self.rt.photos.share(args)
            self._send_photos(pictures)
            log_command(self.rt, "Host: own command", name, args)
            return args
        if name is None or not self.peers:
            return None
        if rules.enters_cas(name) and self._ordered_by_player(name, args):
            return True
        if rules.is_modal_pause(name, args) and any(p.ready for p in self.peers.values()):
            # A window of the host player (Esc menu, "change outfit" ...) does
            # not stop the game for the players; the host's own button does.
            self.rt.stats["host_window_pauses"] += 1
            if self.rt.throttle.ok("host_window_pause"):
                log.info("Host: pause by a window of the host skipped: %s" % command_text(name, args))
            return True
        if is_order(name):
            self.last_used[self.rt.hooks.active_sim_id()] = proto.HOST_PEER
        if name == "interactions.choices":
            self.own_menu_asked = self.rt.clock()
        log_command(self.rt, "Host: own command", name, args)
        return None

    def _ordered_by_player(self, name, args):
        """An interaction runs its command in the host's game, also when a
        player ordered it: Create-a-Sim would open for the host player, whose
        game then saves and leaves the world. True if the command comes from
        an interaction of a Sim that a player gave its last order; the player
        is told. SEEN IN THE GAME (18.12.): sims.modify_gender_in_cas with the
        interaction's number, after a player's click on a mirror."""
        numbers = []
        for arg in args:
            try:
                numbers.append(int(float(arg)))
            except (TypeError, ValueError):
                pass
        try:
            sim = self.rt.hooks.interaction_sim(numbers)
        except Exception:
            log.exception("Host: the Sim of '%s' could not be found" % command_text(name, args))
            return False
        player = self.last_used.get(sim)
        if player is None or player == proto.HOST_PEER:
            log.info("Host: '%s' goes on: Sim %s, its last order from %s" % (
                command_text(name, args), sim or "not found", "-" if player is None else "Host"))
            return False
        log.info("Host: '%s' dropped, Sim %s has its order from %s" % (
            command_text(name, args), sim, self._names([player])))
        if player in self.peers:
            self.rt.send_control(player, "note", text=lang.wire("That only works at the host in multiplayer (%s).") % name)
        return True

    def _controllers(self):
        """sim id -> ids of the players who control it right now."""
        # During a remote command the game's active sim is that player's.
        own = self.own_sim if self.remote_peer is not None else self.rt.hooks.active_sim_id()
        controllers = {}
        if own is not None:
            controllers[own] = {proto.HOST_PEER}
        for peer in self.peers.values():
            if peer.ready and peer.identity.sim_id is not None:
                controllers.setdefault(peer.identity.sim_id, set()).add(peer.id)
        return controllers

    def _names(self, players):
        return ", ".join("Host" if i == proto.HOST_PEER else self.names.get(i, str(i)) for i in sorted(players))

    def _recipients(self, address):
        """Ids of the players a window is for; None = everybody."""
        if address is None:
            return None
        asking = self.remote_peer.id if self.remote_peer is not None else None
        if address.kind in (windows.DRAG_START, windows.DRAG_END):
            return self._drag_player(address, proto.HOST_PEER if asking is None else asking)
        controllers = self._controllers()
        # A question waits for a player who is away, anything else would be lost.
        waits = (address.kind == windows.DIALOG and address.dialog_id is not None
                 and not windows.is_report(address.dialog_id))
        before = dict((sim, player) for sim, player in self.last_used.items()
                      if player == proto.HOST_PEER or (player in self.peers and self.peers[player].ready)
                      or (waits and self._belongs(player)))
        players = windows.recipients(address, controllers, asking, before)
        if players is not None and len(players) > 1 and address.kind in (windows.DIALOG, windows.WINDOW):
            # Two players share the sim. One of them is asked, not both.
            used = [self.last_used.get(sim) for sim in address.sims if sim]
            players = frozenset([p for p in used if p in players][:1] or [min(players)])
        if players is not None and address.kind != windows.REPLY:
            log.info("Host: window (%s, no. %s, Sims %s, command of %s) -> %s" % (
                address.kind, address.dialog_id or "-", "/".join(str(s) for s in address.sims if s) or "-",
                self._names([asking]) if asking is not None else "-", self._names(players)))
            testchannel.tell(self.rt, "window", window=address.kind, number=address.dialog_id,
                             sims=[s for s in address.sims if s], players=self._names(players))
        return players

    def _drag_player(self, address, asking):
        """Dragging shows only at whoever drags. The end may also come from
        the game itself, at any time; then it is for who got the start."""
        obj_id, player = address.sims[0], asking
        if asking != proto.HOST_PEER:
            log.info("Host: drag of %s: %s for object %s after '%s'" % (
                self._names([asking]), address.kind, obj_id, self.remote_command))
        if address.kind == windows.DRAG_START:
            self.drags[obj_id] = player
        elif not self.rt.hooks.drag_refused():
            player = self.drags.pop(obj_id, asking)
            if address.sims[1]:
                self.drags[address.sims[1]] = player      # goes on with the next of the stack
        peer = self.peers.get(player)
        if player != proto.HOST_PEER and (peer is None or not peer.ready):
            return frozenset()                            # nobody there to be told
        return frozenset((player,))

    def drag_holders(self):
        return [peer.identity for peer in self.peers.values()]

    def _release_drag(self, peer_id):
        """The player is gone: what it was dragging goes back to its place."""
        peer = self.peers.get(peer_id)
        if peer is None:
            return
        sales = [key for key, window in self.open_windows.items() if window.sale and peer_id in window.players]
        try:
            self._flush_output("end drag")
            self.rt.hooks.release_drag(peer.identity, sales)
            self._flush_output("end drag")
        except Exception:
            log.exception("Host: drag of %s could not be ended" % peer.name)
        for key in sales:
            self.open_windows.pop(key, None)
        for key in [key for key, player in self.drags.items() if player == peer_id]:
            del self.drags[key]

    def _remember_window(self, address, players, msg_id, data):
        if address is None or address.dialog_id is None or players is None:
            return
        self.open_windows.pop(address.dialog_id, None)
        window = self.open_windows[address.dialog_id] = OpenWindow(players, address.kind, msg_id, data)
        window.sale = self.remote_peer is not None and self.remote_command == "live_drag.sell"
        while len(self.open_windows) > MAX_OPEN_WINDOWS:
            self.open_windows.popitem(last=False)

    def _belongs(self, player):
        """Is the player part of the session, if only for the moment not here?
        The launcher keeps expecting whoever is still connected in a locked
        lobby; the host player can stop waiting for them (sims4friends.go)."""
        if player in self.peers:
            return True
        session = self.rt.session
        return session is not None and session.locked and player in session.expected and not self._is_skipped(player)

    def _player_away(self, peer):
        """Left the world or lost the connection. Its questions wait for it."""
        self._release_drag(peer.id)      # while it still counts as ready, or nobody sorts the answers
        peer.ready = False
        for dialog_id in [i for i, w in self.open_windows.items() if peer.id in w.players]:
            if windows.is_report(dialog_id):
                self._take_over_windows(peer.id, only=dialog_id)     # no question, and it blocks saving
            elif self.rt.world_ready:
                log.info("Host: window no. %s waits for %s" % (dialog_id, peer.name))

    def _settle_windows(self, everybody=False):
        """The host player gets what was asked of players who have left the session."""
        players = set().union(*[window.players for window in self.open_windows.values()])
        for player in sorted(players - {proto.HOST_PEER}):
            if everybody or not self._belongs(player):
                self._take_over_windows(player)

    def _show_again(self, peer):
        """The player is back, in a newly loaded world: ask again."""
        for dialog_id, window in list(self.open_windows.items()):
            if peer.id not in window.players:
                continue
            form, _colon, sim_id = str(dialog_id).partition(":")
            if sim_id and not self._form_waits(form, int(sim_id)):
                self.open_windows.pop(dialog_id, None)      # answered in the meantime
                continue
            log.info("Host: window no. %s again to %s" % (dialog_id, peer.name))
            self._queue(peer.id, window.msg_id, window.data)

    def _take_over_windows(self, peer_id, lost=True, only=None):
        """A player cannot answer (any more): the host player gets the dialogs
        nobody else has, otherwise the game would wait for them forever.
        lost=False: the player may still have them, so they stay answerable."""
        if not self.rt.world_ready:
            return
        for dialog_id, window in list(self.open_windows.items()):
            if peer_id not in window.players or only not in (None, dialog_id):
                continue
            if lost:
                window.players.discard(peer_id)
            if window.kind == windows.NOTICE or proto.HOST_PEER in window.players \
                    or window.players - {peer_id}:
                continue
            form, _colon, sim_id = str(dialog_id).partition(":")
            if sim_id and not self._form_waits(form, int(sim_id)):
                self.open_windows.pop(dialog_id, None)      # answered by the host player in the meantime
                continue
            window.players.add(proto.HOST_PEER)
            log.info("Host: window no. %s taken over" % dialog_id)
            try:
                self.rt.hooks.show_to_host_player(window.msg_id, window.data)
            except Exception:
                log.exception("Host: window no. %s could not be shown" % dialog_id)

    def _send_window(self, msg_id, data):
        """Queues a message that is a window (or closes one) for its players.
        Returns whether the host's own client gets it, None if it is no window."""
        numbers = self.rt.hooks.ids()
        try:
            if msg_id == numbers.dialog_close:
                window = self.open_windows.pop(windows.closed_dialog(data), None)
                players = window.players if window is not None else None
            else:
                address = windows.message_address(numbers, msg_id, data)
                players = self._recipients(address)
                self._remember_window(address, players, msg_id, data)
        except pbwire.WireError:
            if self.rt.throttle.ok("window"):
                log.warn("Host: window message %d unreadable - goes to everybody" % msg_id)
            return None
        if players is None:
            return None
        for player in sorted(players):
            if player != proto.HOST_PEER:
                self._queue(player, msg_id, data)
        return proto.HOST_PEER in players

    def _split_update(self, data):
        """Takes the windows out of a ViewUpdate.
        Returns (for the host's own client, for everybody, {player: private part})."""
        numbers = self.rt.hooks.ids()
        try:
            routes = []
            operations = list(pbwire.view_update_operations(data))
            for position, (op, entry) in enumerate(operations):
                address = windows.operation_address(numbers, op, entry)
                players = self._recipients(address)
                if players is not None and address.dialog_id is not None:
                    self._remember_window(address, players, numbers.view_update,
                                          _operations(data, [i == position for i in range(len(operations))]))
                routes.append(players)
            if not any(players is not None for players in routes):
                return data, data, {}
            private = {}
            for player in sorted(set().union(*[p for p in routes if p is not None])):
                if player != proto.HOST_PEER:
                    private[player] = _operations(data, [p is not None and player in p for p in routes])
            return (_operations(data, [p is None or proto.HOST_PEER in p for p in routes]),
                    _operations(data, [p is None for p in routes]), private)
        except pbwire.WireError:
            return data, data, {}

    # ---------------- stream

    def routing(self):
        """Do windows have to be sorted? Also while nobody is streamed to but
        somebody will come back: questions wait, and answered ones must be forgotten."""
        return self.streaming() or bool(self.open_windows) or any(self._belongs(i) for i in self.sims)

    def streaming(self):
        for peer in self.peers.values():
            if peer.ready:
                return True
        return False

    def on_send(self, session_id, msg_id, data):
        """Send hook. Returns False to keep a message from the host's own client."""
        numbers = self.rt.hooks.ids()
        if msg_id == numbers.travel:
            self._travel(data)
            return True                          # each game travels by itself
        if self.only_for == proto.HOST_PEER:
            return True
        if self.only_for is not None:
            self._queue(self.only_for, msg_id, data)
            return False
        if msg_id in numbers.private:
            peer = self.remote_peer
            if peer is None:
                if self.own_menu_asked is not None and msg_id == numbers.values["MSG_PIE_MENU_CREATE"]:
                    millis = int(round((self.rt.clock() - self.own_menu_asked) * 1000))
                    self.own_menu_asked = None
                    (log.warn if millis > SLOW_PING else log.info)("Host: own menu after %d ms" % millis)
                return True                      # the host player's own menu
            self._queue(peer.id, msg_id, data)   # answer for exactly this player
            return False
        if msg_id in numbers.host_only or not self.rt.world_ready:
            return True                          # own instance only / zone is being left
        if not self.touched and not (msg_id == numbers.view_update and self.rt.hooks.is_idle_update(data)):
            # Counted whether or not somebody is streamed to: whoever becomes
            # ready later has not seen this.
            why = "message %d" % msg_id
            if msg_id == numbers.view_update:
                why += ", ops %s" % self.rt.hooks.op_types(data)
            self._touch(why)
        if msg_id == numbers.view_update and self.diag_left > 0:
            self._diag(data)
        if msg_id == numbers.view_update and self.streaming():
            self._note_objects(data)
        if self.rt.recorder is None and not self.routing():
            return True
        mine = True
        if msg_id == numbers.view_update:
            mine, shared, private = self._split_update(data) if self.routing() else (data, data, {})
            shared = self.rt.hooks.strip_personal_ops(shared)
            if shared:
                self._queue(None, msg_id, shared)
            for player, part in private.items():
                self._queue(player, msg_id, part)
            self.flush()     # a ViewUpdate closes the tick's output
            return mine or False
        mine = self._send_window(msg_id, data) if self.routing() else None
        if mine is None:
            mine = True
            self._queue(None, msg_id, data)
        if self.pending_bytes >= wire.BATCH_SOFT_CAP:
            self.flush()
        return mine

    def _queue(self, target, msg_id, data):
        self.pending.append((target, msg_id, bytes(data)))
        self.pending_bytes += len(data)

    def _clear_pending(self):
        self.pending = []
        self.pending_bytes = 0

    def flush(self):
        if not self.pending:
            return
        pending = self.pending
        self._clear_pending()
        if self.rt.recorder is not None:
            self._record(pending)
        if self.rt.events is not None:
            for target, msg_id, data in pending:
                testchannel.tell(self.rt, "message", to=target, msg=msg_id, bytes=len(data), ops=(
                    self.rt.hooks.op_types(data) if msg_id == self.rt.hooks.ids().view_update else []))
        for peer in self.peers.values():
            if not peer.ready:
                continue
            records = []
            complete = True
            for target, msg_id, data in pending:
                if target is not None and target != peer.id:
                    continue
                if len(data) > wire.RECORD_HARD_CAP:
                    self._gap(peer, "message %d with %d bytes is too large" % (msg_id, len(data)))
                    peer.seq += 1    # the client sees the hole
                    complete = False
                    continue
                records.append((msg_id, data))
            for group in wire.split_batches(records):
                ok = self.rt.send(peer.id, proto.CH_STREAM, wire.encode_batch(peer.seq, group))
                peer.seq += 1        # counted even if lost, so the client notices
                if ok:
                    self.rt.stats["batches_out"] += 1
                    self.rt.stats["messages_out"] += len(group)
                else:
                    self._gap(peer, "send buffer to the launcher full or connection gone")
                    complete = False
            if not complete:
                self._take_over_windows(peer.id, lost=False)

    def _record(self, pending):
        """The recording gets what is sent, in its order: what all get and, with the player, what one gets alone."""
        runs = []           # [player or None, records], a new one whenever the receiver changes
        for target, msg_id, data in pending:
            if len(data) <= wire.RECORD_HARD_CAP:
                if not runs or runs[-1][0] != target:
                    runs.append([target, []])
                runs[-1][1].append((msg_id, data))
        if not all([self.rt.recorder.write_batch(records, target) for target, records in runs]):
            why = self.rt.recorder.error or lang.wire("unknown error")
            self.rt.record_wanted = False
            self.rt.notify(self.rt.stop_recording(why))

    def _gap(self, peer, why):
        self.rt.stats["stream_gaps"] += 1
        if self.rt.throttle.ok(("gap", peer.id)):
            log.error("Host: gap in the data stream to %s: %s" % (peer.name, why))

    def tick(self):
        self.flush()
        if self.made_now or self.gone_now:
            self._tell_objects()
        if self.stock_now:
            self._tell_stock()

    def _note_objects(self, data):
        try:
            for op, entry in pbwire.view_update_operations(data):
                kind = pbwire.operation_type(op)
                if kind in (OBJECT_CREATE, OBJECT_DELETE):
                    obj_id = pbwire.entry_object_id(entry)
                    if obj_id:
                        (self.made_now if kind == OBJECT_CREATE else self.gone_now).add(obj_id)
        except pbwire.WireError:
            pass

    def _tell_objects(self):
        """A player's game can only move or sell in its buy mode what its own world knows: copies of what the
        host's world made since (ClientCtl._lend), and away with what it removed."""
        made, gone = self.made_now - self.gone_now, sorted(self.gone_now)
        self.made_now, self.gone_now = set(), set()
        try:
            things = self.rt.hooks.lend_things(sorted(made)) if made else []
        except Exception:
            if self.rt.throttle.ok("lend_things"):
                log.exception("Host: new objects could not be described")
            return
        if not things and not gone:
            return
        for peer in self.peers.values():
            if peer.ready:
                self.rt.send_control(peer.id, "lend", things=things, gone=gone)

    def on_buy_call(self, name, original, args):
        """Handler "buy" at the host: everything runs; what goes into or out of the household inventory (the
        program reports it whoever does it) is told to the players."""
        result = original(*args)
        if self.rt.world_ready and name in wire.STOCK_CALLS:
            self.stock_now[int(args[2])] = name == wire.STOCK_CALLS[0]
        return result

    def _tell_stock(self):
        changed, self.stock_now = self.stock_now, {}
        self._send_stock([peer for peer in self.peers.values() if peer.ready],
                         [i for i, added in changed.items() if added],
                         [i for i, added in changed.items() if not added])

    def _compare_stock(self, peer, view):
        """Whatever changed in the household inventory while a player was loading, travelling or away: it sends
        what its own game has (world_snapshot) and gets the difference."""
        theirs = view.get("stock_ids") if isinstance(view, dict) else None
        if theirs is None:
            return
        try:
            mine, theirs = set(self.rt.hooks.stock_ids()), set(int(i) for i in theirs)
        except Exception:
            log.exception("Host: household inventory of %s not compared" % peer.name)
            return
        if mine != theirs:
            log.info("Host: household inventory of %s differs" % peer.name)
            self._send_stock([peer], sorted(mine - theirs), sorted(theirs - mine))

    def _send_stock(self, peers, added, gone):
        things = []
        for obj_id in added:
            try:
                saved = self.rt.hooks.stock_data(obj_id)
                if saved is not None:
                    things.append([obj_id, saved])
            except Exception:
                if self.rt.throttle.ok("stock_data"):
                    log.exception("Host: %s in the household inventory could not be read" % obj_id)
        if not things and not gone:
            return
        log.info("Host: household inventory: %d in, %d out" % (len(things), len(gone)))
        parts, size = [[]], 0
        for thing in things:
            if parts[-1] and size + len(thing[1]) > STOCK_PART:
                parts.append([])
                size = 0
            parts[-1].append(thing)
            size += len(thing[1])
        for number, part in enumerate(parts):
            for peer in peers:
                self.rt.send_control(peer.id, "stock", things=part, gone=[] if number else gone)

    def status_lines(self):
        lines = []
        for peer in sorted(self.peers.values(), key=lambda p: p.id):
            lines.append(Text("  %s (%d): %s, Sim: %s, packets sent: %d",
                              peer.name, peer.id, Text("ready") if peer.ready else Text("loading/not ready"),
                              peer.identity.sim_name or "-", peer.seq))
        lines.append(Text("Host: waiting (pause) = %s, commands run/dropped = %d/%d, gaps = %d",
                          Text("yes, for %s", ", ".join(self.waiting_for())) if self.wait_pause is not None
                          else Text("no"),
                          self.rt.stats["commands_run"],
                          self.rt.stats["commands_dropped"], self.rt.stats["stream_gaps"]))
        lines.append(Text("Host: world changed since loading = %s", yes_no(self.dirty)))
        return lines


def _operations(data, wanted):
    """The part of a ViewUpdate with the wanted operations (one flag for each)."""
    flags = iter(wanted)
    return pbwire.filter_operations(data, lambda _op: next(flags))[0]


def is_order(name):
    """Whether a command tells the selected sim to do something. Only looking
    at what could be done (also sent while the mouse moves) is not an order."""
    return name.startswith("interactions.") and name not in ("interactions.choices", "interactions.has_choices")


def _place(thing):
    """The place of a dragged object from the host's "drag" message, or None
    (also for anything malformed: then it is lent into an inventory)."""
    try:
        surface, numbers = thing[3]
        surface = [int(v) for v in surface]
        numbers = [float(v) for v in numbers]
    except (IndexError, TypeError, ValueError):
        return None
    if len(surface) != 3 or len(numbers) != 7 or not all(abs(v) < 1e7 for v in numbers):
        return None
    return [surface, numbers]


def _same_place(one, other):
    """Places as in _place; the game keeps its numbers as float32."""
    return one is not None and other is not None and list(one[0]) == list(other[0]) and \
        all(abs(a - b) < 1e-3 for a, b in zip(one[1], other[1]))


def log_command(rt, prefix, name, args, joined=False):
    """One line per command, routine ones (ROUTINE_PREFIXES) only the first time
    and then counted (stats["routine_commands"], in the state line)."""
    text = args if joined else command_text(name, args)
    if name.startswith(ROUTINE_PREFIXES):
        rt.stats["routine_commands"] += 1
        seen = rt.__dict__.setdefault("routine_seen", set())
        if name not in seen:
            seen.add(name)
            log.info("%s: %s (more of these only counted)" % (prefix, text))
        return
    log.info("%s: %s" % (prefix, text))
    testchannel.tell(rt, "command", who=prefix, text=text)


def command_text(name, args):
    text = " ".join([name] + [str(a) for a in args])
    return text if len(text) <= 300 else text[:300] + "..."


def yes_no(flag):
    return Text("yes") if flag else Text("no")


def save_mismatch(mine, theirs):
    """Why two players did not load the same thing, or ''. English: it goes to
    the player, whose mod shows it with lang.received.
    Unknown values (None) are not treated as a mismatch."""
    def differ(key):
        a, b = mine.get(key), theirs.get(key)
        return a is not None and b is not None and a != b
    if differ("guid") or (mine.get("guid") is None or theirs.get("guid") is None) and differ("slot_name"):
        return lang.wire("The save loaded is not the same (host: %s, player: %s).") % (
            mine.get("slot_name") or mine.get("guid"), theirs.get("slot_name") or theirs.get("guid"))
    if differ("zone"):
        return lang.wire("The lot loaded is not the same.")
    return ""


# ====================================================================== client

class ClientCtl(object):
    def __init__(self, runtime):
        self.rt = runtime
        self.active = False        # local simulation muted and frozen
        self.travel_zone = None    # where the host's travel takes this game, until it is there
        self.loading = None        # phase of the loading screen after a travel (LOAD_*)
        self.loading_since = 0.0   # clock() when that phase began
        self.held = []             # the own world's changes held back in the loading screen, until the host's are in
        self.copy_seq = None       # last stream number of the host's copy of the world
        self.accepted = False      # host confirmed and streams to us
        self.pause = None
        self.expect_seq = None
        self.inbox = collections.deque()
        self.inbox_bytes = 0
        self.inbox_since = None    # clock() since when the inbox is not empty after a tick
        self.last_batch = None     # clock() of the last batch from the host
        self.host_saving = False   # the host announced that it saves; its stream pauses meanwhile
        self.cmd_seq = 0
        self.cmd_sent = {}         # seq -> (clock() sent, name), until the host says it is done
        self.menu_asked = None     # [clock() of the click, clock() the menu arrived]: how long a menu takes
        self.sim_id = None
        self.sim_name = ""
        self.desynced = False
        self.drag_until = -1.0         # until then the answers to dragging are logged
        self.borrowed = set()          # objects lent to the own world while they are dragged
        self.lent = set()              # copies of objects only the host's world made (for the buy mode)
        self.shown = None              # testchannel.Shown while the developer switch is on: what the client was given
        self.played = []               # what went into the client since the last tick, for the recording beside it
        self.look = None               # number of the host's comparison this player still has to answer
        self.lend_inbox = []           # "lend" and "stock" messages waiting for the own world
        self.stocking = False          # the household inventory is being made like the host's
        self.drag_from = {}            # object -> its place in the own world when it was picked up
        self.buy_steps = []            # the own buy mode's calls for the host (wire.encode_buy), sent each tick
        self.buy_new = {}              # object bought here -> its "create" step, until it is placed
        self.buy_reset = set()         # objects the buy mode moved (it resets them at their new place)
        self.buy_own = set()           # objects whose next reset from the host answers a step of the own buy mode
        self.in_buy = False            # the own buy mode is open (only then its calls go to the host)
        self.buy_made = {}             # command number -> objects this buy made here (gone again if refused)
        self.blocked_told = set()
        # Names one activation (one freeze of the local game) towards the
        # host: a "ready" with a new epoch tells it that this player starts over.
        self._nonce = "".join("%02x" % b for b in bytearray(os.urandom(4)))
        self.activations = 0

    # ---------------- phase changes

    def on_session(self, session, role_changed):
        if role_changed and self.rt.world_ready:
            self._activate()

    def on_the_way(self):
        """The own game follows the host's travel (the lobby shows it as playing)."""
        return self.travel_zone is not None

    def on_world_ready(self):
        if self.travel_zone is not None and self.travel_zone != self.rt.zone_id:
            log.warn("Player: arrived in zone %s, the host travelled to zone %s" % (
                self.rt.zone_id, self.travel_zone))
        self.travel_zone = None
        if self.loading is not None:
            self._set_loading(None)
            held = self.held
            self._send_held("after the host's world, only panels shown", LATE_SHOW_OPS - HOST_PANEL_OPS)
            if self.copy_seq is None:
                self.held = held        # no host yet: if this game goes on alone it needs them
            self._hold_clock()
            if self.sim_id is not None:
                try:
                    self.rt.hooks.inject_active_sim(int(self.sim_id))   # the own game chose one meanwhile
                except Exception:
                    log.exception("Player: active Sim could not be set")
                self.rt.notify("You now control: %s.", self.sim_name or self.sim_id)
            return
        self._activate()

    def on_world_lost(self):
        # Travel, main menu, shutdown: everything local again at once. Still
        # active only without the host's travel (_travel deactivates first):
        # then the round's world is gone for good and everybody loads anew.
        self.rt.left_world = self.active
        self.deactivate("left the world")

    def _activate(self):
        if self.active:
            return
        self.active = True
        self.activations += 1
        self.desynced = False
        self._forget_stream()
        self.lend_inbox = []        # from before: the host compares anew with what "ready" reports
        if self.loading is None:
            # From the loading screen the game's own pause until the screen is
            # gone is enough; the pause follows in on_world_ready.
            self._hold_clock()
        self._announce()
        if self.loading is None:
            self.rt.notify("Connected to the host. Waiting to be let in ...")

    def _forget_stream(self):
        """Nothing counts of what the host sent so far: it has to let this player in (again)."""
        self.accepted = False
        self.expect_seq = None
        self.copy_seq = None
        self._clear_inbox()

    def _hold_clock(self):
        if self.pause is not None:
            return
        try:
            self.pause = self.rt.hooks.pause_push("Sims4Friends: the host simulates")
        except Exception:
            self.pause = None
            log.exception("Player: local clock could not be stopped")

    # ---------------- loading screen after a travel

    def _set_loading(self, phase):
        self.loading, self.loading_since = phase, self.rt.clock()

    def spin_up_wait(self):
        """Asked when the new lot's sims take their places: should the
        loading screen wait for the host's world?"""
        return self.travel_zone is not None and not self.active

    def copy_begin(self):
        """The sims are in place, the loading screen is still up: announce
        "ready" with this game's objects, so that the host sends its world.
        -> True if the loading screen is to wait for it."""
        if self.travel_zone is None or self.active:
            return False
        try:
            self.rt.hooks.flush_output()    # what the own game made so far reaches its client: it is in the list
        except Exception:
            log.exception("Player: waiting messages of the own game could not be sent")
        log.info("Player: loading screen waits for the host's world")
        self._set_loading(LOAD_WAITING)
        self._activate()
        return True

    def copy_wait(self):
        """Every tick while the loading screen waits. -> True to end it."""
        try:
            self.rt.drain()
            self.tick()
        except Exception:
            log.exception("Player: error while waiting for the host's world")
        if self.loading != LOAD_WAITING:
            return True         # goes on locally meanwhile
        took = self.rt.clock() - self.loading_since
        if self.accepted and self.copy_seq is not None and self.expect_seq is not None and \
                ((self.expect_seq - 1 - self.copy_seq) & 0xFFFFFFFF) < 0x80000000:
            log.info("Player: host's world there after %.1f s (%d messages), loading screen goes" % (
                took, len(self.inbox)))
        elif took > COPY_WAIT:
            log.warn("Player: host's world did not come within %d s, loading screen goes" % COPY_WAIT)
        else:
            return False
        return True

    def copy_apply(self):
        """The sims hit their marks, the loading screen goes: the host's world
        (received while it was up) is played in now, all at once.
        Held back until then so that the game takes them in one go, after
        what the own game made while loading."""
        if self.loading != LOAD_WAITING:
            return
        self._set_loading(LOAD_SHOWN)
        # What the own game made on loading (inventories, relationships,
        # buffs, traits ...) goes to its client first, as before the host's
        # world was copied; the copy then puts the host's objects over it.
        self._send_held("shown before the host's world")
        began = self.rt.clock()
        count = 0
        while self.inbox:
            msg_id, data = self.inbox.popleft()
            self.inbox_bytes -= len(data)
            count += self._play(msg_id, data)
        log.info("Player: host's world played in (%d messages in %d ms)" % (
            count, int((self.rt.clock() - began) * 1000)))

    def _play(self, msg_id, data):
        """One message of the host into the own client -> whether it took it."""
        if self.rt.events is not None:
            testchannel.tell(self.rt, "message", to=None, msg=msg_id, bytes=len(data), ops=(
                self.rt.hooks.op_types(data) if msg_id == self.rt.hooks.ids().view_update else []))
        if self.shown is not None:
            if msg_id == self.rt.hooks.ids().view_update:
                self.shown.note(data)
            if self.rt.recorder is not None:
                self.played.append((msg_id, bytes(data)))
        try:
            if self.rt.hooks.inject(msg_id, data):
                self.rt.stats["injected"] += 1
                return True
            self.rt.stats["inject_failed"] += 1
            if self.rt.throttle.ok("inject"):
                log.warn("Player: message %d was not taken by the local client" % msg_id)
        except Exception:
            self.rt.stats["inject_failed"] += 1
            if self.rt.throttle.ok("inject_exc"):
                log.exception("Player: playing in message %d failed" % msg_id)
        return False

    def _held_ops(self, held):
        types = collections.Counter()
        for data in held:
            try:
                types.update(pbwire.view_update_op_types(data))
            except Exception:
                types["?"] += 1
        return sorted(types.items(), key=lambda kv: -kv[1])[:40]

    def _send_held(self, why, only=None):
        """The own game's changes held back so far go to its client, of them
        only the operations `only` if given."""
        held, self.held = self.held, []
        if not held:
            return
        log.info("Player: %d messages of the own game from the loading screen %s, ops: %s" % (
            len(held), why, self._held_ops(held)))
        client_id = self.rt.hooks.local_client_id()
        for data in held:
            try:
                if only is not None:
                    data, _dropped = pbwire.filter_operations(data, lambda op: pbwire.operation_type(op) in only)
                if data:
                    self.rt.hooks.raw_send(client_id, self.rt.hooks.ids().view_update, data)
            except Exception:
                log.exception("Player: held back message could not be sent")
                break

    def _announce(self):
        save = self.rt.hooks.save_info()
        self.rt.send_control(proto.HOST_PEER, "hello", save=save, req=False, version=self.rt.version)
        view = self.rt.hooks.world_snapshot()
        if not self.rt.session.test_channel:
            self.forget_shown(lang.wire("test channel off"))
        elif self.shown is None:
            # From here on the client shows what the host sends: only now the own world is what the client shows.
            # The table lives as long as this world is loaded: the client keeps what it was given also while this
            # game goes on locally for a while (connection or launcher gone, a host that loaded anew). Beside it
            # a recording of what is played in, as the host keeps one of what it sends (tools/gametest/lookback.py).
            try:
                self.shown = testchannel.Shown(self.rt.hooks, view)
                self.rt.recorder = record.start(self.rt.base_dir, {"mod_version": self.rt.version, "save": save,
                                                                   "role": "player"}, self.rt.clock)
                log.info("Recording started: %s" % self.rt.recorder.path)
            except Exception:
                log.exception("Player: test channel: table or recording of what the client shows is missing")
        self.rt.send_control(proto.HOST_PEER, "ready", save=save, epoch=self.epoch(), ran=bool(self.rt.world_ran),
                             view=view)

    def forget_shown(self, why):
        """The table of what the client was given ends, and the recording beside it."""
        if self.shown is not None:
            self.shown = None
            self._keep_played()
            if self.rt.recorder is not None:
                log.info(self.rt.stop_recording(why).english())

    def _keep_played(self):
        played, self.played = self.played, []
        if played and self.rt.recorder is not None and not self.rt.recorder.write_batch(played):
            log.info(self.rt.stop_recording(self.rt.recorder.error or lang.wire("unknown error")).english())

    def epoch(self):
        return "%s-%d" % (self._nonce, self.activations)

    def deactivate(self, reason, tell=True):
        if not self.active:
            return
        self.active = False
        # Once the loading screen is gone, only the panels of then still count.
        self._send_held("sent after all, it goes on locally", HOST_PANEL_OPS if self.loading is None else None)
        self._set_loading(None)
        self._forget_stream()
        self._borrow(())
        if self.pause is not None:
            self.rt.hooks.pause_remove(self.pause)
            self.pause = None
        if tell:
            self.rt.send_control(proto.HOST_PEER, "unready", reason=reason)
        log.info("Player: goes on locally (%s)" % reason)

    def _clear_inbox(self):
        self.inbox.clear()
        self.inbox_bytes = 0
        self.inbox_since = None
        self.last_batch = None

    def _travel(self, message):
        """The host's game travels: this one makes the same travel. Until it
        is on the new lot everything is local again, so the own game can
        leave the zone and load the new one."""
        try:
            zone_id = int(message.get("zone"))
            sim_ids = [int(sim_id) for sim_id in message.get("sims") or ()]
        except (TypeError, ValueError):
            log.warn("Player: host's travel unreadable: %s" % (message,))
            return
        log.info("Player: the host travels to zone %s with Sims %s" % (zone_id, sim_ids))
        self.deactivate("travel", tell=False)       # the host waits for us on the new lot
        self.travel_zone = zone_id
        try:
            self.rt.hooks.travel_here(zone_id, sim_ids)
        except Exception:
            log.exception("Player: travel could not be started here")
            self.travel_zone = None
            self.rt.send_control(proto.HOST_PEER, "unready", reason="travel not started")
            self.rt.notify("The host's travel could not start in your game. Please travel to the same lot yourself.")

    # ---------------- hooks

    def on_send(self, session_id, msg_id, data):
        # Until the world is loaded everything stays local, otherwise the
        # client could not finish its own loading. Afterwards the local
        # simulation is muted; only the host's stream reaches the C++ client
        # (through gamehooks.raw_send, which bypasses this hook).
        if not self.active:
            if self.travel_zone is not None and msg_id == self.rt.hooks.ids().travel:
                log.info("Player: the own game travels: %s" % (self.rt.hooks.travel_info(data),))
            return True
        if self.loading is not None:
            # Only the own world's changes are held back (the host's world
            # replaces it); what finishes the loading must get through.
            if msg_id != self.rt.hooks.ids().view_update:
                return True
            try:
                kept, dropped = pbwire.filter_operations(
                    data, lambda op: pbwire.operation_type(op) in EARLY_PASS_OPS)
            except Exception:
                kept, dropped = b"", 1
            if not dropped:
                return True
            self.rt.stats["local_suppressed"] += 1
            self.held.append(bytes(data))
            if kept:
                self.rt.hooks.raw_send(session_id, msg_id, kept)
            return False
        if msg_id in self.rt.hooks.ids().host_only:
            return True     # save progress/lock, options, cheat status of this very instance
        self.rt.stats["local_suppressed"] += 1
        return False

    def on_local_command(self, spec, args, account):
        """Returns True to keep the local game from executing the command."""
        if not self.active or self.loading is not None:
            return None     # in the loading screen the game's own commands finish the loading
        name = self.rt.hooks.command_name(spec, self.rt.clock())
        if name is None:
            if self.rt.throttle.ok("unknown_spec"):
                log.warn("Player: command without a known name runs locally")
            return None
        verdict = rules.client_verdict(name)
        if verdict == rules.LOCAL:
            return None
        if verdict == rules.DROP:
            self.rt.stats["commands_blocked"] += 1
            if name not in self.blocked_told:
                self.blocked_told.add(name)
                log.info("Player: '%s' only works at the host in multiplayer" % name)
                if name not in rules.SILENT_NAMES:
                    self.rt.notify("That only works at the host in multiplayer (%s).", name)
            return True
        if name == "live_drag.start":
            self._picked_up(args)
        elif name == "live_drag.end":
            moved = self._moved(args)
            if moved is not None:
                name, args = wire.DROP_COMMAND, (moved,)
        elif name == photos.COMMAND:
            args, pictures = self.rt.photos.share(args)
            for number, data in pictures:        # ahead of the command that makes the photo
                self.rt.send_photo(proto.HOST_PEER, number, data)
        self._send_command(name, args)
        return True

    def _picked_up(self, args):
        try:
            obj_id = int(str(args[0]), 0)
        except (IndexError, ValueError):
            return
        self.drag_from[obj_id] = self.rt.hooks.place_of_object(obj_id)

    def on_buy(self, name, original, args):
        """Handler "buy": the own buy mode's calls (gamehooks._BUY_CALLS). They
        run here as well, but what they change is muted; the host does it for
        real and the stream brings it back."""
        if name in ("c_api_buildbuy_session_begin", "c_api_buildbuy_session_end"):
            self.in_buy = name.endswith("begin")
            self.buy_own.clear()
            if self.active:
                log.info("Player: buy mode %s" % ("opened" if self.in_buy else "closed"))
            return original(*args)
        if not self.active or not self.rt.world_ready or not self.in_buy:
            return original(*args)
        hooks = self.rt.hooks
        if name in wire.STOCK_CALLS:
            result = original(*args)
            if not self.stocking:
                try:
                    self._stock_step(int(args[2]), name == wire.STOCK_CALLS[0])
                except Exception:
                    log.exception("Player: household inventory, %s not understood" % (args,))
            return result
        if name == "c_api_modify_household_funds":
            self._buy_step(["funds", int(args[0]), int(args[2])])
            return True     # the money comes from the host
        if name == "c_api_reset_object":
            # SEEN IN THE GAME (16.12.): the object already stands at its new place here.
            result = original(*args)
            self.buy_reset.add(hooks.object_id_of(args[1]))
            return result
        result = original(*args)
        try:
            if name == "c_api_create_object":
                if result is not None:
                    source = args[5] if len(args) > 5 else 0
                    self.buy_new[int(result.id)] = ["create", int(result.id), int(args[1]), int(args[3] or 0),
                                                    int(args[4] or 0), int(source or 0)]
            elif name == "c_api_destroy_object":
                obj_id = hooks.object_id_of(args[1])
                if self.buy_new.pop(obj_id, None) is None:
                    self._buy_step(["destroy", obj_id])
            elif name == "set_definition":
                obj_id, look = int(args[0].id), int(args[1])
                if obj_id in self.buy_new:
                    self.buy_new[obj_id][2] = look       # not placed yet: bought in this colour
                else:
                    self._buy_step(["look", obj_id, look])
            else:
                obj_id = int(args[1])
                surface, transform = hooks.numbers_of(args[2], args[3])
                parent_id, parent_type, slot_hash = 0, [0, 0], 0
                if name == "c_api_set_object_location_ex":
                    parent_id, slot_hash = int(args[4] or 0), int(args[6] or 0)
                    parent_type = [int(v) for v in args[5]] if args[5] else []
                created = self.buy_new.pop(obj_id, None)
                if created is not None:
                    self._buy_step(created)
                self._buy_step(["place", obj_id, surface, transform, parent_id, parent_type, slot_hash])
        except Exception:
            if self.rt.throttle.ok("buy"):
                log.exception("Player: buy mode call %s not understood %s" % (name, args))
        return result

    def _stock_step(self, obj_id, added):
        if not added:
            self._buy_step(["take", obj_id])
            return
        # SEEN IN THE GAME (16.12.): putting something away is a destroy, then this. The host must not destroy it.
        for step in self.buy_steps:
            if step == ["destroy", obj_id]:
                step[:] = ["store", obj_id, ""]
                return
        saved = self.rt.hooks.stock_data(obj_id)       # nothing of the world (bought into it, a sale undone)
        if saved is None or len(saved) > MAX_STOCK_DATA:
            log.warn("Player: %s went into the household inventory, the host learns nothing of it" % obj_id)
            return
        self._buy_step(["store", obj_id, saved])

    def _stock(self, things, gone):
        """What changed in the host's household inventory; what this player did itself is there already."""
        self.stocking = True
        try:
            added, removed = self.rt.hooks.change_stock([(int(i), str(saved)) for i, saved in things],
                                                        [int(i) for i in gone])
            if added or removed:
                log.info("Player: household inventory as at the host: %d in, %d out" % (added, removed))
        except Exception:
            log.exception("Player: household inventory could not be made like the host's")
        finally:
            self.stocking = False

    def _buy_step(self, step):
        self.buy_steps.append(step)

    def _send_buy(self):
        """Once a tick: what the own buy mode did, for the host, in one command."""
        for obj_id in sorted(self.buy_reset):
            now = self.rt.hooks.location_of(obj_id)
            if now is None:
                log.warn("Player: buy mode moved %s, the own game does not know it: "
                         "the host learns nothing of it" % obj_id)
                continue
            log.info("Player: buy mode moved %s to %s" % (obj_id, now))
            self.buy_steps.append(["move", obj_id] + now)
        self.buy_reset = set()
        steps, self.buy_steps = self.buy_steps, []
        while steps:
            part, steps = steps[:wire.MAX_BUY_STEPS], steps[wire.MAX_BUY_STEPS:]
            log.info("Player: buy mode to the host: %s" % ", ".join(
                "%s %s" % (s[0], s[1]) for s in part))
            self._send_command(wire.BUY_COMMAND, (wire.encode_buy(part),))
            self.buy_own.update(s[1] for s in part if s[0] == "move")
            self.buy_made[self.cmd_seq] = [s[1] for s in part if s[0] == "create"]
            while len(self.buy_made) > 50:
                self.buy_made.pop(min(self.buy_made))

    def on_drop(self, args):
        """An object was dropped in the world. Returns True to leave it to the host."""
        if not self.active:
            return False
        self._send_command(wire.DROP_COMMAND, (wire.encode_drop(*self.rt.hooks.describe_drop(args)),))
        return True

    def _note_drag(self, msg_id, data):
        """What the host answers while something is dragged."""
        if self.rt.clock() > self.drag_until:
            return               # reading every message would slow the stream down
        numbers = self.rt.hooks.ids()
        if msg_id == numbers.view_update and len(data) < 65536:
            found = [t for t in self.rt.hooks.op_types(data) if t in numbers.drag_ops]
            if found:
                log.info("Player: answer to the drag: %s (168 start, 169 end, 170 cancel)" % found)

    def _destroy_local(self, obj_ids):
        gone = self.rt.hooks.destroy_local(obj_ids)     # the client is told too, past _play
        if self.shown is not None:
            self.shown.gone(gone)
        return gone

    def _lend(self, things, gone):
        """Copies of what only the host's world has, so that the own buy mode can move and sell it (SEEN IN THE
        GAME, 16.12.: without one it puts the object back without a word). They never reach the screen."""
        removed = []
        try:
            removed = self._destroy_local([int(i) for i in gone])
        except Exception:
            log.exception("Player: objects the host removed stay here")
        self.lent.difference_update(int(i) for i in gone)
        made = 0
        for thing in things:
            try:
                obj_id = int(thing[0])
                if obj_id in self.borrowed or self._knows(obj_id):
                    continue
                place = _place(thing)
                if place is not None and self.rt.hooks.lend_object(obj_id, int(thing[1]), int(thing[2]), place):
                    self.lent.add(obj_id)
                    made += 1
            except Exception:
                if self.rt.throttle.ok("lend"):
                    log.exception("Player: copy of %s not created" % (thing,))
        if made or removed:
            log.info("Player: %d objects of the host ready for the buy mode, %d removed" % (made, len(removed)))

    def _borrow(self, things):
        """The host tells what this player drags now. The game can only let go
        of something its own frozen world knows as well."""
        wanted = dict((int(thing[0]), thing) for thing in things)
        for obj_id in [i for i in self.borrowed if i not in wanted]:
            self.borrowed.discard(obj_id)
            try:
                self.rt.hooks.return_object(obj_id)
            except Exception:
                log.exception("Player: borrowed object %s was not removed" % obj_id)
        for obj_id, thing in wanted.items():
            if obj_id in self.borrowed or self._knows(obj_id):
                continue
            try:
                lent = self.rt.hooks.lend_object(obj_id, int(thing[1]), int(thing[2]), _place(thing))
            except Exception:
                log.exception("Player: object %s (kind %s) could not be borrowed" % (obj_id, thing[1]))
                continue
            if lent:
                self.borrowed.add(obj_id)
                self.drag_from[obj_id] = _place(thing)
            log.info("Player: object %s (kind %s) borrowed: %s" % (obj_id, thing[1], "yes" if lent else "no"))

    def _moved(self, args):
        """A drag that ends without a target: if the object stands somewhere
        else in the own world now, the drop for the host, else None.
        VERIFIED: moving an object within the world, the program moves it
        itself and only sends live_drag.end <id> 0 2, which leaves it where it
        was at the host."""
        try:
            obj_id, target, system = int(str(args[0]), 0), int(str(args[1]), 0), int(str(args[2]), 0)
        except (IndexError, ValueError):
            return None
        before = self.drag_from.pop(obj_id, None)
        if target or system != LIVE_DRAG_BUILD_BUY:
            return None
        place = self.rt.hooks.place_of_object(obj_id)
        if place is None or _same_place(place, before):
            return None
        log.info("Player: %s moved in the world, the host gets the place" % obj_id)
        return wire.encode_drop(obj_id, place[0], place[1], 0, None, 0)

    def _knows(self, obj_id):
        try:
            return self.rt.hooks.knows_object(int(str(obj_id), 0))
        except ValueError:
            return False

    def _send_command(self, name, args):
        self.cmd_seq += 1
        self.cmd_sent[self.cmd_seq] = (self.rt.clock(), name)
        if name == "interactions.choices":
            self.menu_asked = [self.rt.clock(), None]
        while len(self.cmd_sent) > 200:
            self.cmd_sent.pop(min(self.cmd_sent))
        text = command_text(name, args)
        if name == wire.DROP_COMMAND or name.startswith("live_drag."):
            obj_id = args[0][1:].split(",")[0] if name == wire.DROP_COMMAND else args[0] if args else "0"
            self.drag_until = self.rt.clock() + 15.0
            text += " (known locally: %s)" % ("yes" if self._knows(obj_id) else "no")
        log_command(self.rt, "Player: sent", name, text, joined=True)
        if self.rt.recorder is not None and not name.startswith(ROUTINE_PREFIXES):
            self.rt.recorder.write_command(text)
        try:
            payload = wire.encode_command(self.cmd_seq, name, args)
        except wire.WireError:
            return
        if not self.rt.send(proto.HOST_PEER, proto.CH_COMMAND, payload) and self.rt.throttle.ok("cmd_send"):
            log.warn("Player: command '%s' could not be sent" % name)
        self.rt.stats["commands_forwarded"] += 1

    def _menu_id(self):
        return self.rt.hooks.ids().values["MSG_PIE_MENU_CREATE"]

    def _menu_shown(self):
        """The host's menu goes into the own client now: how long since the click,
        and how much of it the menu spent on the way and waiting here."""
        clicked, arrived = self.menu_asked
        self.menu_asked = None
        now = self.rt.clock()
        millis = int(round((now - clicked) * 1000))
        way = int(round(((arrived or now) - clicked) * 1000))
        text = "Player: menu shown %d ms after the click (there from the host after %d ms, waited here %d ms)" % (
            millis, way, millis - way)
        (log.warn if millis > SLOW_PING else log.info)(text)

    def _command_done(self, message):
        sent = self.cmd_sent.pop(message.get("seq"), None)
        if sent is None:
            return
        millis = int((self.rt.clock() - sent[0]) * 1000)
        text = "Player: '%s' at the host %s after %d ms (%s ms there)" % (
            sent[1], message.get("result", "?"), millis, message.get("ms", "?"))
        (log.warn if millis > SLOW_PING else log.info)(text)
        made = self.buy_made.pop(message.get("seq"), [])
        if sent[1] == wire.BUY_COMMAND and message.get("result") != wire.DONE:
            self.buy_own.clear()                # no answer comes
            # The host did none of it: what this game made for it goes again (nobody saw it, the output is muted).
            gone = self._destroy_local(made)
            log.warn("Player: buy mode refused by the host (%s), removed here: %s" % (message.get("result"), gone))
            self.rt.notify("That does not work: %s",
                           lang.Received(str(message.get("result", "")).replace(wire.REFUSED, "")))

    # ---------------- from the host

    def on_control(self, message):
        kind = message["t"]
        if kind == "hello":
            if self.active:
                problem = save_mismatch(message.get("save") or {}, self.rt.hooks.save_info())
                if problem:
                    self.rt.notify("%s Please load the same save as the host.", lang.Received(problem))
                if message.get("req"):
                    # the host (re)loaded its world: start over
                    self._forget_stream()
                    self._announce()
            elif message.get("req") and self.rt.world_ready and self.travel_zone is not None:
                log.info("Player: the host has arrived already, this game is still on its way")
            elif message.get("req") and self.rt.world_ready:
                # The host is back in a world (after "host_away", a refusal, ...).
                # Not while this game is still on its way: it announces itself
                # once it has loaded the new lot.
                problem = save_mismatch(message.get("save") or {}, self.rt.hooks.save_info())
                if problem:
                    self.rt.notify("The host is back in the game. %s Please load the same save as the host.",
                                   lang.Received(problem))
                else:
                    self._activate()
        elif kind == "assign":
            if not self.active:
                return
            if message.get("accepted") and not self.accepted:
                self.accepted = True
                self.expect_seq = int(message.get("seq") or 0)
                self.desynced = False
                self._clear_inbox()
            self.sim_id = message.get("sim_id")
            self.sim_name = message.get("sim_name") or ""
            if self.sim_id is not None:
                try:
                    self.rt.hooks.inject_active_sim(int(self.sim_id))
                except Exception:
                    log.exception("Player: active Sim could not be set")
                if message.get("shared"):
                    self.rt.notify("You now control: %s. (Somebody else controls this Sim too right now.)",
                                   self.sim_name or self.sim_id)
                else:
                    self.rt.notify("You now control: %s.", self.sim_name or self.sim_id)
            else:
                self.rt.notify("The host has no Sim free for you. You are watching.")
            if message.get("dirty"):
                self.rt.notify("Careful: the host played before you were ready. Your world may differ. "
                               "Best: the host saves, everybody loads the save again.")
        elif kind == "drag":
            if self.active:
                self._borrow(message.get("things") or ())
        elif kind in ("lend", "stock"):
            if self.active:
                self.lend_inbox.append(message)
        elif kind == "photo":
            self.rt.take_photo(message, "the host")
        elif kind == "travel":
            if self.active:
                self._travel(message)
        elif kind == "done":
            self._command_done(message)
        elif kind == "copied":
            if self.active:
                self.copy_seq = int(message.get("seq") or 0)
                if self.loading is None:
                    self.held = []          # it came after the loading screen had given up
        elif kind == "refused":
            self.rt.notify("The host does not let you play: %s", lang.Received(message.get("reason", "")))
            self.deactivate("refused by the host")
        elif kind == "bye":
            self.rt.notify("The host ended the session.")
            self.deactivate("host ended")
        elif kind == "host_away":
            if self.active:
                self.rt.notify("The host left their world (travel, main menu or end of the game). Your game "
                               "goes on locally until the host has loaded a save again.")
                self.deactivate("host left the world")
        elif kind == "note":
            self.rt.notify(lang.Received(message.get("text", "")))
        elif kind == "saving":
            self.host_saving = True
        elif kind == "look":
            self.look = message.get("id")
        elif kind == "ping":
            self.rt.send_control(proto.HOST_PEER, "pong", id=message.get("id"))
        elif kind == "pong":
            self.rt.on_pong(proto.HOST_PEER, message)

    def on_stream(self, data):
        if not (self.active and self.accepted):
            self.rt.stats["stream_ignored"] += 1
            return
        try:
            seq, records = wire.decode_batch(data)
        except wire.WireError as exc:
            self._desync("damaged packet (%s)" % exc)
            return
        if self.expect_seq is not None and seq != self.expect_seq:
            self._desync("packet %d expected, %d received" % (self.expect_seq, seq))
        self.expect_seq = (seq + 1) & 0xFFFFFFFF
        now = self.rt.clock()
        if self.last_batch is not None and now - self.last_batch > BEHIND_WARN:
            if self.host_saving:
                log.info("Player: the host saved, nothing came for %.1f s" % (now - self.last_batch))
            else:
                log.warn("Player: nothing came from the host for %.1f s" % (now - self.last_batch))
        self.last_batch = now
        self.host_saving = False
        if self.menu_asked is not None and self.menu_asked[1] is None and any(
                msg_id == self._menu_id() for msg_id, _data in records):
            self.menu_asked[1] = now
        for record in records:
            self.inbox.append(record)
            self.inbox_bytes += len(record[1])
        self.rt.stats["batches_in"] += 1
        if len(self.inbox) > INBOX_MAX_MESSAGES or self.inbox_bytes > INBOX_MAX_BYTES:
            self._clear_inbox()
            self._desync("backlog too large, messages dropped")

    def _desync(self, why):
        log.error("Player: data stream broken: %s" % why)
        self.rt.stats["stream_gaps"] += 1
        if not self.desynced:
            self.desynced = True
            self.rt.send_control(proto.HOST_PEER, "gap", why=why)
            self.rt.notify("Data from the host got lost. Your game is out of sync. "
                           "Best: the host saves, everybody loads anew.")

    def tick(self):
        self._keep_played()
        if self.lend_inbox and self.active and self.rt.world_ready:
            inbox, self.lend_inbox = self.lend_inbox, []
            for message in inbox:
                change = self._stock if message.get("t") == "stock" else self._lend
                change(message.get("things") or (), message.get("gone") or ())
        if self.buy_steps or self.buy_reset:
            if self.active:
                self._send_buy()
            else:
                self.buy_steps, self.buy_reset = [], set()
        if self.look is not None and not self.inbox and self.loading is None:
            # Only once all that came before the question is played in: else what just moved would differ.
            self.rt.send_control(proto.HOST_PEER, "seen", id=self.look, **testchannel.seen(self.rt))
            self.look = None
        if not self.inbox:
            return
        if not self.active:
            self._clear_inbox()
            return
        if self.loading == LOAD_WAITING:
            return      # played in at once when the sims hit their marks (copy_apply)
        deadline = self.rt.budget_clock() + INJECT_BUDGET
        for count in range(INJECT_MAX):
            if not self.inbox:
                break
            msg_id, data = self.inbox.popleft()
            self.inbox_bytes -= len(data)
            if msg_id == self._menu_id() and self.menu_asked is not None:
                self._menu_shown()
            self._note_drag(msg_id, data)
            if self.in_buy and msg_id == self.rt.hooks.ids().view_update:
                self._note_moved(data)
            self._play(msg_id, data)
            if count % 16 == 15 and self.rt.budget_clock() > deadline:
                break
        now = self.rt.clock()
        if not self.inbox:
            if self.inbox_since is not None and now - self.inbox_since > BEHIND_WARN:
                log.info("Player: backlog cleared after %.1f s" % (now - self.inbox_since))
            self.inbox_since = None
        elif self.inbox_since is None:
            self.inbox_since = now
        elif now - self.inbox_since > BEHIND_WARN and self.rt.throttle.ok("behind"):
            log.warn("Player: %.1f s behind, %d messages waiting" % (
                now - self.inbox_since, len(self.inbox)))

    def _note_moved(self, data):
        """While the own buy mode is open: what somebody else moves may be in the player's hand, the program does not
        say. The host shows it anew (gamehooks.renew_objects)."""
        try:
            reset = set(pbwire.entry_object_id(entry) for op, entry in pbwire.view_update_operations(data)
                        if pbwire.operation_type(op) == OP_RESET)
        except pbwire.WireError:
            return
        reset.discard(None)
        if reset & self.buy_own:
            self.buy_own -= reset           # what stands on an object is reset along with it
        elif reset:
            self.rt.send_control(proto.HOST_PEER, "renew", ids=sorted(reset))

    def status_lines(self):
        return [Text("Player: %s, let in by the host: %s, Sim: %s",
                     Text("local game halted") if self.active else Text("local (not in multiplayer yet)"),
                     yes_no(self.accepted), self.sim_name or "-"),
                Text("  played in = %d, failed = %d, backlog = %d, gaps = %d, commands sent = %d",
                     self.rt.stats["injected"], self.rt.stats["inject_failed"], len(self.inbox),
                     self.rt.stats["stream_gaps"], self.rt.stats["commands_forwarded"])]
