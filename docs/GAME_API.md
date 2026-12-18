# Sims4Friends – game API for the script mod (GAME_API)

Basis for `mod/sims4friends_mod`: how a script mod (a) reads all messages simulation → local client, (b) feeds such
messages into the local client, (c) intercepts inputs of the local UI and (d) carries out commands on behalf of a remote
player.

**Basis.** The interfaces of the Python 3.7 scripts that come with the game (only read; files dated 2025-12-11 …
2026-06-30), and observations in the running game. This document gives names, arguments, orders and behaviour in its own
words. Game files and game code do not belong in this repository. Where a hint came from an open source mod, it says so;
[V] means there too: checked against the game itself.

**Marking.**
- **[V]** = VERIFIED: checked against the game's scripts (names, order of arguments, order of calls; conditions only
  where it says so or in section 12).
- **[A]** = ASSUMED: conclusion, native behaviour or runtime behaviour – has to be tested in the game. Everything that
  happens in native modules (`_omega`, `_commands`, …) is [A] as a matter of principle.

Paths: `simulation/…` = `simulation.zip`, `core/…` = `core.zip`, `generated/…` = `generated.zip`. Module name = path
without the archive prefix (`simulation/server/client.pyc` → `server.client`).

---

## 1. Overview: the channels between simulation and client

| Direction | Channel | Python bottleneck |
|---|---|---|
| Simulation → client (output) | `omega.send(session_id, msg_id, bytes)` → native `_omega.send` | `server.client.Client.send_message` |
| Client/UI → simulation (input) | text commands through native `_commands` → registered Python handlers | `invoke_command` closure from `sims4.commands.Command` |
| Native → simulation (life cycle, build mode) | `c_api_*` functions (`areaserver`, `build_buy`, `objects.system`, …) | one per function |

- [V] In all scripts `omega` is used only by `server/client.py` (index: the only references are `<module>` and
  `Client.send_message`). There is **no** Python receiving path for client messages: no `omega.recv`, no handler with
  `msg_id`. Inputs only arrive as commands or `c_api_*` calls.
- [V] Native modules without `.pyc` that the scripts import (selection): `_omega`, `_commands`, `_zone`, `_buildbuy`,
  `_pathing`, `_terrain`, `_placement`, `_persistence_module`, `_resourceman`, `_animation`, `_math`, `_areaops`,
  `_cas`, `_lot`, `_guid`, `_weakrefutils`.
- [A] Game client (C++) and simulation (Python) run in the same process; state in the native modules (build mode,
  navmesh, terrain, persistence) does **not** go through `omega.send` and so cannot be tapped.

## 2. (a) Reading the output: simulation → local client

### 2.1 The native send function

`simulation/omega.pyc` is a thin wrapper around the native module `_omega`:
- [V] `omega.send(session_id, msg_id, data)` passes the three arguments on to `_omega.send` in this order. If the native
  module reports false, `omega.send` raises a `KeyError` (no session for this ID). If `_omega` is missing, a substitute
  class pretends to have sent.
- [V] `Client.send_message(self, msg_id, msg)` (`server/client.py`) serialises `msg` and calls `omega.send` with its own
  ID, but only if the client is active; otherwise there is a warning in the log. `omega.send` is resolved anew as a
  module attribute on every call.
- [V] `session_id` = client ID (`Client.__init__`: `self.id = session_id`), `msg_id` from `Consts_pb2.MessageTypes`,
  `data` = serialised protobuf message. [A] Thread binding (game thread only), behaviour with an unknown `msg_id`.

**Hook (recommended): replace `omega.send`** (`omega.send = wrapper`, keep the original). Works for all callers, because
`Client.send_message` looks up `omega.send` at runtime. `omega._send` remains the direct way past the hook (for feeding
in, section 3).

### 2.2 Who calls `send_message`

[V] All callers in the scripts (index by the name `send_message`, without the standard library):

| Caller | msg_id |
|---|---|
| `distributor.system.Distributor._send_view_updates_for_client` | `MSG_OBJECTS_VIEW_UPDATE` (11) – main stream |
| `Distributor.send_op_with_no_owner_immediate` | `MSG_OBJECTS_VIEW_UPDATE`, at once, one entry |
| `Distributor.process_events` | any `msg_id` from `add_event(msg_id, msg, immediate=False)` (about 40 callers) |
| `server.account.Account.send_options_to_client(client, get_default)` | `MSG_GAMEPLAY_OPTIONS` (225) |
| `services.cheat_service.CheatService.send_to_client(client)` | `MSG_SET_CHEAT_STATUS` (408) |
| `server_commands.developer_commands.gsi_start`, `localization_commands` | developer commands |

### 2.3 The distributor (a single client!)

`simulation/distributor/system.pyc`, class `Distributor`; singleton through `Distributor.instance()`
(`_distributor_instance`, set in `distributor.distributor_service.DistributorService.start`).

- [V] `Distributor.__init__`: `self.journal = Journal()`, `self.client = None`, `self.events = []` – **exactly one**
  client. `add_client(client)` raises `ValueError("Client is already registered")` if `self.client is not None`.
- [V] `add_op(obj, op)` / `add_op_with_no_owner(op)`: do nothing if `self.client is None`; otherwise `journal.add(...)`.
  The entry is serialised to `DistributorOps_pb2.Operation` at once (`op.write(proto)`).
- [V] `add_event(msg_id, msg, immediate=False)`: appends `(msg_id, msg)` to `self.events`; with `immediate` at once
  `process_events()` → `self.client.send_message(msg_id, msg)`.
- [V] `process()` = `process_events()` + `_send_view_updates()`. Called once per server tick from
  `DistributorService.on_tick`, also in `add_client`/`remove_client`.
- [V] `process_events()` sends **all** waiting events in order and empties the list. So an
  `add_event(..., immediate=True)` also flushes older events that are not immediate.
- [V] Not every answer to an input is "immediate": `interactions.has_choices` calls
  `_send_interactable_message(client, target_id, True/False)` in the shift branch without `immediate` (→
  `MSG_OBJECT_IS_INTERACTABLE` only at the next `process()`), in the normal branch with `immediate=True`. Consequence
  for the mod (host): call `Distributor.instance().process_events()` before and directly after a remote command
  (`gamehooks.flush_output`, since round 3 `process()`, so also the ops in the journal). Before, so that older events
  are not attributed to the remote player; after, so that its delayed answer is still assigned to it. [A] The early call
  from the tick hook is harmless (same order, only earlier in the same tick).
- [V] `_send_view_updates_for_client(client, all_ops)` builds **one** `Distributor_pb2.ViewUpdate` per tick: one
  `ViewUpdateEntry` per change of (object ID, manager ID) with `primary_channel.id.manager_id/object_id` and
  `operation_list.operations[]`, then `client.send_message(MSG_OBJECTS_VIEW_UPDATE, view_update)`.
- [V] `Journal.add`: if `obj.manager.id == MGR_SIM_INFO` (3), `manager_id_override = MGR_OBJECT` (1) is set (in one
  branch of the `block_on_task_owner` handling; exact outer condition not resolved); ops without an owner have
  `object_id = 0`, `manager_id = MGR_UNMANAGED` (0).

Protobuf (from the descriptors, [V]):
```
ViewUpdate { repeated ViewUpdateEntry entries = 1; }
ViewUpdateEntry { OperationChannel primary_channel = 1; OperationList operation_list = 2; }
OperationChannel { ManagerObjectId id = 1; fixed32 mask = 2; }   ManagerObjectId { ManagerIds manager_id = 1; uint64 object_id = 2; }
Operation { Type type = 1; bytes data = 2; MessageTypes data_context = 3; fixed32 primary_channel_mask_override = 4; repeated OperationChannel additional_channels = 5; }
```
`ManagerIds`: UNMANAGED 0, OBJECT 1, SOCIAL_GROUP 2, SIM_INFO 3, CLIENT 4, SITUATION 5, HOUSEHOLD 7, INVENTORY 9.

Sending fields again (`distributor/fields.pyc`, [V]): `Field(op=…)` on a class; `x.resend_… = Field.get_resend()`
journals `op(value)` with `add_op` if the distributor has a client. `Field.get_operations_gen(obj)` yields all field ops
of an object (this is how `get_create_op` builds the create). Used for the comparison after travelling:
`obj.resend_location()` (`SetLocation`, `objects/client_object_mixin`), `sim_info.resend_outfits()` (`SetSimOutfits`),
`sim_info.resend_current_outfit()` (`ChangeSimOutfit`, both `sims/sim_info_base_wrapper`),
`household.funds.send_money_update(vfx_amount)` (`SetMoney`). Deleting without an object:
`Journal.JournalSeed(ObjectDelete(), object_id, MGR_OBJECT, None)` → `journal._build_journal_entry(seed)` →
`journal.entries.append(...)`. Missing objects: `get_create_op()` in the order
`graph_algos.topological_sort(objs, get_create_after_objs)` with `journal.add(obj, op)`. [V] in the game (Dec 15): op
type delete 1 (field 2: `fade_duration`), create 41; a player's client accepted delete and create for all 917 objects of
the lot, Sims included.

### 2.4 Message and operation numbers

- [V] `Consts_pb2.MessageTypes`: 320 values. `server.client.MSG_ID_NAMES` is already a finished `{value: "MSG_…"}`
  dictionary (from `vars(Consts_pb2)`), useful for logging.
- [V] IDs actually sent by the game's scripts (selection): `MSG_OBJECTS_VIEW_UPDATE`=11, `MSG_PIE_MENU_CREATE`=6,
  `MSG_OBJECT_IS_INTERACTABLE`=5, `MSG_UI_DIALOG_SHOW`=40, `MSG_UI_NOTIFICATION_SHOW`=41, `MSG_UI_DIALOG_CLOSE`=157,
  `MSG_PHONE_MENU_CREATE`=171, `MSG_GAME_SAVE_COMPLETE`=181, `MSG_UI_PHONE_RING`=183, `MSG_UI_SCREEN_SLAM`=207,
  `MSG_GAME_SAVE_LOCK_UNLOCK`=223, `MSG_GAMEPLAY_OPTIONS`=225, `MSG_TRAVEL_SIMS_TO_ZONE`=239,
  `MSG_SET_CHEAT_STATUS`=408, `MSG_SIM_INTERACTIONS_ADD/UPDATE/REMOVE`=23/24/25,
  `MSG_SIM_INTERACTION_QUEUE_VIEW_ADD`=22, `MSG_SITUATION_*`=196–200/231/250, `MSG_FEATURE_PARAMS_REFRESH`=1207. Further
  ranges: `EVENT_*` 500–739 (among them `EVENT_BB_*` build mode), `MSG_NS_*`/`MSG_CACHE_*`, `MSG_SOP_*` (online,
  irrelevant).
- [V] `DistributorOps_pb2.Operation.Type`: 444 values. Important for Sims4Friends: `OBJECT_DELETE`=1, `SET_LOCATION`=3,
  `ROUTE_UPDATE`=9, `UI_UPDATE`=16, `SET_SIM_ACTIVE`=21, `ARB_INITIAL_UPDATE`=28, `ARB`=34, `FOLLOW_ROUTE`=35,
  `OBJECT_CREATE`=41, `SIM_INFO_CREATE`=43, `CLIENT_CREATE`=50, `CLIENT_DELETE`=51, `SET_GAME_TIME`=86,
  `TRAVEL_SWITCH_TO_ZONE`=104, `SELECTABLE_SIMS_UPDATE`=120, `FOCUS_CAMERA`=186, `HEARTBEAT`=523.
- Read enums at runtime from `protocolbuffers.Consts_pb2` / `DistributorOps_pb2`, do not hard-code them.
- [V] Contents the mod reads itself (Dec 17, on recordings of an armchair bought, moved twice and sold; `testchannel.Shown`):
  `OBJECT_CREATE` data: field 2 the object's first operations (its `SET_LOCATION` among them), field 3 the definition
  (443087 for that armchair). `SET_LOCATION` data: field 1 the transform, in it field 1 the place (x, y, z as 32 bit floats)
  and field 2 the rotation, field 6 the routing surface (zone, level, type). `SET_MONEY` (entry: manager 7, the household):
  field 1 the new balance, field 2 the reason, field 3 the amount shown (negative as 64 bits).
- [A] `SET_LOCATION` data field 5 is the parent: 0 in everything recorded standing on the ground.
- [V] The client's objects are more than `services.object_manager()`: `inventory_manager()` and `prop_manager()` are
  `DistributableObjectManager`s too, all in `services.client_object_managers()` (read by `Client.get_objects_in_view_gen`).
  Seen (Dec 18): what a Sim holds (definition 145433) is created under manager 1 with a parent and is not in
  `object_manager()`; an object taken out of an inventory gets a `SET_LOCATION` and no `OBJECT_CREATE`.

## 3. (b) Feeding messages into the local client

- [V] API: `omega.send(client.id, msg_id, data_bytes)` or `omega._send(...)`; `client` =
  `services.client_manager().get_first_client()`; valid as long as `client.active`.
- [V] Error case documented: unknown `session_id` → `_omega.send` returns false → `KeyError` ("ZoneSessionContext"). So
  feeding in only works **after** `c_api_client_connect` of the local zone.
- [A] Whether the C++ client correctly processes `ViewUpdate`s made elsewhere depends on its set of objects matching the
  host's (same save, same zone, same object IDs). Not tested.
- [A] Order and completeness are mandatory: the client blocks ops through channel masks and tags (`additional_channels`,
  `block_on_tag`), a missing link can hold up the following ops. So the stream must be reliable and ordered (TCP,
  channel 1); never reorder or merge `ViewUpdate`s.

## 4. (c) Intercepting inputs of the local UI

### 4.1 How commands arrive

`core/sims4/commands.pyc`:
- [V] Native calls with the order of their arguments:
  - `_commands.register(name, description, usage, handler)` – from
    `register(name, restrictions, handler, description, usage, command_type)`; `restrictions` and `command_type` are
    **not** passed on to native.
  - `_commands.unregister(name)`
  - `_commands.execute(command_line, _connection)` – from `execute(command_line, _connection)`; `None` → `0`.
  - `_commands.describe(search_string)` → list of tuples; `shared_commands.help_command` uses `command[0]` = name,
    `command[1]` = usage, `command[2]` = description.
  - `_commands.output(s, context)`, `_commands.automation_output(s, context)`, `_commands.client_cheat(s, context)` (the
    latter carries out a command **in the client**, e.g. `client_cheat("|mem.report native", session_id)`).
- [V] `NO_CONTEXT = 18446744073709551615`. `CommandType`: `DebugOnly`=1, `Automation`=3, `Cheat`=4, `Live`=5.
- [V] Decorator
  `Command(*aliases, command_type=CommandType.DebugOnly, command_restrictions=…, pack=None, console_type=None)`:
  `DebugOnly` commands are not registered at all (`is_valid_command()` → false). For every alias the **closure**
  `invoke_command(*args, _session_id=0, **kw)` is registered; the decorator returns the original function. So Python
  keeps no reference of its own to `invoke_command` – only the native module does.
- [V] `invoke_command`: passes the session ID along as `_connection`/`_account` if the function has such parameters,
  converts the arguments with `parse_args`, asks `is_command_available` (resolved anew as a module global on **every**
  call) and calls the function only if the command is allowed.
  `invoke_command.__name__ = "invoke_command (<first alias>)"`. Free variables of the closure (`co_freevars`):
  `full_arg_spec`, `func`, `name`, `relevant_type` – the list of aliases is **not** among them (`aliases` belongs to the
  outer `named_command`).
- [V] `server_commands/__init__.py` sets `sims4.commands.is_command_available = is_command_available` on import (`Live`
  always allowed, `Cheat` only with `cheat_service.cheats_enabled`, `Automation` only in automation mode).
- [V] Inventory (heuristic bytecode scan, approximate values): 1823 `Command` registrations, of these 548 `Live`, 83
  `Cheat`, 443 `Automation`, 749 `DebugOnly`. `Live` prefixes include `sims`(41), `business`(44), `situations`(23),
  `ui`(14), `interactions`(8), `inventory`(8), `clock`(7), `live_drag`(4), `persistence`(4), `camera`(2), `travel`(3).
- [V] `sims4.commands.client_cheat(s, context)` goes through the native `_commands`, **not** through `omega.send`: the
  send hook does not see it and can neither redirect nor suppress it. Callers with a `Live` command: all functions in
  `server_commands/cas_commands.pyc` (command texts `sims.exit2cas {} {} {}`, `sims.exit2caswithhouseholdid …`,
  `sims.exit2caswithmannequinid …`; constants and names from the index, order of the call's arguments not checked) and
  `CustomScheduleService.exit_to_cas`. Only some of the command names for this begin with `cas.`: `sims.modify_in_cas`,
  `sims.modify_outfit_in_cas`, `sims.modify_in_cas_with_householdId`, `sims.modify_career_outfit_in_cas`,
  `sims.modify_small_business_outfit_in_cas`, `sims.modify_disguise_in_cas`, `sims.modify_gender_in_cas`,
  `sims.modify_preferences_in_cas`, `sims.modify_sim_customization_options_in_cas`, `sims.modify_tattoos`,
  `custom_schedule.exit_to_cas`, plus `cas.modify_mannequin`, `cas.modify_business_uniform`,
  `cas.modify_small_business_uniform`, `cas.modify_club_mannequin_in_cas`, `cas.modify_style_in_cas`,
  `cas.plan_batuu_outfit`, `cas.design_fashion_outfits`. Carried out on the host for a player, the call would hit the
  **host player** (`_connection` = client ID of the host) → blocked in `rules.py`.
- [V] Game options are not only under `misc_options.`: `gameplay_options/misc_options_commands.pyc` also registers
  `burglar.set_burglar_enabled` and `autonomy.set_autonomy_infants_caregiver_disabled`; further `Live` commands switch
  settings of whole services (`festival_notification_options.sync_option`, `sims.set_aging_enabled_option`,
  `sims.set_age_speed_option`, `weather.set_weather_option`, `*.set_*_enabled` and others). The list in
  `rules.OPTION_NAMES` was chosen by name and function body; [A] which of them the options menu really sends.
- [A] The native module calls the handler with the words of the command as positional arguments (strings) and
  `_session_id=<client ID>` (`_parse_arg` explicitly handles `str` values); the UI sends every player action as such a
  command with the session ID of the local client.
- [A] `_commands.execute` works synchronously. Evidence: `sims4/gsi/command_buffer._execute_command` swaps
  `sims4.commands.output` only for the duration of the `execute` call and calls `callback(result)` directly afterwards.

### 4.2 When is the mod loaded?

- [V] `sims4/importer/utils.import_modules()` imports all modules for every root in `paths.USER_SCRIPT_ROOTS`
  (not the mods, see below; `builtins.__import__(fqn)`); errors are logged, not passed on. No Python caller → called from native code [A], time
  relative to the import of `server_commands.*` unknown [A].
- [V] In archives (`.zip`/`.ts4script`) `module_names_gen` only counts files ending in `.py[co]`
  (`re.compile(".+\\.py[co]$")`); in loose folders only `.py`. **The mod must be in the `.ts4script` as `.pyc` (Python
  3.7, magic 3394)** to be imported automatically. The local interpreter (3.13) cannot produce 3.7 bytecode – packaging
  needs a real Python 3.7 or loose `.py` under a script root.
- [V] `USER_SCRIPT_ROOTS` holds only the game's own scripts (2 archives, seen in the game). The mods' archives are in
  `sys.path`: the game imports them by name, through its own loader on top of Python's `zipimport`.
- [V] Every module is imported on its own; one that fails is reported as `Failure: '<path>' (<module>)` in
  `lastException*.txt` and the rest goes on. A module that failed is not in `sys.modules`. `scripts.py` finds mods that did
  not load this way (seen in the game): modules of the `.ts4script` in `sys.path` that are missing there. The reports are no
  good for this: they also name caches packed by mistake (`x.cpython-312.pyc`), in one case 208.
- [V] All mods are imported before the first tick (seen in the game: about 45 s before).
- Consequence: do not rely on wrapping `sims4.commands.register` before the game's commands.

### 4.3 Possible hooks (none has been tested in the game)

1. **Wrap `sims4.commands.parse_args` + `is_command_available` (recommended, no native re-registration).** [V] On every
   command – no matter under which alias – every `invoke_command` closure first calls
   `parse_args(full_arg_spec, args, _session_id)` (`args` = raw arguments) and then
   `is_command_available(relevant_type)` (false → the command does not run). Both are module globals of `sims4.commands`
   and so can be replaced.
   - Wrapper for `parse_args(spec, args, account)`: remembers `(spec, tuple(args), account)` as the "running command"
     and calls the original. The command is identified through `spec`: a single `gc.get_objects()` pass over all
     functions with `__name__.startswith("invoke_command (")`; their `__closure__`/`co_freevars` (`full_arg_spec`,
     `func`, `name`, `relevant_type`) give the tables `id(full_arg_spec) → name` and `name → invoke_command`. The same
     closure is registered under all aliases, `name` is the first alias.
   - Wrapper for `is_command_available(command_type)`: decides from the remembered command: carry out (ask the
     original), or forward/drop (→ `False`). No veto by exception: `parse_args` is outside the closure's error handling.
   - `server_commands/__init__` overwrites `sims4.commands.is_command_available` on import → set the wrapper after that,
     or check it in the tick and set it again.
   - [V] `gc` is imported by game scripts (`sims4/leak_detector`, `__hooks__`). [A] the `gc` pass finds all closures;
     `parse_args` runs before the veto and can itself raise an exception on broken arguments (then nothing would have
     been carried out in the original either).
2. **Fallback: register closures natively anew.** `_commands.unregister(name)` +
   `_commands.register(name, "", usage, wrapper)` with `wrapper(*args, _session_id=0, **kw)`. Gap: only the first alias
   is known from the closure (`aliases` is not a free variable); `_commands.describe` only gives name/usage/description,
   no mapping. Aliases without a hook would run locally on clients. [A] whether registering anew is allowed at all.
3. Wrapping individual handler modules achieves nothing: the native table holds the old closure.

### 4.4 Inputs that do **not** come as a command

[V] The client also calls `c_api_*` functions directly: `build_buy.c_api_buildbuy_session_begin(zone_id, account_id)`,
`c_api_buildbuy_session_end(zone_id, account_id, zone_data_change)`,
`c_api_set_object_location(zone_id, obj_id, routing_surface, transform)`,
`c_api_modify_household_funds(amount, household_id, reason, zone_id)`,
`objects.system.c_api_create_object(zone_id, def_id, obj_id, obj_state, loc_type, content_source)`,
`c_api_destroy_object(zone_id, obj_or_id)`, `server_commands.live_drag_commands.c_api_live_drag_end(...)`,
`services.persistence_service.c_api_save_data(reference_id)` and others (79 `c_api_*` functions in total). [A] Whether
native resolves the names anew on every call (then they can be wrapped by module attribute) cannot be seen from the
bytecode. So block build mode on clients in v1 (see risks).

## 5. (d) Carrying out a command on behalf of a remote player

### 5.1 Clients, accounts, IDs

- [V]
  `areaserver.c_api_client_connect(session_id, account_id, household_id, persona_name, zone_id, callback, active_sim_id, locale='none', edit_lot_mode=False)`:
  gets the account through `account_service().get_account_by_id` (or creates a `server.account.Account`), sets its
  language, creates the client with `client_manager().create_client`, announces it to zone and services with
  `on_client_connect` and finally starts `zone.do_zone_spin_up(household_id, active_sim_id)`. An exception in there
  gives the return value -1.
- [V] `server.clientmanager.ClientManager.create_client(self, client_id, account, household_id)` creates a `Client`,
  adds it to the manager and returns it. Others: `get_client_by_household_id(id)`, `get_client_by_account(account_id)`,
  `get_first_client()`; base `objects.object_manager.DistributableObjectManager` → `indexed_manager.IndexedManager`
  (`get(id)`, `_objects` dict).
- [V] `Client.__init__(self, session_id, account, household_id)`: `id`, `manager=None`, `_account`, `_household_id`,
  `_choice_menu=None`, `_interaction_parameters={}`, `active=True`, `zone_id=services.current_zone_id()`,
  `_selectable_sims=SelectableSims(self)`, `_active_sim_info=None`, …
- [V] `Account.__init__(self, account_id, persona_name)` registers itself:
  `services.account_service().add_account(self)`. `AccountService.save()` calls `save_account()` for **all** accounts,
  which writes `account_data_msg.nucleus_id = self.id` to the save.

### 5.2 A second "virtual" client – what the bytecode says against it

`create_client` for a second client triggers, through `IndexedManager.add` → `call_on_add` → `Client.on_add`:
1. [V] `DistributableObjectManager.call_on_add`: `Distributor.instance().add_object(obj)` → journals
   `ClientCreate(self, is_active=True)` (`account_id`, `household_id`, `is_active`) – the **real** local client would
   get a second `CLIENT_CREATE` with `is_active=True`.
2. [V] `Client.on_add`: `account.register_client(self)`, `on_sim_added_to_skewer` per Sim,
   `distributor.add_object(self)`, then `distributor.add_client(self)` → **`ValueError`**, because a client is already
   registered. At this point the object is already in `manager._objects` (half initialised).
3. [V] Everything a second client distributes (`send_selectable_sims_update` → `SELECTABLE_SIMS_UPDATE`, field
   `active_sim_info` → `SET_SIM_ACTIVE`) ends up at the one distributor client, i.e. at the host player.
4. [V] `Client.send_message` of a virtual client → `omega.send(virtual_id, …)` → `KeyError` [A: native does not know the
   ID].
5. [V] `Account.unregister_client` removes the household from `account._households`; an `Account` object of our own
   would overwrite the `nucleus_id` on saving (5.1).
6. [V] about 84 code objects reference `get_first_client`, about 711
   `services.active_sim_info()/get_active_sim()/active_household()/active_household_id()` – all of these always mean the
   first (host) client, no matter which `_connection` the command carries.

**Conclusion:** do not use `ClientManager.create_client` for players.

### 5.3 Recommended: "identity swap" on the real host client

For each player the mod keeps a state record of its own `PeerState { sim_id, choice_menu, interaction_parameters }`.
Carrying out a remote command (game thread, synchronous):
```
client = services.client_manager().get_first_client()
saved = (client._active_sim_info, client._choice_menu, client._interaction_parameters)
client._active_sim_info = services.sim_info_manager().get(peer.sim_id)   # directly, without the field setter
client._choice_menu, client._interaction_parameters = peer.choice_menu, peer.interaction_parameters
try:    handler(*raw_args, _session_id=client.id)      # invoke_command closure from the gc table (4.3), name = first alias
finally: peer.choice_menu, peer.interaction_parameters = client._choice_menu, client._interaction_parameters
         client._active_sim_info, client._choice_menu, client._interaction_parameters = saved
```
- [V] Setting `_active_sim_info` directly bypasses `distributor.fields.Field.__set__` (which would otherwise journal
  `UpdateClientActiveSim` → `SET_SIM_ACTIVE`) and `household.on_active_sim_changed`.
- [V] `interactions.choices`
  (`generate_choices(target_id, pick_type, x, y, z, lot_id, level, control, alt, shift, reference_id, referred_object_id, preferred_object_id, is_routable, _connection)`)
  takes `client = services.client_manager().get(_connection)` and its active Sim, stores the menu with
  `client.set_choices(choice_menu)` and answers with `distributor.add_event(MSG_PIE_MENU_CREATE, msg, True)` (at once).
  `interactions.select` (`select_choice(choice_id: int, reference_id: int=0, _connection)`) →
  `client.select_interaction(choice_id, revision)` checks `revision == self.choice_menu.revision`. [V] `revision` is
  `server_reference_id` (field 4 of `PieMenuCreate`), not the click number (field 3); if it does not match, nothing
  happens. So `_choice_menu` has to be kept separately for each player. [V] `_active_sim(client)` = `client.active_sim`.
- [V] Code that uses `services.active_sim_info()` also sees the player's Sim during the swap.
- [A] The swap only works for the synchronous duration of the handler. Interactions that ask
  `services.active_sim_info()` later (in the timeline run) see the host's Sim again. Effects untested.
- Alternative without a stored closure: `sims4.commands.execute(command_line, client.id)` in the same swap ([A]
  synchronous, see 4.1; quoting the arguments is then up to the mod).

### 5.4 Controllable Sims / active Sim

- [V] `client.selectable_sims` → `SelectableSims` (list `_selectable_sim_infos`; iterable, `in`, `len`;
  `add_selectable_sim_info(sim_info, send_relationship_update=True)`, `remove_selectable_sim_info`,
  `get_next_selectable`, `add_watcher(handle, f)`, `get_instanced_sims(allow_hidden_flags=0)`).
- [V] On loading, `zone_spin_up_service` adds the household's Sims with `client.add_selectable_sim_info(...)`; active
  Sim through `client.set_active_sim_by_id(active_sim_id, consider_active_sim=False)` or `set_next_sim()`.
- [V] `client.active_sim_info` (distributed field, op `UpdateClientActiveSim`), `client.active_sim`,
  `client.set_active_sim_by_id(sim_id, consider_active_sim=True)`, `set_active_sim_info(sim_info)`, `set_next_sim()`;
  commands `sims.set_active <sim_id>` and `sims.set_next` (both `Live`).
- [V] After a trip the game chooses the active Sim during spin-up (`c_api_client_connect(..., active_sim_id)` →
  `zone.do_zone_spin_up(household_id, active_sim_id)`); seen in the game (1.130): the first Sim of the trip, i.e. the
  player's if its command started the trip. The mod then sets the host's Sim back (`set_active_sim_by_id`, returns
  `False` if it already is that one or cannot be selected).
- [V] `client.send_selectable_sims_update()` builds `Sims_pb2.UpdateSelectableSims` (per Sim `id`, `is_selectable`,
  `selector_visual_type`, …) as `SELECTABLE_SIMS_UPDATE`.
- Assignment in Sims4Friends: all players share the host's household; everybody gets exactly one `sim_id` from it. Limit:
  `sims.household.Household.MAXIMUM_SIZE` = `Tunable(int, default 8)` [V default value; tuning value A]. With 9 players
  (host + 8) one household is not enough: two share a Sim or one watches.

### 5.5 Orders for Sims in one conversation (scripts 1.130 and the game, Dec 17)

- [V] An order for a Sim ends what it is doing if that has `cancel_on_user_directed_action`
  (`InteractionQueue._on_user_driven_action`); for a conversation everything the other Sim still has waiting goes with it.
- [V] The queue leaves an order waiting while `SuperInteraction.get_sims_with_invalid_paths` names Sims, and looks again when their
  interactions change.
- [V] A conversation whose other Sim is busy waits in the queue (`SocialSuperInteraction._check_target_status`) and is cancelled
  after ten minutes of the game since `_waiting_start_time`.
- [V] Of `interactions.choices` only the menu's latest revision can be chosen from, once.

## 6. Life cycle and tick

### 6.1 Entry points (`simulation/areaserver.pyc`)

[V] Signatures: `c_api_server_init(initial_ticks)`, `c_api_server_init_tick()`, `c_api_server_ready()`,
`c_api_server_tick(absolute_ticks)`, `c_api_server_shutdown(callback)`,
`c_api_zone_init(zone_id, world_id, world_file, set_game_time_callback, gameplay_zone_data_bytes=None, save_slot_data_bytes=None)`,
`c_api_zone_loaded(zone_id, callback)`, `c_api_zone_shutdown(zone_id, callback)`, `c_api_client_connect(...)` (5.1),
`c_api_client_disconnect(session_id, zone_id, callback)` (log only),
`c_api_request_client_disconnect(session_id, zone_id, callback, is_traveling=False)` (saves to the scratch slot,
`zone.on_teardown(client)`, `client_manager.remove(client)`),
`c_api_add_sims(session_id, zone_id, sim_ids, callback, add_to_skewer)`, `c_api_notify_client_in_main_menu()`. Return
codes 0 (`SUCCESS_CODE`) to -8. `sims4.utils.exception_protected` catches every exception, logs it and returns
`default_return`.

### 6.2 Every frame in the game thread

[V] `c_api_server_tick(absolute_ticks)` calls in this order:
1. `sims4.core_services.on_tick()`
2. `game_services.on_tick()`, empty in the original
3. `clock_service.tick_server_clock(absolute_ticks)`
4. with a fully loaded zone `zone.update(absolute_ticks)`. While saving, only the timeline of the save goes on instead,
   and the tick ends here.
5. the tick of the distributor service, which carries out `Distributor.process()`

- **Tick hook (recommended): replace `game_services.on_tick`.** Empty in the original, looked up dynamically on every
  server tick, runs before `zone.update` – also without a zone and while saving. Work off the mod's network queue here.
  [A] that native also calls `c_api_server_tick` in the main menu/loading screen.
- [V] `zone.update(absolute_ticks)` also runs when paused: `game_clock.tick_game_clock`, `time_service.update()` (except
  with `perf_freeze_game_time_in_pause`), filter/cluster services; situations, spawners, story progression etc. only
  with `clock_speed != PAUSED`.
- [V] Timers:
  `alarms.add_alarm(owner, time_span, callback, repeating=False, repeating_time_span=None, use_sleep_time=True, cross_zone=False)`
  (Sim time) and
  `alarms.add_alarm_real_time(owner, time_span, callback, repeating=False, use_sleep_time=True, cross_zone=False)` (real
  time; `clock.interval_in_real_seconds(s)`). Need a running zone – for the network queue H2 is more robust.
- [V] `sims4.core_services`: `SUPPORT_GSI = False`, `SUPPORT_RELOADING_SCRIPTS = False` → the `CommandBufferService`
  (thread-safe command queue) does **not** exist in the game as shipped.

### 6.3 Zone states and callbacks

- [V] `zone_types.ZoneState`: `ZONE_INIT`=0, `OBJECTS_LOADED`=1, `CLIENT_CONNECTED`=2,
  `HOUSEHOLDS_AND_SIM_INFOS_LOADED`=3, `ALL_SIMS_SPAWNED`=4, `HITTING_THEIR_MARKS`=5, `RUNNING`=6, `SHUTDOWN_STARTED`=7.
- [V] `zone.register_callback(callback_type, callback)`: calls at once if the state has already been reached, otherwise
  at the transition (once, deleted afterwards); `unregister_callback(callback_type, callback)`. `zone.zone_state`,
  `zone.is_zone_running`, `zone.is_zone_loading`, `zone.is_zone_shutting_down`.
- [V] `services.on_client_connect(client)` / `services.on_client_disconnect(client)` call
  `on_client_connect/on_client_disconnect` of all services in `sims4.core_services.service_manager`,
  `game_services.service_manager`, `current_zone().service_manager`. `zone.on_teardown(client)` calls
  `services.on_client_disconnect(client)`.
- [V] Leaving the zone (travel, main menu, quitting) in the generator of `c_api_request_client_disconnect`:
  `yield from save_to_scratch_slot_gen` (zone still `RUNNING`; runs over several ticks) → then **without another
  `yield`**, so without a `game_services.on_tick` in between: `zone.on_teardown(client)` →
  `client_manager.remove(client)`. `Zone.on_teardown` first sets `_set_zone_state(ZoneState.SHUTDOWN_STARTED)`, then
  among others `ui_dialog_service.disable_on_teardown()`, `situation_manager.destroy_situations_on_teardown()`,
  `sim_info_manager().flush_to_client_on_teardown()`, destruction of all objects. `Distributor.remove_client` calls
  `process()` once more (last ViewUpdate) before `self.client = None` is set. Consequence: whoever reacts to the zone
  change only in the next tick has already treated the closing messages wrongly (host: streamed to players; player:
  withheld from its own client) → hook H6.
- [V] `zone.on_loading_screen_animation_finished()` (also the command `clock.restore_saved_clock_speed`, `Live`):
  `game_clock.restore_saved_clock_speed()`, `pop_speed(PAUSED)` – from here on the player really plays.
- Poll in the tick hook: `services.current_zone()`, `zone.is_zone_running`, `client_manager().get_first_client()`.
  "Ready" for Sims4Friends = zone `RUNNING` **and** `on_loading_screen_animation_finished` has run (wrap it).
- [V] Travel: `c_api_request_client_disconnect(..., is_traveling=True)` → teardown, client is removed, new zone → new
  `c_api_client_connect`. Session/client objects of the mod must not hold on to zone objects.
- [V] `travel.travel_sims_to_zone <sim> <zone>` (arguments as text) creates `DEFAULT_TRAVEL_SITUATION` with `zone_id`;
  `SituationManager.travel_seed` remembers the seed and sends `MSG_TRAVEL_SIMS_TO_ZONE` (239: `zone_id`=1 fixed64,
  `sim_ids`=2 packed fixed64, `active_sim_id`=3). Only this message makes the client travel. The same situation with a
  guest list of the Sims and `zone_id`, created in a player's game, makes that game travel too
  (`gamehooks.travel_here`). The save is then called `scratch` (slot_id 0), at host and player.
- [V] `travel.send_travel_view_household_info` answers with op 188: households with the name and zone of their lot.
- [V] Loading screen and spin-up (`simulation/zone_spin_up_service.pyc`, `zone.pyc`, 1.130): `Zone.do_zone_spin_up` runs
  the playable sequence in one go; after that `HITTING_THEIR_MARKS`, `start_hitting_their_marks_sequence()` sets
  `self._state_sequence`, and `Zone.update` calls `zone_spin_up_service.update()` every tick. A step
  (`_ZoneSpinUpState`) returns `WAITING` or `DONE`; `_HittingTheirMarksState` counts `_countdown` (30) down and then
  calls `on_hit_their_marks()` (zone `RUNNING`, pause, camera). An error in a step → `ERRORED` and a restart dialog. At
  the player the mod replaces this step after a trip with a subclass that waits for the host's world before the end.
  Seen in the game (Dec 16): The loading screen only goes away once the client gets `HEARTBEAT` (523), `SET_GAME_TIME`
  (86) and `FOCUS_CAMERA` (186) of its own game; if everything is held back, it stays forever. The host's world, applied
  at the end of this step, is visible before the loading screen goes away (no flicker). Inventory (172), relationships
  (121), traits (88), buffs (133), goals/aspirations (137, 138, 146, 1266), wants (99) and others are only sent by the
  own game after that.
- [V] Creating a Sim (op 41) does not bring the host's outfit along; the player's client showed the one its game had
  chosen on loading. `sim_info.resend_outfits()` and `resend_current_outfit()` after that set it (seen in the game Dec
  16).
- [V] Panels of a Sim: `Client.on_sim_added_to_skewer` fills them, but also starts careers, wants and aspirations again.
  What only sends (seen in the game Dec 17): `inventory_component.get_item_update_ops_gen()` (`publish_inventory_items`
  refuses a second time; the client has no "clear", so items sent twice from two games add up),
  `relationship_tracker.send_relationship_info()`, `resend_trait_ids()`, `Buffs.on_sim_added_to_skewer()` (begins with
  "clear all") and the mood on its own, `Buffs._publish_mood_update()` (`SIM_MOOD_UPDATE`, 136: without it the panel
  says "fine"), `whim_tracker.send_goals_update()`, `career_tracker.resend_career_data()`,
  `aspiration_tracker.on_zone_load()` (forgets what was sent, sends all). `SetWhimBucks` is in
  `protocolbuffers.DistributorOps_pb2`.

Accessors ([V], `services`): `current_zone()`, `client_manager()`, `sim_info_manager()`, `object_manager(zone_id=None)`,
`household_manager()`, `game_clock_service()`, `time_service()`, `get_persistence_service()`, `ui_dialog_service()`.

### 6.4 The game's own log (`core/sims4/log.pyc`, 1.130, Dec 17)

- [V] Game modules log through `logger = sims4.log.Logger(group, default_owner=…)` and `logger.warn/error(message,
  *args, owner=None, trigger_breakpoint=False, …)`; `Logger.log(message, *args, level, owner=None, …)` takes the level as
  a keyword. The text is `message.format(*args)`, with `[owner] ` in front when there is an owner.
- [V] In the shipped game `Logger.log/debug/info/warn/error` and the module functions `sims4.log.debug/info/warn/error`
  are empty (`return None`): these messages are dropped and never reach a file. Only `Logger.exception` and
  `Logger.always` do something (`exception` → `lastException*.txt`). The class goes through `macros.macro`, which hands
  classes and functions back unchanged, so a method replaced on `Logger` is called by every logger object.
- Use: `sims4friends.gamelog on|off` (test switch) replaces `Logger.warn/error/log` and `sims4.log.warn/error` and writes
  warnings and errors as “Game warn/error [group]: …” to `sims4friends_mod.log`; the same message at most 20 times, the
  rest is counted and named when switched off.
- Dec 17, 1.130.87: 3 min with host, 2 simulated players and a trip to a park: 2 messages (BuffTracker warn,
  DoorService error “Active lot missing lot arrival spawn points” on the park), none connected to Sims4Friends.

## 7. Clock, pause, speed (`simulation/clock.pyc`)

- [V] `ClockSpeedMode`: `PAUSED`=0, `NORMAL`=1, `SPEED2`=2, `SPEED3`=3, `INTERACTION_STARTUP_SPEED`=4, `SUPER_SPEED3`=5.
  `GameSpeedChangeSource`: `SITUATION`=0, `UI_MODAL`=1, `GAMEPLAY`=2, `INITIAL`=3.
- [V] `GameClock` (through `services.game_clock_service()`):
  - `set_clock_speed(speed, source=GameSpeedChangeSource.GAMEPLAY, reason="", immediate=False) -> bool`
  - `push_speed(speed, source=GAMEPLAY, validity_check=None, reason="", immediate=False)` → `SpeedRequest`
  - `pop_speed(speed=None, source=GAMEPLAY, reason="", immediate=False)`,
    `remove_request(request, source=…, reason="", immediate=False)`
  - [V] `push_speed` first appends the request to the list `speed_controllers[source]` and then calls `_update_speed`:
    if distributing fails, the request holds anyway. `remove_request` likewise takes it out first.
  - `clock_speed` (property), `current_clock_speed_scale()`, `now()`, `game_speed_requests_gen()`.
  - Effective speed = first valid request, sources sorted ascending by enum value
    (`for source in sorted(GameSpeedChangeSource.values)`): `SITUATION` beats `UI_MODAL` beats `GAMEPLAY`.
  - `_update_speed` → `_sync_clock_and_broadcast_gameclock(immediate)` →
    `distributor.ops.SetGameTime(server_time, monotonic_time, game_time, game_speed, clock_speed, initial_game_time, super_speed, serial_number)`
    (`Area_pb2.GameTimeCommand`, op `SET_GAME_TIME`=86); in addition every 5 s, and `Heartbeat` every tick.
- [V] UI commands (`server_commands/clock_commands.py`, all `Live`):
  `clock.setspeed <zero|paused|one|two|three> [handle]`, `clock.setspeed_internal <int>`,
  `clock.pause|clock.request_pause [handle]`, `clock.unpause|clock.unrequest_pause [handle]`,
  `clock.toggle_pause_unpause`, `clock.build_buy_pause_unpause <bool>`, `clock.restore_saved_clock_speed`.
  `_get_speed_source(handle)`: handles `'Layout Manager Set Modal Visible'` and `'Dialog Manager Set Dialog Visible'` →
  `UI_MODAL`, otherwise `GAMEPLAY`. [V] In the game (Dec 16): Esc menu, "Change outfit …" and the question of a job
  event send `clock.request_pause 'Layout Manager Set Modal Visible'` at the host, on closing `clock.unrequest_pause`
  with the same handle.
- **Rule for Sims4Friends:** speed belongs to the host. Remote `clock.*` commands are not carried out blindly on the host:
  drop `UI_MODAL` pauses of players (every open menu would stop everybody); treat `clock.setspeed`/`pause` of players
  only as a wish (host rule: e.g. host only, or a vote). On clients the display is determined only by the host's
  `SET_GAME_TIME` ops that are fed in [A].

## 8. Showing a notification

[V] This is how the mod shows a notification (`gamehooks.py`):
```
from ui.ui_dialog_notification import UiDialogNotification
from sims4.localization import LocalizationHelperTuning
n = UiDialogNotification.TunableFactory().default(owner,                       # owner: Sim/SimInfo or None
        text=lambda **_: LocalizationHelperTuning.get_raw_text(text),
        title=lambda **_: LocalizationHelperTuning.get_raw_text(title))
n.show_dialog()
```
- [V] `UiDialog.__init__(self, owner, resolver=None, target_sim_id=None, …)`: `owner=None` is allowed;
  `distribute_dialog` then takes
  `add_op_with_no_owner(GenericProtocolBufferOp(Operation.UI_NOTIFICATION_SHOW, dialog_msg))`.
- [V] Options: `urgency` (`DEFAULT`/`URGENT`), `information_level` (`PLAYER`/`SIM`), `visual_type`, `expand_behavior`.
- [V] `LocalizationHelperTuning.get_raw_text(text)` = `cls.RAW_TEXT(text)` (tuned string `{0.String}`); only usable once
  the tuning is loaded. Without a zone/distributor client nothing goes out (`add_op*` checks `self.client`).
- `show_dialog` only journals; it is sent at the next `process()` in the collective `ViewUpdate` → on the host the hint
  would go to everybody. So send purely local Sims4Friends messages synchronously and exempt them in the send hook by a
  flag of the mod:
  `Distributor.instance().send_op_with_no_owner_immediate(GenericProtocolBufferOp(Operation.UI_NOTIFICATION_SHOW, n.build_msg()))`
  [A].

### 8.1 Windows: whose are they? (round 3, scripts of 2026-12-07, version 1.130)

- [V] All dialogs go through `UiDialogService.dialog_show` and `_dialog_cancel_internal`. Sent are `MSG_UI_DIALOG_SHOW`
  (40), `MSG_UI_PHONE_RING` (183, dialog in field 2), `MSG_UI_DIALOG_CLOSE` (157, `dialog_id`=1); notifications as op
  `UI_NOTIFICATION_SHOW` (166). The content is always `Dialog_pb2.UiDialogMessage`: `dialog_id`=1, `choices`=2,
  `owner_id`=5, `target_id`=6. `owner_id` is the ID of the Sim concerned (0 = none).
- [V] Different: travel map (`UI_UPDATE` 16 with `data_context` 233/234: `actor_sim_id`=1 as fixed64, `dialog_id`=3),
  personality choice (op 177: `sim_id`=1, dialog in field 2), light colour (op 180: `response_id`=6).
- [V] `Journal.add`: if an op arises in the running interaction of a Sim and does not belong to that Sim, the Sim is in
  `Operation.additional_channels` (field 5). This way windows without an owner (open inventory, menu card …) can also be
  assigned to a Sim. [A] that this arrives like that for all of them in the game.
- [V] Answers: all `Live` commands `ui.dialog.*` have the `dialog_id` as first argument. Seen in the game:
  `ui.dialog.respond <no> 10001` for OK, `10002` for Cancel.
- Confirmed in the game: A foreign client shows dialogs fed in (40) and `SELECT_CAREER_UI` (151) and answers.
- [V] A dialog without an answer stays in `_active_dialogs`; whatever waits for it keeps waiting.
- [V] Job messages (promotion, dismissal, warning, offer of a job event, work from home) go through
  `send_career_message` or have the career's `sim_info` as owner, so they can be assigned without further ado.
- [V] Two job windows have **no** `dialog_id`, but the game waits for them:
  - Op `END_OF_WORKDAY` (253) on the Sim's channel, report after a job event. Closing it sends
    `careers.on_career_event_scoring_dialog_close <sim_id>` → `post_career_event_travel` (the Sim travels home). Saving
    is blocked until then (`CareerService._save_lock`).
  - Op `SELECT_CAREER_UI` (151) with `CareerSelectionUI` {`sim_id`=1, `is_branch_select`=3}, choice of the career
    branch. Answer `careers.select <sim_id> <career> <track> …`; until then `CareerBase._pending_promotion`. A second
    answer would promote once more. The same command also accepts jobs and quits them (6th argument 1).
- [V] Three places only know the active Sim of the **host**; the mod wraps them at the host (`install_world_hooks`,
  each on its own, only once the world is loaded): `ScreenSlam.send_screen_slam_message` (silent with `active_sim_only`,
  the default, for all other Sims), `BaseSituation.on_remove` (the medal at the end of an event goes to the active Sim,
  even if it was not there), `SituationGoal._display_goal_completed_dialogs`.
- [V] Questions after an interaction (`AdventureMoment`): the owner is the Sim that acts, also if the answer gives its trait to
  the other one (`AddTraitLootOp`, subject `TargetSim`). In the tuning of 1.130 that is so for 40 of 1237: 36 “likes/dislikes”
  after conversations (EP13) and four outings of pets.
- [V] More operations for one player (hint from s4-online, numbers and senders checked against the game):
  - Panels on the channel of their Sim: `TAKE_PHOTO` (262), `NOTEBOOK_VIEW` (252), `BOOK_VIEW` (900, spellbook),
    `UNIVERSITY_ENROLLMENT_WIZARD` (950). `COMMUNITY_POLICY_BOARD` (1000) has no owner, but `sim_id`=1.
  - Photos (seen in the game Dec 17): after `TAKE_PHOTO` the player's program takes the picture itself. On closing it sends
    `photography.get_photo_list 2,0,0,<sim> <instance>,<type>,<group>,…,<mood>`: only the resource key of each picture (type
    3901600607), never the picture. Without a photo the list is empty. The host then creates the photo object with that
    key (`Photography.create_photo_from_photo_data`) and sends the others only that key (operations 72 and 172, at most
    163 bytes); a program without the picture shows a black area, also if the picture comes after the photo.
  - Pictures of photos (program's memory and game, Dec 17): a JPEG (seen: 144 x 108 to 512 x 341 pixels, 15 to 91 KB) in a
    database of the program itself (`clientDB.package`), type 3901600607, group 0x800000. The `<group>` in the command is
    0x800000 | photo style; the program makes the version with the style from the plain one. Instance: bits 59 to 63 say how
    the picture is shown, the rest is a counter (highest number seen + 1), so two PCs give the same number to different
    pictures. Saving from the menu takes the pictures of existing photos into the save under the same number;
    `persistence.save_to_new_slot` from a script did not. The scripts cannot reach that database; `photos.py` uses the
    program's own functions for reading and writing.
  - Answers to a command, without an owner: `TRAVEL_MENU_INFO` (157), `TRAVEL_VIEW_HOUSEHOLDS_INFO` (188),
    `SIM_SERVER_RESPONSE_FAILED` (119, cancelling refused; also comes without a command, then to everybody).
  - `TRAVEL_GROUP_LIST` (197) still goes to everybody: the game also sends it when a travel group is made or ends.
- [V] Not assigned: `DialogDramaNode` with `is_simless` always asks the active Sim, i.e. the host.
- [V] An accepted job event travels with `travel_sims_to_zone`: The host's world is left (round 3, point 3).

Rules of the mod (`windows.py`, checked in `WindowTest`): question → player of the owner Sim, otherwise whoever just
gave the command, otherwise player of the target Sim, otherwise host. Opened panel → whoever gave the command, otherwise
player of the Sim named, otherwise host. Notification → player of the Sim, otherwise whoever gave the command, otherwise
everybody. Not readable → everybody. "Player of the Sim" means: has it selected right now. If nobody is found that way,
whoever had selected it last counts (`HostCtl.last_player`); so somebody with two Sims gets the questions of both.

### 8.2 Inventories and dragging (round 3)

- [V] Content: op `INVENTORY_ITEM_UPDATE` (172) without an owner, with `inventory_id`; goes to everybody and keeps every
  display up to date. Opening: `OPEN_INVENTORY` (175), rule "panel" from 8.1. Selling several things and favourites are
  commands (`inventory.sim_inventory_sell_multiple` etc.).
- [V] Dragging: commands `live_drag.start`, `.end`, `.canceled`, `.sell`; answers as ops `LIVE_DRAG_START` (168),
  `LIVE_DRAG_END` (169), `LIVE_DRAG_CANCEL` (170), the object in field 1 each time, the next one of the stack in field 4
  for 169. Selling asks with a dialog whose `owner_id` is the object.
- [V] **Dropping in the world is not a command.** The program calls
  `live_drag_commands.c_api_live_drag_end(zone_id, obj_id, routing_surface, transform, parent_id, joint_name_or_hash, slot_hash)`.
  How it finds the function is unknown; so the mod only swaps that function's code (`gamehooks._hook_drop`). At the
  player the call goes to the host as `sims4friends.drop`, and the host calls the same function with the same values.
- [V] `Client` only knows one who drags: `_live_drag_objects`, `_live_drag_start_system`, `_live_drag_is_stack`,
  `_live_drag_sell_dialog_active`. The mod keeps them per player and swaps them in (`_swap_drag`). Reserving is done for
  the `Client`, so it is the same for all players; the mod refuses a second grab.
- [V] The household inventory is in the native `_buildbuy`; there is no op for it. At the host it works quite normally
  (selection lists read it there), the view in the player's build mode however stays at the state of loading.
- Confirmed in the game (1.130.84.1020): The program calls the function with the swapped code, also in the player role
  after a `LIVE_DRAG_START` that was fed in; when dropping on furniture with `parent_id` and `slot_hash`. After dropping
  from a stack the game goes on dragging the next piece by itself, Esc ends it.
- Confirmed in the game: Objects that were created only after loading are missing in the player's frozen Python world.
  Its program does not call `c_api_live_drag_end` for them and sends `live_drag.canceled`. So the host names object,
  kind and state when dragging (message `drag`), and the mod creates it in the inventory of its own world for the
  duration of the drag (`lend_object`). Clicking works without that: `interactions.choices` comes with the right number.
- Confirmed in the game: If such an object stands in the world, it has to be lent at its place there (the host sends the
  place along in `drag`). When moving within the world, the player's program moves the object itself and only sends
  `live_drag.end <id> 0 2` (BUILD_BUY, without target and place); at the host it would then stay where it is. The mod
  reads the new place from its own world and sends `sims4friends.drop` instead.
- Confirmed in the game: The program sells an object without an owner to the household when it is put down (its price
  was taken from the player's money). So lent objects belong to the active household.
- `INVENTORY_ITEM_UPDATE`: field 3 object, field 4 new entry, in it field 1 the `definition_id`.

### 8.3 Buy mode (Dec 16, in the game, from the “Trace: …” lines of the mod's log)

- [V] Buy mode calls Python functions through the module name; a swap with `setattr` is seen. Entering and leaving:
  `build_buy.c_api_buildbuy_session_begin(zone, account)` / `_end(zone, account, zone_data_change)`, plus the callbacks
  `register_build_buy_enter_callback` / `_exit_callback`.
- [V] Buying (with the eyedropper and from the catalogue, on the floor, on a wall and on a table):
  `objects.system.c_api_create_object(zone, def_id, 0, 0, 1, 0)` (Python chooses the number), then
  `build_buy.c_api_set_object_location_ex(zone, id, surface, transform, 0, (0, 0), 0)`, then
  `build_buy.c_api_modify_household_funds(-price, household, 5, zone)`. Selling: `…funds(+value, household, 6, zone)`,
  then `c_api_destroy_object(zone, id)`. Moving a standing object (Dec 16): `objects.system.c_api_set_buildbuy_use_flags(zone,
  id, 0)`, `objects.system.c_api_clear_parent_object(id, transform, zone, surface)`, then `c_api_reset_object(zone, id)`; the
  object then already has the new place in Python. The same at the player, with muted output: it sees neither purchase nor
  move nor money until the host sends it.
- [V] The host can call the same functions itself, `c_api_create_object` with a given number: The object appears for
  everybody (OBJECT_CREATE 41, SET_LOCATION 3, SET_MONEY 71, OBJECT_DELETE 1), a Sim can use it. A player shows the
  host's OBJECT_CREATE for a number its own game has created at once, even in buy mode.
- [V] An object that is only in the player's client (sent by the host, unknown in its Python) can be picked up by its
  buy mode, but on putting down or selling it is put back without a message; no Python call.
- [V] When moving, the object is already at the new place in Python when `c_api_reset_object` comes.
- [V] After a move the program needs the operation `SET_PARENT_TYPE` (58) for the object. It comes from setting
  `obj.parent_type_info` (`ObjectParentType`, place), as `build_buy.c_api_set_object_location_ex` does;
  `c_api_set_object_location` and `c_api_clear_parent_object` alone do not make it. Without it the object cannot be picked up again: the click selects the
  room and the object disappears. Checked in the game (Dec 16) by letting single operations of the player's own game
  through: 58 alone is enough; `SET_BUILDBUY_USE_FLAGS` (194, from `c_api_set_buildbuy_use_flags`) or
  `CANCEL_FOCUS_CAMERA` (1203) alone are not.

- [V] Rotating, undo and redo are ordinary moves. Wall objects too: no parent, only height and direction. On furniture
  the object hangs in a slot: `c_api_reset_object(zone, id)`, then `objects.system.c_api_set_parent_object(id, parent,
  transform, None, slot_hash, zone)`, the transform relative to the parent and without a surface; bought onto it,
  `c_api_set_object_location_ex(zone, id, surface, transform, parent, (1, 0), slot_hash)`. Taking a chair from the table: a move
  with parent 0. Moving a table is one call; its things come along.
- [V] Undoing a sale: `c_api_create_object` with the old number, place, money with reason 3.
- [V] Another colour (Dec 17): every colour is a definition of its own. The program fetches the object with
  `objects.system.c_api_find_object(id, zone)` and calls its method `set_definition(def_id, False)`; no other `c_api_*`
  function is called. It sends the operations 105, 8, 105, 4, 5, 14, 75, 183.
- [V] An object somebody else moves while it is held (Dec 17; operations 58, 105, 3, 80, 25, 27, 3, 3, 404): it falls out of the hand
  as a dark shape and is invisible after the next click, also if its place is sent again or buy mode is closed. `OBJECT_DELETE`
  and `OBJECT_CREATE` bring it back, also while it is held; after that it can be picked up as usual. Things standing on an
  object get a reset (80) of their own along with it.
- [V] Household inventory (Dec 16). Putting away: `c_api_destroy_object(zone, id)`, then
  `build_buy.c_api_house_inv_obj_added(zone, household, id, def_id)`, no money. Taking out: create with the same number, place, then
  `c_api_house_inv_obj_removed(…)`. Selling from it: only `_removed` and the money; undoing that: money and `_added`.
- [V] The same steps at the host give the same operations with the same contents as the game makes by itself (compared
  byte by byte: `SET_PARENT_TYPE`, `SET_LOCATION` with slot, 26, 290).

### 8.4 Household inventory and build mode (scripts and `Simulation_x64.dll`, 1.130.84; build mode only read)

Hints from S4OM, checked here against the game's files.

- [V] `build_buy` has everything to read and change the household inventory: `get_object_ids_in_household_inventory(household_id)`,
  `get_object_data_from_household_inventory(object_id, household_id)` → `FileSerialization_pb2.ObjectData`,
  `copy_objectdata_to_household_inventory(obj_data, household)` → bool,
  `remove_object_from_household_inventory(object_id, household, update_funds)`. The last two take the household itself, not
  its number.
- [V] `copy_objectdata_to_household_inventory` changes `obj_data` (stack to 1, `inventory_type` empty) and refuses some
  things: objects that cannot be in an inventory, some consumables, everything with servings. For the active world it passes
  `obj_data` with its number on to `_buildbuy`. The number stays and the view in the open buy mode changes at once (seen in
  the game, Dec 16), also with `remove_object_from_household_inventory`. Both, and `move_object_to_household_inventory`, call
  `c_api_house_inv_obj_added`/`_removed`. Two starts of the game with the same save give the same numbers (128 of 128), and
  changes work right after the loading screen, without buy mode having been open.
- [V] The game gives an object made from the inventory its state by setting `obj.attributes` to the saved `ObjectData`
  (bytes; `get_object_in_household_inventory`). [A] That this brings back everything (quality, contents) for an object on the
  lot: in the game only a rug was checked, which has no such state.
- [V] `Simulation_x64.dll` (the build part of the simulation) is not encrypted on disk, unlike `TS4_x64.exe`.
- [V] It has a message `PkgRequestBuildBuyOpMsg` (a build step from the program to the simulation) and exactly one place
  that sends the message `0x2C2`: RVA `8D1A59` in the function starting at `8D1820`.
- [A] According to S4OM this function carries out every build step (undo and redo too), and `0x2C2` then takes it back as
  bytes to the program, which draws from it. Building could then be transferred step by step.

## 9. Save slot and game version

- [V] `services.get_persistence_service()` → `PersistenceService`: `get_save_slot_proto_buff()` → `SaveSlotData`
  (`slot_id`=1, `slot_name`=9, `timestamp`=10, `active_household_id`=11, `last_zone`=5, `compatibility_version`=14,
  `gameplay_data`=8), `get_save_slot_proto_guid()` → `SaveGameData.guid`, `get_account_proto_buff()` → `AccountData`
  (`nucleus_id`=1, `persona_name`=2, `client_version`=10, `save_slot_id`=12), `get_save_game_data_proto()`.
  `Account.save_slot_id` is loaded from `account_proto.save_slot_id`.
- [V] Saving:
  `save_game_gen(timeline, save_game_data, send_save_message=True, check_cooldown=False, ignore_callback=False)` with
  `SaveGameData(slot_id, slot_name, force_override, auto_save_slot_id)`; `save_using(generator)`; while saving,
  `persistence_service.save_timeline` is set (the tick skips `zone.update`).
- **Game version:** **no** function found in the scripts (searched for: names/strings
  `game_version|gameversion|build_version|changelist|get_version`). The only candidate is the field
  `AccountData.client_version` (string) in the save – [V] not referenced by any game script, content [A].
  Recommendation: the version comes from the launcher (`sims4friends_doctor::game_version`, `Default.ini`) through
  `Session` into the mod; the mod does not read it itself.

## 10. Recommended hooks

All hooks: keep the original, catch and log own errors with `try/except`, call the original in case of an error.

| # | Target (replace by module attribute) | Host role | Client role |
|---|---|---|---|
| H1 | `omega.send(session_id, msg_id, data)` | call the original; classify the copy `(msg_id, data)` (see below) and send it to players on channel 1 | do **not** give a locally produced message to the client (drop it, except a whitelist for purely local UI); feed in host messages through `omega._send` |
| H2 | `game_services.on_tick()` | empty the network queue: carry out remote commands (5.3), control, peer events | empty the network queue: feed in host messages in order, control |
| H3 | `sims4.commands.parse_args` + `sims4.commands.is_command_available` (4.3, variant 1) | carry out local commands normally; use the table `name → invoke_command` for remote execution | command according to the rules: **forward** (channel 2: name, raw arguments) and do not carry out locally, or carry out **locally** (camera, pure UI), or **drop** (build mode, saving, travel, cheats) |
| H4 | `zone.Zone.on_loading_screen_animation_finished` (wrap the class attribute) | report "world ready", start the snapshot phase | report "world ready", stop the local clock, allow feeding in |
| H5 | `clock.GameClock.set_clock_speed` / `push_speed` (optional) | enforce the rule from section 7 | keep the local clock paused permanently (`push_speed(PAUSED, source=SITUATION, reason="Sims4Friends")`) |
| H6 | `zone.Zone.on_teardown(self, client)` (wrap the class attribute; the handler runs **before** the original) | stop the stream at once, drop waiting messages, send `host_away` to all players | everything local at once: lift muting and pause, `unready` to the host |

The mod sets H1–H4 and H6 (H5 only as a `push_speed` call, no hook). If one of the names is missing, it sets no hook at
all. In addition to H6, H1 itself checks `zone.is_zone_shutting_down` (and the zone ID) at every message, and the tick
hook polls the same – three ways to the same change of state, each sufficient on its own.

**Phase boundary (client role).** Until "world ready" (H4: zone `RUNNING` and `on_loading_screen_animation_finished` has
run – triggered among others by the UI command `clock.restore_saved_clock_speed`) **everything runs locally and
unchanged**: H1 passes every message through to its own client, H3 carries out every command locally. Otherwise the
client cannot finish its own loading. Only after that do suppressing (H1), forwarding (H3) and feeding in begin. When
leaving the zone (travel, main menu, `SHUTDOWN_STARTED`) switch back to "everything local" at once – "at once" means
synchronously in H6/H1, not only in the next tick (6.3). The messages of the scratch save before that
(`MSG_GAME_SAVE_LOCK_UNLOCK`, `MSG_GAME_SAVE_COMPLETE`) always go to the own client anyway.

**Classification in H1 (host).** The stream is built for exactly one client; it has to be filtered per player:
- to everybody: world ops in `MSG_OBJECTS_VIEW_UPDATE` (objects, Sims, animation/ARB, routes, `SET_GAME_TIME`,
  `HEARTBEAT`);
- only to the player who triggered it (everything that arrives in H1 during its command; delayed answers are pulled into
  the command with `process_events()` for this, see 2.3): `MSG_PIE_MENU_CREATE`, `MSG_PHONE_MENU_CREATE`,
  `MSG_OBJECT_IS_INTERACTABLE`, command output; do **not** give these to the host client (H1 suppresses the original for
  these IDs for the duration of a remote command);
- rewrite per player or hold back: ops `SET_SIM_ACTIVE` (21), `SELECTABLE_SIMS_UPDATE` (120), `FOCUS_CAMERA` (186),
  `CLIENT_CREATE` (50) – for this `ViewUpdate` has to be parsed (`Distributor_pb2.ViewUpdate().ParseFromString(data)`);
  instead every player gets a `SET_SIM_ACTIVE` with its `sim_id` built by the mod;
- dialogs (`MSG_UI_DIALOG_SHOW`, op `UI_NOTIFICATION_SHOW`): since round 3 according to 8.1. Earlier (v1) mirrored to
  everybody; the answer `ui.dialog.respond <dialog_id> <response>` of the first to answer wins ([V]
  `UiDialogService.dialog_respond(self, dialog_id, response, client=…)`), after that `MSG_UI_DIALOG_CLOSE` to the others
  [A].

**Late joining / snapshot.** [V] `Distributor._add_ops_for_client_connect(client)` produces the create ops for all
objects from `client.get_objects_in_view_gen()` (sorted topologically); `GenericCreate.__init__` adds the current field
state through `distributor.fields.Field.fill_in_operation_list(obj, operations, for_create=True)`. This is the mechanism
for a full copy. [A] Calling it in the middle of the game (save the journal, tap the ops instead of sending them to the
host client) is possible but untested. v1 alternative: everybody loads the same save (`FileRequest{Save}`), the host
stays paused until everybody reports "world ready", after that only deltas. The pause alone is not enough for this:
commands (also those of the host player) take effect even when the clock is paused. So the mod holds back players'
commands while somebody is still being waited for, and remembers per world load whether the game has already sent
anything other than clock/heartbeat; whoever becomes ready after that gets the warning “not in step”.
Seen in the game (1.130): During the pause only `SET_GAME_TIME` (86) and `HEARTBEAT` (523) come, directly
after loading also 88, 99, 121, 138, 166, 181, 211 and 1215. [A] A `ViewUpdate` of only these and the per-player ops
does not change the world; if the real game regularly sends something else during the pause, everybody who joins in a
staggered way gets this warning (the safe side, but then worthless).

## 11. Risks and open points (by weight)

1. **Client role untested in principle.** The game has no "pure client": every instance simulates by itself. The local
   simulation must be muted (H1) and frozen (H5); whether the C++ client runs stably with foreign ops when its own
   simulation knows other object/interaction IDs is the biggest unknown.
2. **Same IDs.** After loading the same save, stored object/Sim IDs are the same [A]; everything created after that
   exists only at the host (`id_generator` → native `_guid`). The clients' commands carry IDs from the host stream
   (good), but the local Python simulation does not know them → local handlers must never run for forwarded commands.
   State before loading (randomness at zone start, NPC spawns) already diverges.
3. **Native state outside `omega.send`:** build/buy mode (`_buildbuy`, `EVENT_BB_*`), terrain, navmesh, persistence. v1:
   block build mode, CAS, travel and saving on clients; only the host saves.
4. **The command hook (4.3)** depends on [A] assumptions: calling convention `(*strings, _session_id=…)`, the `gc` pass
   finds all closures, the UI really sends every action as a command. First test in the game: register a command of our
   own, call it through `sims4.commands.execute`, check whether it is synchronous and with which argument types; log UI
   commands too.
5. **The identity swap (5.3)** only covers synchronous queries; later `services.active_sim_info()` queries (about 711
   places) mean the host's Sim. Consequences: notifications/camera/tests "for the active Sim" refer to the host.
   Per-player UI (needs, queue of the own Sim) needs the rewriting of `SET_SIM_ACTIVE`.
6. **Thread safety.** All game APIs only in the game thread (H2). [V] `sims4/gsi/command_buffer` imports `threading`
   with a fallback to `dummy_threading` – whether threads/sockets run in the embedded Python is [A].
7. **More than 8 Sims / 9 players:** household limit `Household.MAXIMUM_SIZE` (default 8, 5.4).
   **`SetGameTime.serial_number`:** module-global counter `g_set_game_time_serial_number`; the client has already seen
   local serial numbers of its own and drops smaller host numbers (seen in the game, 1.130). Likewise `server_time`
   (ticks of the sending computer, `services.server_clock_service().ticks()`) must be replaced by the own ticks,
   otherwise the clock is wrong and routes run beyond their target. `gamehooks.localize_game_time` does both.
   `Route.absolute_time_ms` [V] comes from `game_clock_service().monotonic_time()`, the same clock as `monotonic_time`
   in `SET_GAME_TIME`, and stays unchanged; [A] that this is enough between two computers.
8. **Pauses by modals and dialogs** (section 7): without a filter every menu of one player stops everybody.
9. **Patches:** all names come from the files as of 2026-06-30; on start the mod has to check that `omega.send`,
   `game_services.on_tick`, `sims4.commands.is_command_available`, `Distributor.instance`, `Client.send_message` exist,
   and otherwise switch itself off with a message instead of guessing.
10. **Saving with mod state:** create no `Account`/`Client` objects of our own (5.1/5.2), attach no Sim time alarms of
    our own to game objects; always reset swapped fields in `finally`.

## 12. How certain is the information?

Checked in detail: `omega.send`, `Client.send_message`, `c_api_server_tick`, `Distributor.add_client/add_event`,
`Journal.add` (SIM_INFO branch), `sims4.commands.register/unregister/execute/describe/client_cheat/cheat_output`,
`Command.is_valid_command/named_command/invoke_command`, `parse_args` (head), `server_commands.is_command_available`,
`module_names_gen` (archive branch), `GameClock.push_speed/_update_speed/game_speed_requests_gen`,
`Household.MAXIMUM_SIZE`. For the other [V] entries names and orders are reliable, fine boundaries of conditions are
not.

## 13. Packs of the running game (for `ModState.packs`)

Module: `core/sims4/common.pyc`.

- [V] `sims4.common.Pack(enum.Int)`: members `BASE_GAME` and for every pack a name like `EP01`, `GP03`, `SP20`, `FP01`
  (values from the native `_common_types`; the class body is in `try/except`, a missing name ends the enumeration
  there). The enum contains **all** packs the game knows, also ones not bought and not yet released (up to `SP99`).
- [V] The game's `enum` (`core/enum.pyc`): `Metaclass.items(cls)` → `cls.name_to_value.items()` (pairs of name/value),
  `__iter__` only yields the values; `EnumBase.name` → `value_to_name[self]` (with equal values only the first name),
  `str(pack)` → `"Pack.EP01"`. So the mod takes `Pack.items()`.
- [V] `sims4.common.is_available_pack(pack)`: `False` if `pack in unloaded_packs`, otherwise `_is_available_pack(pack)`;
  on import this is `_zone.is_available_pack` (native), only without `_zone` a fallback "all available".
  `set_unloaded_packs(packs)` / `remove_unloaded_packs(packs)` maintain `unloaded_packs`. `are_packs_available(packs)` =
  `any(is_available_pack …)`.
- [V] Only caller of `set_unloaded_packs` (name index):
  `sims4.tuning.merged_tuning_manager.MergedTuningManager.__init__`. It reads a start argument `--skip_packs` (pack
  names separated by commas, unknown ones count as `BASE_GAME`), does not load the tuning data of these packs and enters
  them in `unloaded_packs`. `server_commands/tuning_commands` (developer commands `load_pack`/`unload_pack`) imports
  `remove_unloaded_packs` (at module level according to the name index; where it is called has not been checked). [A]
  Whether `sys.argv` in the game contains the start arguments of the exe and whether `--skip_packs` is thus an
  (unofficial) way of switching off is open; Sims4Friends does not use it. The mod sees packs switched off this way as
  "not available", because it asks `is_available_pack`.
- [V] `sims4.common.get_available_packs()` only returns the packs for which `is_available_pack` is true. The mod needs
  the names and keeps going through `Pack.items()`.
- [V] Availability is already fixed when `sims4.common` is imported: `available_packs` is computed there, and
  `ServiceManager.register_service` only accepts services for which one of the `required_packs` is available (default of
  `Service.required_packs`: `(Pack.BASE_GAME,)`). When the mod asks in the tick, these services are running, so
  `BASE_GAME` must be known. So an empty list of packs only counts as "base game only" if
  `is_available_pack(Pack.BASE_GAME)` is true; otherwise the mod reports "unknown".
- [V] The module variable `available_packs` contains the available packs, computed once on import (does not take
  `unloaded_packs` into account); the mod asks `is_available_pack` per pack instead.
- [A] `_zone.is_available_pack(pack)` is true exactly for the packs that are installed, unlocked and not switched off
  for this start of the game. `-disablepacks:SP20,…` arrives here (seen in the game, 1.130).
- Implementation: `gamehooks.running_packs()` – names from `Pack.items()` that look like `EP01`/`GP03`/`SP20`/`FP01`
  (two letters from EP/GP/SP/FP plus two digits; `BASE_GAME` drops out) and for which `is_available_pack` is true,
  sorted. Empty and `BASE_GAME` not available → `None`. Any exception (module missing, name missing, native error) →
  `None` ("unknown").
