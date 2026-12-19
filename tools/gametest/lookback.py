# lookback.py <recording> [--log <mod log>] [--from HH:MM:SS] [--to HH:MM:SS] [--moves] [id ...]
# Looking back: what the host's stream said, and when. Reads a recording (sims4friends_record-*.bin in the mod
# folder; a host with the test channel on makes one by itself, and it can be read while the game still writes it).
# Without ids: every object made and removed and every change of the money (--moves: also every new place).
# With ids: everything about these objects, also the operations nobody reads yet (as "op <number>").
# --log: the host's lines about commands and buy modes of the players and its own, in between, to see from whom a
# change came; with ids only the lines that name one of them.
# What the host sent to one player alone is marked "(to player <number> alone)". A player's recording also has the
# commands its own game sent ("own command: ..."), without the routine ones of the mouse.
# Times are the host PC's clock, as in its log and in the lines of "testchannel.py watch".
import datetime, re, sys
sys.dont_write_bytecode = True
sys.path.insert(0, __file__.replace("\\", "/").rsplit("/", 3)[0] + "/mod")
from sims4friends_mod import gamehooks, pbwire, record, testchannel

READ = {pbwire.OBJECT_CREATE: "made", pbwire.OBJECT_DELETE: "removed", pbwire.SET_LOCATION: "place",
        pbwire.SET_MONEY: "money"}


def lines(recording, ids, moves):
    """(time, text) of what the recording says, in its order."""
    started = datetime.datetime.strptime(recording.meta["started"], "%Y-%m-%d %H:%M:%S")
    shared = [(millis, None, records) for millis, _seq, records in recording.batches]
    for millis, player, records in shared + recording.alone:
        when = started + datetime.timedelta(milliseconds=millis)
        for msg_id, data in records:
            if msg_id == gamehooks.ids().view_update:
                for text in update(data, ids, moves):
                    yield when, text if player is None else "%s (to player %d alone)" % (text, player)
    for millis, text in recording.commands:
        if not ids or any(str(i) in text for i in ids):
            yield started + datetime.timedelta(milliseconds=millis), "own command: %s" % text


def update(data, ids, moves):
    """What one ViewUpdate says, as texts."""
    for kind, obj_id, value in testchannel.changes(data):
        if kind == pbwire.SET_MONEY:
            if not ids:
                yield "money %s (household %s)" % (value, obj_id)
        elif obj_id in ids if ids else (moves or kind != pbwire.SET_LOCATION):
            yield "object %d %s%s" % (obj_id, READ[kind], {
                pbwire.OBJECT_CREATE: lambda: " (definition %s) at %s" % value,
                pbwire.SET_LOCATION: lambda: " %s" % (value or "on or in something",),
            }.get(kind, lambda: "")())
    if ids:
        for op, entry in pbwire.view_update_operations(data):
            target = pbwire.entry_target(entry)
            if target[1] in ids and (target[0] != pbwire.MGR_OBJECT or pbwire.operation_type(op) not in READ):
                yield "object %d op %d (manager %s, %d bytes)" % (
                    target[1], pbwire.operation_type(op), target[0], len(bytes(op)))


def commands(path):
    """(time, text) of the log's lines about commands: from whom a change came."""
    pattern = re.compile(r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d) \[\w+\] (Host: (?:own command|command|buy mode) .*)")
    with open(path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            match = pattern.match(line)
            if match:
                yield datetime.datetime.strptime(match.group(1), "%Y-%m-%d %H:%M:%S"), match.group(2).rstrip()[:200]


def clock(text, day):
    return datetime.datetime.combine(day, datetime.datetime.strptime(text, "%H:%M:%S").time())


if __name__ == "__main__":
    args, options, ids = sys.argv[1:], {}, set()
    while args[1:]:
        word = args.pop(1)
        if word == "--moves":
            options[word] = True
        elif word in ("--log", "--from", "--to"):
            options[word] = args.pop(1)
        else:
            ids.add(int(word))
    if not args:
        sys.exit("usage: lookback.py <recording> [--log <mod log>] [--from HH:MM:SS] [--to HH:MM:SS] [--moves] [id ...]")
    recording = record.read(args[0])
    found = list(lines(recording, ids, "--moves" in options))
    first = datetime.datetime.strptime(recording.meta["started"], "%Y-%m-%d %H:%M:%S")
    last = first + datetime.timedelta(milliseconds=max(
        [0] + [item[0] for item in recording.batches[-1:] + recording.commands[-1:]]))
    since = clock(options["--from"], first.date()) if "--from" in options else first
    until = clock(options["--to"], first.date()) if "--to" in options else last + datetime.timedelta(seconds=1)
    if "--log" in options:
        found += [item for item in commands(options["--log"]) if not ids or any(str(i) in item[1] for i in ids)]
    print("recording %s to %s, %d batches%s" % (first.strftime("%H:%M:%S"), last.strftime("%H:%M:%S"),
                                                 len(recording.batches), ", cut off at the end" if recording.truncated else ""))
    for when, text in sorted((item for item in found if since <= item[0] <= until), key=lambda item: item[0]):
        print(when.strftime("%H:%M:%S"), text)
