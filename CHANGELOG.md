# Changelog

What changes for players, newest version first. Up to 0.4.0 the program was called S4Together and only went to a small test
group.

## 0.6.4 – 2026-12-19

All players need the same zip.

**Coming from 0.6.3 or older:** start Sims4Friends, wait for the new version to be offered in the window and click
“Update and restart”, before you join anybody. Joining a host who already has 0.6.4 with the old version does not
work any more, and the old version cannot fetch the new one from that host.

### New
- A launcher with another version than the host's loads the host's version from GitHub, signed, after asking. That
  needs internet; without it, pass the zip on by hand.
- “Plan an event”, the family tree, the info sign of a festival or scholarship and the family recipes open only for
  the player who asked.

### Fixed
- A player's “change Sim” at a mirror sent the host into Create a Sim and ended the round. The player now gets a note.
- A Sim that appeared during the round (a burglar, a visitor) was invisible for players after travelling.
- After travelling, a player's needs showed wrong values for about a minute.
- A player sold furniture with something on it that the host had bought: the thing was lost. It now goes into the
  household inventory.
- An entry in a Sim's queue that stayed at a player can be clicked away, and a Sim that was at work when a player
  joined no longer keeps “at work” there.
- With autosave on, the game's request to save went to the players too. It stays at the host.

### Known
- These fixes ran with simulated players and one at a time; no round of real players has tried them yet.
- When the host opens Create a Sim, the round still ends for everybody. Players still see the menu entry.
- While the host builds, the game is still paused for everybody.
- A pack bought recently stays off in the first round, even if everybody has it.

## 0.6.3 – 2026-12-18

All players need the same zip. Nothing changes in the game itself; this version is for finding faults.

### New
- The version stands under the logo in the window.
- Settings: “Test channel for developers”, off by default. With it on, a test tool on the same PC can read what the
  game shows and compare host and players, and the round is recorded into the mod folder
  (`sims4friends_record-*.bin`, about 25 MB per hour; the files can be deleted). Leave it off unless a fault is being
  hunted.

### Known
- Played by two real players on Dec 18 with 0.6.3; the faults that round found are fixed in 0.6.4.
- While the host builds, the game is still paused for everybody.
- A pack bought recently stays off in the first round, even if everybody has it.

## 0.6.2 – 2026-12-17

All players need the same zip.

### New
- Players can change the colour of furniture in buy mode.
- Talking to a Sim that is busy waits for it, and an order no longer cuts off what another player still wants to say.
- What has to be fixed before playing stands at the top of the window, with a button for all of it.
- The lobby only says that the packs are synced. Which are off, and who does not have them, is in the log once the lobby is
  locked.

### Fixed
- If two players have hold of the same piece of furniture, it no longer turns invisible: it falls out of one player's hand
  and stands where the other one put it.
- The question whether a Sim likes something goes to the player of that Sim.
- The host's travel map no longer stops the game for everybody.
- The household loads by itself more reliably: if the main menu comes back, Sims4Friends clicks again.

### Known
- Played by two real players on Dec 18 with 0.6.3; the faults that round found are fixed in 0.6.4.
- While the host builds, the game is still paused for everybody.
- A pack bought recently stays off in the first round, even if everybody has it.

## 0.6.1 – 2026-12-17

All players need the same zip.

### Fixed
- Photos: the others see the picture too. Before, a photo somebody else took was black. The host's save keeps the pictures.

### Known
- Only tested with simulated players so far.
- Photos a player took with an earlier version stay black for the others.
- Tattoos a player draws are not sent to the others.

## 0.6.0 – 2026-12-17

All players need the same zip.

### New
- The window has a new look: Host and Join in a bar on the left, the settings as a page of their own.
- The lobby shows when the game could not load some of a player's script mods. That player sees which ones.
- After travelling the game stays paused until the loading screen is gone for everybody.
- Whoever goes back to the main menu or loses the connection in the middle of a round has left it, as with a closed game:
  nobody waits for them, the lobby shows “Left the round”, and everybody loads anew together with the newest save.
  Whoever loses the connection while still loading is waited for and can come back.

### Fixed
- After travelling, players see inventory, relationships, traits, moods and aspirations as they are at the host. Before,
  they were those from before the round.
- A player who closes the game during a trip no longer holds up the others at the destination.
- Buy mode as a player: an object the host refused no longer stays on the screen.
- What changes for everybody through a player's purchase now always reaches the other players.
- Old copies of the host's save that nobody changed are removed.

### Known
- Played by two real players on Dec 18 with 0.6.3; the faults that round found are fixed in 0.6.4.
- To load anew, everybody quits their game by hand.
- If a player deletes a whole room, the objects in it are sold for everybody, but walls and floor stay. Building is not
  shared yet.

## 0.5.2 – 2026-12-16

All players need the same zip.

### New
- Sims4Friends looks for a new version on GitHub at the start and shows it at the top of the window. Only when you click
  “Update and restart” is it downloaded and installed; only versions signed by the project are accepted. You can switch
  the search off in the settings. Version 0.5.1 cannot do this yet, so this version has to be downloaded by hand once more.

## 0.5.1 – 2026-12-16

All players need the same zip.

### New
- The zip contains the licenses of the libraries in the program (`THIRD-PARTY.txt`).
- The settings show the version and link to the source code, the license and the place to report problems.

### Fixed
- Buy mode as a player: an object you moved can be picked up, moved and sold again. Before, the second click picked up the
  whole room and the object disappeared.
- Household inventory: what a player puts in, takes out or sells from it now happens for everybody, and the open inventory
  changes at once. Before, an object put away was gone at the host, and one taken out was there twice.
  Whoever was still loading or had lost the connection gets the changes afterwards.
- Undoing a sale gives the object its saved state back instead of making a new one.
- Messages from the others were sometimes handled one tick later than necessary; that no longer happens.

### Known
- If a player deletes a whole room, the objects in it are sold for everybody, but walls and floor stay. Building is not
  shared yet.

## 0.5.0 – 2026-12-16

All players need the same zip.

### New
- New name: S4Together is now **Sims4Friends**. The program is `sims4friends.exe`, commands in the game start with
  `sims4friends.` (e.g. `sims4friends.go`).
- The first start renames the folders and files of S4Together in the Sims folder and takes its old mod out of the Mods
  folder. Quit the game before that.

### Known
- The settings next to the old program stay there. To keep them, copy `s4together-settings.json` (up to 0.3.0
  `s4together-einstellungen.json`) next to `sims4friends.exe` before the first start.
- The firewall rule has the new name too: “Check installation” offers to add it. The old rule “S4Together” can be deleted.

## 0.4.0 – 2026-12-16

All players need the same zip.

### New
- English and German. The program starts in the language of Windows; it can be changed under “Settings”. The texts in the
  game follow. Everybody in a lobby can use their own language.
- Console commands have English names (`lock`, `start`, `save` …). The German ones still work.
- Folders and files of the launcher have English names, e.g. `S4Together_Backups` instead of `S4Together_Sicherungen` and
  `s4together-log.txt` instead of `s4together-protokoll.txt`. Existing ones are renamed at the first start.
- The launcher names the buttons in the game ("Resume Game") the way the game shows them, in English or German.
- Photo mode, notebook, spellbook, university enrollment, action plans and travel information open only for the player they
  concern, no longer for everybody.

### Known
- The texts in the game and the windows above are not yet checked in the real game.
- Buy mode as a player: a second click on an object you have just moved picks up the whole room, and the object disappears.

## 0.3.0 – 2026-12-16

All players need the same zip.

### New
- After travelling every player sees exactly the host's world: objects, Sims, outfits, money. This happens behind the
  loading screen, nothing flickers. If the host arrives later, the loading screen stays until then.
- Windows of the host (Esc menu, "Change outfit", questions at job events) no longer stop the game for everybody.
  The host's pause button still does.
- When somebody quits the game in the middle of playing, the launcher tells everybody: to load anew together the host
  saves, then everybody quits the game. As soon as it is closed for all, everybody gets the newest save and the host
  presses „Spiel starten“ (start game) again. Until then the others play on.
- The launcher clicks "Resume game" even when the mouse is over the button.
- Smaller logs on the host, now with the time its own menus take.

### Known
- To load anew, everybody quits their game by hand.
- A player's job event is untested.

## 0.2.0 – 2026-12-15

First version with a number. All players need the same zip.

### New
- After travelling the host keeps its Sim, even when a player started the trip.
- At the destination players get the host's state: objects, where the Sims stand, their outfits, the money. Not yet checked
  in the game.
- If your own Sim did not travel along, you get a Sim that is really there.

### Known
- When the host opens a window ("Change outfit", Esc menu), the game stops for everybody.
- When somebody quits their game, the others wait until the host enters `s4together.go`.
- Joining again after a trip does not work.

After playing: run the clean-up script from the zip (“Nach dem Test aufraeumen.cmd”).
