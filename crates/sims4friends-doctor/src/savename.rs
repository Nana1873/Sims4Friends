//! The name the game shows for a save ("Multiplayer New 01"), read from the
//! save itself. Display only: anything unexpected simply means "no name".
//!
//! A save is a DBPF 2 container. One entry (type [`SAVE_DATA`]) holds the
//! save's protobuf, RefPack-compressed; field 2 of it describes the slot and
//! field 9 in there is the name. Saves also come from other players, so every
//! length is checked and nothing is decoded beyond the slot's description.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const SAVE_DATA: u32 = 0x0D;
const REFPACK: u16 = 0xFFFF;
const UNCOMPRESSED: u16 = 0;
const MAX_ENTRIES: u32 = 100_000;
/// Compressed data read at most, and bytes decoded at most. The description
/// of the slot comes first and is far smaller (about 400 KB).
const MAX_READ: u64 = 32 << 20;
const MAX_DECODED: usize = 32 << 20;
const MAX_CHARS: usize = 60;

/// The save's name in the game; `None` if it has none or cannot be read.
pub fn display_name(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let (data, compressed) = save_data(&mut file)?;
    let decode = |limit: usize| if compressed { refpack(&data, limit) } else { Some(data[..data.len().min(limit)].to_vec()) };
    // The first bytes tell how long the slot's description is.
    let (start, len) = find_field(&decode(64)?, 2)?;
    let end = start.checked_add(len).filter(|end| *end <= MAX_DECODED)?;
    let decoded = decode(end)?;
    let slot = decoded.get(start..end)?;
    let (start, len) = find_field(slot, 9)?;
    let text = std::str::from_utf8(slot.get(start..start.checked_add(len)?)?).ok()?;
    let name: String = text.chars().filter(|c| !c.is_control()).take(MAX_CHARS).collect();
    Some(name.trim().to_string()).filter(|n| !n.is_empty())
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The entry with the save's data, and whether it is compressed.
fn save_data(file: &mut File) -> Option<(Vec<u8>, bool)> {
    let mut head = [0u8; 96];
    file.read_exact(&mut head).ok()?;
    if &head[..4] != b"DBPF" || u32_at(&head, 4)? != 2 {
        return None;
    }
    let count = u32_at(&head, 36).filter(|n| *n <= MAX_ENTRIES)?;
    let index_at = match u64::from_le_bytes(head[64..72].try_into().ok()?) {
        0 => u64::from(u32_at(&head, 40)?),
        at => at,
    };
    let mut index = Vec::new();
    file.seek(SeekFrom::Start(index_at)).ok()?;
    file.by_ref().take(36 + u64::from(count) * 32).read_to_end(&mut index).ok()?;
    let mut words = (0..index.len() / 4).filter_map(|n| u32_at(&index, n * 4));
    // Fields with their bit set are the same for all entries and come first.
    let flags = words.next()?;
    let mut common = [None; 8];
    for (bit, field) in common.iter_mut().enumerate() {
        if flags >> bit & 1 == 1 {
            *field = Some(words.next()?);
        }
    }
    for _ in 0..count {
        let mut entry = [0u32; 8];
        for (field, common) in entry.iter_mut().zip(common) {
            *field = match common {
                Some(value) => value,
                None => words.next()?,
            };
        }
        let [kind, _, _, _, at, size, _, compression] = entry;
        if kind != SAVE_DATA {
            continue;
        }
        let compressed = match compression as u16 {
            REFPACK => true,
            UNCOMPRESSED => false,
            _ => return None,
        };
        let mut data = Vec::new();
        file.seek(SeekFrom::Start(u64::from(at))).ok()?;
        file.take(u64::from(size & 0x7FFF_FFFF).min(MAX_READ)).read_to_end(&mut data).ok()?;
        return Some((data, compressed));
    }
    None
}

/// Decodes RefPack data up to `limit` bytes (less if it ends before).
fn refpack(s: &[u8], limit: usize) -> Option<Vec<u8>> {
    if *s.get(1)? != 0xFB {
        return None;
    }
    let mut at = if s[0] & 0x80 != 0 { 6 } else { 5 };
    let mut out: Vec<u8> = Vec::with_capacity(limit.min(1 << 20));
    while out.len() < limit {
        let Some(&a) = s.get(at) else { break };
        let a = usize::from(a);
        let byte = |n: usize| s.get(at + n).map(|b| usize::from(*b));
        // (bytes of the command, literal bytes, bytes to repeat, how far back)
        let (command, literal, repeat, back) = match a {
            0x00..=0x7F => (2, a & 3, (a >> 2 & 7) + 3, ((a & 0x60) << 3) + byte(1)? + 1),
            0x80..=0xBF => (3, byte(1)? >> 6, (a & 0x3F) + 4, ((byte(1)? & 0x3F) << 8) + byte(2)? + 1),
            0xC0..=0xDF => {
                (4, a & 3, ((a & 0x0C) << 6) + byte(3)? + 5, ((a & 0x10) << 12) + (byte(1)? << 8) + byte(2)? + 1)
            }
            0xE0..=0xFB => (1, ((a & 0x1F) << 2) + 4, 0, 0),
            _ => (1, a & 3, 0, 0),
        };
        at += command;
        out.extend_from_slice(s.get(at..at + literal)?);
        at += literal;
        if repeat > 0 {
            let from = out.len().checked_sub(back)?;
            for n in from..from + repeat {
                out.push(out[n]);
            }
        }
        if a >= 0xFC {
            break;
        }
    }
    out.truncate(limit);
    Some(out)
}

fn varint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7F) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// Start and length of the first length-delimited field `wanted`. The field
/// itself may reach beyond `b`.
fn find_field(b: &[u8], wanted: u64) -> Option<(usize, usize)> {
    let mut at = 0;
    while at < b.len() {
        let tag = varint(b, &mut at)?;
        let skip = match tag & 7 {
            0 => {
                varint(b, &mut at)?;
                0
            }
            1 => 8,
            5 => 4,
            2 => {
                let len = usize::try_from(varint(b, &mut at)?).ok()?;
                if tag >> 3 == wanted {
                    return Some((at, len));
                }
                len
            }
            _ => return None,
        };
        at = at.checked_add(skip)?;
    }
    None
}

/// A save with nothing in it but `name`, for tests.
#[doc(hidden)]
pub fn sample(name: &str) -> Vec<u8> {
    let field = |n: u8, data: &[u8]| {
        let mut out = vec![n << 3 | 2, data.len() as u8 & 0x7F | 0x80, (data.len() >> 7) as u8];
        out.extend_from_slice(data);
        out
    };
    let slot = [vec![7 << 3, 1], field(8, &[7; 300]), field(9, name.as_bytes())].concat();
    let data = [vec![1 << 3, 5], field(2, &slot), field(3, b"rest")].concat();
    // RefPack with literals only.
    let mut packed = vec![0x10, 0xFB, 0, (data.len() >> 8) as u8, data.len() as u8];
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        packed.push(0xE0);
        packed.extend_from_slice(c);
    }
    packed.push(0xFC | chunks.remainder().len() as u8);
    packed.extend_from_slice(chunks.remainder());

    let mut out = vec![0u8; 96];
    out[..4].copy_from_slice(b"DBPF");
    out[4] = 2;
    out[36] = 2;
    let index_at = (96 + packed.len()) as u64;
    out[64..72].copy_from_slice(&index_at.to_le_bytes());
    out.extend_from_slice(&packed);
    // The second field (group) is common to both entries.
    let size = packed.len() as u32 | 0x8000_0000;
    for word in [2u32, 0, 6, 1, 1, 96, 4, 4, 0, SAVE_DATA, 1, 1, 96, size, data.len() as u32, 0x1_FFFF] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_of(data: &[u8]) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Slot_00000002.save");
        std::fs::write(&path, data).unwrap();
        display_name(&path)
    }

    #[test]
    fn reads_the_name() {
        assert_eq!(name_of(&sample("Family Brontë")).as_deref(), Some("Family Brontë"));
        assert_eq!(name_of(&sample(" a\nb ")).as_deref(), Some("ab"));
        assert_eq!(name_of(&sample("")), None);
        assert_eq!(name_of(&sample(&"x".repeat(200))).unwrap().len(), MAX_CHARS);
    }

    #[test]
    fn refpack_repeats() {
        // 1 literal, then 5 bytes from 1 back; then 2 literals and the end.
        let packed = [0x10, 0xFB, 0, 0, 8, 0x09, 0x00, b'a', 0xFE, b'b', b'c'];
        assert_eq!(refpack(&packed, 100).unwrap(), b"aaaaaabc");
        assert_eq!(refpack(&packed, 3).unwrap(), b"aaa");
        // Back beyond the start.
        assert_eq!(refpack(&[0x10, 0xFB, 0, 0, 8, 0x09, 0x05, b'a'], 100), None);
    }

    #[test]
    fn damaged_files_have_no_name() {
        let good = sample("Family");
        assert_eq!(name_of(b""), None);
        assert_eq!(name_of(b"not a save"), None);
        for cut in 0..good.len() {
            assert_eq!(name_of(&good[..cut]), None, "cut at {cut}");
        }
        // Whatever a byte is changed to: no panic, no endless loop.
        for at in 0..good.len() {
            for value in [0x00, 0x7F, 0x80, 0xFF] {
                let mut bad = good.clone();
                bad[at] = value;
                let _ = name_of(&bad);
            }
        }
    }

    /// `S4T_REAL_SAVE=<file> cargo test -p sims4friends-doctor real_save -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_save() {
        let path = std::env::var_os("S4T_REAL_SAVE").expect("S4T_REAL_SAVE");
        let start = std::time::Instant::now();
        println!("{:?} in {:?}", display_name(Path::new(&path)), start.elapsed());
    }
}
