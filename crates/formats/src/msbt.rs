//! Message files (`.msbt`): the game's text in one language, each message under a label such as
//! `GalaxyName_MokumokuValleyGalaxy`. Only the plain text is kept; the control codes the game
//! uses for colours, pauses and pictures are dropped.

use super::be;

/// The messages of one file, as (label, text) in the file's order.
pub fn decode(d: &[u8]) -> Option<Vec<(String, String)>> {
    parse(d, read_text)
}

/// The messages of one file with their text as it is stored: UTF-16 units, control codes and
/// all, up to the terminator (not with it). A text whose codes cannot be held as whole units (a
/// code with an odd number of bytes of parameters) is left out.
pub fn decode_units(d: &[u8]) -> Option<Vec<(String, Vec<u16>)>> {
    let all = parse(d, |start, stop, u16_at| Some(read_units(start, stop, u16_at)))?;
    Some(all.into_iter().filter_map(|(label, units)| Some((label, units?))).collect())
}

/// The labels and texts of a message file, each text read by `text` from its first byte to the
/// next text's.
fn parse<T: Clone>(d: &[u8], text: impl Fn(usize, usize, &dyn Fn(usize) -> Option<u16>) -> Option<T>) -> Option<Vec<(String, T)>> {
    if d.get(..8)? != b"MsgStdBn" {
        return None;
    }
    let big = match d.get(8..10)? {
        [0xFE, 0xFF] => true,
        [0xFF, 0xFE] => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u16> {
        let b = d.get(o..o.checked_add(2)?)?;
        Some(if big {
            u16::from_be_bytes([b[0], b[1]])
        } else {
            u16::from_le_bytes([b[0], b[1]])
        })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let b = d.get(o..o.checked_add(4)?)?;
        Some(if big {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    let sections = u16_at(0x0E)?;
    let mut labels: Vec<(u32, String)> = Vec::new();
    let mut texts: Vec<T> = Vec::new();
    let mut at = 0x20usize;
    for _ in 0..sections.min(64) {
        let magic = d.get(at..at + 4)?;
        let size = u32_at(at + 4)? as usize;
        let body = at + 16;
        let end = body.checked_add(size)?;
        if end > d.len() {
            return None;
        }
        match magic {
            b"LBL1" => {
                let slots = u32_at(body)? as usize;
                for slot in 0..slots.min(4096) {
                    let count = u32_at(body + 4 + slot * 8)? as usize;
                    let mut o = body + u32_at(body + 8 + slot * 8)? as usize;
                    for _ in 0..count.min(4096) {
                        let len = be::u8(d, o)? as usize;
                        let name = String::from_utf8_lossy(d.get(o + 1..o + 1 + len)?).into_owned();
                        let index = u32_at(o + 1 + len)?;
                        labels.push((index, name));
                        o += 5 + len;
                    }
                }
            }
            b"TXT2" => {
                let count = u32_at(body)? as usize;
                let offsets: Vec<usize> = (0..count.min(65_536))
                    .map(|i| u32_at(body + 4 + i * 4).map(|o| body + o as usize))
                    .collect::<Option<_>>()?;
                for (i, &start) in offsets.iter().enumerate() {
                    let stop = offsets.get(i + 1).copied().unwrap_or(end).min(end);
                    texts.push(text(start, stop, &u16_at)?);
                }
            }
            _ => {}
        }
        at = (end + 15) & !15;
    }
    let mut out: Vec<(String, T)> = labels
        .into_iter()
        .filter_map(|(index, label)| Some((index, label, texts.get(index as usize)?.clone())))
        .map(|(index, label, text)| (index, (label, text)))
        .collect::<std::collections::BTreeMap<_, _>>()
        .into_values()
        .collect();
    out.shrink_to_fit();
    Some(out)
}

/// UTF-16 text up to its terminator, without control codes.
fn read_text(start: usize, stop: usize, u16_at: &dyn Fn(usize) -> Option<u16>) -> Option<String> {
    let mut units = Vec::new();
    let mut o = start;
    while o + 1 < stop {
        let unit = u16_at(o)?;
        match unit {
            0 => break,
            // A control code: group, type, then that many bytes of parameters.
            0x0E => {
                let len = u16_at(o + 6)? as usize;
                o += 8 + len;
                continue;
            }
            // The end of a control region.
            0x0F => {
                o += 6;
                continue;
            }
            _ => units.push(unit),
        }
        o += 2;
    }
    Some(String::from_utf16_lossy(&units))
}

/// UTF-16 units up to the terminator, control codes kept whole; None for a code whose
/// parameters are an odd number of bytes.
fn read_units(start: usize, stop: usize, u16_at: &dyn Fn(usize) -> Option<u16>) -> Option<Vec<u16>> {
    let mut units = Vec::new();
    let mut o = start;
    while o + 1 < stop {
        let unit = u16_at(o)?;
        let count = match unit {
            0 => break,
            0x0E => {
                let len = u16_at(o + 6)? as usize;
                if len % 2 != 0 {
                    return None;
                }
                4 + len / 2
            }
            0x0F => 3,
            _ => 1,
        };
        for i in 0..count {
            units.push(u16_at(o + i * 2)?);
        }
        o += count * 2;
    }
    Some(units)
}

/// The text under `label`.
pub fn find<'a>(messages: &'a [(String, String)], label: &str) -> Option<&'a str> {
    messages
        .iter()
        .find(|(l, _)| l == label)
        .map(|(_, t)| t.as_str())
}

#[cfg(any(test, feature = "test-support"))]
pub mod tests {
    #[cfg(test)]
    use super::*;

    /// A big-endian UTF-16 message file. A `\u{E}` in a text stands for one colour code.
    pub fn build(messages: &[(&str, &str)]) -> Vec<u8> {
        let units: Vec<(&str, Vec<u16>)> = messages
            .iter()
            .map(|&(label, text)| {
                let mut units = Vec::new();
                for unit in text.encode_utf16() {
                    if unit == 0x0E {
                        // Colour code: group 0, type 3, two bytes of parameters.
                        units.extend_from_slice(&[0x0E, 0, 3, 2, 0x0001]);
                    } else {
                        units.push(unit);
                    }
                }
                (label, units)
            })
            .collect();
        build_units(&units)
    }

    /// A big-endian UTF-16 message file of texts given as units, control codes and all.
    pub fn build_units(messages: &[(&str, Vec<u16>)]) -> Vec<u8> {
        let section = |magic: &[u8; 4], body: Vec<u8>| -> Vec<u8> {
            let mut out = magic.to_vec();
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(&[0; 8]);
            out.extend_from_slice(&body);
            while out.len() % 16 != 0 {
                out.push(0xAB);
            }
            out
        };
        // Labels: one hash slot holding every label.
        let mut lbl = 1u32.to_be_bytes().to_vec();
        lbl.extend_from_slice(&(messages.len() as u32).to_be_bytes());
        lbl.extend_from_slice(&12u32.to_be_bytes());
        for (i, (label, _)) in messages.iter().enumerate() {
            lbl.push(label.len() as u8);
            lbl.extend_from_slice(label.as_bytes());
            lbl.extend_from_slice(&(i as u32).to_be_bytes());
        }
        let mut strings: Vec<Vec<u8>> = Vec::new();
        for (_, units) in messages {
            let mut s = Vec::new();
            for unit in units {
                s.extend_from_slice(&unit.to_be_bytes());
            }
            s.extend_from_slice(&[0, 0]);
            strings.push(s);
        }
        let mut txt = (messages.len() as u32).to_be_bytes().to_vec();
        let mut offset = 4 + 4 * messages.len();
        for s in &strings {
            txt.extend_from_slice(&(offset as u32).to_be_bytes());
            offset += s.len();
        }
        for s in strings {
            txt.extend_from_slice(&s);
        }
        let mut out = b"MsgStdBn".to_vec();
        out.extend_from_slice(&[0xFE, 0xFF, 0, 0, 1, 3]);
        out.extend_from_slice(&2u16.to_be_bytes());
        out.resize(0x20, 0);
        out.extend_from_slice(&section(b"LBL1", lbl));
        out.extend_from_slice(&section(b"ATR1", vec![0; 8]));
        out.extend_from_slice(&section(b"TXT2", txt));
        // The section count covers the three written.
        out[0x0E..0x10].copy_from_slice(&3u16.to_be_bytes());
        out
    }

    #[test]
    fn labels_and_text_read_back_without_codes() {
        let bytes = build(&[
            ("GalaxyName_MokumokuValleyGalaxy", "Fluffy Bluff Galaxy"),
            ("GalaxyName_WorldMap02Galaxy", "World 2"),
            ("Coloured", "To \u{E}Starship Mario"),
        ]);
        let messages = decode(&bytes).unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(
            find(&messages, "GalaxyName_MokumokuValleyGalaxy"),
            Some("Fluffy Bluff Galaxy")
        );
        assert_eq!(find(&messages, "GalaxyName_WorldMap02Galaxy"), Some("World 2"));
        assert_eq!(find(&messages, "Coloured"), Some("To Starship Mario"));
        assert_eq!(find(&messages, "Missing"), None);
    }

    #[test]
    fn texts_read_as_units_keep_their_codes_whole() {
        // A picture code whose parameter is 0, a colour code, and the end of a region.
        let picture = [0x0E, 3, 0, 2, 0];
        let mut text: Vec<u16> = "Go ".encode_utf16().collect();
        text.extend_from_slice(&picture);
        text.extend_from_slice(&[0x0E, 0, 3, 2, 0xFFFF, 0x0F, 0, 3]);
        text.extend("now!".encode_utf16());
        let bytes = build_units(&[("First", text.clone()), ("Second", "Plain".encode_utf16().collect())]);
        let units = decode_units(&bytes).unwrap();
        assert_eq!(units, vec![("First".to_string(), text), ("Second".to_string(), "Plain".encode_utf16().collect())]);
        // The plain text of the same file has no codes.
        assert_eq!(find(&decode(&bytes).unwrap(), "First"), Some("Go now!"));
        // A code with an odd number of bytes of parameters cannot be held as units: that text
        // alone is left out.
        let odd = build_units(&[("Odd", vec![0x41, 0x0E, 0, 3, 1, 0x4200]), ("Even", vec![0x41])]);
        assert_eq!(decode_units(&odd).unwrap(), vec![("Even".to_string(), vec![0x41])]);
    }

    #[test]
    fn furigana_are_codes_and_never_part_of_the_text() {
        // Japanese: the furigana code (the bytes of the kanji, of the reading, the reading), then
        // the kanji it goes over, in the middle of a name.
        let mut text: Vec<u16> = Vec::new();
        text.extend_from_slice(&[0x0E, 0, 0, 10, 4, 6, 0x3075, 0x308f, 0x3075]);
        text.extend("左右".encode_utf16());
        text.extend("の星".encode_utf16());
        let bytes = build_units(&[("Name", text)]);
        assert_eq!(find(&decode(&bytes).unwrap(), "Name"), Some("左右の星"));
    }

    #[test]
    fn other_files_are_refused() {
        assert!(decode(b"MsgStdBn").is_none());
        assert!(decode(b"RARC and more bytes than that").is_none());
        let mut bytes = build(&[("A", "b")]);
        bytes.truncate(0x40);
        assert!(decode(&bytes).is_none());
    }
}
