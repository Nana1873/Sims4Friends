# Sims4Friends

**Co-op multiplayer for The Sims 4**

Play The Sims 4 together, on your own network or through a tunnel such as **WireGuard**: one player hosts, up to eight
others play along in the host's world. Unofficial, without accounts and without a server on the internet.

- One program for everybody: `sims4friends.exe`. The mod for the game is inside it.
- Everybody needs their own copy of the game. Game files are never changed or copied; only Steam or the EA App updates
  the game.
- Playing uses private addresses only, never the open internet. Only the search for a new version asks GitHub at the
  start; you can switch it off under **Settings**.

> **Playing together is still being built.** Talking, menus, time, money, movement and travelling together have worked with
> three players. Buy mode for players is new and has only been tested with simulated players. Not for players yet: building
> and Create a Sim. Everything else that is open is listed in [docs/OPEN.md](docs/OPEN.md). Back up your saves first.

The program is in English and German. It starts in the language of Windows; change it under **Settings**, or on the console
with `--language en` or `--language de`. The texts in the game follow the launcher. Everybody can use their own language.

## What you need

- Windows 10 or 11 and The Sims 4 for PC, through Steam or the EA App, for everybody.
- The same zip of Sims4Friends for everybody, unpacked into a folder of its own (not into the Mods folder).
- All PCs in one network: at home, or connected by a tunnel such as WireGuard.

The program has no paid Windows certificate, so Windows may warn at the first start. Only use a zip from the releases of this project, or
build it yourself (see below). When the firewall asks, allow private networks.

## How it works

**Host**

1. Save in the game and quit the game.
2. Open `sims4friends.exe`, choose the save under **Host a game**, then **Open lobby**.
3. When somebody wants to join, click **Admit**. This holds until you close the lobby.
4. When everybody is ready: **Lock lobby**, then **Start game**.

**Players**

1. Open `sims4friends.exe`, pick the host from the list under **Join** or type in its IP address, then **Join**.
2. Wait until the host admits you. The rest happens by itself: same version, mod and save.
3. When the host starts, your game opens too and loads the household.

If Steam asks something at the start, click "Continue". The host's game stays paused until everybody is in the world.

**If something breaks off during the round**

- The connection drops, the game still runs: Sims4Friends reconnects by itself and the host's game waits. What happened in
  between can be missing in that player's game; a message in the game says so. Then load anew together.
- Loading anew together, also when somebody's game has closed: the host saves and quits the game, the others quit without
  saving. Once all games are closed, everybody gets the newest save, and the host clicks **Start game** again.

## Good to know

- **Packs:** You play with the packs that everybody has. The others stay off for the round. Things from them can disappear
  from the save, so a copy is made first in `Sims4Friends_Backups`.
- **Save:** Players get it in a slot of its own; their own saves are never overwritten. When the host saves during the
  round, the new state is handed out by itself.
- **Game update:** If somebody has an older version, Sims4Friends asks, backs up the saves and starts the update in
  Steam or the EA App.
- **New version of Sims4Friends:** It is shown at the top of the window and only installed when you click it. Only versions
  signed by the project are accepted. The host updates first.
- **Different version of Sims4Friends:** The player takes over the host's version after being asked.
- **Mods:** Differences are shown. “Copy missing mods from the host” takes them over;
  replaced files are then in `Sims4Friends_Mod-Backups`. Only switch this on for a host you trust.
- **Other multiplayer mods** are moved to the folder `Sims4Friends_disabled` after you are asked.
  `sims4friends restore-mods` brings them back.
- **EA App:** Here everybody starts the game themselves; Sims4Friends says when and how.

## WireGuard

Sims4Friends uses the tunnel you already have. The search asks the addresses there that share their first three numbers
with your own. If it finds nothing, type in the host's tunnel IP.

- `ping <tunnel IP of the host>` must work from the player. If not: `AllowedIPs` must cover the whole tunnel network
  (e.g. `10.8.0.0/24`), and a central WireGuard server must forward between the peers.
- The host needs incoming TCP 27460, and UDP 27461 for the search. Nothing has to be forwarded on the router.
- If the transfer of the save breaks off, set the MTU of the tunnel to 1280 for everybody.

## When something does not work

First click **Check installation** in the window; Sims4Friends fixes most things there by itself.

| What you see | What to do |
|---|---|
| Host not found or not reachable | Is the lobby open? The right address (LAN or tunnel)? Look at the host's firewall with “Check installation”. |
| “The lobby is locked.” | Only those who were there when it was locked can come back in. Otherwise the host has to unlock it. |
| “The Sims 4 is not running” | Check whether Steam is asking something or updating. Otherwise “Start again”. |
| “The Sims 4 was not found” | Choose the game folder under “Settings”. |
| Nothing is shared in the game | Restart the game; script mods must be allowed and other multiplayer mods off. |
| `sims4friends.exe` is missing after an update | Rename `sims4friends.exe.old` to `sims4friends.exe`. |

Logs: `sims4friends-log.txt` next to the exe and `Mods\Sims4Friends\sims4friends_mod.log` in the Sims folder. During a round
the host also gets those of the players, as `sims4friends-log-from-<name>.txt`.

## Security

Meant for friends on your own LAN or tunnel, not for networks of strangers or open Wi-Fi.

- The host decides who comes in. Anybody can pick any name, so compare the address when in doubt. Whoever is in gets the
  save.
- The data crosses the network unencrypted. Somebody listening there can see it and pose as an admitted player. Over
  WireGuard the tunnel encrypts it.
- Players are asked before they take over the host's program. Only agree if it really is your host.

## Console

Everything also works without the window:

```
sims4friends host --name Anna
sims4friends join 192.168.1.22 --name Ben
```

In the host's console `help` shows the commands (`admit`, `lock`, `start` …). With
`--code <room code>` whoever knows the code comes in without being asked about. All commands and options:
`sims4friends --help`, `sims4friends host --help`.

## Building from source

```
cargo build --release -p sims4friends
cargo test --workspace
cd mod && python -I -B -m unittest discover -s tests
```

The program is then in `target\release\sims4friends.exe`. If the linker fails with `LNK1104`, the path is too long; build with
`--target-dir C:\t` then. Structure: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), mod: [mod/README.md](mod/README.md).

## License

[GPL-3.0-or-later](LICENSE): you may use, change and pass it on. Whoever passes on Sims4Friends or a changed version must
provide the source code under the same license.

Unofficial fan project, not by Electronic Arts or Maxis. The Sims is a trademark of Electronic Arts. Every player needs
their own copy of the game.
