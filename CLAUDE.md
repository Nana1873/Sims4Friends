# Sims4Friends (`sims4friends`)

Multiplayer for The Sims 4 on the LAN only, also over WireGuard: 1 host, up to 8 players. A Rust launcher as a single exe
(`crates/`) plus a Python mod in the game (`mod/`, embedded in the exe). The host simulates, the others follow.

- What is open and what comes next: `docs/OPEN.md`. Update it after every piece of work; delete what is done.
- Goals and order: `docs/SYNC_REQUIREMENTS.md`. Structure: `docs/ARCHITECTURE.md`. Facts about the game: `docs/GAME_API.md`.
- What was done is in the commits, not in documents of its own. Exception: `CHANGELOG.md` for players.

## Build and test

- `cargo test --workspace`
- `cd mod && "$LOCALAPPDATA/Programs/Python/Python37/python.exe" -I -B -m unittest discover -s tests`, with Python 3.7 as in
  the game (no `__pycache__` may be left in `mod/sims4friends_mod` afterwards). Tools outside the mod may use a newer Python.
- For testing: `cargo build --release -p sims4friends`, then copy `target/release/sims4friends.exe` to `dist/` (`dist/` is not in
  the repository; the exe there is locked while the launcher runs)
- Pictures of all window views: set `SIMS4FRIENDS_PICTURES=<folder>` when testing (German ones in its folder `de`).

## Versions

- Every zip that players get has a version of its own: raise `version` in `Cargo.toml`, then `python tools/package.py`. It
  builds by itself, without this PC's paths in the exe, and writes `dist/Sims4Friends-<version>.zip` (exe, `LICENSE`,
  the licenses of the libraries and `tools/package/`). Never hand out an exe you built yourself.
- Before that, add a section for the version at the top of `CHANGELOG.md`: briefly, what is new for players and what is
  known not to work. The same in German in `CHANGELOG.de.md`, which the launcher shows with the update.
- Then the owner of the key runs `python tools/signing.py sign` (asks for the password; never ask for it or write it
  down). Tag `v<version>` and make a GitHub release with the zip, `update.json`, `update.sig` and that section as its
  text. Without the two files the launchers out there do not see the release.
- Whether launcher and mod are the same for everybody is checked by the lobby through checksums, not the version number.
  The number is for people and logs.
- Logs and recordings of test runs belong in `test-runs/` (not in the repository).
- Mod code is Python 3.7. `runtime.py`, `gamehooks.py`, `test_roles.py` and `GAME_API.md` have CRLF line endings.

## Rules

- Written by ourselves: no code and no files from other multiplayer mods. Ideas from public open source mods are allowed;
  check them against the game itself before they go into documents or code. Do not open or take apart mods that are not
  public. The launcher recognises other mods by file name only, moves them aside and never copies them.
- Never change game files, copy them between players or put them in the repository, not even in parts. Updates are only
  triggered through Steam / EA App. Copy protection and the start through Steam stay untouched.
- Private and tunnel addresses only, no relay, no accounts. The one exception: the search for updates on GitHub
  (`crates/sims4friends/src/update`).
- The launcher starts the game through Steam only and never clicks away a question from Steam itself.
- Everything in the repository is in English: documents, code, comments, file names, commit messages, log lines. Texts
  players see are written in English in the code and need a German translation: launcher `t!("…", name = …)` with an entry
  in `crates/sims4friends-lang/de/*.json`, mod `tr("…") % …` with an entry in `lang_de.py` (tests check both). Texts for
  another player travel in English (`wire!`) and are translated where they are shown (`received`). Never compare
  translated texts.
- No useless texts in the window; hints only when something is really wrong.
- No names, personal paths, addresses or saves in the repository. Those belong in `CLAUDE.local.md` and
  `tools/gametest/local.env` (both not in the repository).

## Keep it simple

- Before adding a mechanism (hook, flag, message, state, helper), search for one that already does this job and extend it.
  If a second copy would appear, merge the two in the same piece of work.
- One fact has one owner. Do not add a flag for something that can be derived from existing state. If the same fields are
  reset in more than one place, make it one function or one state.
- A fix that adds an exception to an exception means the structure is wrong: change the structure, or say so first.
- Diagnostics for a hunt are removed when the hunt is over.
- Before finishing, read the whole diff once only for what can be deleted or merged.

## Testing in the real game

Only with the consent of the PC's owner, and never while somebody is playing there. Never click purchase buttons in the
game. Firewall and UAC prompts are confirmed by the person at the PC.

1. `dist/sims4friends.exe doctor --fix --yes` (installs the mod, moves other multiplayer mods aside)
2. Put a test copy of a save into the `saves` folder; never play or save in the original
3. `dist/sims4friends.exe host --name Host --no-save --bind 127.0.0.1 --no-discovery -v` in the background
4. Start the game through `steam://rungameid/1222670`, load the test copy
5. Logs: `Mods\Sims4Friends\sims4friends_mod.log` in the Sims folder under Documents, the launcher's output, new
   `lastException*` files
6. Clean up: end only processes you started, `uninstall-mod`, `restore-mods`, remove the test copy and its backup in
   `Sims4Friends_Backups`, the empty mod folder and `dist/sims4friends-packs*.json`

Two games on one PC do not work: Steam does not allow a second one, and the game locks `UserData.lock`. Instead:

- Player role: `sims4friends.record on` at the host, then `mod/tools/replay_host.py` against an instance as player.
- Simulating a player: it has to sign in like a mod (`hello`/`ready`). Test commands in the game:
  `sims4friends.window [player]`, `sims4friends.items [player]`, `sims4friends.gamelog on|off` (the game's own warnings
  into the mod's log).
- Asking the game instead of clicking and comparing pictures: the test channel (`tools/gametest/testchannel.py`,
  launcher with `SIMS4FRIENDS_TEST_CHANNEL=1`). It reads the state, compares host and players (also in a round of
  real players) and, for a host who is alone, buys and moves.
- Lobby and packs alone: a second game folder of empty pack folders, laid out as in
  `crates/sims4friends/tests/common/mod.rs`. Then `SIMS4FRIENDS_CONFIG=<own file> sims4friends join 127.0.0.1
  --no-launch --ipc-port 0 --game-dir … --user-dir …`, host without `--no-save`.
