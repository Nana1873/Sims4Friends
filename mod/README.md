# Sims4Friends – script mod (`sims4friends_mod`)

Python 3.7 package that runs in the game and talks to the launcher (`sims4friends.exe`) over `127.0.0.1`. The launcher
packs the folder `sims4friends_mod` into `Mods/Sims4Friends/sims4friends.ts4script`.

It is tested against a rebuilt game interface (`tests/fakegame.py`). What is still unchecked in the real game is in
`docs/OPEN.md`. Assumptions about the game are marked `ASSUMED` in `sims4friends_mod/gamehooks.py`.

The log of the mod is English; what players see in the game (notices, answers in the cheat console) is in the language
the launcher writes into `sims4friends.json` (`"language": "en"` or `"de"`, read again on every connection; German texts
in `sims4friends_mod/lang_de.py`).

## What is synchronised

- **The host simulates alone.** Everything its game sends to its own interface (objects, Sims, animations, routes, time,
  dialogs, notifications) goes in the same order to every player that has reported "ready" and is fed into the local
  game there.
- **Players:** As soon as the world is loaded, the player's own game is paused and muted. Inputs (clicks on
  Sims/objects, menu choices, speed, dialog answers, travel) go to the host as a command and are carried out there for
  this player's Sim. Pie menus go back only to the player who clicked.
- **Windows:** Questions, calls, notifications and panels (inventory, family tree, travel map …) open for the player who
  controls the Sim concerned, and only that player can answer. If nobody or several players have selected it, the one
  who last gave it an order counts; without an order the host gets the question. This also applies to job windows:
  promotion, choice of career branch, report and medal after a job event. Open questions wait for their player; the host
  gets them when the player no longer belongs to the session.
- **Inventories:** Every player opens, drags, drops and sells for themselves, also at the same time. What somebody is
  dragging cannot be picked up by anybody else. The question about selling goes to the one who sells. If a player
  disappears while dragging, the object stays where it was.
- **Every player controls a Sim of the host's household.** The host assigns the Sims; a click on another portrait
  switches to a free Sim. If there are more players than Sims, they are shared (hint in the game).
- **Clock:** belongs to the host. Anybody may change speed and pause; pauses caused by a player's open menus are dropped
  so that not everybody stands still.
- **Joining:** Everybody loads the same save. If the lobby is locked, the host's mod keeps the game paused while the
  launcher still expects players who are not in the world (`Session.expected`), and tells the host player whom it is
  waiting for (“Game paused: waiting for …”, only when the list changes). Once everybody
  is there it lifts its own pause; a pause the host player has set stays. Without a locked lobby there is no pause. To
  play on without the missing ones: `sims4friends.go` (holds until a world is next loaded, even if the connection to the
  launcher breaks in between). Save identifier and lot are compared; if they do not match, the player is refused and
  both sides get a message. While somebody is still being waited for, inputs of the players who are already ready are
  not carried out (hint at the player), so that nobody misses anything. If the host player does something during this
  pause, everybody who becomes ready after that gets a warning.
- **In the middle of the game:** If a player leaves the world or comes back, the launcher decides (through
  `Session.expected`) whether the host waits again. The mod itself no longer pauses for this.
- **State to the launcher** (`ModState`): whether a world is loaded, the name of the loaded save and the packs the
  running game has (`EP01`, `GP03` …; "unknown" if the game does not tell), and script mods the game could not load
  (`scripts.py`). Sent after signing in (as soon as the
  launcher's session has been taken over, after one second at the latest), on loading and leaving a world and when
  something changes (checked every 5 seconds).
- **Travelling together:** The host's game travels, and so does that of every player who is ready. At the destination
  each player gets a copy of the host's world behind the loading screen. See `docs/ARCHITECTURE.md`, "Travel".
- **Buy mode (furniture and objects):** What a player buys, moves or sells goes to the host as `sims4friends.buy` and is
  carried out there. New, not yet checked with real players; the limits are in `docs/OPEN.md`.
- **The host leaves the world** (main menu, quitting the game): All players get a message; their game runs on locally
  until the host has loaded a save again. If only the connection of the host's mod to its launcher fails, the launcher
  has to report it (not part of the mod).
- **Chat** (`sims4friends.say`) and ping (`sims4friends.ping`) between the mods.

## What is not synchronised

- **No reloading in the middle of the game by the mod.** The host waits, paused, until a latecomer is in the world, but
  the latecomer's world is the state of its save: if the host has already played before that, the latecomer only gets
  the changes from joining onwards (the mod reports this to both sides). Remedy: the host saves, the launcher offers the
  new state, the players load again.
- **Build mode (walls, floors), Create a Sim, saving and game options** are blocked for players (host only). Blocking
  goes by command names (`sims4friends_mod/rules.py`): all known ways into Create a Sim (also "Change appearance", plan
  outfits, tattoos) and all commands that toggle a game option, plus `testingcheats`. Whatever the game sends under a
  new name after a patch is not blocked automatically.
- **Looking at the household inventory and placing from it:** not yet possible for players.
- Other inputs the game does not send as a text command (except dropping objects and buy mode, see above).
- If a data packet is lost, this is detected and reported but not repaired. The same applies if a player's mod loses the
  connection to the launcher or its game is restarted: it starts over at the host, and both sides get the message that
  its world differs.
- Own camera, own interface: notifications "for the active Sim" partly refer to the host's Sim.

## Reading the log

`Mods/Sims4Friends/sims4friends_mod.log` (about 8 MB at most, one older file `sims4friends_mod.log.1`). Lines: time,
`[INFO|WARN|ERROR]`, text. Important entries:

- `Sims4Friends mod … starts` / `Hooks set` – the mod was loaded.
- `The game does not fit this Sims4Friends version …` – expected names are missing after a game patch; nothing was
  changed.
- `Link: …` – connection to the launcher (port and token are in `sims4friends.json`).
- `Role: idle -> host/client`, `World ready`, `Host: … is ready`.
- `gap in the data stream`, `data stream broken` – from here on a player is no longer in sync.
- `Hook '…': internal error` – error in the mod; the game goes on. After 200 errors the part concerned
  switches itself off.

- `N game commands found (new …, functions …, frozen …, thawed …)` – N is the number of all commands of the game known so far. Appears when a role is
  taken over and every time a world is loaded.
- `State to the launcher: …` – what the mod reports to the launcher (world, save, packs).
- `Recording started: …` / `Recording ended …` – see below.

In the game (cheat console, Ctrl+Shift+C): `sims4friends.status`, `sims4friends.say <text>`, `sims4friends.ping`,
`sims4friends.go`, `sims4friends.record on|off`, `sims4friends.window [player]` (test: opens a question and a notification for
this player's Sim), `sims4friends.items [player]` (test: writes the inventory and a finished drop command to the log).

## Recording and replaying (testing with only one game)

**Recording (at the host):** Start the launcher as host (players are not needed), load the save, `sims4friends.record on`
in the cheat console, play, `sims4friends.record off`. The mod writes everything that would go to players, with
timestamps, to `Mods/Sims4Friends/sims4friends_record-<date>-<time>.bin`; every loaded world gets a file of its own, older
ones are kept. After a trip the recording goes on by itself in the new world. Answers meant for one particular player
only (e.g. that player's pie menu) are missing from it. The recording ends by itself when the session ends, the file
reaches 512 MB or cannot be written. When it is off, it costs nothing.

**Replaying:** Start the game with the mod but **without** the launcher; instead
`python mod/tools/replay_host.py --config <Mods>/Sims4Friends/sims4friends.json --record sims4friends_record-<time>.bin` (or
`--port <port> --token <token>` instead of `--config`; also `--speed 2` for double speed and `--log file.txt`). The tool
plays a player's launcher including the host: the mod gets the player role, and as soon as the same save is loaded, the
recording is played back with its timing. A different save or a different lot is refused as by a real host; with
`--any-save` it is replayed anyway. Everything the mod sends back (commands, control, chat, state) is logged. Ordinary
Python 3, no further packages.

File format of the recording (details at the top of `sims4friends_mod/record.py`): 8 bytes of signature `S4TREC\r\n`, then
entries `[u32 length][u8 kind][content]` as in the launcher protocol. Kind 1 = header data (JSON: format, mod version,
start time, the host's save), kind 2 = a packet: `[u32 milliseconds since the start]` and then the same format as in the
data stream to players (channel 1). Every entry is written in one piece; if the game crashes in the middle of an entry,
the tool reads everything before it and reports the cut-off end.

## Emergency switch

Create an empty file **`sims4friends.off`** next to `sims4friends.ts4script` (that is, `Mods/Sims4Friends/sims4friends.off`) and
restart the game: The mod then sets not a single hook, registers no commands and does not connect. The log says
`the mod is switched off`. Without a running launcher or without a session (role "idle") the mod does
not interfere with the game either.

## Packaging (for the launcher build)

- All files from `sims4friends_mod/` belong in the archive, **including `_autoload.pyc`**, but no `__pycache__`.
- The game only imports entries from archives that end in `.pyc`/`.pyo`. `_autoload.pyc` is an empty module as Python
  3.7 bytecode (made by `tools/make_autoload_stub.py`, without Python 3.7); importing it pulls in the package
  `sims4friends_mod`, whose `.py` files Python loads directly from the archive.

## Tests

```
cd mod
"$LOCALAPPDATA/Programs/Python/Python37/python.exe" -I -B -m unittest discover -s tests   # Python 3.7, as in the game
```

(`python -I -B -m unittest` from `mod/` works as well; both calls load the same tests.)

Checks: Python 3.7 syntax of all files, protocol bytes as in `crates/sims4friends-proto`, the launcher connection against
a rebuilt launcher, the role logic against the rebuilt game (host with three players, pause through `expected`,
`ModState`, recording) and `tools/replay_host.py` against the real mod in the rebuilt game.
