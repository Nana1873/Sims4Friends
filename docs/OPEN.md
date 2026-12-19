# Open points

Quoted texts in “…” are the English texts of launcher and mod.

## What has been tested how

- **Simulated:** in the real game on one PC; the host or the other players were imitated by a script.
- **Real players:** several people, each with their own game. Three rounds: Dec 15, three players over a tunnel, before
  the changes of Dec 16; Dec 17, two players over a tunnel with 0.6.1 (two travels, one loading anew); Dec 18, two
  players with 0.6.3 and the test channel on (one hour, two travels; logs and recordings of both in
  `test-runs/2026-12-18-runde`).
- ✅ works, 🟡 partly (see the note), ❌ failed, ❓ not seen yet: at most automatic tests. Numbers: the details under
  “Next”.

| What | Simulated | Real players | Note |
|---|---|---|---|
| Lobby, loading, playing, speed changed by players, saving | ✅ | ✅ | saving halts everybody for 1–5 s (5) |
| Players drag items | ✅ | ✅ | Dec 17, 0.6.0: a guitar out of the Sim's inventory, placed, moved, played, put back |
| Selling from the Sim's inventory: sale area (single, stack), multiple selection | ✅ | ✅ | Dec 17, with five photos of a player; real players Dec 17 |
| Photos: the others see the picture, the host's save keeps it | ✅ | ✅ | Dec 17, also after a travel and after loading anew |
| Travelling together | ✅ | ✅ | |
| Complete copy of the host's world after travelling (1) | ✅ | ✅ | Dec 17: outfits, inventory, relationships, mood, money and photos the same |
| Windows of the host do not stop the world (2) | 🟡 | ✅ | Esc menu: yes; Dec 18: travel map and the host's other windows, the world went on at the player |
| Somebody quits and does not hold up the others (2) | ✅ | ✅ | |
| Everybody quits, the host's newest save is shared, all start again (2) | 🟡 | ✅ | photos, furniture and money still there |
| Buy mode: buy, catalogue, move, rotate, undo, sell, walls, tables (3) | ✅ | ✅ | Dec 17: bought, a tap on a counter, sold, a purchase undone (full money back), one piece put into the household inventory; the player also moved pictures on the wall, a counter, and a sink into it (reported by the host player, rotating not mentioned) |
| Buy mode: objects only the host knows (3) | 🟡 | 🟡 | Dec 18: a single piece moved and sold; a thing standing on it is lost without its money (see 3) |
| Household inventory, also for whoever was still loading (3) | ✅ | ✅ | Dec 17: a player used it (reported by the host player; the log shows putting in); still loading: only simulated |
| Household inventory after travelling (3) | 🟡 | ✅ | Dec 18: the same at both after travelling there and back |
| Undoing a sale: quality and contents come back (3) | 🟡 | ✅ | Dec 18, reported by the host player |
| Two players at the same object (3) | ✅ | ✅ | Dec 18 |
| Recolouring in a player's buy mode (3) | ✅ | ✅ | Dec 18 |
| Orders of two players for Sims in one conversation | ✅ | ✅ | Dec 18: the player's orders waited until the host player's were done |
| Windows only at the player they concern | 🟡 | 🟡 | Dec 18: job search, phone apps, shops, notebook, spellbook, promotion and choice of a branch at the right player; “plan an event” opens at both (see “Next”). Not: university enrollment, action plans |
| Windows go to whoever last gave the Sim an order | ❓ | ✅ | Dec 18 |
| Open questions wait for their player and come back; Sim bar and queues sent anew on becoming ready | 🟡 | ❓ | questions for a player not in the world yet: yes; Sim bar and queues not looked at |
| Click on a Sim that somebody already controls | ❓ | ✅ | |
| Job events: travelling along (7), report and medal, promotion (16, 166) | ❓ | 🟡 | Dec 18: promotion forced with a cheat went to the right player; events during work not tried |
| The household loads by itself | 🟡 | 🟡 | Dec 17: twice at the host (2560 x 1440), at the player (3840 x 2160) the last time, once not (see “Known bugs”); not with advertising in the menu or other game versions |
| Loading a household with a pack switched off | 🟡 | 🟡 | Dec 18: works, the player has to click “load game” himself |
| Texts in the game in English and German | 🟡 | 🟡 | console and hints: yes; Dec 17: German at both players, English not yet |
| `bb.`/`build_buy.` commands and Create a Sim blocked for players | 🟡 | ❌ | Dec 18: an interaction of a player sent the HOST into Create a Sim (mended Dec 19, see “Next”); `bb.moveobjects` works at the player and is fine |
| Joining with “Admit” and the search through a real tunnel | ❓ | ✅ | Dec 17: the player found the host in the list and was admitted |
| Lobby: mods the game could not load (8) | ✅ | ❓ | |
| Launcher: update from GitHub | ✅ | ✅ | Dec 17: from the real 0.5.2 to 0.6.0 on one PC; worked for the players too |
| Launcher: “Fix all” with the firewall | ❓ | ✅ | Dec 17: works, but too easy to overlook; since then a note at the top of the page, not seen by players yet |
| Launcher: packs synced, whose are missing is in the log (6) | ❓ | ✅ | Dec 18: the host with five packs more than the player |
| Launcher: joining a host with another version loads its release from GitHub | ✅ | ❓ | with a test server instead of GitHub; the released 0.6.3 gets a clear refusal from a new host |
| Weather, temperature, seasons, moon | ❓ | ❓ | nothing of its own: changes travel in the stream (Dec 18: the player got every one). Never looked at; after joining or a travel the player shows its own game's weather until the host's next change (once 4 minutes) |
| Launcher: choosing folders | ❓ | ❓ | |
| Windows 10 | ❓ | ✅ | a player with the LTSC edition |
| Linux | ❓ | ❓ | |
| Long sessions | ❓ | 🟡 | Dec 18: one hour, two travels, no crash, no exception file |

## Next

In this order. After a test also change the table above, and the short list for players in `README.md` (“What works”).

**First, the faults of the round of Dec 18** (0.6.3), the worst first. Logs and recordings of both players:
`test-runs/2026-12-18-runde`.

- **A player sends the host into Create a Sim**: mended in the mod (Dec 19). An interaction runs its command
  (`sims.modify_gender_in_cas <kind of the interaction>` after “change Sim” at a mirror) in the host's game as the
  host's own. The host drops such a command when a Sim that runs or has queued an interaction of that kind has its
  last order from a player, and tells that player. Shown in the game with the command typed at the host while a
  simulated player's Sim had the entry; the interaction firing by itself is not shown (that Sim gives up after ten
  seconds on the test copy). The host player's own way into Create a Sim still ends the round for everybody. The
  player still sees the menu entry.
- **Queue entries stay at a player.** Two sightings, one mended:
  - After a joke told to his Sim while it did something else, “listen to joke” stayed until the next travel. Host and
    player recorded the same messages, and played into the game as player they leave nothing behind (Dec 19: the
    entry goes when its REMOVE comes). The player had clicked: he cancelled his Sim's own entry of the conversation,
    and five seconds later an entry with the id of the TELLER's interaction, removed 13 s before. Played again
    with the PLAYER's recording and that first click at its moment (the game sent the same `cancel_si`): five
    seconds later and at the end no such entry either. So the stream plus the click do not make it. Not the same
    as in the round: the recording stood for 27 s after the click, the mouse did not hover as his did, and the
    client was fresh instead of ten minutes into a round.
    Built instead (Dec 19): when a player cancels an entry its Sim has no more, the host sends that player the
    game's remove message for it, so the click on the X takes it away. In the game with a simulated player the
    message goes to that player alone, and an entry the Sim has is cancelled as before. Whether a real client then
    drops the entry is open: it had already been sent one remove for this number.
  - A Sim of the household that was at work when the players arrived kept “at work” at the player after it had
    come home: the host emptied the queues only of Sims that are not hidden. Mended (Dec 19): hidden Sims too. With
    simulated players all six queues of the round's save are emptied (in the round three of five); a Sim at work at
    that moment and what a real player then sees are not tried.
  - For a replay take the PLAYER's recording: only it holds what the host sent to that player alone, such as this
    emptying. Replays with the host's file (Dec 19) therefore showed entries of the own game that prove nothing.
- **A Sim made during the round is invisible at the player after a travel** (a burglar on Dec 18). Cause found on
  Dec 19 with the player's recordings played into the game as player: the Sim's data went out once, when it was
  made, two worlds earlier; the player's game loads each world from its own save, which has no such Sim. Without
  the data the Sim is not drawn, with it given again it is. Mend built: a player lists the Sims its
  game knows with “ready”, the host gives it the data of the others (`lend_sim_infos`). Ran in the game in
  two halves: at a host with a simulated player and a Sim made by `sims.spawnsimple` the create operation went to
  that player alone; a game as player given the burglar's recorded create operation alone drew him. Not run:
  both halves together, with real players.
- `get sims` said `in_save` true for a Sim made seconds before by a cheat: the fact is wrong or means something
  else (`get_sim_proto_buff`); do not rely on it.
- **“Plan an event” opened at everybody.** `MSG_SITUATION_PREPARE` (196, the context of a `UI_UPDATE` on the
  planning Sim) was no window for the mod. It and the answers to the planner's commands (197–200, 231, 250) are
  windows now. Ran at a host with a simulated player who started the planner and asked for its lists: all three
  went to that player alone, no planner on the host's screen. Inviting guests and starting the event: not run.
- **Needs look wrong for about a minute after a travel.** Cause seen in two replays of the player's recording
  (Dec 19): needs that come before the new world's first `SET_GAME_TIME` are not shown, the same needs directly
  behind it are. Mended: the copy of the host's world ends with the time and the needs behind it
  (`gamehooks.copy_world`; ran at a host with a simulated player: panels, time, needs, money in one message). The
  two halves together, a real player's bars after a travel, have not run.
- **The moon phase's effect is missing in the host player's weather panel**, the player has it. Both games asked the
  host in the same second (`lunar_cycle.request_lunar_effect_tooltip`); where the host's own answer went is not
  looked up.
- A thing on furniture only the host knows is lost without its money when a player sells the furniture (3).

1. **Travelling and loading anew** (how it works: `ARCHITECTURE.md`, “Travel”)
   - To look at with real players: outfits from mods.
   - If the copy of the world fails at the host (error in its log), the player has no panels until the next trip.
   - The game does not quit by itself when everybody loads anew. If one player never quits, the round does not end; then
     `unlock`, `lock`, `start`. If somebody who is still loading never comes back, the host goes on with `sims4friends.go`.
   - Only in the launcher test so far: a player going back to the main menu, a connection lost in the world or while
     loading.
2. **Windows:** university enrollment and action plans have not been looked at.
   - A question the host took over from a player while alone stopped the clock when the players came back (simulated,
     Dec 18). Wanted: it does not. Windows and questions of the host's own did not stop the world in the real round.
3. **Buy mode** (how it works: `ARCHITECTURE.md`, “Buy mode”)
   - Objects only the host knows that stand on furniture get no copy at the player. If the player sells the furniture,
     his window shows the sum with the thing, his game sells the furniture alone, and the host removes the thing with
     it without its money (real players, Dec 18: 100 instead of 115).
   - Whether quality and contents come back when something is taken out of the household inventory (only checked with
     a rug and unit tests).
   - Not seen at a player yet: the money going up and down (number, sound). The host's message has the balance and the
     amount; `buy_answer.py` does not send it, so let it do that at the next game test.
   - The price comes from the player, the host does not check it. Moving an object a Sim is using: the host resets it, the
     Sim stands up.
   - A click on the floor picks up the room, Delete sells it with its contents: the objects go to the host, floor and walls
     do not (build mode, at the very end).
   - `buy_player_test.sh` clicks fixed positions and presses Delete blindly: check first that the armchair has really been
     picked up.
4. **Menus at the player:** click to menu mostly 150–500 ms with two players (Dec 17: median 172 ms; Dec 18: 24 times
   over 350 ms in an hour, the time is `interactions.choices` in the host's game). Not measured with three.
5. **Saving** stops everybody for 1–5 s (trips 1–3 s, by hand 4.6 s). That the players log the pause as “the host saved”
   has not been seen in the game.
6. **Packs**
   - A pack bought since the game last reported its packs stays off in the first round, even if everybody has it
     (`play::packs_to_switch_off`); from the next round on it counts.
   - Packs without a name in `packnames.rs` (kits from SP21 on, every new pack) are shown as their code.
7. **Job events** (travelling along, questions during work) are unchecked. A career and promotions can be forced:
   `careers.add_career Culinary`, `careers.promote Culinary`.
8. **Mods that did not load** (`scripts.py`): not recognised are `.package` files, and archives the game does not load at
   all (too deep in folders).
9. **Test channel** (issue 1; how it works: `ARCHITECTURE.md`, “Test channel”; the tests: `tools/gametest/README.md`).
   Reading, comparing, watching, looking back and, for a host alone, buying, moving and selling are built and ran in
   the game. In the round of Dec 18 the recordings and logs of both sides found the faults above; the watch itself
   named no real difference and gave false alarms. Open:
   - False alarms after every change of the world: the watch names things in inventories as lacking at the player
     although both see the same (held side by side on Dec 18). The copy of the host's world brings inventories
     another way than the player's table reads. The watch now takes a new starting point in every world, so they
     no longer show as new differences; the table is still wrong there.
   - A player's recording also keeps the commands its own game sent (`own command: …` in `lookback.py`), for
     replays that need its clicks. Unit test only.
   - Windows nobody sorted yet: `tools/gametest/messages.py` lists the game's messages that sound like a window or
     an answer and go to everybody, 12 at the moment (the moon's tooltip, the notebook's notice, a headline and
     others). To look at one by one, in the scripts and the game. The family tree's content, the info sign of a
     festival or scholarship and the answer of the family recipes' picker are windows since Dec 19, from the
     scripts only; a festival's sign names the host's active Sim when no command asked for it.
   - Later, by the channel alone and with simulated players: fire, death, abduction, birth and other Sims made by
     an event (cheats through `do command`), each compared and looked at.
   - Built on Dec 19. Ran in the game with simulated players: `get sims`, `do command`, the recording of what one
     player gets alone (`replay_host.py --player`), queues in the comparison (nine comparisons in 75 seconds of
     Sims acting by themselves, no false alarm). `… listen` too (commands and messages with their receiver; routine commands are left out since). `get hooks`
     answered, its answer was not read.
   - The queue comparison names an entry the player was sent and never told to remove while the host's Sim has it no
     more. It follows the messages, not the screen: “listen to joke” of Dec 18 (removal sent, the client kept it) it
     would not have named. Read over the player's recordings of Dec 18 the table keeps entries of Sims that went
     away or to work; whether the client keeps them too is open.
   - Not built: asking the client itself what it shows (the queue's icons, whether a Sim is drawn). `native.py`
     can call a function the program registered for its interface by name, but read from the running program
     (Dec 19, texts of the shape `Word_Word` in its read-only data) the only such names are the 15 `MainMenu_…`
     ones and those of the text input (`LangBar_`, `CandidateList_`, `StatusWindow_`): nothing for the queue, the
     Sims' bar or what is drawn. Names of another shape were not looked for. This way does not lead there.
   - The comparison does not see: colours, where Sims stand, their needs, the place of things on furniture, whose
     inventory something is in, photos, and whether the client draws what it was given.
   - Places of objects with a routing component are left out (`gamehooks.walkers`, an attribute read from the scripts
     only), since one such object's place trailed far behind at the simulated players. Whether that is a gap in the
     sync is unsettled; when it shows again: `get objects <id>` at the host, `watch <id>` in `fakehost.py`.
   - A recording keeps the whole round, a file per loaded world in the mod folder that nobody removes (about 25 MB an
     hour, stops at 512 MB). A player's file has to be sent by that player.
   - A player's table is kept while the launcher or the connection is gone, but what the own game shows its client
     meanwhile is not in it (unit tests only).
   - `get objects` lists only what stands free in the world. “Alone” is what the launcher's list of players says;
     whether a player of a locked lobby who lost the connection still counts has not been looked at.
   - The host's comparison at `ready` (`HostCtl._compare_view`, into the log) reads the player's own world, which is
     right at that moment only; it could become one with `get compare`.
   - Not built: recolouring through the channel.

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

Seen by real players, still open (the faults of Dec 18: under “Next”):

- Build mode of the host stops the world (`clock.build_buy_pause_unpause`); left as it is for now.
- The household once did not load by itself at a player: one click on the menu, then the player started it by hand. Seven
  seconds after the click a newer save of the host arrived, with the request to load anew; whether that got in the way is not
  settled. Since then the launcher keeps watching until the household is there and clicks again if the menu comes back (so far
  the first click was always enough). With `-v` its log has a line “after the click: …” for every change of the picture.
- The game sometimes starts without some of its packs, also without Sims4Friends (so the host player). On Dec 17 the host's
  game reported only 70 (without EP15 to EP21 and SP46 and up) although just five were switched off; 111 at the next start.
  The household did not load. Starting again helps. The launcher said nothing: it only warns if at least half of the packs
  are gone (`OwnPacks::sudden_loss`).
- Seen once on Dec 18, maybe only the game: a Sim nobody controlled showed “cannot get there” around the time the
  host player changed the autonomy in the options; two of its orders were added and cancelled within a second.
- A chat ordered before the Sims stand together can still come after an order the other player gives in that moment
  (GAME_API 5; seen with simulated players only).

Others:

- Pictures the program makes outside of photo mode are not sent along: composed pictures (`notify_image_composited`) and
  tattoos drawn by a player. Not looked at whether the others see them.
- If a player leaves a question of the game unanswered, the Sims in that conversation stand still until it is answered
  (seen in the game, Dec 17: a Yes/No question stopped four Sims). When the player leaves, the host gets the question.
- When a player becomes ready, the host's mod needs about 0.6 s in that tick (measured in the game): a short jerk at the
  host. Probably from sending queues and Sim bar again.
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
- A launcher follows a host only to a published version, with internet (GitHub), and never to an older one. Who has 0.6.3
  or older and joins a newer host is told to update in the own window first; the host then reads “is updating …
  reconnects” for a player who does not come back. Say so in the changelog of the next version. Not tried: the question
  in the window with the restart after it, and real GitHub (a test server stood in).
- With equal launchers and another mod at the host, the host's mod file is still taken over if the player typed the room
  code (`mod_source`). It is Python that runs in the game, from the host: the weakness the launcher's update just lost.
- After a self-update in the console a typed line (e.g. `again`) can get lost; type it once more.
- The launcher knows the names of the game's buttons only in English and German. If the game runs in another language, it
  uses the name in the launcher's own language.
- Version 0.4 and older (S4Together) do not find the renamed settings, backups and mods that were moved aside. Whoever
  goes back to one has to rename them by hand.
- EA App: The launcher does not start the game there, it only says what to do.
- If the self-update breaks off at the wrong moment, the exe is left as `sims4friends.exe.old`; rename it back by hand.
