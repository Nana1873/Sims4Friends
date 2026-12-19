# messages.py <game folder>: which of the game's messages might be a window the mod does not know?
# Run it with Python 3.7 (it reads the game's compiled scripts), after a game update and when a window opened at
# everybody. A window, a dialog or the answer to one player's command has to be sorted in gamehooks.py
# (_WINDOW_OPS, _REPLY_OPS, _WINDOW_MESSAGES ...); what is not sorted there goes to everybody as part of the world.
# It lists what the game's scripts send to a client and the mod does not sort:
#   - every message kind sent as a UI_UPDATE on a Sim or object (distributor.shared_messages), and
#   - every operation type the scripts use whose name sounds like a window or an answer (SUSPECT).
# LOOKED_AT holds those taken as state of the world, from their name and sender. The rest is printed with the
# functions that send it and is still to be looked at, one by one, in the scripts and in the game; the exit code is 1 while something is left. Whether a message opens a window is decided in the
# game's interface, which cannot be read: the name and the sender are all there is to go by.
import marshal, os, re, sys, zipfile
sys.dont_write_bytecode = True

SENDERS = ("add_message_if_selectable", "add_object_message", "add_object_message_for_sim_id",
           "add_message_if_player_controlled_sim")
SUSPECT = re.compile("SHOW|DIALOG|_UI|UI_|OPEN|PANEL|MENU|VIEW|WIZARD|TOOLTIP|RESPONSE|PICKER|NOTIF|SELECT|WINDOW"
                     "|POPUP|TUTORIAL|DISPLAY|PROMPT|REQUEST")
LOOKED_AT = {
    # the state of a Sim, which every player's interface shows
    "MSG_SIM_INTERACTIONS_ADD", "MSG_SIM_INTERACTIONS_REMOVE", "MSG_SIM_INTERACTIONS_REMOVE_ALL",
    "MSG_SIM_INTERACTIONS_UPDATE", "MSG_SIM_INTERACTION_QUEUE_VIEW_ADD", "MSG_SIM_INTERACTION_REPLACE",
    "MSG_SIM_SKILL_UPDATE", "MSG_SIM_MOOD_UPDATE", "MSG_SIM_MEMORY_TRIGGER_UPDATE",
    "MSG_SIM_CRAFTING_LIABILITY_UPDATE", "MSG_SIM_GHOST_BURNOUT_TOGGLE",
    "SET_SIM_AGE_PROGRESS_TOOLTIP_DATA", "SET_DISPLAY_NUMBER", "SET_OVERRIDE_DIALOG_PITCH",
    # the state of a business and the weather
    "BUSINESS_OPEN_UPDATE", "SET_RETAIL_STORE_OPEN", "REVIEW_DATA_UPDATE", "BUSINESS_CUSTOMER_REVIEW_EVENT",
    "UI_WEATHER_UPDATE", "UI_WEATHER_FORECAST_UPDATE",
}


def codes(game):
    archive = zipfile.ZipFile(game + "/Data/Simulation/Gameplay/simulation.zip")
    for name in archive.namelist():
        if name.endswith(".pyc"):
            try:
                todo = [marshal.loads(archive.read(name)[16:])]
            except Exception:
                continue
            while todo:
                code = todo.pop()
                yield name.rsplit("/", 1)[-1][:-4], code
                todo += [const for const in code.co_consts if hasattr(const, "co_names")]


def operation_names(game):
    """Names of DistributorOps_pb2.Operation, out of the module's serialized description."""
    archive = zipfile.ZipFile(game + "/Game/Bin/Python/generated.zip")
    todo, blob = [marshal.loads(archive.read("protocolbuffers/DistributorOps_pb2.pyc")[16:])], b""
    while todo:
        code = todo.pop()
        for const in code.co_consts:
            if hasattr(const, "co_consts"):
                todo.append(const)
            elif isinstance(const, (bytes, str)) and len(const) > len(blob):
                blob = const
    blob = blob if isinstance(blob, bytes) else blob.encode("latin1")
    return set(m.group(1).decode() for m in re.finditer(rb"\x0a[\x02-\x7f]([A-Z][A-Z0-9_]+)\x10", blob))


def main(game, mod_source):
    sorted_by_mod = set(re.findall(r'"([A-Z][A-Z_0-9]+)"', open(mod_source, encoding="utf-8").read()))
    operations, found = operation_names(game), {}
    for module, code in codes(game):
        names = set(code.co_names)
        kinds = [n for n in names if n.startswith("MSG_")] if names.intersection(SENDERS) else []
        kinds += [n for n in names if n in operations and SUSPECT.search(n)]
        for kind in kinds:
            found.setdefault(kind, set()).add("%s.%s" % (module, code.co_name))
    left = sorted(kind for kind in found if kind not in sorted_by_mod and kind not in LOOKED_AT)
    print("%d kinds sent by the scripts, %d not sorted by the mod and not looked at:" % (len(found), len(left)))
    for kind in left:
        print("  %s  <- %s" % (kind, ", ".join(sorted(found[kind])[:3])))
    return 1 if left else 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: messages.py <game folder>")
    sys.exit(main(sys.argv[1], os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "mod", "sims4friends_mod", "gamehooks.py")))
