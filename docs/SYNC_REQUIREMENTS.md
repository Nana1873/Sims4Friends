# Goals of the synchronisation

What Sims4Friends should be able to do, and in which order. The current state is in `OPEN.md`, the structure in
`ARCHITECTURE.md`.

## Principles

- A stable core comes before many features. Live mode comes before build mode.
- Game files and patches are never transferred between players; everybody gets them through their own account. Copy
  protection and the normal way of starting the game are not bypassed.
- Playing with mods is the normal case. The measure is the host's set of mods, not "no mods".

## Requirements

| # | Requirement |
|---|---|
| 1 | **Travel:** Anybody may start it, the host carries it out, everybody loads into the new lot together. Time stands still there until everybody has loaded. |
| 2 | **Pause/speed:** Anybody may change it; the host sets it and hands the state out to everybody. |
| 3 | **Autonomy** (animals, NPCs, idle Sims) runs on the host only. The players' games only show what the host reports. The host's free will setting applies. |
| 4 | **Building:** Changes by players go to the host as an order and are shown only after its confirmation. |
| 5 | **Inventory, dragging and dropping:** as a complete sequence per player (start, target, cancel) through the host, assigned to the right player. |
| 6 | **Self-healing:** "synchronise again" for an object, a Sim or the whole lot, which anybody can trigger; plus detection of Sims and animals that hang in the same action for too long. |
| 7 | **Packs:** compare them on joining like the game version; play with those that everybody has. |
| 8 | **Saving** by the host only. |
| 9 | **Windows and menus** open for the player who controls the Sim concerned, not for the host and not for everybody. |
| 10 | **No hangs:** Interactions and menus arrive without delays of seconds. |

**Start:** The host loads, the game stays paused. Every mod reports "ready" with the identifiers of save and lot. Time only
runs once everybody expected is ready; the host can start without the missing ones by command.

**Failures that must not occur:** A moved piece of furniture can no longer be reached by others. An object is visible to the
host only but blocks the space for the others. Animals do not eat or repeat the same action.

## Order

1. Live mode: windows and menus, inventories, travel, no hangs.
2. Build mode stage A, furniture and objects: buy, place, move, rotate, sell, plus the household inventory.
3. Comparing mods in the lobby (see below).
4. Build mode stage B, architecture: walls, floors, wallpaper, foundation, roofs, terrain.

Mostly follows from "the host simulates", but each needs its own windows and questions at the right player: needs, cheats,
careers and school, calendar and scrapbook, events and holidays, social events, adoption and newborns, rewards store, skill
and perk points, lifestyles, wants and fears, Social Bunny and Trendi, neighbourhood action plans, small businesses.

Later, feasibility open: chat in the game, managing Create a Sim and worlds (locally, the
result goes to the host), living and travelling apart (the game simulates only one lot).

## Comparing mods in the lobby

- The lobby shows the state of the mods for each player: the same, something missing, something different, has extra mods.
- The launcher fetches missing and different files from the host (as `--sync-mods` does today), as the normal way instead of
  an extra.
- A player's extra mods are only moved aside for the session and put back by themselves afterwards. Never delete; show
  beforehand what is moved aside, and let the player deselect it.
- Settings, logs and caches of mods do not count as a difference and are not overwritten.

## Ideas, all unchecked

- **Matching the game version downwards too:** Steam can load older versions of a game you own as a depot. The launcher could
  derive the right command from the host's version. No such way is known for the EA App.
- **Checksums of the game files** in addition to the version number, to detect half-finished updates. Only the checksums are
  transferred.
- **Steam as a second way to connect** besides IP, with invitations through the friends list. Drawbacks: the traffic runs over
  the internet, and Steam could refuse to start the game while the launcher is signed in as The Sims 4.

## Testability

As far as possible everything should be testable without the game: the Rust part with several processes, the mod against a
rebuilt game interface (`mod/tests/fakegame.py`), the player role by recording and replaying the host's data stream.
