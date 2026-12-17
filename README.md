# Sims4Friends

**Play The Sims 4 together.** One player hosts, up to eight others join and play along in the same household, each
with a Sim of their own. On your home network, or over a tunnel such as WireGuard.

No account, no server on the internet, free and open source. An unofficial fan project.

![The lobby: who is in and who is ready](docs/images/lobby.png)

> **This is a test version.** The basics work with real players, other things are new or still missing:
> see [What works](#what-works). Back up your saves before you play.

[Download](https://github.com/Nana1873/Sims4Friends/releases) ·
[What works](#what-works) · [Getting started](#getting-started) · [Network and privacy](#network-and-privacy) ·
[Help](docs/HELP.md) · [What is new](CHANGELOG.md)

## What it does

You all play in the same world, at the same time. Everybody controls a Sim of the household on their own PC and sees what
the others are doing. The world is the host's: the host's save, household and money.

Sims4Friends takes care of the rest. Before you start, it checks that everybody has the same game version, sorts out different
packs, hands out the host's save and starts the game. It never changes or copies game files, and everybody needs their own
copy of The Sims 4.

## What works

<table>
<tr>
<th width="33%" align="left">Works</th>
<th width="33%" align="left">New</th>
<th width="33%" align="left">Not possible yet</th>
</tr>
<tr>
<td valign="top">
<i>we have played with it</i>
<ul>
<li>Control your own Sim: talk, cook, play, use things</li>
<li>Pause and change the speed</li>
<li>Travel together</li>
<li>Use your Sim's inventory</li>
<li>Take photos and show them to the others</li>
<li>Buy and sell furniture</li>
<li>Play together with different packs (only those you all have are on)</li>
<li>Save: the host saves for everybody</li>
<li>Go on after somebody had to quit, with the newest save</li>
</ul>
</td>
<td valign="top">
<i>works in our tests, hardly played yet</i>
<ul>
<li>Move and turn furniture, hang it on the wall, put things on tables</li>
<li>Use the household inventory</li>
<li>Questions and windows only for the player whose Sim they are about</li>
<li>Change the colour of furniture *</li>
<li>Furnish at the same time *</li>
<li>Talk to the same Sim without cutting each other off *</li>
</ul>
</td>
<td valign="top">
<i>what is still missing</i>
<ul>
<li>Build walls, floors and roofs (only the host can, the game is paused meanwhile)</li>
<li>Create a Sim, change looks, outfits and tattoos (only the host can)</li>
<li>Bring your own Sim along</li>
<li>Be in different places: everybody is always on the same lot</li>
</ul>
</td>
</tr>
</table>

\* From the next version on, not in 0.6.1.

**Not tried yet:** going to work with another player's Sim, more than three people, very long evenings, Linux.

## Getting started

**You need**

- Windows 10 or 11 and The Sims 4 on PC, from Steam or the EA App
- the same [zip of Sims4Friends](https://github.com/Nana1873/Sims4Friends/releases) for everybody, unpacked into a
  folder of its own (not the Mods folder)
- one network for all PCs: at home, or a [tunnel such as WireGuard](docs/HELP.md#wireguard)

Windows may warn at the first start, because the program has no paid certificate. When the firewall asks, allow private
networks.

**Host**

1. Start the game on your own and prepare a save to play in: one household with a Sim for everybody who plays along. Players cannot
   create Sims themselves; if there are too few, they share them. Then save and quit the game.
2. Open `sims4friends.exe`, choose the save under **Host a game**, then **Open lobby**.
3. Click **Admit** for everybody who wants to join.
4. When all are ready: **Lock lobby**, then **Start game**.

**Join**

1. Open `sims4friends.exe`, pick the host under **Join** or type in the IP address, then **Join**.
2. Wait until the host admits you. Version, mod and save are then set up for you, with a question where something is replaced.
3. When the host starts, your game opens too and loads the household.

With the EA App everybody starts the game themselves; Sims4Friends says when. The game stays paused until everybody is in
the world.

Something does not work? Click **Check installation** in the window first, then see [Help](docs/HELP.md).

## Your saves, packs and mods

- **Saves:** players get the host's save in a slot of its own. Your own saves are never overwritten.
- **Packs:** what not everybody has stays off for the round. Things from those packs can disappear from the shared save, so a
  copy is made first.
- **Mods:** differences are shown. Nothing is copied unless you switch on “Copy missing mods from the host”. Only do that
  for a host you trust.
- **Other multiplayer mods** cannot run at the same time. They are moved aside after you are asked, and can be put back.

## Network and privacy

Your PCs talk to each other directly. There is no server of ours in between, and we get nothing from you: no accounts, no
statistics.

- **The host gets** your name, your game version, your packs, what you do in the game, the photos you take there, and logs
  and error reports for finding faults. Names of your mods can appear in those.
- **You get** the host's save, the list of the host's mods and everything that happens in the world. Mods or
  the host's version of Sims4Friends only if you agree.
- **The internet** is only used to look for a new version on GitHub at the start. You can switch that off under **Settings**.
- **Little traffic:** about 5 to 15 KB per second in a recorded round with three people, more while loading and travelling.

**Only play with people you trust, on a network you trust.** The host decides who comes in, but the data is not encrypted on
its way; over WireGuard the tunnel does that. Anybody can choose any name, so compare the address when in doubt.

<details>
<summary>Ports, for firewall and tunnel</summary>

| Connection | Port | What for |
|---|---|---|
| Player to host | TCP 27460 | Everything in the round |
| Searching for a host | UDP 27461 | The host's name, game version and number of players |
| Program to game, on the same PC | TCP 27462 | Never leaves the PC |

Only private addresses are accepted, never public ones. Nothing has to be forwarded on the router.

</details>

## For developers

Launcher in Rust (`crates/`), mod in Python (`mod/`).

```
cargo build --release -p sims4friends
cargo test --workspace
```

[Architecture](docs/ARCHITECTURE.md) · [The mod](mod/README.md) · [Open points](docs/OPEN.md) ·
[Goals](docs/SYNC_REQUIREMENTS.md) · [Facts about the game](docs/GAME_API.md)

## License

[GPL-3.0-or-later](LICENSE): you may use, change and pass it on; whoever passes it on must provide the source code under the
same license.

Not by Electronic Arts or Maxis. The Sims is a trademark of Electronic Arts.
