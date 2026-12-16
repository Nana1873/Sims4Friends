//! Byte-exact reading and editing of the game's `Options.ini`.
//!
//! The file is edited line by line on raw bytes so unrelated lines, their
//! order, spacing and line endings stay exactly as the game wrote them.

/// Key that must be `1` for script mods to load.
pub const KEY_SCRIPT_MODS: &str = "scriptmodsenabled";
/// Key that must be `0` for any mod to load.
pub const KEY_MODS_DISABLED: &str = "modsdisabled";

fn trim(b: &[u8]) -> &[u8] {
    let start = b.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(b.len());
    let end = b.iter().rposition(|c| !c.is_ascii_whitespace()).map(|p| p + 1).unwrap_or(start);
    &b[start..end]
}

/// Splits into lines that keep their terminator.
fn lines(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &c) in data.iter().enumerate() {
        if c == b'\n' {
            out.push(&data[start..=i]);
            start = i + 1;
        }
    }
    if start < data.len() {
        out.push(&data[start..]);
    }
    out
}

/// Splits a line into (content, terminator).
fn split_eol(line: &[u8]) -> (&[u8], &[u8]) {
    let mut end = line.len();
    while end > 0 && (line[end - 1] == b'\n' || line[end - 1] == b'\r') {
        end -= 1;
    }
    (&line[..end], &line[end..])
}

/// If `content` is `key = value` for the wanted key, returns the index right after `=`.
fn key_match(content: &[u8], key: &str) -> Option<usize> {
    let eq = content.iter().position(|&c| c == b'=')?;
    let k = trim(&content[..eq]);
    if k.eq_ignore_ascii_case(key.as_bytes()) {
        Some(eq + 1)
    } else {
        None
    }
}

/// The value of `key` (first occurrence), trimmed.
pub fn get(data: &[u8], key: &str) -> Option<String> {
    for line in lines(data) {
        let (content, _) = split_eol(line);
        if let Some(after) = key_match(content, key) {
            return Some(String::from_utf8_lossy(trim(&content[after..])).into_owned());
        }
    }
    None
}

/// The line terminator used by the file (CRLF if any line uses it, else LF).
fn dominant_eol(data: &[u8]) -> &'static [u8] {
    if data.windows(2).any(|w| w == b"\r\n") || data.is_empty() {
        b"\r\n"
    } else {
        b"\n"
    }
}

/// Returns the file with `key` set to `value`. Every other byte is preserved.
/// A missing key is inserted right after the `[options]` header (or appended).
pub fn set(data: &[u8], key: &str, value: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + key.len() + value.len() + 8);
    let mut replaced = false;
    let all = lines(data);
    for line in &all {
        let (content, eol) = split_eol(line);
        match key_match(content, key) {
            Some(after) if !replaced => {
                let rest = &content[after..];
                let ws = rest.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(rest.len());
                out.extend_from_slice(&content[..after]);
                if ws == rest.len() && rest.is_empty() {
                    out.push(b' ');
                } else {
                    out.extend_from_slice(&rest[..ws]);
                }
                out.extend_from_slice(value.as_bytes());
                out.extend_from_slice(eol);
                replaced = true;
            }
            _ => out.extend_from_slice(line),
        }
    }
    if replaced {
        return out;
    }

    // Key not present: insert after the [options] header, else append.
    let eol = dominant_eol(data);
    let new_line: Vec<u8> = [key.as_bytes(), b" = ", value.as_bytes(), eol].concat();
    let header = all.iter().position(|l| trim(split_eol(l).0).eq_ignore_ascii_case(b"[options]"));
    let mut out = Vec::with_capacity(data.len() + new_line.len() + 16);
    match header {
        Some(idx) => {
            for (i, line) in all.iter().enumerate() {
                out.extend_from_slice(line);
                if i == idx {
                    if split_eol(line).1.is_empty() {
                        out.extend_from_slice(eol);
                    }
                    out.extend_from_slice(&new_line);
                }
            }
        }
        None => {
            out.extend_from_slice(data);
            if !data.is_empty() && !data.ends_with(b"\n") {
                out.extend_from_slice(eol);
            }
            out.extend_from_slice(b"[options]");
            out.extend_from_slice(eol);
            out.extend_from_slice(&new_line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: &[u8] = b"[options]\r\nedgescrolling = 1\r\n\r\nscriptmodsenabled = 0\r\nmodsdisabled = 1\r\nlanguage = de-DE\r\nname = M\xfcller\r\n";

    #[test]
    fn get_reads_values_case_insensitively() {
        assert_eq!(get(REAL, "scriptmodsenabled").as_deref(), Some("0"));
        assert_eq!(get(REAL, "ModsDisabled").as_deref(), Some("1"));
        assert_eq!(get(REAL, "missing"), None);
        assert_eq!(get(b"a=5\nb =  x y \n", "b").as_deref(), Some("x y"));
    }

    #[test]
    fn set_preserves_everything_else_crlf() {
        let out = set(REAL, KEY_SCRIPT_MODS, "1");
        let out = set(&out, KEY_MODS_DISABLED, "0");
        let expect: &[u8] = b"[options]\r\nedgescrolling = 1\r\n\r\nscriptmodsenabled = 1\r\nmodsdisabled = 0\r\nlanguage = de-DE\r\nname = M\xfcller\r\n";
        assert_eq!(out, expect);
        // setting the same value is a no-op
        assert_eq!(set(&out, KEY_SCRIPT_MODS, "1"), expect);
    }

    #[test]
    fn set_preserves_lf_and_missing_final_newline() {
        let data = b"[options]\na=1\nscriptmodsenabled=0";
        assert_eq!(set(data, KEY_SCRIPT_MODS, "1"), b"[options]\na=1\nscriptmodsenabled=1");
        let mixed = b"[options]\r\na = 1\nscriptmodsenabled =0\r\nb = 2\n";
        assert_eq!(set(mixed, KEY_SCRIPT_MODS, "1"), b"[options]\r\na = 1\nscriptmodsenabled =1\r\nb = 2\n".to_vec());
    }

    #[test]
    fn set_inserts_missing_key_after_header() {
        let data = b"[options]\r\na = 1\r\n";
        assert_eq!(set(data, KEY_SCRIPT_MODS, "1"), b"[options]\r\nscriptmodsenabled = 1\r\na = 1\r\n".to_vec());
        let lf = b"; comment\n[Options]\na = 1\n";
        assert_eq!(set(lf, KEY_SCRIPT_MODS, "1"), b"; comment\n[Options]\nscriptmodsenabled = 1\na = 1\n".to_vec());
        let none = b"a = 1";
        assert_eq!(set(none, KEY_SCRIPT_MODS, "1"), b"a = 1\n[options]\nscriptmodsenabled = 1\n".to_vec());
        assert_eq!(set(b"", KEY_SCRIPT_MODS, "1"), b"[options]\r\nscriptmodsenabled = 1\r\n".to_vec());
    }

    #[test]
    fn set_handles_empty_value() {
        assert_eq!(set(b"k =\r\n", "k", "1"), b"k = 1\r\n".to_vec());
        assert_eq!(set(b"k = \r\n", "k", "1"), b"k = 1\r\n".to_vec());
    }
}
