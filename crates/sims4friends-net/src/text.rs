//! Cleaning text that arrived from another machine before it is shown,
//! logged or passed on. Peers (some of them not even authenticated yet) choose
//! these strings freely, so they must not be able to forge console lines,
//! send terminal escape sequences or flood the screen.
//!
//! Only *parsed* values are cleaned. The raw frame payloads stay untouched,
//! because the handshake MAC covers their exact bytes.

use sims4friends_lang::{fill, received_in, text_in, Language};
use sims4friends_proto::{is_pack_code, normalize_pack, Identity, Lobby, LobbyReport, LobbyStart, ModState, RejectCode, SaveRef, MAX_CLIENTS};

/// Longest player name, in characters.
pub const MAX_NAME_CHARS: usize = 24;
/// Longest free text (reject reasons, notices, status details), in characters.
pub const MAX_TEXT_CHARS: usize = 300;
/// Longest version / hash / platform field, in characters.
const MAX_FIELD_CHARS: usize = 80;
/// Entries of a received pack list that are looked at. Only 400 pack codes
/// can exist (`EP`/`GP`/`SP`/`FP` with two digits), so after removing
/// duplicates a cleaned list is never longer than that anyway.
const MAX_PACK_ENTRIES: usize = 1000;

/// Characters that are dropped: control characters (line breaks, escape, ...)
/// and the invisible formatting characters that can reorder or hide text.
pub(crate) fn is_unprintable(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}'
            | '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}')
}

/// One line of at most `max_chars` characters without control characters.
/// Line breaks and tabs become spaces; a cut is marked with `…`.
pub fn clean_text(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut last_space = true; // also trims leading blanks
    let mut cut = false;
    for c in text.chars() {
        let c = if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c };
        if is_unprintable(c) {
            continue;
        }
        if c == ' ' && last_space {
            continue;
        }
        if count >= max_chars {
            cut = true;
            break;
        }
        last_space = c == ' ';
        out.push(c);
        count += 1;
    }
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    if cut {
        out.push('…');
    }
    out
}

/// A player name as received from a peer: one short line. Never empty; the
/// fallback is English in every language because names travel on.
pub fn clean_name(name: &str) -> String {
    let mut cleaned = clean_text(name, MAX_NAME_CHARS);
    if cleaned.ends_with('…') && cleaned.chars().count() > MAX_NAME_CHARS {
        cleaned.pop();
    }
    if cleaned.is_empty() {
        "Unknown".to_string()
    } else {
        cleaned
    }
}

/// Cleans every text field of an identity received from a peer. Hashes and
/// versions of an honest peer contain nothing that is removed here, so
/// comparisons give the same result before and after.
pub fn clean_identity(id: &mut Identity) {
    id.name = clean_name(&id.name);
    for field in [
        &mut id.app_version,
        &mut id.app_sha256,
        &mut id.mod_sha256,
        &mut id.game_version,
        &mut id.game_build,
        &mut id.platform,
        &mut id.os,
    ] {
        if field.chars().count() > MAX_FIELD_CHARS || field.chars().any(|c| is_unprintable(c) || c == ' ') {
            let cleaned: String = field.chars().filter(|c| !is_unprintable(*c) && *c != ' ').take(MAX_FIELD_CHARS).collect();
            *field = cleaned;
        }
    }
}

/// A pack list as received from a peer: valid codes only (`EP01`, `GP03`,
/// ...), upper case, sorted, without duplicates. Anything else is dropped.
pub fn clean_packs(packs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = packs
        .iter()
        .take(MAX_PACK_ENTRIES)
        .filter(|c| c.len() <= 16)
        .map(|c| normalize_pack(c))
        .filter(|c| is_pack_code(c))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A SHA-256 in lower case hex, or empty if `sha256` is not one.
pub fn clean_sha256(sha256: &str) -> String {
    let s = sha256.trim();
    if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        s.to_ascii_lowercase()
    } else {
        String::new()
    }
}

/// Cleans a player's own lobby line (sent by a client, or set by the host).
pub fn clean_report(r: &mut LobbyReport) {
    r.detail = clean_text(&r.detail, MAX_TEXT_CHARS);
    r.packs = r.packs.as_deref().map(clean_packs);
    r.save_sha256 = clean_sha256(&r.save_sha256);
}

/// Cleans a save description received from the host. `slot` is only made
/// printable here; whoever turns it into a path must still validate it.
pub fn clean_save_ref(s: &mut SaveRef) {
    s.slot = clean_text(&s.slot, MAX_FIELD_CHARS);
    s.name = clean_text(&s.name, MAX_TEXT_CHARS);
    s.sha256 = clean_sha256(&s.sha256);
}

/// Cleans a whole lobby received from the host.
pub fn clean_lobby(l: &mut Lobby) {
    l.players.truncate(MAX_CLIENTS + 1);
    for p in l.players.iter_mut() {
        p.name = clean_name(&p.name);
        p.detail = clean_text(&p.detail, MAX_TEXT_CHARS);
        p.packs = p.packs.as_deref().map(clean_packs);
        p.save_sha256 = clean_sha256(&p.save_sha256);
    }
    if let Some(s) = l.save.as_mut() {
        clean_save_ref(s);
    }
    if let Some(plan) = l.packs.as_mut() {
        plan.enabled = clean_packs(&plan.enabled);
    }
}

/// Cleans a start message received from the host.
pub fn clean_start(s: &mut LobbyStart) {
    if let Some(save) = s.save.as_mut() {
        clean_save_ref(save);
    }
    if let Some(plan) = s.packs.as_mut() {
        plan.enabled = clean_packs(&plan.enabled);
    }
}

/// A reject message (sent in English) in the player's language. The list of
/// version differences is translated part by part, as the host joined it.
pub(crate) fn translate_reject(code: RejectCode, message: &str) -> String {
    translate_reject_in(sims4friends_lang::current(), code, message)
}

fn translate_reject_in(language: Language, code: RejectCode, message: &str) -> String {
    if code == RejectCode::Mismatch {
        // The English wire text of the host's `describe_mismatch`.
        if let Some(list) = message.strip_prefix("Versions do not match yet: ").and_then(|m| m.strip_suffix('.')) {
            let parts: Vec<String> = list.split("; ").map(|p| received_in(language, p)).collect();
            return fill(text_in(language, "Versions do not match yet: {list}."), &[("list", parts.join("; "))]);
        }
    }
    received_in(language, message)
}

/// Cleans what the mod reports about the running game.
pub fn clean_mod_state(s: &mut ModState) {
    s.slot_name = clean_text(&s.slot_name, MAX_TEXT_CHARS);
    s.packs = s.packs.as_deref().map(clean_packs);
    s.failed_mods.truncate(100);
    s.failed_mods.iter_mut().for_each(|m| *m = clean_text(m, MAX_FIELD_CHARS));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_differences_is_translated_part_by_part() {
        let message = "Versions do not match yet: Sims4Friends version 0.2 (you) / 0.3 (host); the installed Sims4Friends mod differs.";
        let german = translate_reject_in(Language::German, RejectCode::Mismatch, message);
        assert!(german.contains("(du)") && german.contains("Mod") && !german.contains("differs") && !german.contains("match"), "{german}");
        assert_eq!(translate_reject_in(Language::English, RejectCode::Mismatch, message), message);
    }
}
