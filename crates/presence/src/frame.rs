//! Discord's IPC frames: an opcode and a length (both 32 bits, little endian), then that many bytes of JSON.
//! The JSON the port sends is built by hand and what comes back is searched for the few fields it needs, so the crate
//! needs no JSON library.

use std::fmt::Write;

pub const HANDSHAKE: u32 = 0;
pub const FRAME: u32 = 1;
pub const CLOSE: u32 = 2;
pub const PING: u32 = 3;
pub const PONG: u32 = 4;

/// The most a frame's payload may be before it is taken for garbage: Discord's own are far smaller.
pub const MOST: usize = 64 * 1024;

pub fn encode(opcode: u32, payload: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload.as_bytes());
    out
}

/// The opcode and payload length of a frame's first eight bytes.
pub fn header(bytes: [u8; 8]) -> (u32, usize) {
    (u32::from_le_bytes(bytes[..4].try_into().unwrap()), u32::from_le_bytes(bytes[4..].try_into().unwrap()) as usize)
}

/// `text` as a JSON string, quotes included.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The string value of the first `"key": "value"` in `json`, with its escapes read. Enough for Discord's replies, whose
/// keys of interest (`evt`, `nonce`, `message`) hold plain strings.
pub fn string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(at) = json[from..].find(&needle) {
        let after = &json[from + at + needle.len()..];
        from += at + needle.len();
        let Some(rest) = after.trim_start().strip_prefix(':') else { continue };
        let Some(rest) = rest.trim_start().strip_prefix('"') else { return None };
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'u' => {
                        let code: String = chars.by_ref().take(4).collect();
                        out.push(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32).unwrap_or('?'));
                    }
                    other => out.push(other),
                },
                c => out.push(c),
            }
        }
        return None;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_the_opcode_the_length_and_the_text() {
        let bytes = encode(FRAME, "{\"a\":1}");
        assert_eq!(&bytes[..8], &[1, 0, 0, 0, 7, 0, 0, 0]);
        assert_eq!(&bytes[8..], b"{\"a\":1}");
        assert_eq!(header(bytes[..8].try_into().unwrap()), (FRAME, 7));
    }

    #[test]
    fn text_is_quoted_for_json() {
        assert_eq!(quote("a\"b\\c\nd\u{1}é"), "\"a\\\"b\\\\c\\nd\\u0001é\"");
    }

    #[test]
    fn replies_are_searched_for_their_strings() {
        let reply = r#"{"cmd":"DISPATCH","data":{"v":1},"evt" : "READY","nonce":null}"#;
        assert_eq!(string_field(reply, "evt").as_deref(), Some("READY"));
        assert_eq!(string_field(reply, "nonce"), None);
        let error = r#"{"evt":"ERROR","data":{"code":4000,"message":"bad \"thing\" \u00e9"},"nonce":"7"}"#;
        assert_eq!(string_field(error, "message").as_deref(), Some("bad \"thing\" é"));
        assert_eq!(string_field(error, "nonce").as_deref(), Some("7"));
        assert_eq!(string_field(error, "absent"), None);
    }
}
