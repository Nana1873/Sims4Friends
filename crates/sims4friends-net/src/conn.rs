//! Plumbing shared by host, client and the mod bridge: timing knobs and a
//! bounded outgoing queue drained by one writer thread per connection.

use sims4friends_proto::{auth, FileKind, Frame, Kind, MAX_FRAME};
use std::collections::VecDeque;
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// All timing / sizing knobs. Production uses `Default`; tests shrink them.
#[derive(Debug, Clone)]
pub(crate) struct Timings {
    /// A `Ping` is sent this often on every established connection.
    pub ping_interval: Duration,
    /// A welcomed peer that sends nothing for this long is dropped.
    pub silence: Duration,
    /// Read timeout for each step of the handshake (until `AuthOk`).
    pub handshake: Duration,
    /// Wall-clock limit for the whole handshake on the host, however slowly
    /// the bytes trickle in.
    pub handshake_total: Duration,
    /// An authenticated client that has not sent `Ready` yet (it may be
    /// waiting for a game update) may stay silent this long.
    pub pending_idle: Duration,
    /// How long a player without a room code waits for the host's player.
    pub knock: Duration,
    /// After a question to the host's player, the next one from the same
    /// address waits this long, and longer once somebody there was refused.
    pub knock_pause: Duration,
    pub knock_pause_refused: Duration,
    /// Constant delay before a wrong room code is answered.
    pub bad_auth_delay: Duration,
    /// A single socket write may block this long before the peer counts as dead.
    pub write_timeout: Duration,
    /// How long a client waits for an answer from the host.
    pub reply_timeout: Duration,
    /// How long a joined client waits for the *first* frame of a file answer
    /// while the session is alive (the host may still be hashing its Mods folder).
    pub first_reply: Duration,
    /// Outgoing control/game frames queued per peer before it is dropped.
    pub queue_frames: usize,
    /// Outgoing control/game bytes queued per peer before it is dropped.
    pub queue_bytes: usize,
}

impl Default for Timings {
    fn default() -> Self {
        Timings {
            ping_interval: Duration::from_secs(5),
            silence: Duration::from_secs(20),
            handshake: Duration::from_secs(5),
            handshake_total: Duration::from_secs(10),
            pending_idle: Duration::from_secs(2 * 60 * 60),
            knock: Duration::from_secs(10 * 60),
            knock_pause: Duration::from_secs(5),
            knock_pause_refused: Duration::from_secs(15),
            bad_auth_delay: Duration::from_millis(400),
            write_timeout: Duration::from_secs(15),
            reply_timeout: Duration::from_secs(60),
            first_reply: Duration::from_secs(45 * 60),
            queue_frames: 4096,
            queue_bytes: 48 * 1024 * 1024,
        }
    }
}

/// File chunks waiting in the low-priority lane before `push_file` blocks.
const FILE_LANE: usize = 4;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Inner {
    ctrl: VecDeque<Arc<Vec<u8>>>,
    ctrl_bytes: usize,
    file: VecDeque<Arc<Vec<u8>>>,
    closed: bool,
    draining: bool,
}

/// Outgoing queue of one connection. Two lanes: control/game frames (never
/// block the sender; overflow means the peer is too slow and must be dropped)
/// and file frames (few slots, the pushing file thread blocks). The writer
/// always prefers the control lane, so a file transfer cannot starve play.
pub(crate) struct Outbox {
    inner: Mutex<Inner>,
    cv: Condvar,
    max_frames: usize,
    max_bytes: usize,
}

pub(crate) enum Next {
    Data(Arc<Vec<u8>>),
    Idle,
    Closed,
}

impl Outbox {
    pub fn new(t: &Timings) -> Arc<Outbox> {
        Arc::new(Outbox {
            inner: Mutex::new(Inner {
                ctrl: VecDeque::new(),
                ctrl_bytes: 0,
                file: VecDeque::new(),
                closed: false,
                draining: false,
            }),
            cv: Condvar::new(),
            max_frames: t.queue_frames.max(1),
            max_bytes: t.queue_bytes,
        })
    }

    /// Queues an encoded frame. Returns `false` when the queue overflowed:
    /// the outbox is then closed and the caller must drop the connection.
    /// Pushing to an already closed outbox is silently ignored (`true`).
    pub fn push_bytes(&self, bytes: Arc<Vec<u8>>) -> bool {
        // 4 length bytes + kind + payload. The receiver would treat a larger
        // frame as a protocol error and hang up, so it is not sent at all.
        if bytes.len() > 4 + MAX_FRAME {
            log::warn!("dropping oversized outgoing frame ({} bytes)", bytes.len());
            return true;
        }
        let mut g = lock(&self.inner);
        if g.closed || g.draining {
            return true;
        }
        if g.ctrl.len() >= self.max_frames || (!g.ctrl.is_empty() && g.ctrl_bytes + bytes.len() > self.max_bytes) {
            g.closed = true;
            g.ctrl.clear();
            g.file.clear();
            g.ctrl_bytes = 0;
            drop(g);
            self.cv.notify_all();
            return false;
        }
        g.ctrl_bytes += bytes.len();
        g.ctrl.push_back(bytes);
        drop(g);
        self.cv.notify_all();
        true
    }

    /// Less than a quarter of what may wait is waiting.
    pub fn has_room(&self) -> bool {
        let g = lock(&self.inner);
        g.ctrl.len() < self.max_frames / 4 && g.ctrl_bytes < self.max_bytes / 4
    }

    pub fn push(&self, frame: &Frame) -> bool {
        self.push_bytes(Arc::new(frame.encode()))
    }

    /// Queues a file frame, blocking while the file lane is full. Returns
    /// `false` when the connection is gone.
    pub fn push_file(&self, frame: &Frame) -> bool {
        let bytes = Arc::new(frame.encode());
        let mut g = lock(&self.inner);
        loop {
            if g.closed || g.draining {
                return false;
            }
            if g.file.len() < FILE_LANE {
                g.file.push_back(bytes);
                drop(g);
                self.cv.notify_all();
                return true;
            }
            g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Closes immediately; queued frames are discarded.
    pub fn close(&self) {
        let mut g = lock(&self.inner);
        g.closed = true;
        g.ctrl.clear();
        g.file.clear();
        g.ctrl_bytes = 0;
        drop(g);
        self.cv.notify_all();
    }

    /// Accepts nothing new; the writer sends what is queued and then stops.
    pub fn close_after_drain(&self) {
        lock(&self.inner).draining = true;
        self.cv.notify_all();
    }

    pub fn is_closed(&self) -> bool {
        let g = lock(&self.inner);
        g.closed || g.draining
    }

    fn next(&self, wait: Duration) -> Next {
        let deadline = Instant::now() + wait;
        let mut g = lock(&self.inner);
        loop {
            if g.closed {
                return Next::Closed;
            }
            if let Some(b) = g.ctrl.pop_front() {
                g.ctrl_bytes -= b.len();
                return Next::Data(b);
            }
            if let Some(b) = g.file.pop_front() {
                drop(g);
                self.cv.notify_all();
                return Next::Data(b);
            }
            if g.draining {
                g.closed = true;
                return Next::Closed;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Next::Idle;
            }
            g = self.cv.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// Writer loop of one connection: sends queued frames, one `write_all` per
/// frame (so frames never interleave), and a `Ping` every `ping_interval`.
/// Returns when the outbox is closed or the socket fails.
pub(crate) fn run_writer(mut stream: Sock, outbox: &Outbox, ping_interval: Duration, write_timeout: Duration) {
    let _ = stream.set_write_timeout(Some(write_timeout));
    let ping = Frame::empty(Kind::Ping).encode();
    let mut last_ping = Instant::now();
    loop {
        let wait = ping_interval.saturating_sub(last_ping.elapsed());
        if wait.is_zero() {
            last_ping = Instant::now();
            if stream.write_all(&ping).is_err() {
                break;
            }
            continue;
        }
        match outbox.next(wait) {
            Next::Data(b) => {
                if stream.write_all(&b).is_err() {
                    break;
                }
            }
            Next::Idle => {}
            Next::Closed => break,
        }
    }
    outbox.close();
    // Only ever half-close (see `hang_up`). The reader thread of this
    // connection notices the closed outbox, the peer's EOF or its read timeout.
    hang_up(&stream);
}

/// Compares two secrets without an early exit on the first differing byte.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    use sha2::{Digest, Sha256};
    let (ha, hb) = (Sha256::digest(a), Sha256::digest(b));
    let mut diff = 0u8;
    for (x, y) in ha.iter().zip(hb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Ends a connection from our side: sends FIN, never touches the receive side.
///
/// A plain FIN lets everything already queued (e.g. a `Reject`) arrive; the
/// peer sees EOF and closes, which in turn ends our reader. A peer that does
/// not react runs into the read timeout, and readers stop at the next frame
/// once their outbox is closed. Shutting down the receive side as well would
/// make Windows reset the connection as soon as more data arrives.
pub(crate) fn hang_up(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
}

/// One socket handle shared by the reader thread, the writer thread and
/// whoever closes the connection.
///
/// `TcpStream::try_clone` is deliberately not used: on Windows every duplicate
/// keeps its own copy of the read / write timeouts, and shutting down one
/// duplicate does not reliably wake a `recv` blocked on another.
#[derive(Clone)]
pub(crate) struct Sock(Arc<TcpStream>);

impl Sock {
    pub fn new(stream: TcpStream) -> Sock {
        Sock(Arc::new(stream))
    }
}

impl std::ops::Deref for Sock {
    type Target = TcpStream;
    fn deref(&self) -> &TcpStream {
        &self.0
    }
}

impl Read for Sock {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Sock {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Ends a connection for good. Used where nothing important is still on its
/// way to the peer (forced drops, user close). Besides sending FIN this
/// normally wakes our own reader thread blocked on the socket; on Windows that
/// was observed to fail on rare occasions, in which case the reader ends when
/// the peer hangs up, at the next frame (closed outbox) or at its read timeout.
pub(crate) fn cut(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Both);
}

// ------------------------------------------------------- bounded frame reads

/// Fills `buf` completely or fails once `deadline` has passed. Unlike a plain
/// read timeout this cannot be stretched by sending one byte every few seconds.
fn read_exact_by(reader: &mut BufReader<Sock>, buf: &mut [u8], deadline: Instant) -> io::Result<()> {
    let mut filled = 0;
    while filled < buf.len() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "deadline passed"));
        }
        reader.get_ref().set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => filled += n,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Reads one frame of at most `max_len` bytes (kind + payload) before
/// `deadline`. The announced length is checked *before* anything is
/// allocated, so a stranger cannot make the host reserve megabytes.
pub(crate) fn read_frame_bounded(reader: &mut BufReader<Sock>, max_len: usize, deadline: Instant) -> io::Result<Frame> {
    let mut hdr = [0u8; 4];
    read_exact_by(reader, &mut hdr, deadline)?;
    let len = u32::from_le_bytes(hdr) as usize;
    if len == 0 || len > max_len.min(MAX_FRAME) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame length not acceptable here"));
    }
    let mut kind = [0u8; 1];
    read_exact_by(reader, &mut kind, deadline)?;
    let mut payload = vec![0u8; len - 1];
    read_exact_by(reader, &mut payload, deadline)?;
    Ok(Frame { kind: kind[0], payload })
}

// ------------------------------------------------------- file authentication

/// Frame kind of [`FileAuth`].
pub(crate) const KIND_FILE_AUTH: u8 = sims4friends_proto::Kind::FileAuth as u8;
pub(crate) use sims4friends_proto::FileAuth;

/// Key known only to the two ends of one handshake: derived from the room
/// code key and the exact `Hello` / `Challenge` bytes (which carry both nonces).
pub(crate) fn session_key(room_key: &[u8; 32], hello_payload: &[u8], challenge_payload: &[u8]) -> [u8; 32] {
    auth::transcript_mac(room_key, b"s4together-session-v1", hello_payload, challenge_payload)
}

fn file_auth_input(id: u32, what: FileKind, size: u64, sha256: &str) -> Vec<u8> {
    let what = serde_json::to_string(&what).unwrap_or_default();
    format!("{id}\n{what}\n{size}\n{}\n", sha256.trim().to_ascii_lowercase()).into_bytes()
}

/// MAC over what the client asked for (`id`, `what`, `requested_name`) and
/// what the host is about to send (`size`, `sha256`), hex.
pub(crate) fn file_mac(key: &[u8; 32], id: u32, what: FileKind, requested_name: &str, size: u64, sha256: &str) -> String {
    let mac = auth::transcript_mac(key, b"s4together-file-v1", &file_auth_input(id, what, size, sha256), requested_name.as_bytes());
    auth::to_hex(&mac)
}

pub(crate) fn file_mac_ok(
    key: &[u8; 32],
    id: u32,
    what: FileKind,
    requested_name: &str,
    size: u64,
    sha256: &str,
    mac_hex: &str,
) -> bool {
    auth::verify_mac(key, b"s4together-file-v1", &file_auth_input(id, what, size, sha256), requested_name.as_bytes(), mac_hex)
}
