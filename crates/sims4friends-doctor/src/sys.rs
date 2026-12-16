//! The single seam to the operating system: everything that probes the machine
//! or starts another program goes through [`System`], so tests can inject a fake
//! and never start Steam, query the firewall or look at real processes.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Name of the inbound firewall rule Sims4Friends asks for.
pub const FIREWALL_RULE_NAME: &str = "Sims4Friends";

/// Executable names of the running game (compared case-insensitively).
pub const GAME_PROCESS_NAMES: &[&str] = &["TS4_x64.exe", "TS4_DX9_x64.exe", "TS4.exe", "TS4_x64_fpb.exe"];

/// Result of the read-only firewall probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirewallRule {
    /// A rule with our name exists (and, as far as we can tell, points to our program).
    Present,
    /// No rule with our name.
    Absent,
    /// A rule with our name exists but for a different program path.
    OtherProgram,
    /// Could not be determined (not Windows, netsh missing, ...).
    Unknown,
}

/// Probes and side effects. [`RealSystem`] is the production implementation.
pub trait System: Send + Sync {
    /// Clock used for backup / quarantine timestamps.
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
    /// `true` if a Sims 4 game process is running. Never kills anything.
    fn game_running(&self) -> bool;
    /// Read-only check for the inbound rule named `rule_name`.
    fn firewall_rule(&self, rule_name: &str, program: &Path) -> FirewallRule;
    /// Opens a URL (e.g. `steam://...`) with the OS handler.
    fn open_url(&self, url: &str) -> io::Result<()>;
    /// Starts a program detached, without waiting.
    fn spawn(&self, program: &Path, args: &[OsString]) -> io::Result<()>;
    /// Starts `program` with the raw argument string elevated (UAC prompt on Windows).
    fn spawn_elevated(&self, program: &str, args: &str) -> io::Result<()>;
    /// Path of the EA app launcher, if installed.
    fn ea_app_path(&self) -> Option<PathBuf>;
}

/// The real machine.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealSystem;

impl System for RealSystem {
    fn game_running(&self) -> bool {
        let names = process_names();
        names.iter().any(|n| GAME_PROCESS_NAMES.iter().any(|g| g.eq_ignore_ascii_case(n)))
    }

    fn firewall_rule(&self, rule_name: &str, program: &Path) -> FirewallRule {
        firewall_rule_impl(rule_name, program)
    }

    fn open_url(&self, url: &str) -> io::Result<()> {
        open_url_impl(url)
    }

    fn spawn(&self, program: &Path, args: &[OsString]) -> io::Result<()> {
        std::process::Command::new(program).args(args).spawn().map(|_| ())
    }

    fn spawn_elevated(&self, program: &str, args: &str) -> io::Result<()> {
        spawn_elevated_impl(program, args)
    }

    fn ea_app_path(&self) -> Option<PathBuf> {
        ea_app_path_impl()
    }
}

// ------------------------------------------------------------------ firewall

/// A console program that must not open a console of its own (the launcher's
/// window has none to share).
#[cfg(windows)]
fn hidden(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(windows)]
fn firewall_rule_impl(rule_name: &str, program: &Path) -> FirewallRule {
    let out = hidden("netsh")
        .args(["advfirewall", "firewall", "show", "rule", &format!("name={rule_name}"), "verbose"])
        .output();
    let out = match out {
        Ok(o) => o,
        Err(_) => return FirewallRule::Unknown,
    };
    // The text is localized; only the exit code is reliable (1 = no such rule).
    if !out.status.success() {
        return FirewallRule::Absent;
    }
    let prog = program.to_string_lossy().to_lowercase();
    if !prog.is_ascii() {
        // netsh prints in the OEM code page; do not guess for non-ASCII paths.
        return FirewallRule::Present;
    }
    let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
    if text.contains(&prog) {
        FirewallRule::Present
    } else {
        FirewallRule::OtherProgram
    }
}

#[cfg(not(windows))]
fn firewall_rule_impl(_rule_name: &str, _program: &Path) -> FirewallRule {
    FirewallRule::Unknown
}

// ----------------------------------------------------------- starting things

#[cfg(windows)]
fn open_url_impl(url: &str) -> io::Result<()> {
    std::process::Command::new("rundll32.exe").arg("url.dll,FileProtocolHandler").arg(url).spawn().map(|_| ())
}

#[cfg(target_os = "macos")]
fn open_url_impl(url: &str) -> io::Result<()> {
    std::process::Command::new("open").arg(url).spawn().map(|_| ())
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn open_url_impl(url: &str) -> io::Result<()> {
    std::process::Command::new("xdg-open").arg(url).spawn().map(|_| ())
}

#[cfg(windows)]
fn spawn_elevated_impl(program: &str, args: &str) -> io::Result<()> {
    // PowerShell single-quoted strings: a quote is escaped by doubling it.
    let q = |s: &str| s.replace('\'', "''");
    let script = format!("Start-Process -FilePath '{}' -ArgumentList '{}' -Verb RunAs", q(program), q(args));
    hidden("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .spawn()
        .map(|_| ())
}

#[cfg(not(windows))]
fn spawn_elevated_impl(_program: &str, _args: &str) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "elevation is only implemented on Windows"))
}

#[cfg(windows)]
fn ea_app_path_impl() -> Option<PathBuf> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    use winreg::RegKey;
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        if let Ok(key) = hklm.open_subkey_with_flags("SOFTWARE\\Electronic Arts\\EA Desktop", KEY_READ | view) {
            for value in ["LauncherAppPath", "DesktopAppPath", "ClientPath"] {
                if let Ok(p) = key.get_value::<String, _>(value) {
                    let p = PathBuf::from(p);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn ea_app_path_impl() -> Option<PathBuf> {
    None
}

// ------------------------------------------------------------- process list

/// Image names of all running processes (best effort, empty on failure).
#[cfg(windows)]
pub fn process_names() -> Vec<String> {
    use std::ffi::c_void;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
        fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: isize = -1;

    let mut names = Vec::new();
    // SAFETY: plain Win32 calls with a correctly sized, zero-initialised entry
    // struct; the snapshot handle is closed before returning.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot as isize == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return names;
        }
        let mut entry: ProcessEntry32W = std::mem::zeroed();
        entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let mut ok = Process32FirstW(snapshot, &mut entry);
        while ok != 0 {
            let len = entry.sz_exe_file.iter().position(|&c| c == 0).unwrap_or(entry.sz_exe_file.len());
            names.push(String::from_utf16_lossy(&entry.sz_exe_file[..len]));
            ok = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    names
}

/// Image names of all running processes (best effort, empty on failure).
#[cfg(not(windows))]
pub fn process_names() -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/proc") {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
                if let Ok(s) = std::fs::read_to_string(e.path().join("comm")) {
                    names.push(s.trim().to_string());
                }
            }
        }
    }
    names
}

// ------------------------------------------------------------- known folder

/// The user's Documents folder as Windows reports it (may be redirected, e.g. to OneDrive).
#[cfg(windows)]
pub fn documents_dir() -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }
    // FOLDERID_Documents {FDD39AD0-238F-46AF-ADB4-6C85480369C7}
    const FOLDERID_DOCUMENTS: Guid =
        Guid { data1: 0xFDD3_9AD0, data2: 0x238F, data3: 0x46AF, data4: [0xAD, 0xB4, 0x6C, 0x85, 0x48, 0x03, 0x69, 0xC7] };

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(rfid: *const Guid, flags: u32, token: *mut c_void, path: *mut *mut u16) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(pv: *mut c_void);
    }

    // SAFETY: SHGetKnownFolderPath returns a NUL-terminated wide string that we
    // copy and then free with CoTaskMemFree, as documented.
    let from_shell = unsafe {
        let mut raw: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&FOLDERID_DOCUMENTS, 0, std::ptr::null_mut(), &mut raw);
        let result = if hr >= 0 && !raw.is_null() {
            let mut len = 0usize;
            while *raw.add(len) != 0 {
                len += 1;
            }
            Some(PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, len))))
        } else {
            None
        };
        if !raw.is_null() {
            CoTaskMemFree(raw as *mut c_void);
        }
        result
    };
    from_shell
        .filter(|p| p.is_dir())
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Documents")).filter(|p| p.is_dir()))
}

/// The user's Documents folder.
#[cfg(not(windows))]
pub fn documents_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Documents")).filter(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_list_contains_this_test() {
        // Read-only probe; must at least see something on supported systems.
        let names = process_names();
        if cfg!(windows) {
            assert!(names.iter().any(|n| n.to_lowercase().ends_with(".exe")), "{names:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn documents_dir_resolves() {
        let d = documents_dir().expect("Documents folder");
        assert!(d.is_dir());
    }
}
