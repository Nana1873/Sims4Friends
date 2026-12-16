"""Whose window is it: reads the address out of the game's dialog, notification
and window messages (pure functions, no game modules; GAME_API 8.1).

Almost every such message names the Sim it is about. Who gets it is then a
matter of who controls that Sim:

  DIALOG  asks one player something      owner Sim, asking player, other Sims, host
  WINDOW  a panel somebody opened        asking player, Sims named, host
  NOTICE  tells something                Sims named, asking player, everybody
  REPLY   belongs to a command           asking player, everybody

"Asking player" is the one whose command is running right now.
"""
from . import pbwire

HOST = 0          # proto.HOST_PEER; the player at the machine that simulates

DIALOG = "dialog"
WINDOW = "window"
NOTICE = "notice"
REPLY = "reply"
DRAG_START = "drag start"         # dragging an object: exactly one player does that;
DRAG_END = "drag end"             # sims holds the object's id, then that of the next one of its stack

# Managers whose object ids are Sim ids (distributor.system / Consts_pb2).
_SIM_MANAGERS = (1, 3)

# Dialog_pb2.UiDialogMessage (VERIFIED)
_DLG_ID, _DLG_CHOICES, _DLG_OWNER, _DLG_TARGET = 1, 2, 5, 6

ANSWER_PREFIX = "ui.dialog."      # every command that answers a dialog; the dialog id is its first argument
# Two job windows the game waits for without giving them a dialog id. They are
# known by their Sim, the first argument of the command the UI closes them with.
WORKDAY = "workday"               # report after a job event; closing it unlocks saving and sends the Sim home
BRANCH = "branch"                 # promotion with a choice between two branches
FORM_ANSWERS = {"careers.on_career_event_scoring_dialog_close": WORKDAY, "careers.select": BRANCH}


def form_id(form, sim_id):
    return "%s:%d" % (form, sim_id)


def is_report(dialog_id):
    """The report after a job event asks nothing, but the game cannot be saved until it is closed."""
    return str(dialog_id).startswith(WORKDAY + ":")


class Address(object):
    """What a message says about its addressee."""
    __slots__ = ("kind", "sims", "dialog_id")

    def __init__(self, kind, sims=(), dialog_id=None):
        self.kind = kind
        self.sims = tuple(sims)                # best match first; 0/None = not given
        self.dialog_id = dialog_id or None           # only if the game waits for an answer


def recipients(address, controllers, asking, before=None):
    """Set of player ids the message is for, None = everybody.
    controllers: sim id -> set of players; asking: player id or None;
    before: sim id -> the player who had that sim selected last. It counts only
    if nobody else is found: somebody who plays two sims has one selected."""
    by_sim = [controllers.get(sim) for sim in address.sims]
    by_asking = [{asking}] if asking is not None else []
    if address.kind == DIALOG:
        order = by_sim[:1] + by_asking + by_sim[1:]
    elif address.kind == WINDOW:
        order = by_asking + by_sim
    elif address.kind == NOTICE:
        order = by_sim + by_asking
    else:
        order = by_asking
    if before and address.kind != REPLY:
        order = order + [{before[sim]} for sim in address.sims if sim in before]
    for found in order:
        if found:
            return frozenset(found)
    return frozenset((HOST,)) if address.kind in (DIALOG, WINDOW) else None


def _first(buf, *numbers):
    """{field number: first value} of the fields asked for."""
    found = {}
    for number, _wt, value, _s, _e in pbwire.fields(buf):
        if number in numbers and number not in found:
            found[number] = value
    return found


def _number(value):
    """Ids are uint64 in some messages and fixed64 in others."""
    if isinstance(value, (bytes, bytearray)):
        return int.from_bytes(bytes(value), "little") if len(value) in (4, 8) else None
    return value


def _dialog(buf, kind, sims=()):
    found = _first(buf, _DLG_ID, _DLG_CHOICES, _DLG_OWNER, _DLG_TARGET)
    if kind == DIALOG and _DLG_ID not in found:
        raise pbwire.WireError("dialog without an id")
    # A notification only waits for an answer if it has buttons.
    answerable = kind == DIALOG or _DLG_CHOICES in found
    owner = _number(found.get(_DLG_OWNER)) or 0
    return Address(kind, (owner,) + tuple(sims) + (_number(found.get(_DLG_TARGET)),),
                   found.get(_DLG_ID) if answerable else None)


def closed_dialog(data):
    """The dialog id in a UiDialogCloseRequest."""
    return _first(data, 1).get(1)


def message_address(numbers, msg_id, data):
    """Address of a message of its own; None = not a window. Raises WireError."""
    if msg_id == numbers.dialog_show:
        return _dialog(data, DIALOG)
    if msg_id == numbers.phone_ring:
        nested = _first(data, 2).get(2)
        if not isinstance(nested, bytes):
            raise pbwire.WireError("phone call without a dialog")
        return _dialog(nested, DIALOG)
    if msg_id in numbers.window_messages:
        return Address(WINDOW)
    return None


def _channel_sims(entry, additional):
    """Sims an operation is addressed to: the entry's own channel, then the
    additional ones. VERIFIED (Journal.add): an operation without an owner
    that comes out of a Sim's running interaction names that Sim there."""
    sims = []
    for channel in [_first(entry, 1).get(1)] + additional:
        if not isinstance(channel, bytes):
            continue
        found = _first(_first(channel, 1).get(1) or b"", 1, 2)
        if found.get(1) in _SIM_MANAGERS:
            sims.append(_number(found.get(2)))
    return sims


def operation_address(numbers, op, entry):
    """Address of one operation of a ViewUpdate; None = part of the world."""
    op_type = pbwire.operation_type(op)
    if op_type not in numbers.window_related:
        return None
    if op_type in numbers.reply_ops:
        return Address(REPLY)
    data, context, additional = b"", None, []
    for number, _wt, value, _s, _e in pbwire.fields(op):
        if number == 2:
            data = value
        elif number == 3:
            context = value
        elif number == 5:
            additional.append(value)
    if op_type == numbers.ui_update:
        if context in numbers.map_windows:        # {actor_sim_id = 1, dialog_id = 3}
            found = _first(data, 1, 3)
            return Address(DIALOG, [_number(found.get(1))] + _channel_sims(entry, additional), found.get(3))
        if context in numbers.window_messages:
            return Address(WINDOW, _channel_sims(entry, additional))
        if context == numbers.screen_slam:
            return Address(NOTICE, _channel_sims(entry, additional))
        return None
    if op_type in numbers.drag_ops:               # {live_drag_object_id = 1, next_drag_object_id = 4}
        if op_type == numbers.drag_start:         # 4 is the stack there
            return Address(DRAG_START, [_number(_first(data, 1).get(1))])
        found = _first(data, 1, 4)
        return Address(DRAG_END, [_number(found.get(1)), _number(found.get(4))])
    sims = _channel_sims(entry, additional)
    if op_type == numbers.notification_show:
        return _dialog(data, NOTICE, sims)
    if op_type == numbers.personality_dialog:     # {sim_id = 1, UiDialogMessage dialog = 2}
        found = _first(data, 1, 2)
        nested = found.get(2)
        dialog_id = _first(nested, _DLG_ID).get(_DLG_ID) if isinstance(nested, bytes) else None
        return Address(DIALOG, [_number(found.get(1))] + sims, dialog_id)
    if op_type == numbers.light_color_show:       # {response_id = 6}
        return Address(WINDOW, sims, _first(data, 6).get(6))
    if op_type in numbers.sim_panels:             # {sim_id = 1}
        return Address(WINDOW, [_number(_first(data, 1).get(1))] + sims)
    if op_type == numbers.workday_report:         # nothing in it but the channel names the Sim
        return Address(DIALOG, sims, form_id(WORKDAY, sims[0]) if sims and sims[0] else None)
    if op_type == numbers.career_select:          # CareerSelectionUI {sim_id = 1, is_branch_select = 3}
        found = _first(data, 1, 3)
        sim_id = _number(found.get(1))
        return Address(DIALOG, [sim_id] + sims, form_id(BRANCH, sim_id) if sim_id and found.get(3) else None)
    if op_type in numbers.notice_ops:
        return Address(NOTICE, sims)
    return Address(WINDOW, sims)


def answered_form(name, args):
    """(form, sim id) of the job window a command answers, None for every other command."""
    form = FORM_ANSWERS.get(name)
    if form is None or not args:
        return None
    if form == BRANCH and len(args) > 5 and str(args[5]).upper() in ("1", "QUIT_CAREER"):
        return None                  # CareerOps: the same command also quits a job
    try:
        return form, int(str(args[0]), 0)
    except ValueError:
        return None


def answered_dialog(name, args):
    """Dialog id a player's command answers, None for every other command."""
    if not name.startswith(ANSWER_PREFIX) or not args:
        return None
    try:
        return int(str(args[0]), 0)
    except ValueError:
        return None
