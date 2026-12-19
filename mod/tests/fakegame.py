"""A stand-in for the game's script API, shaped after docs/GAME_API.md.

install() puts fake modules into sys.modules; uninstall() removes them and
the hook state parked on sys. Only what the mod touches is modelled.
"""
import collections
import functools
import inspect
import sys
import types
import weakref

from sims4friends_mod import pbwire   # the test modules put mod/ on sys.path first

MODULE_NAMES = ("objects", "objects.system", "objects.client_object_mixin", "objects.object_enums",
                "omega", "game_services", "sims4", "sims4.commands", "sims4.common", "zone", "services",
                "clock", "distributor", "distributor.system", "ui", "ui.screen_slam", "situations",
                "situations.base_situation", "situations.situation_goal", "server", "server.client", "ui.ui_dialog",
                "server_commands", "server_commands.live_drag_commands", "routing", "sims4.math", "sims4.log",
                "interactions", "interactions.interaction_messages", "interactions.utils",
                "interactions.utils.adventure", "interactions.utils.loot_ops", "interactions.social",
                "interactions.social.social_super_interaction", "interactions.interaction_queue",
                "interactions.base.super_interaction", "zone_spin_up_service", "build_buy")


def op(op_type, data=b""):
    """One DistributorOps Operation (type, data) as protobuf bytes."""
    return pbwire.varint_field(1, op_type) + pbwire.bytes_field(2, data)


def entry(manager, obj, ops):
    channel = pbwire.bytes_field(1, pbwire.varint_field(1, manager) + pbwire.varint_field(2, obj))
    return pbwire.bytes_field(1, channel) + pbwire.bytes_field(2, b"".join(pbwire.bytes_field(1, o) for o in ops))


def view_update(entries):
    return b"".join(pbwire.bytes_field(1, e) for e in entries)


class Fake(object):
    """Handle on the fake world for assertions."""

    def __init__(self):
        self.sent = []            # (session_id, msg_id, data) accepted by the native client
        self.known_sessions = {1}
        self.ticks = 0
        self.console = []         # (text, context)
        self.commands = {}        # native command table: alias -> closure
        self.executed = []        # (name, args, kwargs, active sim id) of commands that really ran
        self.client = None
        self.zone = None
        self.sim_infos = {}
        self.game_clock = None
        self.distributor = None
        self.teardown_messages = []   # (msg_id, data) the zone flushes to its client while tearing down
        self.modules = {}

    def execute(self, alias, *args, **kwargs):
        """What the native side does for a console/UI command (ASSUMED shape)."""
        return self.commands[alias](*args, _session_id=kwargs.get("session", 1))

    def tick(self, count=1):
        """One server tick like c_api_server_tick: the (hooked) on_tick first,
        the distributor's queued events at the end."""
        for _ in range(count):
            self.modules["game_services"].on_tick()
            self.distributor.process()

    def leave_zone(self, messages=()):
        """What c_api_request_client_disconnect does for travel / main menu /
        quit, all inside one native call (no server tick in between)."""
        self.teardown_messages = list(messages)
        return self.zone.on_teardown(self.client)

    def finish_loading(self):
        self.zone.on_loading_screen_animation_finished()

    def spin_up(self, limit=200, between=None):
        """The end of loading a lot: the hitting-their-marks sequence that
        Zone.update runs while the zone is HITTING_THEIR_MARKS (GAME_API),
        one state step per server tick, without the hooked on_tick.
        `between(step)` runs after every step. -> steps until it was done."""
        module = self.modules["zone_spin_up_service"]
        service = module.ZoneSpinUpService()
        service.start_hitting_their_marks_sequence()
        for step in range(1, limit + 1):
            if service.update():
                return step
            self.distributor.process()
            if between is not None:
                between(step)
        return None

    def game_send(self, msg_id, data, session_id=1):
        """The simulation sends to its client (Client.send_message looks omega.send up each time)."""
        return self.modules["omega"].send(session_id, msg_id, data)


class SimInfo(object):
    def __init__(self, sim_id, first, last="Test"):
        self.sim_id = sim_id
        self.id = sim_id
        self.first_name = first
        self.last_name = last
        self.here = True
        self.hidden = False      # at work: there, but found only when hidden Sims are asked for
        self.sim_info = self
        self.si_state, self.queue = [], []     # what the Sim runs and has queued
        self.ui_manager = types.SimpleNamespace(refresh_ui_data=lambda: None)     # see interface()

    def find_interaction_by_id(self, number):
        return next((i for i in self.si_state + list(self.queue) if getattr(i, "id", None) == number), None)

    def find_continuation_by_id(self, number):
        return None

    def get_create_op(self):
        return op(43, b"sim %d" % self.sim_id)         # SIM_INFO_CREATE

    @property
    def _hidden_flags(self):
        return 1 if self.hidden else 0

    def is_instanced(self):
        return self.here

    def get_sim_instance(self, allow_hidden_flags=0):
        return self if self.here and (allow_hidden_flags or not self.hidden) else None

    def ref(self):
        return weakref.ref(self)


class Client(object):
    def __init__(self, session_id, sims):
        self.id = session_id
        self.active = True
        self.selectable_sims = list(sims)
        self._active_sim_info = sims[0] if sims else None
        self._choice_menu = None
        self._interaction_parameters = {}

    @property
    def active_sim_info(self):
        return self._active_sim_info


class PackMeta(type):
    """The part of the game's enum.Metaclass the mod uses (GAME_API 13)."""

    def items(cls):
        return cls.name_to_value.items()

    def __iter__(cls):
        return iter(cls.name_to_value.values())


class SpeedRequest(object):
    def __init__(self, speed, reason):
        self.speed = speed
        self.reason = reason


DROP_SOURCE = """
def c_api_live_drag_end(zone_id, obj_id, routing_surface, transform, parent_id, joint_name_or_hash, slot_hash):
    obj = fake.things.get(obj_id)
    if obj is None:
        return
    location = (zone_id, routing_surface, transform, parent_id, joint_name_or_hash, slot_hash)
    fake.client.end_live_drag(obj, end_system=2, location=location)
    return obj
"""


class Thing(object):
    """An object in a sim's inventory or in the world."""
    def __init__(self, obj_id, things):
        self.id = obj_id
        self.definition = types.SimpleNamespace(id=obj_id + 9000)
        self.state_index = 0
        self.reserved = False
        self.location = None
        self.sold = False
        self.things = things
        self.household_owner_id = 0
        self.on_it = []             # what stands on it

    def children_recursive_gen(self, include_self=False):
        return iter(self.on_it)

    def set_household_owner_id(self, household_id):
        self.household_owner_id = household_id

    def get_household_owner_id(self):
        return self.household_owner_id

    def save_object(self, object_list, from_bb=False):
        return types.SimpleNamespace(SerializeToString=lambda: b"%d:as it was" % self.id)

    def destroy(self, source=None, cause=None):
        del self.things[self.id]


def draggable_client(fake):
    """server.client.Client as far as dragging goes: one player, four attributes."""
    def send(op_type, obj_id, following=None):
        data = pbwire.fixed64_field(1, obj_id)
        if following is not None:
            data += pbwire.fixed64_field(4, following)
        fake.distributor.journal.append(entry(0, 0, [op(op_type, data)]))

    class DragClient(Client):
        def __init__(self, session_id, sims):
            Client.__init__(self, session_id, sims)
            self._live_drag_objects = []
            self._live_drag_start_system = 0
            self._live_drag_is_stack = False
            self._live_drag_sell_dialog_active = False

        def start_live_drag(self, live_drag_object, start_system, is_stack, should_send_start_message=True):
            live_drag_object.reserved = True
            self._live_drag_objects.append(live_drag_object)
            self._live_drag_start_system = start_system
            if should_send_start_message:
                send(168, live_drag_object.id, 5)

        def cancel_live_drag_on_objects(self):
            for obj in self._live_drag_objects:
                obj.reserved = False
            self._live_drag_objects = []

        def cancel_live_drag(self, live_drag_object, end_system=0):
            if live_drag_object.reserved:
                self.cancel_live_drag_on_objects()
            self.send_live_drag_cancel(live_drag_object.id, end_system)

        def send_live_drag_cancel(self, live_drag_object_id, live_drag_end_system=0):
            send(170, live_drag_object_id)
            if not self._live_drag_sell_dialog_active:
                self._live_drag_objects = []

        def end_live_drag(self, source_object, target_object=None, end_system=0, location=None):
            if source_object not in self._live_drag_objects:
                return self.send_live_drag_cancel(source_object.id, end_system)
            self.cancel_live_drag_on_objects()
            source_object.location = location
            send(169, source_object.id)

        def sell_live_drag_object(self, live_drag_object):
            def answered(accepted):
                send(169, live_drag_object.id)
                live_drag_object.sold = accepted
                self.cancel_live_drag_on_objects()
            fake.dialogs[90] = answered
            fake.distributor.add_event(40, pbwire.varint_field(1, 90) + pbwire.varint_field(5, live_drag_object.id))
    return DragClient


def install(sim_count=4, zone_id=77, save_guid=1234, slot_name="Slot_00000001"):
    fake = Fake()

    # ---- omega
    omega = types.ModuleType("omega")

    def _send(session_id, msg_id, data):
        if session_id not in fake.known_sessions:
            return False
        fake.sent.append((session_id, msg_id, bytes(data)))
        return True

    def send(session_id, msg_id, data):
        if not omega._send(session_id, msg_id, data):
            raise KeyError("Failed to find ZoneSessionContext")
    omega._send = _send
    omega.send = send

    # ---- game_services
    game_services = types.ModuleType("game_services")

    def on_tick():
        fake.ticks += 1
    game_services.on_tick = on_tick

    # ---- sims4.commands (same structure as the game's module)
    sims4 = types.ModuleType("sims4")
    sims4.__path__ = []
    commands = types.ModuleType("sims4.commands")
    sims4.commands = commands

    class CommandType(object):
        DebugOnly = 1
        Automation = 3
        Cheat = 4
        Live = 5
    commands.CommandType = CommandType
    commands.cheats_enabled = False
    commands.is_command_available = lambda command_type: True

    def parse_args(spec, args, account):
        args = list(args)
        for index, name in enumerate(spec.args):
            if index >= len(args):
                break
            arg_type = spec.annotations.get(name)
            if arg_type is not None and isinstance(args[index], str):
                args[index] = arg_type(args[index], 0) if arg_type is int else arg_type(args[index])
        return args
    commands.parse_args = parse_args

    def cheat_output(s, context):
        fake.console.append((s, context))
    commands.cheat_output = cheat_output

    def Command(*aliases, command_type=CommandType.DebugOnly):
        relevant_type = command_type

        def named_command(func):
            if relevant_type == CommandType.DebugOnly:
                return
            name = aliases[0]
            full_arg_spec = inspect.getfullargspec(func)

            def invoke_command(*args, _session_id=0, **kw):
                if "_connection" in full_arg_spec.args or "_connection" in full_arg_spec.kwonlyargs:
                    kw["_connection"] = _session_id
                # module globals are looked up on every call, like LOAD_GLOBAL in the game
                args = commands.parse_args(full_arg_spec, args, _session_id)
                try:
                    if not commands.is_command_available(relevant_type):
                        return
                    fake.telemetry = name      # the game's closure uses `name` too (free variable)
                    return func(*args, **kw)
                except BaseException as e:
                    commands.cheat_output("Error: {}".format(e), _session_id)
                    raise
            invoke_command.__name__ = "invoke_command ({})".format(name)
            for alias in aliases:
                fake.commands[alias] = invoke_command
            return func
        return named_command
    commands.Command = Command

    # ---- sims4.log as shipped: Logger.log/warn/error and the module's
    # warn/error are empty (GAME_API: the game's own log).
    game_log = types.ModuleType("sims4.log")
    sims4.log = game_log
    game_log.LEVEL_DEBUG, game_log.LEVEL_INFO, game_log.LEVEL_WARN, game_log.LEVEL_ERROR = 0, 1, 2, 3

    class Logger(object):
        def __init__(self, group, default_owner=None, key_words=None):
            self.group = group
            self.default_owner = default_owner

        def log(self, message, *args, level, owner=None, trigger_breakpoint=False):
            return None

        def warn(self, message, *args, owner=None, trigger_breakpoint=False):
            return None

        def error(self, message, *args, owner=None, trigger_breakpoint=False,
                  trigger_callback_on_error_or_exception=True):
            return None
    game_log.Logger = Logger
    game_log.warn = lambda group, message, *args, owner=None, trigger_breakpoint=False: None
    game_log.error = lambda group, message, *args, owner=None, trigger_breakpoint=False: None

    # ---- sims4.common: Pack enum (every pack the game knows) and the
    # availability check (what is installed and not switched off)
    common = types.ModuleType("sims4.common")
    sims4.common = common
    names = ["BASE_GAME", "SP01", "GP01", "EP01", "FP01", "GP02", "EP02", "SP99"]
    Pack = PackMeta("Pack", (int,), {"name_to_value": dict((n, i) for i, n in enumerate(names))})
    common.Pack = Pack
    fake.available_packs = {"BASE_GAME", "EP01", "GP02", "SP01"}
    common.unloaded_packs = set()

    def is_available_pack(pack):
        if pack in common.unloaded_packs:
            return False
        return names[pack] in fake.available_packs
    common.is_available_pack = is_available_pack

    # ---- clock
    clock = types.ModuleType("clock")

    class ClockSpeedMode(object):
        PAUSED = 0
        NORMAL = 1

    class GameSpeedChangeSource(object):
        SITUATION = 0
        UI_MODAL = 1
        GAMEPLAY = 2
    clock.ClockSpeedMode = ClockSpeedMode
    clock.GameSpeedChangeSource = GameSpeedChangeSource

    class GameClock(object):
        def __init__(self):
            self.requests = {0: [], 1: [], 2: []}
            self.speed_controllers = self.requests     # the game's name for it
            self.base_speed = ClockSpeedMode.NORMAL
            self.broadcast_error = None   # raised by the speed update, after the request list changed

        def push_speed(self, speed, source=2, validity_check=None, reason="", immediate=False):
            request = SpeedRequest(speed, reason)
            self.requests[source].append(request)
            if self.broadcast_error is not None:
                raise self.broadcast_error
            return request

        def remove_request(self, request, source=2, reason="", immediate=False):
            if request in self.requests[source]:
                self.requests[source].remove(request)
            if self.broadcast_error is not None:
                raise self.broadcast_error

        @property
        def clock_speed(self):
            for source in sorted(self.requests):
                if self.requests[source]:
                    return self.requests[source][-1].speed
            return self.base_speed
    fake.game_clock = GameClock()
    clock.g_set_game_time_serial_number = 0
    fake.server_ticks = 5000

    # ---- zone
    zone = types.ModuleType("zone")

    class ClientObjectMixin(Thing):
        def set_definition(self, definition_id, ignore_rig_footprint=False):
            fake.buy_calls.append(("look", self.id, definition_id))
            self.definition.id = definition_id
            return True
    mixin = types.ModuleType("objects.client_object_mixin")
    mixin.ClientObjectMixin = ClientObjectMixin
    fake.things = {}
    for i in (501, 502, 503):
        fake.things[i] = ClientObjectMixin(i, fake.things)

    # ---- objects
    def create_object(definition_id, obj_id=0, obj_state=0, loc_type=None):
        thing = fake.things[obj_id] = ClientObjectMixin(obj_id, fake.things)
        thing.definition.id, thing.state_index, thing.loc_type = definition_id, obj_state, loc_type
        return thing
    objects = types.ModuleType("objects")
    objects.ALL_HIDDEN_REASONS = 7
    objects.__path__ = []
    objects.system = types.ModuleType("objects.system")
    objects.system.create_object = create_object
    # buy mode (build_buy.pyc, objects/system.pyc): what the program calls
    fake.buy_calls = []
    fake.funds = 1000
    fake.next_id = 900

    def c_api_create_object(zone_id, def_id, obj_id, obj_state, loc_type, content_source=0):
        if not obj_id:
            fake.next_id += 1
            obj_id = fake.next_id
        fake.buy_calls.append(("create", obj_id, def_id))
        return create_object(def_id, obj_id, obj_state, loc_type)

    def c_api_destroy_object(zone_id, obj_or_id):
        obj_id = getattr(obj_or_id, "id", obj_or_id)
        fake.buy_calls.append(("destroy", obj_id))
        fake.things[obj_id].destroy()

    def c_api_reset_object(zone_id, obj_or_id):
        fake.buy_calls.append(("reset", getattr(obj_or_id, "id", obj_or_id)))
        return True
    objects.system.c_api_create_object = c_api_create_object
    objects.system.c_api_destroy_object = c_api_destroy_object
    objects.system.c_api_reset_object = c_api_reset_object
    for name in ("c_api_set_buildbuy_use_flags", "c_api_set_parent_object", "c_api_clear_parent_object",
                 "c_api_set_modular_pieces", "c_api_clear_modular_pieces"):
        setattr(objects.system, name, lambda *args: None)
    build_buy = types.ModuleType("build_buy")

    def c_api_set_object_location_ex(zone_id, obj_id, surface, transform, parent_id, parent_type_info, slot_hash):
        fake.buy_calls.append(("place", obj_id, parent_id, tuple(parent_type_info), slot_hash))
        fake.things[obj_id].location = sys.modules["sims4.math"].Location(transform, surface)

    def c_api_set_object_location(zone_id, obj_id, surface, transform):
        fake.buy_calls.append(("move_to", obj_id))
        fake.things[obj_id].location = sys.modules["sims4.math"].Location(transform, surface)

    def c_api_modify_household_funds(amount, household_id, reason, zone_id):
        fake.buy_calls.append(("funds", amount, household_id, reason))
        fake.funds += amount
        return fake.funds >= 0

    # household inventory: object id -> saved data (bytes)
    fake.stock = {}

    class ObjectData(object):
        def __init__(self, data=b""):
            self.data = data

        def ParseFromString(self, data):
            self.data = bytes(data)

        def SerializeToString(self):
            return self.data

    def c_api_house_inv_obj_added(zone_id, household_id, obj_id, def_id):
        fake.buy_calls.append(("stored", obj_id))

    def c_api_house_inv_obj_removed(zone_id, household_id, obj_id, def_id):
        fake.buy_calls.append(("taken", obj_id))

    def copy_objectdata_to_household_inventory(data, household):
        obj_id = int(data.data.split(b":")[0])
        fake.stock[obj_id] = data.data
        build_buy.c_api_house_inv_obj_added(77, household.id, obj_id, 0)
        return True

    def move_object_to_household_inventory(obj, failure_flags=0):
        fake.stock[obj.id] = b"%d:moved" % obj.id
        obj.destroy()
        build_buy.c_api_house_inv_obj_added(77, 4242, obj.id, 0)
        return True

    def remove_object_from_household_inventory(obj_id, household, update_funds=True):
        assert update_funds is False
        del fake.stock[obj_id]
        build_buy.c_api_house_inv_obj_removed(77, household.id, obj_id, 0)

    def get_object_data_from_household_inventory(obj_id, household_id):
        return ObjectData(fake.stock[obj_id]) if obj_id in fake.stock else None
    build_buy.HouseholdInventoryFlags = types.SimpleNamespace(FORCE_OWNERSHIP=1)
    build_buy.get_object_ids_in_household_inventory = lambda household_id: list(fake.stock)
    build_buy.object_exists_in_household_inventory = lambda obj_id, household_id: obj_id in fake.stock
    for function in (c_api_house_inv_obj_added, c_api_house_inv_obj_removed, copy_objectdata_to_household_inventory,
                     move_object_to_household_inventory, remove_object_from_household_inventory,
                     get_object_data_from_household_inventory):
        setattr(build_buy, function.__name__, function)
    buffers = types.ModuleType("protocolbuffers")
    buffers.FileSerialization_pb2 = types.SimpleNamespace(
        ObjectData=ObjectData, ObjectList=lambda: types.SimpleNamespace(objects=[]))
    fake.file_buffers = buffers

    def session(is_open):
        fake.zone.is_in_build_buy = is_open
        return True
    build_buy.c_api_buildbuy_session_begin = lambda zone_id, account_id: session(True)
    build_buy.c_api_buildbuy_session_end = lambda zone_id, account_id, zone_data_change=0: session(False)
    for name in ("c_api_wall_contour_update", "c_api_buildbuy_zones_changed"):
        setattr(build_buy, name, lambda *args: None)
    build_buy.c_api_set_object_location_ex = c_api_set_object_location_ex
    build_buy.c_api_set_object_location = c_api_set_object_location
    build_buy.c_api_modify_household_funds = c_api_modify_household_funds
    objects.object_enums = types.ModuleType("objects.object_enums")
    objects.object_enums.ItemLocation = types.SimpleNamespace(ON_LOT=1, SIM_INVENTORY=3)
    fake.dialogs = {}

    def respond(dialog_id, response):
        answered = fake.dialogs.pop(dialog_id, None)
        if answered is not None:
            answered(response == 1)
        # UiDialogService._dialog_cancel_internal
        fake.distributor.add_event(157, pbwire.varint_field(1, dialog_id))

    class Zone(object):
        def __init__(self, zone_id):
            self.id = zone_id
            self.is_zone_running = True
            self.is_zone_shutting_down = False
            self.is_in_build_buy = False
            self.loading_finished = 0
            self.ui_dialog_service = types.SimpleNamespace(dialog_respond=respond)

        def find_object(self, obj_id):
            return fake.things.get(obj_id)

        def on_loading_screen_animation_finished(self):
            self.loading_finished += 1
            return "original-result"

        def on_teardown(self, client):
            # like the game: the state changes first, then the final
            # messages are flushed to the client
            self.teardowns = getattr(self, "teardowns", 0) + 1
            self.is_zone_running = False
            self.is_zone_shutting_down = True
            for msg_id, data in fake.teardown_messages:
                sys.modules["omega"].send(client.id, msg_id, data)
            return "teardown-result"
    zone.Zone = Zone
    fake.zone = Zone(zone_id)

    # ---- services
    sims = [SimInfo(100 + i, "Sim%d" % i) for i in range(sim_count)]
    fake.sim_infos = dict((s.sim_id, s) for s in sims)
    GameClient = draggable_client(fake)
    fake.client = GameClient(1, sims)
    fake.client.send_selectable_sims_update = lambda: None
    interactions = types.ModuleType("interactions")
    interactions.interaction_messages = types.ModuleType("interactions.interaction_messages")
    interactions.interaction_messages.send_interactions_removeall_msg = lambda sim, immediate=False: None
    interactions.interaction_messages.send_interactions_remove_msg = lambda sim, gone, immediate=False: fake.game_send(
        25, b"remove %d from %d" % (gone[0].interaction_id, sim.id))

    def interface(update):
        """From now on the game answers when the queues and the sim bar are asked for."""
        def clear(sim, immediate=False):
            fake.game_send(26, b"clear %d" % sim.id)
        interactions.interaction_messages.send_interactions_removeall_msg = clear
        for sim in sims:
            sim.ui_manager.refresh_ui_data = lambda sim=sim: fake.game_send(22, b"queue %d" % sim.id)
        fake.client.send_selectable_sims_update = lambda: fake.game_send(11, update)
    fake.interface = interface
    services = types.ModuleType("services")

    class ClientManager(object):
        def get_first_client(self):
            return fake.client

    class SimInfoManager(object):
        def get(self, sim_id):
            return fake.sim_infos.get(sim_id)

        def keys(self):
            return fake.sim_infos.keys()

        def get_all_for_distribution(self):
            return fake.sim_infos.values()

        def instanced_sims_gen(self, allow_hidden_flags=0):
            return (sim for sim in fake.client.selectable_sims if sim.here and (allow_hidden_flags or not sim.hidden))

    class Slot(object):
        slot_id = 1

    class Persistence(object):
        def get_save_slot_proto_buff(self):
            slot = Slot()
            slot.slot_name = fake.slot_name
            return slot

        def get_save_slot_proto_guid(self):
            return fake.save_guid

        def get_sim_proto_buff(self, sim_id):
            return None if sim_id in fake.sims_made else object()
    fake.sims_made = set()            # ids of Sims the game made since the save was loaded
    services.get_zone_situation_manager = lambda: types.SimpleNamespace(
        get_situations_sim_is_in=lambda sim: getattr(sim, "situations", ()))
    fake.save_guid = save_guid
    fake.slot_name = slot_name
    services.client_manager = lambda: ClientManager()
    services.sim_info_manager = lambda: SimInfoManager()
    services.definition_manager = lambda: types.SimpleNamespace(get=lambda i: i if i < 100000000 else None)
    services.current_zone = lambda: fake.zone
    services.game_clock_service = lambda: fake.game_clock
    services.server_clock_service = lambda: types.SimpleNamespace(ticks=lambda: fake.server_ticks)
    services.get_persistence_service = lambda: Persistence()
    services.active_sim_info = lambda: fake.client.active_sim_info
    fake.sim_now = 100                # minutes of the game
    services.time_service = lambda: types.SimpleNamespace(sim_now=fake.sim_now)
    services.active_household_id = lambda: 4242
    services.active_household = lambda: types.SimpleNamespace(id=4242, funds=types.SimpleNamespace(money=fake.funds))

    # ---- careers: what the two job windows without a dialog id depend on
    class Career(object):
        guid64 = 900
        _pending_promotion = False

    class CareerTracker(object):
        def __init__(self):
            self.careers = {900: Career()}

        def get_career_by_uid(self, uid):
            return self.careers.get(uid)
    for sim in sims:
        sim.sim_info = sim
        sim.career_tracker = CareerTracker()
    fake.career_service = types.SimpleNamespace(_save_lock=None)
    services.get_career_service = lambda: fake.career_service

    # ---- dropping an object: called by the program, not a command
    server, server_client = types.ModuleType("server"), types.ModuleType("server.client")
    server_client.Client = GameClient
    ui_dialog = types.ModuleType("ui.ui_dialog")
    ui_dialog.ButtonType = types.SimpleNamespace(DIALOG_RESPONSE_CANCEL=10002)
    routing, sims4_math = types.ModuleType("routing"), types.ModuleType("sims4.math")
    sims4.math = sims4_math

    routing.SurfaceType = types.SimpleNamespace(SURFACETYPE_WORLD=0, SURFACETYPE_OBJECT=1, SURFACETYPE_POOL=2)
    routing.SurfaceIdentifier = collections.namedtuple("SurfaceIdentifier", "primary_id secondary_id type")
    sims4_math.Vector3 = collections.namedtuple("Vector3", "x y z")
    sims4_math.Quaternion = collections.namedtuple("Quaternion", "x y z w")
    sims4_math.Transform = collections.namedtuple("Transform", "translation orientation")
    sims4_math.Location = collections.namedtuple("Location", "transform routing_surface")
    server_commands = types.ModuleType("server_commands")
    server_commands.__path__ = server.__path__ = []
    drag_commands = types.ModuleType("server_commands.live_drag_commands")
    server_commands.live_drag_commands = drag_commands
    drag_commands.fake = fake

    def exception_protected(function):
        @functools.wraps(function)
        def wrapper(*args, **kwargs):
            return function(*args, **kwargs)
        return wrapper
    exec(DROP_SOURCE, drag_commands.__dict__)
    drag_commands.c_api_live_drag_end = exception_protected(drag_commands.c_api_live_drag_end)

    # ---- the three places that only know the active Sim
    ui, screen_slam = types.ModuleType("ui"), types.ModuleType("ui.screen_slam")
    situations = types.ModuleType("situations")
    base_situation = types.ModuleType("situations.base_situation")
    situation_goal = types.ModuleType("situations.situation_goal")
    for package in (ui, situations):
        package.__path__ = []

    class ScreenSlam(object):
        active_sim_only = True

        def send_screen_slam_message(self, sim_info, *tokens):
            if sim_info is not None and (not self.active_sim_only or sim_info is fake.client.active_sim_info):
                fake.distributor.journal.append(entry(3, sim_info.id, [op(16, b"") + pbwire.varint_field(3, 207)]))
    screen_slam.ScreenSlam = ScreenSlam

    class BaseSituation(object):
        screen_slam_gold = None

        def __init__(self, sims):
            self.sims = sims
            self.on_score = None

        def all_sims_in_situation_gen(self):
            return iter(self.sims)

        def on_remove(self):
            if self.on_score is not None:
                self.on_score()
            self.screen_slam_gold.send_screen_slam_message(services.active_sim_info(), "name")
    base_situation.BaseSituation = BaseSituation

    class SituationGoal(object):
        def __init__(self, sim_info, situation):
            self._sim_info, self._situation = sim_info, situation

        def _display_goal_completed_dialogs(self):
            owner = services.active_sim_info().id
            fake.distributor.add_event(40, pbwire.varint_field(1, 60) + pbwire.varint_field(5, owner), immediate=True)
    situation_goal.SituationGoal = SituationGoal

    # ---- questions after an interaction (interactions/utils/adventure.pyc)
    adventure = types.ModuleType("interactions.utils.adventure")
    loot_ops = types.ModuleType("interactions.utils.loot_ops")

    class AddTraitLootOp(object):
        def __init__(self, subject):
            self.subject = subject
    loot_ops.AddTraitLootOp = AddTraitLootOp

    class AdventureMoment(object):
        """The Sim `actor` did something with `target`; one answer gives a trait to each of `subjects`."""
        def __init__(self, actor, target, subjects):
            self._sim = actor
            self.resolver = types.SimpleNamespace(get_participant={"Actor": actor, "TargetSim": target}.get)
            loot = types.SimpleNamespace(
                get_loot_ops_gen=lambda resolver: iter([(object(), False)] + [(AddTraitLootOp(s), False) for s in subjects]))
            result = types.SimpleNamespace(loot_actions=(loot,))
            self._finish_actions = (types.SimpleNamespace(action_results=(result,)),)

        def _get_dialog(self):
            return types.SimpleNamespace(_owner=self._sim.ref())

        def run_adventure(self):
            owner = self._get_dialog()._owner().id
            fake.distributor.add_event(40, pbwire.varint_field(1, 60) + pbwire.varint_field(5, owner), immediate=True)
    adventure.AdventureMoment = AdventureMoment

    # ---- a conversation that waits for the other Sim (interactions/social/social_super_interaction.pyc)
    social = types.ModuleType("interactions.social.social_super_interaction")

    sup = types.ModuleType("interactions.base.super_interaction")

    class SuperInteraction(object):
        def get_sims_with_invalid_paths(self):
            return set()
    sup.SuperInteraction = SuperInteraction

    class SocialSuperInteraction(SuperInteraction):
        cancel_on_user_directed_action = True

        def __init__(self, sim, target_sim, source="menu"):
            self.sim, self.target, self.target_sim, self.is_finishing = sim, target_sim, target_sim, False
            self.context = types.SimpleNamespace(source=source, SOURCE_PIE_MENU="menu")
            self._waiting_start_time = services.time_service().sim_now
            self.super_interaction, self.social_group = self, None

        def _check_target_status(self):
            if services.time_service().sim_now - self._waiting_start_time > 10:
                self.is_finishing = True
    social.SocialSuperInteraction = SocialSuperInteraction

    # ---- an order for a Sim ends its conversation (interactions/interaction_queue.pyc)
    queue = types.ModuleType("interactions.interaction_queue")

    class InteractionQueue(list):
        def __init__(self, sim):
            self.sim = sim

        def _on_user_driven_action(self, interaction):
            for si in self.sim.si_state:
                if si.cancel_on_user_directed_action and si is not interaction.super_interaction:
                    si.is_finishing = True
    queue.InteractionQueue = InteractionQueue

    # ---- distributor.system (one client, queued events; GAME_API 2.3)
    distributor = types.ModuleType("distributor")
    distributor.__path__ = []
    system = types.ModuleType("distributor.system")
    distributor.system = system

    class Journal(list):
        """ViewUpdate entries (bytes), sent by process()."""
        def add(self, obj, operation, ignore_deferral=False):
            self.append(entry(3, obj.id, [operation]))

    class Distributor(object):
        def __init__(self):
            self.client = fake.client
            self.events = []
            self.journal = Journal()

        @classmethod
        def instance(cls):
            return fake.distributor

        def add_event(self, msg_id, msg, immediate=False):
            if self.client is None:
                return
            self.events.append((msg_id, msg))
            if immediate:
                self.process_events()

        def process_events(self):
            for msg_id, msg in self.events:
                # Client.send_message -> omega.send (looked up on every call)
                sys.modules["omega"].send(self.client.id, msg_id, msg)
            del self.events[:]

        def process(self):
            self.process_events()
            if self.journal:
                update, self.journal = view_update(self.journal), Journal()
                sys.modules["omega"].send(self.client.id, 11, update)
    system.Distributor = Distributor
    fake.distributor = Distributor()

    # ---- zone_spin_up_service (only what the hook touches; GAME_API)
    spin = types.ModuleType("zone_spin_up_service")

    class _ZoneSpinUpStateResult(object):
        WAITING = 0
        DONE = 1

    class _ZoneSpinUpState(object):
        def on_enter(self):
            return _ZoneSpinUpStateResult.DONE

        def on_update(self):
            return _ZoneSpinUpStateResult.DONE

    class _TickDistributorState(_ZoneSpinUpState):
        pass

    class _HittingTheirMarksState(_ZoneSpinUpState):
        def __init__(self):
            self._countdown = 30

        def on_enter(self):
            return _ZoneSpinUpStateResult.WAITING

        def on_update(self):
            self._countdown -= 1
            if self._countdown <= 0:
                fake.marks_hit = True
                return _ZoneSpinUpStateResult.DONE
            return _ZoneSpinUpStateResult.WAITING

    class ZoneSpinUpService(object):
        def start_hitting_their_marks_sequence(self):
            self._state_sequence = (_TickDistributorState, _HittingTheirMarksState)
            self._index = -1
            self._current = None

        def update(self):
            """-> True once the sequence is complete."""
            result = self._current.on_update() if self._current is not None else _ZoneSpinUpStateResult.DONE
            while result == _ZoneSpinUpStateResult.DONE:
                self._index += 1
                if self._index >= len(self._state_sequence):
                    return True
                self._current = self._state_sequence[self._index]()
                result = self._current.on_enter()
            return False

    spin._ZoneSpinUpStateResult = _ZoneSpinUpStateResult
    spin._ZoneSpinUpState = _ZoneSpinUpState
    spin._HittingTheirMarksState = _HittingTheirMarksState
    spin.ZoneSpinUpService = ZoneSpinUpService
    fake.marks_hit = False

    fake.modules = {"zone_spin_up_service": spin, "objects": objects, "objects.system": objects.system,
                    "objects.client_object_mixin": mixin,
                    "build_buy": build_buy, "protocolbuffers": fake.file_buffers,
                    "objects.object_enums": objects.object_enums, "omega": omega, "game_services": game_services, "sims4": sims4,
                    "sims4.commands": commands, "sims4.common": common, "sims4.log": game_log,
                    "zone": zone, "services": services, "clock": clock,
                    "distributor": distributor, "distributor.system": system,
                    "server": server, "server.client": server_client, "ui.ui_dialog": ui_dialog,
                    "interactions": interactions,
                    "interactions.interaction_messages": interactions.interaction_messages,
                    "server_commands": server_commands, "server_commands.live_drag_commands": drag_commands,
                    "routing": routing, "sims4.math": sims4_math,
                    "ui": ui, "ui.screen_slam": screen_slam, "situations": situations,
                    "situations.base_situation": base_situation, "situations.situation_goal": situation_goal,
                    "interactions.utils.adventure": adventure, "interactions.utils.loot_ops": loot_ops,
                    "interactions.social.social_super_interaction": social,
                    "interactions.interaction_queue": queue,
                    "interactions.base.super_interaction": sup}
    for name, module in fake.modules.items():
        sys.modules[name] = module

    # ---- a few game commands, registered like the game does
    def record(name):
        def note(*args, **kwargs):
            active = fake.client._active_sim_info
            fake.executed.append((name, args, kwargs, active.sim_id if active else None))
        return note

    @Command("photography.get_photo_list", command_type=CommandType.Live)
    def get_photo_list(*photo_list, _connection=None):
        record("photography.get_photo_list")(*photo_list)

    @Command("interactions.choices", command_type=CommandType.Live)
    def generate_choices(target_id: int = 0, _connection=None):
        record("interactions.choices")(target_id)
        fake.client._choice_menu = ("menu-for", fake.client._active_sim_info.sim_id, target_id)
        # the game answers immediately with MSG_PIE_MENU_CREATE to its one client
        fake.distributor.add_event(6, b"pie:%d" % target_id, immediate=True)

    @Command("genealogy.show_family_tree", command_type=CommandType.Live)
    def show_family_tree(sim_id: int = 0, _connection=None):
        record("genealogy.show_family_tree")(sim_id)
        number = getattr(fake, "command_op", 199)       # a test can have it answer with another operation
        fake.distributor.journal.append(entry(0, 0, [op(number, b"tree")]))      # add_op_with_no_owner

    @Command("ui.dialog.respond", command_type=CommandType.Live)
    def dialog_respond(dialog_id: int = 0, response: int = 0, _connection=None):
        record("ui.dialog.respond")(dialog_id, response)
        respond(dialog_id, response)

    @Command("live_drag.start", command_type=CommandType.Live)
    def drag_start(obj_id: int, start_system: int, is_stack: bool = False, _connection=None):
        fake.client.start_live_drag(fake.things[obj_id], start_system, is_stack)

    @Command("live_drag.end", command_type=CommandType.Live)
    def drag_end(obj_id: int, target_id: int, end_system: int, _connection=None):
        fake.client.end_live_drag(fake.things[obj_id], end_system=end_system)

    @Command("live_drag.canceled", command_type=CommandType.Live)
    def drag_canceled(obj_id: int, end_system: int = 0, _connection=None):
        fake.client.cancel_live_drag(fake.things[obj_id], end_system)

    @Command("live_drag.sell", command_type=CommandType.Live)
    def drag_sell(obj_id: int, currency: int, _connection=None):
        fake.client.sell_live_drag_object(fake.things[obj_id])

    @Command("careers.on_career_event_scoring_dialog_close", command_type=CommandType.Live)
    def close_report(sim_id: int = None, _connection=None):
        record("careers.on_career_event_scoring_dialog_close")(sim_id)
        fake.career_service._save_lock = None

    @Command("careers.select", command_type=CommandType.Live)
    def select_career(sim_id=None, career_id=None, track=None, level=None, company=None, reason=0, _connection=None):
        record("careers.select")(sim_id, career_id)
        career = fake.sim_infos[int(sim_id)].career_tracker.get_career_by_uid(int(career_id))
        if career is not None:
            career._pending_promotion = False

    @Command("interactions.has_choices", command_type=CommandType.Live)
    def has_choices(target_id: int = 0, shift: int = 0, _connection=None):
        record("interactions.has_choices")(target_id, shift)
        # the shift branch answers with immediate=False: the message only
        # leaves with the next Distributor.process()
        fake.distributor.add_event(5, b"interactable:%d" % target_id, immediate=not shift)

    @Command("sims.modify_in_cas", command_type=CommandType.Live)
    def modify_in_cas(_connection=None):
        record("sims.modify_in_cas")()

    @Command("sims.modify_gender_in_cas", command_type=CommandType.Live)
    def modify_gender_in_cas(_interaction_id=None, opt_sim=None, _connection=None):
        record("sims.modify_gender_in_cas")(_interaction_id)

    @Command("interactions.cancel_si", command_type=CommandType.Live)
    def cancel_si(number=None, handle=None, _connection=None):
        record("interactions.cancel_si")(number)

    @Command("interactions.select", command_type=CommandType.Live)
    def select_choice(choice_id: int = 0, _connection=None):
        record("interactions.select")(choice_id, fake.client._choice_menu)

    @Command("clock.request_pause", "clock.pause", command_type=CommandType.Live)
    def request_pause(pause_handle_name="From Command", _connection=None):
        record("clock.request_pause")(pause_handle_name)

    @Command("clock.unrequest_pause", "clock.unpause", command_type=CommandType.Live)
    def unrequest_pause(pause_handle_name="From Command", _connection=None):
        record("clock.unrequest_pause")(pause_handle_name)

    @Command("clock.setspeed", command_type=CommandType.Live)
    def set_speed(speed="one", handle_name="From Command", _connection=None):
        record("clock.setspeed")(speed, handle_name)

    @Command("sims.set_active", command_type=CommandType.Live)
    def set_active(sim_id: int = 0, _connection=None):
        record("sims.set_active")(sim_id)

    @Command("camera.focus", command_type=CommandType.Live)
    def camera_focus(_connection=None):
        record("camera.focus")()

    @Command("zone.trigger_test_event", command_type=CommandType.Live)
    def trigger_test_event(event=None, _connection=None):
        record("zone.trigger_test_event")()

    @Command("persistence.save_game", command_type=CommandType.Live)
    def save_game(_connection=None):
        record("persistence.save_game")()

    @Command("debug.hidden")
    def hidden(_connection=None):
        record("debug.hidden")()

    @Command("broken.command", command_type=CommandType.Live)
    def broken(_connection=None):
        raise RuntimeError("kaputt")

    return fake


def uninstall():
    for name in MODULE_NAMES:
        sys.modules.pop(name, None)
    if hasattr(sys, "_sims4friends_state"):
        delattr(sys, "_sims4friends_state")
