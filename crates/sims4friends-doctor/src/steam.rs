//! Reading Steam's `appmanifest_<appid>.acf` (read-only).

use std::path::{Path, PathBuf};

/// The top-level values of an app manifest that matter for update detection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest {
    pub buildid: String,
    pub target_buildid: String,
    pub state_flags: Option<u32>,
    pub bytes_to_download: u64,
    pub bytes_downloaded: u64,
    /// The language chosen in Steam (`german`, `english` ...); empty if unknown.
    pub language: String,
}

impl Manifest {
    /// `true` when Steam reports an update that is queued, running or incomplete.
    /// `StateFlags == 4` means "fully installed"; a `TargetBuildID` other than
    /// `buildid` (and other than 0) means a newer build is known.
    pub fn update_pending(&self) -> bool {
        if let Some(flags) = self.state_flags {
            if flags != 4 {
                return true;
            }
        }
        let target = self.target_buildid.trim();
        !target.is_empty() && target != "0" && target != self.buildid.trim()
    }

    /// Download progress in percent, if Steam is downloading something.
    pub fn download_percent(&self) -> Option<u8> {
        if self.bytes_to_download == 0 {
            return None;
        }
        Some(((self.bytes_downloaded.min(self.bytes_to_download) as u128 * 100) / self.bytes_to_download as u128) as u8)
    }
}

/// Path of the manifest inside a Steam library.
pub fn manifest_path(library: &Path, appid: u32) -> PathBuf {
    library.join("steamapps").join(format!("appmanifest_{appid}.acf"))
}

/// Reads and parses the manifest; `None` if missing or unreadable.
pub fn read_manifest(library: &Path, appid: u32) -> Option<Manifest> {
    let bytes = std::fs::read(manifest_path(library, appid)).ok()?;
    Some(parse_manifest(&String::from_utf8_lossy(&bytes)))
}

/// Splits a VDF line into its quoted tokens (`"key"  "value"`).
fn quoted_tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut tok = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(n) = chars.next() {
                        tok.push(n);
                    }
                }
                '"' => break,
                other => tok.push(other),
            }
        }
        out.push(tok);
    }
    out
}

/// All `"key" "value"` pairs at the given nesting depth (1 = directly inside the root object).
pub fn vdf_pairs(text: &str, depth: usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut level = 0usize;
    for line in text.lines() {
        let t = line.trim();
        if t == "{" {
            level += 1;
        } else if t == "}" {
            level = level.saturating_sub(1);
        } else if level == depth {
            let toks = quoted_tokens(t);
            if toks.len() == 2 {
                out.push((toks[0].clone(), toks[1].clone()));
            }
        }
    }
    out
}

/// Parses the text of an `appmanifest_*.acf`.
pub fn parse_manifest(text: &str) -> Manifest {
    let mut m = Manifest::default();
    for (k, v) in vdf_pairs(text, 1) {
        match k.to_ascii_lowercase().as_str() {
            "buildid" => m.buildid = v,
            "targetbuildid" => m.target_buildid = v,
            "stateflags" => m.state_flags = v.trim().parse().ok(),
            "bytestodownload" => m.bytes_to_download = v.trim().parse().unwrap_or(0),
            "bytesdownloaded" => m.bytes_downloaded = v.trim().parse().unwrap_or(0),
            _ => {}
        }
    }
    // In `UserConfig` and, as installed, in `MountedConfig`.
    m.language = vdf_pairs(text, 2).into_iter().find(|(k, _)| k.eq_ignore_ascii_case("language")).map(|(_, v)| v.to_lowercase()).unwrap_or_default();
    m
}

/// Library paths listed in Steam's `libraryfolders.vdf`.
pub fn parse_library_folders(text: &str) -> Vec<PathBuf> {
    vdf_pairs(text, 2).into_iter().filter(|(k, _)| k.eq_ignore_ascii_case("path")).map(|(_, v)| PathBuf::from(v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACF: &str = "\"AppState\"\n{\n\t\"appid\"\t\t\"1222670\"\n\t\"StateFlags\"\t\t\"4\"\n\t\"buildid\"\t\t\"27241311\"\n\t\"BytesToDownload\"\t\t\"200\"\n\t\"BytesDownloaded\"\t\t\"50\"\n\t\"TargetBuildID\"\t\t\"27241311\"\n\t\"InstalledDepots\"\n\t{\n\t\t\"1222671\"\n\t\t{\n\t\t\t\"buildid\"\t\t\"999\"\n\t\t}\n\t}\n}\n";

    #[test]
    fn parses_top_level_only() {
        let m = parse_manifest(ACF);
        assert_eq!(m.buildid, "27241311");
        assert_eq!(m.target_buildid, "27241311");
        assert_eq!(m.state_flags, Some(4));
        assert_eq!(m.download_percent(), Some(25));
        assert!(!m.update_pending());
    }

    #[test]
    fn the_language_chosen_in_steam() {
        let config = "\t\"UserConfig\"\n\t{\n\t\t\"language\"\t\t\"German\"\n\t}\n}\n";
        assert_eq!(parse_manifest(&format!("{}{config}", ACF.trim_end().trim_end_matches('}'))).language, "german");
        assert_eq!(parse_manifest(ACF).language, "");
    }

    #[test]
    fn pending_detection() {
        let mut m = parse_manifest(ACF);
        m.state_flags = Some(1026);
        assert!(m.update_pending());
        m.state_flags = Some(4);
        m.target_buildid = "27300000".into();
        assert!(m.update_pending());
        m.target_buildid = "0".into();
        assert!(!m.update_pending());
        m.target_buildid.clear();
        assert!(!m.update_pending());
    }

    #[test]
    fn library_folders() {
        let text = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"1\"\t\t\"2\"\n\t\t}\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"E:\\\\SteamLibrary\"\n\t}\n}\n";
        assert_eq!(
            parse_library_folders(text),
            vec![PathBuf::from("C:\\Program Files (x86)\\Steam"), PathBuf::from("E:\\SteamLibrary")]
        );
    }
}
