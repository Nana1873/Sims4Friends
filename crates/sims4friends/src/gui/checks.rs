//! The findings of the diagnosis as the window shows them.

use super::theme::{Note, BAD, GOOD, MUTED, WARN};
use crate::doctor_cmd::is_trivially_safe;
use eframe::egui::Color32;
use sims4friends_lang::{t, ts};
use sims4friends_doctor::{Finding, Fix, Severity};

pub struct Check {
    pub name: String,
    pub color: Color32,
    pub state: &'static str,
    pub detail: String,
}

fn find<'a>(findings: &'a [Finding], prefixes: &[&str]) -> Option<&'a Finding> {
    findings.iter().filter(|f| f.severity > Severity::Info).find(|f| prefixes.iter().any(|p| f.id.starts_with(p)))
}

/// A few words for the findings that have a row of their own.
fn short(f: &Finding) -> String {
    match f.id {
        "sims4friends_mod.missing" => ts!("not installed yet"),
        "sims4friends_mod.outdated" => ts!("another version is installed"),
        "options.script_mods_disabled" => ts!("script mods are switched off in the game"),
        "options.mods_disabled" => ts!("mods are switched off in the game"),
        "conflict.multiplayer_mod" => ts!("is moved aside, not deleted"),
        "firewall.rule_missing" => ts!("rule missing, Windows will ask"),
        "firewall.rule_other_program" => ts!("rule is for an old place, Windows will ask"),
        _ => &f.text,
    }
    .to_string()
}

/// One line per thing that has to be right.
pub fn rows(version: &str, platform: &str, findings: &[Finding]) -> Vec<Check> {
    let table: [(&str, &[&str], String); 5] = [
        (ts!("The Sims 4"), &["game.version", "steam."], format!("{version}, {platform}")),
        (ts!("Sims4Friends mod"), &["sims4friends_mod."], t!("{version} installed", version = env!("CARGO_PKG_VERSION"))),
        (ts!("Mods allowed"), &["options.", "mods."], t!("switched on in the game")),
        (ts!("Other multiplayer mod"), &["conflict."], t!("none active")),
        (ts!("Firewall"), &["firewall."], t!("rule in place")),
    ];
    let mut out: Vec<Check> = table
        .iter()
        .map(|(name, ids, good)| match find(findings, ids) {
            Some(f) => Check { name: name.to_string(), color: BAD, state: ts!("Problem"), detail: short(f) },
            None => Check { name: name.to_string(), color: GOOD, state: ts!("all right"), detail: good.clone() },
        })
        .collect();
    if findings.iter().any(|f| f.id == "game.running") {
        out.push(Check {
            name: t!("Game is running"),
            color: WARN,
            state: ts!("Note"),
            detail: t!("Changes take effect after a restart"),
        });
    }
    out
}

/// What "Fix all" does. Never an update of the game: that has its own
/// question when it is needed.
pub fn fixable(findings: &[Finding]) -> Vec<Fix> {
    let mut out: Vec<Fix> = Vec::new();
    for f in findings.iter().filter(|f| f.severity > Severity::Info) {
        if let Some(fix) = f.fix.as_ref().filter(|x| **x != Fix::UpdateGame) {
            if !out.contains(fix) {
                out.push(fix.clone());
            }
        }
    }
    out
}

/// What the player has to have fixed before playing. The rest of what can be
/// fixed is set right at the start without a question.
pub fn to_fix(findings: &[Finding], hosting: bool) -> Vec<Note> {
    let mut out = Vec::new();
    if find(findings, &["conflict."]).is_some() {
        out.push(Note::warn(ts!("Other multiplayer mod active"), ts!("Two at once get in each other's way. It is moved aside, not deleted.")));
    }
    if hosting && find(findings, &["firewall."]).is_some() {
        out.push(Note::warn(ts!("Firewall rule missing"), ts!("Without it the others may not find or reach you. Windows will ask.")));
    }
    out
}

/// The dots in the footer of the start view.
pub fn readiness(findings: Option<&[Finding]>, hosting: bool) -> Vec<(Color32, &'static str)> {
    let Some(findings) = findings else { return vec![(MUTED, ts!("Checking the installation"))] };
    let mut out = Vec::new();
    out.push(match find(findings, &["game.version", "steam."]) {
        Some(f) if f.id.starts_with("steam.") => (WARN, ts!("Update pending in Steam")),
        Some(_) => (BAD, ts!("Game version unknown")),
        None => (GOOD, ts!("Game found")),
    });
    let own = find(findings, &["sims4friends_mod.", "options.", "mods."]);
    out.push(match own {
        None => (GOOD, ts!("Mod installed")),
        Some(f) if f.fix.as_ref().is_some_and(is_trivially_safe) => (MUTED, ts!("Mod is set up at the start")),
        Some(_) => (WARN, ts!("Mods not ready")),
    });
    if find(findings, &["conflict."]).is_some() {
        out.push((WARN, ts!("Other multiplayer mod active")));
    }
    if hosting {
        out.push(match find(findings, &["firewall."]) {
            None => (GOOD, ts!("Firewall open")),
            Some(_) => (WARN, ts!("Firewall rule missing")),
        });
    }
    out
}
