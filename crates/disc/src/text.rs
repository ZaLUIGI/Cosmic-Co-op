//! The small text files mods come with (Riivolution's XML), whatever they were saved in.

/// The text of a file: UTF-16 where it starts with a byte order mark, else UTF-8, and where it is
/// not that either (an old Windows code page), each byte as the letter of that number: accented
/// letters of Western Europe come out right, and two names that differ stay two names.
pub fn decode(bytes: Vec<u8>) -> String {
    let utf16 = |unit: fn([u8; 2]) -> u16| String::from_utf16_lossy(&bytes[2..].chunks_exact(2).map(|pair| unit([pair[0], pair[1]])).collect::<Vec<u16>>());
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return utf16(u16::from_le_bytes);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return utf16(u16::from_be_bytes);
    }
    String::from_utf8(bytes).unwrap_or_else(|not| not.into_bytes().into_iter().map(char::from).collect())
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn a_file_is_read_in_whatever_it_was_saved_in() {
        let text = "<option name=\"Étoile\">";
        assert_eq!(decode(text.as_bytes().to_vec()), text);
        assert_eq!(decode(text.chars().map(|c| c as u8).collect()), text, "a Windows code page");
        let units = |order: fn(u16) -> [u8; 2], mark: [u8; 2]| mark.into_iter().chain(text.encode_utf16().flat_map(order)).collect::<Vec<u8>>();
        assert_eq!(decode(units(u16::to_le_bytes, [0xFF, 0xFE])), text);
        assert_eq!(decode(units(u16::to_be_bytes, [0xFE, 0xFF])), text);
        assert_eq!(decode(Vec::new()), "");
        assert_eq!(decode(vec![0xFF, 0xFE, 0x41]), "", "cut off in the middle of a letter");
    }
}
