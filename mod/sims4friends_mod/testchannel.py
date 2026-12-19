"""Test channel: a test tool asks the running game, through the launcher
(frames of kind Test on the local link). Only while the launcher's developer
switch SIMS4FRIENDS_TEST_CHANNEL is set (Session.test_channel); a tool never
talks to another PC. JSON both ways; the answer has the request's "id", and
"error" if it could not be done. Answers are for tools: English, never
translated.

    {"get": "state"}                -> role, world (loaded?), zone, money, time, sims, object ids ...; "shown": the
                                       ids of all objects the client has (world, inventories, props); at a host
                                       "clock" (does it run?) and "windows": the game's questions still open,
                                       [number, kind, the players asked]
    {"get": "objects", "ids": [..]} -> "objects": [id, definition, [x, y, z]] of what stands free in the world;
                                       without "ids" all of it
    {"get": "queues", "ids": [..]}  -> "queues": sim id -> [place, kind, number, name] of what the Sim runs
                                       ("runs") and has queued ("queued"); kind as in a menu entry, number as in the queue messages. Without
                                       "ids" the household's Sims
    {"get": "sims"}                 -> "sims": [id, name, facts] of every Sim that is there, also hidden ones;
                                       facts: household, hidden, situations
    {"get": "hooks"}                -> "hooks": which of the mod's hooks into the game are set, which were missing
                                       (with the reason), how often each failed, which are listened to
    {"get": "events", "kinds": [..], "seconds": n}
                                    -> for n seconds (at most EVENTS_MAX) the mod sends a frame without "id" for
                                       each "command" (who, text), "window" (window: its kind, number, sims, players) and
                                       "message" (to: a player's number or None for all, msg, bytes, ops) as
                                       it happens: {"event": kind, ...}. No kinds: off. Costs in every tick,
                                       so never on by itself
    {"get": "compare"}              -> host only: "players": name -> where what that player's client was given
                                       differs from the host's world, "same": nothing differs anywhere.
                                       Per player: "only_host" [id, definition], "only_player" [id],
                                       "place" [id, host's, player's], "money" [host's, player's],
                                       "queue" [sim, number]: an entry in a Sim's queue the client still has
                                       and the host's Sim neither runs nor has queued,
                                       "stream" (gaps, messages the client did not take, unread ones),
                                       or "off" (that player's switch is off) or "error". Also "zone", "clock"
                                       and "windows" as in the state.
    {"do": "buy", "steps": [..]}    -> what a buy mode does (buying, moving, selling), steps as in
                                       wire.encode_buy; "done": what happened
    {"do": "command", "text": ".."} -> a command of the game as the host player's own, as typed into the cheat
                                       console (without the keyboard, and at once); "done": what it returned

Reading always works, also in a round of real players. "do" changes the world,
so only at a host and only while nobody else is in the session, or the others
are a test's script (Session.simulated).

Looking back: a host with the switch on records its stream by itself as soon as a player is ready
(sims4friends.record), so that after a fault nobody has to have started a recording first; a player records what
is played into its client. tools/gametest/lookback.py reads both.

A player's own world stands still during a round: what its client shows is
what the host sent. So at a player the mod keeps a table of that (Shown), and
state, objects and the comparison come from it. It says what the client was
given, not what it drew. The table lives as long as the world is loaded; what
the own game shows its client while it goes on locally in between is not in it.
"""
import struct

from . import log
from . import pbwire
from . import proto
from . import wire

COMPARE_WAIT = 5.0          # seconds the host waits for the players' answers to a comparison
PLACE_TOLERANCE = 0.05      # places travel as 32 bit floats
EVENTS = ("command", "window", "message")
EVENTS_MAX = 300.0          # seconds a tool may have events sent
UI_UPDATE = 16              # the operation that carries a message for the interface
# VERIFIED on a player's recording of a round (18.12.): the kinds of UI_UPDATE (op field 3) about a Sim's queue.
QUEUE_VIEW, QUEUE_ADD, QUEUE_UPDATE, QUEUE_REMOVE, QUEUE_EMPTY = 22, 23, 24, 25, 26
QUEUE_OWN = 1 << 63         # entries the game makes up for the interface (routing: 2**64 - 2) have no interaction


class Refused(Exception):
    pass


def _first(buf, number):
    """The first field with this number in a message, None if there is none (or no message)."""
    if buf is not None:
        for found, _wire_type, value, _start, _end in pbwire.fields(buf):
            if found == number:
                return value
    return None


def _place(location):
    """[x, y, z] out of the data of a SET_LOCATION; None for what stands on something else.
    VERIFIED on a recording of the game (17.12., an armchair bought and moved twice): field 1 the transform, in it
    field 1 the place (x, y, z as 32 bit floats), field 6 the routing surface. ASSUMED: field 5 is the parent (0 in
    everything recorded standing on the ground)."""
    if _first(location, 6) is None or _first(location, 5):
        return None
    place = [0.0, 0.0, 0.0]
    for number, _wire_type, value, _start, _end in pbwire.fields(_first(_first(location, 1), 1) or b""):
        if 1 <= number <= 3:
            place[number - 1] = struct.unpack("<f", bytes(value))[0]
    return place


def changes(data):
    """What one ViewUpdate says about objects and money, in its order: (kind, object id, value). The value is the
    place of a SET_LOCATION, (definition, place) of an OBJECT_CREATE, the new balance of a SET_MONEY (its id is the
    household's: the game also sends the money of other households, seen on Dec 18 after the host's travel map).
    VERIFIED on recordings of the game (17.12.): OBJECT_CREATE data field 2 holds the object's first operations (its
    SET_LOCATION among them), field 3 the definition; SET_MONEY data field 1 is the new balance (9998 after -160,
    10126 after +128)."""
    for op, entry in pbwire.view_update_operations(data):
        kind = pbwire.operation_type(op)
        if kind == pbwire.SET_MONEY:
            yield kind, pbwire.entry_target(entry)[1], _first(_first(op, 2), 1)
            continue
        if kind not in (pbwire.OBJECT_CREATE, pbwire.OBJECT_DELETE, pbwire.SET_LOCATION):
            continue
        manager, obj_id = pbwire.entry_target(entry)
        if manager != pbwire.MGR_OBJECT or obj_id is None:
            continue
        if kind == pbwire.OBJECT_DELETE:
            yield kind, obj_id, None
        elif kind == pbwire.SET_LOCATION:
            yield kind, obj_id, _place(_first(op, 2))
        else:
            place = None
            for _number, _wire_type, first, _start, _end in pbwire.fields(_first(_first(op, 2), 2) or b""):
                if pbwire.operation_type(first) == pbwire.SET_LOCATION:
                    place = _place(_first(first, 2))
            yield kind, obj_id, (_first(_first(op, 2), 3), place)


def queue_changes(data):
    """What one ViewUpdate says about the Sims' queues, in its order: (kind, sim id, numbers of the interactions).
    VERIFIED on a player's recording of a round (18.12.), data = op field 2: EMPTY is field 1 the Sim; ADD and UPDATE
    field 1 the Sim and field 2 the entries, each with its number in field 1; REMOVE field 1 the Sim and field 2 the
    numbers, packed; VIEW (the whole queue anew, after EMPTY when a player gets ready) is all of ADD inside field 1."""
    for op, _entry in pbwire.view_update_operations(data):
        if pbwire.operation_type(op) != UI_UPDATE:
            continue
        kind, body = _first(op, 3), _first(op, 2)
        if kind == QUEUE_VIEW:
            body = _first(body, 1)
        elif kind not in (QUEUE_ADD, QUEUE_UPDATE, QUEUE_REMOVE, QUEUE_EMPTY):
            continue
        numbers = []
        for number, wire_type, value, _start, _end in pbwire.fields(body or b""):
            if number != 2:
                continue
            if kind != QUEUE_REMOVE:
                numbers.append(_first(value, 1))
            elif wire_type == pbwire.WT_VARINT:
                numbers.append(value)
            else:
                packed, pos = bytes(value), 0
                while pos < len(packed):
                    found, pos = pbwire.read_varint(packed, pos)
                    numbers.append(found)
        yield kind, _first(body, 1), numbers


class Shown(object):
    """Player role: what this game's client was given to show, object id -> place ([x, y, z], None on or in
    something), the money, and the entries in the Sims' queues (queues: sim id -> numbers; the own game's for the
    household until the host empties and sends them, which it does when this player gets ready). It follows the
    messages, not the screen: an entry the client keeps although its removal came is not in it. Starts with the own
    world when "ready" goes to the host (view: gamehooks.world_snapshot
    of that moment), from then on follows what the host sends. Objects are all the client has: also what is in
    inventories and the props Sims hold (gamehooks.objects_shown)."""

    def __init__(self, hooks, view):
        self.places = dict((int(obj_id), None) for obj_id in hooks.objects_shown())
        for thing in hooks.lend_things(sorted(self.places)):
            self.places[thing[0]] = thing[3][1][:3]
        self.money = view.get("money")
        self.household = view.get("household")      # whose money that is
        self.queues = dict((sim_id, set(entry[2] for entry in entries)) for sim_id, entries in hooks.queues().items())
        self.unread = 0             # messages of the host this table could not follow

    def note(self, data):
        """One ViewUpdate that goes to the client."""
        try:
            for kind, obj_id, value in changes(data):
                if kind == pbwire.SET_MONEY:
                    if obj_id == self.household:
                        self.money = value
                elif kind == pbwire.OBJECT_DELETE:
                    self.gone((obj_id,))
                elif kind == pbwire.OBJECT_CREATE:
                    self.places[obj_id] = value[1]
                elif obj_id in self.places:
                    self.places[obj_id] = value
            for kind, sim_id, numbers in queue_changes(data):
                if kind in (QUEUE_VIEW, QUEUE_EMPTY):
                    self.queues[sim_id] = set(numbers)
                elif kind == QUEUE_REMOVE:
                    self.queues.setdefault(sim_id, set()).difference_update(numbers)
                else:
                    self.queues.setdefault(sim_id, set()).update(numbers)
        except Exception:           # never in the way of the message itself (ClientCtl._play)
            self.unread += 1

    def gone(self, obj_ids):
        for obj_id in obj_ids:
            self.places.pop(obj_id, None)


def tell(rt, kind, **fields):
    """Something happened that a tool may have asked to be told (get events): a frame to the launcher, if so."""
    if rt.events is None or kind not in rt.events[0]:
        return
    if rt.clock() > rt.events[1]:
        rt.events = None
        return
    if rt.link.crowded():       # the players' stream shares the queue and comes first
        return
    rt.link.send(proto.json_frame(proto.KIND_TEST, dict(fields, event=kind)))


def tell_message(rt, to, msg_id, data):
    """A message of the game on its way to a player (to None: to all, or into the own client)."""
    if rt.events is not None:
        tell(rt, "message", to=to, msg=msg_id, bytes=len(data),
             ops=rt.hooks.op_types(data) if msg_id == rt.hooks.ids().view_update else [])


def seen(rt):
    """Player role: the answer to the host's "look" (the fields of the control message "seen")."""
    shown = rt.client.shown
    if shown is None:
        return {"off": True}
    return {"objects": [[obj_id, shown.places[obj_id]] for obj_id in sorted(shown.places)], "money": shown.money,
            "queues": [[sim_id, sorted(numbers)] for sim_id, numbers in sorted(shown.queues.items()) if numbers],
            "stream": {"gaps": rt.stats["stream_gaps"], "not_taken": rt.stats["inject_failed"],
                       "unread": shown.unread}}


def _differences(mine, theirs):
    """Host role: where a player's "seen" differs from the host's world (_host_side)."""
    if theirs.get("off"):
        return {"off": True}
    places = dict((int(obj_id), place) for obj_id, place in theirs.get("objects") or ())
    out = {}
    only_host = sorted(mine["ids"] - set(places))
    if only_host:
        out["only_host"] = [[obj_id, mine["things"][obj_id][1] if obj_id in mine["things"] else None]
                            for obj_id in only_host]
    only_player = sorted(set(places) - mine["ids"])
    if only_player:
        out["only_player"] = only_player
    moved = []
    for obj_id in sorted(mine["things"]):
        here, there = mine["things"][obj_id][2], places.get(obj_id)
        if there is not None and max(abs(a - b) for a, b in zip(here, there)) > PLACE_TOLERANCE:
            moved.append([obj_id, here, there])
    if moved:
        out["place"] = moved
    if mine["money"] is not None and theirs.get("money") is not None and mine["money"] != theirs["money"]:
        out["money"] = [mine["money"], theirs["money"]]
    left = [[sim_id, number] for sim_id, numbers in theirs.get("queues") or () for number in numbers
            if number < QUEUE_OWN and number not in mine["queues"].get(sim_id, (number,))]
    if left:
        out["queue"] = left
    stream = dict((key, value) for key, value in (theirs.get("stream") or {}).items() if value)
    if stream:
        out["stream"] = stream
    return out


def _objects(rt, ids=None):
    """[id, definition, place] of what stands free in the world; at a player out of its table (no definition)."""
    shown = rt.client.shown if rt.role == proto.ROLE_CLIENT else None
    if shown is not None:
        return [[obj_id, None, place] for obj_id, place in sorted(shown.places.items())
                if place is not None and (ids is None or obj_id in ids)]
    return [[thing[0], thing[1], thing[3][1][:3]] for thing in rt.hooks.lend_things(ids)]


def _holding(rt):
    """Host role: the world, and what can hold a round up: whether the clock runs, and the game's questions still
    open."""
    names = rt.host.names
    return {"zone": rt.zone_id, "clock": bool(rt.hooks.clock_running()),
            "windows": [[str(number), window.kind, sorted(names.get(player, str(player)) for player in window.players)]
                        for number, window in sorted(rt.host.open_windows.items(), key=lambda item: str(item[0]))]}


def _compare(rt, request_id):
    """Host role: asks every ready player what its client was given. The answer to the tool follows when all
    have answered (on_seen) or COMPARE_WAIT is over (tick). -> the answer if there is nobody to ask."""
    _in_world(rt)
    if rt.role != proto.ROLE_HOST:
        raise Refused("only the host compares")
    if rt.compare is not None:
        raise Refused("a comparison is running")
    ready = [peer for peer in rt.host.peers.values() if peer.ready]
    names = [peer.name for peer in ready]
    waiting = dict((peer.id, peer.name if names.count(peer.name) == 1 else "%s (%d)" % (peer.name, peer.id))
                   for peer in ready)
    if not waiting:
        return dict(_holding(rt), players={}, same=True)
    rt.host.flush()         # what the players are asked about has to be on its way before the question
    rt.stats["compares"] += 1
    walkers = rt.hooks.walkers()
    mine = {"ids": set(rt.hooks.objects_shown()),
            "things": dict((thing[0], thing) for thing in _objects(rt) if thing[0] not in walkers),
            "money": rt.hooks.world_snapshot().get("money"),
            "queues": dict((sim_id, set(entry[2] for entry in entries))
                           for sim_id, entries in rt.hooks.queues().items())}
    rt.compare = {"id": request_id, "number": rt.stats["compares"], "mine": mine, "waiting": waiting, "players": {},
                  "deadline": rt.clock() + COMPARE_WAIT}
    for peer_id in sorted(waiting):
        rt.send_control(peer_id, "look", id=rt.compare["number"])
    return None


def on_seen(rt, peer, message):
    """Host role: a player's answer to "look"."""
    compare = rt.compare
    if compare is None or message.get("id") != compare["number"] or peer.id not in compare["waiting"]:
        return
    name = compare["waiting"].pop(peer.id)
    try:
        compare["players"][name] = _differences(compare["mine"], message)
    except Exception as exc:
        compare["players"][name] = {"error": "unreadable answer (%s: %s)" % (type(exc).__name__, exc)}
    if not compare["waiting"]:
        _finish(rt)


def tick(rt):
    """While a comparison waits: who does not answer in time is named."""
    if rt.clock() >= rt.compare["deadline"]:
        for name in rt.compare["waiting"].values():
            rt.compare["players"][name] = {"error": "no answer"}
        _finish(rt)


def _finish(rt):
    compare, rt.compare = rt.compare, None
    players = compare["players"]
    differs = sorted(name for name, found in players.items() if found)
    log.info("Test channel: comparison with %s: %s" % (
        ", ".join(sorted(players)), "differs at " + ", ".join(differs) if differs else "same"))
    rt.link.send(proto.json_frame(proto.KIND_TEST, dict(_holding(rt), id=compare["id"], players=players,
                                                        same=not differs)))


def on_request(rt, payload):
    """One request (the payload of a Test frame); its answer goes to the launcher, now or when it is there."""
    if rt.session is None or not rt.session.test_channel:
        return
    out = {"id": None}
    try:
        request = proto.parse_json(payload, "Test")
        out["id"] = request.get("id")
        found = _get(rt, request, out["id"]) if "get" in request else _do(rt, request)
        if found is None:
            return
        out.update(found)
    except (Refused, proto.ProtoError, wire.WireError, rt.hooks.BuyRefused) as exc:
        out["error"] = str(exc)
    except Exception as exc:
        log.exception("Test channel: request failed")
        out["error"] = "%s: %s" % (type(exc).__name__, exc)
    rt.link.send(proto.json_frame(proto.KIND_TEST, out))


def _in_world(rt):
    if not rt.world_ready:
        raise Refused("no world is loaded")


def _get(rt, request, request_id):
    what = request["get"]
    if what == "state":
        out = {"role": rt.role, "world": rt.world_ready, "zone": rt.zone_id}
        if rt.world_ready:
            out.update(rt.hooks.world_snapshot())
        shown = rt.client.shown if rt.role == proto.ROLE_CLIENT else None
        if shown is not None:
            out.update(money=shown.money, shown=sorted(shown.places))
        elif rt.world_ready:
            out["shown"] = sorted(rt.hooks.objects_shown())
        if rt.role == proto.ROLE_HOST and rt.world_ready:
            out.update(_holding(rt))
        return out
    if what == "objects":
        _in_world(rt)
        ids = request.get("ids")
        return {"objects": _objects(rt, None if ids is None else [int(i) for i in ids])}
    if what == "queues":
        _in_world(rt)
        ids = request.get("ids")
        found = rt.hooks.queues(None if ids is None else [int(i) for i in ids])
        return {"queues": dict((str(sim_id), entries) for sim_id, entries in found.items())}
    if what == "hooks":
        return {"hooks": rt.hooks.hooks_state()}
    if what == "events":
        kinds = [str(kind) for kind in request.get("kinds") or ()]
        unknown = [kind for kind in kinds if kind not in EVENTS]
        if unknown:
            raise Refused("unknown events: %s (there are %s)" % (", ".join(unknown), ", ".join(EVENTS)))
        seconds = min(float(request.get("seconds") or 30.0), EVENTS_MAX)
        rt.events = (frozenset(kinds), rt.clock() + seconds) if kinds else None
        return {"events": kinds, "seconds": seconds if kinds else 0}
    if what == "sims":
        _in_world(rt)
        return {"sims": rt.hooks.sims_there()}
    if what == "compare":
        return _compare(rt, request_id)
    raise Refused("unknown request: get %s" % (what,))


def _do(rt, request):
    what = request.get("do")
    if what not in ("buy", "command"):
        raise Refused("unknown request: do %s" % (what,))
    _in_world(rt)
    if rt.role != proto.ROLE_HOST:
        raise Refused("read only, this game is not the host")
    others = [peer.name for peer in rt.session.peers if peer.id != rt.my_id()]
    if others and not rt.session.simulated:
        raise Refused("read only, others are in the session: %s" % ", ".join(others))
    if what == "command":
        words = str(request.get("text") or "").split()
        closure = rt.hooks.command_closure(words[0], rt.clock()) if words else None
        if closure is None:
            raise Refused("unknown command: %s" % " ".join(words[:1]))
        log.info("Test channel: command: %s" % " ".join(words))
        return {"done": repr(rt.hooks.run_own(closure, words[1:]))}
    steps = wire.decode_buy([wire.encode_buy(request.get("steps"))])
    done = rt.hooks.buy_closure(steps)()
    log.info("Test channel: buy mode: %s" % done)
    return {"done": done}
