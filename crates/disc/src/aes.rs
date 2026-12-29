//! Minimal AES-128 decryption (single block and CBC), enough for Wii disc partitions.
//!
//! Dependency-free on purpose: the disc tools build offline. Not constant-time; it only ever
//! decrypts the user's own disc image locally.

const fn xtime(a: u8) -> u8 {
    (a << 1) ^ if a & 0x80 != 0 { 0x1b } else { 0 }
}

const fn gmul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    while b != 0 {
        if b & 1 != 0 {
            p ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    p
}

const fn build_sbox() -> [u8; 256] {
    let mut sbox = [0u8; 256];
    let mut p: u8 = 1;
    let mut q: u8 = 1;
    loop {
        // p *= 3 in GF(2^8)
        p = p ^ xtime(p);
        // q /= 3 in GF(2^8)
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        sbox[p as usize] = x ^ 0x63;
        if p == 1 {
            break;
        }
    }
    sbox[0] = 0x63;
    sbox
}

const fn invert(s: &[u8; 256]) -> [u8; 256] {
    let mut inv = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        inv[s[i] as usize] = i as u8;
        i += 1;
    }
    inv
}

const fn mul_table(k: u8) -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = gmul(i as u8, k);
        i += 1;
    }
    t
}

static SBOX: [u8; 256] = build_sbox();
static INV_SBOX: [u8; 256] = invert(&SBOX);
static M9: [u8; 256] = mul_table(9);
static M11: [u8; 256] = mul_table(11);
static M13: [u8; 256] = mul_table(13);
static M14: [u8; 256] = mul_table(14);

/// AES-128 key schedule, usable for encryption and decryption.
#[derive(Clone)]
pub struct Aes128 {
    round_keys: [[u8; 16]; 11],
}

impl Aes128 {
    pub fn new(key: &[u8; 16]) -> Self {
        let mut w = [[0u8; 4]; 44];
        for i in 0..4 {
            w[i].copy_from_slice(&key[4 * i..4 * i + 4]);
        }
        let mut rcon = 1u8;
        for i in 4..44 {
            let mut t = w[i - 1];
            if i % 4 == 0 {
                t = [
                    SBOX[t[1] as usize] ^ rcon,
                    SBOX[t[2] as usize],
                    SBOX[t[3] as usize],
                    SBOX[t[0] as usize],
                ];
                rcon = xtime(rcon);
            }
            for j in 0..4 {
                w[i][j] = w[i - 4][j] ^ t[j];
            }
        }
        let mut round_keys = [[0u8; 16]; 11];
        for r in 0..11 {
            for c in 0..4 {
                round_keys[r][4 * c..4 * c + 4].copy_from_slice(&w[4 * r + c]);
            }
        }
        Aes128 { round_keys }
    }

    pub fn encrypt_block(&self, s: &mut [u8; 16]) {
        xor(s, &self.round_keys[0]);
        for round in 1..10 {
            shift_sub(s);
            mix(s);
            xor(s, &self.round_keys[round]);
        }
        shift_sub(s);
        xor(s, &self.round_keys[10]);
    }

    /// CBC-encrypts `data` in place. `data.len()` must be a multiple of 16. The disc reader
    /// never needs this; the launcher's tests build locked saves with it.
    pub fn encrypt_cbc(&self, iv: &[u8; 16], data: &mut [u8]) {
        assert!(data.len() % 16 == 0, "CBC data must be block-aligned");
        let mut prev = *iv;
        for chunk in data.chunks_exact_mut(16) {
            let block: &mut [u8; 16] = chunk.try_into().unwrap();
            xor(block, &prev);
            self.encrypt_block(block);
            prev = *block;
        }
    }

    pub fn decrypt_block(&self, s: &mut [u8; 16]) {
        xor(s, &self.round_keys[10]);
        for round in (1..10).rev() {
            inv_shift_sub(s);
            xor(s, &self.round_keys[round]);
            inv_mix(s);
        }
        inv_shift_sub(s);
        xor(s, &self.round_keys[0]);
    }

    /// CBC-decrypts `data` in place. `data.len()` must be a multiple of 16.
    pub fn decrypt_cbc(&self, iv: &[u8; 16], data: &mut [u8]) {
        assert!(data.len() % 16 == 0, "CBC data must be block-aligned");
        let mut prev = *iv;
        for chunk in data.chunks_exact_mut(16) {
            let block: &mut [u8; 16] = chunk.try_into().unwrap();
            let cipher = *block;
            self.decrypt_block(block);
            xor(block, &prev);
            prev = cipher;
        }
    }
}

#[inline]
fn xor(s: &mut [u8; 16], k: &[u8; 16]) {
    for i in 0..16 {
        s[i] ^= k[i];
    }
}

/// ShiftRows followed by SubBytes.
#[inline]
fn shift_sub(s: &mut [u8; 16]) {
    let t = *s;
    for c in 0..4 {
        for r in 0..4 {
            s[r + 4 * c] = SBOX[t[r + 4 * ((c + r) % 4)] as usize];
        }
    }
}

#[inline]
fn mix(s: &mut [u8; 16]) {
    for c in 0..4 {
        let a = [s[4 * c], s[4 * c + 1], s[4 * c + 2], s[4 * c + 3]];
        let double = a.map(xtime);
        for r in 0..4 {
            // 2 * a[r] + 3 * a[r + 1] + a[r + 2] + a[r + 3]
            s[4 * c + r] = double[r] ^ double[(r + 1) % 4] ^ a[(r + 1) % 4] ^ a[(r + 2) % 4] ^ a[(r + 3) % 4];
        }
    }
}

/// Inverse ShiftRows followed by inverse SubBytes. State is column-major: byte `r + 4*c`.
#[inline]
fn inv_shift_sub(s: &mut [u8; 16]) {
    let t = *s;
    for c in 0..4 {
        for r in 0..4 {
            s[r + 4 * c] = INV_SBOX[t[r + 4 * ((c + 4 - r) % 4)] as usize];
        }
    }
}

#[inline]
fn inv_mix(s: &mut [u8; 16]) {
    for c in 0..4 {
        let a0 = s[4 * c] as usize;
        let a1 = s[4 * c + 1] as usize;
        let a2 = s[4 * c + 2] as usize;
        let a3 = s[4 * c + 3] as usize;
        s[4 * c] = M14[a0] ^ M11[a1] ^ M13[a2] ^ M9[a3];
        s[4 * c + 1] = M9[a0] ^ M14[a1] ^ M11[a2] ^ M13[a3];
        s[4 * c + 2] = M13[a0] ^ M9[a1] ^ M14[a2] ^ M11[a3];
        s[4 * c + 3] = M11[a0] ^ M13[a1] ^ M9[a2] ^ M14[a3];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn sbox_known_values() {
        assert_eq!(SBOX[0x00], 0x63);
        assert_eq!(SBOX[0x01], 0x7c);
        assert_eq!(SBOX[0x53], 0xed);
        assert_eq!(SBOX[0xff], 0x16);
        assert_eq!(INV_SBOX[0x63], 0x00);
    }

    /// FIPS-197 Appendix C.1.
    #[test]
    fn fips197_block() {
        let key: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let mut block: [u8; 16] = hex("69c4e0d86a7b0430d8cdb78070b4c55a").try_into().unwrap();
        Aes128::new(&key).decrypt_block(&mut block);
        assert_eq!(block.to_vec(), hex("00112233445566778899aabbccddeeff"));
    }

    /// FIPS-197 Appendix C.1, the other way.
    #[test]
    fn fips197_encrypt_block() {
        let key: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let mut block: [u8; 16] = hex("00112233445566778899aabbccddeeff").try_into().unwrap();
        Aes128::new(&key).encrypt_block(&mut block);
        assert_eq!(block.to_vec(), hex("69c4e0d86a7b0430d8cdb78070b4c55a"));
    }

    /// NIST SP 800-38A F.2.1 (CBC-AES128.Encrypt), first two blocks, and back.
    #[test]
    fn sp800_38a_cbc_encrypt() {
        let key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap();
        let iv: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let plain = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
        let mut data = plain.clone();
        Aes128::new(&key).encrypt_cbc(&iv, &mut data);
        assert_eq!(data, hex("7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2"));
        Aes128::new(&key).decrypt_cbc(&iv, &mut data);
        assert_eq!(data, plain);
    }

    /// NIST SP 800-38A F.2.2 (CBC-AES128.Decrypt), first two blocks.
    #[test]
    fn sp800_38a_cbc() {
        let key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c").try_into().unwrap();
        let iv: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let mut data = hex("7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2");
        Aes128::new(&key).decrypt_cbc(&iv, &mut data);
        assert_eq!(
            data,
            hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51")
        );
    }
}
