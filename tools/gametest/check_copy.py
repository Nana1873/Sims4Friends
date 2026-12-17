# check_copy.py <copy.bin> <mod log>: does the copy of the world hold the panels of every Sim of the household as the
# host had them? Compares the messages with the last "Panels of Sim" lines of the log. Exit code 1 if not.
import ast, re, struct, sys
sys.path.insert(0, "mod"); sys.dont_write_bytecode = True
from sims4friends_mod import pbwire as p

INVENTORY, BUFFS, MOOD, TRAITS, RELATIONSHIPS = 172, 133, 136, 88, 121
BY_FIELD = {RELATIONSHIPS: 3, MOOD: 3, 137: 1, 138: 1, 283: 1}     # where a message names its Sim (else the entry does)
NAMES = {MOOD: "mood", TRAITS: "traits", RELATIONSHIPS: "relationships", 137: "aspirations", 138: "goals", 283: "milestones"}

def body(op):      # an operation's data, field -> last value
    data = [v for n, _w, v, _s, _e in p.fields(op) if n == 2][-1]
    return {n: v for n, _w, v, _s, _e in p.fields(data)}
def count(packed): return sum(1 for b in bytes(packed) if b < 128)

want = {}
for line in open(sys.argv[2], encoding="utf-8", errors="replace"):
    m = re.search(r"Panels of Sim (\d+): things (\[.*?\]), mood (\d+), (\d+) traits", line)
    if m: want[int(m.group(1))] = dict(things=set(ast.literal_eval(m.group(2))), mood=int(m.group(3)), traits=int(m.group(4)))
data = open(sys.argv[1], "rb").read(); i = 0; caps = []
while i < len(data):
    n = struct.unpack("<I", data[i:i + 4])[0]; caps.append(data[i + 4:i + 4 + n]); i += 4 + n
kinds = [[p.operation_type(o) for o, _e in p.view_update_operations(b)] for b in caps]
first = next(k for k, types in enumerate(kinds) if types.count(41) > 100)
last = next(k for k, types in enumerate(kinds) if k >= first and 71 in types)     # the money comes last in a copy
got = {sim: dict(things=set(), seen=set(), mood=None, traits=None) for sim in want}
for b in caps[first:last + 1]:
    for op, entry in p.view_update_operations(b):
        kind = p.operation_type(op)
        if kind not in NAMES and kind != INVENTORY: continue
        d = body(op)
        if kind == INVENTORY:
            if d.get(1) == 0 and d.get(2) in got: got[d[2]]["things"].add(d[3])     # 0: add; 2: whose; 3: what
            continue
        sim = d.get(BY_FIELD[kind]) if kind in BY_FIELD else p.entry_object_id(entry)
        if sim not in got: continue
        got[sim]["seen"].add(kind)
        if kind == MOOD: got[sim]["mood"] = d.get(4)
        if kind == TRAITS: got[sim]["traits"] = count(d.get(1, b""))
ok = bool(want)
for sim, w in sorted(want.items()):
    g = got[sim]; wrong = ["%s: host %s, sent %s" % (k, w[k], g[k]) for k in ("things", "mood", "traits") if w[k] != g[k]]
    wrong += ["no " + NAMES[k] for k in NAMES if k not in g["seen"]]
    print("Sim %d: %s" % (sim, "; ".join(wrong) or "as at the host (%d things, mood %d, %d traits)" % (len(w["things"]), w["mood"], w["traits"])))
    ok = ok and not wrong
if not want: print("no “Panels of Sim” lines in the log")
sys.exit(0 if ok else 1)
