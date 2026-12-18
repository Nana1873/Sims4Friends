# Review rules

For whoever reviews a change here, person or agent. The project's rules are in `CLAUDE.md`, the structure in
`docs/ARCHITECTURE.md`, the goals in `docs/SYNC_REQUIREMENTS.md`. This file only says what counts as a finding.

## What is a bug here

Report these as important, each with the path that leads to it:

- **The game can crash or hang.** An exception that leaves the mod, code that touches the game outside the game thread
  (the network thread may only queue), anything that blocks the game thread, a pause or loading screen that waits for a
  player who is gone or never reports (`Session.expected`, `copy_wait`).
- **Players see different worlds.** A change shown at a player without the host's confirmation, simulation that runs at a
  player, an object or Sim that exists, moves or is numbered differently at host and player, a message one side sends
  and the other does not handle. The failures named in `SYNC_REQUIREMENTS.md` ("must not occur") belong here.
- **The host trusts another player.** Everything that arrives from a peer is input from outside: commands, ids, counts,
  sizes, file names in a `FileRequest`, pictures, log lines. The host checks it first and does all or nothing. A
  missing check, a path that can leave its folder, a size without a limit.
- **The network rules are loosened.** A connection that does not go through `addr::is_allowed_peer`, internet use
  outside `crates/sims4friends/src/update`, a file or update accepted without its SHA-256, HMAC or signature check, a
  change to the frozen bootstrap part of `sims4friends-proto`, the test channel reachable over the network or with
  other players in the session.
- **Saves and game files are at risk.** A save overwritten or changed without a backup, a write into the game's
  installation, a test that touches the real Documents or Mods folder or starts the game or Steam.
- **The mod does not run in the game.** Syntax or library newer than Python 3.7, a module the game does not ship
  (`ctypes` instead of `_ctypes`), a fixed address in the program without the check that it was found exactly once.
- **Something private gets into the repository.** Names, personal paths, addresses, saves, parts of game files.

## Changes from outside

Players run the exe on their own PC, and it updates itself. In a pull request from somebody else, report every change
to the following as important, also when it looks harmless, and say what it would let the change do:

- What decides which update a launcher accepts: `crates/sims4friends/release-keys.txt`, `crates/sims4friends/src/update`,
  `selfupdate.rs`, `tools/signing.py`, `tools/package.py`.
- What runs while building: `build.rs`, `.cargo/config.toml`, a new or changed dependency in any `Cargo.toml`
  (allowed ones are in `[workspace.dependencies]`), `Cargo.lock` entries that do not follow from that.
- Files nobody can read: `mod/sims4friends_mod/_autoload.pyc` or any other binary. A changed binary is rebuilt by the
  owner, never taken from the pull request.
- Native code and memory access in `native.py` and `photos.py`.
- Code or files that come from another multiplayer mod, and anything from the game itself. If the origin of a larger
  new piece is not clear, ask for it.

Do not build or run a pull request from outside before these were read.

## Structure

`CLAUDE.md`, "Keep it simple", is meant literally. Report a second mechanism for a job an existing one does, a flag for
something that existing state already says, an exception to an exception, and diagnostics left over from a hunt. Name
the existing mechanism with file and line; without that it is not a finding.

## Evidence

- Every claim about what the code does names file and line. Read the callers before saying something is unused or
  unchecked.
- A claim about what the game does names the section of `docs/GAME_API.md` it rests on. If there is none, say that it is
  an assumption; nobody can run the game during a review.
- If a finding occurs in several places, list all of them in one finding, not the first one only.

## Skip

- `target/`, `dist/`, `test-runs/`. `Cargo.lock` only where it follows from a `Cargo.toml` in the same change.
- What the tests already check: missing German translations.
- CRLF line endings in `runtime.py`, `gamehooks.py`, `test_roles.py` and `GAME_API.md`: intended.
- Formatting, and wording of comments and commit messages.

## Small things

Style, naming and taste are nits. At most five per review, the most useful ones; none is fine. On a second review look
only at what changed since the first.
