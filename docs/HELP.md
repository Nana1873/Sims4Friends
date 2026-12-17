# Help

[When something does not work](#when-something-does-not-work) · [If somebody drops out](#if-somebody-drops-out) ·
[WireGuard](#wireguard) · [Updates](#updates) · [Folders and logs](#folders-and-logs) · [Language](#language) ·
[Console](#console) · [Building it yourself](#building-it-yourself)

## When something does not work

First click **Check installation** in the window; Sims4Friends fixes most things there by itself.

| What you see | What to do |
|---|---|
| Host not found or not reachable | Is the lobby open? The right address (LAN or tunnel)? Look at the host's firewall with “Check installation”. |
| “The lobby is locked.” | Only those who were there when it was locked can come back in. Otherwise the host has to unlock it. |
| “The Sims 4 is not running” | Check whether Steam is asking something (then “Continue”) or updating. Otherwise “Start again”. |
| “The Sims 4 was not found” | Choose the game folder under “Settings”. |
| Nothing is shared in the game | Restart the game; script mods must be allowed and other multiplayer mods off. |
| `sims4friends.exe` is missing after an update | Rename `sims4friends.exe.old` to `sims4friends.exe`. |

Still stuck? [Report it](https://github.com/Nana1873/Sims4Friends/issues) and say what you did and which version you have.
Logs help, but they contain names of players and Sims: look through them before you post them.

## If somebody drops out

- **While still loading:** Sims4Friends reconnects by itself and the host's game waits.
- **In the world,** also when somebody's game has closed: that player comes back when everybody loads anew together. The
  host saves and quits the game, the others quit without saving. Once all games are closed, everybody gets the newest
  save, and the host clicks **Start game** again.

## WireGuard

Sims4Friends uses the tunnel you already have. The search asks the addresses there that share their first three numbers
with your own. If it finds nothing, type in the host's tunnel IP.

- `ping <tunnel IP of the host>` must work from the player. If not: `AllowedIPs` must cover the whole tunnel network
  (e.g. `10.8.0.0/24`), and a central WireGuard server must forward between the peers.
- The host needs incoming TCP 27460, and UDP 27461 for the search.
- If the transfer of the save breaks off, set the MTU of the tunnel to 1280 for everybody.

## Updates

- **Game:** if somebody has an older version, Sims4Friends asks, backs up the saves and starts the update in Steam or the
  EA App.
- **Sims4Friends:** a new version is shown at the top of the window and only installed when you click it. Only versions
  signed by the project are accepted. The host updates first.
- **Host and player have different versions of Sims4Friends:** the player takes over the host's after being asked. Only
  agree if it really is your host.

## Folders and logs

In the Sims folder under Documents (`Electronic Arts\The Sims 4`, its name depends on the game's language):

| Folder | What is in it |
|---|---|
| `Sims4Friends_Backups` | Copies of saves, made before packs are switched off or the game is updated |
| `Sims4Friends_Mod-Backups` | Mods that were replaced by the host's |
| `Sims4Friends_disabled` | Other multiplayer mods; `sims4friends restore-mods` brings them back |

Logs: `sims4friends-log.txt` next to the exe, and `Mods\Sims4Friends\sims4friends_mod.log` in the Sims folder. During a round
the host also gets those of the players, as `sims4friends-log-from-<name>.txt`.

## Language

English and German, for the program and its texts in the game. It starts in the language of Windows; change it under
**Settings**. Everybody can use their own language.

## Console

Everything also works without the window:

```
sims4friends host --name Anna
sims4friends join 192.168.1.22 --name Ben
```

In the host's console `help` shows the commands (`admit`, `lock`, `start` …). With `--code <room code>` whoever knows the code
comes in without being asked about. `--language en` or `--language de` sets the language. All commands and options:
`sims4friends --help`, `sims4friends host --help`.

## Building it yourself

```
cargo build --release -p sims4friends
cargo test --workspace
cd mod && python -I -B -m unittest discover -s tests
```

The tests of the mod need Python 3.7, as in the game. The program is then in `target\release\sims4friends.exe`. If the linker
fails with `LNK1104`, the path is too long; build with `--target-dir C:\t` then.
