//! Keyboard scan codes to the physical keys the settings file names: set 1, as Windows reports
//! them in key messages ([`key`]), and USB HID usages, as SDL reports them ([`usb`]).

use sb4_settings::Key;

/// The key at scan code `code`; `extended` is the E0 prefix (bit 24 of a key message's lParam).
pub fn key(code: u8, extended: bool) -> Option<Key> {
    use Key::*;
    Some(match (code, extended) {
        (0x01, false) => Escape,
        (0x02, false) => Digit1,
        (0x03, false) => Digit2,
        (0x04, false) => Digit3,
        (0x05, false) => Digit4,
        (0x06, false) => Digit5,
        (0x07, false) => Digit6,
        (0x08, false) => Digit7,
        (0x09, false) => Digit8,
        (0x0A, false) => Digit9,
        (0x0B, false) => Digit0,
        (0x0C, false) => Minus,
        (0x0D, false) => Equal,
        (0x0E, false) => Backspace,
        (0x0F, false) => Tab,
        (0x10, false) => KeyQ,
        (0x11, false) => KeyW,
        (0x12, false) => KeyE,
        (0x13, false) => KeyR,
        (0x14, false) => KeyT,
        (0x15, false) => KeyY,
        (0x16, false) => KeyU,
        (0x17, false) => KeyI,
        (0x18, false) => KeyO,
        (0x19, false) => KeyP,
        (0x1A, false) => BracketLeft,
        (0x1B, false) => BracketRight,
        (0x1C, false) => Enter,
        (0x1C, true) => NumpadEnter,
        (0x1D, false) => ControlLeft,
        (0x1D, true) => ControlRight,
        (0x1E, false) => KeyA,
        (0x1F, false) => KeyS,
        (0x20, false) => KeyD,
        (0x21, false) => KeyF,
        (0x22, false) => KeyG,
        (0x23, false) => KeyH,
        (0x24, false) => KeyJ,
        (0x25, false) => KeyK,
        (0x26, false) => KeyL,
        (0x27, false) => Semicolon,
        (0x28, false) => Quote,
        (0x29, false) => Backquote,
        (0x2A, false) => ShiftLeft,
        (0x2B, false) => Backslash,
        (0x2C, false) => KeyZ,
        (0x2D, false) => KeyX,
        (0x2E, false) => KeyC,
        (0x2F, false) => KeyV,
        (0x30, false) => KeyB,
        (0x31, false) => KeyN,
        (0x32, false) => KeyM,
        (0x33, false) => Comma,
        (0x34, false) => Period,
        (0x35, false) => Slash,
        (0x35, true) => NumpadDivide,
        (0x36, _) => ShiftRight,
        (0x37, false) => NumpadMultiply,
        (0x38, false) => AltLeft,
        (0x38, true) => AltRight,
        (0x39, false) => Space,
        (0x3A, false) => CapsLock,
        (0x3B, false) => F1,
        (0x3C, false) => F2,
        (0x3D, false) => F3,
        (0x3E, false) => F4,
        (0x3F, false) => F5,
        (0x40, false) => F6,
        (0x41, false) => F7,
        (0x42, false) => F8,
        (0x43, false) => F9,
        (0x44, false) => F10,
        (0x47, false) => Numpad7,
        (0x47, true) => Home,
        (0x48, false) => Numpad8,
        (0x48, true) => ArrowUp,
        (0x49, false) => Numpad9,
        (0x49, true) => PageUp,
        (0x4A, false) => NumpadSubtract,
        (0x4B, false) => Numpad4,
        (0x4B, true) => ArrowLeft,
        (0x4C, false) => Numpad5,
        (0x4D, false) => Numpad6,
        (0x4D, true) => ArrowRight,
        (0x4E, false) => NumpadAdd,
        (0x4F, false) => Numpad1,
        (0x4F, true) => End,
        (0x50, false) => Numpad2,
        (0x50, true) => ArrowDown,
        (0x51, false) => Numpad3,
        (0x51, true) => PageDown,
        (0x52, false) => Numpad0,
        (0x52, true) => Insert,
        (0x53, false) => NumpadDecimal,
        (0x53, true) => Delete,
        (0x57, false) => F11,
        (0x58, false) => F12,
        _ => return None,
    })
}

/// The key at USB HID keyboard usage `code` (the keyboard page's, which SDL's scancodes are).
/// The key beside Enter on an ISO keyboard (Non-US #) is the backslash key, as set 1 has it.
pub fn usb(code: u32) -> Option<Key> {
    use Key::*;
    const LETTERS: [Key; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV,
        KeyW, KeyX, KeyY, KeyZ,
    ];
    const DIGITS: [Key; 10] = [Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Digit0];
    const FUNCTIONS: [Key; 12] = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12];
    const NUMPAD: [Key; 10] = [Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9, Numpad0];
    let at = |table: &[Key], first: u32| table.get(code.checked_sub(first)? as usize).copied();
    Some(match code {
        0x04..=0x1D => at(&LETTERS, 0x04)?,
        0x1E..=0x27 => at(&DIGITS, 0x1E)?,
        0x28 => Enter,
        0x29 => Escape,
        0x2A => Backspace,
        0x2B => Tab,
        0x2C => Space,
        0x2D => Minus,
        0x2E => Equal,
        0x2F => BracketLeft,
        0x30 => BracketRight,
        0x31 | 0x32 => Backslash,
        0x33 => Semicolon,
        0x34 => Quote,
        0x35 => Backquote,
        0x36 => Comma,
        0x37 => Period,
        0x38 => Slash,
        0x39 => CapsLock,
        0x3A..=0x45 => at(&FUNCTIONS, 0x3A)?,
        0x49 => Insert,
        0x4A => Home,
        0x4B => PageUp,
        0x4C => Delete,
        0x4D => End,
        0x4E => PageDown,
        0x4F => ArrowRight,
        0x50 => ArrowLeft,
        0x51 => ArrowDown,
        0x52 => ArrowUp,
        0x54 => NumpadDivide,
        0x55 => NumpadMultiply,
        0x56 => NumpadSubtract,
        0x57 => NumpadAdd,
        0x58 => NumpadEnter,
        0x59..=0x62 => at(&NUMPAD, 0x59)?,
        0x63 => NumpadDecimal,
        0xE0 => ControlLeft,
        0xE1 => ShiftLeft,
        0xE2 => AltLeft,
        0xE4 => ControlRight,
        0xE5 => ShiftRight,
        0xE6 => AltRight,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_one_scan_code() {
        let mut seen = std::collections::HashMap::new();
        for code in 0..=0xFFu8 {
            for extended in [false, true] {
                if let Some(k) = key(code, extended) {
                    seen.entry(k).or_insert_with(Vec::new).push((code, extended));
                }
            }
        }
        for &k in Key::ALL {
            let codes = seen.get(&k).unwrap_or_else(|| panic!("{k:?} has no scan code"));
            // Right Shift is reported with and without the extended bit.
            assert!(codes.len() == 1 || k == Key::ShiftRight, "{k:?}: {codes:?}");
        }
    }

    #[test]
    fn movement_keys() {
        assert_eq!(key(0x11, false), Some(Key::KeyW));
        assert_eq!(key(0x1E, false), Some(Key::KeyA));
        assert_eq!(key(0x48, true), Some(Key::ArrowUp));
        assert_eq!(key(0x48, false), Some(Key::Numpad8));
    }

    #[test]
    fn every_key_has_a_usb_usage_and_both_tables_agree() {
        let mut seen = std::collections::HashMap::new();
        for code in 0..=0xFFu32 {
            if let Some(k) = usb(code) {
                seen.entry(k).or_insert_with(Vec::new).push(code);
            }
        }
        for &k in Key::ALL {
            let codes = seen.get(&k).unwrap_or_else(|| panic!("{k:?} has no USB usage"));
            // The backslash key is where the US and the ISO keyboard put it.
            assert!(codes.len() == 1 || k == Key::Backslash, "{k:?}: {codes:?}");
        }
        assert_eq!(usb(0x1A), Some(Key::KeyW));
        assert_eq!(usb(0x04), Some(Key::KeyA));
        assert_eq!(usb(0x27), Some(Key::Digit0));
        assert_eq!(usb(0x45), Some(Key::F12));
        assert_eq!(usb(0x52), Some(Key::ArrowUp));
        assert_eq!(usb(0x60), Some(Key::Numpad8));
        assert_eq!(usb(0x62), Some(Key::Numpad0));
        assert_eq!(usb(0x3B), key(0x3C, false));
    }
}
