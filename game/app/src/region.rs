//! The game's places in the version this program was made from. They are written as the American version's (`sb4_code::at`).

use sb4_code::{american, at, here};
use std::ops::Range;

/// The end of the DOL's data and bss. The last part of the American version's is not the last of every version's.
pub const DATA_END: u32 = {
    let ends = [at(0x807E_3180) + 4, at(0x807C_EEE0) + 4];
    if ends[0] > ends[1] { ends[0] } else { ends[1] }
};

/// The same stretch of code or data in this version.
pub const fn span(range: Range<u32>) -> Range<u32> {
    at(range.start)..at(range.end - 4) + 4
}

/// An address as it is sent to other players, whose game may be another version. What is no address stays as it is.
pub fn to_wire(address: u32) -> u32 {
    if is_address(address) { american(address).unwrap_or(0) } else { address }
}

/// An address another player sent, in this version.
pub fn from_wire(address: u32) -> u32 {
    if is_address(address) { here(address).unwrap_or(0) } else { address }
}

fn is_address(value: u32) -> bool {
    value >= 0x8000_0000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_comes_back_as_it_was_sent() {
        for address in [at(0x807D_1C48), at(0x8065_D224), at(0x8007_69A0), 0, 1] {
            assert_eq!(from_wire(to_wire(address)), address);
        }
        assert_eq!(to_wire(0x9000_0000), 0, "memory that is nobody else's");
        assert_eq!(from_wire(0x8179_0000), 0);
    }
}
