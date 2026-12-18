# channel_buy_test.py <sims4friends.json> <zone> <x,y,z> <x,y,z>: through the test channel an armchair is bought at
# the first spot, moved to the second and sold; after each step the game is asked where it stands and how much money
# there is. Exit code 1 if something differs.
import sys
from testchannel import Channel

ARMCHAIR, DEFINITION, PRICE, BACK = 37180694367043999, 443087, 160, 128
TURN = [0.0, -0.382683, 0.0, 0.92388]
channel = Channel(sys.argv[1])
surface = [int(sys.argv[2]), 0, 1]
at, to = ([float(v) for v in spot.split(",")] for spot in sys.argv[3:5])
failed = []


def check(what, found, expected):
    print("%s: %s" % (what, found))
    if found != expected:
        failed.append(what)
        print("   EXPECTED: %s" % (expected,))


def spot():
    """Where the armchair stands (x, y, z rounded), None if it is not in the world."""
    things = channel.done(get="objects", ids=[ARMCHAIR])["objects"]
    return [round(v, 2) for v in things[0][2]] if things else None


def money():
    return channel.done(get="state")["money"]


def buy(*steps):
    print("   " + channel.done(do="buy", steps=list(steps))["done"])


before = money()
check("before: the armchair", spot(), None)
buy(["create", ARMCHAIR, DEFINITION, 0, 1, 0], ["place", ARMCHAIR, surface, at + TURN, 0, [0, 0], 0],
    ["funds", -PRICE, 5])
check("bought: the armchair", spot(), [round(v, 2) for v in at])
check("bought: money", money(), before - PRICE)
buy(["move", ARMCHAIR, surface, to + TURN, 0, [0, 0], 0])
check("moved: the armchair", spot(), [round(v, 2) for v in to])
check("moved: money", money(), before - PRICE)
buy(["funds", BACK, 6], ["destroy", ARMCHAIR])
check("sold: the armchair", spot(), None)
check("sold: money", money(), before - PRICE + BACK)
if failed:
    sys.exit("test channel: differs: %s" % ", ".join(failed))
print("buying and moving through the test channel: all there")
