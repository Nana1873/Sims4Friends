//! Bridge between the launcher and the in-game mod. Loopback only.

use crate::conn::{constant_time_eq, cut, hang_up, lock, run_writer, Outbox, Sock, Timings};
use crate::text::clean_mod_state;
use anyhow::Context;
use sims4friends_lang::{t, wire};
use sims4friends_proto::{
    read_frame, Frame, GameMsg, Kind, ModHello, ModState, Notice, PeerEvent, Reject, RejectCode, Role, Session,
};
use std::io::{BufReader, ErrorKind, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModEvent {
    Connected(ModHello),
    /// A game frame from the local mod; `peer` = destination.
    Game(GameMsg),
    /// What the running game looks like (cleaned).
    State(ModState),
    Disconnected,
}

struct Link {
    generation: u64,
    outbox: Arc<Outbox>,
    stream: Sock,
}

struct State {
    session: Session,
    link: Option<Link>,
    generation: u64,
}

struct Shared {
    token: String,
    port: u16,
    state: Mutex<State>,
    events: Mutex<Sender<ModEvent>>,
    stop: AtomicBool,
    timings: Timings,
}

/// The listening side of the bridge. Dropping it stops the listener and
/// disconnects the mod.
pub struct Bridge {
    sh: Arc<Shared>,
}

impl Bridge {
    /// Listens on `127.0.0.1:port` (0 = pick a free port).
    pub fn start(port: u16, token: String) -> anyhow::Result<(Bridge, Receiver<ModEvent>)> {
        Bridge::start_with(port, token, Timings::default())
    }

    pub(crate) fn start_with(
        port: u16,
        token: String,
        timings: Timings,
    ) -> anyhow::Result<(Bridge, Receiver<ModEvent>)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .with_context(|| t!("Cannot open local port {port} for the mod", port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let (tx, rx) = channel();
        let sh = Arc::new(Shared {
            token,
            port,
            state: Mutex::new(State {
                session: Session { role: Role::Idle, peer_id: 0, peers: Vec::new(), save_slot: String::new(), ..Default::default() },
                link: None,
                generation: 0,
            }),
            events: Mutex::new(tx),
            stop: AtomicBool::new(false),
            timings,
        });
        let sh2 = sh.clone();
        thread::Builder::new().name("sims4friends-ipc".into()).spawn(move || accept_loop(sh2, listener))?;
        Ok((Bridge { sh }, rx))
    }

    pub fn port(&self) -> u16 {
        self.sh.port
    }

    /// Remembers the session state and sends it to the mod (now, and again
    /// whenever the mod reconnects).
    pub fn set_session(&self, mut s: Session) {
        let mut st = lock(&self.sh.state);
        s.resume |= st.session.resume;
        let frame = Frame::json(Kind::Session, &s);
        st.session = s;
        self.sh.send(&mut st, &frame);
    }

    /// Asks the mod to load the newest save from the main menu. Holds until
    /// the mod connects anew. The function may be called from elsewhere and
    /// does nothing once the bridge is gone.
    pub fn resumer(&self) -> impl Fn() + Send + 'static {
        let sh = Arc::downgrade(&self.sh);
        move || {
            let Some(sh) = sh.upgrade() else { return };
            let mut st = lock(&sh.state);
            st.session.resume = true;
            let frame = Frame::json(Kind::Session, &st.session);
            sh.send(&mut st, &frame);
        }
    }

    /// Hands a game frame from the network to the mod; `peer` = source.
    /// Dropped if no mod is connected.
    pub fn deliver(&self, msg: GameMsg) {
        self.sh.send(&mut lock(&self.sh.state), &msg.to_frame());
    }

    pub fn peer_event(&self, e: PeerEvent) {
        self.sh.send(&mut lock(&self.sh.state), &Frame::json(Kind::PeerEvent, &e));
    }

    /// Shows a text inside the game.
    /// (The mod shows `text` as it is: pass it in the player's language.)
    pub fn notice(&self, text: &str) {
        self.sh.send(&mut lock(&self.sh.state), &Frame::json(Kind::Notice, &Notice { text: text.to_string() }));
    }

    pub fn is_connected(&self) -> bool {
        lock(&self.sh.state).link.is_some()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.sh.stop.store(true, Ordering::SeqCst);
        let mut st = lock(&self.sh.state);
        if let Some(link) = st.link.take() {
            link.outbox.close();
            cut(&link.stream);
        }
    }
}

impl Shared {
    fn emit(&self, ev: ModEvent) {
        let _ = lock(&self.events).send(ev);
    }

    fn send(&self, st: &mut State, frame: &Frame) {
        let overflow = match &st.link {
            Some(link) => !link.outbox.push(frame),
            None => false,
        };
        if overflow {
            // The mod stopped reading: cut it loose, it will reconnect.
            if let Some(link) = st.link.take() {
                cut(&link.stream);
            }
            self.emit(ModEvent::Disconnected);
        }
    }
}

fn accept_loop(sh: Arc<Shared>, listener: TcpListener) {
    while !sh.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => {
                // Bound to loopback already; this is a second line of defence.
                if !peer.ip().is_loopback() {
                    continue;
                }
                let sh2 = sh.clone();
                let _ = thread::Builder::new().name("sims4friends-ipc-conn".into()).spawn(move || handle(sh2, stream));
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(10)),
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[allow(clippy::collapsible_match)]
fn handle(sh: Arc<Shared>, stream: TcpStream) {
    let t = &sh.timings;
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(t.write_timeout));
    // The mod has to identify itself within the handshake timeout.
    let stream = Sock::new(stream);
    let mut reader = BufReader::new(stream.clone());
    let _ = reader.get_ref().set_read_timeout(Some(t.handshake));

    let hello = match read_frame(&mut reader) {
        Ok(f) if f.is(Kind::ModHello) => f.parse::<ModHello>("ModHello").ok(),
        _ => None,
    };
    let hello = match hello {
        Some(h) if constant_time_eq(h.token.as_bytes(), sh.token.as_bytes()) => h,
        _ => {
            let reject = Reject { code: RejectCode::BadAuth, message: wire!("Invalid sign-in of the mod.") };
            let _ = (&*stream).write_all(&Frame::json(Kind::Reject, &reject).encode());
            let _ = stream.shutdown(Shutdown::Both);
            return;
        }
    };

    let outbox = Outbox::new(t);
    let (for_state, for_writer) = (stream.clone(), stream.clone());
    let generation = {
        let mut st = lock(&sh.state);
        if sh.stop.load(Ordering::SeqCst) {
            return;
        }
        // Only one mod at a time: an authenticated newcomer replaces the old link.
        if let Some(old) = st.link.take() {
            old.outbox.close();
            cut(&old.stream);
            sh.emit(ModEvent::Disconnected);
        }
        st.generation += 1;
        let generation = st.generation;
        // Asked of the game before; the launcher asks again if it still wants it.
        st.session.resume = false;
        outbox.push(&Frame::json(Kind::Session, &st.session));
        st.link = Some(Link { generation, outbox: outbox.clone(), stream: for_state });
        sh.emit(ModEvent::Connected(hello));
        generation
    };
    {
        let ob = outbox.clone();
        let (ping, wt) = (t.ping_interval, t.write_timeout);
        let spawned = thread::Builder::new()
            .name("sims4friends-ipc-write".into())
            .spawn(move || run_writer(for_writer, &ob, ping, wt));
        if spawned.is_err() {
            outbox.close();
            hang_up(&stream);
        }
    }
    // No silence limit on loopback: a paused game is quiet for a long time,
    // and a dead game process closes the socket anyway.
    let _ = reader.get_ref().set_read_timeout(None);
    while let Ok(frame) = read_frame(&mut reader) {
        // Replaced by a newer connection: ignore whatever the old one still sends.
        if outbox.is_closed() {
            break;
        }
        match frame.kind() {
            Some(Kind::Game) => {
                if let Ok(msg) = GameMsg::from_payload(&frame.payload) {
                    sh.emit(ModEvent::Game(msg));
                }
            }
            Some(Kind::ModState) => {
                if let Ok(mut state) = frame.parse::<ModState>("ModState") {
                    clean_mod_state(&mut state);
                    sh.emit(ModEvent::State(state));
                }
            }
            Some(Kind::Ping) => {
                if !outbox.push(&Frame::empty(Kind::Pong)) {
                    break;
                }
            }
            _ => {}
        }
    }
    outbox.close();
    hang_up(&stream);
    let mut st = lock(&sh.state);
    if st.link.as_ref().map(|l| l.generation) == Some(generation) {
        st.link = None;
        sh.emit(ModEvent::Disconnected);
    }
}
