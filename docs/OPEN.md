# Open points

Quoted texts in “…” are the English texts of launcher and mod.

## What has been tested how

- **Simulated:** in the real game on one PC; the host or the other players were imitated by a script.
- **Real players:** several people, each with their own game. Two rounds: Dec 15, three players over a tunnel, before
  the changes of Dec 16; Dec 17, two players over a tunnel with 0.6.1 (two travels, one loading anew).
- Dec 17, game 1.130.87: the simulated tests of travelling, windows of the host, buy mode at host and player, loading
  anew and the player role repeated with a new test save of the base game; all as before. A purchase the host refused
  stayed on the player's screen until then.
- ✅ works, 🟡 partly (see the note), ❓ not seen yet: at most automatic tests. Numbers: the details under “Next”.

| What | Simulated | Real players | Note |
|---|---|---|---|
| Lobby, loading, playing, speed changed by players, saving | ✅ | ✅ | saving halts everybody for 1–5 s (5) |
| Players drag items | ✅ | ✅ | Dec 17, 0.6.0: a guitar out of the Sim's inventory, placed, moved, played, put back |
| Selling from the Sim's inventory: sale area (single, stack), multiple selection | ✅ | ✅ | Dec 17, with five photos of a player; real players Dec 17 |
| Photos: the others see the picture, the host's save keeps it | ✅ | ✅ | Dec 17, also after a travel and after loading anew |
| Travelling together | ✅ | ✅ | |
| Complete copy of the host's world after travelling (1) | ✅ | ✅ | Dec 17: outfits, inventory, relationships, mood, money and photos the same |
| Windows of the host do not stop the world (2) | 🟡 | 🟡 | Esc menu: yes; the travel map only since Dec 17, not seen yet |
| Somebody quits and does not hold up the others (2) | ✅ | ✅ | |
| Loading anew together in the middle of a round (2) | 🟡 | ✅ | photos, furniture and money still there |
| Buy mode: buy, catalogue, move, rotate, undo, sell, walls, tables (3) | ✅ | 🟡 | Dec 17: bought, a tap on a counter, sold, a purchase undone (full money back), one piece put into the household inventory; moving, rotating, walls and tables by the player not seen in the log |
| Buy mode: objects only the host knows (3) | 🟡 | ❓ | not those standing on furniture |
| Household inventory, also for whoever was still loading (3) | ✅ | 🟡 | Dec 17: a player put something in; taking out not seen in the log |
| Household inventory after travelling (3) | 🟡 | ❓ | at the host; not what the player's game makes of it |
| Undoing a sale: quality and contents come back (3) | 🟡 | ❓ | only a rug |
| Two players at the same object (3) | ❓ | 🟡 | see “Known bugs” |
| Windows only at the player they concern | 🟡 | 🟡 | Dec 17: one question at the wrong player (see “Known bugs”); choosing a trip: yes; photo: went to the right player. Not: notebook, spellbook, university enrollment, action plans |
| Windows go to whoever last gave the Sim an order | ❓ | ❓ | |
| Open questions wait for their player and come back; Sim bar and queues sent anew on becoming ready | 🟡 | ❓ | questions for a player not in the world yet: yes; Sim bar and queues not looked at |
| Click on a Sim that somebody already controls | ❓ | ✅ | |
| Job events: travelling along (7), report and medal, promotion (16, 166) | ❓ | ❓ | could not be reproduced |
| The household loads by itself | 🟡 | 🟡 | Dec 17: twice at the host (2560 x 1440), at the player (3840 x 2160) the last time, once not (see “Known bugs”); not with advertising in the menu or other game versions |
| Loading a household with a pack switched off | 🟡 | ❓ | a save that needs a pack the game does not load: the game asks for a restart, the household does not load by itself |
| Texts in the game in English and German | 🟡 | 🟡 | console and hints: yes; Dec 17: German at both players, English not yet |
| `bb.`/`build_buy.` commands and Create a Sim blocked for players | 🟡 | ❓ | the host refuses them; the player's own block only in automatic tests |
| New log lines at the player (menu times, backlog, silence) | 🟡 | 🟡 | Dec 17 at the player: menu times (29, median 172 ms, at most 516 ms) and silence yes; there was no backlog to report |
| Joining with “Admit” and the search through a real tunnel | ❓ | ✅ | Dec 17: the player found the host in the list and was admitted |
| Lobby: mods the game could not load (8) | ✅ | ❓ | |
| Launcher: update from GitHub | ✅ | ✅ | Dec 17: from the real 0.5.2 to 0.6.0 on one PC; worked for the players too |
| Launcher: “Fix all” with the firewall | ❓ | ✅ | Dec 17: works, but too easy to overlook; since then a note at the top of the page, not seen by players yet |
| Launcher: update from the host, choosing folders | ❓ | ❓ | |
| Windows 10 | ❓ | ✅ | a player with the LTSC edition |
| Linux | ❓ | ❓ | |
| Long sessions | ❓ | ❓ | |

## Next

In this order. After a test also change the table above.

1. **Sim and world after travelling: a complete copy behind the loading screen.**
   - Host: keeps its Sim; to a player who reports its list of objects it sends, to that player only: deletion of everything
     that player's game shows, all of the host's objects anew, outfits of all Sims, the household's panels (inventory,
     relationships, traits, buffs and mood, wishes, needs, skills, career, aspirations), money (746 objects in 140 ms).
   - Player: The loading screen waits for this copy (even if the host arrives 30 s later; after 120 s it goes on without).
     The copy is applied when the Sims take their places, then the loading screen goes away: no flicker, Sims at the host's
     positions, the host's outfits, money and panels. Of its own game the player then only sees what the host does not send
     (`LATE_SHOW_OPS` without `HOST_PANEL_OPS`). Seen in the game (Dec 17): inventory, mood and aspiration as at the host,
     inventory and mood also when it arrives after 140 s; if it never comes, the player's own inventories. The other
     panels are filled; milestones are sent, but nobody has looked at them. If the copy fails at the host (error in its
     log), the player has no panels until the next trip.
   - Tools for this test after game updates: `tools/gametest/` (see the README there).
   - Open: real players (look at outfits from mods and the panels of the Sims). The host stays paused
     until everybody's loading screen is gone: checked for each side in the game and in the launcher test (Dec 17), not
     yet with two PCs.
2. **Host's windows, quitting and loading anew together:**
   - Windows of the host (Esc menu, "Change outfit", career questions) no longer stop the world while players are ready; the
     pause button does. Checked in the game (the clock runs on), test: `tools/gametest/window_test.sh`.
   - Somebody who quits their game does not hold up the others. A game that is slow to come up at the first start is still
     waited for (lobby: “Left the round” instead of “Game not running”). Its open windows go to the host player at once.
     Checked in the launcher test and simulated in the game (`tools/gametest/quit_test.sh`, Dec 17). Back to the main menu
     in the middle of the round counts the same (the mod tells a travel apart): checked in the game for the host
     (`tools/gametest/menu_test.sh`, Dec 17), for a player in the launcher test only.
   - Left the round has only who was in its world (`LobbyPlayer.left`). A connection lost there counts like a closed game:
     everybody loads anew together (below). The player is refused until the round is over (its launcher keeps trying), then
     comes back with the newest save. A connection lost while still loading, or a launcher closed then, is waited for: the
     player comes back and loads on. If it does not, the host goes on with `sims4friends.go`. Checked in the launcher test
     only.
   - Loading anew together instead of joining again, without a button: If somebody quits their game in the middle of the
     round (closed, back in the main menu or connection lost; lobby: “Left the round”, one state for all three), everybody gets the hint, the host saves
     and quits, the others quit without saving. As soon as the game is closed for everybody, the save is read in and handed
     out, the round ends (`Host::end_round`, `Lobby.started`), the lobby stays locked, and the host presses “Start game”.
     A player's start waits until its old game has closed completely. No “Start again” in the middle of the round (it would load the old state). Checked in the game as host alone
     (`tools/gametest/reload_test.sh`: game quit, round ends, `start` starts it once more through Steam, the household
     loads); with players and a newly saved state only in the launcher test. Open: The game does not quit by itself. If one
     player never quits, the round does not end; then `unlock`, `lock`, `start`.
   - Who left the round during a trip is not waited for at the destination either (`Session.left`). Unit tests only.
   - No more hint because of `clock.build_buy_pause_unpause`.
   - The host's own menus are measured (“Host: own menu after … ms”, 156 ms in the game). Routine commands
     (routes, camera, hover, light) appear in the log only once and are counted after that.
3. **Buy mode (furniture and objects).**
   - If the host buys, moves or sells, it already reaches everybody through the normal stream (create, place, money,
     delete).
   - A player's buy mode keeps running at the player but is muted; every tick its mod sends what the game has called as
     `sims4friends.buy` (create, place, move, money, remove). The host does it with the same functions of the game, a bought
     object under the player's number; the answer appears at the player at once, even in buy mode. In the game: armchair
     bought, moved (a Sim sits down in it), sold, the money of the purchase taken only once. The host checks everything
     beforehand (money, whether the objects are there) and does all or nothing; with "nothing" the player removes its own
     copy again and gets “That does not work: …” (checked in the game: no armchair, no money gone, for
     nobody). An object bought this way belongs to the household. Tests: `tools/gametest/buy_test.sh`,
     `buy_player_test.sh` (runs through by itself).
   - **Objects only the host knows** (bought by the host or another player after loading): Without a Python copy of its own
     the player's buy mode puts them back without a word. New: The host reports new and removed objects (`lend`), the player
     creates invisible copies (`ClientCtl._lend`). Moving such an object, picking it up again, moving it a second time and
     selling it works (seen in the game, Dec 16, with the recorded answer of a real host). The same goes for an armchair the
     player bought itself. The cause of the old fault (second click picked up the room) is in GAME_API 8.3. Not checked:
     objects only the host knows that stand on furniture (they get no copy).
     `buy_player_test.sh` still clicks the old positions and presses Delete blindly: check first that the armchair has really
     been picked up. Note: A click on the floor picks up the room, Delete sells it with its contents; the objects go to the
     host, floor/walls do not (build mode, at the very end).
     Also: hanging things from the inventory on walls (pictures, shelves, lamps).
   - Catalogue, rotating, undo and redo, objects on tables and walls, moving a table with its things: checked in the game
     (Dec 16). The recorded steps of a player run at a real host give the same operations as the player's own game makes.
   - To check: If a player holds an object while another buys, rotates or moves something else, it must not jump out of their
     hand. If two touch the same object, it must not become invisible; plan: the host reserves an object for whoever holds
     it. Cannot be checked with a recording, so when playing with three. Log lines for this (seen in the game):
     “Player: buy mode opened/closed”, “Player: in buy mode from the host: place/reset/new/gone <object>” (what the
     host changes about objects in that time), at the host “X and Y touched object … shortly after each other” (within
     10 s).
   - Household inventory: what a player puts in (`store`), takes out (`take`) or sells from it happens at the host; the host
     reports every change to everybody (`stock`), its own too. Checked in the game (Dec 16) on both sides, the open view
     changes at once. An object taken out, or brought back by undoing a sale, gets its saved state. Open: whether
     quality and contents really come back (only checked with a rug and unit tests). What changed while a player was loading,
     travelling or away it gets when it becomes ready (it reports its list, the host sends the difference). Checked in the
     game (Dec 16) on both sides, right after the loading screen too; after travelling at the host
     (`tools/gametest/stock_test.sh`, Dec 17).
   - Not seen at a player yet: the money going up and down (number, sound). The host's message has the balance and the amount;
     `buy_answer.py` does not send it, so let it do that at the next game test.
   - Open: the price comes from the player (the host does not check it); walls and floors (at the very end); moving an object
     a Sim is using (the host resets it, the Sim stands up).
4. **Menus at the player** (Dec 15): click to menu mostly 150–500 ms, outliers 1–3 s; the time is `interactions.choices` in
   the host's game (up to 1.8 s). Compare with the host's new timings at the next test with three.
5. **Saving** stops everybody for 1–5 s (trips 1–3 s, by hand 4.6 s). The host announces it (`saving`), so the players log
   the pause as “the host saved” instead of a warning; not yet seen in the game.
6. **First start at a player** (older observation): reported no packs at all; its log now reaches the host.
7. **Job events when travelling** are unchecked (could not be reproduced in the game).
8. **Mods that did not load** (`scripts.py`): the player sees their names, the others how many. Checked in the game (Dec 16,
   main menu, host alone): two archives broken on purpose were named, 15 installed mods and one with packed caches were not.
   Not recognised: `.package` files, and archives the game does not load at all (too deep in folders).

## After that, in this order

No hangs → buy mode: the open points from 3. → comparing mods in the lobby → architecture build mode.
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

Seen by real players on Dec 17 (0.6.1), still open or not checked in the game:

- Recolouring a placed object in the player's buy mode did not reach the host. Built since then, not checked in the game:
  `objects.system.c_api_set_object_state_index` goes to the host as the step `look`. It is the only function for the look of
  an object that `Simulation_x64.dll` names; if the log shows no such step when recolouring, the trace has to go wider.
- A player holds an object in buy mode while the host moves the same one: at the player it turns invisible and its old place
  stays blocked. The program tells the scripts nothing when an object is picked up, so the mod does not know it is held.
- Build mode of the host stops the world (`clock.build_buy_pause_unpause`); left as it is for now. The travel map did too;
  since then its pause is skipped like that of the other windows, not checked in the game.
- A question whether the host's Sim likes something came to the player. The only candidate in the log names the player's Sim
  as its owner and no second Sim, so `windows.recipients` went by what the message says. It was answered with a number
  instead of OK/cancel; in the scripts `AdventureMoment._get_dialog` (owner: the Sim doing the interaction) and
  `_dialog_multi_tested_response` (owner: the receiver) fit, not settled which. The host's Sim can then only be in the text.
  Next: log the text key and the Sims named in the text for such questions, then decide who gets them.
- The household once did not load by itself at a player: one click on the menu, then the player started it by hand. Seven
  seconds after the click a newer save of the host arrived, with the request to load anew; whether that got in the way is not
  settled. Since then the launcher keeps watching until the household is there and clicks again if the menu comes back (not
  checked in the game). With `-v` its log has a line “after the click: …” for every change of the picture.
- First start of the round: the host's game reported only 70 packs (without EP15 to EP21 and SP46 and up) although just five
  were switched off; 111 at the next start, with the same options. The household did not load, both started again. Why the
  game left them out is not in the log, and the launcher said nothing about it.
- Social interactions of one player's Sim with another player's Sim are said to cancel what that one is doing. The game's own
  priorities decide that; which rule it is has not been looked at in the game.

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
  such a pack is only guessed from the folders and gets switched off, it stays "guessed" and the lobby shows it as off.
  Only the display is wrong; nothing to do.
- “playing” only means that some world is loaded (or the game travels to the host's new lot, then it is waited for); a wrong
  save is not noticed in the lobby.
- If only a relationship or a trait changes during the pause, the world counts as unchanged (`gamehooks.Ids`).
- After a self-update in the console a typed line (e.g. `again`) can get lost; type it once more.
- The launcher knows the names of the game's buttons only in English and German. If the game runs in another language, it
  uses the name in the launcher's own language.
- Version 0.4 and older (S4Together) do not find the renamed settings, backups and mods that were moved aside. Whoever
  goes back to one has to rename them by hand.
- EA App: The launcher does not start the game there, it only says what to do.
- If the self-update breaks off at the wrong moment, the exe is left as `sims4friends.exe.old`; rename it back by hand.
