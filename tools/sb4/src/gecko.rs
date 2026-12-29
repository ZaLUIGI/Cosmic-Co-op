//! Convert one set of unconditional Gecko data writes to a region-specific
//! Riivolution mod. See https://wiigeckocodes.github.io/codetypedocumentation.html
//! No executable hooks, pointer or conditional instructions are interpreted.
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::Path;

const LIMIT: usize = 256 * 1024;
const MAX_WRITES: usize = 4096;
const MEM1: u32 = 0x0180_0000;

fn records(text: &str) -> Result<Vec<(usize, u32, u32)>, String> {
    let mut out = Vec::new();
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('*') || line.starts_with("//") {
            continue;
        }
        let number = |s: &str| (s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(s, 16).ok()).flatten();
        let mut fields = line.split_whitespace();
        match (fields.next().and_then(number), fields.next().and_then(number), fields.next()) {
            (Some(a), Some(b), None) => out.push((i + 1, a, b)),
            _ => return Err(format!("line {}: expected two groups of eight hexadecimal digits", i + 1)),
        }
    }
    Ok(out)
}

fn convert(text: &str, game: &str) -> Result<String, String> {
    if !matches!(game, "SB4E01" | "SB4P01" | "SB4J01" | "SB4W01") {
        return Err("specify the exact target version (SB4E01, SB4P01, SB4J01 or SB4W01)".into());
    }
    let mut rows = records(text)?.into_iter();
    let mut patches = String::new();
    let (mut total, mut count) = (0, 0);
    while let Some((line, first, value)) = rows.next() {
        let op = first >> 24 & 0xfe;
        let offset = first & 0x01ff_ffff;
        let copies = (value >> 16) as usize + 1;
        let len = match op {
            0 if value & 0xff00 == 0 => copies,
            2 => copies * 2,
            4 => 4,
            6 => value as usize,
            _ => return Err(format!("line {line}: unsupported Gecko command. Only direct data writes can be converted.")),
        };
        count += 1;
        if len == 0 || len > LIMIT - total || count > MAX_WRITES || offset + len as u32 > MEM1 {
            return Err(format!("line {line}: empty write, too much data or address outside MEM1"));
        }
        total += len;
        write!(patches, "    <memory offset=\"0x{:08X}\" value=\"", 0x8000_0000 | offset).unwrap();
        if op == 6 {
            for n in (0..len).step_by(8) {
                let (_, a, b) = rows.next().ok_or_else(|| format!("line {line}: truncated byte block"))?;
                let bytes = ((u64::from(a) << 32) | u64::from(b)).to_be_bytes();
                for byte in &bytes[..(len - n).min(8)] {
                    write!(patches, "{byte:02X}").unwrap();
                }
            }
        } else {
            let bytes = match op {
                0 => format!("{:02X}", value as u8).repeat(copies),
                2 => format!("{:04X}", value as u16).repeat(copies),
                _ => format!("{value:08X}"),
            };
            patches.push_str(&bytes);
        }
        patches.push_str("\"/>\n");
    }
    if count == 0 {
        return Err("no data writes found".into());
    }
    let region = &game[3..4];
    Ok(format!(r#"<wiidisc version="1">
  <id game="SB4"><region type="{region}"/></id>
  <options><section name="Gecko"><option name="Data"><choice name="Apply"><patch id="data"/></choice></option></section></options>
  <patch id="data">
{patches}  </patch>
</wiidisc>
"#))
}

pub fn command(args: &[String]) -> super::AnyResult<()> {
    let [game, source, target] = args else { return Err("usage: sb4 gecko <game ID> <codes.txt> <new mod directory>".into()) };
    let mut text = String::new();
    std::fs::File::open(source)?.take((LIMIT + 1) as u64).read_to_string(&mut text)?;
    if text.len() > LIMIT {
        return Err("input is larger than 256 KiB".into());
    }
    let xml = convert(&text, game)?;
    let root = Path::new(target);
    std::fs::create_dir(root)?;
    let dir = root.join("riivolution");
    let path = dir.join("data.xml");
    let result = std::fs::create_dir(&dir).and_then(|()| {
        let mut file = std::fs::File::create_new(&path)?;
        let result = file.write_all(xml.as_bytes()).and_then(|()| file.sync_all());
        if result.is_err() {
            drop(file);
            let _ = std::fs::remove_file(&path);
        }
        result
    });
    if let Err(e) = result {
        let _ = std::fs::remove_dir(&dir);
        let _ = std::fs::remove_dir(root);
        return Err(e.into());
    }
    println!("Created {} for {game}. Enable the mod in the launcher. These data writes run only at startup.", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gecko_writes_are_big_endian_bounded_and_region_specific() {
        let xml = convert("# one group\n00010000 000200AB\n02010004 0001CDEF\n05000008 12345678\n06010010 00000009\n11223344 55667788\n99000000 00000000", "SB4P01").unwrap();
        for value in ["ABABAB", "CDEFCDEF", "12345678", "112233445566778899"] {
            assert!(xml.contains(&format!("value=\"{value}\"")));
        }
        assert!(xml.contains("0x81000008") && xml.contains("region type=\"P\""));
    }

    #[test]
    fn gecko_rejects_incomplete_or_unsupported_sets_in_full() {
        for data in ["", "G0000000 00000000", "04001000 00000000\n20001000 00000000", "057fffff AABBCCDD",
                     "06001000 00000008", "06001000 FFFFFFFF", "00001000 0000FF00", "C2001000 00000001"] {
            assert!(convert(data, "SB4E01").is_err(), "{data}");
        }
        assert!(convert("04001000 12345678", "unknown").is_err());
    }
}
