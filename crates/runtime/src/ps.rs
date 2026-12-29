//! Floating-point register contents and paired-single arithmetic.
//!
//! Each of the 32 FPRs holds two slots. Slot 0 doubles as the ordinary scalar register (a full
//! double); slot 1 exists only for paired-single code. Single-precision results are kept as
//! doubles that are exactly representable as `f32`.

/// One floating-point register: `.0` is ps0 (the scalar value), `.1` is ps1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Ps(pub f64, pub f64);

/// Rounds a double to single precision, keeping it stored as a double.
#[inline(always)]
pub fn rs(x: f64) -> f64 {
    x as f32 as f64
}

impl Ps {
    /// Result of a single-precision scalar operation: rounded, and copied to both slots.
    #[inline(always)]
    pub fn s(x: f64) -> Ps {
        let v = rs(x);
        Ps(v, v)
    }
    /// A loaded `f32`, copied to both slots.
    #[inline(always)]
    pub fn s32(x: f32) -> Ps {
        Ps(x as f64, x as f64)
    }
}

#[inline(always)]
pub fn add(a: Ps, b: Ps) -> Ps {
    Ps(rs(a.0 + b.0), rs(a.1 + b.1))
}
#[inline(always)]
pub fn sub(a: Ps, b: Ps) -> Ps {
    Ps(rs(a.0 - b.0), rs(a.1 - b.1))
}
#[inline(always)]
pub fn mul(a: Ps, c: Ps) -> Ps {
    Ps(rs(a.0 * c.0), rs(a.1 * c.1))
}
#[inline(always)]
pub fn div(a: Ps, b: Ps) -> Ps {
    Ps(rs(a.0 / b.0), rs(a.1 / b.1))
}
/// `a * c + b` per slot.
#[inline(always)]
pub fn madd(a: Ps, c: Ps, b: Ps) -> Ps {
    Ps(rs(a.0.mul_add(c.0, b.0)), rs(a.1.mul_add(c.1, b.1)))
}
/// `a * c - b` per slot.
#[inline(always)]
pub fn msub(a: Ps, c: Ps, b: Ps) -> Ps {
    Ps(rs(a.0.mul_add(c.0, -b.0)), rs(a.1.mul_add(c.1, -b.1)))
}
/// `-(a * c + b)` per slot.
#[inline(always)]
pub fn nmadd(a: Ps, c: Ps, b: Ps) -> Ps {
    Ps(rs(-a.0.mul_add(c.0, b.0)), rs(-a.1.mul_add(c.1, b.1)))
}
/// `-(a * c - b)` per slot.
#[inline(always)]
pub fn nmsub(a: Ps, c: Ps, b: Ps) -> Ps {
    Ps(rs(-a.0.mul_add(c.0, -b.0)), rs(-a.1.mul_add(c.1, -b.1)))
}
/// ps0 = a.ps0 + b.ps1, ps1 = c.ps1.
#[inline(always)]
pub fn sum0(a: Ps, c: Ps, b: Ps) -> Ps {
    Ps(rs(a.0 + b.1), c.1)
}
/// ps0 = c.ps0, ps1 = a.ps0 + b.ps1.
#[inline(always)]
pub fn sum1(a: Ps, c: Ps, b: Ps) -> Ps {
    Ps(c.0, rs(a.0 + b.1))
}
#[inline(always)]
pub fn muls0(a: Ps, c: Ps) -> Ps {
    Ps(rs(a.0 * c.0), rs(a.1 * c.0))
}
#[inline(always)]
pub fn muls1(a: Ps, c: Ps) -> Ps {
    Ps(rs(a.0 * c.1), rs(a.1 * c.1))
}
#[inline(always)]
pub fn madds0(a: Ps, c: Ps, b: Ps) -> Ps {
    Ps(rs(a.0.mul_add(c.0, b.0)), rs(a.1.mul_add(c.0, b.1)))
}
#[inline(always)]
pub fn madds1(a: Ps, c: Ps, b: Ps) -> Ps {
    Ps(rs(a.0.mul_add(c.1, b.0)), rs(a.1.mul_add(c.1, b.1)))
}
/// Per slot: `a >= 0 ? c : b` (NaN selects `b`).
#[inline(always)]
pub fn sel(a: Ps, c: Ps, b: Ps) -> Ps {
    Ps(if a.0 >= 0.0 { c.0 } else { b.0 }, if a.1 >= 0.0 { c.1 } else { b.1 })
}
#[inline(always)]
pub fn res(b: Ps) -> Ps {
    Ps(rs(1.0 / b.0), rs(1.0 / b.1))
}
#[inline(always)]
pub fn rsqrte(b: Ps) -> Ps {
    Ps(rs(1.0 / b.0.sqrt()), rs(1.0 / b.1.sqrt()))
}
#[inline(always)]
pub fn neg(b: Ps) -> Ps {
    Ps(-b.0, -b.1)
}
#[inline(always)]
pub fn abs(b: Ps) -> Ps {
    Ps(b.0.abs(), b.1.abs())
}
#[inline(always)]
pub fn nabs(b: Ps) -> Ps {
    Ps(-b.0.abs(), -b.1.abs())
}

/// Floating-point compare result as a CR field: LT=8, GT=4, EQ=2, unordered=1.
#[inline(always)]
pub fn fcmp(a: f64, b: f64) -> u8 {
    if a < b {
        8
    } else if a > b {
        4
    } else if a == b {
        2
    } else {
        1
    }
}

/// `fctiwz`: convert to a 32-bit integer rounding toward zero, saturating; the integer lands in
/// the low word of the register.
#[inline(always)]
pub fn fctiwz(x: f64) -> f64 {
    int_result(if x.is_nan() { i32::MIN } else { x as i32 })
}

/// `fctiw` with the rounding mode from FPSCR[RN].
#[inline(always)]
pub fn fctiw(x: f64, fpscr: u32) -> f64 {
    let rounded = match fpscr & 3 {
        0 => x.round_ties_even(),
        1 => x.trunc(),
        2 => x.ceil(),
        _ => x.floor(),
    };
    int_result(if x.is_nan() { i32::MIN } else { rounded as i32 })
}

#[inline(always)]
fn int_result(v: i32) -> f64 {
    f64::from_bits(0xFFF8_0000_0000_0000 | v as u32 as u64)
}

/// Scale factor for a 6-bit signed GQR scale: `2^-scale` for loads.
#[inline]
pub fn dequantize_factor(scale: u32) -> f32 {
    let s = ((scale & 0x3F) as i32) << 26 >> 26; // sign-extend 6 bits
    (2.0f32).powi(-s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_rounding() {
        assert_eq!(rs(0.1), 0.1f32 as f64);
        assert_eq!(Ps::s(1.5), Ps(1.5, 1.5));
    }

    #[test]
    fn paired_ops() {
        let a = Ps(1.0, 2.0);
        let b = Ps(10.0, 20.0);
        let c = Ps(3.0, 4.0);
        assert_eq!(add(a, b), Ps(11.0, 22.0));
        assert_eq!(madd(a, c, b), Ps(13.0, 28.0));
        assert_eq!(nmsub(a, c, b), Ps(7.0, 12.0));
        assert_eq!(sum0(a, c, b), Ps(21.0, 4.0));
        assert_eq!(sum1(a, c, b), Ps(3.0, 21.0));
        assert_eq!(muls0(a, c), Ps(3.0, 6.0));
        assert_eq!(muls1(a, c), Ps(4.0, 8.0));
        assert_eq!(madds0(a, c, b), Ps(13.0, 26.0));
        assert_eq!(madds1(a, c, b), Ps(14.0, 28.0));
        assert_eq!(sel(Ps(-1.0, 0.0), c, b), Ps(10.0, 4.0));
    }

    #[test]
    fn compare_and_convert() {
        assert_eq!(fcmp(1.0, 2.0), 8);
        assert_eq!(fcmp(2.0, 1.0), 4);
        assert_eq!(fcmp(1.0, 1.0), 2);
        assert_eq!(fcmp(f64::NAN, 1.0), 1);
        assert_eq!(fctiwz(-1.9).to_bits() as u32, (-1i32) as u32);
        assert_eq!(fctiwz(1e20).to_bits() as u32, 0x7FFF_FFFF);
        assert_eq!(fctiwz(f64::NAN).to_bits() as u32, 0x8000_0000);
        assert_eq!(fctiw(2.5, 0).to_bits() as u32, 2);
        assert_eq!(fctiw(3.5, 0).to_bits() as u32, 4);
    }

    #[test]
    fn quantization_scale() {
        assert_eq!(dequantize_factor(0), 1.0);
        assert_eq!(dequantize_factor(8), 1.0 / 256.0);
        assert_eq!(dequantize_factor(63), 2.0); // -1
        assert_eq!(dequantize_factor(32), 4294967296.0); // -32
    }
}
