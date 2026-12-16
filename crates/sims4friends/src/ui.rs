//! Output, questions, the stop flag and the `-v` logger. Everything goes to the
//! console, or to the window once [`attach_window`] was called.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use sims4friends_lang::t;
use sims4friends_proto::Lobby;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);

/// `true` once Ctrl+C was pressed (or, in the test sandbox, stdin was closed).
pub fn stopped() -> bool {
    STOP.load(Ordering::SeqCst)
}

pub fn request_stop() {
    STOP.store(true, Ordering::SeqCst);
}

// --------------------------------------------------------------------- window

/// What a running session tells the window.
#[derive(Debug)]
pub enum Event {
    /// One line for the log.
    Line(String),
    /// Something the player has to notice (also a line of the log).
    Alert(String),
    /// The lobby changed; `me` is this player.
    Lobby { lobby: Lobby, me: u16 },
    /// The lobby is open under these addresses: (kind, address).
    Hosting { addresses: Vec<(String, String)> },
    /// `what` is [`SAVE_PROGRESS`] or the path of a mod file.
    Progress { what: String, done: u64, total: u64 },
    Mods(ModNews),
    /// Script mods the game here could not load.
    FailedMods(Vec<String>),
    /// The host gave the start signal.
    Started,
    /// The save to load in the game, as the game shows it; `steam_asks` when Steam
    /// was told to start the game with options it may ask about; `resume` when the
    /// game's "Resume Game" opens it.
    Load { save: Option<String>, steam_asks: bool, resume: bool },
    /// The game Sims4Friends started does not run (or does again).
    NoGame(bool),
    /// What loading anew waits for; empty when it is not under way.
    Reload(String),
    /// The round ended after everybody closed the game; the host starts again.
    RoundOver,
    /// No connection to the host at the moment; the session goes on trying.
    Disconnected,
    Question(Question),
    /// Somebody wants to join; answered with the command "admit" or "refuse".
    Knock { id: u64, name: String, address: String },
    /// That is settled.
    KnockOver(u64),
    /// A new launcher process took over; this one has to go.
    Replaced,
}

/// The `what` of [`Event::Progress`] while the save is fetched; not translated.
// lang: "save"
pub const SAVE_PROGRESS: &str = "save";

/// How the mods here differ from the host's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModNews {
    pub missing: Vec<String>,
    pub different: Vec<String>,
    pub extra: Vec<String>,
    /// Missing and different ones are copied from the host.
    pub copying: bool,
}

/// A yes/no question; dropping `answer` counts as "no".
#[derive(Debug)]
pub struct Question {
    pub ask: Ask,
    pub answer: Sender<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Plain { title: String, text: String, yes: String },
    /// The store would update the game.
    GameUpdate { have: String, want: String, store: String },
}

struct Window {
    events: Mutex<Sender<Event>>,
    wake: Box<dyn Fn() + Send + Sync>,
    log: Mutex<Option<std::fs::File>>,
}

static WINDOW: OnceLock<Window> = OnceLock::new();

/// From now on all output and all questions go to the window. `wake` makes it
/// look at `events`; every line is also appended to `log`.
pub fn attach_window(events: Sender<Event>, wake: impl Fn() + Send + Sync + 'static, log: Option<std::fs::File>) {
    let _ = WINDOW.set(Window { events: Mutex::new(events), wake: Box::new(wake), log: Mutex::new(log) });
}

/// Lines for the host, see [`crate::sharelog`].
static UNSENT: Mutex<std::collections::VecDeque<String>> = Mutex::new(std::collections::VecDeque::new());

fn remember(line: &str) {
    let mut lines = UNSENT.lock().unwrap_or_else(|e| e.into_inner());
    if lines.len() >= 5000 {
        lines.pop_front();
    }
    lines.push_back(line.to_string());
}

/// What was logged since the last call, at most 200 lines at once.
pub fn take_log_lines() -> Vec<String> {
    let mut lines = UNSENT.lock().unwrap_or_else(|e| e.into_inner());
    let n = lines.len().min(200);
    lines.drain(..n).collect()
}

/// `text` behind the time of day.
fn stamped(text: &str) -> String {
    let now = std::time::SystemTime::now();
    // Time zones differ by whole minutes.
    let seconds = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() % 60);
    match crate::gui::local_time(now) {
        Some([_, _, _, h, m]) => format!("{h:02}:{m:02}:{seconds:02} {text}"),
        None => text.to_string(),
    }
}

/// Hands `event` to the window; nothing happens on the console.
pub fn emit(event: Event) {
    if let Some(w) = WINDOW.get() {
        let _ = w.events.lock().unwrap_or_else(|e| e.into_inner()).send(event);
        (w.wake)();
    }
}

pub fn in_window() -> bool {
    WINDOW.get().is_some()
}

impl Window {
    fn write_log(&self, text: &str) {
        let text = &stamped(text);
        remember(text);
        if let Some(f) = self.log.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = writeln!(f, "{text}");
        }
    }

    fn line(&self, text: &str) {
        self.write_log(text);
        for part in text.lines() {
            let part = for_window(part);
            match part.trim() {
                "" => {}
                t if t.starts_with("! ") => emit(Event::Alert(t[2..].to_string())),
                t => emit(Event::Line(t.to_string())),
            }
        }
    }
}

/// Console advice that makes no sense in the window is cut or reworded.
fn for_window(text: &str) -> String {
    rewordings().iter().fold(text.to_string(), |t, (from, to)| t.replace(from.as_str(), to))
}

/// Pieces of console texts and what the window says instead, in the
/// language of the moment. Each piece is part of a longer text elsewhere.
fn rewordings() -> Vec<(String, String)> {
    let cut = String::new;
    vec![
        (t!(" (Quit with Ctrl+C)"), cut()),
        (t!(" Quit with Ctrl+C."), cut()),
        (t!(" (For a new start: “unlock”, “lock”, then “start”.)"), t!(" For a new start, unlock and lock again.")),
        (t!(" (with “sims4friends doctor --fix”)"), cut()),
        (t!(" (confirm with “sims4friends doctor --fix --yes”)"), cut()),
        (t!(" (--code <room code>)"), cut()),
        (t!(" Please give it with --code <room code>."), t!(" Ask them to open the lobby without a room code.")),
        (t!(" (--no-save)"), cut()),
        (t!(" (--no-save or none found)"), cut()),
        (t!(" Please type “lock” again in a moment."), t!(" Please try again in a moment.")),
        (t!(" Type “start” to begin."), cut()),
        (t!("The host can offer it again with “save”."), t!("The host can offer it again with “Resync save”.")),
        (t!(" (Details: “sims4friends doctor”)"), t!(" (“Check installation”)")),
        (t!("Is “sims4friends host” running at the host?"), t!("Is the lobby open at the host?")),
        (t!(" (“sims4friends doctor” at the host)"), cut()),
        (t!("The host should run “sims4friends doctor”."), t!("The host should open “Check installation”.")),
        (t!("Please run “sims4friends doctor --fix”."), t!("Please open “Check installation”.")),
        (t!("Please give the game folder with --game-dir."), t!("Please choose the game folder in the settings.")),
        (t!(" (You can set an address with --bind <IP>.)"), cut()),
        (t!("Quit the game and join again with Sims4Friends using “--sync-mods”."), t!("Quit the game and join the lobby again.")),
    ]
}

/// An error message reworded for the window.
pub fn window_text(text: &str) -> String {
    for_window(text)
}

/// Before a session starts in the window: the stop of the one before and
/// commands nobody took are forgotten. No session may be running.
pub fn new_session() {
    // What happened in an earlier lobby is none of the next host's business.
    UNSENT.lock().unwrap_or_else(|e| e.into_inner()).clear();
    STOP.store(false, Ordering::SeqCst);
    if TYPED.get().is_some() {
        let rx = input().lock().unwrap_or_else(|e| e.into_inner());
        while rx.try_recv().is_ok() {}
    }
}

/// Window only: gives the running session a command, as if typed.
pub fn type_command(line: &str) {
    input();
    if let Some(tx) = TYPED.get() {
        let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(line.to_string());
    }
}

/// The sending side of [`input`] in the window.
static TYPED: OnceLock<Mutex<Sender<String>>> = OnceLock::new();

/// Whether somebody is there to answer a question.
pub fn can_ask() -> bool {
    in_window() || stdin_is_terminal()
}

/// Puts a question to the window and waits; a stop counts as "no".
fn ask_window(ask: Ask) -> bool {
    let (answer, rx) = channel();
    emit(Event::Question(Question { ask, answer }));
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(yes) => return yes,
            Err(RecvTimeoutError::Timeout) if !stopped() => {}
            Err(_) => return false,
        }
    }
}

/// Asks before the store updates the game. Without anybody to ask the answer
/// is "yes": the player started the launcher to get into this session.
pub fn confirm_game_update(have: &str, want: &str, store: &str) -> bool {
    if in_window() {
        return ask_window(Ask::GameUpdate { have: have.into(), want: want.into(), store: store.into() });
    }
    if !stdin_is_terminal() {
        return true;
    }
    say(t!("  The update from {have} to {want} cannot be undone. Mods and CC may stop working until there are new", have, want));
    say(t!("  versions of them. Your saves are backed up first."));
    confirm(&t!("  Update through {store} now?", store))
}

/// Installs the Ctrl+C handler. The first Ctrl+C asks for a clean shutdown,
/// the second one ends the process immediately.
pub fn install_ctrlc() {
    let result = ctrlc::set_handler(|| {
        if STOP.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }
    });
    if let Err(e) = result {
        log::warn!("Ctrl+C handler could not be installed: {e}");
    }
}

static STOP_ON_EOF: AtomicBool = AtomicBool::new(false);

/// Test sandbox only: stop when stdin reaches end-of-file, so a test that
/// drops (or dies with) its pipe never leaves launcher processes behind.
pub fn stop_on_stdin_eof() {
    stdin_is_terminal();
    STOP_ON_EOF.store(true, Ordering::SeqCst);
    input();
}

/// The lines typed on stdin. One thread reads stdin for the whole process, so
/// questions ([`ask`]) and host commands never compete for the same line. At
/// end-of-file the sender is dropped (and, in the sandbox, a stop requested).
fn input() -> &'static Mutex<Receiver<String>> {
    static LINES: OnceLock<Mutex<Receiver<String>>> = OnceLock::new();
    LINES.get_or_init(|| {
        let (tx, rx) = channel();
        if in_window() {
            let _ = TYPED.set(Mutex::new(tx));
            return Mutex::new(rx);
        }
        let started = std::thread::Builder::new().name("sims4friends-stdin".into()).spawn(move || {
            let mut stdin = std::io::stdin().lock();
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match stdin.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(String::from_utf8_lossy(&buf).trim().to_string()).is_err() {
                            break;
                        }
                    }
                }
            }
            if STOP_ON_EOF.load(Ordering::SeqCst) {
                request_stop();
            }
        });
        if started.is_err() && STOP_ON_EOF.load(Ordering::SeqCst) {
            request_stop();
        }
        Mutex::new(rx)
    })
}

/// What [`next_line`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(String),
    /// Nothing typed within the time given.
    Nothing,
    /// Stdin is closed (or not readable): no line will ever come.
    Closed,
}

/// Waits up to `timeout` for the next line typed on stdin.
pub fn next_line(timeout: Duration) -> Line {
    match input().lock().unwrap_or_else(|e| e.into_inner()).recv_timeout(timeout) {
        Ok(text) => Line::Text(text),
        Err(RecvTimeoutError::Timeout) => Line::Nothing,
        Err(RecvTimeoutError::Disconnected) => Line::Closed,
    }
}

/// Sleeps up to `total`; returns `false` if a stop was requested meanwhile.
pub fn sleep_unless_stopped(total: Duration) -> bool {
    let end = Instant::now() + total;
    loop {
        if stopped() {
            return false;
        }
        let now = Instant::now();
        if now >= end {
            return true;
        }
        std::thread::sleep((end - now).min(Duration::from_millis(100)));
    }
}

/// One line for the player.
pub fn say(text: impl AsRef<str>) {
    if let Some(w) = WINDOW.get() {
        return w.line(text.as_ref());
    }
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", text.as_ref());
    let _ = out.flush();
}

/// One line that only helps on the console (commands to type and the like).
pub fn console_only(text: impl AsRef<str>) {
    if !in_window() {
        say(text);
    }
}

/// Like [`say`]; the window shows it until the player has seen it.
pub fn alert(text: impl AsRef<str>) {
    match WINDOW.get() {
        Some(w) => {
            w.write_log(text.as_ref());
            emit(Event::Alert(for_window(text.as_ref()).trim().trim_start_matches("! ").to_string()));
        }
        None => say(text),
    }
}

/// One line on stderr for something that went wrong.
pub fn complain(text: impl AsRef<str>) {
    if in_window() {
        return alert(text);
    }
    let mut out = std::io::stderr().lock();
    let _ = writeln!(out, "{}", text.as_ref());
    let _ = out.flush();
}

/// Whether a person can answer questions. Determined once, and never probed
/// in the test sandbox: on Windows the check blocks while any process (this
/// one or the parent a restarted launcher inherited the pipe from) is reading
/// from the same piped stdin.
pub fn stdin_is_terminal() -> bool {
    static IS_TERMINAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IS_TERMINAL.get_or_init(|| {
        let sandbox = std::env::var_os(crate::system::ENV_SANDBOX).map(|v| !v.is_empty()).unwrap_or(false);
        !sandbox && std::io::stdin().is_terminal()
    })
}

/// Reads one trimmed line from stdin; `None` at end of input.
pub fn read_line() -> Option<String> {
    input().lock().unwrap_or_else(|e| e.into_inner()).recv().ok()
}

/// Asks a question with an optional default (shown in brackets, used on an
/// empty answer). `None` when the input ended.
pub fn ask(question: &str, default: Option<&str>) -> Option<String> {
    {
        let mut out = std::io::stdout().lock();
        let _ = match default {
            Some(d) if !d.is_empty() => write!(out, "{question} [{d}]: "),
            _ => write!(out, "{question}: "),
        };
        let _ = out.flush();
    }
    let answer = read_line()?;
    if answer.is_empty() {
        Some(default.unwrap_or("").to_string())
    } else {
        Some(answer)
    }
}

/// Yes/no question. Without a terminal nobody can answer, so the answer is "no".
pub fn confirm(question: &str) -> bool {
    if in_window() {
        return ask_window(Ask::Plain { title: t!("Question"), text: question.trim().into(), yes: t!("Yes") });
    }
    if !stdin_is_terminal() {
        return false;
    }
    match ask(&format!("{question} {}", t!("(y/n)")), Some("n")) {
        Some(a) => is_yes(&a),
        None => false,
    }
}

/// [`confirm`] with a title, details and the label of the "yes" button for the window.
pub fn confirm_as(title: &str, text: &str, yes: &str, question: &str) -> bool {
    if in_window() {
        return ask_window(Ask::Plain { title: title.into(), text: text.trim().into(), yes: yes.into() });
    }
    confirm(question)
}

pub fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "j" | "ja" | "y" | "yes")
}

// --------------------------------------------------------------------- logger

struct Logger;

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // Other crates only get a word in when something is wrong.
        metadata.level() <= log::max_level() && (metadata.level() <= log::Level::Warn || metadata.target().starts_with("sims4friends"))
    }
    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            let text = format!("[{}] {}", record.level().as_str().to_lowercase(), record.args());
            match WINDOW.get() {
                Some(w) => w.write_log(&text),
                None => complain(text),
            }
        }
    }
    fn flush(&self) {}
}

/// `-v` shows informational details, `-vv` everything.
pub fn init_logger(verbose: u8) {
    let level = match verbose {
        0 => log::LevelFilter::Error,
        1 => log::LevelFilter::Debug,
        _ => log::LevelFilter::Trace,
    };
    let _ = log::set_logger(&Logger);
    log::set_max_level(level);
}

/// Human-readable size.
pub fn size_text(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        let mb = format!("{:.1}", bytes as f64 / (1024.0 * 1024.0));
        match sims4friends_lang::current() {
            sims4friends_lang::Language::German => format!("{} MB", mb.replace('.', ",")),
            sims4friends_lang::Language::English => format!("{mb} MB"),
        }
    } else if bytes >= 1024 {
        format!("{} KB", bytes / 1024)
    } else {
        t!("{bytes} bytes", bytes)
    }
}

/// Progress callback for file transfers: prints at most every two seconds.
pub fn progress_printer(what: String) -> impl FnMut(u64, u64) {
    let mut last = Instant::now();
    move |done, total| {
        if in_window() {
            if total > 0 && (done >= total || last.elapsed() >= Duration::from_millis(100)) {
                last = Instant::now();
                emit(Event::Progress { what: what.clone(), done, total });
            }
            return;
        }
        if last.elapsed() >= Duration::from_secs(2) && total > 0 {
            last = Instant::now();
            let percent = done * 100 / total;
            let what = sims4friends_lang::text(&what);
            say(t!("  {what}: {done} of {total} ({percent}%)", what, done = size_text(done), total = size_text(total), percent));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{for_window, rewordings};
    use std::collections::HashMap;

    #[test]
    fn console_advice_is_reworded_for_the_window() {
        assert_eq!(for_window("Waiting for the host. (Quit with Ctrl+C)"), "Waiting for the host.");
        assert_eq!(for_window("Anna (2) is here."), "Anna (2) is here.");
    }

    /// All translations, read from the files (the language is never switched in a test).
    fn translations() -> HashMap<String, String> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../sims4friends-lang/de");
        let mut all = HashMap::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            all.extend(serde_json::from_str::<HashMap<String, String>>(&text).unwrap());
        }
        all
    }

    /// A piece that no longer occurs in any text would silently stop working.
    #[test]
    fn every_piece_occurs_in_a_whole_text_in_both_languages() {
        let german = translations();
        for (piece, _) in rewordings() {
            let in_english = german.keys().any(|k| *k != piece && k.contains(&piece));
            assert!(in_english, "no English text contains {piece:?}");
            let Some(german_piece) = german.get(&piece) else { panic!("no translation of {piece:?}") };
            let in_german = german.iter().any(|(k, v)| *k != piece && v.contains(german_piece.as_str()));
            assert!(in_german, "no German text contains {german_piece:?}");
        }
    }
}
