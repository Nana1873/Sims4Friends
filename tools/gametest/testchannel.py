# testchannel.py <sims4friends.json> get state | get objects [id ...] | get queues [sim id ...] | get sims | get hooks | get compare | do buy '<steps as JSON>' | do command '<text>'
#                                    | watch [seconds] [file] | listen <seconds> [command] [window] [message]
# Asks the running game through the launcher (mod/sims4friends_mod/testchannel.py). The launcher's test channel has
# to be on (its settings, or SIMS4FRIENDS_TEST_CHANNEL=1). Prints the answer as JSON; exit code 1 if it is an error.
# watch: at the host, compares every [seconds] (20) until it is stopped and prints one line with the time when host
# and players drift apart, when the clock stops or goes on and when the game's open questions change, also into [file]. What differs at the first comparison is the starting point (every game
# numbers what it makes itself); a difference counts when two comparisons in a row show it, since the question can
# overtake the stream. Only one tool can be signed in at a launcher: a second one cuts the watch off, it signs in
# again. listen: for <seconds> (at most 300) prints what the game does as it happens, one line each: commands (the
# host's own and the players'), windows and who gets them, messages sent (to all or to one player, with their
# operations); without kinds all three. Also a module: Channel.
import json, os, socket, sys, time
sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "mod"))
from sims4friends_mod import proto


class Channel(object):
    def __init__(self, config, timeout=20.0):
        port, token = proto.read_mod_config(config)
        self.sock = socket.create_connection(("127.0.0.1", port), timeout)
        self.sock.sendall(proto.json_frame(proto.KIND_TEST_HELLO, {"token": token}))
        self.reader, self.seq = proto.FrameReader(), 0

    def ask(self, **request):
        """One request -> the answer (a dict; with "error" if it was not done)."""
        self.seq += 1
        self.sock.sendall(proto.json_frame(proto.KIND_TEST, dict(request, id=self.seq)))
        while True:
            try:
                data = self.sock.recv(65536)
            except socket.timeout:
                sys.exit("test channel: no answer (is the game running with the mod?)")
            except OSError:
                data = b""
            if not data:
                sys.exit("test channel: the launcher hung up (was it started with SIMS4FRIENDS_TEST_CHANNEL=1?)")
            for kind, payload in self.reader.feed(data):
                if kind == proto.KIND_REJECT:
                    sys.exit("test channel: refused by the launcher (switch the test channel on in its settings, or start it with SIMS4FRIENDS_TEST_CHANNEL=1)")
                if kind == proto.KIND_TEST and proto.parse_json(payload, "Test").get("id") == self.seq:
                    return proto.parse_json(payload, "Test")

    def listen(self, seconds, kinds):
        """Has events sent for so long and yields them as they come."""
        answer = self.done(get="events", kinds=list(kinds), seconds=seconds)
        until = time.time() + answer["seconds"]
        self.sock.settimeout(1.0)
        while time.time() < until:
            try:
                data = self.sock.recv(65536)
            except socket.timeout:
                continue
            if not data:
                return
            for kind, payload in self.reader.feed(data):
                if kind == proto.KIND_TEST and "event" in proto.parse_json(payload, "Test"):
                    yield proto.parse_json(payload, "Test")

    def done(self, **request):
        """As ask, but an error ends the program."""
        answer = self.ask(**request)
        if "error" in answer:
            sys.exit("test channel: %s -> %s" % (json.dumps(request), answer["error"]))
        return answer


def findings(players):
    """A comparison's answer as {key: text}, one entry per difference; the key stays while the difference does."""
    out = {}
    for name, found in players.items():
        for obj_id, definition in found.get("only_host", ()):
            out[(name, "lacks", obj_id)] = "%s lacks object %d (definition %s)" % (name, obj_id, definition)
        for obj_id in found.get("only_player", ()):
            out[(name, "extra", obj_id)] = "%s has object %d, the host has not" % (name, obj_id)
        for obj_id, here, there in found.get("place", ()):
            out[(name, "place", obj_id)] = "%s has object %d at %s, the host at %s" % (name, obj_id, there, here)
        for sim_id, number in found.get("queue", ()):
            out[(name, "queue", sim_id, number)] = "%s still has entry %d in the queue of Sim %d, the host has not" % (
                name, number, sim_id)
        if "money" in found:
            out[(name, "money")] = "%s has money %s, the host %s" % (name, found["money"][1], found["money"][0])
        if "stream" in found:
            out[(name, "stream", json.dumps(found["stream"], sort_keys=True))] = "%s's stream: %s" % (name, found["stream"])
    return out


def states(players):
    """Who cannot be compared just now, and why: no drift."""
    return dict((name, "switch off" if found.get("off") else found["error"]) for name, found in players.items()
                if found.get("off") or "error" in found)


def watch(config, every, path):
    def say(text):
        line = "%s %s" % (time.strftime("%H:%M:%S"), text)
        print(line); sys.stdout.flush()
        if path:
            with open(path, "a", encoding="utf-8") as handle:
                handle.write(line + "\n")

    channel = start = before = None     # start: what differed at the first comparison; before: at the last one
    told, state, holding, zone = {}, None, None, None       # told: the differences reported and not gone yet
    while True:
        try:
            channel = channel or Channel(config)
            answer = channel.ask(get="compare")
        except SystemExit as exc:
            channel, answer = None, {"error": str(exc)}
        now = answer.get("error") or ", ".join("%s: %s" % item for item in sorted(states(answer["players"]).items()))
        if now != state:
            state = now
            say("not compared: %s" % now if "error" in answer else
                "compared with %s%s" % (", ".join(sorted(answer["players"])) or "nobody", now and " (%s)" % now))
        if "error" not in answer:
            if answer.get("zone") != zone:      # another world: every game made its own objects anew when loading
                if zone is not None:
                    say("another world (zone %s): what differs now is the new starting point" % answer.get("zone"))
                zone, start, before, told = answer.get("zone"), None, None, {}
            held = "the clock %s, open questions: %s" % ("runs" if answer.get("clock") else "STANDS", ", ".join(
                "no. %s (%s) for %s" % (number, kind, "/".join(players))
                for number, kind, players in answer.get("windows", ())) or "none")
            if held != holding:
                holding = held
                say(held)
            found = findings(answer["players"])
            if start is None and answer["players"]:
                start = found
                say("starting point: %d differences" % len(found))
                for key in sorted(found, key=str):
                    say("  at the start: %s" % found[key])
            elif start is not None:
                for key in sorted(found, key=str):
                    if key in before and key not in told and key not in start:
                        told[key] = found[key]
                        place = ""
                        if key[1] == "lacks":       # where the host has it, to find it in the game
                            there = channel.ask(get="objects", ids=[key[2]]).get("objects")
                            place = " | at the host: %s" % (there[0][2] if there else "not standing free")
                        say("DIFFERENT: %s%s" % (found[key], place))
                waiting = set(name for name in states(answer["players"]))
                for key in sorted(told, key=str):
                    if key not in found and key not in before and key[0] not in waiting:
                        say("gone again: %s" % told.pop(key))
            before = found
        time.sleep(every)


if __name__ == "__main__":
    if sys.argv[2:3] == ["watch"]:
        try:
            watch(sys.argv[1], float(sys.argv[3]) if sys.argv[3:] else 20.0, sys.argv[4] if sys.argv[4:] else None)
        except KeyboardInterrupt:
            sys.exit(0)
    if sys.argv[2:3] == ["listen"] and sys.argv[3:]:
        for event in Channel(sys.argv[1]).listen(float(sys.argv[3]), sys.argv[4:] or ("command", "window", "message")):
            print(time.strftime("%H:%M:%S"), event.pop("event"), json.dumps(event, sort_keys=True)); sys.stdout.flush()
        sys.exit(0)
    if len(sys.argv) < 4 or sys.argv[2] not in ("get", "do"):
        sys.exit("usage: testchannel.py <sims4friends.json> get state | get objects [id ...] | get queues [sim id ...] | get sims | get hooks | get compare | do buy '<steps as JSON>' | do command '<text>' | watch [seconds] [file]")
    request = {sys.argv[2]: sys.argv[3]}
    if sys.argv[2:4] == ["do", "command"]:
        request["text"] = sys.argv[4]
    elif sys.argv[2] == "do":
        request["steps"] = json.loads(sys.argv[4])
    elif sys.argv[4:]:
        request["ids"] = [int(i) for i in sys.argv[4:]]
    answer = Channel(sys.argv[1]).ask(**request)
    print(json.dumps(answer))
    sys.exit(1 if "error" in answer else 0)
