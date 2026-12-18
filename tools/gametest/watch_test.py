# watch_test.py <sims4friends.json> <fakehost's command file> <mod folder> <mod log> <watch's file> <zone> <x,y,z> <x,y,z>
# Watching and looking back (testchannel.py watch, lookback.py) with the two players of fakehost.py. First it times
# what a comparison reads at the host. Then the watch runs every 8 s: Anna buys an armchair (no line), Ben stops
# following and Anna moves it (a line for Ben's place after the second comparison), Ben comes anew (gone again),
# Anna sells it. At the end the recording the host started by itself has to say all of it about the armchair.
import glob, json, os, subprocess, sys, time
from testchannel import Channel

config, commands, mod_dir, mod_log, watch_file, zone = sys.argv[1:6] + [int(sys.argv[6])]
at, to = ([float(v) for v in arg.split(",")] for arg in sys.argv[7:9])
HERE = os.path.dirname(os.path.abspath(__file__))
ARMCHAIR, DEFINITION, TURN = 37180694367043999, 443087, [0.0, -0.382683, 0.0, 0.92388]
failed = []


def tell(line, wait):
    with open(commands, "a") as f:
        f.write(line + "\n")
    time.sleep(wait)


def buy(*steps):
    tell("1 sims4friends.buy " + json.dumps(list(steps), separators=(",", ":")), 4)


def check(what, ok, found=""):
    print("%s: %s" % (what, "ok" if ok else "WRONG: %s" % str(found)[:900]))
    if not ok:
        failed.append(what)


def watched():
    return [line.rstrip() for line in open(watch_file, encoding="utf-8")] if os.path.exists(watch_file) else []


channel = Channel(config)
took = []
for _ in range(5):      # what one comparison reads at the host, each within one tick of the mod
    began = time.time()
    state, things = channel.done(get="state"), channel.done(get="objects")
    took.append(int((time.time() - began) * 1000))
    time.sleep(1)
print("state and objects at the host (%d shown, %d standing free): %s ms" % (
    len(state["shown"]), len(things["objects"]), took))
channel.sock.close()

if os.path.exists(watch_file):
    os.remove(watch_file)
watch = subprocess.Popen([sys.executable, "-B", os.path.join(HERE, "testchannel.py"), config, "watch", "8", watch_file],
                         stdout=subprocess.DEVNULL)
try:
    time.sleep(20)
    check("the watch has its starting point", any("starting point" in line for line in watched()), watched())
    buy(["create", ARMCHAIR, DEFINITION, 0, 1, 0], ["place", ARMCHAIR, [zone, 0, 1], at + TURN, 0, [0, 0], 0],
        ["funds", -160, 5])
    time.sleep(20)
    check("bought: no line about the armchair", not any(str(ARMCHAIR) in line for line in watched()), watched())
    tell("deaf 2", 1)
    buy(["move", ARMCHAIR, [zone, 0, 1], to + TURN, 0, [0, 0], 0])
    time.sleep(26)
    lines = [line for line in watched() if "DIFFERENT: Ben has object %d at" % ARMCHAIR in line]
    check("moved, Ben deaf: one line for Ben's place, none for Anna", len(lines) == 1 and "the host at [" in lines[0]
          and not any("Anna" in line and "DIFFERENT" in line for line in watched()), watched())
    tell("ready 2", 26)
    check("Ben anew: gone again", any("gone again: Ben has object %d" % ARMCHAIR in line for line in watched()),
          watched())
    buy(["funds", 128, 6], ["destroy", ARMCHAIR])
    time.sleep(20)
finally:
    watch.terminate()
print("--- the watch's lines")
print("\n".join(watched()))
# Ben also misses what the world makes while he does not follow: "Ben lacks ..." may come along, and goes again.
check("nothing about Anna, and all of it gone again", not any("Anna" in line for line in watched()[1:]) and
      sum(1 for line in watched() if "DIFFERENT" in line) == sum(1 for line in watched() if "gone again" in line), "")

recordings = sorted(glob.glob(os.path.join(mod_dir, "sims4friends_record-*.bin")), key=os.path.getmtime)
check("the host recorded by itself", bool(recordings))
if recordings:
    out = subprocess.run([sys.executable, "-B", os.path.join(HERE, "lookback.py"), recordings[-1], "--log", mod_log,
                          str(ARMCHAIR)], stdout=subprocess.PIPE, universal_newlines=True).stdout
    said = [line for line in out.splitlines() if str(ARMCHAIR) in line]
    print("--- looking back at the armchair (%s)" % os.path.basename(recordings[-1]))
    print("\n".join(line[:230] for line in out.splitlines()[:1] + said))
    check("looking back: made, moved and removed, with Anna's commands",
          any("made (definition %d)" % DEFINITION in line for line in said) and
          sum(1 for line in said if " place [" in line) >= 1 and any("removed" in line for line in said) and
          any("buy mode of Anna" in line for line in said), "")
if failed:
    sys.exit("WRONG: " + "; ".join(failed))
print("watching and looking back: all there")
