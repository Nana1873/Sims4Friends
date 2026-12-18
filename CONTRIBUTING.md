# Contributing

Thank you for wanting to help. Sims4Friends is small and has a few firm rules; a pull request that follows them is
quick to take in.

## Before you start

- For anything larger than a fix, open an issue first and say what you want to change. `docs/OPEN.md` lists what is
  open, `docs/SYNC_REQUIREMENTS.md` the goals and their order, `docs/ARCHITECTURE.md` the structure.
- One pull request does one thing. Small ones are read sooner.

## Rules that are not negotiable

- **Your own work only.** No code and no files from other multiplayer mods, and nothing from the game itself: no game
  files, no parts of them, no decrypted copies. Ideas from public open source mods are fine if you checked them against
  the game; say where an idea comes from.
- **The game stays as it is.** Nothing changes game files, copies them between players, touches the copy protection or
  starts the game any other way than through Steam or the EA App.
- **Private and tunnel addresses only.** No relay, no accounts, no internet use. The one exception is the search for
  updates in `crates/sims4friends/src/update`.
- **Nothing private in the repository.** No names, personal paths, addresses or saves, also not in logs, pictures and
  test data.
- **English everywhere:** code, comments, documents, file names, commit messages, log lines.

## Code

- The launcher is Rust with standard threads and blocking sockets, no async runtime. New dependencies only if there is
  no other way; say why in the pull request.
- The mod is Python 3.7 and uses only what the game ships. Errors must never crash the game: the network thread only
  queues, and everything that touches the game runs in the game thread.
- A text players see is written in English in the code and needs its German entry: launcher `t!("…")` with
  `crates/sims4friends-lang/de/*.json`, mod `tr("…")` with `lang_de.py`. The tests check both.
- Before adding a hook, flag, message or helper, look for one that already does the job and extend it.
- Binary files are not accepted in a pull request. If one has to change, say so and it is rebuilt here.
- The part of `sims4friends-proto` marked as frozen stays as it is; different versions rely on it to understand each
  other.

## Tests

Both have to pass:

```
cargo test --workspace
cd mod && python -I -B -m unittest discover -s tests
```

Run the second one with Python 3.7, as in the game. GitHub runs both on every pull request and every push to `main`
(`.github/workflows/ci.yml`). Tests never write to the real Documents or Mods folder or the game's
installation and start neither the game nor Steam; they use temporary folders. A change to the mod's behaviour gets a
test against `mod/tests/fakegame.py`.

If you tried it in the real game, say with which game version and how many players, and use a copy of a save, never the
original.

## What happens to a pull request

It is reviewed by the rules in `REVIEW.md`. Changes to updates, signing, the build or dependencies are looked at most
closely, so keep them apart from everything else. Releases and their signatures are made by the owner only.

## License

Sims4Friends is under [GPL-3.0-or-later](LICENSE). By opening a pull request you agree that your contribution is under
the same license and that you have the right to give it.
