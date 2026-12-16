//! The client side: connect, authenticate, fetch files, join the session.

use crate::addr;
use crate::conn::{
    cut, file_mac_ok, hang_up, lock, run_writer, session_key, FileAuth, Outbox, Sock, Timings, KIND_FILE_AUTH,
};
use crate::text::{clean_identity, clean_lobby, clean_name, clean_start, clean_text, translate_reject, MAX_TEXT_CHARS};
use anyhow::{anyhow, bail, Context};
use sims4friends_lang::{received, t};
use sha2::{Digest, Sha256};
use sims4friends_proto::version::{self, Mismatch};
use sims4friends_proto::{
    auth, read_frame, AuthOk, AuthResponse, Challenge, FileChunk, FileEnd, FileError, FileKind, FileMeta,
    FileRequest, Frame, GameMsg, Hello, Identity, Kind, Lobby, LobbyReport, LobbyStart, LogText, Notice, PeerEvent, ProtoError,
    Ready, Reject, RejectCode, Status, Welcome,
};
use std::io::{self, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Upper bound for [`Pending::fetch_bytes`] / [`Session::fetch_bytes`] (kept in memory).
const MAX_BYTES_FETCH: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub addr: SocketAddr,
    /// Room code or pass ([`Pending::pass`]). Empty: the host's player is asked.
    pub room_code: String,
    pub identity: Identity,
    pub connect_timeout: Duration,
}

#[derive(Debug)]
pub enum ConnectError {
    BadRoomCode,
    NotLan,
    Full,
    /// `message` is already in the player's language (see [`reject_text`]).
    Rejected(Reject),
    Io(io::Error),
    /// The caller did not want to wait for the host's player any longer.
    GivenUp,
    Proto(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            ConnectError::BadRoomCode => t!("Wrong room code."),
            ConnectError::NotLan => t!("The address is not on the local network or a tunnel."),
            ConnectError::Full => t!("The host is full."),
            ConnectError::Rejected(r) => t!("Turned away by the host: {message}", message = r.message),
            ConnectError::Io(e) => t!("Connection error: {error}", error = e),
            ConnectError::GivenUp => t!("Cancelled."),
            ConnectError::Proto(text) => t!("Protocol error: {text}", text),
        };
        f.write_str(&text)
    }
}

impl std::error::Error for ConnectError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ConnectError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for ConnectError {
    fn from(e: io::Error) -> Self {
        ConnectError::Io(e)
    }
}

impl From<ProtoError> for ConnectError {
    fn from(e: ProtoError) -> Self {
        match e {
            ProtoError::Io(e) => ConnectError::Io(e),
            // Parser messages can quote what the peer sent.
            other => ConnectError::Proto(clean_text(&other.to_string(), MAX_TEXT_CHARS)),
        }
    }
}

/// The text of a `Reject`, cleaned (it may come from a peer that never
/// proved anything) and translated: the host sends it in English.
fn reject_text(frame: &Frame) -> Result<Reject, ProtoError> {
    let mut r: Reject = frame.parse("Reject")?;
    r.message = translate_reject(r.code, &clean_text(&r.message, MAX_TEXT_CHARS));
    Ok(r)
}


fn reject_error(frame: &Frame) -> ConnectError {
    match reject_text(frame) {
        Ok(r) => match r.code {
            RejectCode::BadAuth => ConnectError::BadRoomCode,
            RejectCode::NotLan => ConnectError::NotLan,
            RejectCode::Full => ConnectError::Full,
            _ => ConnectError::Rejected(r),
        },
        Err(e) => e.into(),
    }
}

/// An authenticated connection that has not joined the session yet.
pub struct Pending {
    /// The host's identity, authenticated by the room code.
    pub host: Identity,
    /// What differs between us and the host, in the order to fix it.
    pub mismatches: Vec<Mismatch>,
    stream: Sock,
    reader: BufReader<Sock>,
    next_id: u32,
    timings: Timings,
    /// Shared only with the host that ran this handshake (see `conn::session_key`).
    key: [u8; 32],
    /// To be used as room code from now on, after the host's player said yes.
    pub pass: Option<String>,
}

/// Connects and runs the handshake up to and including `AuthOk`. While the
/// host's player is being asked, `waiting` is called about once a second with
/// the host's identity; `false` gives up.
pub fn connect(cfg: ClientConfig, waiting: &mut dyn FnMut(&Identity) -> bool) -> Result<Pending, ConnectError> {
    connect_waiting(cfg, Timings::default(), waiting)
}

#[cfg(test)]
pub(crate) fn connect_with(cfg: ClientConfig, timings: Timings) -> Result<Pending, ConnectError> {
    connect_waiting(cfg, timings, &mut |_| true)
}

pub(crate) fn connect_waiting(
    cfg: ClientConfig,
    timings: Timings,
    waiting: &mut dyn FnMut(&Identity) -> bool,
) -> Result<Pending, ConnectError> {
    // Never even try to reach an address outside the LAN / tunnel ranges.
    if !addr::is_allowed_peer(cfg.addr.ip()) {
        return Err(ConnectError::NotLan);
    }
    let stream = Sock::new(TcpStream::connect_timeout(&cfg.addr, cfg.connect_timeout)?);
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(timings.write_timeout))?;
    let mut reader = BufReader::new(stream.clone());
    // Must outlast the host's delay before it answers a wrong room code.
    reader.get_ref().set_read_timeout(Some(timings.handshake + timings.bad_auth_delay))?;
    let mut w: &TcpStream = &stream;

    let hello = Frame::json(Kind::Hello, &Hello { identity: cfg.identity.clone(), nonce: auth::nonce() });
    w.write_all(&hello.encode())?;

    let challenge_frame = read_frame(&mut reader)?;
    if challenge_frame.is(Kind::Reject) {
        return Err(reject_error(&challenge_frame));
    }
    if !challenge_frame.is(Kind::Challenge) {
        return Err(ConnectError::Proto(t!("Unexpected answer from the host (not an Sims4Friends host?).")));
    }
    let mut challenge: Challenge = challenge_frame.parse("Challenge")?;
    // Cleaned for display; the MACs below cover the raw bytes.
    clean_identity(&mut challenge.identity);

    let key = auth::derive_key(&cfg.room_code);
    let mac = auth::transcript_mac(&key, auth::CLIENT_LABEL, &hello.payload, &challenge_frame.payload);
    w.write_all(&Frame::json(Kind::AuthResponse, &AuthResponse { mac: auth::to_hex(&mac) }).encode())?;

    let ok_frame = loop {
        let frame = read_frame(&mut reader)?;
        if !frame.is(Kind::Ping) {
            break frame;
        }
        if !waiting(&challenge.identity) {
            return Err(ConnectError::GivenUp);
        }
    };
    if ok_frame.is(Kind::Reject) {
        return Err(reject_error(&ok_frame));
    }
    if !ok_frame.is(Kind::AuthOk) {
        return Err(ConnectError::Proto(t!("Unexpected answer from the host while signing in.")));
    }
    let ok: AuthOk = ok_frame.parse("AuthOk")?;
    // The host must prove it knows the room code too; this also authenticates
    // its identity (and so the launcher hash we would accept as an update).
    if !auth::verify_mac(&key, auth::HOST_LABEL, &hello.payload, &challenge_frame.payload, &ok.mac) {
        return Err(ConnectError::BadRoomCode);
    }
    reader.get_ref().set_read_timeout(Some(timings.reply_timeout))?;
    Ok(Pending {
        mismatches: version::compare(&cfg.identity, &challenge.identity),
        host: challenge.identity,
        stream,
        reader,
        next_id: 1,
        timings,
        key: session_key(&key, &hello.payload, &challenge_frame.payload),
        pass: ok.pass,
    })
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

type NextFrame<'a> = &'a mut dyn FnMut() -> anyhow::Result<Frame>;
type OpenSink<'a> = &'a mut dyn FnMut(&FileMeta) -> anyhow::Result<Box<dyn Write>>;

/// What a file answer must prove when it arrives inside a session: that it
/// was produced for exactly this request by the host of our handshake.
#[derive(Clone, Copy)]
struct Proof<'a> {
    key: &'a [u8; 32],
    what: FileKind,
    name: &'a str,
}

/// Receives one file answer (`FileMeta`, chunks, `FileEnd` / `FileError`)
/// for request `id`. Checks size, chunk order and SHA-256 and, with `proof`,
/// the host's `FileAuth` for the announced size and hash. Frames of other
/// kinds or with stale request ids are skipped.
fn receive_file(
    next: NextFrame,
    id: u32,
    proof: Option<Proof>,
    open: OpenSink,
    max_size: Option<u64>,
    expect_sha256: Option<&str>,
    progress: &mut dyn FnMut(u64, u64),
) -> anyhow::Result<FileMeta> {
    let mut state: Option<(FileMeta, Box<dyn Write>)> = None;
    let mut hasher = Sha256::new();
    let mut received = 0u64;
    let mut host_mac: Option<String> = None;
    loop {
        let frame = next()?;
        if frame.kind == KIND_FILE_AUTH {
            if let Ok(a) = serde_json::from_slice::<FileAuth>(&frame.payload) {
                if a.id == id {
                    host_mac = Some(a.mac);
                }
            }
            continue;
        }
        match frame.kind() {
            Some(Kind::FileMeta) => {
                let mut meta: FileMeta = frame.parse("FileMeta")?;
                if meta.id != id || state.is_some() {
                    continue;
                }
                if let Some(p) = proof {
                    let ok = host_mac
                        .as_deref()
                        .map(|mac| file_mac_ok(p.key, id, p.what, p.name, meta.size, &meta.sha256, mac))
                        .unwrap_or(false);
                    if !ok {
                        bail!(
                            "{}",
                            t!("The host did not confirm the file (the connection is being redirected, or the host \
                                uses a different Sims4Friends build). It is not accepted.")
                        );
                    }
                }
                meta.name = clean_text(&meta.name, MAX_TEXT_CHARS);
                if let Some(want) = expect_sha256 {
                    if !want.trim().eq_ignore_ascii_case(meta.sha256.trim()) {
                        bail!("{}", t!("The checksum of the file “{name}” is not the expected one.", name = meta.name));
                    }
                }
                if let Some(max) = max_size {
                    if meta.size > max {
                        bail!("{}", t!("The file “{name}” is too large ({size} bytes).", name = meta.name, size = meta.size));
                    }
                }
                let out = open(&meta)?;
                progress(0, meta.size);
                state = Some((meta, out));
            }
            Some(Kind::FileChunk) => {
                let chunk = FileChunk::from_payload(&frame.payload)?;
                if chunk.id != id {
                    continue;
                }
                let Some((meta, out)) = state.as_mut() else {
                    bail!("{}", t!("Received file data without a description first."))
                };
                if chunk.offset != received || received + chunk.data.len() as u64 > meta.size {
                    bail!("{}", t!("The transfer of “{name}” got out of order.", name = meta.name));
                }
                out.write_all(&chunk.data).context(t!("Cannot write the file"))?;
                hasher.update(&chunk.data);
                received += chunk.data.len() as u64;
                progress(received, meta.size);
            }
            Some(Kind::FileEnd) => {
                let end: FileEnd = frame.parse("FileEnd")?;
                if end.id != id {
                    continue;
                }
                let Some((meta, mut out)) = state.take() else {
                    bail!("{}", t!("Received the end of a file without a description first."))
                };
                if received != meta.size {
                    bail!("{}", t!("The file “{name}” is incomplete ({received} of {size} bytes).", name = meta.name, received, size = meta.size));
                }
                let got = auth::to_hex(&hasher.finalize());
                if !got.eq_ignore_ascii_case(meta.sha256.trim()) {
                    bail!("{}", t!("The checksum of the file “{name}” does not match: the transfer is damaged.", name = meta.name));
                }
                out.flush().context(t!("Cannot write the file"))?;
                return Ok(meta);
            }
            Some(Kind::FileError) => {
                let err: FileError = frame.parse("FileError")?;
                if err.id != id {
                    continue;
                }
                bail!("{}", t!("The host says: {message}", message = sims4friends_lang::received(&clean_text(&err.message, MAX_TEXT_CHARS))));
            }
            _ => {}
        }
    }
}

/// Downloads into `dest.part`, renames to `dest` on success and removes the
/// partial file on any failure.
fn receive_to_path(
    next: NextFrame,
    id: u32,
    proof: Option<Proof>,
    dest: &Path,
    expect_sha256: Option<&str>,
    progress: &mut dyn FnMut(u64, u64),
) -> anyhow::Result<FileMeta> {
    let part = part_path(dest);
    let mut created = false;
    let mut open = |_: &FileMeta| -> anyhow::Result<Box<dyn Write>> {
        if let Some(dir) = dest.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)
                .with_context(|| t!("Cannot create the folder {path}", path = dir.display()))?;
        }
        let f = std::fs::File::create(&part).with_context(|| t!("Cannot create {path}", path = part.display()))?;
        created = true;
        Ok(Box::new(io::BufWriter::new(f)))
    };
    // The sink is owned and dropped inside receive_file, so the file is closed
    // again by the time it returns (needed for rename / delete on Windows).
    let result = receive_file(next, id, proof, &mut open, None, expect_sha256, progress).and_then(|meta| {
        std::fs::rename(&part, dest)
            .with_context(|| t!("Cannot move {from} to {to}", from = part.display(), to = dest.display()))?;
        Ok(meta)
    });
    if result.is_err() && created {
        let _ = std::fs::remove_file(&part);
    }
    result
}

struct VecSink(Arc<Mutex<Vec<u8>>>);

impl Write for VecSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        lock(&self.0).extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn receive_to_vec(next: NextFrame, id: u32, proof: Option<Proof>) -> anyhow::Result<Vec<u8>> {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let buf2 = buf.clone();
    let mut open = move |_: &FileMeta| -> anyhow::Result<Box<dyn Write>> { Ok(Box::new(VecSink(buf2.clone()))) };
    receive_file(next, id, proof, &mut open, Some(MAX_BYTES_FETCH), None, &mut |_, _| {})?;
    let out = std::mem::take(&mut *lock(&buf));
    Ok(out)
}

impl Pending {
    fn write(&mut self, frame: &Frame) -> anyhow::Result<()> {
        (&*self.stream).write_all(&frame.encode()).context(t!("Lost the connection to the host"))?;
        Ok(())
    }

    /// Next frame that is not keepalive. A `Reject` becomes an error.
    fn next_frame(&mut self) -> anyhow::Result<Frame> {
        loop {
            let frame = read_frame(&mut self.reader).map_err(|e| anyhow!("{}", t!("Lost the connection to the host ({error})", error = e)))?;
            match frame.kind() {
                Some(Kind::Ping) => self.write(&Frame::empty(Kind::Pong))?,
                Some(Kind::Reject) => {
                    let msg = reject_text(&frame).map(|r| r.message).unwrap_or_default();
                    bail!("{}", t!("Turned away by the host: {message}", message = msg));
                }
                _ => return Ok(frame),
            }
        }
    }

    /// Tells the host (and its player) what this client is doing.
    pub fn send_status(&mut self, s: Status) -> anyhow::Result<()> {
        self.write(&Frame::json(Kind::Status, &s))
    }

    fn request(&mut self, what: FileKind, name: &str) -> anyhow::Result<u32> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.write(&Frame::json(Kind::FileRequest, &FileRequest { id, what, name: name.to_string() }))?;
        Ok(id)
    }

    /// Downloads a file to `dest` (first `dest.part`, then renamed). Checks
    /// size and SHA-256 from the host's `FileMeta` and, if given, that the
    /// hash equals `expect_sha256`. On failure nothing is left behind and the
    /// connection stays usable.
    ///
    /// Before `Ready` the host may run an older launcher that cannot prove
    /// its file answers, so here only `expect_sha256` (taken from the
    /// authenticated [`Pending::host`] identity) protects against a swapped
    /// file. Always pass it for anything that gets executed or installed.
    pub fn fetch(
        &mut self,
        what: FileKind,
        name: &str,
        dest: &Path,
        expect_sha256: Option<&str>,
        progress: &mut dyn FnMut(u64, u64),
    ) -> anyhow::Result<FileMeta> {
        let id = self.request(what, name)?;
        receive_to_path(&mut || self.next_frame(), id, None, dest, expect_sha256, progress)
    }

    /// Downloads a small file into memory (e.g. `ModList`).
    pub fn fetch_bytes(&mut self, what: FileKind, name: &str) -> anyhow::Result<Vec<u8>> {
        let id = self.request(what, name)?;
        receive_to_vec(&mut || self.next_frame(), id, None)
    }

    /// Sends `Ready` with the (possibly updated) identity and waits for
    /// `Welcome`. On success the connection becomes a [`Session`].
    pub fn ready(mut self, identity: Identity) -> Result<(Session, Receiver<ClientEvent>), ConnectError> {
        (&*self.stream).write_all(&Frame::json(Kind::Ready, &Ready { identity }).encode())?;
        let mut welcome: Welcome = loop {
            let frame = read_frame(&mut self.reader)?;
            match frame.kind() {
                Some(Kind::Welcome) => break frame.parse("Welcome")?,
                Some(Kind::Reject) => return Err(reject_error(&frame)),
                Some(Kind::Ping) => (&*self.stream).write_all(&Frame::empty(Kind::Pong).encode())?,
                _ => {}
            }
        };
        for p in welcome.peers.iter_mut() {
            p.name = clean_name(&p.name);
        }
        if let Some(save) = welcome.save.as_mut() {
            save.name = clean_text(&save.name, MAX_TEXT_CHARS);
            save.sha256 = clean_text(&save.sha256, 80);
        }
        let t = &self.timings;
        self.reader.get_ref().set_read_timeout(Some(t.silence))?;
        let outbox = Outbox::new(t);
        let inner = Arc::new(Inner {
            outbox: outbox.clone(),
            stream: self.stream.clone(),
            files: Mutex::new(None),
            fetch_lock: Mutex::new(()),
            next_id: AtomicU32::new(self.next_id.max(1)),
            closed_by_user: AtomicBool::new(false),
            reply_timeout: t.reply_timeout,
            first_reply: t.first_reply,
            key: self.key,
        });
        let (tx, rx) = channel();
        let writer_stream = self.stream.clone();
        let (ping, wt) = (t.ping_interval, t.write_timeout);
        thread::Builder::new()
            .name("sims4friends-write".into())
            .spawn(move || run_writer(writer_stream, &outbox, ping, wt))?;
        let (inner2, reader) = (inner.clone(), self.reader);
        thread::Builder::new().name("sims4friends-read".into()).spawn(move || read_loop(inner2, reader, tx))?;
        Ok((Session { welcome, inner }, rx))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientEvent {
    Peer(PeerEvent),
    /// `peer` = source.
    Game(GameMsg),
    /// Already in the player's language (the host sends it in English).
    Notice(String),
    /// The complete lobby; replaces the previous one. Its texts (details) are
    /// as the players sent them, in English: show them with `received`. The first one arrives right after `Welcome`.
    Lobby(Lobby),
    /// The host started the locked lobby: start the game now.
    Start(LobbyStart),
    /// The session ended; the text says why, in the player's language. Always the last event.
    Closed(String),
}

struct Inner {
    outbox: Arc<Outbox>,
    stream: Sock,
    /// Where the reader thread hands file frames while a fetch is running.
    files: Mutex<Option<SyncSender<Frame>>>,
    fetch_lock: Mutex<()>,
    next_id: AtomicU32,
    closed_by_user: AtomicBool,
    reply_timeout: Duration,
    first_reply: Duration,
    key: [u8; 32],
}

/// A joined session. Dropping it closes the connection.
pub struct Session {
    pub welcome: Welcome,
    inner: Arc<Inner>,
}

fn is_file_frame(frame: &Frame) -> bool {
    frame.kind == KIND_FILE_AUTH
        || matches!(frame.kind(), Some(Kind::FileMeta | Kind::FileChunk | Kind::FileEnd | Kind::FileError))
}

fn read_loop(inner: Arc<Inner>, mut reader: BufReader<Sock>, tx: Sender<ClientEvent>) {
    let reason = loop {
        let frame = match read_frame(&mut reader) {
            Ok(f) => f,
            Err(ProtoError::Io(e)) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                break t!("The host stopped answering.");
            }
            Err(_) => break t!("Disconnected from the host."),
        };
        if inner.outbox.is_closed() {
            break t!("Connection closed.");
        }
        match frame.kind() {
            Some(Kind::Ping) => {
                if !inner.outbox.push(&Frame::empty(Kind::Pong)) {
                    break t!("The connection is overloaded.");
                }
            }
            Some(Kind::Game) => {
                if let Ok(msg) = GameMsg::from_payload(&frame.payload) {
                    let _ = tx.send(ClientEvent::Game(msg));
                }
            }
            Some(Kind::PeerEvent) => {
                if let Ok(mut ev) = frame.parse::<PeerEvent>("PeerEvent") {
                    ev.peer.name = clean_name(&ev.peer.name);
                    let _ = tx.send(ClientEvent::Peer(ev));
                }
            }
            Some(Kind::Notice) => {
                if let Ok(n) = frame.parse::<Notice>("Notice") {
                    let _ = tx.send(ClientEvent::Notice(received(&clean_text(&n.text, MAX_TEXT_CHARS))));
                }
            }
            Some(Kind::Lobby) => {
                if let Ok(mut lobby) = frame.parse::<Lobby>("Lobby") {
                    clean_lobby(&mut lobby);
                    let _ = tx.send(ClientEvent::Lobby(lobby));
                }
            }
            Some(Kind::LobbyStart) => {
                if let Ok(mut start) = frame.parse::<LobbyStart>("LobbyStart") {
                    clean_start(&mut start);
                    let _ = tx.send(ClientEvent::Start(start));
                }
            }
            Some(Kind::Reject) => {
                let msg = reject_text(&frame).map(|r| r.message).unwrap_or_default();
                break t!("Disconnected by the host: {message}", message = msg);
            }
            _ if is_file_frame(&frame) => {
                let slot = lock(&inner.files).clone();
                if let Some(slot) = slot {
                    // Blocks while the fetching thread is busy writing to disk
                    // (back-pressure); fails once that fetch was abandoned.
                    if slot.send(frame).is_err() {
                        *lock(&inner.files) = None;
                    }
                }
            }
            _ => {}
        }
    };
    inner.outbox.close();
    hang_up(&inner.stream);
    *lock(&inner.files) = None;
    let reason =
        if inner.closed_by_user.load(Ordering::SeqCst) { t!("Connection closed.") } else { reason };
    let _ = tx.send(ClientEvent::Closed(reason));
}

impl Session {
    /// Sends a game frame; `msg.peer` is the destination (`HOST_PEER`, a
    /// client id or `BROADCAST_PEER`). Never blocks; if the connection is
    /// hopelessly backed up it is closed (a `Closed` event follows).
    pub fn send_game(&self, msg: GameMsg) {
        if !self.inner.outbox.push(&msg.to_frame()) {
            cut(&self.inner.stream);
        }
    }

    pub fn send_status(&self, s: Status) {
        if !self.inner.outbox.push(&Frame::json(Kind::Status, &s)) {
            cut(&self.inner.stream);
        }
    }

    /// Sends this player's own lobby line to the host.
    pub fn report(&self, r: LobbyReport) {
        if !self.inner.outbox.push(&Frame::json(Kind::LobbyReport, &r)) {
            cut(&self.inner.stream);
        }
    }

    /// Sends lines of this player's logs to the host. They are dropped while
    /// the line is busy: the game's own messages come first.
    pub fn log(&self, text: String) {
        if self.inner.outbox.has_room() {
            self.inner.outbox.push(&Frame::json(Kind::Log, &LogText { text }));
        }
    }

    pub fn is_closed(&self) -> bool {
        self.inner.outbox.is_closed()
    }

    /// Closes the connection. Idempotent. A `Closed` event follows.
    pub fn close(&self) {
        self.inner.closed_by_user.store(true, Ordering::SeqCst);
        self.inner.outbox.close();
        cut(&self.inner.stream);
    }

    fn with_file_frames<T>(
        &self,
        what: FileKind,
        name: &str,
        run: impl FnOnce(NextFrame, u32, Option<Proof>) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        // One transfer at a time per session.
        let _guard = lock(&self.inner.fetch_lock);
        if self.is_closed() {
            bail!("{}", t!("Disconnected from the host."));
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = sync_channel::<Frame>(8);
        *lock(&self.inner.files) = Some(tx);
        self.inner.outbox.push(&Frame::json(Kind::FileRequest, &FileRequest { id, what, name: name.to_string() }));
        let (timeout, patience) = (self.inner.reply_timeout, self.inner.first_reply);
        let asked = Instant::now();
        let mut answered = false;
        let mut next = || loop {
            match rx.recv_timeout(timeout) {
                Ok(frame) => {
                    answered = true;
                    return Ok(frame);
                }
                // Nothing yet, but the session is alive (the reader thread ends
                // it after `silence` without a frame, which also closes this
                // channel): the host is still preparing its answer, e.g. hashing
                // a large Mods folder or save. Keep waiting.
                Err(RecvTimeoutError::Timeout) if !answered && !self.is_closed() && asked.elapsed() < patience => {}
                Err(RecvTimeoutError::Timeout) if answered => {
                    return Err(anyhow!("{}", t!("The host did not continue the transfer.")));
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(anyhow!("{}", t!("No answer from the host to the file request.")));
                }
                Err(RecvTimeoutError::Disconnected) => return Err(anyhow!("{}", t!("Disconnected from the host."))),
            }
        };
        let proof = Proof { key: &self.inner.key, what, name };
        let result = run(&mut next, id, Some(proof));
        *lock(&self.inner.files) = None;
        result
    }

    /// Like [`Pending::fetch`], but while playing (late save sync). Game
    /// traffic keeps flowing; only one fetch runs at a time.
    pub fn fetch(
        &self,
        what: FileKind,
        name: &str,
        dest: &Path,
        expect_sha256: Option<&str>,
        progress: &mut dyn FnMut(u64, u64),
    ) -> anyhow::Result<FileMeta> {
        self.with_file_frames(what, name, |next, id, proof| {
            receive_to_path(next, id, proof, dest, expect_sha256, progress)
        })
    }

    pub fn fetch_bytes(&self, what: FileKind, name: &str) -> anyhow::Result<Vec<u8>> {
        self.with_file_frames(what, name, receive_to_vec)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}
