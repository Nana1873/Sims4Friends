# Sims4Friends – architecture

Sims4Friends is an independent LAN multiplayer solution for The Sims 4, written from scratch. No account, no server on
the internet, no relay: one player hosts, up to 8 others connect directly by IP (LAN or WireGuard).

**Not negotiable**

- Written by ourselves: no code and no files from other multiplayer mods. Single ideas come from public open source mods
  (S4OM, s4-online) and were checked against the game itself. The launcher recognises other mods by file name only, moves
  them aside after asking and never opens or copies them.
- Game files are never changed and never copied between players. Only Steam or the EA App carries out a game update;
  Sims4Friends just triggers it and waits.
- Connections only from/to private addresses (RFC1918, CGNAT 100.64/10, link-local, loopback, IPv6 ULA/link-local).
  The one exception is the search for a new version (see “Updates from GitHub”).
- Tests never write to the real Documents/Mods folder or the game installation, start neither the game nor Steam and
  change no firewall. Everything goes through temporary directories.

## Building blocks

```
 Sims 4 (Host)                                   Sims 4 (Client 1..8)
   sims4friends_mod (Python 3.7, in the game)      sims4friends_mod
        │ TCP 127.0.0.1:27462 (IPC)                    │
   sims4friends.exe ─── TCP <LAN/WG-IP>:27460 ──── sims4friends.exe
   (Host)          UDP 27461 broadcast search       (Client)
```

| Crate / folder | Task |
|---|---|
| `crates/sims4friends-proto` | Protocol: framing, messages, auth, version comparison. **Frozen** is its bootstrap part (what different versions must understand of each other, see `lib.rs`): do not change that. |
| `crates/sims4friends-net` | Host server, client connection, handshake, file transfer, search, address rules, IPC bridge to the mod. |
| `crates/sims4friends-doctor` | Find game/folders, read versions, detect and fix problems, install the mod, self-update, save slots, mod inventory. |
| `crates/sims4friends-lang` | The language of the texts players see: English in the code (`t!`), German in `de/*.json`. Texts for other players travel in English (`wire!`) and are translated where they are shown (`received`). The mod does the same in `lang.py`/`lang_de.py`. |
| `crates/sims4friends` | The program `sims4friends.exe` (window and CLI), embeds the mod, wires everything together. |
| `mod/sims4friends_mod` | Python script mod (**Python 3.7** syntax, only the game's standard library). |

Concurrency: standard threads and blocking sockets, **no** async runtime. Allowed dependencies are in
`[workspace.dependencies]` of the root `Cargo.toml` (enable per crate with `name.workspace = true`). Further crates only
if absolutely necessary.

## Joining

1. The client connects, `Hello` → `Challenge` → `AuthResponse` → `AuthOk` (room code by HMAC, see
   `sims4friends_proto::auth`). Without a room code the host reports `HostEvent::Knock`, keeps the client waiting with
   `Ping` and waits for `Host::answer_knock`; `AuthOk.pass` then counts as room code as long as the host runs.
2. The client computes `sims4friends_proto::version::compare(local, host)` and fixes in this order:
   - `Launcher`: fetch the release with the host's version from GitHub (see “Updates from GitHub”), replace its own
     exe, restart with the same arguments. The host hands out no program.
   - `Mod`: reinstall the embedded mod; if still different after that, `FileRequest{Mod}`.
   - `Game` with `local_older`: send `Status{UpdatingGame}`, trigger the update in Steam/EA, poll until the version
     matches, then go on. Otherwise `Status{HostMustUpdateGame}` – the host's launcher triggers its update.
3. `Ready` (with the current identity). The host checks `version::compatible`, answers `Welcome` or `Reject{Mismatch}`.
4. Optional: save (`FileRequest{Save}`) and mod list (`ModList`, comparison; copying only with `--sync-mods`).
5. After that only `Game` frames (opaque to the launcher), `PeerEvent`, `Notice`, `Ping/Pong`.

`Game` routing: client → host always through the host. `peer` = target when sending, source when delivering. The host
launcher forwards `BROADCAST_PEER` to everybody except the sender, otherwise to the one target; frames addressed to the
host go to the local mod.

## Lobby

1. Everybody lands in the lobby. The host sends it in full after `Welcome` and at every change (`Lobby`); every launcher
   reports its own line (`LobbyReport`: state, packs, checksum of the save, whether it left the round).
2. States (`PlayerState`): `checking` → `syncing` → `ready` → `starting` → `in_game` (mod connected) → `in_world`
   (household loaded).
3. The pack plan is the intersection of all players' packs (`PackPlan::from_players`); whatever somebody has beyond that
   is switched off by their start (`PackPlan::disabled_for`). The save is backed up first
   (`saves::backup_before_pack_change`).
4. When the host locks the lobby, plan and save are fixed, and nobody new comes in. Whoever was there at that moment and
   loses the connection may come back and keeps their ID.
5. `LobbyStart` starts the game for everybody, only through Steam and never directly through the game's exe. With the EA
   App and with `--no-launch` the launcher says what to do.
6. The host launcher tells its mod in `Session.expected` whom to wait for; the game stays paused until then.
7. When the host saves in the game, the new state is offered as soon as the file no longer changes (the game does not
   write it in one go).

For tests without input: `--auto-lock <n>` and `--auto-start`. If `SIMS4FRIENDS_TEST_LAUNCH_LOG` is set, the launcher
writes the command line to this file instead of starting anything.

## Public API that `crates/sims4friends` relies on

### sims4friends-net
```rust
pub mod addr {
    pub fn is_allowed_peer(ip: std::net::IpAddr) -> bool;
    pub enum IfaceKind { Lan, Tunnel, Loopback, Other }
    pub struct Iface { pub name: String, pub ip: std::net::IpAddr, pub kind: IfaceKind }
    pub fn list_interfaces() -> Vec<Iface>;   // tunnel: /32 address, name/description contains wg/wireguard/tun/tailscale, …
}
pub mod discovery {
    pub struct Announce { pub name: String, pub port: u16, pub game_version: String, pub players: u8 }
    pub struct Found { pub addr: std::net::SocketAddr, pub announce: Announce }
    pub fn spawn_responder(announce: impl Fn() -> Announce + Send + 'static) -> anyhow::Result<Responder>; // stops on drop
    pub fn probe(timeout: std::time::Duration) -> Vec<Found>;  // broadcast on every LAN interface
}
pub trait FileProvider: Send + Sync {   // provided by the host
    /// Path + display name for a request; None = not available.
    fn resolve(&self, what: sims4friends_proto::FileKind, name: &str) -> Option<(std::path::PathBuf, String)>;
}
pub mod host {
    pub struct HostConfig { pub bind: Vec<std::net::SocketAddr>, pub room_code: String,
        pub identity: sims4friends_proto::Identity, pub files: std::sync::Arc<dyn crate::FileProvider>,
        pub save: Option<sims4friends_proto::FileMeta> }
    pub enum HostEvent { Joined(PeerInfo), Left(PeerInfo), Status{peer_name:String, status:Status},
        Game(GameMsg /* peer = source, addressed to the host */), Rejected{addr:SocketAddr, reason:String} }
    pub struct Host; // cloneable/Arc
    impl Host {
        pub fn start(cfg: HostConfig) -> anyhow::Result<(Host, std::sync::mpsc::Receiver<HostEvent>)>;
        pub fn local_addrs(&self) -> Vec<SocketAddr>;
        pub fn peers(&self) -> Vec<PeerInfo>;            // incl. host (id 0)
        pub fn send_game(&self, msg: GameMsg);            // peer = target
        pub fn notice(&self, text: &str);                 // to all clients
        pub fn set_identity(&self, id: Identity);         // after its own game update
        pub fn shutdown(&self);
    }
}
pub mod client {
    pub struct ClientConfig { pub addr: SocketAddr, pub room_code: String, pub identity: Identity,
        pub connect_timeout: Duration }
    pub struct Pending { pub host: Identity, pub mismatches: Vec<sims4friends_proto::version::Mismatch>, /* connection */ }
    pub fn connect(cfg: ClientConfig) -> Result<Pending, ConnectError>;   // up to and including AuthOk
    impl Pending {
        pub fn send_status(&mut self, s: Status) -> anyhow::Result<()>;
        /// Loads into `dest` (first `dest.part`, then rename), checks size + SHA-256.
        pub fn fetch(&mut self, what: FileKind, name: &str, dest: &Path, expect_sha256: Option<&str>,
                     progress: &mut dyn FnMut(u64, u64)) -> anyhow::Result<FileMeta>;
        pub fn fetch_bytes(&mut self, what: FileKind, name: &str) -> anyhow::Result<Vec<u8>>; // e.g. ModList
        pub fn ready(self, identity: Identity) -> Result<(Session, Receiver<ClientEvent>), ConnectError>;
    }
    pub enum ClientEvent { Peer(PeerEvent), Game(GameMsg), Notice(String), Closed(String) }
    pub struct Session { pub welcome: Welcome, .. }  // send_game(&self, GameMsg), close(&self)
    pub enum ConnectError { BadRoomCode, NotLan, Full, Rejected(Reject), Io(..), Proto(..) }
}
pub mod ipc {   // bridge launcher <-> mod, 127.0.0.1 only
    pub enum ModEvent { Connected(ModHello), Game(GameMsg /* peer = target */), Disconnected }
    pub struct Bridge;
    impl Bridge {
        pub fn start(port: u16, token: String, test_channel: bool) -> anyhow::Result<(Bridge, Receiver<ModEvent>)>; // port 0 = pick a free one
        pub fn port(&self) -> u16;
        pub fn set_session(&self, s: sims4friends_proto::Session);   // remembers the state, sends it again after a reconnect
        pub fn deliver(&self, msg: GameMsg);                     // peer = source
        pub fn peer_event(&self, e: PeerEvent);
        pub fn notice(&self, text: &str);
        pub fn is_connected(&self) -> bool;
    }
}
```

### sims4friends-doctor
```rust
pub struct Install { pub game_dir: PathBuf, pub user_dir: PathBuf, pub mods_dir: PathBuf,
    pub platform: Platform /* Steam{library, appid 1222670} | Ea | Unknown */ }
pub fn locate(overrides: &Overrides) -> anyhow::Result<Install>;  // user_dir: localised name, newest Options.ini wins
pub fn game_version(i: &Install) -> Option<String>;               // Game/Bin/Default.ini [Version] gameversion
pub fn game_build(i: &Install) -> Option<String>;                 // Steam appmanifest buildid

pub enum Severity { Info, Warn, Blocker }
pub struct Finding { pub id: &'static str, pub severity: Severity, pub text: String, pub fix: Option<Fix> }
pub enum Fix { /* each variant describes exactly one reversible action */ }
pub fn diagnose(i: &Install, ctx: &Ctx) -> Vec<Finding>;
pub fn apply(i: &Install, fix: &Fix, ctx: &Ctx) -> anyhow::Result<String>;  // returns what was done

pub mod modinstall { pub fn install(i:&Install, ts4script:&[u8], cfg:&ModConfig) -> Result<PathBuf>;
                     pub fn installed_sha256(i:&Install) -> Option<String>; pub fn uninstall(i:&Install) -> Result<()>; }
pub mod gameupdate { pub fn trigger_with(i:&Install, sys:&dyn System) -> Result<String>;
                     pub struct UpdateWatch; /* poll(i, sys) -> UpdateState, until `done` */ }
pub mod selfupdate { pub fn swap_and_spawn(current:&Path, new_exe:&Path, expect_sha256:&str, args:&[OsString], spawn:…) -> Result<()>;
                     pub fn cleanup_old(); }
pub mod saves { pub fn list(i:&Install) -> Vec<SaveInfo>; pub fn newest(i:&Install) -> Option<SaveInfo>;
                pub fn import(i:&Install, file:&Path) -> Result<SaveInfo>; /* free slot, never overwrites */ }
pub mod modlist { pub fn scan(mods_dir:&Path) -> Vec<ModEntry>; pub fn diff(local:&[ModEntry], host:&[ModEntry]) -> ModDiff; }
```

The signatures are an overview and may differ in detail; the code is authoritative.

## The mod (Python)

- Loads `Mods/Sims4Friends/sims4friends.json` (`ModConfig`), connects over TCP to `127.0.0.1:<ipc_port>`, sends `ModHello`,
  gets `Session`. The network runs in a daemon thread; everything that touches the game is put in a queue and worked off
  in the game thread. Errors must never crash the game.
- Host: records what the game sends to its own client and forwards it in `Game` frames; carries out the players'
  commands.
- Client: feeds the host's messages into its own game client, sends its own inputs to the host as commands.
- Channels (`GameMsg.channel`): 1 = host→client game messages, 2 = client→host commands, 3 = control/JSON, 4 = chat.

## Launcher window

- `sims4friends.exe` without a command opens the window (egui/eframe). All console commands remain; `sims4friends konsole`
  is the guided mode, in the test sandbox also the start without a command.
- `hosting::run` and `joining::run` run unchanged on a thread of their own in the same process. `ui.rs` is the seam
  (`Event`, `Question`, `type_command`). `gui/state.rs` holds state and actions, `gui/view.rs` draws, `gui/theme.rs` is
  colours and building blocks.
- `say` ends up in the log, "! …" and `ui::alert` additionally as a yellow hint. Pure console tips use
  `ui::console_only`; `ui::for_window` replaces phrases such as “Ctrl+C”.

## Starting the game, and packs

- `starts.rs` remembers the last start (packs switched off, time) in `sims4friends-packs-off.json`; within 5 minutes
  nothing is started twice. `play::OwnGame` watches the own game, the same for host and player.
- `sims4friends-packs.json` separates `packs` (confirmed by the game) and `guessed` (only folders seen). If the game
  suddenly no longer reports most packs, the known list stays until the loss has lasted 24 hours
  (`OwnPacks::sudden_loss`).

## The household loads by itself

- "Resume game" loads the household from the file with the **newest modification date**, "Load game" always goes through
  the world map. So `saves::bring_to_front` gives the shared save the newest date before the start. If the save was last
  saved with a pack that is now missing, the game only opens the list (`SaveSlotData` field 17).
- **The launcher presses "Resume game"** (`autoload.rs`, Windows only): It reads the picture of the game window, even
  when it is covered (`PrintWindow`), recognises the menu by its colours and sends the click as a message to the window
  of `TS4_x64.exe`; the mouse pointer stays where it is. Only the button shows the loading screen until the house is
  finished.
- **The fallback is the call inside the program** (`native.py`), if the launcher does not recognise the menu for 10 s.
  It loads the same way but first shows an empty house, also when it comes later (compared in the game).
- `native.py` searches memory for the place with which the game calls menu functions by name (shape of the code, must
  occur exactly once), asks `MainMenu_CanGoDirectToLiveMode` and on yes calls `MainMenu_GoToLiveMode`. The game ships
  `_ctypes`, not `ctypes`. Nothing in the program is changed.
- The menu runs on the thread of the game window, the scripts on another one. So the window thread makes the call
  itself, through `WH_GETMESSAGE` and a few bytes of machine code (`_relay`); Python in there could wait for the
  scripts.
- Sequence of the fallback: `Session.resume` from the launcher, `ModState.loading` as the answer.
- In version 1.130.84.1020: call by name RVA 0xda9e90, registration 0xdae150, GoToLiveMode 0x1fad60.

## Travel

The host intercepts `MSG_TRAVEL_SIMS_TO_ZONE` (239) before it would be streamed to players: Its own game travels, every
ready player gets the control message `travel` (zone, Sims) and counts as "travelling along". That player's mod releases
its own world (without `unready`) and creates the same travel situation, so its game travels by itself. Whoever travels
along gets no `host_away` on leaving the world. On the new lot the host waits (pause as at the start) for everybody who
travels along until their loading screen is gone (`LobbyReport.travelling`, which puts them into `Session.expected`);
they keep their Sim if it travelled along, even if the host now controls it
itself. If the trip does not start at the player, it sends `unready` and is not expected.

On arrival the host's game makes the first Sim of the travel list active, so on a trip of a player that player's Sim. On
leaving, the host remembers its own one (`HostCtl.host_sim`) and sets it back if it travelled along. Whoever is assigned
a Sim without a wish first gets one that stands on the lot.

A player loads the destination from its own save from the start: different objects, Sims in other places in other
outfits, the old money. So behind its loading screen it gets a complete copy of the host's world:

1. At the player the mod replaces the last loading step (`_HittingTheirMarksState`, `gamehooks._wrap_spin_up`) with one
   that calls `ClientCtl.copy_begin` shortly before the end: The player becomes active (`loading` = `LOAD_WAITING`),
   sends `ready` with the ids of all visible objects (`view["object_ids"]`) and waits (`copy_wait`, at most `COPY_WAIT`
   = 120 s). Its own game is muted during this time except for `EARLY_PASS_OPS` (heartbeat, time, camera), otherwise the
   loading screen never goes away.
2. The host sends to it only (`only_for`): first, on every “ready”, the data of the Sims its game does not know
   (`sim_ids` of the view, `gamehooks.lend_sim_infos`: Sims made in the round are in no player's save and would not
   be drawn); then (`gamehooks.copy_world`): deletion of all reported objects, all of the host's
   objects anew (order as when a client connects), outfits of all Sims, the panels of the household (`_send_panels`:
   the player's own game stood still during the round and does not know what changed), money; then `copied` with the
   number of the last packet. If the host is not there yet, it asks later with `hello req`, and the player reports again.
3. Once everything up to this number has arrived, the waiting ends. It is applied at the end of the loading step
   (`copy_apply`, `LOAD_SHOWN`), then the loading screen goes away. What its own game sends after that until “World
   ready” only gets through as far as it fills panels the host does not send (`LATE_SHOW_OPS` without
   `HOST_PANEL_OPS`), not with places or routes. If the host has not come by then, those wait in `held` until its copy
   is there or the player goes on alone. A screen that stays up (never seen; a game update could need another operation
   in `EARLY_PASS_OPS`) is left as it is: the host's game stays paused and says for whom, the player quits its game and
   everybody loads anew.

If the host goes away meanwhile, the player gets what was held back of its own world and goes on locally.

The host waits for the player until its launcher reports "in the world" (`Session.expected`), but not for a player whose
game was running and has been quit (`LobbyReport.left`). Joining again in the middle of the session is
not a goal: it loads the lot from the start, and the host refuses if it is not its own. Instead everybody loads anew
(`hosting.rs`, `Reload`), without a button: If somebody quits their game in the middle of the round, everybody gets the
hint (`Lobby.reloading`), everybody quits their game (the host after saving); once all games are closed, the host reads
the save in, the players fetch it, and the round ends (`Host::end_round`: `Lobby.started` becomes false, the lobby stays
locked, nobody gets a `LobbyStart` any more). The host then starts the same lobby once more; the player resets itself at
the end of the round and only starts when its old game has closed completely.

Pauses: The mod drops windows of the host player (`clock.*` with the handle of a window, `rules.is_modal_pause`) at the
host while a player is ready, as it always does at the player. The pause button stays.

## Updates from GitHub

`crates/sims4friends/src/update`; nothing else in the launcher uses the internet.

- At the start the window asks GitHub's list of releases for a newer version (pre-releases too, drafts not). Switched off in
  the settings (`no_update_search`), without internet or without a key in `release-keys.txt` nothing happens.
- A release that the launcher accepts has `update.json` (version, sizes, SHA-256 of zip and exe, the section of the
  changelog in English and German) and `update.sig`, its Ed25519 signature. Both come from `tools/signing.py`; the private key lies outside the
  repository. The signed version has to be the one of the release, so nobody can offer an old release as a new one.
- It is only offered outside a session and only installed after a click: the same zip that players download is fetched and
  checked, its exe replaces the running one (`selfupdate`) and goes on in the window. If it ends at once, the old one comes
  back.
- Who joins a host with another launcher gets, after a question, the release with exactly the host's version
  (`Place::exactly`), also with the search switched off. Without a person at the keyboard it goes on unasked. Only if the host's version is not older than the own one, and
  only if the signed program is the one the host runs (`app_sha256`): a signature says that a release is genuine, not that it
  is current. A host with the older version is told to update; a host with a build that was never published cannot be
  followed. Versions up to 0.6.3 loaded the host's program instead; a host refuses that now with a text that says so.
- The fetching is done by WinHTTP (certificates and proxy of Windows).
- To try it: a debug build takes a test server and key from `SIMS4FRIENDS_TEST_UPDATES` (`<address> <public key>`; it asks
  for `<address>/list` and `<address>/files/v<version>/<name>`). Release builds do not have that.

## Buy mode

- The host needs nothing of its own: what its buy mode does goes to everybody through the stream as object messages.
- At the player `gamehooks.install_world_hooks` intercepts the Python functions that buy mode calls (handler `buy`,
  `ClientCtl.on_buy`): creating and placing also run there (the output is muted), money does not. Once per tick
  everything goes to the host as `sims4friends.buy` (`wire.encode_buy`); an object that was reset becomes a "move" with
  its new place.
- The host (`HostCtl._on_buy`, `gamehooks.buy_closure`) calls the same functions of the game on behalf of the player; a
  bought object gets the number it already has at the player.
- The host checks everything beforehand (money, whether the objects are there) and does all or nothing. With "nothing" the
  player removes its own copy again and gets “That does not work: …”.
- **Objects only the host knows** (bought after loading): without a Python copy of its own the player's buy mode puts them
  back without a word. The host reports new and removed objects (`lend`), the player creates invisible copies
  (`ClientCtl._lend`).
- **Two at the same object:** if somebody else moves what a player is holding, it would stay invisible there. The player
  asks for it anew (`renew`, `HostCtl._renew`); it falls out of the hand and stands where the other one put it. At the host
  the same happens by itself.
- **Another colour** is another definition of the object (step `look`, `set_definition`).
- Household inventory: the steps `store` and `take`. At the host the same handler hears of every change, whoever makes it
  (`HostCtl.on_buy_call`), and tells all players (`stock`); their game repeats it (`ClientCtl._stock`).
  With `ready` a player reports what is in its inventory (`stock_ids`) and gets the difference (`HostCtl._compare_stock`).
- **Pictures of photos** (`photos.py`): the game sends only the number of a picture. The mod of whoever took the photo reads
  the JPEG out of the program, gives it a number made from its content and sends it (`photo`) ahead of the command; the host
  checks it, puts it into its own program and passes it on. With `ready` a player gets the newest pictures of the round
  again, ahead of the copy of the world. If the places in the program are not found (after a patch), the others see a black
  photo as before.

## Whose window is it?

- `windows.py` reads which Sim a window concerns; `HostCtl` sends it to the player of this Sim: whoever is the only one
  to have selected it, otherwise whoever last gave it an order, otherwise the host. Only recipients may answer.
  References: `GAME_API.md` 8.1 and 8.2.
- Questions wait for their player, even if that player loads anew or loses the connection. The host only gets them when
  the player no longer belongs to the session (`HostCtl._belongs`). The exception is the report after a job event: it
  asks nothing but blocks saving, so the host gets it at once.

## Test channel

For finding out what went wrong, above all in a round of real players: a tool asks the running games, without clicks
and pictures.

- Off unless switched on in the launcher's settings (“Test channel for developers”, kept in its settings file) or
  by `SIMS4FRIENDS_TEST_CHANNEL=1`; everybody does that for their own launcher, and it counts from the next session
  on. Then a tool may sign in at the port of the mod with the token from `sims4friends.json` (`TestHello`), beside the mod. The
  launcher passes its `Test` frames to the mod and the answers back, nothing else (`ipc.rs`), and tells the mod of the
  switch (`Session.test_channel`). A tool never talks to another PC.
- The mod answers in `testchannel.py` (the requests are listed at its top). Reading always works: the state (money,
  time, Sims), the objects with their places, what each Sim runs and has queued, which Sims are there, and the
  state of the mod's hooks into the game. On request and for a limited time the mod also tells the tool what happens
  as it happens (`get events`: commands, windows, messages sent and to whom); never by itself, it costs in every
  tick.
- **Watching** is the tool asking `get compare` again and again (`testchannel.py … watch`); the mod knows nothing of
  it. **Looking back** is the recording of `sims4friends.record`: a host with the switch on starts it by itself when
  the first player is ready (what all get and, marked with the player, what one gets alone), a player records what
  is played into its client and the commands its own game sent, and `tools/gametest/lookback.py`
  reads both with the reader of the player's table (`testchannel.changes`). State and comparison at a host also say
  whether the clock runs and which questions of the game are open.
- **Comparing** (`get compare`, at the host): the host asks every ready player through the control messages `look` and
  `seen`, as far as that player has the switch on, and names what differs from its own world: objects only one side
  has, other places, other money, entries in a Sim's queue the client still has and the host's Sim has not, and faults
  in that player's stream. Objects are all a client has: what stands in
  the world, what is in inventories and the props Sims hold (`gamehooks.objects_shown`). Places count for what stands
  free and does not walk by itself (`gamehooks.walkers`).
- A player's own world stands still during a round, and its money and places are from before; what the player sees is
  what the host sent. So with the switch on, a player's mod keeps a table of what its client was given
  (`testchannel.Shown`): it starts with the own world when `ready` first goes out in a loaded world and follows the host's
  stream from then on (objects made and removed, places, money), until that world is left or the round is over. The player answers once everything that came before the question is played
  in. The table says what the client was given, not what it drew: a black photo or a wrong colour is not found this
  way, and Sims count only as there or not.
- **Triggering** (`do`) only at a host while nobody else is in the session, so never with real players. So far what a
  buy mode does, with the steps of `sims4friends.buy`, through the same `buy_closure`.
- The tool: `tools/gametest/testchannel.py` (command line and `Channel` for scripts).

## Logs

- A player's launcher and mod send their lines and new error reports of the game to the host (message `Log`,
  `sharelog.rs`). There is one `sims4friends-log-from-<name>.txt` per player next to the host's own log. What happens
  after disconnecting does not arrive. The own run before the last is kept as `sims4friends-log-before.txt`.
- On joining, the launcher also sends the mod lines of the running game from its start (at most 256 KB; nothing if the
  mod log has not been written for 10 minutes).
- The mod additionally writes: where the host really put a player's dropped object, saving with its duration, standstill
  of the game (more than 2 s without a tick in the world), slow ticks of the mod, every 30 s the round trip of a ping to
  each player (and who does not answer), at the player silence from the host and backlog in applying. Every command of a
  player gets `done` (result, time at the host); the player logs the whole round trip, for menus also when they arrived
  and when they were shown. With `ready` the player sends what its game shows after its own loading (money, clock,
  number of objects, places of the household Sims); the host logs the differences.
