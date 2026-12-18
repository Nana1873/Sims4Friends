# Open points

Quoted texts in “…” are the English texts of launcher and mod.

## What has been tested how

- **Simulated:** in the real game on one PC; the host or the other players were imitated by a script.
- **Real players:** several people, each with their own game. Two rounds: Dec 15, three players over a tunnel, before
  the changes of Dec 16; Dec 17, two players over a tunnel with 0.6.1 (two travels, one loading anew).
- ✅ works, 🟡 partly (see the note), ❓ not seen yet: at most automatic tests. Numbers: the details under “Next”.

| What | Simulated | Real players | Note |
|---|---|---|---|
| Lobby, loading, playing, speed changed by players, saving | ✅ | ✅ | saving halts everybody for 1–5 s (5) |
| Players drag items | ✅ | ✅ | Dec 17, 0.6.0: a guitar out of the Sim's inventory, placed, moved, played, put back |
| Selling from the Sim's inventory: sale area (single, stack), multiple selection | ✅ | ✅ | Dec 17, with five photos of a player; real players Dec 17 |
| Photos: the others see the picture, the host's save keeps it | ✅ | ✅ | Dec 17, also after a travel and after loading anew |
| Travelling together | ✅ | ✅ | |
| Complete copy of the host's world after travelling (1) | ✅ | ✅ | Dec 17: outfits, inventory, relationships, mood, money and photos the same |
| Windows of the host do not stop the world (2) | 🟡 | 🟡 | Esc menu: yes; the travel map since Dec 17, only seen simulated |
| Somebody quits and does not hold up the others (2) | ✅ | ✅ | |
| Everybody quits, the host's newest save is shared, all start again (2) | 🟡 | ✅ | photos, furniture and money still there |
| Buy mode: buy, catalogue, move, rotate, undo, sell, walls, tables (3) | ✅ | ✅ | Dec 17: bought, a tap on a counter, sold, a purchase undone (full money back), one piece put into the household inventory; the player also moved pictures on the wall, a counter, and a sink into it (reported by the host player, rotating not mentioned) |
| Buy mode: objects only the host knows (3) | 🟡 | ❓ | not those standing on furniture |
| Household inventory, also for whoever was still loading (3) | ✅ | ✅ | Dec 17: a player used it (reported by the host player; the log shows putting in); still loading: only simulated |
| Household inventory after travelling (3) | 🟡 | ❓ | at the host; not what the player's game makes of it |
| Undoing a sale: quality and contents come back (3) | 🟡 | ❓ | only a rug |
| Two players at the same object (3) | ✅ | ❓ | built on Dec 17 after the real round |
| Recolouring in a player's buy mode (3) | ✅ | ❓ | Dec 17: the first try in a real round did nothing, rebuilt since then |
| Orders of two players for Sims in one conversation | ✅ | ❓ | Dec 17: they wait for each other instead of ending it |
| Windows only at the player they concern | 🟡 | 🟡 | Dec 17: one question at the wrong player, since then right with simulated players; choosing a trip: yes; photo: went to the right player. Not: notebook, spellbook, university enrollment, action plans |
| Windows go to whoever last gave the Sim an order | ❓ | ❓ | |
| Open questions wait for their player and come back; Sim bar and queues sent anew on becoming ready | 🟡 | ❓ | questions for a player not in the world yet: yes; Sim bar and queues not looked at |
| Click on a Sim that somebody already controls | ❓ | ✅ | |
| Job events: travelling along (7), report and medal, promotion (16, 166) | ❓ | ❓ | could not be reproduced |
| The household loads by itself | 🟡 | 🟡 | Dec 17: twice at the host (2560 x 1440), at the player (3840 x 2160) the last time, once not (see “Known bugs”); not with advertising in the menu or other game versions |
| Loading a household with a pack switched off | 🟡 | ❓ | a save that needs a pack the game does not load: the game asks for a restart, the household does not load by itself |
| Texts in the game in English and German | 🟡 | 🟡 | console and hints: yes; Dec 17: German at both players, English not yet |
| `bb.`/`build_buy.` commands and Create a Sim blocked for players | 🟡 | ❓ | the host refuses them; the player's own block only in automatic tests |
| Joining with “Admit” and the search through a real tunnel | ❓ | ✅ | Dec 17: the player found the host in the list and was admitted |
| Lobby: mods the game could not load (8) | ✅ | ❓ | |
| Launcher: update from GitHub | ✅ | ✅ | Dec 17: from the real 0.5.2 to 0.6.0 on one PC; worked for the players too |
| Launcher: “Fix all” with the firewall | ❓ | ✅ | Dec 17: works, but too easy to overlook; since then a note at the top of the page, not seen by players yet |
| Launcher: packs synced, whose are missing is in the log (6) | ❓ | ❓ | since Dec 17, launcher tests only |
| Launcher: update from the host, choosing folders | ❓ | ❓ | |
| Windows 10 | ❓ | ✅ | a player with the LTSC edition |
| Linux | ❓ | ❓ | |
| Long sessions | ❓ | ❓ | |

## Next

In this order. After a test also change the table above, and the short list for players in `README.md` (“What works”).

1. **Travelling and loading anew** (how it works: `ARCHITECTURE.md`, “Travel”)
   - To look at with real players: outfits from mods; the panels for skills, career, relationships, needs and milestones.
   - If the copy of the world fails at the host (error in its log), the player has no panels until the next trip.
   - The game does not quit by itself when everybody loads anew. If one player never quits, the round does not end; then
     `unlock`, `lock`, `start`. If somebody who is still loading never comes back, the host goes on with `sims4friends.go`.
   - Only in the launcher test so far: a player going back to the main menu, a connection lost in the world or while
     loading.
2. **Windows:** notebook, spellbook, university enrollment and action plans have not been looked at; the host's travel map
   only with simulated players.
   - A question of the game at the host (seen Dec 18: “Would you say … likes small talk?”, yes/no) stopped the
     clock with two players in the round. It had been a player's question that the host took over when both players
     left; they came back while it was open. Wanted: such questions do not stop the world in a round, as with
     changing an outfit. To check first: whether a question of the host's own does so too, or only one that was open
     while the host was alone.
3. **Buy mode** (how it works: `ARCHITECTURE.md`, “Buy mode”)
   - To check with real players: recolouring; two players at the same object; buying, rotating or moving something *else*
     must not make an object jump out of somebody's hand.
   - Objects only the host knows that stand on furniture get no copy at the player.
   - Whether quality and contents come back when a sale is undone or something is taken out of the household inventory
     (only checked with a rug and unit tests).
   - Not seen at a player yet: the money going up and down (number, sound). The host's message has the balance and the
     amount; `buy_answer.py` does not send it, so let it do that at the next game test.
   - The price comes from the player, the host does not check it. Moving an object a Sim is using: the host resets it, the
     Sim stands up.
   - A click on the floor picks up the room, Delete sells it with its contents: the objects go to the host, floor and walls
     do not (build mode, at the very end).
   - `buy_player_test.sh` clicks fixed positions and presses Delete blindly: check first that the armchair has really been
     picked up.
4. **Menus at the player** (Dec 15): click to menu mostly 150–500 ms, outliers 1–3 s; the time is `interactions.choices` in
   the host's game (up to 1.8 s). Dec 17 with two players: median 172 ms, at most 516 ms. Compare at the next test with
   three.
5. **Saving** stops everybody for 1–5 s (trips 1–3 s, by hand 4.6 s). That the players log the pause as “the host saved”
   has not been seen in the game.
6. **Packs**
   - A pack bought since the game last reported its packs stays off in the first round, even if everybody has it
     (`play::packs_to_switch_off`); from the next round on it counts.
   - Packs without a name in `packnames.rs` (kits from SP21 on, every new pack) are shown as their code.
7. **Job events when travelling** are unchecked (could not be reproduced in the game).
8. **Mods that did not load** (`scripts.py`): not recognised are `.package` files, and archives the game does not load at
   all (too deep in folders).
9. **Test channel** (issue 1, for finding out what went wrong in a round of real players; how it works:
   `ARCHITECTURE.md`, “Test channel”). Built: the way through the launcher and its switch in the settings, reading
   one game's state, comparing host and players (`get compare`: objects, places, money), and buying, moving and
   selling at a host who is alone. In the game (Dec 18): `channel_test.sh` passed. `compare_test.sh` (the host's half,
   simulated players): the differences made on purpose are named right, and objects and money stay the same through
   150 s of idling since both sides count what is in inventories and the props Sims hold too
   (`gamehooks.objects_shown`). The third run idled without a false alarm. The player's half ran in the game
   (`compare_player_test.sh`): the table started from the real world (294 objects) and followed 2141 replayed batches,
   six comparisons same, answers after about 100 ms. Watching and looking back ran in the game with simulated players (`watch_test.sh`): the
   watch named the place Ben missed and what the world made meanwhile, and took it back when he came anew; the
   recording the host started by itself said when each of those objects was made. Two real launchers are untested.
   Scrap it if it does not prove useful. Open:
   - What a comparison costs the host is only bounded: asking state and objects takes 50 to 70 ms there and back on
     the test lot (293 objects), and no slow tick was logged with a comparison every 8 s.
   - Looking back keeps the whole round, not the last minutes: a host with the switch on records from the first
     ready player on, a file per loaded world in the mod folder that nobody removes (about 6 kB/s in the test save;
     it stops with a notice at 512 MB). From whom a change came is in the host's log only (“command of …”),
     `lookback.py --log` puts the two side by side by time. A player keeps what was played into its client the
     same way, in its own mod folder: to hold it against the host's, that player has to send the file.
   - A player's table lasts as long as its world is loaded: it is kept while the launcher or the connection is
     gone, but what the own game shows its client meanwhile is not in it. Tested in the unit tests only, not in the
     game.
   - **Unsettled, maybe a gap in the sync:** in the second run one object (never seen in a recording) crossed the
     lot at the host while the players' place for it trailed far behind and changed only now and then. The host now
     leaves out the places of objects with a routing component (`gamehooks.walkers`, an attribute read from the
     scripts only), which hides this either way; the third run did not show such an object. When it shows again:
     `get objects <id>` at the host for its definition, `watch <id>` in `fakehost.py` for what the stream says.
   - A real round will not start out “same”: each game numbers what it makes itself, and on Dec 17 the object counts
     at `ready` differed (1028/1029, 901/908). Compare once right after joining and read later answers against that.
   - The comparison does not see: colours (the definition comes with an object's creation only, GAME_API 8.3), where
     Sims stand, things on furniture (their place), whose inventory something is in, photos.
   - The question may overtake the last of the stream on its way to a player: ask twice before believing a
     difference. Following the stream costs a player 5 to 10 µs per message (2 ms for the largest), measured on
     recordings with Python 3.7, not in the game.
   - More to trigger in local tests (recolouring).
   - An MCP server is only the wrapping of `testchannel.py`. Object ids need 64 bits: pass them as text where JSON
     numbers are doubles.
   - `get objects` lists only what stands free in the world (`lend_things`): nothing on furniture or in an inventory.
   - “Alone” is what the launcher's list of players says. Whether a player of a locked lobby who lost the connection
     is still in it has not been looked at; if not, the host counts as alone until that player is back.
   - The host's comparison at `ready` (`HostCtl._compare_view`, into the log) reads the player's own world, which is
     right at that moment only; it could become one with `get compare`.

## After that, in this order

Buy mode: the open points from 3. → comparing mods in the lobby → architecture build mode.
Details in `SYNC_REQUIREMENTS.md`.

Later: encryption of the game messages on the LAN, Steam as a second way to connect, hosting and joining from the main menu.

Later, after buy mode: **bringing your own Sim.** A player chooses a Sim from their library; it moves into the household at
the host and stays in the host's save. Approach according to S4OM, not yet checked against the game: the file
`Tray/*.householdbinary` holds the household as a message the game also reads for households from the Gallery
(`matchmaking_service.create_candidate_full_sim_info`). To settle: new numbers for Sim and household, at most 8 Sims, custom
content and packs the host does not have.

Ideas for these (from open source mods, nothing built yet):
- Architecture build mode: transfer single build steps instead of the whole lot (GAME_API 8.4). Native; find the addresses
  for each game version by patterns and switch off if they differ.
- The launcher recognises only one other multiplayer mod; it leaves `S4OM.ts4script` and others where they are.

Later, in the launcher: **pack icons in the settings.** At the start the launcher finds the icons of the packs this player
has and shows them, read from the player's own game folder; never shipped, copied or put into the repository. Placeholder
until then: tiles with the pack code. Found so far (game of Dec 2026): the pack folders (`EP01` …) hold no images, the
packages there no PNG. The game's UI images are in `Data/Client/UI.package`: 732 textures of type `00B2D882` (DST, a
shuffled DDS) and 258 Flash UIs (`62ECC59A`). Still open: which entries are the pack icons and whether their numbers stay
the same across game updates (else fall back to the tiles). Package index reader: `sims4friends-doctor/src/savename.rs`;
a DST decoder would be new.

## Known bugs and limits

Seen by real players on Dec 17 (0.6.1), still open:

- Build mode of the host stops the world (`clock.build_buy_pause_unpause`); left as it is for now.
- The household once did not load by itself at a player: one click on the menu, then the player started it by hand. Seven
  seconds after the click a newer save of the host arrived, with the request to load anew; whether that got in the way is not
  settled. Since then the launcher keeps watching until the household is there and clicks again if the menu comes back (so far
  the first click was always enough). With `-v` its log has a line “after the click: …” for every change of the picture.
- The game sometimes starts without some of its packs, also without Sims4Friends (so the host player). On Dec 17 the host's
  game reported only 70 (without EP15 to EP21 and SP46 and up) although just five were switched off; 111 at the next start.
  The household did not load. Starting again helps. The launcher said nothing: it only warns if at least half of the packs
  are gone (`OwnPacks::sudden_loss`).
- Orders of several players for Sims in one conversation wait for each other (GAME_API 5). Only seen with simulated players;
  a chat ordered before the Sims stand together can still come after an order the other player gives in that moment.

Others:

- Pictures the program makes outside of photo mode are not sent along: composed pictures (`notify_image_composited`) and
  tattoos drawn by a player. Not looked at whether the others see them.
- If a player leaves a question of the game unanswered, the Sims in that conversation stand still until it is answered
  (seen in the game, Dec 17: a Yes/No question stopped four Sims). When the player leaves, the host gets the question.
- When a player becomes ready, the host's mod needs about 0.6 s in that tick (measured in the game): a short jerk at the
  host. Probably from sending queues and Sim bar again.
- A player's job event could not be reproduced (`careers.add_career` does not find the detective career under any name
  tried); unchecked whether the others travel along.
- If dragging an item out of the world starts and ends at the same moment, it disappeared at the simulated player (also
  without `lend_object`). Reason unknown, perhaps only the simplified answer of `replay_host.py`.
- The game once refused `live_drag.start` on a lemon in the host Sim's inventory with 170, reason unknown.
- A pack can have a complete folder although the game reports it as not available (seen on one PC with SP83 and SP84). If
  such a pack is only guessed from the folders and gets switched off, it stays "guessed" and counts as a pack the player
  has. Only the log of the lobby is wrong then; nothing to do.
- “playing” only means that some world is loaded (or the game travels to the host's new lot, then it is waited for); a wrong
  save is not noticed in the lobby.
- The save of a lobby is fixed (`SaveOffer`). If the host saves under another name during the round, that save is not handed
  out, and loading anew goes on from the old one. Not tried in the game, read from the code.
- If only a relationship or a trait changes during the pause, the world counts as unchanged (`gamehooks.Ids`).
- After a self-update in the console a typed line (e.g. `again`) can get lost; type it once more.
- The launcher knows the names of the game's buttons only in English and German. If the game runs in another language, it
  uses the name in the launcher's own language.
- Version 0.4 and older (S4Together) do not find the renamed settings, backups and mods that were moved aside. Whoever
  goes back to one has to rename them by hand.
- EA App: The launcher does not start the game there, it only says what to do.
- If the self-update breaks off at the wrong moment, the exe is left as `sims4friends.exe.old`; rename it back by hand.
