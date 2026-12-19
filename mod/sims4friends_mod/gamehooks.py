"""Everything that touches the game's own Python modules lives here.

Names and call orders marked VERIFIED were read from the game's bytecode
(docs/GAME_API.md), SEEN IN THE GAME was watched in a running game; everything
marked ASSUMED is a guess about native or runtime behaviour and is kept in one
small function each, so it can be corrected in one place.

Hook wrappers keep their state in a dict parked on `sys`, not in module
globals: a reload of this module therefore neither loses the originals nor
wraps anything twice.
"""
import sys
import types

from . import lang
from . import log
from . import pbwire
from . import windows

_STATE_ATTR = "_sims4friends_state"
_MARK = "_sims4friends_hook"
_ERROR_LIMIT = 200          # a handler failing this often is switched off
_REWRAP_LIMIT = 5
_throttle = log.Throttle(10.0)


def state():
    st = getattr(sys, _STATE_ATTR, None)
    if st is None:
        st = {
            "handlers": {},      # key -> callable, set by the runtime
            "hooks": set(),      # keys of the installed wrappers
            "pending": None,     # verdict of the command currently being dispatched
            "errors": {},        # key -> count
            "missing": {},       # key -> why the wrapper could not be installed
            "rewraps": 0,
            "commands": {},      # console command name -> callable(args, connection)
            "registered": set(), # console commands already given to the game
            "runtime": None,
            "link": None,
        }
        setattr(sys, _STATE_ATTR, st)
    return st


def set_handler(key, handler):
    handlers = state()["handlers"]
    if handler is None:
        handlers.pop(key, None)
        if key == "parse_args":
            state()["pending"] = None   # no stale veto once the role is left
    else:
        handlers[key] = handler


def _hook_error(st, key):
    """Own failure inside a hook: log, and give up on that handler if it keeps failing."""
    try:
        count = st["errors"].get(key, 0) + 1
        st["errors"][key] = count
        if count <= 5 or count % 50 == 0:
            log.exception("Hook '%s': internal error no. %d" % (key, count))
        if count >= _ERROR_LIMIT and key in st["handlers"]:
            st["handlers"].pop(key, None)
            log.error("Hook '%s' was switched off after %d errors." % (key, count))
    except Exception:
        pass


def hooks_state():
    """For the test channel: "set" (wrappers in place), "missing" (key -> why one could not be put in place),
    "errors" (key -> how often its own code failed), "active" (keys the runtime listens to just now)."""
    st = state()
    return {"set": sorted(st["hooks"]), "missing": dict(st["missing"]), "errors": dict(st["errors"]),
            "active": sorted(st["handlers"])}


# ------------------------------------------------------------------ installing

def _owner(module, name):
    """The class `name` of a game module, or with "" the module itself."""
    __import__(module)
    found = sys.modules[module]
    return getattr(found, name) if name else found


def _wrap(key, owner, attr, factory):
    """The one way a function of the game is replaced: owner.attr becomes
    factory(state, original), once per key. Wrappers stay for good (others may
    lie on top); without their handler they only call the original."""
    st = state()
    if key in st["hooks"]:
        return
    original = getattr(owner, attr)
    wrapper = factory(st, original)
    setattr(wrapper, _MARK, key)
    wrapper._sims4friends_original = original
    setattr(owner, attr, wrapper)
    st["hooks"].add(key)


def _install(hooks):
    """hooks: (key, module, class or "", attribute, wrapper factory). Each on
    its own: a game patch that renames one costs only that one. Returns how
    many are in place."""
    count = 0
    for key, module, owner, attr, factory in hooks:
        try:
            _wrap(key, _owner(module, owner), attr, factory)
            count += 1
            state()["missing"].pop(key, None)
        except Exception as exc:
            state()["missing"][key] = "%s: %s" % (type(exc).__name__, exc)
            if _throttle.ok(("hook", key)):
                log.warn("Hook '%s' is missing, the game has changed (%s: %s)" % (key, type(exc).__name__, exc))
    return count


# ------------------------------------------------------------------ wrappers
# Shape of every wrapper: no handler (idle) -> straight to the original.
# Only our own logic sits inside try/except; the original is called exactly
# once (or deliberately not at all), never from an except branch.

def _wrap_send(st, original):
    # H1. VERIFIED: omega.send(session_id, msg_id, data) is looked up as a
    # module attribute by Client.send_message on every call.
    def sims4friends_send(session_id, msg_id, data):
        handler = st["handlers"].get("send")
        if handler is None:
            return original(session_id, msg_id, data)
        verdict = True
        try:
            # False: not for the local client; bytes: the part that is for it
            verdict = handler(session_id, msg_id, data)
        except Exception:
            _hook_error(st, "send")
        if verdict is False:
            return None
        return original(session_id, msg_id, verdict if isinstance(verdict, bytes) else data)
    return sims4friends_send


def _wrap_tick(st, original):
    # H2. VERIFIED: game_services.on_tick() is empty in the game and called
    # first in c_api_server_tick. ASSUMED: also called in menus/loading.
    def sims4friends_on_tick(*args, **kwargs):
        handler = st["handlers"].get("tick")
        if handler is not None:
            try:
                handler()
            except Exception:
                _hook_error(st, "tick")
        return original(*args, **kwargs)
    return sims4friends_on_tick


def _wrap_parse_args(st, original):
    # H3a. VERIFIED: every invoke_command closure calls
    # parse_args(full_arg_spec, raw_args, _session_id) first.
    def sims4friends_parse_args(spec, args, account):
        handler = st["handlers"].get("parse_args")
        if handler is None:
            return original(spec, args, account)
        st["pending"] = None
        answer = None
        try:
            # The handler sees the raw arguments (and may forward them to
            # the host) before the local game tries to interpret them.
            answer = handler(spec, tuple(args), account)
        except Exception:
            _hook_error(st, "parse_args")
        if isinstance(answer, tuple):
            args = answer                          # run it, with these arguments
        if answer is not True:
            return original(spec, args, account)   # raises -> the command never runs, as without the mod
        try:
            result = original(spec, args, account)
        except Exception:
            # Forwarded command whose arguments only make sense on the host
            # (ids the local simulation does not know): not a local error.
            result = list(args)
        st["pending"] = True                       # veto the local execution
        return result
    return sims4friends_parse_args


def _wrap_command_available(st, original):
    # H3b. VERIFIED: called by the closure right after parse_args; a false
    # result makes the closure return without running the command.
    def sims4friends_is_command_available(command_type):
        if st["pending"] is None:
            return original(command_type)
        st["pending"] = None
        return False
    return sims4friends_is_command_available


def _wrap_world_ready(st, original):
    # H4. VERIFIED: Zone.on_loading_screen_animation_finished(self) restores
    # the clock; from here on the player really plays.
    def sims4friends_on_loading_screen_animation_finished(self, *args, **kwargs):
        result = original(self, *args, **kwargs)
        handler = st["handlers"].get("world_ready")
        if handler is not None:
            try:
                handler(self)
            except Exception:
                _hook_error(st, "world_ready")
        return result
    return sims4friends_on_loading_screen_animation_finished


def _wrap_teardown(st, original):
    # H6. VERIFIED: areaserver.c_api_request_client_disconnect calls
    # zone.on_teardown(client) (travel, main menu, quit); on_teardown sets
    # ZoneState.SHUTDOWN_STARTED first and then flushes the final messages to
    # the client, without a server tick in between. The handler therefore
    # runs BEFORE the original, so that flush is already handled as "world left".
    def sims4friends_on_teardown(self, *args, **kwargs):
        handler = st["handlers"].get("world_lost")
        if handler is not None:
            try:
                handler(self)
            except Exception:
                _hook_error(st, "world_lost")
        return original(self, *args, **kwargs)
    return sims4friends_on_teardown


# The game has one active Sim, the host player's, and shows some things only
# for that one. These three make up for it. Handler "players_sims" (host role):
# ids of all Sims a player controls right now, the host's included; empty if
# nobody else plays. Without a handler, or if anything fails, they do nothing.

def _players_sims(st):
    handler = st["handlers"].get("players_sims")
    if handler is None:
        return frozenset()
    try:
        return handler()
    except Exception:
        _hook_error(st, "players_sims")
        return frozenset()


def _sims_in(situation, sims):
    """SimInfos of a situation's participants that are among sims."""
    infos = [sim.sim_info for sim in situation.all_sims_in_situation_gen()]
    return [info for info in infos if info.id in sims]


def _is_medal_slam(slam, situation):
    for medal in ("gold", "silver", "bronze", "no_medal"):
        tuned = getattr(situation, "screen_slam_" + medal, None)
        # a reference to a snippet passes everything on to its value
        if tuned is not None and (tuned is slam or getattr(tuned, "value", None) is slam):
            return True
    return False


def _wrap_screen_slam(st, original):
    # H7. VERIFIED: ScreenSlam.send_screen_slam_message(sim_info, *tokens) is
    # silent if active_sim_only is set (the default) and the Sim is not the
    # client's active one; otherwise it is sent on the Sim's channel.
    # Promotions, skills, finished aspirations, medals of events.
    def sims4friends_screen_slam(self, sim_info, *args, **kwargs):
        sims = _players_sims(st)
        if not sims:
            return original(self, sim_info, *args, **kwargs)
        targets, forced = [sim_info], None
        try:
            situation = st.get("ending_situation")
            if situation is not None and _is_medal_slam(self, situation):
                # VERIFIED: addressed to the active Sim, whoever took part.
                targets = _sims_in(situation, sims) or targets
            if getattr(self, "active_sim_only", False) and any(t is not None and t.id in sims for t in targets):
                self.active_sim_only = False
                forced = True
        except Exception:
            _hook_error(st, "screen_slam")
            targets = [sim_info]
        try:
            for target in targets:
                original(self, target, *args, **kwargs)
        finally:
            if forced:
                self.active_sim_only = True
    return sims4friends_screen_slam


def _wrap_situation_end(st, original):
    # H8. VERIFIED: BaseSituation.on_remove sends the medal slam; subclasses
    # reach it through super().
    def sims4friends_on_remove(self, *args, **kwargs):
        before, st["ending_situation"] = st.get("ending_situation"), self
        try:
            return original(self, *args, **kwargs)
        finally:
            st["ending_situation"] = before
    return sims4friends_on_remove


def _wrap_goal_dialogs(st, original):
    # H9. VERIFIED: SituationGoal._display_goal_completed_dialogs makes the
    # active Sim the owner of the goal's notification and dialog and does
    # nothing else, so the active Sim is swapped for this one call.
    def sims4friends_goal_dialogs(self, *args, **kwargs):
        sims = _players_sims(st)
        client, owner = None, None
        try:
            own = active_sim_id()
            candidates = []
            if sims:
                goal_sim, situation = getattr(self, "_sim_info", None), getattr(self, "_situation", None)
                if goal_sim is not None and goal_sim.id in sims:
                    candidates = [goal_sim]
                elif situation is not None:
                    candidates = _sims_in(situation, sims)
            if candidates and own not in [c.id for c in candidates]:
                client, owner = local_client(), candidates[0]
        except Exception:
            _hook_error(st, "goal_dialogs")
            client = None
        if client is None:
            return original(self, *args, **kwargs)
        saved = client._active_sim_info
        st["own_sim"] = own              # what active_sim_id() keeps answering
        client._active_sim_info = owner
        try:
            return original(self, *args, **kwargs)
        finally:
            client._active_sim_info = saved
            st["own_sim"] = None
    return sims4friends_goal_dialogs


def _wrap_adventure_dialog(st, original):
    # H14. VERIFIED: AdventureMoment._get_dialog asks in the name of the Sim that acts (_sim). After a conversation
    # (Growing Together: "Does this mean that … likes affection?") the answer gives its trait to the other one,
    # though: AddTraitLootOp with the subject TargetSim. The question then belongs to that Sim.
    def sims4friends_get_dialog(self, *args, **kwargs):
        dialog = original(self, *args, **kwargs)
        sims = _players_sims(st)
        if dialog is None or not sims:
            return dialog
        try:
            from interactions.utils.loot_ops import AddTraitLootOp
            changed = [self.resolver.get_participant(op.subject)
                       for answer in self._finish_actions for result in answer.action_results
                       for loot in result.loot_actions for op, _tested in loot.get_loot_ops_gen(self.resolver)
                       if isinstance(op, AddTraitLootOp)]
            ids = {sim.id for sim in changed if sim is not None}
            if len(ids) == 1 and ids <= sims and self._sim.id not in ids:
                dialog._owner = changed[0].ref()        # as UiDialog.__init__ does
        except Exception:
            _hook_error(st, "adventure_dialog")
        return dialog
    return sims4friends_get_dialog


def _wrap_social_wait(st, original):
    # H15. VERIFIED: while the other Sim is busy with something that does not go together, a conversation waits in
    # the queue and looks again every few minutes (_check_target_status); after maximum_time_to_wait_for_other_sims
    # since _waiting_start_time it is cancelled, with everything ordered for it.
    # SEEN IN THE GAME (17.12.): gone after ten minutes of the game, although the other Sim had an order. If that
    # order is another player's, the one who waits cannot end it, so the conversation keeps its place.
    def sims4friends_check_target_status(self, *args, **kwargs):
        try:
            other = self.target_sim
            if _orders(st, self.sim, [self]) and other is not None and \
                    _orders(st, other, list(other.si_state) + list(other.queue)):
                import services
                self._waiting_start_time = services.time_service().sim_now
        except Exception:
            _hook_error(st, "social_wait")
        return original(self, *args, **kwargs)
    return sims4friends_check_target_status


def _wrap_own_order(st, original):
    # H16. VERIFIED: an order for a Sim ends its conversation at once (every super interaction with
    # cancel_on_user_directed_action), and with it everything the other Sim still wanted to say.
    def sims4friends_on_user_driven_action(self, interaction):
        kept = []
        try:
            kept = _conversations_to_finish(st, self.sim)
            for si in kept:
                si.cancel_on_user_directed_action = False
        except Exception:
            _hook_error(st, "own_order")
        try:
            return original(self, interaction)
        finally:
            for si in kept:
                si.__dict__.pop("cancel_on_user_directed_action", None)     # the tuned value again
    return sims4friends_on_user_driven_action


def _wrap_own_order_waits(st, original):
    # H17, the other half of H16. VERIFIED: the queue leaves an order waiting as long as this names Sims it does not go
    # together with, and looks again when their interactions change (InteractionBucket.get_next_unblocked_interaction).
    # SEEN IN THE GAME (17.12.): without this the order slips in between two sentences and ends the conversation.
    def sims4friends_get_sims_with_invalid_paths(self, *args, **kwargs):
        try:
            if _orders(st, self.sim, [self]) and \
                    any(self.target not in si.social_group for si in _conversations_to_finish(st, self.sim)):
                return {self.sim}
        except Exception:
            _hook_error(st, "own_order_waits")
        return original(self, *args, **kwargs)
    return sims4friends_get_sims_with_invalid_paths


def _conversations_to_finish(st, sim):
    """The Sim's conversations in which another player has ordered something that is not over yet."""
    found = []
    for si in sim.si_state:
        group = si.social_group if si.cancel_on_user_directed_action else None
        # An order that has not begun yet knows its target only, not the group.
        if group is not None and any(i.target is sim or i.social_group is group
                                     for other in group if other is not sim
                                     for i in _orders(st, other, other.queue)):
            found.append(si)
    return found


def _orders(st, sim, interactions):
    """Those a player chose in the menu for their Sim and that are not over yet; none for a Sim nobody controls."""
    if sim.id not in _players_sims(st):
        return []
    return [i for i in interactions if i.sim is sim and i.context.source == i.context.SOURCE_PIE_MENU and not i.is_finishing]


# ---- dragging objects. The game knows one player: what is being dragged is
# kept in four attributes of its one Client. Every remote player has a set of
# its own (PeerIdentity.drag), swapped in while a command of that player runs.
# Handler "drag_holders" (host role): the identities of all remote players.

_DRAG_FIELDS = ("_live_drag_objects", "_live_drag_start_system", "_live_drag_is_stack",
                "_live_drag_sell_dialog_active")


class _Aside(object):
    """Keeps the host player's drag while a remote player's is swapped in."""
    __slots__ = ("drag",)


def _swap_drag(client, drag):
    """Puts a player's drag (None = none) on the client; returns the one that was there.
    VERIFIED: the values for "none" are those of Client.__init__ (LiveDragLocation.INVALID = 0)."""
    if not hasattr(client, _DRAG_FIELDS[0]):
        return None
    before = tuple(getattr(client, field) for field in _DRAG_FIELDS)
    if drag is None:
        drag = ([], 0, False, False)
    for field, value in zip(_DRAG_FIELDS, drag):
        setattr(client, field, value)
    return before


def _drag_holder(st, obj_ids):
    """Who drags one of these objects, other than the player swapped in right now; None = nobody."""
    handler = st["handlers"].get("drag_holders")
    if handler is None:
        return None
    for holder in list(handler()) + st.setdefault("drags_aside", []):
        if holder.drag is not None and any(obj.id in obj_ids for obj in holder.drag[0]):
            return holder
    return None


def _wrap_start_drag(st, original):
    # H10. VERIFIED: an object reserved by a drag may be dragged again by the
    # same Client, which is every player here. Refuse the second one.
    def sims4friends_start_live_drag(self, live_drag_object, start_system, is_stack=False, *args, **kwargs):
        taken = False
        try:
            wanted = {live_drag_object.id}
            item = getattr(live_drag_object, "inventoryitem_component", None)
            if is_stack and item is not None and item.get_inventory() is not None:
                wanted.update(other.id for other in item.get_inventory().get_stack_items(item.get_stack_id()))
            taken = _drag_holder(st, wanted) is not None
        except Exception:
            _hook_error(st, "start_drag")
        if not taken:
            return original(self, live_drag_object, start_system, is_stack, *args, **kwargs)
        flush_output()
        st["drag_refused"] = True        # the answer is for whoever asked, not for who drags it
        before = _swap_drag(self, None)
        try:
            self.send_live_drag_cancel(live_drag_object.id, start_system)
            flush_output()
        finally:
            _swap_drag(self, before)
            st["drag_refused"] = False
    return sims4friends_start_live_drag


def drag_refused():
    return bool(state().get("drag_refused"))


def _wrap_of_dragger(st, original):
    # H11, H12. VERIFIED: the game itself ends a drag when a Sim uses the
    # object or it is destroyed, whoever's turn it is, and then clears the
    # client's one drag. Make that the drag the object belongs to.
    def sims4friends_of_dragger(self, dragged, *args, **kwargs):
        holder = None
        try:
            if not st.get("drag_refused"):
                obj_id = getattr(dragged, "id", dragged)
                if not any(obj.id == obj_id for obj in self._live_drag_objects):
                    holder = _drag_holder(st, (obj_id,))
        except Exception:
            _hook_error(st, "of_dragger")
        if holder is None:
            return original(self, dragged, *args, **kwargs)
        before = _swap_drag(self, holder.drag)
        holder.drag = None
        try:
            return original(self, dragged, *args, **kwargs)
        finally:
            holder.drag = _swap_drag(self, before)
    return sims4friends_of_dragger


def release_drag(identity, dialog_ids=()):
    """Host role: the player is gone. Puts back what it was dragging and
    answers its open sale question with no. VERIFIED: dialog_respond(id,
    response); on anything but OK the sale lets go of the object."""
    client = local_client()
    if client is None or (identity.drag is None and not dialog_ids):
        return
    before = _swap_drag(client, identity.drag)
    identity.drag = None
    try:
        for dialog_id in dialog_ids:
            import services
            from ui.ui_dialog import ButtonType
            services.current_zone().ui_dialog_service.dialog_respond(dialog_id, ButtonType.DIALOG_RESPONSE_CANCEL)
        for obj in list(getattr(client, "_live_drag_objects", ())):
            client.cancel_live_drag(obj)
    finally:
        _swap_drag(client, before)


def _hook_drop():
    """H13. The only step of a drag that is no command: the program calls
    live_drag_commands.c_api_live_drag_end(zone_id, obj_id, routing_surface,
    transform, parent_id, joint_name_or_hash, slot_hash) (VERIFIED: the Python
    side). How it finds that function is unknown, and it may hold on to it. So
    the function object stays and only its code is exchanged.
    Handler "drop" (client role): (args) -> True if the host does it."""
    st = state()
    if "drop" in st["hooks"]:
        return
    from server_commands import live_drag_commands
    function = live_drag_commands.c_api_live_drag_end
    while getattr(function, "__wrapped__", None) is not None:    # exception_protected, functools.wraps
        function = function.__wrapped__
    original = types.FunctionType(function.__code__, function.__globals__, function.__name__, function.__defaults__)

    def dropped(*args):
        if not st.get("drop_seen"):
            st["drop_seen"] = True
            log.info("Dropping in the world goes through the mod (object %s)" % (args[1:2],))
        handler = st["handlers"].get("drop")
        if handler is not None:
            try:
                if handler(args):
                    import services
                    return services.current_zone().find_object(args[1])
            except Exception:
                _hook_error(st, "drop")
                return None            # never move anything in a world the host runs
        return original(*args)
    st["dropped"] = dropped

    def shim(*args):
        import sys
        return sys._sims4friends_state["dropped"](*args)
    function.__code__ = shim.__code__
    st["hooks"].add("drop")


def describe_drop(args):
    """Client role: the drop's arguments as plain numbers for wire.encode_drop."""
    _zone_id, obj_id, surface, transform, parent_id, joint, slot_hash = args
    if surface is not None:
        surface = [int(surface.primary_id), int(surface.secondary_id), int(surface.type)]
    place, turn = transform.translation, transform.orientation
    return (int(obj_id), surface, [float(v) for v in (place.x, place.y, place.z, turn.x, turn.y, turn.z, turn.w)],
            int(parent_id or 0), joint, int(slot_hash or 0))


def _surface_type(number):
    """VERIFIED: the members are named SURFACETYPE_...; whether the enum can be
    called with a number is not, so they are compared."""
    import routing
    for name in dir(routing.SurfaceType):
        if name.startswith("SURFACETYPE_") and int(getattr(routing.SurfaceType, name)) == number:
            return getattr(routing.SurfaceType, name)
    raise LookupError("unknown surface %s" % number)


def is_dragging(identity, obj_id):
    return identity.drag is not None and any(obj.id == obj_id for obj in identity.drag[0])


def describe_drag(identity):
    """Diagnosis: the objects a player is dragging right now."""
    if identity.drag is None:
        return "nothing"
    return ", ".join("%s %s" % (obj.id, type(obj).__name__) for obj in identity.drag[0]) or "nothing"


def dragged_things(identity):
    """What a player is dragging right now, as [object id, definition id,
    state, place] for lend_object. place: [surface, transform] as in
    describe_drop if the object stands in the world, else None."""
    if identity.drag is None:
        return []
    return [[int(obj.id), int(obj.definition.id), int(obj.state_index), _place_of(obj)] for obj in identity.drag[0]]


def _place_of(obj):
    try:
        in_inventory = getattr(obj, "is_in_inventory", None)
        location = obj.location
        if location is None or (in_inventory is not None and in_inventory()) or \
                getattr(location, "parent", None) is not None:
            return None
        surface, transform = location.routing_surface, location.transform
        if surface is None or transform is None:
            return None
        place, turn = transform.translation, transform.orientation
        return [[int(surface.primary_id), int(surface.secondary_id), int(surface.type)],
                [float(v) for v in (place.x, place.y, place.z, turn.x, turn.y, turn.z, turn.w)]]
    except Exception:
        return None     # then it is lent into an inventory, as before


def _owned(obj):
    if obj is not None:
        try:
            import services
            obj.set_household_owner_id(services.active_household_id())
        except Exception:
            log.warn("Borrowed object %s got no owner" % getattr(obj, "id", "?"))
    return obj


def travel_info(data):
    """MSG_TRAVEL_SIMS_TO_ZONE -> (zone id, [sim ids]), or None if unreadable.
    VERIFIED (InteractionOps.proto, 1.130): TravelSimsToZone zone_id = 1
    (fixed64), sim_ids = 2 (packed fixed64), active_sim_id = 3 (fixed64)."""
    import struct
    zone_id, sim_ids = None, []
    try:
        for number, _wire, value, _start, _end in pbwire.fields(bytes(data)):
            if number == 1 and len(value) == 8:
                zone_id = struct.unpack("<Q", value)[0]
            elif number == 2 and isinstance(value, (bytes, bytearray)) and len(value) % 8 == 0:
                sim_ids.extend(struct.unpack("<%dQ" % (len(value) // 8), value))
    except Exception:
        return None
    return (zone_id, sim_ids) if zone_id and sim_ids else None


def travel_here(zone_id, sim_ids):
    """Client role: starts the same travel in the own game, the way the
    command travel.travel_sims_to_zone does it (VERIFIED, world/
    travel_commands.py): a DEFAULT_TRAVEL_SITUATION for the zone with the
    sims as guests. SituationManager.travel_seed then sends
    MSG_TRAVEL_SIMS_TO_ZONE to the own client, which leaves the zone.
    The first sim leads, as in the host's message."""
    import services
    from situations.situation_guest_list import SituationGuestInfo, SituationGuestList, SituationInvitationPurpose
    situation_manager = services.get_zone_situation_manager()
    situation = situation_manager.DEFAULT_TRAVEL_SITUATION
    guest_list = situation.get_predefined_guest_list()
    if guest_list is not None:
        log.info("Travel: guest list given by the travel situation")
    else:
        sim_info_manager = services.sim_info_manager()
        present = [sim_id for sim_id in sim_ids if sim_info_manager.get(sim_id) is not None]
        log.info("Travel: Sims known here %s of %s" % (present, list(sim_ids)))
        if not present:
            raise ValueError("none of the Sims %s is known here" % (sim_ids,))
        guest_list = SituationGuestList(invite_only=True, host_sim_id=present[0])
        default_job = situation.default_job()
        for sim_id in present:
            guest_list.add_guest_info(SituationGuestInfo.construct_from_purpose(
                sim_id, default_job, SituationInvitationPurpose.INVITED))
    situation_id = situation_manager.create_situation(situation, guest_list=guest_list, user_facing=False,
                                                      zone_id=zone_id)
    log.info("Travel: situation %s to zone %s created" % (situation_id, zone_id))


def lend_object(obj_id, definition_id, obj_state, place=None):
    """Client role: makes an object that only the host's world has known to
    this one while it is dragged. VERIFIED: when it is let go the program asks
    the scripts for the object and does nothing at all if there is none.
    One that stands in the world is lent there, at its place, so that the
    program can move it (ClientCtl._moved). Nothing of it reaches the
    screen (ClientCtl.on_send). VERIFIED: one without an owner the program
    sells to the household when it is put down (its price went off the
    player's money), so it belongs to the active household."""
    from objects.object_enums import ItemLocation
    from objects.system import create_object
    if place is None:
        return _owned(create_object(definition_id, obj_id=obj_id, obj_state=obj_state,
                                    loc_type=ItemLocation.SIM_INVENTORY)) is not None
    import routing
    import sims4.math
    surface, numbers = place
    obj = _owned(create_object(definition_id, obj_id=obj_id, obj_state=obj_state, loc_type=ItemLocation.ON_LOT))
    if obj is None:
        return False
    transform = sims4.math.Transform(sims4.math.Vector3(*numbers[:3]), sims4.math.Quaternion(*numbers[3:]))
    obj.location = sims4.math.Location(transform, routing.SurfaceIdentifier(
        surface[0], surface[1], _surface_type(surface[2])))
    return True


def return_object(obj_id):
    """Undoes lend_object."""
    import services
    zone = services.current_zone()
    obj = None if zone is None else zone.find_object(obj_id)
    if obj is not None:
        obj.destroy(source=obj, cause="Sims4Friends")


def describe_items(sim_id, limit=10):
    """Diagnosis: what a sim carries, and a ready-made drop half a metre beside it."""
    import services
    from . import wire
    sim = services.sim_info_manager().get(sim_id).get_sim_instance()
    lines, first = [], None
    if sim is None:
        return ["not on the lot"]
    for obj in sim.inventory_component:
        first = first or obj.id
        lines.append("%s %s" % (obj.id, type(obj).__name__))
        if len(lines) >= limit:
            break
    if first is not None:
        drop = describe_drop((0, first, sim.location.routing_surface, sim.location.transform, 0, None, 0))
        drop[2][0] += 0.5
        lines.append("%s %s" % (wire.DROP_COMMAND, wire.encode_drop(*drop)))
    return lines


def drop_closure(drop):
    """Host role: a closure for run_as_peer that does what the program would
    do here. VERIFIED: Quaternion(x, y, z, w), SurfaceIdentifier(zone, level,
    SurfaceType). The game only accepts an object this player is dragging."""
    obj_id, surface, numbers, parent_id, joint, slot_hash = drop

    def closure(_session_id=None):
        import routing
        import services
        import sims4.math
        from server_commands import live_drag_commands
        zone_id = services.current_zone().id
        place = sims4.math.Transform(sims4.math.Vector3(*numbers[:3]), sims4.math.Quaternion(*numbers[3:]))
        where = routing.SurfaceIdentifier(surface[0], surface[1], _surface_type(surface[2])) if surface else None
        return live_drag_commands.c_api_live_drag_end(zone_id, obj_id, where, place, parent_id, joint, slot_hash)
    return closure


def _ask(st, key, default):
    """The runtime's answer to a hook question; `default` if there is no
    handler or it fails."""
    handler = st["handlers"].get(key)
    if handler is None:
        return default
    try:
        return handler()
    except Exception:
        _hook_error(st, key)
        return default


def _wrap_spin_up(st, original):
    """Holds the loading screen of a player who travels with the host until
    the host's world is in this game (handlers "spin_up_wait", "copy_begin",
    "copy_wait").
    VERIFIED (zone.pyc, zone_spin_up_service.pyc): Zone.update runs the spin-up
    states of start_hitting_their_marks_sequence while the zone is
    HITTING_THEIR_MARKS; a state may answer WAITING there. The last
    on_update of _HittingTheirMarksState (after 30 counts of _countdown) calls
    Zone.on_hit_their_marks, which makes the zone RUNNING, and from then on
    the spin-up is not updated any more: so the wait is the end of that
    state, after the sims are in place.
    ASSUMED: the client keeps the loading screen until the zone runs."""
    import zone_spin_up_service as spin
    base = spin._HittingTheirMarksState

    class Sims4FriendsHittingTheirMarks(base):
        _sims4friends = "before"      # before -> waiting -> after

        def on_update(self):
            if self._sims4friends == "before" and self._countdown <= 1:
                self._sims4friends = "waiting" if _ask(st, "copy_begin", False) else "after"
            if self._sims4friends == "waiting":
                if not _ask(st, "copy_wait", True):
                    return spin._ZoneSpinUpStateResult.WAITING
                self._sims4friends = "apply"
            result = base.on_update(self)
            if self._sims4friends == "apply" and result == spin._ZoneSpinUpStateResult.DONE:
                self._sims4friends = "after"
                _ask(st, "copy_apply", None)
            return result

    def sims4friends_start_hitting_their_marks_sequence(self, *args, **kwargs):
        result = original(self, *args, **kwargs)
        if _ask(st, "spin_up_wait", False):
            self._state_sequence = tuple(Sims4FriendsHittingTheirMarks if state is base else state
                                         for state in self._state_sequence)
        return result
    return sims4friends_start_hitting_their_marks_sequence


_WORLD_HOOKS = (
    ("screen_slam", "ui.screen_slam", "ScreenSlam", "send_screen_slam_message", _wrap_screen_slam),
    ("situation_end", "situations.base_situation", "BaseSituation", "on_remove", _wrap_situation_end),
    ("goal_dialogs", "situations.situation_goal", "SituationGoal", "_display_goal_completed_dialogs",
     _wrap_goal_dialogs),
    ("adventure_dialog", "interactions.utils.adventure", "AdventureMoment", "_get_dialog", _wrap_adventure_dialog),
    ("social_wait", "interactions.social.social_super_interaction", "SocialSuperInteraction", "_check_target_status",
     _wrap_social_wait),
    ("own_order", "interactions.interaction_queue", "InteractionQueue", "_on_user_driven_action", _wrap_own_order),
    ("own_order_waits", "interactions.base.super_interaction", "SuperInteraction", "get_sims_with_invalid_paths",
     _wrap_own_order_waits),
    ("start_drag", "server.client", "Client", "start_live_drag", _wrap_start_drag),
    ("cancel_drag", "server.client", "Client", "cancel_live_drag", _wrap_of_dragger),
    ("send_drag_cancel", "server.client", "Client", "send_live_drag_cancel", _wrap_of_dragger),
    ("spin_up", "zone_spin_up_service", "ZoneSpinUpService", "start_hitting_their_marks_sequence", _wrap_spin_up),
)


def install_world_hooks():
    """Once the world is loaded (so that nothing is imported before its time)."""
    _install(_WORLD_HOOKS)
    _install(_BUY_HOOKS)
    try:
        _hook_drop()
    except Exception as exc:
        if _throttle.ok("drop_hook"):
            log.warn("Dropping objects as a player does not work: %s: %s" % (type(exc).__name__, exc))


def form_waits(form, sim_id, args=()):
    """Host role: does the game still wait for this job window? If it cannot be
    told: yes. VERIFIED: CareerService._save_lock is set from the report until
    it is closed; CareerBase._pending_promotion until the branch is chosen."""
    import services
    if form == windows.WORKDAY:
        service = services.get_career_service()
        return getattr(service, "_save_lock", True) is not None
    careers = services.sim_info_manager().get(sim_id).career_tracker
    if len(args) > 1:
        career = careers.get_career_by_uid(int(str(args[1]), 0))
        # Without that job the command means: take it.
        return career is None or bool(getattr(career, "_pending_promotion", True))
    return any(getattr(career, "_pending_promotion", True) for career in careers.careers.values())


_CORE_HOOKS = (
    ("send", "omega", "", "send", _wrap_send),
    ("tick", "game_services", "", "on_tick", _wrap_tick),
    ("parse_args", "sims4.commands", "", "parse_args", _wrap_parse_args),
    ("command_available", "sims4.commands", "", "is_command_available", _wrap_command_available),
    ("world_ready", "zone", "Zone", "on_loading_screen_animation_finished", _wrap_world_ready),
    ("world_lost", "zone", "Zone", "on_teardown", _wrap_teardown),
)


def game_present():
    """True inside the game (False in unit tests without fakes and in tools).
    Deliberately a cheap marker only: whether the game still looks as
    expected is install_hooks()' job, which reports problems to the log."""
    try:
        import sims4.commands   # noqa: F401
        return True
    except Exception:
        return False


def install_hooks():
    """Installs the hooks the mod cannot do without. Returns None on success, otherwise a
    description (for the log) of what is missing; in that case nothing is hooked."""
    try:
        getattr(_owner("omega", ""), "_send")   # raw path used for injecting
        for _key, module, owner, attr, _factory in _CORE_HOOKS:
            if not callable(getattr(_owner(module, owner), attr)):
                raise AttributeError("%s is not callable" % attr)
    except Exception as exc:
        return "The game does not fit this Sims4Friends version (%s: %s). No hooks were set." % (
            type(exc).__name__, exc)
    if _install(_CORE_HOOKS) < len(_CORE_HOOKS):
        return "Not all hooks could be set."
    return None


def ensure_command_hook():
    """VERIFIED: server_commands/__init__ overwrites
    sims4.commands.is_command_available when it is imported. If that happened
    after our install, wrap whatever is there now (never our own wrapper)."""
    st = state()
    if st["rewraps"] >= _REWRAP_LIMIT:
        return
    try:
        import sims4.commands
        if getattr(sims4.commands.is_command_available, _MARK, None) != "command_available":
            st["rewraps"] += 1
            st["hooks"].discard("command_available")
            _wrap("command_available", sims4.commands, "is_command_available", _wrap_command_available)
            log.info("Hook 'command_available' set again (the game overwrote it).")
    except Exception:
        _hook_error(st, "ensure")


# ------------------------------------------------------------------ ids

# Fields of Area_pb2.GameTimeCommand (VERIFIED).
GAME_TIME_SERVER_TIME = 3
GAME_TIME_SERIAL = 7

_DEFAULT_IDS = {
    # Consts_pb2.MessageTypes (VERIFIED values as of the analysed game version)
    "MSG_OBJECT_IS_INTERACTABLE": 5,
    "MSG_PIE_MENU_CREATE": 6,
    "MSG_OBJECTS_VIEW_UPDATE": 11,
    "MSG_PHONE_MENU_CREATE": 171,
    # windows (windows.py)
    "MSG_UI_DIALOG_SHOW": 40,
    "MSG_UI_DIALOG_CLOSE": 157,
    "MSG_UI_PHONE_RING": 183,
    "MSG_UI_SCREEN_SLAM": 207,
    "MSG_SHOW_MAP_VIEW": 233,
    "MSG_SHOW_PLEX_VIEW": 234,
    "MSG_AVAILABLE_SIMS_FOR_TRAVEL": 238,
    "MSG_TRAVEL_SIMS_TO_ZONE": 239,
    "MSG_EXTEND_VACATION": 310,
    "MSG_RETAIL_MANAGE_EMPLOYEES": 401,
    "MSG_SELL_RETAIL_LOT": 405,
    "MSG_MANAGE_EMPLOYEES_DIALOG": 407,
    "MSG_SHOW_SIM_PROFILE": 415,
    "MSG_PICKER_VALIDATION_RESPONSE": 1228,
    "MSG_SITUATION_PREPARE": 196,
    "MSG_SITUATION_ID_BATCH": 197,
    "MSG_SITUATION_DATA_BATCH": 198,
    "MSG_SITUATION_ASSIGN_JOB": 199,
    "MSG_SITUATION_JOB_SIMS": 200,
    "MSG_SITUATION_LOCATIONS": 231,
    "MSG_SITUATION_PREFERRED_ACTIVITIES": 250,
    "MSG_SHOW_SMALL_BUSINESS_CONFIGURATOR": 1224,
    "MSG_MANAGE_SMALL_BUSINESS_EMPLOYEES_DIALOG": 1225,
    "MSG_MANAGE_SMALL_BUSINESS_EMPLOYEE_TASKS_DIALOG": 1227,
    "MSG_SHOW_FAMILY_TREE_FORGERY": 1229,
    "MSG_SHOW_DYNASTY_CONFIGURATOR": 1230,
    "MSG_SHOW_FAMILY_TREE_UI": 1232,
    "MSG_GAME_SAVE_COMPLETE": 181,
    "MSG_GAME_SAVE_LOCK_UNLOCK": 223,
    "MSG_GAMEPLAY_OPTIONS": 225,
    "MSG_SET_CHEAT_STATUS": 408,
    # DistributorOps_pb2.Operation.Type
    "SET_SIM_ACTIVE": 21,
    "CLIENT_CREATE": 50,
    "CLIENT_DELETE": 51,
    "REQUEST_AUTOSAVE": 1331,
    "SET_UI_OBJECT_METADATA": 57,
    "SET_GAME_TIME": 86,
    "SET_TRAITS": 88,
    "SET_CURRENT_WHIMS": 99,
    "SELECTABLE_SIMS_UPDATE": 120,
    "SIM_RELATIONSHIP_UPDATE": 121,
    "SIM_GOALS_STATUS_UPDATE": 138,
    "UI_NOTIFICATION_SHOW": 166,
    "SET_VOICE_EFFECT": 181,
    "FOCUS_CAMERA": 186,
    "PLUMBBOB_OVERRIDE_KEY": 211,
    "FOCUS_CAMERA_ON_LOT": 218,
    "HEARTBEAT": 523,
    "CANCEL_FOCUS_CAMERA": 1203,
    "TOGGLE_PHONE_BADGE": 1215,
    # windows (windows.py)
    "UI_UPDATE": 16,
    "SELECT_CAREER_UI": 151,
    "END_OF_WORKDAY": 253,
    "LIVE_DRAG_START": 168,
    "LIVE_DRAG_END": 169,
    "LIVE_DRAG_CANCEL": 170,
    "SIM_SERVER_RESPONSE_FAILED": 119,
    "TRAVEL_MENU_INFO": 157,
    "TRAVEL_MENU_SHOW": 158,
    "OPEN_INVENTORY": 175,
    "MSG_SIM_PERSONALITY_ASSIGNMENT": 177,      # an operation type in spite of its name
    "UI_LIGHT_COLOR_SHOW": 180,
    "TRAVEL_VIEW_HOUSEHOLDS_INFO": 188,
    "SHOW_FAMILY_TREE": 199,
    "DISPLAY_FAMILY_TREE": 238,
    "DYNAMIC_SIGN_VIEW": 320,
    "UI_LUNAR_EFFECT_TOOLTIP_UPDATE": 1208,
    "SPLIT_HOUSEHOLD_DIALOG": 224,
    "SEND_UI_MESSAGE": 226,
    "SHOW_BILLS_DIALOG": 228,
    "TOGGLE_SIM_INFO_PANEL": 233,
    "NOTEBOOK_VIEW": 252,
    "RETAIL_SUMMARY_DIALOG": 255,
    "BREAK_THROUGH_MESSAGE": 257,
    "TAKE_PHOTO": 262,
    "RETAIL_BALANCE_TRANSFER_DIALOG": 273,
    "HOVERTIP_CREATED": 277,
    "ASK_ABOUT_CLUBS_DIALOG": 307,
    "SHOW_CLUB_INFO_UI": 309,
    "DISPLAY_CAREER_TOOLTIP": 322,
    "RESTAURANT_SHOW_MENU": 500,
    "BUSINESS_SUMMARY_DIALOG": 504,
    "BOOK_VIEW": 900,
    "UNIVERSITY_ENROLLMENT_WIZARD": 950,
    "COMMUNITY_POLICY_BOARD": 1000,
    "OPEN_TUTORIAL": 1160,
    "SHOW_SOCIAL_MEDIA_DIALOG": 1213,
    "SEND_PHONE_NOTIFICATION": 1214,
    "OPEN_INVENTORY_WITH_FILTERS": 1216,
    "SHOW_LIFETIME_MILESTONES_PANEL": 1220,
    "SHOW_HORSE_COMPETITION_SELECTOR": 1222,
    "SHOW_HORSE_COMPETITION_RESULTS": 1223,
    "SITUATION_SHOW_OUTCOME": 1229,
    "SHOW_RENTAL_UNIT_MANAGEMENT": 1237,
    "SHOW_MATCHMAKING_DIALOG": 1239,
    "SHOW_SIM_COMPETITION_SELECTOR": 1327,
    "SHOW_SIM_COMPETITION_RESULTS": 1328,
}

# Operations that open a panel, as opposed to telling something or changing the world.
_WINDOW_OPS = (
    "SELECT_CAREER_UI", "END_OF_WORKDAY", "TRAVEL_MENU_SHOW", "OPEN_INVENTORY", "OPEN_INVENTORY_WITH_FILTERS", "UI_LIGHT_COLOR_SHOW",
    # VERIFIED (scripts, not seen in the game): DISPLAY_FAMILY_TREE fills the tree a command asked for, without an
    # owner; DYNAMIC_SIGN_VIEW is the info sign of a festival (on the active Sim), a scholarship (on the Sim it is
    # about) or a scenario's outcome.
    "SHOW_FAMILY_TREE", "DISPLAY_FAMILY_TREE", "DYNAMIC_SIGN_VIEW",
    # The moon's line in the weather panel is the effect on the Sim of whoever asked (VERIFIED:
    # lunar_cycle.request_lunar_effect_tooltip -> send_lunar_effects_tooltip_data(sim_info), without an owner).
    # SEEN IN THE GAME (18.12.): the host's own answer, without an effect, and a player's with one went to everybody.
    "UI_LUNAR_EFFECT_TOOLTIP_UPDATE",
    "SPLIT_HOUSEHOLD_DIALOG", "SHOW_BILLS_DIALOG", "TOGGLE_SIM_INFO_PANEL",
    "RETAIL_SUMMARY_DIALOG", "RETAIL_BALANCE_TRANSFER_DIALOG", "ASK_ABOUT_CLUBS_DIALOG", "SHOW_CLUB_INFO_UI",
    "DISPLAY_CAREER_TOOLTIP", "RESTAURANT_SHOW_MENU", "BUSINESS_SUMMARY_DIALOG", "OPEN_TUTORIAL",
    "SHOW_SOCIAL_MEDIA_DIALOG", "SHOW_LIFETIME_MILESTONES_PANEL", "SHOW_HORSE_COMPETITION_SELECTOR",
    "SHOW_HORSE_COMPETITION_RESULTS", "SHOW_RENTAL_UNIT_MANAGEMENT", "SHOW_MATCHMAKING_DIALOG",
    "SHOW_SIM_COMPETITION_SELECTOR", "SHOW_SIM_COMPETITION_RESULTS",
    "TAKE_PHOTO", "NOTEBOOK_VIEW", "BOOK_VIEW", "UNIVERSITY_ENROLLMENT_WIZARD", "COMMUNITY_POLICY_BOARD",
)
# The answer to one player's command. TRAVEL_GROUP_LIST (197) is not one of them:
# the game also sends it when a travel group is made or ends, and all need that.
_REPLY_OPS = ("HOVERTIP_CREATED", "SEND_UI_MESSAGE", "SIM_SERVER_RESPONSE_FAILED", "TRAVEL_MENU_INFO",
              "TRAVEL_VIEW_HOUSEHOLDS_INFO")
# The same as messages: of their own (add_event) or as the context of a UI_UPDATE.
_WINDOW_MESSAGES = (
    "MSG_AVAILABLE_SIMS_FOR_TRAVEL", "MSG_EXTEND_VACATION", "MSG_RETAIL_MANAGE_EMPLOYEES", "MSG_SELL_RETAIL_LOT",
    "MSG_MANAGE_EMPLOYEES_DIALOG", "MSG_SHOW_SIM_PROFILE", "MSG_SHOW_SMALL_BUSINESS_CONFIGURATOR",
    "MSG_MANAGE_SMALL_BUSINESS_EMPLOYEES_DIALOG", "MSG_MANAGE_SMALL_BUSINESS_EMPLOYEE_TASKS_DIALOG",
    "MSG_SHOW_FAMILY_TREE_FORGERY", "MSG_SHOW_DYNASTY_CONFIGURATOR", "MSG_SHOW_FAMILY_TREE_UI",
    # Planning an event. SEEN IN THE GAME (18.12., real players): PREPARE opens the planner, as the context of a
    # UI_UPDATE on the planning Sim; sent to all it opened at everybody, and every game then asked for the lists.
    # The others are the answers to the planner's commands (situations.get_situation_ids, ..._data and so on).
    "MSG_SITUATION_PREPARE", "MSG_SITUATION_ID_BATCH", "MSG_SITUATION_DATA_BATCH", "MSG_SITUATION_ASSIGN_JOB",
    "MSG_SITUATION_JOB_SIMS", "MSG_SITUATION_LOCATIONS", "MSG_SITUATION_PREFERRED_ACTIVITIES",
    # The answer to family_recipes' picker command, on the asking Sim (scripts, not seen in the game).
    "MSG_PICKER_VALIDATION_RESPONSE",
)


class Ids(object):
    """Message / operation numbers, read from the game's enums when available."""

    def __init__(self, values):
        self.values = values
        v = values
        self.view_update = v["MSG_OBJECTS_VIEW_UPDATE"]
        # Replies to one player's own input: never broadcast.
        self.private = frozenset((v["MSG_PIE_MENU_CREATE"], v["MSG_PHONE_MENU_CREATE"],
                                  v["MSG_OBJECT_IS_INTERACTABLE"]))
        # Concern only the game instance that produced them: the host never
        # shares them, and a client always lets its own ones through.
        self.host_only = frozenset((v["MSG_GAME_SAVE_COMPLETE"], v["MSG_GAME_SAVE_LOCK_UNLOCK"],
                                    v["MSG_GAMEPLAY_OPTIONS"], v["MSG_SET_CHEAT_STATUS"]))
        # Per-player operations inside a ViewUpdate; removed from the shared stream.
        # SELECTABLE_SIMS_UPDATE is not one of them: it has no owner and tells
        # about every sim of the household whether it is at work or away.
        # REQUEST_AUTOSAVE asks the interface to save (VERIFIED in the scripts: AutosaveService._request_autosave,
        # without an owner; not seen in the game): only the host saves.
        self.personal_ops = frozenset((v["SET_SIM_ACTIVE"], v["CLIENT_CREATE"], v["CLIENT_DELETE"],
                                       v["FOCUS_CAMERA"],
                                       v["FOCUS_CAMERA_ON_LOT"], v["CANCEL_FOCUS_CAMERA"], v["REQUEST_AUTOSAVE"]))
        self.set_sim_active = v["SET_SIM_ACTIVE"]
        self.set_game_time = v["SET_GAME_TIME"]
        # How an operation of that type looks in the bytes (a cheap first check).
        self.game_time_tag = pbwire.varint_field(1, self.set_game_time)
        # SEEN IN THE GAME (1.130): right after loading, still paused, every
        # instance sends its client the rest of the saved state in these.
        after_load = ("SET_TRAITS", "SET_CURRENT_WHIMS", "SIM_RELATIONSHIP_UPDATE", "SIM_GOALS_STATUS_UPDATE",
                      "UI_NOTIFICATION_SHOW", "SET_VOICE_EFFECT", "PLUMBBOB_OVERRIDE_KEY", "TOGGLE_PHONE_BADGE",
                      "SET_UI_OBJECT_METADATA", "HOVERTIP_CREATED", "SELECTABLE_SIMS_UPDATE")
        # A ViewUpdate that holds nothing but these does not change the world:
        # later on only clock and heartbeat are sent while paused.
        self.idle_ops = self.personal_ops | frozenset((v["SET_GAME_TIME"], v["HEARTBEAT"])) \
            | frozenset(v[name] for name in after_load)
        # Windows: who gets them is decided in windows.py.
        self.dialog_show = v["MSG_UI_DIALOG_SHOW"]
        self.dialog_close = v["MSG_UI_DIALOG_CLOSE"]
        self.phone_ring = v["MSG_UI_PHONE_RING"]
        self.screen_slam = v["MSG_UI_SCREEN_SLAM"]
        self.map_windows = frozenset((v["MSG_SHOW_MAP_VIEW"], v["MSG_SHOW_PLEX_VIEW"]))
        self.window_messages = frozenset(v[name] for name in _WINDOW_MESSAGES)
        self.ui_update = v["UI_UPDATE"]
        self.notification_show = v["UI_NOTIFICATION_SHOW"]
        self.personality_dialog = v["MSG_SIM_PERSONALITY_ASSIGNMENT"]
        self.light_color_show = v["UI_LIGHT_COLOR_SHOW"]
        # Panels without an owner that name their Sim in field 1.
        self.sim_panels = frozenset((v["TRAVEL_MENU_SHOW"], v["COMMUNITY_POLICY_BOARD"]))
        self.travel = v["MSG_TRAVEL_SIMS_TO_ZONE"]
        self.workday_report = v["END_OF_WORKDAY"]
        self.career_select = v["SELECT_CAREER_UI"]
        self.notice_ops = frozenset((self.notification_show, v["BREAK_THROUGH_MESSAGE"],
                                     v["SEND_PHONE_NOTIFICATION"], v["SITUATION_SHOW_OUTCOME"]))
        self.reply_ops = frozenset(v[name] for name in _REPLY_OPS)
        self.drag_start = v["LIVE_DRAG_START"]
        self.drag_ops = frozenset((self.drag_start, v["LIVE_DRAG_END"], v["LIVE_DRAG_CANCEL"]))
        self.window_related = self.notice_ops | self.reply_ops | self.drag_ops | frozenset(v[name] for name in _WINDOW_OPS) \
            | frozenset((self.ui_update, self.personality_dialog))


_ids = None


def ids(refresh=False):
    global _ids
    if _ids is None or refresh:
        values = dict(_DEFAULT_IDS)
        try:
            from protocolbuffers import Consts_pb2, DistributorOps_pb2
            for name in values:
                operation = not name.startswith("MSG_") or name == "MSG_SIM_PERSONALITY_ASSIGNMENT"
                source = DistributorOps_pb2.Operation if operation else Consts_pb2
                number = getattr(source, name, None)
                if isinstance(number, int):
                    values[name] = int(number)
        except Exception:
            pass   # defaults stay
        _ids = Ids(values)
    return _ids


# ------------------------------------------------------------------ messages

def raw_send(session_id, msg_id, data):
    """Hands a message to the local C++ client, bypassing our own send hook.
    VERIFIED: omega._send(session_id, msg_id, data) is the native function and
    returns false for an unknown session.
    ASSUMED: the client accepts messages that the local simulation did not
    produce (the whole client role rests on this)."""
    import omega
    return bool(omega._send(session_id, msg_id, data))


def local_client():
    """VERIFIED: services.client_manager().get_first_client(). None without a zone."""
    try:
        import services
        manager = services.client_manager()
        if manager is None:
            return None
        return manager.get_first_client()
    except Exception:
        return None


def local_client_id():
    client = local_client()
    if client is None or not getattr(client, "active", True):
        return None
    return client.id


def inject(msg_id, data):
    """Client role: play one host message into the local client."""
    client_id = local_client_id()
    if client_id is None:
        return False
    numbers = ids()
    if msg_id == numbers.view_update and numbers.game_time_tag in data:
        try:
            data = localize_game_time(data)
        except Exception:
            if _throttle.ok("game_time"):
                log.exception("The host's time could not be converted")
    return raw_send(client_id, msg_id, data)


def localize_game_time(data):
    """Client role: translates the host's clock messages (SET_GAME_TIME) in a
    ViewUpdate to this machine. SEEN IN THE GAME (1.130): the C++ client
    ignores a serial number that is not newer than the last one it got, and
    runs its clock from server_time, the ticks of the machine that sent it.
    With a wrong clock a Sim ran on past the end of its route; with this
    translation it did not. Routes carry the monotonic time of the same clock
    (Route.absolute_time_ms), which the host's message sets; ASSUMED: they need
    no translation of their own.
    VERIFIED: GameClock._sync_clock_and_broadcast_gameclock takes server_time
    from services.server_clock_service().ticks() and counts up the global
    clock.g_set_game_time_serial_number. The same counter is used here, so
    that the local clock's own messages stay valid after the client role ends.
    ASSUMED: the time the message was on its way does not matter in a LAN."""
    import clock
    import services

    def change(command):
        clock.g_set_game_time_serial_number += 1
        return pbwire.replace_varints(command, {
            GAME_TIME_SERVER_TIME: int(services.server_clock_service().ticks()),
            GAME_TIME_SERIAL: clock.g_set_game_time_serial_number})
    return pbwire.rewrite_operations(data, ids().set_game_time, change)


def inject_active_sim(sim_id):
    """Client role: tell the local C++ client which sim this player controls.
    ASSUMED: a hand-built SET_SIM_ACTIVE on the client's own channel
    (manager CLIENT, object id = local client id) is accepted and switches
    the UI; ASSUMED: the sim id is the same as on the host (same save)."""
    client_id = local_client_id()
    if client_id is None:
        return False
    numbers = ids()
    data = pbwire.build_set_sim_active(client_id, sim_id, numbers.set_sim_active)
    return raw_send(client_id, numbers.view_update, data)


def strip_personal_ops(data):
    """Host role: remove per-player operations from a ViewUpdate before it is
    shared. Falls back to the unmodified bytes if they cannot be parsed."""
    try:
        return pbwire.filter_view_update(data, ids().personal_ops)[0]
    except Exception:
        if _throttle.ok("strip"):
            log.exception("ViewUpdate unreadable - passed on unchanged")
        return data


def place_of_object(obj_id):
    """Where an object of the game's own world stands, as in dragged_things, or None."""
    try:
        import services
        obj = services.current_zone().find_object(obj_id)
    except Exception:
        return None
    return None if obj is None else _place_of(obj)


def object_place(obj_id):
    """For the log: where an object stands now -> {'pos': [x, y, z], 'level', 'parent'}
    or None. ASSUMED: obj.position, obj.level, obj.parent (ClientObjectMixin)."""
    try:
        import services
        obj = services.current_zone().find_object(obj_id)
        if obj is None:
            return None
        position = obj.position
        parent = getattr(obj, "parent", None)
        return {"pos": [round(float(position.x), 2), round(float(position.y), 2), round(float(position.z), 2)],
                "level": getattr(obj, "level", None), "parent": getattr(parent, "id", 0) if parent is not None else 0}
    except Exception:
        return None


def knows_object(obj_id):
    """Is this object part of the game's own (on a player's machine: frozen) world?"""
    try:
        import services
        return services.current_zone().find_object(obj_id) is not None
    except Exception:
        return False


def _interactions(sim):
    """(place, interaction) for all a Sim has: "runs" (si_state and what the
    queue runs) and "queued".
    SEEN IN THE GAME (19.12.): what a Sim is on its way to is in the queue as
    the running one; queue.transition_controller.interaction is the same."""
    running = getattr(sim.queue, "running", None)
    for interaction in sim.si_state:
        yield "runs", interaction
    for interaction in sim.queue:
        yield ("runs" if interaction is running else "queued"), interaction


def queues(sim_ids=None):
    """sim id -> [place, kind, number, name] of all the Sim runs and has
    queued, for the test channel; without ids the household's Sims that are
    there, also hidden ones. kind is the affordance's guid64 (field 19 of a
    menu entry), number the interaction's id (as in the queue messages)."""
    import services
    from objects import ALL_HIDDEN_REASONS
    if sim_ids is None:
        sim_ids = [sim_info.sim_id for sim_info in local_client().selectable_sims]
    out = {}
    for sim_id in sim_ids:
        sim_info = services.sim_info_manager().get(sim_id)
        sim = sim_info.get_sim_instance(allow_hidden_flags=ALL_HIDDEN_REASONS) if sim_info is not None else None
        if sim is not None:
            out[sim_id] = [[place, getattr(i, "guid64", None), getattr(i, "id", None), type(i).__name__]
                           for place, i in _interactions(sim)]
    return out


def sims_there():
    """[id, name, facts] of every Sim that is there, also hidden ones, for the test channel. facts: "household" (the
    player's own), "hidden" (at work, in a rabbit hole), "in_save" (False: made since the game last loaded or saved),
    "situations" (names of the situations it is in: a burglar, a walk-by, a maid).
    VERIFIED in the scripts: PersistenceService.get_sim_proto_buff(sim_id) is None for a Sim the save data in
    memory does not have (saving adds it: add_sim_proto_buff); GameObject._hidden_flags. ASSUMED (the name is in
    the scripts, not read): SituationManager.get_situations_sim_is_in(sim)."""
    import services
    from objects import ALL_HIDDEN_REASONS
    own = set(sim_id for sim_id, _name in household_sims())
    persistence, situations = services.get_persistence_service(), services.get_zone_situation_manager()
    out = []
    for sim in services.sim_info_manager().instanced_sims_gen(allow_hidden_flags=ALL_HIDDEN_REASONS):
        info = sim.sim_info
        out.append([sim.id, ("%s %s" % (info.first_name, info.last_name)).strip(), {
            "household": sim.id in own, "hidden": bool(getattr(sim, "_hidden_flags", 0)),
            "in_save": persistence.get_sim_proto_buff(sim.id) is not None,
            "situations": sorted(type(situation).__name__ for situation in situations.get_situations_sim_is_in(sim))}])
    return sorted(out)


def run_own(closure, args):
    """Runs a command (command_closure) as the host player's own, as the console does."""
    return closure(*args, _session_id=local_client().id)


def interaction_sim(kinds):
    """Host role: the id of the Sim that runs or has queued an interaction of
    one of these kinds, or None.
    SEEN IN THE GAME (18.12.): the number an interaction hands to its command
    (_interaction_id) is its kind, not the number of the running interaction."""
    import services
    for sim in services.sim_info_manager().instanced_sims_gen():
        if any(getattr(interaction, "guid64", None) in kinds for _place, interaction in _interactions(sim)):
            return sim.id
    return None


def resend_interface():
    """Host role: sends what a player's game shows about the household from the
    time it loaded on its own: the action queue of every sim and the sim bar.
    The caller decides who gets it.
    VERIFIED: a game numbers the actions itself, so those a player's game
    restored from the save can never be removed by a later message of the
    host. send_interactions_removeall_msg(sim, immediate) only sends;
    UIManager.refresh_ui_data() sends the list as it is. Client.on_add calls
    send_selectable_sims_update() the same way. A Sim at work is hidden, not
    gone: get_sim_instance() finds it only with allow_hidden_flags, and
    hiding leaves visible_to_client alone, so its messages are sent."""
    from interactions import interaction_messages
    from objects import ALL_HIDDEN_REASONS
    client = local_client()
    for sim_info in client.selectable_sims:
        sim = sim_info.get_sim_instance(allow_hidden_flags=ALL_HIDDEN_REASONS)
        if sim is not None:
            interaction_messages.send_interactions_removeall_msg(sim, immediate=True)
            sim.ui_manager.refresh_ui_data()
    client.send_selectable_sims_update()


class _Gone(object):
    """Stands for an interaction that is no more, for the game's remove message."""
    display_name = ""

    def __init__(self, number):
        self.interaction_id = number


def forget_interaction(sim_id, number):
    """Host role: if the Sim has no interaction with this number (any more), sends
    the game's own "remove it from the queue" for it -> whether it did. The
    caller decides who gets it.
    Seen with real players: a player's game kept an entry the host had removed
    13 s before; its click on the entry's X then stayed without an answer for
    good. VERIFIED: the game's cancel (interaction_commands.cancel_common)
    looks with find_interaction_by_id and find_continuation_by_id and sends no
    queue message when both find nothing; _build_interactions_remove_msg reads
    only interaction_id (and display_name for its log) of what it is given."""
    import services
    from interactions import interaction_messages
    from objects import ALL_HIDDEN_REASONS
    sim_info = services.sim_info_manager().get(sim_id)
    sim = sim_info.get_sim_instance(allow_hidden_flags=ALL_HIDDEN_REASONS) if sim_info is not None else None
    if sim is None or sim.find_interaction_by_id(number) is not None \
            or sim.find_continuation_by_id(number) is not None:
        return False
    interaction_messages.send_interactions_remove_msg(sim, [_Gone(number)], immediate=True)
    return True


def show_to_host_player(msg_id, data):
    """Host role: hands a message that was routed elsewhere to this player after all."""
    client_id = local_client_id()
    return client_id is not None and raw_send(client_id, msg_id, data)


def is_idle_update(data):
    """Host role: True if a ViewUpdate carries only clock/heartbeat/per-player
    operations, i.e. a player who did not receive it has missed nothing.
    Anything unreadable counts as a change (the safe side)."""
    try:
        idle = ids().idle_ops
        for op_type in pbwire.view_update_op_types(data):
            if op_type not in idle:
                return False
        return True
    except Exception:
        return False


def op_types(data):
    """Operation types inside a ViewUpdate, for diagnostics ([] if unreadable)."""
    try:
        return list(pbwire.view_update_op_types(data))
    except Exception:
        return []


def flush_output():
    """Sends everything the distributor has queued now: the non-immediate
    events and the operations in its journal.
    VERIFIED: Distributor.add_event(msg_id, msg, immediate=False) appends to
    Distributor.events; process_events() sends them through
    client.send_message and empties the list, and is what add_event itself
    calls for immediate=True (e.g. from inside interactions.choices). process()
    is process_events() plus the journal as a ViewUpdate, the call the game
    itself makes at the end of every tick; it does nothing if both are empty.
    ASSUMED: calling it from the tick hook between two commands is harmless
    (everything only leaves a little earlier in the same tick, order unchanged)."""
    from distributor.system import Distributor
    distributor = Distributor.instance()
    if distributor is None or getattr(distributor, "client", None) is None:
        return
    distributor.process()


# ------------------------------------------------------------------ commands

_spec_names = {}     # id(full_arg_spec) -> (spec, name); spec kept so the id stays valid
_closures = {}       # first alias -> invoke_command closure
_last_scan = [None]         # time of the last rescan for an unknown command
_rescan_pause = [0.0]       # seconds until the next one is allowed
RESCAN_PAUSE_MIN = 2.0
RESCAN_PAUSE_MAX = 60.0


def reset_caches():
    """Forgets everything derived from the game's modules (tests, reload)."""
    global _ids
    _ids = None
    _spec_names.clear()
    _closures.clear()
    _last_scan[0] = None
    _rescan_pause[0] = 0.0
    _thawed_once[0] = False


last_scan_info = {}
_thawed_once = [False]


def _scan_tracked():
    import gc
    found = 0
    functions = 0
    for obj in gc.get_objects():
        if type(obj) is not types.FunctionType:
            continue
        functions += 1
        try:
            if not obj.__name__.startswith("invoke_command ("):
                continue
            cells = dict(zip(obj.__code__.co_freevars, obj.__closure__ or ()))
            spec = cells["full_arg_spec"].cell_contents
            if "name" in cells:
                name = cells["name"].cell_contents
            else:
                name = obj.__name__[len("invoke_command ("):-1]
        except Exception:
            continue
        _spec_names[id(spec)] = (spec, name)
        _closures[name] = obj
        found += 1
    return found, functions


def scan_commands(refreeze=False):
    """Finds all invoke_command closures the Command decorator registered.
    VERIFIED: closure __name__ is 'invoke_command (<first alias>)' and its
    free variables include full_arg_spec and name.
    Only the native command table references them, so the garbage collector's
    object list is the one place to find them. The game may have moved its
    start-up objects out of that list with gc.freeze(); then they are thawed
    for one pass, once per game start, whatever else is in the list (the
    mod's own commands or late ones prove nothing about the frozen ones).
    refreeze: freeze them again afterwards. Only without a zone: gc.freeze()
    takes everything alive, and a frozen world could never be collected
    (VERIFIED: Zone.on_remove relies on gc.collect()).
    Returns the commands seen in this pass; last_scan_info has 'known' (all
    so far) and 'new' (first seen in this pass)."""
    import gc
    known = len(_closures)
    frozen = None
    thawed = False
    try:
        frozen = gc.get_freeze_count()
    except Exception:
        pass
    if frozen and not _thawed_once[0]:
        _thawed_once[0] = True
        thawed = True
        gc.unfreeze()
        try:
            found, functions = _scan_tracked()
        finally:
            if refreeze:
                gc.freeze()
    else:
        found, functions = _scan_tracked()
    last_scan_info.clear()
    last_scan_info.update(known=len(_closures), new=len(_closures) - known,
                          functions=functions, frozen=frozen, thawed=thawed)
    return found


def _rescan(now):
    """Looks for commands registered since the last scan. One pass walks all
    objects of the game, so the pause doubles while nothing new turns up."""
    if _last_scan[0] is not None and now - _last_scan[0] < _rescan_pause[0]:
        return
    _last_scan[0] = now
    scan_commands()
    if last_scan_info["new"]:
        _rescan_pause[0] = RESCAN_PAUSE_MIN
    else:
        _rescan_pause[0] = min(RESCAN_PAUSE_MAX, max(RESCAN_PAUSE_MIN, _rescan_pause[0] * 2))


def known_command_name(spec):
    """Like command_name, but never looks for new commands (that takes a moment)."""
    entry = _spec_names.get(id(spec))
    return entry[1] if entry is not None and entry[0] is spec else None


def command_name(spec, now=0.0):
    """Name (first alias) of the command whose arg spec is `spec`, or None."""
    entry = _spec_names.get(id(spec))
    if entry is None:
        _rescan(now)
        entry = _spec_names.get(id(spec))
    if entry is None or entry[0] is not spec:
        return None
    return entry[1]


def command_closure(name, now=0.0):
    closure = _closures.get(name)
    if closure is None:
        _rescan(now)
        closure = _closures.get(name)
    return closure


class PeerIdentity(object):
    """Per-player state swapped onto the host's client while a command of
    that player runs (GAME_API 5.3)."""
    __slots__ = ("sim_id", "sim_name", "choice_menu", "interaction_parameters", "drag")

    def __init__(self):
        self.sim_id = None
        self.sim_name = ""
        self.choice_menu = None
        self.interaction_parameters = {}
        self.drag = None         # what the player is dragging (_swap_drag)


def run_as_peer(identity, closure, args):
    """Host role: run a command closure on behalf of a remote player.
    VERIFIED: Client has _active_sim_info, _choice_menu, _interaction_parameters;
    setting _active_sim_info directly bypasses the distributed field.
    ASSUMED: the native side calls closures as closure(*strings, _session_id=id),
    so doing the same from Python is equivalent; ASSUMED: swapping these three
    attributes for the synchronous duration of the call is enough for the
    command to act for the other sim."""
    import services
    client = local_client()
    if client is None:
        raise LookupError("no local client")
    sim_info = services.sim_info_manager().get(identity.sim_id)
    if sim_info is None:
        raise LookupError("Sim %r not found" % (identity.sim_id,))
    saved = (client._active_sim_info, client._choice_menu, client._interaction_parameters)
    client._active_sim_info = sim_info
    client._choice_menu = identity.choice_menu
    client._interaction_parameters = identity.interaction_parameters
    aside = _Aside()
    aside.drag = _swap_drag(client, identity.drag)
    identity.drag = None
    waiting = state().setdefault("drags_aside", [])
    waiting.append(aside)
    try:
        return closure(*args, _session_id=client.id)
    finally:
        identity.choice_menu = client._choice_menu
        identity.interaction_parameters = client._interaction_parameters
        client._active_sim_info, client._choice_menu, client._interaction_parameters = saved
        waiting.remove(aside)
        identity.drag = _swap_drag(client, aside.drag)
        if identity.drag is not None and not identity.drag[0]:
            identity.drag = None


def register_console_commands(table):
    """Registers cheat-console commands (once per name, also across reloads).
    VERIFIED: sims4.commands.Command(*aliases, command_type=CommandType.Live)
    (the default type DebugOnly is not registered at all); varargs without
    annotation reach the function as raw strings; `_connection` is filled in."""
    st = state()
    st["commands"].update(table)
    import sims4.commands as commands
    for name in table:
        if name in st["registered"]:
            continue
        commands.Command(name, command_type=commands.CommandType.Live)(_make_console_command(st, name))
        st["registered"].add(name)


def _make_console_command(st, name):
    def sims4friends_command(*args, _connection=None):
        try:
            handler = st["commands"].get(name)
            if handler is not None:
                handler(args, _connection)
        except Exception:
            log.exception("Command %s failed" % name)
        return True
    sims4friends_command.__name__ = "sims4friends_command_" + name.replace(".", "_")
    return sims4friends_command


# ---------------------------------------------------------------- buy mode

# VERIFIED (16.12., trace in the game, host and player alike): in buy mode the
# program calls these module functions by name. Buying: c_api_create_object
# (obj_id 0, Python picks the id), then c_api_set_object_location_ex, then
# c_api_modify_household_funds(-price, household, 5, zone). Moving a placed
# object: c_api_set_buildbuy_use_flags(zone, id, 0), c_api_clear_parent_object,
# then c_api_reset_object, which is the one the mod listens to. Selling:
# c_api_modify_household_funds(+value, household, 6, zone), then
# c_api_destroy_object. Household inventory: into it c_api_destroy_object, then
# c_api_house_inv_obj_added(zone, household, id, definition); out of it create,
# place, then c_api_house_inv_obj_removed; sold from it only _removed and the
# money; undoing is the same backwards, under the same id.
# Another colour is another definition: the program calls the object's own method set_definition(definition_id, False).
# At a player none of it is seen: the own game's object
# messages are muted, and the host knows nothing of it.
_BUY_CALLS = (
    ("build_buy", ("c_api_buildbuy_session_begin", "c_api_buildbuy_session_end", "c_api_set_object_location",
                   "c_api_set_object_location_ex", "c_api_modify_household_funds", "c_api_house_inv_obj_added",
                   "c_api_house_inv_obj_removed")),
    ("objects.system", ("c_api_create_object", "c_api_destroy_object", "c_api_reset_object")),
)


class BuyRefused(Exception):
    """A step of a player's buy mode the host's game did not do; the rest is not done either."""


def _wrap_buy(_module, name):
    """Handler "buy": (name, original, args), decides what runs here."""
    def factory(st, original):
        def sims4friends_buy(*args, **kwargs):
            handler = st["handlers"].get("buy")
            if handler is None or kwargs:           # the program names no arguments
                return original(*args, **kwargs)
            return handler(name, original, args)
        return sims4friends_buy
    return factory


def _hooks_for(kind, calls, wrap):
    return tuple(("%s %s.%s" % (kind, module, name), module, "", name, wrap(module, name)) for module, names in calls for name in names)


def _wrap_traced(module, name):
    """Handler "tracing": () -> whether the call goes into the log."""
    def factory(st, original):
        def sims4friends_traced(*args, **kwargs):
            result = original(*args, **kwargs)
            if _ask(st, "tracing", False):
                try:
                    log.info("Trace: %s.%s(%s) -> %s" % (module, name, ", ".join(
                        [_short(a) for a in args] + ["%s=%s" % (k, _short(v)) for k, v in kwargs.items()]),
                        _short(result, 60)))
                except Exception:
                    _hook_error(st, "tracing")
            return result
        return sims4friends_traced
    return factory


# The trace comes second and so lies on top: it also logs what the handler "buy" keeps from the game.
_BUY_HOOKS = (("buy set_definition", "objects.client_object_mixin", "ClientObjectMixin", "set_definition",
               _wrap_buy("", "set_definition")),) + _hooks_for("buy", _BUY_CALLS, _wrap_buy) + _hooks_for("trace", _BUY_CALLS + (
    ("build_buy", ("c_api_wall_contour_update", "c_api_buildbuy_zones_changed")),
    ("objects.system", ("c_api_set_buildbuy_use_flags", "c_api_set_parent_object", "c_api_clear_parent_object",
                        "c_api_set_modular_pieces", "c_api_clear_modular_pieces")),
), _wrap_traced)


def numbers_of(surface, transform):
    """A routing surface and a transform as plain numbers (wire.encode_buy)."""
    if surface is not None:
        surface = [int(surface.primary_id), int(surface.secondary_id), int(surface.type)]
    place, turn = transform.translation, transform.orientation
    return surface, [float(v) for v in (place.x, place.y, place.z, turn.x, turn.y, turn.z, turn.w)]


def object_id_of(obj_or_id):
    return int(getattr(obj_or_id, "id", obj_or_id))


def lend_things(obj_ids=None):
    """Host role: [object id, definition id, state, place] of objects standing in the world (no sims, nothing
    in an inventory or on another object), for ClientCtl._lend. obj_ids None: all of them."""
    import services
    zone = services.current_zone()
    if zone is None:
        return []
    if obj_ids is None:
        objs = list(services.object_manager().get_all())
    else:
        objs = [zone.find_object(i) for i in obj_ids]
    out = []
    for obj in objs:
        if obj is None or getattr(obj, "is_sim", False) or getattr(obj, "definition", None) is None:
            continue
        place = _place_of(obj)
        if place is not None:
            out.append([int(obj.id), int(obj.definition.id), int(getattr(obj, "state_index", 0) or 0), place])
    return out


def _active_household():
    import services
    return services.active_household()


def stock_ids():
    """What is in the active household's inventory (object ids, sorted)."""
    import build_buy
    return sorted(int(i) for i in build_buy.get_object_ids_in_household_inventory(_active_household().id) or ())


def stock_data(obj_id):
    """The saved data (ObjectData) of something in the active household's inventory as base64, or None."""
    import base64
    import build_buy
    data = build_buy.get_object_data_from_household_inventory(obj_id, _active_household().id)
    return None if data is None else base64.b64encode(data.SerializeToString()).decode("ascii")


def _store_data(saved):
    import base64
    import build_buy
    from protocolbuffers import FileSerialization_pb2
    data = FileSerialization_pb2.ObjectData()
    data.ParseFromString(base64.b64decode(saved))
    return bool(build_buy.copy_objectdata_to_household_inventory(data, _active_household()))


def change_stock(things, gone):
    """Player role: the household inventory as the host's. things: [object id, saved data]. -> (added, removed)"""
    import build_buy
    household = _active_household()
    added = removed = 0
    for obj_id in gone:
        if build_buy.object_exists_in_household_inventory(obj_id, household.id):
            build_buy.remove_object_from_household_inventory(obj_id, household, False)
            removed += 1
    for obj_id, saved in things:
        if not build_buy.object_exists_in_household_inventory(obj_id, household.id) and _store_data(saved):
            added += 1
    return added, removed


def _saved_object(obj):
    """What the game would save of an object (bytes), to bring it back as it was; None if it cannot."""
    try:
        from protocolbuffers import FileSerialization_pb2
        data = obj.save_object(FileSerialization_pb2.ObjectList().objects, from_bb=True)
        return None if data is None else data.SerializeToString()
    except Exception:
        log.exception("Host: state of %s not kept" % obj.id)
        return None


OBJECT_DELETE_DATA = b"\x0d\x00\x00\x00\x00"     # what a host sends with OBJECT_DELETE (1): field 1, fixed32 0


def destroy_local(obj_ids):
    """Player role: removes objects from this game's own world -> the removed ids.
    SEEN IN THE GAME (1.130): its output is muted, so destroying them alone left
    a refused purchase standing on the screen; the client gets the same
    OBJECT_DELETE a host sends when an object goes."""
    import services
    zone = services.current_zone()
    gone = []
    for obj_id in obj_ids:
        obj = zone.find_object(obj_id) if zone is not None else None
        if obj is not None:
            obj.destroy(cause="Sims4Friends: the host refused the purchase")
            gone.append(obj_id)
    if gone:
        inject(ids().view_update, b"".join(pbwire.build_view_update(1, obj_id, 1, OBJECT_DELETE_DATA)
                                            for obj_id in gone))
    return gone


def location_of(obj_id):
    """Where an object of the own world stands -> [surface, transform, parent_id, parent_type,
    slot_hash] as numbers, or None (gone, in an inventory, no place)."""
    try:
        import services
        obj = services.current_zone().find_object(obj_id)
        if obj is None or (getattr(obj, "is_in_inventory", None) is not None and obj.is_in_inventory()):
            return None
        location = obj.location
        if location is None or location.transform is None:
            return None
        surface, transform = numbers_of(location.routing_surface, location.transform)
        parent = getattr(location, "parent", None)
        # (ObjectParentType, place): standing free, on an object, on a wall ...
        parent_type = [int(v or 0) for v in getattr(obj, "parent_type_info", None) or (0, 0)]
        return [surface, transform, int(parent.id) if parent is not None else 0, parent_type,
                int(getattr(location, "slot_hash", 0) or 0)]
    except Exception:
        return None


def _surface_and_transform(surface, numbers):
    import routing
    import sims4.math
    place = sims4.math.Transform(sims4.math.Vector3(*numbers[:3]), sims4.math.Quaternion(*numbers[3:]))
    where = routing.SurfaceIdentifier(surface[0], surface[1], _surface_type(surface[2])) if surface else None
    return where, place


MAX_SOLD = 200      # so many sold objects the host can bring back as they were


def buy_closure(steps):
    """Host role: a closure that does in the host's world what a player's buy
    mode did in its world, with the program's own functions (decoded wire.decode_buy
    steps). Returns a short result for the log."""
    def closure(_session_id=None):
        import build_buy as bb
        import services
        from objects import system
        place_ex, funds = bb.c_api_set_object_location_ex, bb.c_api_modify_household_funds
        create, destroy, reset = system.c_api_create_object, system.c_api_destroy_object, system.c_api_reset_object
        zone = services.current_zone()
        zone_id = zone.id
        sold = state().setdefault("buy_sold", {})
        # All or nothing: check everything first, so a refusal leaves the host's world (and so everyone's) as it was.
        cost = sum(-step[1] for step in steps if step[0] == "funds" and step[1] < 0)
        money = int(services.active_household().funds.money)
        if cost > money:
            raise BuyRefused(lang.wire("Not enough money (%d §, there is %d §)") % (cost, money))
        made = set()
        for step in steps:
            if step[0] == "create":
                if zone.find_object(step[1]) is not None or step[1] in made:
                    raise BuyRefused(lang.wire("%s exists already") % step[1])
                made.add(step[1])
            elif step[0] in ("place", "move", "destroy", "look") and step[1] not in made \
                    and zone.find_object(step[1]) is None:
                raise BuyRefused(lang.wire("%s does not exist at the host") % step[1])
            elif step[0] == "look" and services.definition_manager().get(step[2]) is None:
                raise BuyRefused(lang.wire("%s does not exist at the host") % step[2])
            elif (step[0] == "take" or step[0] == "store" and not step[2] and step[1] not in made
                  and zone.find_object(step[1]) is None) \
                    and not bb.object_exists_in_household_inventory(step[1], services.active_household_id()):
                raise BuyRefused(lang.wire("%s does not exist at the host") % step[1])
        taken = set(step[1] for step in steps if step[0] == "take")
        leaving = set(step[1] for step in steps if step[0] in ("destroy", "store"))
        done = []
        for step in steps:
            kind = step[0]
            if kind == "create":
                _k, obj_id, definition, obj_state, location_type, source = step
                if zone.find_object(obj_id) is not None:
                    raise BuyRefused(lang.wire("%s exists already") % obj_id)
                obj = create(zone_id, definition, obj_id, obj_state, location_type, source)
                if obj is None:
                    raise BuyRefused(lang.wire("%s was not created") % obj_id)
                # Something that was there before (out of the inventory, a sale undone) comes back as it was.
                before = None
                if obj_id in taken:
                    before = bb.get_object_data_from_household_inventory(obj_id, services.active_household_id())
                    before = None if before is None else before.SerializeToString()
                elif obj_id in sold:
                    before = sold.pop(obj_id)
                if before is not None:
                    obj.attributes = before
                # Bought with the household's money: the household owns it (without an owner, selling or
                # packing it later goes wrong, as with the guitar).
                owner = obj.get_household_owner_id()
                if not owner:
                    obj.set_household_owner_id(services.active_household_id())
                done.append("%s created (owner %s)" % (obj_id, owner or "set now"))
            elif kind == "place":
                _k, obj_id, surface, numbers, parent_id, parent_type, slot_hash = step
                where, place = _surface_and_transform(surface, numbers)
                place_ex(zone_id, obj_id, where, place, parent_id, tuple(parent_type), slot_hash)
                done.append("%s placed" % obj_id)
            elif kind == "move":
                _k, obj_id, surface, numbers, parent_id, parent_type, slot_hash = step
                if zone.find_object(obj_id) is None:
                    raise BuyRefused(lang.wire("%s is missing") % obj_id)
                where, place = _surface_and_transform(surface, numbers)
                # This function and not c_api_set_object_location: it sends SET_PARENT_TYPE (58). SEEN IN THE GAME
                # (16.12.): without it the player who moved the object cannot pick it up again: the click goes
                # through to the room and the object disappears.
                place_ex(zone_id, obj_id, where, place, parent_id, tuple(parent_type), slot_hash)
                reset(zone_id, obj_id)
                done.append("%s moved" % obj_id)
            elif kind == "funds":
                _k, amount, reason = step
                if not funds(amount, services.active_household_id(), reason, zone_id):
                    raise BuyRefused(lang.wire("Money %+d refused") % amount)
                done.append("money %+d" % amount)
            elif kind == "look":
                zone.find_object(step[1]).set_definition(step[2], False)
                done.append("%s looks different (%d)" % (step[1], step[2]))
            elif kind == "destroy":
                obj_id = step[1]
                obj = zone.find_object(obj_id)
                if obj is None:
                    raise BuyRefused(lang.wire("%s is missing") % obj_id)
                if len(sold) >= MAX_SOLD:
                    sold.clear()
                sold[obj_id] = _saved_object(obj)
                # SEEN IN THE GAME (19.12., the game's own buy mode): selling a counter puts the ball on it into the
                # household inventory first and pays for the counter alone. A player's game does that only with a
                # thing it has a copy of (lend_things has none of things on furniture); the others went with the
                # counter (18.12.), so they are put away here. VERIFIED: ClientObjectMixin.children_recursive_gen.
                for child in list(obj.children_recursive_gen()):
                    child_id = child.id         # 0 once it is put away
                    if child_id not in leaving and not getattr(child, "is_sim", False) and \
                            bb.move_object_to_household_inventory(
                                child, failure_flags=bb.HouseholdInventoryFlags.FORCE_OWNERSHIP):
                        done.append("%s from it into the household inventory" % child_id)
                destroy(zone_id, obj_id)
                done.append("%s removed" % obj_id)
            elif kind == "store":
                _k, obj_id, saved = step
                obj = zone.find_object(obj_id)
                if obj is not None:
                    stored = bb.move_object_to_household_inventory(
                        obj, failure_flags=bb.HouseholdInventoryFlags.FORCE_OWNERSHIP)
                elif saved:
                    stored = _store_data(saved)
                else:
                    stored = True       # went there together with what it stood on
                if not stored:
                    raise BuyRefused(lang.wire("%s cannot go into the household inventory") % obj_id)
                done.append("%s into the household inventory" % obj_id)
            elif kind == "take":
                bb.remove_object_from_household_inventory(step[1], services.active_household(), False)
                done.append("%s out of the household inventory" % step[1])
        return ", ".join(done)
    return closure


def _short(value, limit=120):
    text = repr(value)
    return text if len(text) <= limit else text[:limit] + "..."


GAME_LOG_REPEATS = 20     # the same game message at most this often into our log per "on"


def _game_log_text(message, args):
    """The game's own formatting (ProductionLogger.log): str.format with the args."""
    text = str(message)
    if args:
        try:
            text = text.format(*args)
        except Exception:
            text = "%s %s" % (text, _short(args, 300))
    return text


def _game_log_note(st, level, group, message, args, owner):
    """Writes one game message to our log; never raises, never recurses."""
    game_log = st.get("game_log")
    if game_log is None or game_log["busy"]:
        return
    game_log["busy"] = True
    try:
        key = (group, str(message))     # the text before .format: one key per kind of message
        seen = game_log["seen"].get(key, 0) + 1
        game_log["seen"][key] = seen
        if seen > GAME_LOG_REPEATS:
            return
        text = _game_log_text(message, args)
        if owner:
            text = "[%s] %s" % (owner, text)
        if seen == GAME_LOG_REPEATS:
            text += " (further ones are only counted)"
        (log.error if level == "error" else log.warn)("Game %s [%s]: %s" % (level, group, text))
    except Exception:
        pass
    finally:
        game_log["busy"] = False


def _wrap_log_method(level):
    """Logger.warn / Logger.error (self, message, *args, owner=None, ...)."""
    def factory(st, original):
        def sims4friends_log_method(self, message, *args, **kwargs):
            _game_log_note(st, level, getattr(self, "group", "?"), message, args,
                           kwargs.get("owner") or getattr(self, "default_owner", None))
            return original(self, message, *args, **kwargs)
        return sims4friends_log_method
    return factory


def _wrap_log_any_level(st, original):
    """Logger.log (self, message, *args, level, owner=None, ...): from warn up."""
    import sims4.log
    warn_level = getattr(sims4.log, "LEVEL_WARN", 2)
    error_level = getattr(sims4.log, "LEVEL_ERROR", 3)

    def sims4friends_log(self, message, *args, **kwargs):
        level = kwargs.get("level")
        if isinstance(level, int) and level >= warn_level:
            _game_log_note(st, "error" if level >= error_level else "warn", getattr(self, "group", "?"), message,
                           args, kwargs.get("owner") or getattr(self, "default_owner", None))
        return original(self, message, *args, **kwargs)
    return sims4friends_log


def _wrap_log_function(level):
    """sims4.log.warn / sims4.log.error (group, message, *args, owner=None, ...)."""
    def factory(st, original):
        def sims4friends_log_function(group, message, *args, **kwargs):
            _game_log_note(st, level, group, message, args, kwargs.get("owner"))
            return original(group, message, *args, **kwargs)
        return sims4friends_log_function
    return factory


_GAME_LOG_HOOKS = (
    ("log Logger.warn", "sims4.log", "Logger", "warn", _wrap_log_method("warn")),
    ("log Logger.error", "sims4.log", "Logger", "error", _wrap_log_method("error")),
    ("log Logger.log", "sims4.log", "Logger", "log", _wrap_log_any_level),
    ("log warn", "sims4.log", "", "warn", _wrap_log_function("warn")),
    ("log error", "sims4.log", "", "error", _wrap_log_function("error")),
)


def set_game_log(on):
    """Test switch: the game's warnings and errors into our log (on) or not.
    VERIFIED (core/sims4/log.pyc of the shipped game): Logger.log/debug/info/
    warn/error and the module functions debug/info/warn/error are empty
    (`return None`), so these messages are dropped without a trace; only
    Logger.exception/always do something. -> (number of functions, the
    {(group, text): count} of the switch-on just ended, or {})."""
    st = state()
    if on:
        st.setdefault("game_log", {"busy": False, "seen": {}})
        return _install(_GAME_LOG_HOOKS), {}
    return 0, (st.pop("game_log", None) or {}).get("seen", {})


def console_output(text, connection=None):
    """VERIFIED: sims4.commands.cheat_output(s, context) -> _commands.output.
    ASSUMED: it may be called outside of a running command, with the local
    client id as context."""
    try:
        import sims4.commands as commands
        if connection is None:
            connection = local_client_id()
        if connection is None:
            return False
        for line in str(text).split("\n"):
            commands.cheat_output(line, connection)
        return True
    except Exception:
        if _throttle.ok("console"):
            log.exception("Console output failed")
        return False


# ------------------------------------------------------------------ world

def zone_info():
    """-> {'id', 'running', 'shutting_down'} of the current zone or None.
    VERIFIED: services.current_zone(), Zone.is_zone_running / is_zone_shutting_down."""
    try:
        import services
        zone = services.current_zone()
        if zone is None:
            return None
        return {"id": int(getattr(zone, "id", 0) or 0),
                "running": bool(zone.is_zone_running),
                "shutting_down": bool(zone.is_zone_shutting_down)}
    except Exception:
        return None


def save_info():
    """-> {'guid', 'slot_id', 'slot_name', 'zone'}; missing parts are None.
    VERIFIED: PersistenceService.get_save_slot_proto_buff().slot_id/slot_name,
    get_save_slot_proto_guid(). ASSUMED: the guid is identical on every
    machine that loaded a copy of the same save file."""
    info = {"guid": None, "slot_id": None, "slot_name": None, "zone": None}
    try:
        import services
        zone = zone_info()
        if zone is not None:
            info["zone"] = zone["id"]
        persistence = services.get_persistence_service()
        if persistence is not None:
            try:
                slot = persistence.get_save_slot_proto_buff()
                if slot is not None:
                    info["slot_id"] = int(slot.slot_id)
                    info["slot_name"] = str(slot.slot_name)
            except Exception:
                pass
            try:
                guid = persistence.get_save_slot_proto_guid()
                if guid:
                    info["guid"] = int(guid)
            except Exception:
                pass
    except Exception:
        pass
    return info


_PACK_PREFIXES = ("EP", "GP", "SP", "FP")
_packs_warned = [False]


def running_packs():
    """Codes ('EP01', 'GP03', ...) of the packs the running game has
    available, sorted; None if that cannot be found out.
    VERIFIED (GAME_API 13): sims4.common.Pack is a game enum.Int whose
    metaclass has items() -> (name, value) pairs; sims4.common.is_available_pack(pack)
    returns False for packs in its unloaded_packs set and otherwise asks the
    native _zone.is_available_pack. (get_available_packs() applies the same
    check, but returns enum members; the names are needed here.)
    An empty list means "base game only", so it is only believed if the
    check already knows BASE_GAME; otherwise the answer is None.
    ASSUMED: _zone.is_available_pack is True exactly for the packs that are
    installed, owned and not disabled for this game start."""
    try:
        from sims4 import common
        codes = []
        for name, pack in common.Pack.items():
            name = str(name)
            if len(name) == 4 and name[:2] in _PACK_PREFIXES and name[2:].isdigit() \
                    and common.is_available_pack(pack):
                codes.append(name)
        if not codes and not common.is_available_pack(common.Pack.name_to_value["BASE_GAME"]):
            return None
        return sorted(codes)
    except Exception:
        if not _packs_warned[0]:      # asked every few seconds: say it once
            _packs_warned[0] = True
            log.exception("Packs of the running game unreadable - the launcher gets 'unknown'")
        return None


def household_sims():
    """-> [(sim_id, name)] of the sims the host's client can control.
    VERIFIED: client.selectable_sims is iterable over sim infos.
    ASSUMED: sim_info.sim_id / first_name / last_name."""
    out = []
    client = local_client()
    if client is None:
        return out
    try:
        for sim_info in client.selectable_sims:
            sim_id = getattr(sim_info, "sim_id", None) or getattr(sim_info, "id", None)
            if not sim_id:
                continue
            name = ("%s %s" % (getattr(sim_info, "first_name", ""), getattr(sim_info, "last_name", ""))).strip()
            out.append((int(sim_id), name or str(sim_id)))
    except Exception:
        if _throttle.ok("sims"):
            log.exception("Household Sims unreadable")
    return out


def is_saving():
    """True while the game saves (manually, automatically, before a travel).
    VERIFIED: persistence_service.save_timeline is set while saving, and the
    server tick skips zone.update then (GAME_API.md)."""
    try:
        import services
        persistence = services.get_persistence_service()
        return persistence is not None and getattr(persistence, "save_timeline", None) is not None
    except Exception:
        return False


def world_snapshot():
    """For the log: what this game shows of its world. A player sends it with
    "ready", the host compares it with its own (HostCtl._compare_view).
    VERIFIED: household.funds.money (sims/funds.py), time_service().sim_now
    (str: "hh:mm:ss.ms day:d week:w"). ASSUMED: sim.position.x/z."""
    out = {}
    try:
        import services
    except Exception:
        return out
    try:
        out["money"] = int(services.active_household().funds.money)
        out["household"] = int(services.active_household().id)
    except Exception:
        pass
    try:
        out["time"] = str(services.time_service().sim_now)
    except Exception:
        pass
    try:
        out["objects"] = len(services.object_manager())
    except Exception:
        pass
    places = {}
    client = local_client()
    try:
        for sim_info in (client.selectable_sims if client is not None else ()):
            sim = sim_info.get_sim_instance()
            if sim is not None:
                position = sim.position
                places[str(sim_info.sim_id)] = [round(float(position.x), 1), round(float(position.z), 1)]
    except Exception:
        pass
    if places:
        out["sims"] = places
    try:
        out["object_ids"] = sorted(objects_shown(world_only=True, quiet=True))
    except Exception:
        pass
    try:
        out["sim_ids"] = sorted(int(sim_id) for sim_id in services.sim_info_manager().keys())
    except Exception:
        pass
    try:
        out["stock_ids"] = stock_ids()
    except Exception:
        pass
    return out


def objects_shown(world_only=False, quiet=False):
    """Ids of the objects this game has handed its client: what stands in the world (sims included), and unless
    world_only what is in inventories and the props Sims hold.
    VERIFIED: Distributor.add_object sets visible_to_client. VERIFIED (1.130, scripts): services.object_manager /
    inventory_manager / prop_manager are DistributableObjectManagers and in services.client_object_managers(), which
    Client.get_objects_in_view_gen reads. SEEN IN THE GAME (18.12.): objects made with a parent (definition 145433)
    come to the players as OBJECT_CREATE under manager 1 and are not in object_manager(); an object taken out of an
    inventory comes without an OBJECT_CREATE."""
    import services
    out = set()
    for name in ("object_manager",) if world_only else ("object_manager", "inventory_manager", "prop_manager"):
        try:
            out.update(int(obj.id) for obj in getattr(services, name)().get_all()
                       if getattr(obj, "visible_to_client", False))
        except Exception:
            if not quiet and _throttle.ok("objects_shown " + name):
                log.exception("Objects of %s unreadable" % name)
    return out


def walkers():
    """Ids of the objects that walk or drive by themselves: Sims, and things like a robot vacuum. Their place
    changes without a SET_LOCATION. SEEN IN THE GAME (18.12.): one object crossed the lot and left it while the
    players kept its first place. ASSUMED (1.130, scripts): GameObject.routing_component is set for exactly these."""
    import services
    try:
        return set(int(obj.id) for obj in services.object_manager().get_all()
                   if getattr(obj, "routing_component", None) is not None)
    except Exception:
        if _throttle.ok("walkers"):
            log.exception("Walking objects unreadable")
        return set()


def set_host_active_sim(sim_id):
    """Host role: makes `sim_id` the host player's active sim again.
    VERIFIED: Client.set_active_sim_by_id(sim_id) (server/client.py) returns
    False if it already is the active one or cannot be selected."""
    client = local_client()
    if client is None:
        return False
    try:
        return bool(client.set_active_sim_by_id(int(sim_id)))
    except Exception:
        log.exception("The host's active Sim cannot be set")
        return False


def _send_panels(sim_info):
    """What the panels show about a sim of the household, as it is now.
    runtime.HOST_PANEL_OPS are the operations a player does not show of its
    own game because of this.
    VERIFIED: the parts of Client.on_sim_added_to_skewer that only send; the
    rest of it starts careers, whims and aspirations again. The buffs begin
    with a message that clears all; the mood they add up to is a message of its
    own (SEEN IN THE GAME 17.12.: "fine" without it). publish_inventory_items
    refuses a second time, so its messages are sent here.
    AspirationTracker.on_zone_load forgets what was sent and sends all of it,
    nothing else."""
    from protocolbuffers.DistributorOps_pb2 import SetWhimBucks
    from distributor.system import Distributor

    def inventory():
        sim = sim_info.get_sim_instance()
        if sim is not None:
            for _obj, op in sim.inventory_component.get_item_update_ops_gen():
                Distributor.instance().add_op_with_no_owner(op)

    def buffs():
        sim_info.Buffs.on_sim_added_to_skewer()
        sim_info.Buffs._publish_mood_update()

    def skills():
        for stat in sim_info.commodity_tracker:
            if stat.is_skill:
                type(stat).send_commodity_update_message(sim_info, stat.get_value(), stat.get_value())

    def note():      # compared with what was sent by tools/gametest/check_copy.py
        sim = sim_info.get_sim_instance()
        log.info("Panels of Sim %d: things %s, mood %d, %d traits" % (
            sim_info.id, sorted(o.id for o in sim.inventory_component) if sim is not None else [],
            sim_info.Buffs.get_mood().guid64, len(sim_info.trait_ids)))

    for name, send in (
            ("inventory", inventory),
            ("relationships", lambda: sim_info.relationship_tracker.send_relationship_info()),
            ("traits", lambda: sim_info.resend_trait_ids()),
            ("buffs", buffs),
            ("wishes", lambda: sim_info.whim_tracker and sim_info.whim_tracker.send_goals_update()),
            ("satisfaction", lambda: sim_info.send_satisfaction_points_update(SetWhimBucks.LOAD)),
            ("skills", skills),
            ("careers", lambda: sim_info.career_tracker.resend_career_data()),
            ("aspiration", lambda: sim_info.resend_primary_aspiration()),
            ("goals", lambda: sim_info.aspiration_tracker and sim_info.aspiration_tracker.on_zone_load()),
            ("milestones", lambda: sim_info.developmental_milestone_tracker and
             sim_info.developmental_milestone_tracker.send_all_milestones_update_to_client()),
            ("log", note)):
        try:
            send()
        except Exception:
            if _throttle.ok("panel_" + name):
                log.exception("Panel of a Sim cannot be sent: %s" % name)


def in_build_buy():
    """Is this PC's own buy or build mode open?"""
    import services
    return bool(services.current_zone().is_in_build_buy)


def _show_anew(gone, wanted):
    """Deletes the objects `gone` (ids) from the view, then creates `wanted`, parents first.
    -> (removed, created, wanted in that order)."""
    import distributor.ops
    import distributor.system
    from graph_algos import topological_sort
    from protocolbuffers.Consts_pb2 import MGR_OBJECT
    journal = distributor.system.Distributor.instance().journal
    removed = 0
    for obj_id in gone:
        seed = journal.JournalSeed(distributor.ops.ObjectDelete(), int(obj_id), MGR_OBJECT, None)
        journal.entries.append(journal._build_journal_entry(seed))
        removed += 1
    flush_output()
    try:
        order = topological_sort(wanted, lambda obj: obj.get_create_after_objs())
    except Exception:
        log.exception("Order of the objects cannot be found, unordered")
        order = wanted
    created = 0
    for obj in order:
        try:
            op = obj.get_create_op()
            if op is not None:
                journal.add(obj, op)
                created += 1
        except Exception:
            if _throttle.ok("copy_create"):
                log.exception("Object %s cannot be created" % getattr(obj, "id", "?"))
    return removed, created, order


def renew_objects(obj_ids):
    """Host role: shows objects anew, with everything that stands on them. -> how many.
    SEEN IN THE GAME (17.12.): if an object is moved by somebody else while it is held in the own buy mode, it falls out
    of the hand and stays invisible, also when its place is sent again. A delete and a create bring it back, even
    while it is held."""
    import services
    manager, wanted = services.object_manager(), []
    for obj_id in obj_ids:
        obj = manager.get(int(obj_id))
        if obj is None or obj.is_sim or not obj.visible_to_client:
            continue
        group = [obj] + list(obj.get_all_children_gen())
        if not any(one.is_sim for one in group):
            wanted += [one for one in group if one not in wanted]
    _show_anew([obj.id for obj in wanted], wanted)
    return len(wanted)


def lend_sim_infos(theirs):
    """Host role: gives a player the data of the Sims its game does not know
    (`theirs`: the ids it knows), for the caller to route to that player
    alone. -> how many.
    SEEN IN THE GAME (19.12., a player's recording of real players played
    into the game as player): a Sim made during the round, here a burglar,
    gets its SIM_INFO_CREATE once, when it is made. A player's game that loads
    a world afterwards (a travel) has no data of it, and its client then draws
    nothing for the Sim's body while everybody reacts to it; with the data
    given before the body is made it draws the Sim.
    VERIFIED: Distributor._add_ops_for_client_connect sends
    get_create_op() of all that Client.get_objects_in_view_gen yields, which
    is get_all_for_distribution() of every manager, the Sim infos' too.
    SEEN IN THE GAME (19.12., host with a simulated player, a Sim made by
    sims.spawnsimple): the operation reaches that player alone, 7.8 kB
    where the one at the Sim's making had 4.5 kB.
    The create operation alone is enough: a game as player given only the
    burglar's recorded one (4.7 kB, without the face, genes and physique
    that followed at his making) drew him."""
    import distributor.system
    import services
    journal = distributor.system.Distributor.instance().journal
    known, made = set(theirs), 0
    for sim_info in list(services.sim_info_manager().get_all_for_distribution()):
        if sim_info.sim_id in known:
            continue
        try:
            op = sim_info.get_create_op()
            if op is not None:
                journal.add(sim_info, op)
                made += 1
        except Exception:
            if _throttle.ok("lend_sim"):
                log.exception("Data of Sim %s cannot be sent" % getattr(sim_info, "sim_id", "?"))
    return made


def copy_world(theirs):
    """Host role: replaces what a player's game shows of the lot by the host's
    world, for the caller to route to that player alone, the way the game
    fills the view of a client that connects: removes every object the
    player's game shows (`theirs`, ids; a delete needs only the id), sends
    that on its own, then creates every object the host shows, parents first,
    the household's panels, the time with the needs behind it and, last, its
    money. -> (removed, created).
    VERIFIED: ops.ObjectDelete and Journal.JournalSeed/_build_journal_entry;
    obj.get_create_op() in the order of graph_algos.topological_sort over
    get_create_after_objs(), as Distributor._add_ops_for_client_connect does,
    with journal.add instead of add_object, which would create the objects
    again for the host's own client; SimInfoBaseWrapper.resend_outfits
    (SetSimOutfits) and resend_current_outfit (ChangeSimOutfit);
    Funds.send_money_update(vfx_amount).
    SEEN IN THE GAME (16.12.): the create of a sim does not bring the host's
    outfit along; the player's game showed the one it chose on loading.
    SEEN IN THE GAME (15.12.): a player's client took the deletes and creates
    of all 917 objects of a lot, sims included."""
    import services
    wanted = [obj for obj in services.object_manager().values() if getattr(obj, "visible_to_client", False)]
    removed, created, order = _show_anew(theirs, wanted)
    for obj in order:
        if not getattr(obj, "is_sim", False):
            continue
        try:
            sim_info = obj.sim_info
            sim_info.resend_outfits()
            sim_info.resend_current_outfit()
        except Exception:
            if _throttle.ok("copy_outfit"):
                log.exception("Outfit of Sim %s cannot be sent" % getattr(obj, "id", "?"))
    for sim_info in local_client().selectable_sims:
        _send_panels(sim_info)
    # SEEN IN THE GAME (19.12., replays of a player's recording): needs that come
    # before the new world's first SET_GAME_TIME are not shown (the bars keep
    # other values until the game's next update of them, a minute later);
    # the same needs directly behind that message are shown at once.
    # VERIFIED: GameClock._sync_clock_and_broadcast_gameclock sends the time as
    # the game does every few seconds; CommodityTracker.send_commodity_progress_update.
    try:
        services.game_clock_service()._sync_clock_and_broadcast_gameclock()
        for sim_info in local_client().selectable_sims:
            sim_info.commodity_tracker.send_commodity_progress_update(from_add=True)
    except Exception:
        if _throttle.ok("copy_needs"):
            log.exception("Needs cannot be sent")
    try:
        services.active_household().funds.send_money_update(vfx_amount=0)
    except Exception:
        if _throttle.ok("copy_money"):
            log.exception("Money cannot be sent")
    return removed, created

def sims_here():
    """Ids of the controllable sims that are on the loaded lot.
    VERIFIED: SimInfo.is_instanced()."""
    client = local_client()
    try:
        return frozenset(sim_info.sim_id for sim_info in client.selectable_sims if sim_info.is_instanced())
    except Exception:
        if _throttle.ok("sims_here"):
            log.exception("Sims present unreadable")
        return frozenset()


def active_sim_id():
    """Sim currently controlled by the local player, or None."""
    own = state().get("own_sim")
    if own is not None:
        return own                       # swapped for a moment (_wrap_goal_dialogs)
    client = local_client()
    try:
        sim_info = client.active_sim_info
        if sim_info is None:
            return None
        return int(getattr(sim_info, "sim_id", None) or sim_info.id)
    except Exception:
        return None


# ------------------------------------------------------------------ clock

def pause_push(reason):
    """Holds the game paused; returns a handle for pause_remove.
    VERIFIED: GameClock.push_speed(speed, source, validity_check, reason, immediate)
    and SITUATION sorting before UI_MODAL and GAMEPLAY.
    VERIFIED: push_speed first appends the request to the list
    speed_controllers[source] and then updates and broadcasts the speed; if
    that second part raises, the request is in force all the same and is
    returned here, so that it can be removed again.
    ASSUMED: a SITUATION request from a mod is not cleared by the game itself."""
    import clock
    import services
    game_clock = services.game_clock_service()
    source = clock.GameSpeedChangeSource.SITUATION
    before = list(game_clock.speed_controllers[source])
    try:
        return game_clock.push_speed(clock.ClockSpeedMode.PAUSED, source=source, reason=reason, immediate=True)
    except Exception:
        for request in game_clock.speed_controllers[source]:
            if not any(request is old for old in before):
                log.exception("Pause set, but the game reported an error doing it")
                return request
        raise


def pause_remove(request):
    """VERIFIED: GameClock.remove_request(request, source, reason, immediate)."""
    try:
        import clock
        import services
        services.game_clock_service().remove_request(
            request, source=clock.GameSpeedChangeSource.SITUATION, reason="Sims4Friends", immediate=True)
        return True
    except Exception:
        if _throttle.ok("pause_remove"):
            log.exception("Pause could not be lifted")
        return False


def clock_running():
    """True if the game clock is not paused. VERIFIED: GameClock.clock_speed."""
    try:
        import clock
        import services
        return services.game_clock_service().clock_speed != clock.ClockSpeedMode.PAUSED
    except Exception:
        return False


# ------------------------------------------------------------------ notification

def show_notification(text, title="Sims4Friends"):
    """Shows a notification to the local player only (caller wraps the call
    in Runtime.local_only so the send hook neither forwards nor drops it).
    VERIFIED: the UiDialogNotification idiom and build_msg().
    ASSUMED: Distributor.send_op_with_no_owner_immediate with a
    UI_NOTIFICATION_SHOW op displays it synchronously; needs a loaded zone."""
    from distributor.ops import GenericProtocolBufferOp
    from distributor.system import Distributor
    from protocolbuffers.DistributorOps_pb2 import Operation
    from sims4.localization import LocalizationHelperTuning
    from ui.ui_dialog_notification import UiDialogNotification
    notification = UiDialogNotification.TunableFactory().default(
        None,
        text=lambda **_: LocalizationHelperTuning.get_raw_text(text),
        title=lambda **_: LocalizationHelperTuning.get_raw_text(title))
    op = GenericProtocolBufferOp(Operation.UI_NOTIFICATION_SHOW, notification.build_msg())
    Distributor.instance().send_op_with_no_owner_immediate(op)
    return True


def open_test_window(sim_id, text):
    """Diagnosis: an OK/Cancel question and a notification owned by a sim,
    through the game's own show_dialog like everything else the game opens.
    VERIFIED: UiDialog(owner, text=..., title=...), show_dialog(on_response=f),
    f(dialog) after the answer, dialog.accepted."""
    import services
    from sims4.localization import LocalizationHelperTuning
    from ui.ui_dialog import UiDialogOkCancel
    from ui.ui_dialog_notification import UiDialogNotification
    owner = services.sim_info_manager().get(sim_id)

    def raw(value):
        return lambda **_: LocalizationHelperTuning.get_raw_text(value)

    def answered(dialog):
        log.info("Test window no. %s answered: %s" % (dialog.dialog_id, "OK" if dialog.accepted else "Cancel"))
    for kind, extra in ((UiDialogNotification, {}), (UiDialogOkCancel, {"on_response": answered})):
        kind.TunableFactory().default(owner, text=raw(text), title=raw("Sims4Friends")).show_dialog(**extra)
