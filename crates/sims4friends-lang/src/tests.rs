//! Besides the functions here this checks all crates: every text has a
//! translation with the same arguments, and no translation is left over.

use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[test]
fn arguments_are_filled_in() {
    let count = 3;
    assert_eq!(t!("{name} has {count} mods {{x}}", name = "Ben", count), "Ben has 3 mods {x}");
    assert_eq!(wire!("{name} left", name = format!("B{}", "en"),), "Ben left");
    assert_eq!(t!("plain"), "plain");
}

#[test]
fn a_filled_template_is_recognised() {
    let pair = |n: &str, v: &str| (n.to_string(), v.to_string());
    assert_eq!(values("{who}: version {v}.", "Ben: version 1.2."), Some(vec![pair("who", "Ben"), pair("v", "1.2")]));
    assert_eq!(values("Full: {n}", "Full: 8"), Some(vec![pair("n", "8")]));
    assert_eq!(values("Full: {n}", "Empty: 8"), None);
    assert_eq!(values("Full", "Full!"), None);
}

#[test]
fn codes_of_the_system_are_understood() {
    assert_eq!(Language::from_code("de_AT.UTF-8"), Some(Language::German));
    assert_eq!(Language::from_code("en-US"), Some(Language::English));
    assert_eq!(Language::from_code("fr"), None);
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The string literal at the start of `code`, and what follows it.
fn literal(code: &str) -> Option<(String, &str)> {
    let mut chars = code.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &code[i + 2..])),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                '\n' => {
                    // A continued line: the indentation is not part of the text.
                    let rest = chars.as_str();
                    let skip = rest.len() - rest.trim_start().len();
                    while chars.as_str().len() > rest.len() - skip {
                        chars.next();
                    }
                }
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
    None
}

/// Every text given to `t!`, `ts!` or `wire!` or marked with `// lang:`, and where.
fn used() -> BTreeMap<String, String> {
    texts_in_code(&["t!(", "ts!(", "wire!("], true)
}

fn texts_in_code(markers: &[&str], listed: bool) -> BTreeMap<String, String> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for name in ["sims4friends-net", "sims4friends-doctor", "sims4friends"] {
        sources(&crates.join(name).join("src"), &mut files);
    }
    let mut out = BTreeMap::new();
    for file in files {
        let code = std::fs::read_to_string(&file).unwrap().replace("\r\n", "\n");
        for marker in markers {
            for (at, _) in code.match_indices(marker) {
                if code[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue; // assert!(, print!(
                }
                let line = format!("{}:{}", file.display(), code[..at].matches('\n').count() + 1);
                match literal(code[at + marker.len()..].trim_start()) {
                    Some((text, _)) => {
                        out.insert(text, line);
                    }
                    None => panic!("{line}: {marker} needs a literal"),
                }
            }
        }
        // Texts that are translated somewhere else: `// lang: "…"`.
        for (at, _) in code.match_indices("// lang: ").filter(|_| listed) {
            if let Some((text, _)) = literal(&code[at + 9..]) {
                out.insert(text, file.display().to_string());
            }
        }
    }
    out
}

/// Whatever a player sends is recognised and shown in German.
#[test]
fn texts_from_other_players_are_shown_in_german() {
    let sent = texts_in_code(&["wire!("], false);
    assert!(sent.len() > 20, "{}", sent.len());
    for (text, line) in sent {
        let names = arguments(&text);
        let args: Vec<(&str, String)> = names.iter().enumerate().map(|(n, a)| (a.as_str(), format!("1.2{n}"))).collect();
        let want = fill(text_in(Language::German, &text), &args);
        assert_eq!(received_in(Language::German, &fill(&text, &args)), want, "{line}");
    }
    let got = received_in(Language::German, "The host, Anna left the round. To load anew together, please close the game without saving; then the newest state is handed out.");
    assert!(got.starts_with("Der Host, Anna hat die Runde verlassen"), "{got}");
    assert_eq!(received_in(Language::German, "Anna, please wait"), "Anna, please wait");
}

fn arguments(text: &str) -> BTreeSet<String> {
    parts(text).into_iter().filter_map(|p| if let Part::Arg(a) = p { Some(a) } else { None }).collect()
}

#[test]
fn every_text_has_a_translation() {
    let used = used();
    let mut wrong = Vec::new();
    // The same text in two files must mean the same.
    for (n, file) in GERMAN.iter().enumerate() {
        for (text, t) in serde_json::from_str::<BTreeMap<String, String>>(file).unwrap() {
            for other in &GERMAN[..n] {
                let other: BTreeMap<String, String> = serde_json::from_str(other).unwrap();
                if other.get(&text).is_some_and(|o| *o != t) {
                    wrong.push(format!("two translations: {text:?}"));
                }
            }
        }
    }
    for (text, line) in &used {
        match german().get(text) {
            None => wrong.push(format!("{line}: no translation: {text:?}")),
            Some(t) if arguments(t) != arguments(text) => wrong.push(format!("{line}: other arguments: {t:?}")),
            _ => {}
        }
        for a in arguments(text) {
            if a.is_empty() || !a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                wrong.push(format!("{line}: {{{a}}} is not a plain name"));
            }
        }
    }
    let help: BTreeSet<String> = serde_json::from_str::<BTreeMap<String, String>>(include_str!("../de/cli.json")).unwrap().into_keys().collect();
    for text in german().keys() {
        if !used.contains_key(text) && !help.contains(text) {
            wrong.push(format!("not used any more: {text:?}"));
        }
    }
    assert!(wrong.is_empty(), "{} problems:\n{}", wrong.len(), wrong.join("\n"));
}
