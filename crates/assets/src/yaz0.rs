//! Yaz0 run-length/LZ compression, used for most of the game's archives (`.arc`, `.szs`).

use crate::be;

/// Largest decompressed size accepted; anything bigger is treated as a corrupt header.
const MAX_SIZE: usize = 512 << 20;

pub fn is_yaz0(data: &[u8]) -> bool {
    data.len() >= 16 && &data[..4] == b"Yaz0"
}

/// Decompresses a Yaz0 stream. `None` if the data is not Yaz0 or is cut short.
pub fn decode(data: &[u8]) -> Option<Vec<u8>> {
    if !is_yaz0(data) {
        return None;
    }
    let size = be::u32(data, 4)? as usize;
    if size > MAX_SIZE {
        return None;
    }
    // The header's size is not trusted for what to reserve: no stream makes more than 91 times its own length.
    let mut out = Vec::with_capacity(size.min(data.len().saturating_mul(100)));
    let mut src = 16usize;
    let mut code = 0u8;
    let mut bits = 0u8;
    while out.len() < size {
        if bits == 0 {
            code = *data.get(src)?;
            src += 1;
            bits = 8;
        }
        if code & 0x80 != 0 {
            out.push(*data.get(src)?);
            src += 1;
        } else {
            let b1 = *data.get(src)? as usize;
            let b2 = *data.get(src + 1)? as usize;
            src += 2;
            let distance = (((b1 & 0x0F) << 8) | b2) + 1;
            let mut len = b1 >> 4;
            if len == 0 {
                len = *data.get(src)? as usize + 0x12;
                src += 1;
            } else {
                len += 2;
            }
            if distance > out.len() {
                return None;
            }
            let start = out.len() - distance;
            for i in 0..len {
                if out.len() >= size {
                    break;
                }
                let byte = out[start + i];
                out.push(byte);
            }
        }
        code <<= 1;
        bits -= 1;
    }
    Some(out)
}

/// Returns the decompressed bytes if `data` is Yaz0, otherwise `data` unchanged.
pub fn decode_if_needed(data: Vec<u8>) -> Option<Vec<u8>> {
    if is_yaz0(&data) {
        decode(&data)
    } else {
        Some(data)
    }
}

#[cfg(test)]
mod tests {
    use crate::encode::yaz0_encode;
    use super::*;

    #[test]
    fn hand_built_stream_decodes() {
        // "abcabcabcabcab": three literals, then a back-reference of 11 bytes at distance 3.
        let mut data = b"Yaz0".to_vec();
        data.extend_from_slice(&14u32.to_be_bytes());
        data.extend_from_slice(&[0; 8]);
        data.push(0b1110_0000);
        data.extend_from_slice(b"abc");
        data.extend_from_slice(&[0x90, 0x02]);
        assert_eq!(decode(&data).unwrap(), b"abcabcabcabcab");
    }

    #[test]
    fn long_run_uses_the_three_byte_form() {
        // One literal, then 0x12 + 0x30 = 66 copies of it.
        let mut data = b"Yaz0".to_vec();
        data.extend_from_slice(&67u32.to_be_bytes());
        data.extend_from_slice(&[0; 8]);
        data.push(0b1000_0000);
        data.push(b'z');
        data.extend_from_slice(&[0x00, 0x00, 0x30]);
        assert_eq!(decode(&data).unwrap(), vec![b'z'; 67]);
    }

    #[test]
    fn encoder_round_trips() {
        let mut input = Vec::new();
        for i in 0..5000u32 {
            input.push((i % 7) as u8);
            input.push((i / 3 % 251) as u8);
            if i % 40 == 0 {
                input.extend_from_slice(&[0; 300]);
            }
        }
        let packed = yaz0_encode(&input);
        assert!(packed.len() < input.len());
        assert_eq!(decode(&packed).unwrap(), input);
        assert_eq!(decode(&yaz0_encode(&[])).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn truncated_or_foreign_data_is_rejected() {
        assert!(decode(b"RARC\0\0\0\0\0\0\0\0\0\0\0\0").is_none());
        let packed = yaz0_encode(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert!(decode(&packed[..packed.len() - 4]).is_none());
        // A back-reference that points before the start of the output.
        let mut bad = b"Yaz0".to_vec();
        bad.extend_from_slice(&8u32.to_be_bytes());
        bad.extend_from_slice(&[0; 8]);
        bad.extend_from_slice(&[0x00, 0x10, 0x05]);
        assert!(decode(&bad).is_none());
        assert_eq!(decode_if_needed(vec![1, 2, 3]).unwrap(), vec![1, 2, 3]);
    }
}
