//! Updates from the releases on GitHub: looking for one, fetching and installing it.
//!
//! Next to the zip for players a release has `update.json` (version, checksums,
//! news) and `update.sig`, its signature with the key of the project
//! (`tools/signing.py`). What GitHub says only helps to find the files; everything
//! that counts is in the signed file. So not even somebody who took over the
//! account there can hand out a program.

mod http;
#[cfg(test)]
mod tests;

use anyhow::{bail, ensure, Context, Result};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use sims4friends_doctor::selfupdate;
use sims4friends_lang::t;
use sims4friends_proto::auth::sha256_hex;
use sims4friends_proto::version::cmp_versions;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::Command;

const KEYS: &str = include_str!("../../release-keys.txt");
const MANIFEST: &str = "update.json";
const SIGNATURE: &str = "update.sig";
const DIR_IN_ZIP: &str = "Sims4Friends/";
const EXE_IN_ZIP: &str = "Sims4Friends/sims4friends.exe";
/// More than a release will ever have; keeps a wrong answer from filling the memory.
const MAX_SIZE: u64 = 200_000_000;

/// Debug builds only: "<address of a test server> <public key>" instead of GitHub.
#[cfg(debug_assertions)]
pub const ENV_TEST: &str = "SIMS4FRIENDS_TEST_UPDATES";

/// Where releases are and whose signature counts.
pub struct Place {
    /// The list of releases.
    list: String,
    /// The files are under `<files>/v<version>/<name>`.
    files: String,
    keys: Vec<VerifyingKey>,
}

/// The signed facts about a release.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Release {
    program: String,
    pub version: String,
    /// The section of the changelog per language (`en`, `de`).
    news: BTreeMap<String, String>,
    pub zip_size: u64,
    zip_sha256: String,
    exe_size: u64,
    exe_sha256: String,
}

impl Release {
    /// What is new, in the player's language if there is a text in it.
    pub fn news(&self) -> &str {
        let text = |code: &str| self.news.get(code).map(|n| n.as_str());
        text(sims4friends_lang::current().code()).or_else(|| text("en")).unwrap_or_default()
    }

    /// Whether the program with this checksum is the one of this release.
    pub fn is_program(&self, sha256: &str) -> bool {
        self.exe_sha256.eq_ignore_ascii_case(sha256.trim())
    }
}

/// An entry in the list of GitHub.
#[derive(Deserialize)]
struct Listed {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
}

fn key(hex: &str) -> Option<VerifyingKey> {
    VerifyingKey::from_bytes(&bytes(hex)?).ok()
}

fn bytes<const N: usize>(hex: &str) -> Option<[u8; N]> {
    let hex = hex.trim();
    if hex.len() != 2 * N || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; N];
    for (n, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * n..2 * n + 2], 16).ok()?;
    }
    Some(out)
}

/// `0.5.2`: only such versions, because they become part of addresses.
fn is_version(text: &str) -> bool {
    text.len() <= 30 && text.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

impl Place {
    /// The project's releases; `None` as long as there is no key for them.
    pub fn of_project() -> Option<Place> {
        #[cfg(debug_assertions)]
        if let Some(test) = std::env::var(ENV_TEST).ok().filter(|t| !t.is_empty()) {
            let (base, k) = test.split_once(' ')?;
            return Some(Place { list: format!("{base}/list"), files: format!("{base}/files"), keys: vec![key(k)?] });
        }
        let keys: Vec<_> = KEYS.lines().filter(|l| !l.starts_with('#')).filter_map(key).collect();
        let project = env!("CARGO_PKG_REPOSITORY");
        let name = project.strip_prefix("https://github.com/")?;
        (!keys.is_empty()).then(|| Place {
            // Not "latest": that leaves out pre-releases.
            list: format!("https://api.github.com/repos/{name}/releases?per_page=20"),
            files: format!("{project}/releases/download"),
            keys,
        })
    }

    /// The newest release if it is newer than `own`.
    pub fn newer_than(&self, own: &str) -> Result<Option<Release>> {
        let get = |url: &str, limit| http::get(url, limit, &mut |_| true).with_context(|| url.to_string());
        let list: Vec<Listed> = serde_json::from_slice(&get(&self.list, 5_000_000)?)?;
        let newest = list
            .iter()
            .filter(|r| !r.draft && [MANIFEST, SIGNATURE].iter().all(|f| r.assets.iter().any(|a| a.name == *f)))
            .filter_map(|r| r.tag_name.strip_prefix('v').filter(|v| is_version(v)))
            .filter(|v| cmp_versions(v, own) == Ordering::Greater)
            .max_by(|a, b| cmp_versions(a, b));
        newest.map(|version| self.exactly(version)).transpose()
    }

    /// The release with exactly this version: the one a host has, for whoever joins it.
    /// `version` may come from the network, and it becomes part of an address.
    pub fn exactly(&self, version: &str) -> Result<Release> {
        ensure!(is_version(version), "{version:?} is not a version");
        let get = |name: &str, limit| {
            let url = format!("{}/v{version}/{name}", self.files);
            http::get(&url, limit, &mut |_| true).with_context(|| url)
        };
        self.read(&get(MANIFEST, 500_000)?, &get(SIGNATURE, 1_000)?, version)
    }

    /// Believes `manifest` only if it is signed and belongs to `version`:
    /// otherwise an old release could be put forward as a new one.
    fn read(&self, manifest: &[u8], signature: &[u8], version: &str) -> Result<Release> {
        let signature = std::str::from_utf8(signature).ok().and_then(bytes).context("the signature cannot be read")?;
        let signature = Signature::from_bytes(&signature);
        ensure!(self.keys.iter().any(|k| k.verify_strict(manifest, &signature).is_ok()), "the signature is not from the project");
        let release: Release = serde_json::from_slice(manifest)?;
        ensure!(release.program == "sims4friends", "the signed file is for something else");
        ensure!(release.version == version, "release {version} contains the files of {}", release.version);
        ensure!(release.zip_size.max(release.exe_size) <= MAX_SIZE, "the release is too big");
        Ok(release)
    }

    /// Fetches the program of `release` and the files next to it. `progress` hears
    /// how many bytes are there and stops it by returning false, then there is nothing.
    pub fn fetch(&self, release: &Release, progress: &mut dyn FnMut(u64) -> bool) -> Result<Option<Fetched>> {
        let url = format!("{0}/v{1}/Sims4Friends-{1}.zip", self.files, release.version);
        let zip = match http::get(&url, release.zip_size, progress) {
            Ok(zip) => zip,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => return Ok(None),
            Err(e) => return Err(e).context(t!("The new version could not be downloaded")),
        };
        if sha256_hex(&zip) != release.zip_sha256 {
            bail!(t!("The download is incomplete or was changed. Nothing was replaced."));
        }
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip))?;
        let mut exe = Vec::new();
        zip.by_name(EXE_IN_ZIP)?.take(release.exe_size + 1).read_to_end(&mut exe)?;
        ensure!(sha256_hex(&exe) == release.exe_sha256, "the program in the zip is not the signed one");
        let mut beside = Vec::new();
        for i in 0..zip.len() {
            let mut file = zip.by_index(i)?;
            let name = file.name().to_owned();
            let Some(plain) = name.strip_prefix(DIR_IN_ZIP).filter(|n| is_plain_name(n)) else { continue };
            if file.is_dir() || name == EXE_IN_ZIP {
                continue;
            }
            let mut bytes = Vec::new();
            file.by_ref().take(MAX_SIZE + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64 <= MAX_SIZE, "the release is too big");
            beside.push((plain.to_owned(), bytes));
        }
        Ok(Some(Fetched { program: exe, beside }))
    }
}

/// What an update brings: the program and the files next to it in the zip
/// (`LICENSE.txt`, `THIRD-PARTY.txt` …). The zip is checked against the signed
/// file, so they are as trustworthy as the program.
pub struct Fetched {
    pub program: Vec<u8>,
    beside: Vec<(String, Vec<u8>)>,
}

/// A file name without folders that cannot point anywhere else.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
}

/// Writes the files of an update next to `exe`. Only texts and helpers: a
/// file that cannot be written is left as it was.
fn put_beside(exe: &Path, beside: &[(String, Vec<u8>)]) {
    for (name, bytes) in beside {
        let path = exe.with_file_name(name);
        if let Err(e) = std::fs::write(&path, bytes) {
            log::warn!("update: could not write {}: {e}", path.display());
        }
    }
}

/// Starts the new program and makes sure it stays: how the window goes on after an update.
pub fn start(exe: &Path, args: &[OsString]) -> std::io::Result<()> {
    if crate::joining::stays(&mut Command::new(exe).args(args).spawn()?) {
        return Ok(());
    }
    Err(std::io::Error::other(t!("the loaded program ends again at once")))
}

/// Puts the new program in the place of `exe` and starts it with `args` through
/// `spawn`. If that fails, the old one is put back; otherwise the files next to
/// it are replaced too.
pub fn install(
    exe: &Path,
    release: &Release,
    fetched: &Fetched,
    args: &[OsString],
    spawn: &dyn Fn(&Path, &[OsString]) -> std::io::Result<()>,
) -> Result<()> {
    let new = sims4friends_doctor::util::with_suffix(exe, selfupdate::TMP_SUFFIX);
    std::fs::write(&new, &fetched.program).with_context(|| t!("Could not write {path}", path = new.display()))?;
    let swapped = selfupdate::swap_and_spawn(exe, &new, &release.exe_sha256, args, spawn);
    match swapped {
        Ok(()) => put_beside(exe, &fetched.beside),
        Err(_) => {
            let _ = std::fs::remove_file(&new);
        }
    }
    swapped
}
