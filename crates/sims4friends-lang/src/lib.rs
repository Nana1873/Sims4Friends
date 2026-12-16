//! The language of the texts players see. The code holds the English text;
//! `de/*.json` maps each one to its German translation.
//!
//! ```
//! use sims4friends_lang::t;
//! let name = "Ben";
//! assert_eq!(t!("{name} is here.", name), "Ben is here.");
//! ```
//!
//! Texts for another player are sent in English with [`wire!`], whatever the
//! language here is, and translated by whoever receives them with [`received`].
//!
//! Log texts (`log::…`) are English only and do not belong here.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    German,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::English, Language::German];

    /// `en`, `de` (also `de-DE`, `de_AT.UTF-8`, ...); `None` for anything else.
    pub fn from_code(code: &str) -> Option<Language> {
        match code.trim().split(['-', '_', '.']).next().unwrap_or_default().to_ascii_lowercase().as_str() {
            "en" => Some(Language::English),
            "de" => Some(Language::German),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::German => "de",
        }
    }

    /// The language's own name for itself.
    pub fn name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::German => "Deutsch",
        }
    }
}

/// English until somebody calls [`set`].
static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> Language {
    Language::ALL[CURRENT.load(Ordering::Relaxed) as usize % Language::ALL.len()]
}

pub fn set(language: Language) {
    CURRENT.store(language as u8, Ordering::Relaxed);
}

/// 0: not known, else 1 + the language.
static GAME: AtomicU8 = AtomicU8::new(0);

/// The language the game runs in: its buttons are called by their names there.
/// The launcher's while unknown.
pub fn of_game() -> Language {
    match GAME.load(Ordering::Relaxed) {
        0 => current(),
        n => Language::ALL[(n as usize - 1) % Language::ALL.len()],
    }
}

pub fn set_of_game(language: Option<Language>) {
    GAME.store(language.map_or(0, |l| l as u8 + 1), Ordering::Relaxed);
}

/// A name the game uses itself, in the game's language.
/// Needs a `// lang:` line for the translation check.
pub fn in_game(english: &'static str) -> &'static str {
    text_in(of_game(), english)
}

/// The language of the system; English if there are no texts in it.
pub fn of_system() -> Language {
    system_code().and_then(|c| Language::from_code(&c)).unwrap_or(Language::English)
}

#[cfg(windows)]
fn system_code() -> Option<String> {
    const GERMAN: u16 = 0x07;
    // The low ten bits of a language id name the language without the country.
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    Some(if id & 0x3ff == GERMAN { "de" } else { "en" }.into())
}

#[cfg(not(windows))]
fn system_code() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty())
}

const GERMAN: [&str; 5] = [include_str!("../de/net.json"), include_str!("../de/doctor.json"), include_str!("../de/launcher.json"), include_str!("../de/gui.json"), include_str!("../de/cli.json")];

fn german() -> &'static HashMap<String, String> {
    static TEXTS: OnceLock<HashMap<String, String>> = OnceLock::new();
    TEXTS.get_or_init(|| {
        let mut all = HashMap::new();
        for file in GERMAN {
            all.extend(serde_json::from_str::<HashMap<String, String>>(file).expect("translations are valid JSON"));
        }
        all
    })
}

/// The translation of `english`, or `english` itself.
pub fn text(english: &str) -> &str {
    text_in(current(), english)
}

/// [`text`] in a given language.
pub fn text_in(language: Language, english: &str) -> &str {
    match language {
        Language::English => english,
        Language::German => german().get(english).map_or(english, |t| t.as_str()),
    }
}

/// `template` with every `{name}` replaced; used by [`t!`].
pub fn fill(template: &str, args: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    for part in parts(template) {
        match part {
            Part::Text(t) => out.push_str(&t),
            Part::Arg(name) => match args.iter().find(|(n, _)| *n == name) {
                Some((_, value)) => out.push_str(value),
                None => {
                    debug_assert!(false, "no value for {{{name}}} in {template:?}");
                    out.push_str(&name);
                }
            },
        }
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Arg(String),
}

/// Splits a template at its `{name}`s; `{{` and `}}` are plain braces.
fn parts(template: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = template.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '{' | '}' if rest.peek() == Some(&c) => {
                rest.next();
                plain.push(c);
            }
            '{' => {
                if !plain.is_empty() {
                    out.push(Part::Text(std::mem::take(&mut plain)));
                }
                out.push(Part::Arg(rest.by_ref().take_while(|c| *c != '}').collect()));
            }
            c => plain.push(c),
        }
    }
    if !plain.is_empty() {
        out.push(Part::Text(plain));
    }
    out
}

/// The values of a template's arguments in `text`, if `text` was made from it.
fn values(template: &str, text: &str) -> Option<Vec<(String, String)>> {
    let parts = parts(template);
    let mut found = Vec::new();
    let mut rest = text;
    let mut open: Option<String> = None;
    for part in &parts {
        match part {
            Part::Arg(name) => open = Some(name.clone()),
            Part::Text(t) => {
                // The last piece belongs to the end of the text.
                let at = match (&open, std::ptr::eq(part, parts.last()?)) {
                    (None, _) => rest.starts_with(t.as_str()).then_some(0)?,
                    (Some(_), true) => rest.ends_with(t.as_str()).then(|| rest.len() - t.len())?,
                    (Some(_), false) => rest.find(t.as_str())?,
                };
                if let Some(name) = open.take() {
                    found.push((name, rest[..at].to_string()));
                }
                rest = &rest[at + t.len()..];
            }
        }
    }
    match open {
        Some(name) => found.push((name, rest.to_string())),
        None if !rest.is_empty() => return None,
        None => {}
    }
    Some(found)
}

/// A text another player's launcher or mod sent in English, in the language
/// here. Arguments that are texts themselves are translated too. Unknown
/// texts stay as they are.
pub fn received(text: &str) -> String {
    received_in(current(), text)
}

/// [`received`] in a given language.
pub fn received_in(language: Language, text: &str) -> String {
    if language == Language::English || text.is_empty() {
        return text.to_string();
    }
    if let Some(t) = german().get(text) {
        return t.clone();
    }
    let literal = |k: &str| parts(k).iter().map(|p| if let Part::Text(t) = p { t.trim().len() } else { 0 }).sum::<usize>();
    // The template with the most text of its own fits best.
    let best = german()
        .iter()
        .filter(|(k, _)| k.contains('{') && literal(k) >= 4)
        .filter_map(|(k, t)| values(k, text).map(|v| (literal(k), k, t, v)))
        .max_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    match best {
        Some((_, _, t, values)) => {
            let values: Vec<(String, String)> = values.into_iter().map(|(n, v)| (n, received_in(language, &v))).collect();
            let values: Vec<(&str, String)> = values.iter().map(|(n, v)| (n.as_str(), v.clone())).collect();
            fill(t, &values)
        }
        // A list of names and texts: "The host, Anna".
        None => text.split(", ").map(|p| german().get(p).map_or(p, |t| t.as_str())).collect::<Vec<_>>().join(", "),
    }
}

/// The text in the player's language: `t!("{name} has {count} mods.", name, count = list.len())`.
/// The text must be a literal with an entry in `de/*.json`; every argument is
/// named (no `{0}`, no capture from the scope, no format options like `{x:.1}`).
#[macro_export]
macro_rules! t {
    ($text:literal $(,)?) => { $crate::fill($crate::text($text), &[]) };
    ($text:literal, $($args:tt)+) => { $crate::__args!([$text] [] $($args)+ ,) };
}

/// [`t!`] for a text without arguments, as a `&'static str`.
#[macro_export]
macro_rules! ts {
    ($text:literal) => { $crate::text($text) };
}

/// Like [`t!`], but always English: for texts another player's launcher shows
/// with [`received`]. They need an entry in `de/*.json` as well.
#[macro_export]
macro_rules! wire {
    ($text:literal $(,)?) => { $crate::fill($text, &[]) };
    ($text:literal, $($args:tt)+) => { $crate::__args!([$text wire] [] $($args)+ ,) };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __args {
    ($t:tt [$($done:tt)*] $name:ident = $value:expr, $($rest:tt)*) => { $crate::__args!($t [$($done)* ($name, $value)] $($rest)*) };
    ($t:tt [$($done:tt)*] $name:ident, $($rest:tt)*) => { $crate::__args!($t [$($done)* ($name, $name)] $($rest)*) };
    ($t:tt $done:tt ,) => { $crate::__args!($t $done) };
    ([$text:literal] [$(($name:ident, $value:expr))*]) => {
        $crate::fill($crate::text($text), &[$((stringify!($name), ($value).to_string())),*])
    };
    ([$text:literal wire] [$(($name:ident, $value:expr))*]) => {
        $crate::fill($text, &[$((stringify!($name), ($value).to_string())),*])
    };
}

#[cfg(test)]
mod tests;
