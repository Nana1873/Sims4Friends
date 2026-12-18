# compare_test.py <sims4friends.json> <fakehost's command file> <fakehost's log> <zone> <x,y,z> <x,y,z> [idle seconds]
# The host's comparison (testchannel.py "get compare") with the two players of fakehost.py, which keep a real player's
# table. Anna buys an armchair, moves and sells it; Ben stops following the stream, later he does not answer. Each
# time the comparison has to name exactly that. Then the round idles: every difference there is a false alarm.
import json, sys, time
from testchannel import Channel

config, commands, log_path, zone = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
at, to = ([float(v) for v in arg.split(",")] for arg in sys.argv[5:7])
idle = int(sys.argv[7]) if sys.argv[7:] else 150
ARMCHAIR, DEFINITION, TURN = 37180694367043999, 443087, [0.0, -0.382683, 0.0, 0.92388]
channel = Channel(config)
failed = []


def tell(line, wait=4):
    with open(commands, "a") as f:
        f.write(line + "\n")
    time.sleep(wait)


def buy(*steps):
    tell("1 sims4friends.buy " + json.dumps(list(steps), separators=(",", ":")))


def compare():
    return channel.done(get="compare")["players"]


def near(a, b):
    return isinstance(a, list) and isinstance(b, list) and max(abs(x - y) for x, y in zip(a, b)) < 0.05


def check(what, ok, found):
    print("%s: %s" % (what, "ok" if ok else "WRONG: %s" % json.dumps(found)[:600]))
    if not ok:
        failed.append(what)


def same(what):
    found = compare()
    if any(found.values()):      # what was just on its way: ask twice
        time.sleep(2)
        found = compare()
    check(what, set(found) == {"Anna", "Ben"} and not any(found.values()), found)


def table(player):
    """Where that player's table has the armchair: a place, None (on something) or "absent"."""
    tell("table %d %d" % (player, ARMCHAIR), 1)
    line = [l for l in open(log_path, encoding="utf-8", errors="replace") if "table %d %d" % (player, ARMCHAIR) in l][-1]
    text = line.split(str(ARMCHAIR), 1)[1].strip()
    return text if text == "absent" else json.loads(text.replace("None", "null"))


same("after ready")
buy(["create", ARMCHAIR, DEFINITION, 0, 1, 0], ["place", ARMCHAIR, [zone, 0, 1], at + TURN, 0, [0, 0], 0],
    ["funds", -160, 5])
same("bought")
check("bought: Anna's table has the place", near(table(1), at), table(1))

tell("deaf 2", 1)
buy(["move", ARMCHAIR, [zone, 0, 1], to + TURN, 0, [0, 0], 0])
found = compare()
ben = found.get("Ben", {})
# Ben also misses what the world makes meanwhile: "only_host" may come along.
check("moved, Ben deaf: the place at Ben", not found.get("Anna") and set(ben) <= {"place", "only_host"} and
      len(ben.get("place", ())) == 1 and ben["place"][0][0] == ARMCHAIR and near(ben["place"][0][1], to)
      and near(ben["place"][0][2], at), found)

buy(["funds", 128, 6], ["destroy", ARMCHAIR])
found = compare()
ben = found.get("Ben", {})
check("sold, Ben deaf: only at Ben, other money", not found.get("Anna") and
      {"only_player", "money"} <= set(ben) <= {"only_player", "money", "only_host"}
      and ben["only_player"] == [ARMCHAIR] and ben["money"][0] - ben["money"][1] == 128, found)

tell("ready 2", 6)      # Ben comes anew: a new table
same("Ben anew")
tell("silent 2", 1)
found = compare()
check("Ben silent: no answer", not found.get("Anna") and found.get("Ben") == {"error": "no answer"}, found)
tell("silent 2 off", 1)

alarms, rounds = [], 0
end = time.time() + idle
while time.time() < end:
    time.sleep(20)
    rounds += 1
    found = compare()
    if any(found.values()):
        time.sleep(2)
        again = compare()
        alarms.append({"first": found, "again": again})
check("idle %d s, %d comparisons: no false alarm" % (idle, rounds), not any(any(a["again"].values()) for a in alarms),
      alarms)
if alarms:
    print("   gone at the second ask: %d" % sum(1 for a in alarms if not any(a["again"].values())))
    print("   " + json.dumps(alarms)[:3000])
sizes = [int(l.rsplit("(", 1)[1].split()[0]) for l in open(log_path, encoding="utf-8", errors="replace") if " seen (" in l]
print("answers of the players: %d, %d to %d bytes" % (len(sizes), min(sizes or [0]), max(sizes or [0])))
if failed:
    sys.exit("WRONG: " + "; ".join(failed))
print("comparing host and players: all there")
