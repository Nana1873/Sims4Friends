//! Sims4Friends wire protocol. Shared by the launcher (host and client side) and,
//! byte for byte, by the Python script mod.
//!
//! Framing: `[u32 LE len][u8 kind][payload]`, where `len = 1 + payload.len()`.
//!
//! The *bootstrap* part (framing, `Hello`, `Challenge`, `AuthResponse`,
//! `AuthOk`, `Reject`, and the `File*` messages) must never change in an
//! incompatible way: it is what lets a peer with another launcher learn the
//! host's version (and fetch that release). Everything else is versioned by
//! [`PROTO_VERSION`].

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read};

pub mod auth;
pub mod version;

/// Version of the never-changing bootstrap handshake.
pub const BOOTSTRAP_VERSION: u16 = 1;
/// Version of everything after the bootstrap (session + game channels).
pub const PROTO_VERSION: u16 = 2;
/// Default TCP port the host listens on.
pub const DEFAULT_PORT: u16 = 27460;
/// UDP port for LAN broadcast discovery (does not cross WireGuard; use direct IP there).
pub const DISCOVERY_PORT: u16 = 27461;
/// Default loopback TCP port the launcher offers to the in-game mod.
pub const DEFAULT_IPC_PORT: u16 = 27462;
/// Largest accepted frame (kind byte + payload).
pub const MAX_FRAME: usize = 8 * 1024 * 1024;
/// Payload bytes per file chunk. Small enough to stay responsive over a tunnel.
pub const FILE_CHUNK: usize = 128 * 1024;
/// Maximum number of clients (the host is not counted).
pub const MAX_CLIENTS: usize = 8;
/// Peer id of the host.
pub const HOST_PEER: u16 = 0;
/// Destination meaning "everyone except the sender".
pub const BROADCAST_PEER: u16 = 0xFFFF;
/// Magic prefix of discovery datagrams.
/// From the program's first name; it stays, so that older versions find the host.
pub const DISCOVERY_MAGIC: &[u8; 8] = b"S4TGTHR\x01";

/// Frame kinds. Values are part of the wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Kind {
    // ---- bootstrap (frozen) ----
    /// client -> host, JSON [`Hello`]
    Hello = 0x01,
    /// host -> client, JSON [`Challenge`]
    Challenge = 0x02,
    /// client -> host, JSON [`AuthResponse`]
    AuthResponse = 0x03,
    /// host -> client, JSON [`AuthOk`]
    AuthOk = 0x04,
    /// either direction, JSON [`Reject`]; the sender closes afterwards
    Reject = 0x05,
    /// client -> host, JSON [`FileRequest`]
    FileRequest = 0x10,
    /// host -> client, JSON [`FileMeta`] (answer to a request)
    FileMeta = 0x11,
    /// host -> client, binary, see [`FileChunk`]
    FileChunk = 0x12,
    /// host -> client, JSON [`FileEnd`]
    FileEnd = 0x13,
    /// host -> client, JSON [`FileError`]
    FileError = 0x14,
    /// Host -> client, right before the `FileMeta` of the same request ([`FileAuth`]).
    FileAuth = 0x15,
    // ---- session (PROTO_VERSION) ----
    /// either direction, JSON [`Status`]
    Status = 0x06,
    /// client -> host, JSON [`Ready`]
    Ready = 0x07,
    /// host -> client, JSON [`Welcome`]
    Welcome = 0x08,
    /// host -> client and launcher -> mod, JSON [`PeerEvent`]
    PeerEvent = 0x09,
    /// Host -> client: the whole lobby ([`Lobby`]). Sent on every change.
    Lobby = 0x0A,
    /// Client -> host: where this player stands ([`LobbyReport`]).
    LobbyReport = 0x0B,
    /// Host -> client: the lobby is locked, start the game now ([`LobbyStart`]).
    LobbyStart = 0x0C,
    /// opaque game traffic between mods, binary, see [`GameMsg`]
    Game = 0x20,
    /// either direction, empty payload
    Ping = 0x30,
    /// either direction, empty payload
    Pong = 0x31,
    /// either direction, JSON [`Notice`]
    Notice = 0x40,
    /// Client -> host: lines of this player's logs, JSON [`LogText`].
    Log = 0x41,
    // ---- local IPC launcher <-> mod only ----
    /// mod -> launcher, JSON [`ModHello`]
    ModHello = 0x50,
    /// launcher -> mod, JSON [`Session`]
    Session = 0x51,
    /// Mod -> launcher: what the running game looks like ([`ModState`]).
    ModState = 0x52,
    /// A request of a test tool to the mod, and the mod's answer: JSON, the
    /// answer has the request's `id`. See `mod/sims4friends_mod/testchannel.py`.
    Test = 0x53,
    /// Test tool -> launcher, instead of a `ModHello`: JSON [`TestHello`].
    TestHello = 0x54,
}

impl Kind {
    pub fn from_u8(v: u8) -> Option<Kind> {
        use Kind::*;
        Some(match v {
            0x01 => Hello,
            0x02 => Challenge,
            0x03 => AuthResponse,
            0x04 => AuthOk,
            0x05 => Reject,
            0x06 => Status,
            0x07 => Ready,
            0x08 => Welcome,
            0x09 => PeerEvent,
            0x0A => Lobby,
            0x0B => LobbyReport,
            0x0C => LobbyStart,
            0x10 => FileRequest,
            0x11 => FileMeta,
            0x12 => FileChunk,
            0x13 => FileEnd,
            0x14 => FileError,
            0x15 => FileAuth,
            0x20 => Game,
            0x30 => Ping,
            0x31 => Pong,
            0x40 => Notice,
            0x41 => Log,
            0x50 => ModHello,
            0x51 => Session,
            0x52 => ModState,
            0x53 => Test,
            0x54 => TestHello,
            _ => return None,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProtoError {
    #[error("i/o: {0}")]
    Io(#[from] io::Error),
    #[error("frame too large or empty: {0} bytes")]
    BadLength(usize),
    #[error("malformed {0} message: {1}")]
    Malformed(&'static str, String),
}

/// One frame. Unknown kinds are preserved (`kind` is the raw byte) so newer
/// peers can be skipped over instead of desynchronising the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn new(kind: Kind, payload: Vec<u8>) -> Frame {
        Frame { kind: kind as u8, payload }
    }
    pub fn empty(kind: Kind) -> Frame {
        Frame::new(kind, Vec::new())
    }
    pub fn json<T: Serialize>(kind: Kind, msg: &T) -> Frame {
        Frame::new(kind, serde_json::to_vec(msg).expect("message serialises"))
    }
    pub fn kind(&self) -> Option<Kind> {
        Kind::from_u8(self.kind)
    }
    pub fn is(&self, kind: Kind) -> bool {
        self.kind == kind as u8
    }
    pub fn parse<T: DeserializeOwned>(&self, what: &'static str) -> Result<T, ProtoError> {
        serde_json::from_slice(&self.payload).map_err(|e| ProtoError::Malformed(what, e.to_string()))
    }
    /// Encodes header + payload into one buffer (one `write_all`, so frames
    /// from different threads never interleave when guarded by a mutex).
    pub fn encode(&self) -> Vec<u8> {
        let len = 1 + self.payload.len();
        let mut out = Vec::with_capacity(4 + len);
        out.extend_from_slice(&(len as u32).to_le_bytes());
        out.push(self.kind);
        out.extend_from_slice(&self.payload);
        out
    }
}

pub fn read_frame<R: Read>(r: &mut R) -> Result<Frame, ProtoError> {
    let mut hdr = [0u8; 4];
    r.read_exact(&mut hdr)?;
    let len = u32::from_le_bytes(hdr) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(ProtoError::BadLength(len));
    }
    let mut kind = [0u8; 1];
    r.read_exact(&mut kind)?;
    let mut payload = vec![0u8; len - 1];
    r.read_exact(&mut payload)?;
    Ok(Frame { kind: kind[0], payload })
}

// ------------------------------------------------------------------ identity

/// What a peer says about itself. Compared with [`version::compare`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Identity {
    /// Display name of the player.
    pub name: String,
    pub bootstrap: u16,
    pub proto: u16,
    /// Launcher version, e.g. `0.1.0`.
    pub app_version: String,
    /// Lowercase hex SHA-256 of the launcher executable.
    pub app_sha256: String,
    /// Lowercase hex SHA-256 of the `.ts4script` the launcher installs.
    pub mod_sha256: String,
    /// The Sims 4 version from `Game/Bin/Default.ini`, e.g. `1.130.84.1020`. Empty if unknown.
    #[serde(default)]
    pub game_version: String,
    /// Store build id if known (Steam `buildid`). Informational.
    #[serde(default)]
    pub game_build: String,
    /// `steam`, `ea` or `unknown`.
    #[serde(default)]
    pub platform: String,
    /// `windows`, `macos`, `linux`. A launcher only follows a host with the same value.
    #[serde(default)]
    pub os: String,
}

// ----------------------------------------------------------------- bootstrap

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub identity: Identity,
    /// 32 random bytes, lowercase hex.
    pub nonce: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    pub identity: Identity,
    /// 32 random bytes, lowercase hex.
    pub nonce: String,
}

/// `mac = HMAC-SHA256(key, "sims4friends-client" || hello_payload || challenge_payload)`, hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthResponse {
    pub mac: String,
}

/// `mac = HMAC-SHA256(key, "sims4friends-host" || hello_payload || challenge_payload)`, hex.
/// Proves the host knows the room code and that neither identity was altered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthOk {
    pub mac: String,
    /// For a player the host's player has just let in: counts as room code
    /// until the host ends, so that coming back needs no new question.
    #[serde(default)]
    pub pass: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectCode {
    /// Wrong room code.
    BadAuth,
    /// Peer address is not a private / tunnel address.
    NotLan,
    /// Host already has [`MAX_CLIENTS`] clients.
    Full,
    /// Bootstrap version unknown to the receiver.
    Bootstrap,
    /// `Ready` was sent while versions still differ.
    Mismatch,
    /// The host's player did not let this player in (or did not answer).
    Declined,
    /// Anything else.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reject {
    pub code: RejectCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// The host's launcher executable. Asked for by versions up to 0.6.3; no host hands it out any more.
    Launcher,
    /// The host's `.ts4script`.
    Mod,
    /// The save game the host is playing.
    Save,
    /// A file from the host's Mods folder (`name` = relative path with `/`). Opt-in.
    ModFile,
    /// JSON list of [`ModEntry`] describing the host's Mods folder.
    ModList,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRequest {
    /// Chosen by the client, echoed in every answer.
    pub id: u32,
    pub what: FileKind,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMeta {
    pub id: u32,
    pub what: FileKind,
    /// File name without directories (for `ModFile`: the relative path).
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEnd {
    pub id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileError {
    pub id: u32,
    pub message: String,
}

/// Binary payload of [`Kind::FileChunk`]: `[u32 LE id][u64 LE offset][data]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChunk {
    pub id: u32,
    pub offset: u64,
    pub data: Vec<u8>,
}

impl FileChunk {
    pub fn to_frame(&self) -> Frame {
        let mut p = Vec::with_capacity(12 + self.data.len());
        p.extend_from_slice(&self.id.to_le_bytes());
        p.extend_from_slice(&self.offset.to_le_bytes());
        p.extend_from_slice(&self.data);
        Frame::new(Kind::FileChunk, p)
    }
    pub fn from_payload(p: &[u8]) -> Result<FileChunk, ProtoError> {
        if p.len() < 12 {
            return Err(ProtoError::Malformed("FileChunk", "shorter than 12 bytes".into()));
        }
        Ok(FileChunk {
            id: u32::from_le_bytes(p[0..4].try_into().unwrap()),
            offset: u64::from_le_bytes(p[4..12].try_into().unwrap()),
            data: p[12..].to_vec(),
        })
    }
}

/// One file of a Mods folder, for comparing mod sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModEntry {
    /// Relative path with `/` separators.
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

// ------------------------------------------------------------------- session

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusState {
    /// Updating the launcher to the host's version, will reconnect.
    UpdatingLauncher,
    /// Waiting for Steam / EA to update the game.
    UpdatingGame,
    /// The *host* has the older game and must update.
    HostMustUpdateGame,
    /// Fetching save / mods.
    Syncing,
    /// Free text only.
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub state: StatusState,
    #[serde(default)]
    pub detail: String,
}

/// Client says: all versions match, let me in. Carries the identity again
/// because it may have changed since `Hello` (game updated while connected).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub identity: Identity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerInfo {
    pub id: u16,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    /// Id assigned to the receiving client (>= 1).
    pub peer_id: u16,
    /// Everyone in the session including the host (id 0) and the receiver.
    pub peers: Vec<PeerInfo>,
    /// The save the host plays, if it offers one.
    #[serde(default)]
    pub save: Option<FileMeta>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerChange {
    Joined,
    Left,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerEvent {
    pub change: PeerChange,
    pub peer: PeerInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub text: String,
}

/// Whole lines, each ending with a line break.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogText {
    pub text: String,
}

// --------------------------------------------------------------------- lobby

/// Proves that a file description comes from whoever ran the handshake
/// (and so knows the room code). `mac` is lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileAuth {
    pub id: u32,
    pub mac: String,
}

/// Where a player stands on the way into the shared game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlayerState {
    /// Connected, versions are being compared / fixed.
    #[default]
    Checking,
    /// Fetching the save or mods from the host.
    Syncing,
    /// Everything is in place; waiting for the host to start.
    Ready,
    /// The launcher started the game (or asked the player to); the mod is not connected yet.
    Starting,
    /// The mod in the running game is connected; no household loaded yet.
    InGame,
    /// The shared save is loaded and the mod reported the world as ready.
    InWorld,
}

/// The save all players load. `sha256` identifies the exact file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SaveRef {
    /// File name without extension on the host, e.g. `Slot_00000002`.
    pub slot: String,
    /// Name shown in the game's load dialog, if known.
    #[serde(default)]
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LobbyPlayer {
    pub id: u16,
    pub name: String,
    pub state: PlayerState,
    #[serde(default)]
    pub detail: String,
    /// Pack codes this player owns (`EP01`, `GP03`, `SP20`, `FP01`), upper case, sorted.
    /// `None` while unknown.
    #[serde(default)]
    pub packs: Option<Vec<String>>,
    /// SHA-256 of the shared save as this player has it in place. Empty if not yet.
    #[serde(default)]
    pub save_sha256: String,
    /// Left the round, see [`LobbyReport::left`]; also set by the host when the
    /// connection of somebody in the round's world is gone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
    /// See [`LobbyReport::travelling`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub travelling: bool,
}

/// Which packs the session runs with: the ones every player owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PackPlan {
    /// Packs that stay enabled for everybody, sorted.
    pub enabled: Vec<String>,
    /// False while at least one player's packs are unknown; `enabled` then
    /// covers only the players whose packs are known.
    pub complete: bool,
}

impl PackPlan {
    /// Intersection of all known pack lists. `players` holds one entry per
    /// player, `None` for "unknown".
    pub fn from_players<'a, I>(players: I) -> PackPlan
    where
        I: IntoIterator<Item = Option<&'a [String]>>,
    {
        let mut enabled: Option<std::collections::BTreeSet<String>> = None;
        let mut complete = true;
        for p in players {
            match p {
                None => complete = false,
                Some(list) => {
                    let set: std::collections::BTreeSet<String> = list.iter().map(|c| normalize_pack(c)).collect();
                    enabled = Some(match enabled {
                        None => set,
                        Some(prev) => prev.intersection(&set).cloned().collect(),
                    });
                }
            }
        }
        PackPlan { enabled: enabled.unwrap_or_default().into_iter().collect(), complete }
    }

    /// The packs out of `owned` that this plan switches off, sorted.
    pub fn disabled_for(&self, owned: &[String]) -> Vec<String> {
        let mut out: Vec<String> =
            owned.iter().map(|c| normalize_pack(c)).filter(|c| !self.enabled.contains(c)).collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Upper-cases and trims a pack code.
pub fn normalize_pack(code: &str) -> String {
    code.trim().to_ascii_uppercase()
}

/// True for codes like `EP01`, `GP12`, `SP64`, `FP01`.
pub fn is_pack_code(code: &str) -> bool {
    let b = code.as_bytes();
    b.len() == 4 && matches!(&b[..2], b"EP" | b"GP" | b"SP" | b"FP") && b[2].is_ascii_digit() && b[3].is_ascii_digit()
}

/// Host -> every client: the complete lobby. Replaces the previous one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Lobby {
    /// Everybody including the host (id 0).
    pub players: Vec<LobbyPlayer>,
    /// Locked: nobody new may join, the pack plan and the save are final.
    pub locked: bool,
    #[serde(default)]
    pub save: Option<SaveRef>,
    #[serde(default)]
    pub packs: Option<PackPlan>,
    /// The host started the locked lobby and the round is running. It ends
    /// (without unlocking) after everybody closed the game and got the newest
    /// save; then the host starts it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub started: bool,
    /// Somebody closed the game in the middle of the round: every game is to
    /// be closed, then the newest save goes out and the round ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reloading: bool,
}

/// Client -> host: this player's own line of the lobby.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LobbyReport {
    pub state: PlayerState,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub packs: Option<Vec<String>>,
    #[serde(default)]
    pub save_sha256: String,
    /// Was in the world of the running round and is not any more (game closed,
    /// main menu). Nobody waits for this player; everybody loads anew.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
    /// On the way to the host's new lot, until the loading screen is gone:
    /// still playing (`state`), but the host's game waits for this player.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub travelling: bool,
}

/// Host -> every client, once, when the host starts the locked lobby.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LobbyStart {
    #[serde(default)]
    pub save: Option<SaveRef>,
    /// The final plan; `None` means "do not touch packs".
    #[serde(default)]
    pub packs: Option<PackPlan>,
}

/// Binary payload of [`Kind::Game`]: `[u16 LE peer][u8 channel][data]`.
///
/// `peer` is the **destination** when a mod or client sends it
/// ([`HOST_PEER`], a client id, or [`BROADCAST_PEER`]) and the **source**
/// when it is delivered. The launcher never looks inside `data`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameMsg {
    pub peer: u16,
    pub channel: u8,
    pub data: Vec<u8>,
}

impl GameMsg {
    pub fn to_frame(&self) -> Frame {
        let mut p = Vec::with_capacity(3 + self.data.len());
        p.extend_from_slice(&self.peer.to_le_bytes());
        p.push(self.channel);
        p.extend_from_slice(&self.data);
        Frame::new(Kind::Game, p)
    }
    pub fn from_payload(p: &[u8]) -> Result<GameMsg, ProtoError> {
        if p.len() < 3 {
            return Err(ProtoError::Malformed("Game", "shorter than 3 bytes".into()));
        }
        Ok(GameMsg { peer: u16::from_le_bytes([p[0], p[1]]), channel: p[2], data: p[3..].to_vec() })
    }
}

// ----------------------------------------------------------------- local IPC

/// First frame the mod sends after connecting to `127.0.0.1:<ipc port>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModHello {
    pub mod_version: String,
    /// Game version as seen from inside the game. Empty if unknown.
    #[serde(default)]
    pub game_version: String,
    /// Must equal the token in `sims4friends.json`, so other local programs cannot pose as the mod.
    pub token: String,
}

/// First frame of a test tool on the port of the mod. Only accepted while the
/// launcher's developer switch is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestHello {
    /// The token in `sims4friends.json`, as in [`ModHello`].
    pub token: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Launcher runs, but no session yet.
    #[default]
    Idle,
    Host,
    Client,
}

/// Launcher -> mod: current session state. Sent after `ModHello` and on every change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Session {
    pub role: Role,
    pub peer_id: u16,
    pub peers: Vec<PeerInfo>,
    /// Save slot name (without extension) all players should load, if synced.
    #[serde(default)]
    pub save_slot: String,
    /// The lobby is locked: `expected` is final.
    #[serde(default)]
    pub locked: bool,
    /// Host role: ids of the players the game has to wait for before it may
    /// run (everybody in the locked lobby who is not in the world yet).
    #[serde(default)]
    pub expected: Vec<u16>,
    /// The launcher has started the game for this round: the mod loads the
    /// newest save from the main menu and answers in `ModState::loading`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resume: bool,
    /// Host role: ids of the players who left the round (game closed, main
    /// menu, connection lost). Nobody waits for them, not even after a travel.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<u16>,
    /// This launcher's developer switch is on: the mod answers test tools
    /// (`Kind::Test`). Filled in by the bridge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub test_channel: bool,
}

/// Mod -> launcher: sent after `ModHello` and whenever something changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ModState {
    /// A household is loaded and the mod's hooks are live.
    pub in_world: bool,
    /// Name of the loaded save slot as the game reports it. Empty if none / unknown.
    #[serde(default)]
    pub slot_name: String,
    /// Packs the running game has available (after any disabling), upper case, sorted.
    /// `None` if the mod could not find out.
    #[serde(default)]
    pub packs: Option<Vec<String>>,
    /// Answer to `Session::resume`: the mod has loaded the save (`true`) or
    /// cannot (`false`). `None` while there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loading: Option<bool>,
    /// Script mods (file names) the running game could not load completely.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_mods: Vec<String>,
    /// The game left the shared world without travelling: main menu (or
    /// quitting). Mid-round everybody loads anew then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left_world: bool,
    /// Out of the world on the way to the host's new lot: still playing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub travelling: bool,
}

/// Contents of `Mods/Sims4Friends/sims4friends.json`, written by the launcher, read by the mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModConfig {
    pub ipc_port: u16,
    pub token: String,
    /// Language of the texts in the game (`en`, `de`).
    #[serde(default)]
    pub language: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn packs(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn pack_plan_is_the_intersection_of_known_lists() {
        let a = packs(&["EP01", "GP02", "SP03"]);
        let b = packs(&["gp02", " EP01 ", "EP05"]);
        let plan = PackPlan::from_players([Some(&a[..]), Some(&b[..])]);
        assert_eq!(plan, PackPlan { enabled: packs(&["EP01", "GP02"]), complete: true });
        assert_eq!(plan.disabled_for(&a), packs(&["SP03"]));
        assert_eq!(plan.disabled_for(&b), packs(&["EP05"]));

        let partial = PackPlan::from_players([Some(&a[..]), None]);
        assert!(!partial.complete);
        assert_eq!(partial.enabled, a);
        assert_eq!(PackPlan::from_players(Vec::<Option<&[String]>>::new()), PackPlan { enabled: vec![], complete: true });
        assert!(is_pack_code("EP01") && is_pack_code("FP01") && !is_pack_code("ep01") && !is_pack_code("XP01") && !is_pack_code("EP1"));
    }

    #[test]
    fn lobby_messages_roundtrip_and_old_session_still_parses() {
        let lobby = Lobby {
            players: vec![LobbyPlayer { id: 0, name: "Host".into(), state: PlayerState::InWorld, ..Default::default() }],
            locked: true,
            save: Some(SaveRef { slot: "Slot_00000002".into(), name: "Family".into(), size: 5, sha256: "ab".into() }),
            packs: Some(PackPlan { enabled: packs(&["EP01"]), complete: true }),
            started: true,
            reloading: false,
        };
        let json = serde_json::to_string(&lobby).unwrap();
        assert!(json.contains("\"state\":\"in_world\""), "{json}");
        assert_eq!(serde_json::from_str::<Lobby>(&json).unwrap(), lobby);
        let old: Session = serde_json::from_str(r#"{"role":"host","peer_id":0,"peers":[]}"#).unwrap();
        assert!(!old.locked && old.expected.is_empty());
        let state: ModState = serde_json::from_str(r#"{"in_world":true}"#).unwrap();
        assert_eq!(state.packs, None);
        assert_eq!(Kind::from_u8(0x0A), Some(Kind::Lobby));
        assert_eq!(Kind::from_u8(0x15), Some(Kind::FileAuth));
        assert_eq!(Kind::from_u8(0x52), Some(Kind::ModState));
        assert_eq!(Kind::from_u8(0x54), Some(Kind::TestHello));
    }

    #[test]
    fn frame_roundtrip_and_layout() {
        let f = Frame::new(Kind::Game, vec![1, 2, 3]);
        let bytes = f.encode();
        assert_eq!(bytes, vec![4, 0, 0, 0, 0x20, 1, 2, 3]);
        let back = read_frame(&mut Cursor::new(bytes)).unwrap();
        assert_eq!(back, f);
        assert_eq!(back.kind(), Some(Kind::Game));
    }

    #[test]
    fn rejects_bad_lengths() {
        assert!(matches!(read_frame(&mut Cursor::new(vec![0, 0, 0, 0])), Err(ProtoError::BadLength(0))));
        let big = ((MAX_FRAME + 1) as u32).to_le_bytes().to_vec();
        assert!(matches!(read_frame(&mut Cursor::new(big)), Err(ProtoError::BadLength(_))));
    }

    #[test]
    fn unknown_kind_is_preserved() {
        let back = read_frame(&mut Cursor::new(vec![2, 0, 0, 0, 0xEE, 7])).unwrap();
        assert_eq!(back.kind(), None);
        assert_eq!(back.payload, vec![7]);
    }

    #[test]
    fn game_and_chunk_binary_layout() {
        let g = GameMsg { peer: 0xFFFF, channel: 2, data: vec![9, 8] };
        assert_eq!(g.to_frame().payload, vec![0xFF, 0xFF, 2, 9, 8]);
        assert_eq!(GameMsg::from_payload(&g.to_frame().payload).unwrap(), g);
        let c = FileChunk { id: 1, offset: 2, data: vec![5] };
        assert_eq!(c.to_frame().payload, vec![1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 5]);
        assert_eq!(FileChunk::from_payload(&c.to_frame().payload).unwrap(), c);
        assert!(GameMsg::from_payload(&[1]).is_err());
    }

    #[test]
    fn json_names_are_stable() {
        let r = Reject { code: RejectCode::BadAuth, message: "x".into() };
        assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"code":"bad_auth","message":"x"}"#);
        let s = Session { role: Role::Client, peer_id: 2, peers: vec![], save_slot: String::new(), ..Default::default() };
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"role":"client","peer_id":2,"peers":[],"save_slot":"","locked":false,"expected":[]}"#);
        let q = FileRequest { id: 1, what: FileKind::ModFile, name: "a/b.package".into() };
        assert_eq!(serde_json::to_string(&q).unwrap(), r#"{"id":1,"what":"mod_file","name":"a/b.package"}"#);
    }
}
