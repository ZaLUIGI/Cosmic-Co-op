//! SDL's events, as the windows of the game and the launcher read them.

use std::time::{Duration, Instant};

/// Waits up to `wait` for an event by asking for one with `poll` (`SDL_PollEvent`) every `step`; a
/// thread that has one for this one may unpark it. For Android, where a program must not wait in
/// `SDL_WaitEventTimeout`: when the app leaves the screen meanwhile, SDL holds the thread in there
/// until it is back, with the word of it still unread, and Android may end the program before
/// that. Asked for, the word comes first and the hold with the next asking.
pub fn wait_in_steps(wait: Duration, step: Duration, mut poll: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + wait;
    loop {
        if poll() {
            return true;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::park_timeout(left.min(step));
    }
}

/// `SDL_EventType`s handled.
pub const QUIT: u32 = 0x100;
pub const DISPLAY_FIRST: u32 = 0x151;
pub const DISPLAY_LAST: u32 = 0x157;
pub const WINDOW_SHOWN: u32 = 0x202;
pub const WINDOW_HIDDEN: u32 = 0x203;
pub const WINDOW_EXPOSED: u32 = 0x204;
pub const WINDOW_RESIZED: u32 = 0x206;
pub const WINDOW_PIXEL_SIZE_CHANGED: u32 = 0x207;
pub const WINDOW_MINIMIZED: u32 = 0x209;
pub const WINDOW_MAXIMIZED: u32 = 0x20A;
pub const WINDOW_RESTORED: u32 = 0x20B;
pub const WINDOW_MOUSE_LEAVE: u32 = 0x20D;
pub const WINDOW_FOCUS_GAINED: u32 = 0x20E;
pub const WINDOW_FOCUS_LOST: u32 = 0x20F;
pub const WINDOW_CLOSE_REQUESTED: u32 = 0x210;
pub const WINDOW_DISPLAY_CHANGED: u32 = 0x213;
pub const WINDOW_DISPLAY_SCALE_CHANGED: u32 = 0x214;
pub const WINDOW_SAFE_AREA_CHANGED: u32 = 0x215;
pub const WINDOW_OCCLUDED: u32 = 0x216;
pub const WINDOW_ENTER_FULLSCREEN: u32 = 0x217;
pub const WINDOW_LEAVE_FULLSCREEN: u32 = 0x218;
pub const KEY_DOWN: u32 = 0x300;
pub const KEY_UP: u32 = 0x301;
pub const TEXT_INPUT: u32 = 0x303;
/// `SDL_EVENT_SCREEN_KEYBOARD_HIDDEN`.
pub const SCREEN_KEYBOARD_HIDDEN: u32 = 0x309;
pub const MOUSE_MOTION: u32 = 0x400;
pub const MOUSE_BUTTON_DOWN: u32 = 0x401;
pub const MOUSE_BUTTON_UP: u32 = 0x402;
pub const MOUSE_WHEEL: u32 = 0x403;
pub const FINGER_DOWN: u32 = 0x700;
pub const FINGER_UP: u32 = 0x701;
pub const FINGER_MOTION: u32 = 0x702;
pub const FINGER_CANCELED: u32 = 0x703;
pub const DROP_FILE: u32 = 0x1000;
/// `SDL_PEN_MOUSEID`: the mouse SDL makes of a pen. The one it makes of a finger is the number after it
/// (`SDL_TOUCH_MOUSEID`), the last there is.
pub const PEN_MOUSE: u32 = u32::MAX - 1;

/// SDL's `SDL_Event`: a union of 128 bytes, read here at the offsets its members lay their
/// fields out at (SDL 3.2's headers).
#[repr(C, align(8))]
pub struct Event(pub [u8; 128]);

impl Default for Event {
    fn default() -> Self {
        Self::new()
    }
}

/// `SDL_TouchFingerEvent`: a finger on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Finger {
    /// The screen it is on, and which finger it is for as long as it touches.
    pub device: u64,
    pub id: u64,
    /// Where, from 0 to 1 across the window and down it.
    pub at: [f32; 2],
}

impl Event {
    pub fn new() -> Event {
        Event([0; 128])
    }

    /// The field at offset `at`.
    pub fn bytes<const N: usize>(&self, at: usize) -> [u8; N] {
        self.0[at..at + N].try_into().unwrap_or([0; N])
    }

    /// Its `SDL_EventType`.
    pub fn kind(&self) -> u32 {
        self.u32(0)
    }

    pub fn u32(&self, at: usize) -> u32 {
        u32::from_ne_bytes(self.bytes(at))
    }

    pub fn i32(&self, at: usize) -> i32 {
        i32::from_ne_bytes(self.bytes(at))
    }

    pub fn f32(&self, at: usize) -> f32 {
        f32::from_ne_bytes(self.bytes(at))
    }

    pub fn u8(&self, at: usize) -> u8 {
        self.0[at]
    }

    pub fn u64(&self, at: usize) -> u64 {
        u64::from_ne_bytes(self.bytes(at))
    }

    /// The finger of one of the `FINGER_` events: the touch's id @16, the finger's @24, x @32,
    /// y @36.
    pub fn finger(&self) -> Finger {
        Finger { device: self.u64(16), id: self.u64(24), at: [self.f32(32), self.f32(36)] }
    }

    /// The text of a `TEXT_INPUT` event (a pointer @24). Only for one SDL has just handed out:
    /// the text is SDL's, and lives until the next events are asked for.
    pub fn text(&self) -> String {
        if self.kind() != TEXT_INPUT {
            return String::new();
        }
        crate::text_of(self.u64(24) as usize as *const std::ffi::c_char)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_in_steps_ends_with_the_event_or_its_time() {
        let (step, long) = (Duration::from_millis(1), Duration::from_secs(20));
        let mut asked = 0;
        assert!(wait_in_steps(long, step, || {
            asked += 1;
            asked == 4
        }));
        assert_eq!(asked, 4);
        assert!(wait_in_steps(Duration::ZERO, step, || true), "one that is there is always taken");
        let began = Instant::now();
        assert!(!wait_in_steps(Duration::from_millis(20), step, || false));
        assert!(began.elapsed() >= Duration::from_millis(20));
        // Another thread's word ends a long step at once.
        let (this, there) = (std::thread::current(), std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let told = there.clone();
        let other = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            told.store(true, std::sync::atomic::Ordering::SeqCst);
            this.unpark();
        });
        assert!(wait_in_steps(long, long, || there.load(std::sync::atomic::Ordering::SeqCst)));
        assert!(began.elapsed() < long);
        other.join().unwrap();
    }

    #[test]
    fn a_fingers_fields_are_read_where_sdl_puts_them() {
        #[repr(C)]
        struct TouchFinger {
            kind: u32,
            reserved: u32,
            timestamp: u64,
            touch: u64,
            finger: u64,
            x: f32,
            y: f32,
            dx: f32,
            dy: f32,
            pressure: f32,
            window: u32,
        }
        let told = TouchFinger { kind: FINGER_DOWN, reserved: 0, timestamp: 9, touch: 7, finger: 3, x: 0.25, y: 0.75, dx: 0.0, dy: 0.0, pressure: 1.0, window: 1 };
        let mut event = Event::new();
        // SAFETY: plain numbers, no larger than the event.
        unsafe { std::ptr::copy_nonoverlapping((&raw const told).cast::<u8>(), event.0.as_mut_ptr(), size_of::<TouchFinger>()) };
        assert_eq!(event.kind(), FINGER_DOWN);
        assert_eq!(event.finger(), Finger { device: 7, id: 3, at: [0.25, 0.75] });
        assert_eq!(event.text(), "", "not a text event");
    }
}
