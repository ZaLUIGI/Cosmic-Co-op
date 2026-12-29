//! Reading a tar stream, with no program of the system's: what the build's downloads come in
//! (`tools/sb4/src/archive.rs`), and the crates Cargo fetches ([`crate::mend`]).

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::PathBuf;

/// What a tar entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Hardlink,
    /// Devices, pipes and the like: never extracted.
    Other,
}

/// One entry of a tar stream, with its name as the archive gives it.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub mode: u32,
    /// Where a link points.
    pub link: String,
}

/// An error for an archive that cannot be read.
pub fn invalid(what: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.into())
}

/// A tar number: octal text, or (for a very large one) base 256 with the first bit set.
fn number(field: &[u8]) -> io::Result<u64> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        let mut value = u64::from(field[0] & 0x7f);
        for byte in &field[1..] {
            value = value.checked_mul(256).ok_or_else(|| invalid("a number in the archive is too large"))? + u64::from(*byte);
        }
        return Ok(value);
    }
    let text: String = field.iter().take_while(|b| **b != 0).map(|b| *b as char).collect();
    let text = text.trim();
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).map_err(|_| invalid("the archive has a number that is not one"))
}

/// A NUL-ended text field.
fn text(field: &[u8]) -> String {
    String::from_utf8_lossy(&field[..field.iter().position(|b| *b == 0).unwrap_or(field.len())]).into_owned()
}

/// Fills `block` from `reader`; false at the end of the stream before any byte of it.
fn read_block(reader: &mut impl Read, block: &mut [u8; 512]) -> io::Result<bool> {
    let mut filled = 0;
    while filled < block.len() {
        match reader.read(&mut block[filled..])? {
            0 if filled == 0 => return Ok(false),
            0 => return Err(invalid("the archive ends in the middle of an entry (a download that stopped short?)")),
            n => filled += n,
        }
    }
    Ok(true)
}

/// The records of a pax header, `"<length> <key>=<value>\n"` each.
fn pax_records(data: &[u8]) -> HashMap<String, String> {
    let mut records = HashMap::new();
    let mut rest = data;
    while let Some(space) = rest.iter().position(|b| *b == b' ') {
        let Some(length) = std::str::from_utf8(&rest[..space]).ok().and_then(|n| n.parse::<usize>().ok()) else { break };
        if length <= space + 1 || length > rest.len() {
            break;
        }
        let record = &rest[space + 1..length - 1];
        if let Some(equals) = record.iter().position(|b| *b == b'=') {
            records.insert(String::from_utf8_lossy(&record[..equals]).into_owned(), String::from_utf8_lossy(&record[equals + 1..]).into_owned());
        }
        rest = &rest[length..];
    }
    records
}

/// The data of a tar entry, limited to its size.
struct Body<'a, R> {
    inner: &'a mut R,
    left: u64,
}

impl<R: Read> Read for Body<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let cap = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        if cap == 0 {
            return Ok(0);
        }
        let n = self.inner.read(&mut buf[..cap])?;
        if n == 0 {
            return Err(invalid("the archive ends in the middle of a file (a download that stopped short?)"));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// The largest name or pax header that is taken in.
const MAX_HEADER: u64 = 1 << 20;

/// Calls `each` for every entry of the tar stream, with a reader of the entry's data (which need
/// not be read to its end). GNU long names and pax headers are understood.
pub fn walk<R: Read>(mut reader: R, mut each: impl FnMut(&Entry, &mut dyn Read) -> io::Result<()>) -> io::Result<()> {
    let (mut long_name, mut long_link): (Option<String>, Option<String>) = (None, None);
    let mut pax = HashMap::<String, String>::new();
    let mut block = [0u8; 512];
    loop {
        if !read_block(&mut reader, &mut block)? || block.iter().all(|b| *b == 0) {
            return Ok(());
        }
        let sum: u64 = block.iter().enumerate().map(|(i, b)| if (148..156).contains(&i) { 32 } else { u64::from(*b) }).sum();
        if sum != number(&block[148..156])? {
            return Err(invalid("this is not a tar archive, or it is damaged"));
        }
        let mut size = number(&block[124..136])?;
        let kind_byte = block[156];
        if matches!(kind_byte, b'L' | b'K' | b'x' | b'g') {
            if size > MAX_HEADER {
                return Err(invalid("a header in the archive is far too large"));
            }
            let mut data = vec![0u8; size as usize];
            reader.read_exact(&mut data)?;
            skip(&mut reader, padding(size))?;
            match kind_byte {
                b'L' => long_name = Some(text(&data)),
                b'K' => long_link = Some(text(&data)),
                b'x' => pax.extend(pax_records(&data)),
                _ => {}
            }
            continue;
        }
        let ustar = &block[257..262] == b"ustar";
        let prefix = if ustar { text(&block[345..500]) } else { String::new() };
        let name = text(&block[..100]);
        let mut path = long_name.take().or_else(|| pax.remove("path")).unwrap_or_else(|| if prefix.is_empty() { name } else { format!("{prefix}/{name}") });
        let link = long_link.take().or_else(|| pax.remove("linkpath")).unwrap_or_else(|| text(&block[157..257]));
        if let Some(pax_size) = pax.remove("size").and_then(|s| s.parse().ok()) {
            size = pax_size;
        }
        pax.clear();
        let kind = match kind_byte {
            0 | b'0' | b'7' => Kind::File,
            b'5' => Kind::Dir,
            b'2' => Kind::Symlink,
            b'1' => Kind::Hardlink,
            _ => Kind::Other,
        };
        if kind == Kind::File && path.ends_with('/') {
            path.pop();
        }
        let entry = Entry { path, kind, size, mode: number(&block[100..108])? as u32, link };
        // (A file's data and that of the kinds that are not extracted, GNU's sparse files among them, fill
        // whole blocks that are not headers.)
        let has_data = matches!(kind, Kind::File | Kind::Other);
        let mut body = Body { inner: &mut reader, left: if has_data { size } else { 0 } };
        each(&entry, &mut body)?;
        io::copy(&mut body, &mut io::sink())?;
        if has_data {
            skip(&mut reader, padding(size))?;
        }
    }
}

/// What is left of the last block after `size` bytes of data.
pub fn padding(size: u64) -> u64 {
    (512 - size % 512) % 512
}

fn skip(reader: &mut impl Read, mut count: u64) -> io::Result<()> {
    let mut buf = [0u8; 512];
    while count > 0 {
        let n = reader.read(&mut buf[..count.min(512) as usize])?;
        if n == 0 {
            return Err(invalid("the archive ends in the middle of an entry (a download that stopped short?)"));
        }
        count -= n as u64;
    }
    Ok(())
}

/// A name from an archive as a path inside the folder it is taken to, with its first `strip`
/// folders left off; none for what is left off or empty, an error for a name that leaves the folder.
pub fn inside(name: &str, strip: usize) -> Result<Option<PathBuf>, String> {
    if name.starts_with('/') || name.starts_with('\\') || name.contains('\\') || (cfg!(windows) && name.contains(':')) || name.contains('\0') {
        return Err(format!("the archive has a file named {name:?}, which is not a plain relative path: it was not unpacked"));
    }
    let mut parts = Vec::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(format!("the archive has a file named {name:?}, which leaves its folder: it was not unpacked")),
            part => parts.push(part),
        }
    }
    if parts.len() <= strip {
        return Ok(None);
    }
    Ok(Some(parts[strip..].iter().collect()))
}
