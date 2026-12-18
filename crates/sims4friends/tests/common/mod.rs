//! Shared helpers for the integration tests: fixture installations in temp
//! dirs, launcher child processes with captured output, and a fake in-game mod
//! speaking the IPC protocol.
//!
//! Every launcher is started with `SIMS4FRIENDS_TEST_SANDBOX=1`, `--game-dir` and
//! `--user-dir`, so nothing here can touch the real Sims folders, Steam, the
//! firewall or real processes. Children stop when their stdin pipe closes,
//! which also happens when a test panics. They speak English
//! (`SIMS4FRIENDS_LANG=en`) unless a test asks for another language.

#![allow(dead_code)]

use sims4friends_proto::{read_frame, Frame, GameMsg, Kind, ModConfig, ModHello, ModState, Session};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const EXE: &str = env!("CARGO_BIN_EXE_sims4friends");
pub const WAIT: Duration = Duration::from_secs(40);

pub fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

pub fn default_ini(version: &str) -> String {
    format!("[Config]\r\nfoo = 1\r\n\r\n[Version]\r\ncdsversion = 49.0\r\ngameversion = {version}\r\ncodeversion = 1.300.000.258\r\n")
}

pub const OPTIONS_OK: &[u8] = b"[options]\r\nedgescrolling = 1\r\n\r\nscriptmodsenabled = 1\r\nmodsdisabled = 0\r\nlanguage = de-DE\r\n";
pub const OPTIONS_BROKEN: &[u8] = b"[options]\r\nedgescrolling = 1\r\n\r\nscriptmodsenabled = 0\r\nmodsdisabled = 1\r\nlanguage = de-DE\r\n";
pub const RESOURCE_CFG: &[u8] = b"Priority 500\r\nPackedFile *.package\r\nPackedFile */*.package\r\n";

const ACF: &str = "\"AppState\"\n{\n\t\"appid\"\t\t\"1222670\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"buildid\"\t\t\"27241311\"\n\t\"BytesToDownload\"\t\t\"0\"\n\t\"BytesDownloaded\"\t\t\"0\"\n\t\"TargetBuildID\"\t\t\"27241311\"\n}\n";

/// A fake installation (Steam layout) in its own temp dir.
pub struct Fixture {
    pub tmp: tempfile::TempDir,
    pub game_dir: PathBuf,
    pub user_dir: PathBuf,
}

impl Fixture {
    pub fn new(version: &str) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let game_dir = root.join("SteamLibrary").join("steamapps").join("common").join("The Sims 4");
        write(&game_dir.join("Game").join("Bin").join("Default.ini"), default_ini(version).as_bytes());
        write(&root.join("SteamLibrary").join("steamapps").join("appmanifest_1222670.acf"), ACF.as_bytes());
        let user_dir = root.join("Docs").join("Electronic Arts").join("Die Sims 4");
        write(&user_dir.join("Options.ini"), OPTIONS_OK);
        let mut gv = (version.len() as u32).to_le_bytes().to_vec();
        gv.extend_from_slice(version.as_bytes());
        write(&user_dir.join("GameVersion.txt"), &gv);
        write(&user_dir.join("Mods").join("Resource.cfg"), RESOURCE_CFG);
        std::fs::create_dir_all(user_dir.join("saves")).unwrap();
        // A stand-in Steam client in the library: the sandboxed launcher looks
        // for it only there. It is never run (see `launch_log`).
        write(&root.join("SteamLibrary").join("steam.exe"), b"not a program");
        Fixture { tmp, game_dir, user_dir }
    }

    /// Pack folders (`EP01`, ...) in the game folder.
    pub fn add_packs(&self, codes: &[&str]) {
        for code in codes {
            std::fs::create_dir_all(self.game_dir.join(code)).unwrap();
        }
    }
    pub fn steam_exe(&self) -> PathBuf {
        self.root().join("SteamLibrary").join("steam.exe")
    }
    /// Receives one line per game start instead of Steam being started.
    pub fn launch_log(&self) -> PathBuf {
        self.root().join("start-log.txt")
    }
    /// The launch log split into lines of tab-separated fields.
    pub fn launches(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.launch_log())
            .unwrap_or_default()
            .lines()
            .map(|l| l.split('\t').map(str::to_string).collect())
            .collect()
    }
    /// The pack cache the launcher keeps next to its settings.
    pub fn pack_cache(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&std::fs::read(self.root().join("sims4friends-packs.json")).ok()?).ok()
    }
    /// Files in the folder of save backups made before a start with packs switched off.
    pub fn save_backups(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = std::fs::read_dir(self.user_dir.join("Sims4Friends_Backups"))
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        out.sort();
        out
    }

    pub fn root(&self) -> &Path {
        self.tmp.path()
    }
    pub fn mods(&self) -> PathBuf {
        self.user_dir.join("Mods")
    }
    pub fn saves(&self) -> PathBuf {
        self.user_dir.join("saves")
    }
    pub fn default_ini(&self) -> PathBuf {
        self.game_dir.join("Game").join("Bin").join("Default.ini")
    }
    pub fn set_game_version(&self, version: &str) {
        write(&self.default_ini(), default_ini(version).as_bytes());
    }
    /// While this file exists, the launchers of this fixture see the game as running.
    pub fn game_running_flag(&self) -> PathBuf {
        self.root().join("spiel-laeuft")
    }

    pub fn marker(&self) -> PathBuf {
        self.root().join("store-update-requested.txt")
    }
    pub fn mod_config(&self) -> Option<ModConfig> {
        serde_json::from_slice(&std::fs::read(self.mods().join("Sims4Friends").join("sims4friends.json")).ok()?).ok()
    }

    /// Plays the store: once the launcher asked for an update (marker file),
    /// "installs" `version` by rewriting the fixture's Default.ini.
    pub fn store_updates_to(&self, version: &str) -> std::thread::JoinHandle<bool> {
        let (marker, ini, version) = (self.marker(), self.default_ini(), version.to_string());
        std::thread::spawn(move || {
            let end = Instant::now() + WAIT;
            while Instant::now() < end {
                if marker.is_file() {
                    std::thread::sleep(Duration::from_millis(300));
                    write(&ini, default_ini(&version).as_bytes());
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        })
    }
}

/// Deterministic filler bytes.
pub fn noise(len: usize, seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2654435761).max(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as u8
        })
        .collect()
}

pub fn sha256_file(path: &Path) -> String {
    sims4friends_proto::auth::sha256_hex(&std::fs::read(path).unwrap())
}

/// The project's releases on a web server of the test. A debug build asks it
/// instead of GitHub when `SIMS4FRIENDS_TEST_UPDATES` is [`Updates::place`].
pub struct Updates {
    pub place: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Updates {
    /// One signed release per (version, program).
    pub fn with(releases: &[(&str, &[u8])]) -> Updates {
        use ed25519_dalek::Signer;
        let key = ed25519_dalek::SigningKey::from_bytes(&[1; 32]);
        let hex = |data: &[u8]| data.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let sha = sims4friends_proto::auth::sha256_hex;
        let mut files = std::collections::HashMap::new();
        for (version, exe) in releases {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            zip.start_file("Sims4Friends/sims4friends.exe", stored).unwrap();
            zip.write_all(exe).unwrap();
            let zip = zip.finish().unwrap().into_inner();
            let facts = serde_json::to_vec(&serde_json::json!({
                "program": "sims4friends", "version": version, "news": {},
                "zip_size": zip.len(), "zip_sha256": sha(&zip), "exe_size": exe.len(), "exe_sha256": sha(exe),
            }))
            .unwrap();
            files.insert(format!("/files/v{version}/update.sig"), hex(&key.sign(&facts).to_bytes()).into_bytes());
            files.insert(format!("/files/v{version}/update.json"), facts);
            files.insert(format!("/files/v{version}/Sims4Friends-{version}.zip"), zip);
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let place = format!("http://{} {}", listener.local_addr().unwrap(), hex(key.verifying_key().as_bytes()));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = String::new();
                let _ = BufReader::new(&stream).read_line(&mut request);
                let path = request.split(' ').nth(1).unwrap_or_default().to_string();
                let (status, body) = files.get(&path).map_or(("404 Not Found", &b""[..]), |b| ("200 OK", b));
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(body);
                seen.lock().unwrap().push(path);
            }
        });
        Updates { place, asked }
    }

    /// The paths that were asked for.
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

/// A launcher child process with captured stdout + stderr.
pub struct Proc {
    pub label: String,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Arc<Mutex<Vec<String>>>,
    /// Number of output pipes that reached end-of-file (2 = nothing more will come).
    closed: Arc<std::sync::atomic::AtomicUsize>,
}

impl Proc {
    pub fn spawn(label: &str, fx: &Fixture, args: &[&str]) -> Proc {
        Proc::spawn_exe(Path::new(EXE), label, Some(fx), args)
    }

    pub fn spawn_exe(exe: &Path, label: &str, fx: Option<&Fixture>, args: &[&str]) -> Proc {
        Proc::spawn_in("en", exe, label, fx, args)
    }

    /// Like [`Proc::spawn_exe`], with the texts in `language` (`en`, `de`).
    pub fn spawn_in(language: &str, exe: &Path, label: &str, fx: Option<&Fixture>, args: &[&str]) -> Proc {
        Proc::spawn_with(&[("SIMS4FRIENDS_LANG", language)], exe, label, fx, args)
    }

    /// Like [`Proc::spawn_exe`], with `env` set for the launcher.
    pub fn spawn_with(env: &[(&str, &str)], exe: &Path, label: &str, fx: Option<&Fixture>, args: &[&str]) -> Proc {
        let mut cmd = Command::new(exe);
        cmd.env("SIMS4FRIENDS_LANG", "en").envs(env.iter().copied());
        cmd.env("SIMS4FRIENDS_TEST_SANDBOX", "1").env_remove("SIMS4FRIENDS_TEST_UPDATE_MARKER").env_remove("SIMS4FRIENDS_TEST_GAME_RUNNING");
        cmd.env_remove("SIMS4FRIENDS_TEST_LAUNCH_LOG");
        cmd.env_remove("SIMS4FRIENDS_CONFIG").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(fx) = fx {
            cmd.env("SIMS4FRIENDS_TEST_UPDATE_MARKER", fx.marker());
            cmd.env("SIMS4FRIENDS_TEST_GAME_RUNNING", fx.game_running_flag());
            cmd.env("SIMS4FRIENDS_TEST_LAUNCH_LOG", fx.launch_log());
            cmd.env("SIMS4FRIENDS_CONFIG", fx.root().join("sims4friends-settings.json"));
            // Scratch files of the launcher stay inside the fixture as well.
            let scratch = fx.root().join("tmp");
            std::fs::create_dir_all(&scratch).unwrap();
            cmd.env("TMP", &scratch).env("TEMP", &scratch).env("TMPDIR", &scratch);
            cmd.arg("--game-dir").arg(&fx.game_dir).arg("--user-dir").arg(&fx.user_dir);
            cmd.args(["--ipc-port", "0"]);
        }
        cmd.args(args);
        let mut child = cmd.spawn().expect("start launcher");
        let lines = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        for (tag, pipe) in [
            ("", Box::new(child.stdout.take().unwrap()) as Box<dyn std::io::Read + Send>),
            ("[err] ", Box::new(child.stderr.take().unwrap()) as Box<dyn std::io::Read + Send>),
        ] {
            let lines = lines.clone();
            let closed = closed.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(pipe);
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match reader.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&buf).trim_end().to_string();
                            lines.lock().unwrap().push(format!("{tag}{line}"));
                        }
                    }
                }
                closed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            });
        }
        let stdin = child.stdin.take();
        Proc { label: label.to_string(), child, stdin, lines, closed }
    }

    pub fn output(&self) -> String {
        self.lines.lock().unwrap().join("\n")
    }

    pub fn count(&self, needle: &str) -> usize {
        self.lines.lock().unwrap().iter().filter(|l| l.contains(needle)).count()
    }

    /// Types a line into the launcher's console.
    pub fn send_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("stdin still open");
        stdin.write_all(format!("{line}\n").as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    /// The number of lines printed so far (for [`Proc::wait_all_from`]).
    pub fn mark(&self) -> usize {
        self.lines.lock().unwrap().len()
    }

    /// Waits until a line containing all of `needles` was printed and returns it.
    pub fn wait_all(&self, needles: &[&str]) -> String {
        self.wait_all_from(0, needles)
    }

    /// Like [`Proc::wait_all`], but only lines printed after `mark`.
    pub fn wait_all_from(&self, mark: usize, needles: &[&str]) -> String {
        self.wait_where(mark, &format!("{needles:?}"), |l| needles.iter().all(|n| l.contains(n)))
    }

    /// Waits until a line printed after `mark` satisfies `pred` and returns it.
    pub fn wait_where(&self, mark: usize, what: &str, pred: impl Fn(&str) -> bool) -> String {
        let end = Instant::now() + WAIT;
        loop {
            let ended = self.closed.load(std::sync::atomic::Ordering::SeqCst) >= 2;
            if let Some(l) = self.lines.lock().unwrap().iter().skip(mark).find(|l| pred(l)) {
                return l.clone();
            }
            if ended {
                panic!("[{}] ended without a line matching {what}. Output:\n{}", self.label, self.output());
            }
            if Instant::now() >= end {
                panic!("[{}] no line matching {what} within {WAIT:?}. Output so far:\n{}", self.label, self.output());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits until a line containing `needle` was printed and returns it.
    pub fn wait_line(&self, needle: &str) -> String {
        self.wait_nth(needle, 1)
    }

    /// Waits until at least `n` lines containing `needle` were printed; returns the n-th.
    pub fn wait_nth(&self, needle: &str, n: usize) -> String {
        let end = Instant::now() + WAIT;
        loop {
            let ended = self.closed.load(std::sync::atomic::Ordering::SeqCst) >= 2;
            {
                let lines = self.lines.lock().unwrap();
                if let Some(l) = lines.iter().filter(|l| l.contains(needle)).nth(n - 1) {
                    return l.clone();
                }
            }
            if ended {
                panic!("[{}] ended without line #{n} containing {needle:?}. Output:\n{}", self.label, self.output());
            }
            if Instant::now() >= end {
                panic!("[{}] no line #{n} containing {needle:?} within {WAIT:?}. Output so far:\n{}", self.label, self.output());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits for the process to exit by itself.
    pub fn wait_exit(&mut self) -> i32 {
        let end = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                // Let the reader threads drain the pipes.
                std::thread::sleep(Duration::from_millis(100));
                return status.code().unwrap_or(-1);
            }
            if Instant::now() >= end {
                panic!("[{}] did not exit within {WAIT:?}. Output so far:\n{}", self.label, self.output());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Asks for a clean shutdown (closes stdin, the sandbox's Ctrl+C) and waits.
    pub fn stop(&mut self) -> i32 {
        self.stdin.take();
        self.wait_exit()
    }

    /// Hard kill, like a crash or a pulled cable.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        // Closing stdin also stops a restarted (grand)child that inherited the pipe.
        self.stdin.take();
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The TCP port from a host's address table.
pub fn host_port(host: &Proc) -> u16 {
    let line = host.wait_line("127.0.0.1:");
    let rest = line.split("127.0.0.1:").nth(1).unwrap();
    rest.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().expect("port in address line")
}

/// Starts a host on loopback with a free port and waits until it is ready.
pub fn start_host(fx: &Fixture, name: &str, code: &str, extra: &[&str]) -> (Proc, u16) {
    let mut args = vec!["host", "--name", name, "--code", code, "--port", "0", "--bind", "127.0.0.1", "--no-discovery"];
    args.extend_from_slice(extra);
    let host = Proc::spawn(&format!("host {name}"), fx, &args);
    host.wait_line("Ready.");
    let port = host_port(&host);
    (host, port)
}

pub fn start_client(fx: &Fixture, name: &str, code: &str, port: u16, extra: &[&str]) -> Proc {
    let addr = format!("127.0.0.1:{port}");
    let mut args = vec!["join", addr.as_str(), "--name", name, "--code", code];
    args.extend_from_slice(extra);
    Proc::spawn(&format!("client {name}"), fx, &args)
}

/// A TCP proxy between client and host that can slow down what the host sends
/// and cut the connection.
pub struct Proxy {
    pub port: u16,
    /// Bytes per second from the host to the client; 0 = unlimited.
    rate: Arc<AtomicUsize>,
    up: Arc<AtomicBool>,
    socks: Arc<Mutex<Vec<TcpStream>>>,
}

impl Proxy {
    pub fn new(target: u16) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let p = Proxy { port, rate: Arc::default(), up: Arc::new(AtomicBool::new(true)), socks: Arc::default() };
        let (rate, up, socks) = (p.rate.clone(), p.up.clone(), p.socks.clone());
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                if !up.load(SeqCst) {
                    continue;
                }
                let Ok(host) = TcpStream::connect(("127.0.0.1", target)) else { continue };
                socks.lock().unwrap().extend([client.try_clone().unwrap(), host.try_clone().unwrap()]);
                for (mut from, mut to, limited) in
                    [(client.try_clone().unwrap(), host.try_clone().unwrap(), false), (host, client, true)]
                {
                    let rate = rate.clone();
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 8192];
                        while let Ok(n @ 1..) = from.read(&mut buf) {
                            if to.write_all(&buf[..n]).is_err() {
                                break;
                            }
                            let rate = rate.load(SeqCst);
                            if limited && rate > 0 {
                                std::thread::sleep(Duration::from_secs_f64(n as f64 / rate as f64));
                            }
                        }
                        let _ = from.shutdown(Shutdown::Both);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        p
    }

    pub fn set_rate(&self, bytes_per_second: usize) {
        self.rate.store(bytes_per_second, SeqCst);
    }

    /// Breaks the connection; nobody gets through until [`Proxy::restore`].
    pub fn cut(&self) {
        self.up.store(false, SeqCst);
        for s in self.socks.lock().unwrap().drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    pub fn restore(&self) {
        self.up.store(true, SeqCst);
    }
}

/// Test stand-in for the script mod: connects to the launcher's loopback
/// bridge exactly like the real mod (port + token from `sims4friends.json`).
pub struct FakeMod {
    stream: TcpStream,
    frames: Receiver<Frame>,
    pub last_session: Option<Session>,
}

impl Drop for FakeMod {
    /// Launchers started meanwhile inherit the reader's copy of the socket
    /// and would keep the connection open for as long as they live.
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl FakeMod {
    pub fn connect(fx: &Fixture) -> FakeMod {
        let end = Instant::now() + WAIT;
        let stream = loop {
            if let Some(cfg) = fx.mod_config() {
                if let Ok(s) = TcpStream::connect(("127.0.0.1", cfg.ipc_port)) {
                    let hello = ModHello { mod_version: "test".into(), game_version: String::new(), token: cfg.token };
                    (&s).write_all(&Frame::json(Kind::ModHello, &hello).encode()).unwrap();
                    break s;
                }
            }
            assert!(Instant::now() < end, "mod bridge not reachable");
            std::thread::sleep(Duration::from_millis(50));
        };
        let (tx, rx) = channel();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        std::thread::spawn(move || {
            while let Ok(frame) = read_frame(&mut reader) {
                if tx.send(frame).is_err() {
                    break;
                }
            }
        });
        FakeMod { stream, frames: rx, last_session: None }
    }

    /// Reports the state of the "running game" like the real mod does.
    pub fn send_state(&self, state: &ModState) {
        (&self.stream).write_all(&Frame::json(Kind::ModState, state).encode()).unwrap();
    }

    pub fn send_game(&self, peer: u16, channel: u8, data: &[u8]) {
        let frame = GameMsg { peer, channel, data: data.to_vec() }.to_frame();
        (&self.stream).write_all(&frame.encode()).unwrap();
    }

    /// Waits for a `Session` frame satisfying `pred` (later ones replace earlier ones).
    pub fn wait_session(&mut self, pred: impl Fn(&Session) -> bool) -> Session {
        if let Some(s) = &self.last_session {
            if pred(s) {
                return s.clone();
            }
        }
        let end = Instant::now() + WAIT;
        loop {
            let left = end.checked_duration_since(Instant::now()).unwrap_or_else(|| panic!("no matching Session; last: {:?}", self.last_session));
            match self.frames.recv_timeout(left) {
                Ok(f) if f.is(Kind::Session) => {
                    let s: Session = f.parse("Session").unwrap();
                    self.last_session = Some(s.clone());
                    if pred(&s) {
                        return s;
                    }
                }
                Ok(_) => {}
                Err(_) => panic!("no matching Session; last: {:?}", self.last_session),
            }
        }
    }

    /// The texts to show in the game that arrive within `timeout`.
    pub fn notices(&mut self, timeout: Duration) -> Vec<String> {
        let end = Instant::now() + timeout;
        let mut out = Vec::new();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match self.frames.recv_timeout(left) {
                Ok(f) if f.is(Kind::Notice) => out.push(f.parse::<sims4friends_proto::Notice>("Notice").unwrap().text),
                Ok(f) if f.is(Kind::Session) => self.last_session = f.parse("Session").ok(),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        out
    }

    /// The next game frame, skipping everything else.
    pub fn next_game(&mut self, timeout: Duration) -> Option<GameMsg> {
        let end = Instant::now() + timeout;
        loop {
            let left = end.checked_duration_since(Instant::now())?;
            match self.frames.recv_timeout(left) {
                Ok(f) if f.is(Kind::Game) => return Some(GameMsg::from_payload(&f.payload).unwrap()),
                Ok(f) if f.is(Kind::Session) => self.last_session = f.parse("Session").ok(),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    pub fn expect_game(&mut self) -> GameMsg {
        self.next_game(WAIT).expect("a game frame")
    }

    pub fn expect_no_game(&mut self) {
        if let Some(m) = self.next_game(Duration::from_millis(400)) {
            panic!("unexpected game frame {m:?}");
        }
    }
}
