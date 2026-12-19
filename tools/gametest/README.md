# Game tests

Tests in the real game that can be repeated after a game update. Only one game runs on a PC, so a script plays the other
side: two simulated players for the host, a simulated host for the player. The rules in `CLAUDE.md` apply (consent of the
PC's owner, a test copy only, do not save, clean up).

Texts in “…” are log lines of the mod and the launcher. The scripts run the launcher in English (`SIMS4FRIENDS_LANG=en`).

## Preparation

1. Copy `tools/gametest/local.example.env` to `local.env` and fill it in (stays outside the repository).
2. `cargo build --release -p sims4friends`, exe to `dist/`, then `dist/sims4friends.exe doctor --fix --yes`.
3. For the player test a recording of the host on the home lot (`sims4friends.record on`), its path in `RECORD`.
4. Screen 2560×1440 (pictures in `rec.py` and `shot.ps1`, clicks in `buy_player_test.sh` and `menu_test.sh`).

Commands instead of clicks wherever possible (`common.sh`): `cheat "clock.pause"`, `cheat "sims.set_active <sim id>"`;
panels open with a key (`I key i` inventory, `g` aspiration, `l` skills, `j` career, `r` relationships, `o` needs).
`quit_game` closes the window; in a world the game then asks whether to save, so it is ended instead.

## Travel with a copy of the world

```
bash tools/gametest/host_test.sh
bash tools/gametest/player_test.sh
```

- `host_test.sh`: First it changes `PLAYER_SIM` at the host (empty inventory, happy, aspiration one step on), which the
  player's own game does not know. The host keeps its Sim, sends the travelling player the copy and waits for both. Writes
  `copy.bin` (what the player got) and `host.png`. `check_copy.py` then compares the copy with the “Panels of Sim” lines of
  the host's log; exit code 1 if a panel is missing or differs.
- `player_test.sh`: The game as player travels along; the loading screen waits for the copy from `copy.bin`. Afterwards
  compare `player.png` with `host.png`: the same Sims, outfits, money, and what was changed before the travel. The
  pictures under `player/` show whether it flickers.
- Variants: `DELAY=30` (host arrives later, the loading screen stays until then), `NOCOPY=1` (after 120 s it goes on
  without), `ONLYDEL=1` (deletions only: the lot must be empty).

## Windows of the host do not stop the world

```
bash tools/gametest/window_test.sh
```

- The host opens the Esc menu with two simulated players. Expected: “pause by a window of the host skipped” in the log, the data
  stream to the players goes on, the clock in `window-1.png` and `window-2.png` runs.
- By hand in addition: click your own Sim (the log shows “Host: own menu after … ms”) and choose "Change
  outfit …"; the Sims carry on.

Afterwards quit the game without saving and clean up as described in `CLAUDE.md`.

## Loading anew when somebody quits their game

```
bash tools/gametest/reload_test.sh
```

- The game as host alone. The host quits its game in the middle of the round (without saving). Expected in the launcher's
  log: “The host left the round. Loading anew …”, then the end of the round; after
  `start` the game starts once more through Steam, the household loads by itself (`reload-2.png`).

## Somebody quits, questions wait

```
bash tools/gametest/quit_test.sh
bash tools/gametest/stock_test.sh
```

- `quit_test.sh`: The game as host, two simulated players in a locked lobby (`fakehost.py` plays their launcher:
  `session`, `unready`, `ready`). A window goes to Anna; while she is away it waits (“window no. … waits for Anna”) and
  comes back to her (“again to Anna”); when she leaves the session the host player gets it (“taken over”) and nobody
  waits for her. Then she is expected again: “Game paused: waiting for Anna”, then lifted.
- `stock_test.sh`: Ben puts a sofa into the household inventory, then everybody travels; Anna reports an old list
  (`stockids`). Expected: “household inventory of Anna differs”, “1 in, 1 out” and the `stock` message to her
  (`fh.log`: “<- 1 stock in [...] gone [111]”).

## Main menu in the middle of the round

```
bash tools/gametest/menu_test.sh
```

The game as host alone through the real launcher. A travel typed in the cheat console must not make everybody load
anew; going back to the main menu without saving must (“The host left the round. Loading anew”), and quitting the game
from there ends the round. The way to the main menu is clicked, for 2560x1440 with the game in German.

## Mods that did not load

By hand, in the main menu, without a save: put a `.ts4script` with a module that fails on purpose into the Mods folder
(`.pyc` from Python 3.7), start the launcher as host with `--no-save`, then the game through Steam. `drive.py` needs the
full path of the exe. Expected about a minute later in the mod's log: “Script mods: … archives with … modules” (the number
of all installed `.ts4script`, ours too) and “Script mod …: … modules did not load” for the broken one only. In the main
menu the game quits by closing its window (`CloseMainWindow`). Take the test mod out again.

## Test channel

```
bash tools/gametest/channel_test.sh
```

- The game as host alone; the launcher stays and runs with `SIMS4FRIENDS_TEST_CHANNEL=1`. `channel_buy_test.py` buys an
  armchair through the test channel, moves it and sells it (the steps of `sims4friends.buy`) and asks the game after
  each step where it stands and how much money there is. Exit code 1 if something differs.
- By hand, while such a launcher runs: `python -B tools/gametest/testchannel.py
  "<Mods>/Sims4Friends/sims4friends.json" get state`, `get objects [id ...]`, `get queues [sim id ...]` (what each Sim
  runs and has queued), `get sims` (who is there, also hidden; situations), `get hooks` (which hooks are set, which
  were missing, how often each failed), `get compare`,
  `do buy '<steps as JSON>'`, `do command '<text>'` (a cheat without the keyboard). Reading works in every session;
  `do` only while nobody else is in it or the others are `fakehost.py … tables` (`ARCHITECTURE.md`, “Test channel”).
- `… listen <seconds> [command] [window] [message]` prints for that long what the game does as it happens: every
  command, every window and who gets it, every message sent and whether it went to all or to one player.
- `get compare` at the host of a round names per player what differs: `only_host` (id, definition), `only_player`,
  `place` (id, the host's, the player's), `money`, `queue` (Sim, entry the player still has), `stream`; `off` for a player whose launcher runs without the switch.
  Ask twice if something was just moving.
- `bash tools/gametest/compare_test.sh`: the game as host with the two simulated players, which keep a real player's
  table (`fakehost.py … tables`: started with the host's world, then fed by the stream; a tool may sign in beside
  them). Anna buys an armchair, moves and sells it; Ben stops following (`deaf 2`), later does not answer
  (`silent 2`). Expected: no difference after `ready` and after the purchase, Ben's wrong place, then his armchair
  too many and 128 of money (with what the world made meanwhile as `only_host`), then “no answer”; and no
  difference in 150 s of idling (`IDLE=<seconds>`). `compare-cap.bin` keeps what Anna got, for looking up a difference.
  This runs the host's half only.
- `python -B tools/gametest/testchannel.py "<Mods>/Sims4Friends/sims4friends.json" watch [seconds] [file]` at the
  host of a round: compares every 20 s and prints one line with the time when the sides drift apart (“DIFFERENT: …”,
  later “gone again: …”), also into the file, and one when the clock stops or goes on or the game's open questions
  change. What differs at the first comparison is the starting point; a
  difference counts when two comparisons in a row show it. Who loads or has the switch off is named once, not as a
  difference. Only one tool fits at a launcher: asking something else beside it cuts the watch off, it signs in again.
- `<Python 3.7> -I -B tools/gametest/messages.py <game folder>`: the game's messages that might be a window and
  that the mod does not sort (they go to everybody). To run after a game update and when a window opened at
  everybody; what it prints is still to be looked at.
- `python -B tools/gametest/lookback.py <recording> [--log <mod log>] [--from HH:MM:SS] [--to HH:MM:SS] [--moves]
  [id ...]`: what the host's stream said and when. A host with the switch on records by itself from the first ready
  player on (`sims4friends_record-*.bin` in the mod folder, readable while the game runs), a player what is played
  into its client and the commands its own game sent (“own command: …”). With the ids from a line of
  the watch it lists everything the players were sent about those objects; `--log` adds the host's lines about
  commands, to see from whom a change came.
- A round played again for the game as player (`mod/tools/replay_host.py`): take the PLAYER's recording. Only it
  holds what the host sent to that player alone; its own commands are in it too.
- `bash tools/gametest/clock_test.sh`: the host alone pauses with the P key and goes on; the test channel has to say
  each time whether the clock runs.
- `bash tools/gametest/watch_test.sh`: watch and looking back in the game, with the players of `fakehost.py`.
  Expected: “watching and looking back: all there”.
- `bash tools/gametest/compare_player_test.sh`: the player's half. The game as player with the switch on;
  `compare_player.py` replays the host from `buy.bin`, asks the player's mod what its client has before the first
  batch, keeps a table of its own of what it sends and asks like a host every 15 s and at the end. Expected in
  `cp.log`: every “look … same”, “State at the player … as sent”, “comparison at the player: all there”. Shows that
  the player's table starts from its real world and follows what is played into its client; not whether the client
  drew it.

## Buy mode

```
bash tools/gametest/buy_test.sh
bash tools/gametest/buy_player_test.sh
```

- `buy_test.sh`: The host gets from a simulated player what that player's buy mode sends (`sims4friends.buy`): buy, move and
  sell an armchair. Expected in the log: “buy mode of Anna: …” with “created”, “moved”, “removed”; in `buy-1.png` to `buy-3.png` the armchair and the money −160 / +128. For `buy.bin` then by
  hand: `sims4friends.record on`, F2, buy an armchair with the eyedropper (E) and move it, F1; put the new
  `sims4friends_record-*.bin` from the mod folder into the work folder as `buy.bin`.
- `buy_player_test.sh`: The game as player, `buy_answer.py` replays `buy.bin` and answers a purchase with the host's create
  under the same number. Then by itself: F2, buy an armchair with the eyedropper (E), move it, sell another one (screen
  positions for the test copy at 2560×1440). Checks “buy mode to the host: create …, place …, funds -160”, “move …” and
  “funds …, destroy …”; pictures `buy-bought.png` to `buy-sold.png`, exit code 1 if something is missing.
- In the world of a round the mod's log has every call of buy mode as “Trace: …”; after a game update this shows whether
  the game still takes the same ways.
- `sims4friends.gamelog on` writes the game's own warnings and errors to the log as “Game warn/error [group]: …” (the
  shipped game drops them otherwise); `off` names how often each one came.
- `input.ps1` sends to the game only: if the game is not in front, it brings it there, but only if nobody has used mouse or
  keyboard for a minute; otherwise it stops.
