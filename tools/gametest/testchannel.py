# testchannel.py <sims4friends.json> get state | get objects [id ...] | get compare | do buy '<steps as JSON>'
# Asks the running game through the launcher (mod/sims4friends_mod/testchannel.py). The launcher has to run with
# SIMS4FRIENDS_TEST_CHANNEL=1. Prints the answer as JSON; exit code 1 if it is an error. Also a module: Channel.
import json, os, socket, sys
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

    def done(self, **request):
        """As ask, but an error ends the program."""
        answer = self.ask(**request)
        if "error" in answer:
            sys.exit("test channel: %s -> %s" % (json.dumps(request), answer["error"]))
        return answer


if __name__ == "__main__":
    if len(sys.argv) < 4 or sys.argv[2] not in ("get", "do"):
        sys.exit("usage: testchannel.py <sims4friends.json> get state | get objects [id ...] | get compare | do buy '<steps as JSON>'")
    request = {sys.argv[2]: sys.argv[3]}
    if sys.argv[2] == "do":
        request["steps"] = json.loads(sys.argv[4])
    elif sys.argv[4:]:
        request["ids"] = [int(i) for i in sys.argv[4:]]
    answer = Channel(sys.argv[1]).ask(**request)
    print(json.dumps(answer))
    sys.exit(1 if "error" in answer else 0)
