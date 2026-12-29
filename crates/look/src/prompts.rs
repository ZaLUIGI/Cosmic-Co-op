//! Button prompts for the controller in use, in place of the game's Wii Remote and Nunchuk
//! pictures.
//!
//! The game shows its buttons as pictures: glyphs of its picture font inside message text, and
//! a few layout pictures (the A over someone to talk to, the A and B on the pointer). The
//! pictures made here stand in for them when the player uses an Xbox pad, a PlayStation pad,
//! the keyboard and mouse or a VR headset's hand controllers, and each shows the input that
//! does the thing: under the player's own bindings, or for the hand controllers, whose inputs
//! are fixed, by their kind.
//!
//! They are built in code from the game's own art, by decision an exception to the rule that
//! nothing in the look is drawn: the round button is the game's `-` button with its sign taken
//! off, the key its Z button, the trigger its B button, the stick and D-pad its own; letters
//! come from its message font; only the four PlayStation shapes, the small marks of the menu
//! buttons, the mouse, a trackpad's ring, the arrow by a stick pushed one way and the device
//! pictures (gamepad, keyboard, hand controller) are drawn, as plain outlines. With the HD
//! texture pack everything is made the same way from the pack's copies, four times the size.
//!
//! Nothing here knows about egui or the renderer: [`Art::symbol`] gives pixels, which the
//! launcher's look uploads for its hints and the game's renderer puts into the game's textures.

use sb4_formats::brfnt::{BitmapFont, Sheet};
use sb4_settings::{
    Action, AxisDirection, GamepadBind, Hand, InputBind, InputSettings, Key, MouseButton, PadAxis, PadButton, PadKind, Prompts,
    VrInput, VrPad, Way,
};
use std::collections::HashMap;
use std::sync::Mutex;

// ---------------------------------------------------------------------------------------------
// What is shown
// ---------------------------------------------------------------------------------------------

/// A control the game has a picture of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Wii {
    A,
    B,
    C,
    Z,
    One,
    Two,
    Plus,
    Minus,
    /// The Nunchuk's stick.
    Stick,
    /// The D-pad as a whole, and with its up or down arm lit.
    Dpad,
    DpadUp,
    DpadDown,
    /// The Wii Remote itself, which the game's text shows where it says to shake it.
    Remote,
    /// The Nunchuk itself ("press C on the Nunchuk").
    Nunchuk,
    /// The second player's A, B and shake (the Co-Star Luma's). The game shows the first
    /// player's pictures for them too; the messages that speak to the second player are handed
    /// to the game with these in their place (`messages`), so they can show what that player
    /// plays on. They are glyphs of the picture font that none of the game's text uses: no
    /// message in any of its languages, no layout, nothing in the program (a blank cell, the
    /// Home button and a party hat).
    SecondA,
    SecondB,
    SecondShake,
}

impl Wii {
    pub const ALL: [Wii; 14] = [
        Wii::A,
        Wii::B,
        Wii::C,
        Wii::Z,
        Wii::One,
        Wii::Two,
        Wii::Plus,
        Wii::Minus,
        Wii::Stick,
        Wii::Dpad,
        Wii::DpadUp,
        Wii::DpadDown,
        Wii::Remote,
        Wii::Nunchuk,
    ];

    /// The second player's pictures.
    pub const SECOND: [Wii; 3] = [Wii::SecondA, Wii::SecondB, Wii::SecondShake];

    /// Whether it is one of the second player's pictures.
    pub fn is_second(self) -> bool {
        Wii::SECOND.contains(&self)
    }

    /// The number the game's message text names the picture by.
    pub fn number(self) -> u16 {
        self.glyph() as u16 - '0' as u16
    }

    /// The character the picture has in the game's picture font: `'0'` plus the number the
    /// game's message text names it by.
    pub fn glyph(self) -> char {
        match self {
            Wii::A => '0',
            Wii::B => '1',
            Wii::C => '2',
            Wii::Remote => '3',
            Wii::Nunchuk => '4',
            Wii::One => '5',
            Wii::Two => '6',
            Wii::Stick => '?',
            Wii::Dpad => 'C',
            Wii::Minus => 'G',
            Wii::Plus => 'H',
            Wii::Z => 'I',
            Wii::DpadUp => 'y',
            Wii::DpadDown => 'z',
            Wii::SecondA => 'R',
            Wii::SecondB => 'F',
            Wii::SecondShake => 'D',
        }
    }

    /// The picture the game has of the control `action` is, or is part of; `None` for an action
    /// that is no Wii control.
    pub fn of(action: Action) -> Option<Wii> {
        Some(match action {
            Action::StickUp | Action::StickDown | Action::StickLeft | Action::StickRight => Wii::Stick,
            Action::A => Wii::A,
            Action::B => Wii::B,
            Action::Z => Wii::Z,
            Action::C => Wii::C,
            Action::One => Wii::One,
            Action::Two => Wii::Two,
            Action::Plus => Wii::Plus,
            Action::Minus => Wii::Minus,
            Action::DpadUp => Wii::DpadUp,
            Action::DpadDown => Wii::DpadDown,
            Action::DpadLeft | Action::DpadRight => Wii::Dpad,
            Action::Shake | Action::CenterPointer => Wii::Remote,
            Action::PowerUpBar | Action::PlayerList | Action::Chat => return None,
        })
    }

    /// The one action the picture stands for, when it is one.
    fn action(self) -> Option<Action> {
        Some(match self {
            Wii::A => Action::A,
            Wii::B => Action::B,
            Wii::C => Action::C,
            Wii::Z => Action::Z,
            Wii::One => Action::One,
            Wii::Two => Action::Two,
            Wii::Plus => Action::Plus,
            Wii::Minus => Action::Minus,
            Wii::DpadUp => Action::DpadUp,
            Wii::DpadDown => Action::DpadDown,
            Wii::Remote => Action::Shake,
            Wii::Stick | Wii::Dpad | Wii::Nunchuk | Wii::SecondA | Wii::SecondB | Wii::SecondShake => return None,
        })
    }

    /// What the second player's picture stands for.
    fn second_action(self) -> Option<Action> {
        Some(match self {
            Wii::SecondA => Action::A,
            Wii::SecondB => Action::B,
            Wii::SecondShake => Action::Shake,
            _ => return None,
        })
    }
}

/// What a prompt shows in a Wii control's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Symbol {
    /// A gamepad's button, trigger or stick, as a pad of this kind shows it.
    Pad(PadKind, GamepadBind),
    /// A key or mouse button.
    Input(InputBind),
    /// A whole stick, the left one or the right.
    Stick(bool),
    /// The whole D-pad.
    Dpad,
    /// Four keys that move something: up, down, left, right.
    Cluster([Option<InputBind>; 4]),
    /// A picture of the gamepad itself, or of the keyboard.
    PadItself(PadKind),
    KeyboardItself,
    /// An input of a VR headset's hand controllers, as controllers of this kind show it.
    Vr(VrPad, VrInput),
    /// Nothing is bound to it.
    Unbound,
}

const STICK: [Action; 4] = [Action::StickUp, Action::StickDown, Action::StickLeft, Action::StickRight];
const DPAD: [Action; 4] = [Action::DpadUp, Action::DpadDown, Action::DpadLeft, Action::DpadRight];

/// What to show for `wii` with these prompts and bindings: the input that does it. `None` for
/// the game's own picture (and for the second player's pictures: see [`second_symbol`]).
pub fn symbol(wii: Wii, prompts: Prompts, input: &InputSettings) -> Option<Symbol> {
    if wii.is_second() {
        return None;
    }
    if let Some(action) = wii.action() {
        return action_symbol(action, prompts, input);
    }
    let group = match wii {
        Wii::Stick => Some(STICK),
        Wii::Dpad => Some(DPAD),
        _ => None,
    };
    Some(match prompts {
        Prompts::Wii => return None,
        Prompts::KeyboardMouse => match group {
            Some(group) => {
                let keys = group.map(|a| input.keyboard.shown(a));
                if keys.iter().all(Option::is_none) { Symbol::Unbound } else { Symbol::Cluster(keys) }
            }
            None => Symbol::KeyboardItself,
        },
        Prompts::Gamepad(kind) => match group {
            Some(group) => {
                let binds = group.map(|a| input.gamepad.shown(a));
                let all = |test: fn(GamepadBind) -> bool| binds.iter().all(|b| b.is_some_and(test));
                let left = |b| matches!(b, GamepadBind::Axis(PadAxis::LeftStickX | PadAxis::LeftStickY, _));
                let right = |b| matches!(b, GamepadBind::Axis(PadAxis::RightStickX | PadAxis::RightStickY, _));
                let dpad =
                    |b| matches!(b, GamepadBind::Button(PadButton::DPadUp | PadButton::DPadDown | PadButton::DPadLeft | PadButton::DPadRight));
                if all(left) {
                    Symbol::Stick(true)
                } else if all(right) {
                    Symbol::Stick(false)
                } else if all(dpad) {
                    Symbol::Dpad
                } else {
                    // A mixed lot: the first of them there is.
                    binds.into_iter().flatten().next().map_or(Symbol::Unbound, |b| Symbol::Pad(kind, b))
                }
            }
            None => Symbol::PadItself(kind),
        },
        // A headset's hand controllers are not bound: each input does one thing.
        Prompts::Vr(kind) => {
            let whole = |hand, pushed: Action| kind.shown(pushed).map_or(Symbol::Unbound, |_| Symbol::Vr(kind, VrInput::Stick(hand)));
            match wii {
                Wii::Stick => whole(Hand::Left, Action::StickUp),
                Wii::Dpad => whole(Hand::Right, Action::DpadUp),
                // "On the Nunchuk": the left hand's controller.
                _ => Symbol::Vr(kind, VrInput::Itself(Hand::Left)),
            }
        }
    })
}

/// What to show for the input that does `action` alone (a stick pushed one way, say): under the
/// bindings, or for a headset's controllers by their kind. `None` for the game's own pictures.
pub fn action_symbol(action: Action, prompts: Prompts, input: &InputSettings) -> Option<Symbol> {
    Some(match prompts {
        Prompts::Wii => return None,
        Prompts::KeyboardMouse => input.keyboard.shown(action).map_or(Symbol::Unbound, Symbol::Input),
        Prompts::Gamepad(kind) => {
            // (− pauses the game as + does, and has no button of its own on a gamepad unless the
            // player gives it one: where the game shows it, + is what to press.)
            let shown = input.gamepad.shown(action).or_else(|| input.gamepad.shown(Action::Plus).filter(|_| action == Action::Minus));
            shown.map_or(Symbol::Unbound, |b| Symbol::Pad(kind, b))
        }
        Prompts::Vr(kind) => kind.shown(action).map_or(Symbol::Unbound, |input| Symbol::Vr(kind, input)),
    })
}

/// What to show for one of the second player's pictures with that player's prompts
/// (`sb4_input::second_prompts`). That player's inputs are fixed, not bound, as
/// `sb4_input` reads them: the mouse's left, right and middle buttons; a gamepad's A (Cross),
/// B (Circle) and X (Square), the first of each that does it; a headset's controllers as they
/// are for the first player. `None` for the game's own picture, and for any other picture.
pub fn second_symbol(wii: Wii, second: Prompts) -> Option<Symbol> {
    let action = wii.second_action()?;
    Some(match second {
        Prompts::Wii => return None,
        Prompts::KeyboardMouse => Symbol::Input(InputBind::Mouse(match action {
            Action::A => MouseButton::Left,
            Action::B => MouseButton::Right,
            _ => MouseButton::Middle,
        })),
        Prompts::Gamepad(kind) => Symbol::Pad(
            kind,
            GamepadBind::Button(match action {
                Action::A => PadButton::South,
                Action::B => PadButton::East,
                _ => PadButton::West,
            }),
        ),
        Prompts::Vr(kind) => kind.shown(action).map_or(Symbol::Unbound, |input| Symbol::Vr(kind, input)),
    })
}

/// What a menu of the PC port's shows for choosing (`accept`) or going back. Those are fixed,
/// not bindings, as the port's menus read them: A or Cross and B or Circle, Enter and Esc, and
/// on a headset's controllers the right hand's lower and upper button (or its menu button).
pub fn menu_symbol(accept: bool, prompts: Prompts) -> Option<Symbol> {
    Some(match prompts {
        Prompts::Wii => return None,
        Prompts::KeyboardMouse => Symbol::Input(InputBind::Key(if accept { Key::Enter } else { Key::Escape })),
        Prompts::Gamepad(kind) => Symbol::Pad(kind, GamepadBind::Button(if accept { PadButton::South } else { PadButton::East })),
        Prompts::Vr(kind) => Symbol::Vr(kind, kind.menu(accept)),
    })
}

// ---------------------------------------------------------------------------------------------
// Pixels
// ---------------------------------------------------------------------------------------------

/// A picture: 8-bit RGBA, not premultiplied, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Left, top, right and bottom (the last two past the end) of something in a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Bounds {
    pub fn width(self) -> u32 {
        self.x1 - self.x0
    }

    pub fn height(self) -> u32 {
        self.y1 - self.y0
    }

    fn center(self) -> (f32, f32) {
        ((self.x0 + self.x1) as f32 * 0.5, (self.y0 + self.y1) as f32 * 0.5)
    }
}

impl Bitmap {
    pub fn new(width: u32, height: u32) -> Bitmap {
        Bitmap { width, height, rgba: vec![0; (width * height * 4) as usize] }
    }

    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }

    fn set(&mut self, x: u32, y: u32, p: [u8; 4]) {
        let i = ((y * self.width + x) * 4) as usize;
        self.rgba[i..i + 4].copy_from_slice(&p);
    }

    /// The part of `pixels` (a picture `stride` wide) at `x`, `y`.
    pub fn cut(pixels: &[u8], stride: u32, x: u32, y: u32, width: u32, height: u32) -> Option<Bitmap> {
        let mut out = Bitmap::new(width, height);
        for row in 0..height {
            let from = (((y + row) * stride + x) * 4) as usize;
            let to = (row * width * 4) as usize;
            out.rgba[to..to + (width * 4) as usize].copy_from_slice(pixels.get(from..from + (width * 4) as usize)?);
        }
        Some(out)
    }

    /// Where the picture is solid (alpha of 128 and more).
    pub fn bounds(&self) -> Option<Bounds> {
        let mut b: Option<Bounds> = None;
        for y in 0..self.height {
            for x in 0..self.width {
                if self.at(x, y)[3] >= 128 {
                    let b = b.get_or_insert(Bounds { x0: x, y0: y, x1: x + 1, y1: y + 1 });
                    b.x0 = b.x0.min(x);
                    b.y0 = b.y0.min(y);
                    b.x1 = b.x1.max(x + 1);
                    b.y1 = b.y1.max(y + 1);
                }
            }
        }
        b
    }

    fn crop(&self, b: Bounds) -> Bitmap {
        Bitmap::cut(&self.rgba, self.width, b.x0, b.y0, b.width(), b.height()).unwrap_or_else(|| Bitmap::new(0, 0))
    }

    /// Mixes `color` in at `x`, `y` with `coverage` (0 to 1) of its own alpha.
    fn mix(&mut self, x: i32, y: i32, color: [u8; 4], coverage: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let a = coverage.clamp(0.0, 1.0) * color[3] as f32 / 255.0;
        if a <= 0.0 {
            return;
        }
        let under = self.at(x as u32, y as u32);
        let ua = under[3] as f32 / 255.0;
        let out_a = a + ua * (1.0 - a);
        let mut p = [0u8; 4];
        for c in 0..3 {
            let v = (color[c] as f32 * a + under[c] as f32 * ua * (1.0 - a)) / out_a.max(1e-6);
            p[c] = v.round().clamp(0.0, 255.0) as u8;
        }
        p[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        self.set(x as u32, y as u32, p);
    }

    /// Lays `over` on this picture with its top left corner at `x`, `y`.
    pub fn lay(&mut self, over: &Bitmap, x: i32, y: i32) {
        for oy in 0..over.height {
            for ox in 0..over.width {
                let p = over.at(ox, oy);
                if p[3] != 0 {
                    self.mix(x + ox as i32, y + oy as i32, p, 1.0);
                }
            }
        }
    }

    /// The picture at another size: shrunk by averaging, enlarged smoothly.
    pub fn resized(&self, width: u32, height: u32) -> Bitmap {
        let mut out = Bitmap::new(width, height);
        if self.width == 0 || self.height == 0 || width == 0 || height == 0 {
            return out;
        }
        if (width, height) == (self.width, self.height) {
            return self.clone();
        }
        let (sx, sy) = (self.width as f32 / width as f32, self.height as f32 / height as f32);
        let (nx, ny) = ((sx.ceil() as u32).clamp(1, 8), (sy.ceil() as u32).clamp(1, 8));
        for y in 0..height {
            for x in 0..width {
                // Colour weighted by alpha, so see-through texels do not darken edges.
                let mut sum = [0.0f32; 4];
                for j in 0..ny {
                    for i in 0..nx {
                        let u = (x as f32 + (i as f32 + 0.5) / nx as f32) * sx - 0.5;
                        let v = (y as f32 + (j as f32 + 0.5) / ny as f32) * sy - 0.5;
                        let p = self.sample(u, v);
                        for c in 0..3 {
                            sum[c] += p[c] * p[3];
                        }
                        sum[3] += p[3];
                    }
                }
                let n = (nx * ny) as f32;
                let a = sum[3] / n;
                let color = |c: usize| if sum[3] > 0.0 { (sum[c] / sum[3]).round().clamp(0.0, 255.0) as u8 } else { 0 };
                out.set(x, y, [color(0), color(1), color(2), a.round().clamp(0.0, 255.0) as u8]);
            }
        }
        out
    }

    /// The picture's colour at a place between texels.
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let (x0, y0) = (u.floor(), v.floor());
        let (fx, fy) = (u - x0, v - y0);
        let texel = |x: f32, y: f32| {
            let x = (x as i32).clamp(0, self.width as i32 - 1) as u32;
            let y = (y as i32).clamp(0, self.height as i32 - 1) as u32;
            self.at(x, y).map(|c| c as f32)
        };
        let (a, b, c, d) = (texel(x0, y0), texel(x0 + 1.0, y0), texel(x0, y0 + 1.0), texel(x0 + 1.0, y0 + 1.0));
        let mut out = [0.0; 4];
        // Alpha-weighted, as in `resized`.
        let weights = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
        let mut alpha = 0.0;
        for (p, w) in [a, b, c, d].iter().zip(weights) {
            alpha += p[3] * w;
            for ch in 0..3 {
                out[ch] += p[ch] * p[3] * w;
            }
        }
        if alpha > 0.0 {
            for value in out.iter_mut().take(3) {
                *value /= alpha;
            }
        }
        out[3] = alpha;
        out
    }

    /// The picture turned a quarter turn clockwise, `turns` times.
    fn turned(&self, turns: u32) -> Bitmap {
        let mut out = self.clone();
        for _ in 0..turns % 4 {
            let mut next = Bitmap::new(out.height, out.width);
            for y in 0..out.height {
                for x in 0..out.width {
                    next.set(out.height - 1 - y, x, out.at(x, y));
                }
            }
            out = next;
        }
        out
    }

    /// Every colour multiplied by `factor` (a pressed button is darker).
    pub fn shaded(&self, factor: f32) -> Bitmap {
        let mut out = self.clone();
        for p in out.rgba.chunks_exact_mut(4) {
            for c in &mut p[..3] {
                *c = (*c as f32 * factor).round().clamp(0.0, 255.0) as u8;
            }
        }
        out
    }
}

fn luma(p: [u8; 4]) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

// Shapes, by their distance from a point (negative inside), in pixels.

fn segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (px, py) = (p.0 - a.0, p.1 - a.1);
    let (bx, by) = (b.0 - a.0, b.1 - a.1);
    let t = ((px * bx + py * by) / (bx * bx + by * by).max(1e-6)).clamp(0.0, 1.0);
    ((px - bx * t).powi(2) + (py - by * t).powi(2)).sqrt()
}

fn rounded_box(p: (f32, f32), center: (f32, f32), half: (f32, f32), radius: f32) -> f32 {
    let (qx, qy) = ((p.0 - center.0).abs() - half.0 + radius, (p.1 - center.1).abs() - half.1 + radius);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius
}

impl Bitmap {
    /// Fills where `distance` is negative, with a soft edge one pixel wide.
    fn fill(&mut self, color: [u8; 3], distance: impl Fn((f32, f32)) -> f32) {
        for y in 0..self.height {
            for x in 0..self.width {
                let d = distance((x as f32 + 0.5, y as f32 + 0.5));
                if d < 0.5 {
                    self.mix(x as i32, y as i32, [color[0], color[1], color[2], 255], 0.5 - d);
                }
            }
        }
    }

    /// Draws the line where `distance` is zero, `width` pixels wide.
    fn stroke(&mut self, color: [u8; 3], width: f32, distance: impl Fn((f32, f32)) -> f32) {
        self.fill(color, |p| distance(p).abs() - width * 0.5);
    }
}

// ---------------------------------------------------------------------------------------------
// Lettering from the game's message font
// ---------------------------------------------------------------------------------------------

/// The game's message font at one scale.
#[derive(Clone)]
struct Letters {
    font: BitmapFont,
    /// How many times the font's own size the sheets used are (the HD pack's are 4).
    scale: u32,
    /// The rows a capital letter covers in a cell, in sheet pixels.
    cap: (u32, u32),
}

/// Coverage of some text, cropped to its ink across, with where its capitals' rows are.
struct Mask {
    width: u32,
    height: u32,
    coverage: Vec<u8>,
}

impl Letters {
    fn new(font: &BitmapFont, hd: bool) -> Letters {
        let scale = if hd && font.sheets.iter().all(|s| s.hd.is_some()) { sb4_hd::SCALE } else { 1 };
        // Of each sheet only the pixels this scale is drawn from are kept: the font's own, or
        // the HD pack's copy of them (sixteen times as many), not both for each scale.
        let sheets = font
            .sheets
            .iter()
            .map(|s| match scale {
                1 => Sheet { width: s.width, height: s.height, rgba: s.rgba.clone(), hd: None },
                _ => Sheet { width: s.width, height: s.height, rgba: Vec::new(), hd: s.hd.clone() },
            })
            .collect();
        let font = BitmapFont {
            name: font.name.clone(),
            cell_height: font.cell_height,
            cell_width: font.cell_width,
            baseline: font.baseline,
            line_feed: font.line_feed,
            height: font.height,
            sheets,
            glyphs: font.glyphs.clone(),
            fallback: font.fallback.clone(),
        };
        let mut letters = Letters { cap: (0, font.cell_height * scale), font, scale };
        // The rows of a capital H: every label is sized and centred by them.
        if let Some(h) = letters.line("H") {
            let rows: Vec<u32> = (0..h.height).filter(|&y| (0..h.width).any(|x| h.coverage[(y * h.width + x) as usize] >= 96)).collect();
            if let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) {
                letters.cap = (top, bottom + 1);
            }
        }
        letters
    }

    /// One line of text, a whole cell high.
    fn line(&self, text: &str) -> Option<Mask> {
        let s = self.scale;
        let height = self.font.cell_height * s;
        let advance: i32 = text.chars().filter_map(|c| self.font.glyphs.get(&c)).map(|g| g.advance).sum();
        let width = (advance.max(0) as u32 + self.font.cell_width) * s;
        let mut coverage = vec![0u8; (width * height) as usize];
        let mut pen = 0i32;
        let mut drawn = false;
        for ch in text.chars() {
            let Some(glyph) = self.font.glyphs.get(&ch) else { continue };
            let sheet = self.font.sheets.get(glyph.sheet as usize)?;
            let (pixels, stride) = match (&sheet.hd, s) {
                (Some((w, _, pixels)), 4) => (pixels.as_slice(), *w),
                _ => (sheet.rgba.as_slice(), sheet.width),
            };
            for y in 0..height {
                for x in 0..glyph.width * s {
                    let i = (((glyph.y * s + y) * stride + glyph.x * s + x) * 4) as usize;
                    let Some(p) = pixels.get(i..i + 4) else { continue };
                    // White with alpha in a one-channel sheet; brightness tells lettering from
                    // a dark outline in a two-channel one.
                    let c = p[3] as u32 * p[0].max(p[1]).max(p[2]) as u32 / 255;
                    let to_x = (pen + glyph.left) * s as i32 + x as i32;
                    if to_x >= 0 && (to_x as u32) < width {
                        let slot = &mut coverage[(y * width + to_x as u32) as usize];
                        *slot = (*slot).max(c as u8);
                    }
                }
            }
            pen += glyph.advance;
            drawn = true;
        }
        if !drawn {
            return None;
        }
        // Crop to the ink across.
        let inked = |x: u32| (0..height).any(|y| coverage[(y * width + x) as usize] >= 32);
        let x0 = (0..width).find(|&x| inked(x))?;
        let x1 = (0..width).rev().find(|&x| inked(x))? + 1;
        let cropped: Vec<u8> = (0..height).flat_map(|y| coverage[(y * width + x0) as usize..(y * width + x1) as usize].to_vec()).collect();
        Some(Mask { width: x1 - x0, height, coverage: cropped })
    }

    /// Writes `text` on `to`, its capitals `cap_height` pixels tall and centred on `center`,
    /// made smaller if it would be wider than `max_width`. Returns the height used.
    fn write(&self, to: &mut Bitmap, text: &str, center: (f32, f32), cap_height: f32, max_width: f32, ink: [u8; 3]) -> f32 {
        let Some(mask) = self.line(text) else { return 0.0 };
        let cap = (self.cap.1 - self.cap.0).max(1) as f32;
        let k = (cap_height / cap).min(max_width / mask.width as f32);
        let (w, h) = ((mask.width as f32 * k).round().max(1.0) as u32, (mask.height as f32 * k).round().max(1.0) as u32);
        let as_picture = Bitmap {
            width: mask.width,
            height: mask.height,
            rgba: mask.coverage.iter().flat_map(|&c| [ink[0], ink[1], ink[2], c]).collect(),
        };
        let small = as_picture.resized(w, h);
        let cap_center = (self.cap.0 + self.cap.1) as f32 * 0.5 * k;
        to.lay(&small, (center.0 - w as f32 * 0.5).round() as i32, (center.1 - cap_center).round() as i32);
        cap * k
    }
}

// ---------------------------------------------------------------------------------------------
// The game's art, and the pictures built from it
// ---------------------------------------------------------------------------------------------

/// One cell of the picture font: the art in it, and where a line of text puts it.
#[derive(Clone)]
struct Cell {
    /// The whole cell.
    picture: Bitmap,
    /// The part of the cell's width the game draws.
    glyph_width: u32,
}

/// A button of the game's with its letter taken off, cropped to its art, and where the letter
/// was: its centre and its capitals' height.
#[derive(Clone)]
struct Blank {
    art: Bitmap,
    center: (f32, f32),
    cap: f32,
}

/// Which way a letter's place is filled in from what is beside it.
#[derive(Clone, Copy)]
enum Fill {
    /// From the left and right: for art shaded top to bottom.
    Across,
    /// From above and below: for a sign that runs across.
    Down,
}

/// The game's art the prompts are built from, at one size: the game's own (`scale` 1) or the
/// HD texture pack's copies (`scale` 4).
pub struct Art {
    scale: u32,
    cell: (u32, u32),
    cells: HashMap<Wii, Cell>,
    round: Blank,
    key: Blank,
    trigger: Blank,
    letters: Letters,
    /// The colour of the game's own letters on its buttons.
    ink: [u8; 3],
    /// The pictures made so far: by what they show, and whether for a line of its own (see
    /// [`Art::hint`]).
    made: Mutex<HashMap<(Symbol, bool), Bitmap>>,
}

const WHITE: [u8; 3] = [246, 247, 250];
const OUTLINE: [u8; 3] = [0, 0, 0];
/// A Steam Controller's trackpads in its picture: a shade under the body's white.
const TRACKPAD: [u8; 3] = [208, 214, 224];
/// The blue the game lights a D-pad arm with.
const LIT: [u8; 3] = [16, 160, 255];

/// The letters and shapes of the face buttons carry their pads' colours, toned to sit on the
/// game's pale buttons as its own grey letters do.
fn face_color(kind: PadKind, button: PadButton) -> Option<[u8; 3]> {
    Some(match (kind, button) {
        (PadKind::Xbox, PadButton::South) => [46, 140, 52],
        (PadKind::Xbox, PadButton::East) => [196, 52, 44],
        (PadKind::Xbox, PadButton::West) => [38, 104, 204],
        (PadKind::Xbox, PadButton::North) => [196, 136, 0],
        (PadKind::PlayStation, PadButton::South) => [62, 104, 200],
        (PadKind::PlayStation, PadButton::East) => [204, 60, 60],
        (PadKind::PlayStation, PadButton::West) => [190, 84, 160],
        (PadKind::PlayStation, PadButton::North) => [38, 150, 124],
        _ => return None,
    })
}

/// What a key says on its cap: one or two short lines.
fn key_label(key: Key) -> (&'static str, Option<&'static str>) {
    use Key as K;
    let one = |text: &'static str| (text, None);
    match key {
        K::ArrowUp => one("\u{2191}"),
        K::ArrowDown => one("\u{2193}"),
        K::ArrowLeft => one("\u{2190}"),
        K::ArrowRight => one("\u{2192}"),
        K::Escape => one("Esc"),
        K::Backspace => one("Bksp"),
        K::CapsLock => one("Caps"),
        K::ShiftLeft => one("Shift"),
        K::ShiftRight => ("R", Some("Shift")),
        K::ControlLeft => one("Ctrl"),
        K::ControlRight => ("R", Some("Ctrl")),
        K::AltLeft => one("Alt"),
        K::AltRight => ("R", Some("Alt")),
        K::Insert => one("Ins"),
        K::Delete => one("Del"),
        K::PageUp => ("Pg", Some("Up")),
        K::PageDown => ("Pg", Some("Dn")),
        K::Numpad0 => ("Num", Some("0")),
        K::Numpad1 => ("Num", Some("1")),
        K::Numpad2 => ("Num", Some("2")),
        K::Numpad3 => ("Num", Some("3")),
        K::Numpad4 => ("Num", Some("4")),
        K::Numpad5 => ("Num", Some("5")),
        K::Numpad6 => ("Num", Some("6")),
        K::Numpad7 => ("Num", Some("7")),
        K::Numpad8 => ("Num", Some("8")),
        K::Numpad9 => ("Num", Some("9")),
        K::NumpadAdd => ("Num", Some("+")),
        K::NumpadSubtract => ("Num", Some("-")),
        K::NumpadMultiply => ("Num", Some("*")),
        K::NumpadDivide => ("Num", Some("/")),
        K::NumpadDecimal => ("Num", Some(".")),
        K::NumpadEnter => ("Num", Some("Enter")),
        // Letters, digits, F keys, Space, Enter, Tab, Home, End and punctuation: as labelled.
        other => one(other.label()),
    }
}

/// What a key says where there is room for one line: the one that tells it from the others.
fn small_label(key: Key) -> &'static str {
    match key_label(key) {
        ("Num" | "Pg" | "R", Some(which)) => which,
        (text, _) => text,
    }
}

impl Art {
    /// Builds the art from the game's picture font and message font; with `hd`, from the HD
    /// texture pack's copies of their sheets where both fonts have them. `None` when the
    /// picture font has not the buttons the prompts are built on.
    pub fn new(pictures: &BitmapFont, text: &BitmapFont, hd: bool) -> Option<Art> {
        let all_hd = |font: &BitmapFont| font.sheets.iter().all(|s| s.hd.is_some());
        let scale = if hd && all_hd(pictures) && all_hd(text) { sb4_hd::SCALE } else { 1 };
        let cell_size = (pictures.cell_width * scale, pictures.cell_height * scale);
        let cell_of = |wii: Wii| -> Option<Cell> {
            let glyph = pictures.glyphs.get(&wii.glyph())?;
            let sheet = pictures.sheets.get(glyph.sheet as usize)?;
            let (pixels, stride) = match (&sheet.hd, scale) {
                (Some((w, _, pixels)), 4) => (pixels.as_slice(), *w),
                _ => (sheet.rgba.as_slice(), sheet.width),
            };
            let picture = Bitmap::cut(pixels, stride, glyph.x * scale, glyph.y * scale, cell_size.0, cell_size.1)?;
            Some(Cell { picture, glyph_width: glyph.width * scale })
        };
        let mut cells = HashMap::new();
        for wii in Wii::ALL {
            cells.insert(wii, cell_of(wii)?);
        }
        // The second player's, where the font has them.
        for wii in Wii::SECOND {
            if let Some(cell) = cell_of(wii) {
                cells.insert(wii, cell);
            }
        }
        let blank = |wii: Wii, fill: Fill| blank(&cells[&wii].picture, scale, fill);
        let (round, _) = blank(Wii::Minus, Fill::Down)?;
        // The round buttons share their art; the 2 gives the size of a letter on one.
        let (two, two_ink) = blank(Wii::Two, Fill::Across)?;
        let round = Blank { cap: two.cap, ..round };
        let (key, _) = blank(Wii::Z, Fill::Across)?;
        let (trigger, _) = blank(Wii::B, Fill::Across)?;
        Some(Art {
            scale,
            cell: cell_size,
            cells,
            round,
            key,
            trigger,
            letters: Letters::new(text, scale == sb4_hd::SCALE),
            ink: two_ink,
            made: Mutex::new(HashMap::new()),
        })
    }

    /// How many times the game's own size this art is: 1, or 4 from the HD texture pack.
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// The size of a picture font cell at this scale.
    pub fn cell(&self) -> (u32, u32) {
        self.cell
    }

    /// Whether the picture font has a cell for `wii` (the second player's may be missing).
    pub fn has(&self, wii: Wii) -> bool {
        self.cells.contains_key(&wii)
    }

    /// The game's own picture of `wii`, cropped to its art.
    pub fn original(&self, wii: Wii) -> Bitmap {
        let cell = &self.cells[&wii].picture;
        cell.bounds().map_or_else(|| cell.clone(), |b| cell.crop(b))
    }

    /// The picture for `symbol`, cropped to its art, as wide at most as a picture font cell.
    pub fn symbol(&self, symbol: Symbol) -> Bitmap {
        self.made(symbol, false)
    }

    /// The picture for `symbol` where it stands by itself and not in a font cell (a menu's
    /// hint): a key with a word on it may be as wide as the word needs, so the word is larger.
    pub fn hint(&self, symbol: Symbol) -> Bitmap {
        self.made(symbol, matches!(symbol, Symbol::Input(InputBind::Key(_))))
    }

    fn made(&self, symbol: Symbol, roomy: bool) -> Bitmap {
        if let Some(made) = self.made.lock().unwrap_or_else(|e| e.into_inner()).get(&(symbol, roomy)) {
            return made.clone();
        }
        let picture = match (symbol, roomy) {
            (Symbol::Input(InputBind::Key(key)), true) => self.key(key_label(key), self.cell.0 * 2, 0.86),
            _ => self.draw(symbol),
        };
        self.made.lock().unwrap_or_else(|e| e.into_inner()).insert((symbol, roomy), picture.clone());
        picture
    }

    /// A picture font cell with `symbol` in the place of `wii`'s art: centred where that art
    /// is, and no wider than the part of the cell the game draws.
    pub fn cell_with(&self, wii: Wii, symbol: Symbol) -> Bitmap {
        let cell = &self.cells[&wii];
        let mut out = Bitmap::new(self.cell.0, self.cell.1);
        let mut picture = self.symbol(symbol);
        let room = (cell.glyph_width.min(self.cell.0).max(1), self.cell.1);
        if picture.width > room.0 || picture.height > room.1 {
            let k = (room.0 as f32 / picture.width as f32).min(room.1 as f32 / picture.height as f32);
            picture = picture.resized(((picture.width as f32 * k) as u32).max(1), ((picture.height as f32 * k) as u32).max(1));
        }
        // The second player's are centred where the A is: their cells hold other art.
        let placed = if wii.is_second() { self.cells.get(&Wii::A).unwrap_or(cell) } else { cell };
        let center = placed.picture.bounds().map_or((room.0 as f32 * 0.5, room.1 as f32 * 0.5), Bounds::center);
        let x = (center.0 - picture.width as f32 * 0.5).round().clamp(0.0, (room.0 - picture.width) as f32);
        let y = (center.1 - picture.height as f32 * 0.5).round().clamp(0.0, (room.1 - picture.height) as f32);
        out.lay(&picture, x as i32, y as i32);
        out
    }

    /// `symbol` as a whole picture of `width` by `height`, filling what `covered` of it the
    /// picture it replaces filled (a layout's button picture).
    pub fn picture_with(&self, symbol: Symbol, width: u32, height: u32, covered: Bounds) -> Bitmap {
        Self::fitted(&self.symbol(symbol), width, height, covered)
    }

    /// [`Art::picture_with`] where `symbol` stands for one push of a stick (on a card that shows
    /// which way to push): a pad's stick, which is drawn whole, gets an arrow the way it is
    /// pushed, as a headset's has; a key shows the way by itself.
    pub fn picture_pushed_with(&self, symbol: Symbol, width: u32, height: u32, covered: Bounds) -> Bitmap {
        use AxisDirection::{Negative, Positive};
        let way = match symbol {
            Symbol::Pad(_, GamepadBind::Axis(PadAxis::LeftStickX | PadAxis::RightStickX, Negative)) => Way::Left,
            Symbol::Pad(_, GamepadBind::Axis(PadAxis::LeftStickX | PadAxis::RightStickX, Positive)) => Way::Right,
            Symbol::Pad(_, GamepadBind::Axis(PadAxis::LeftStickY | PadAxis::RightStickY, Positive)) => Way::Up,
            Symbol::Pad(_, GamepadBind::Axis(PadAxis::LeftStickY | PadAxis::RightStickY, Negative)) => Way::Down,
            _ => return self.picture_with(symbol, width, height, covered),
        };
        Self::fitted(&self.pushed(&self.symbol(symbol), way), width, height, covered)
    }

    fn fitted(picture: &Bitmap, width: u32, height: u32, covered: Bounds) -> Bitmap {
        let mut out = Bitmap::new(width, height);
        if picture.width == 0 || picture.height == 0 {
            return out;
        }
        let k = (covered.width() as f32 / picture.width as f32).min(covered.height() as f32 / picture.height as f32);
        let fitted = picture.resized(((picture.width as f32 * k).round() as u32).max(1), ((picture.height as f32 * k).round() as u32).max(1));
        let center = covered.center();
        out.lay(&fitted, (center.0 - fitted.width as f32 * 0.5).round() as i32, (center.1 - fitted.height as f32 * 0.5).round() as i32);
        out
    }

    fn px(&self, at_scale_one: f32) -> f32 {
        at_scale_one * self.scale as f32
    }

    fn draw(&self, symbol: Symbol) -> Bitmap {
        match symbol {
            Symbol::Pad(kind, bind) => self.pad(kind, bind),
            Symbol::Input(InputBind::Key(key)) => self.key(key_label(key), self.cell.0, 0.62),
            Symbol::Input(InputBind::Mouse(button)) => self.mouse(button),
            Symbol::Stick(left) => self.stick(if left { "L" } else { "R" }),
            Symbol::Dpad => self.original(Wii::Dpad),
            Symbol::Cluster(keys) => self.cluster(keys),
            Symbol::PadItself(kind) => self.pad_itself(kind),
            Symbol::KeyboardItself => self.keyboard_itself(),
            Symbol::Vr(kind, input) => self.vr(kind, input),
            Symbol::Unbound => self.on_round(|art, to, center, cap| {
                art.letters.write(to, "?", center, cap, cap * 1.2, art.ink);
            }),
        }
    }

    /// A round button with something put where its letter goes: `mark` is given the picture,
    /// the letter's centre and the height of a capital.
    fn on_round(&self, mark: impl Fn(&Art, &mut Bitmap, (f32, f32), f32)) -> Bitmap {
        let mut out = self.round.art.clone();
        mark(self, &mut out, self.round.center, self.round.cap);
        out
    }

    fn pad(&self, kind: PadKind, bind: GamepadBind) -> Bitmap {
        use PadButton as B;
        let button = match bind {
            GamepadBind::Button(b) => b,
            GamepadBind::Axis(PadAxis::LeftZ, _) => B::LeftTrigger2,
            GamepadBind::Axis(PadAxis::RightZ, _) => B::RightTrigger2,
            GamepadBind::Axis(PadAxis::LeftStickX | PadAxis::LeftStickY, _) => return self.stick("L"),
            GamepadBind::Axis(_, _) => return self.stick("R"),
        };
        let ink = face_color(kind, button).unwrap_or(self.ink);
        let label = button.label_for(kind);
        match (kind, button) {
            (PadKind::Xbox | PadKind::Switch | PadKind::Steam, B::South | B::East | B::West | B::North) => self.on_round(|art, to, center, cap| {
                art.letters.write(to, label, center, cap, cap * 1.3, ink);
            }),
            (PadKind::PlayStation, B::South | B::East | B::West | B::North) => self.on_round(|art, to, center, cap| {
                // The four shapes, as plain outlines the weight of the game's letters.
                let (r, w) = (cap * 0.52, (cap * 0.17).max(art.px(1.4)));
                match button {
                    B::South => {
                        let d = r * 0.82;
                        to.stroke(ink, w, |p| {
                            segment(p, (center.0 - d, center.1 - d), (center.0 + d, center.1 + d))
                                .min(segment(p, (center.0 - d, center.1 + d), (center.0 + d, center.1 - d)))
                        });
                    }
                    B::East => to.stroke(ink, w, |p| ((p.0 - center.0).powi(2) + (p.1 - center.1).powi(2)).sqrt() - r),
                    B::West => to.stroke(ink, w, |p| rounded_box(p, center, (r * 0.86, r * 0.86), w * 0.3)),
                    _ => {
                        let top = (center.0, center.1 - r * 1.02);
                        let (left, right) = ((center.0 - r * 1.0, center.1 + r * 0.72), (center.0 + r * 1.0, center.1 + r * 0.72));
                        to.stroke(ink, w, |p| segment(p, top, left).min(segment(p, left, right)).min(segment(p, right, top)));
                    }
                }
            }),
            (_, B::LeftTrigger | B::RightTrigger) => self.key((label, None), self.cell.0, 0.62),
            // The buttons on the back, lettered as a Steam Controller's are (L4, R4, L5, R5).
            (_, B::LeftPaddle1 | B::RightPaddle1 | B::LeftPaddle2 | B::RightPaddle2) => self.key((label, None), self.cell.0, 0.62),
            // A trackpad's click, as a stick's is drawn: a PlayStation pad's one touchpad's "TP".
            (_, B::LeftPad | B::RightPad) => {
                let text = match (kind, button) {
                    (PadKind::PlayStation, B::LeftPad) => "TP",
                    (_, B::LeftPad) => "LP",
                    _ => "RP",
                };
                self.on_round(|art, to, center, cap| {
                    art.letters.write(to, text, center, cap * 0.74, cap * 1.5, art.ink);
                })
            }
            (_, B::LeftTrigger2 | B::RightTrigger2) => {
                let mut out = self.trigger.art.clone();
                let room = out.width as f32 - self.px(7.0);
                self.letters.write(&mut out, label, self.trigger.center, self.trigger.cap * 0.72, room, self.ink);
                out
            }
            (_, B::LeftThumb | B::RightThumb) => {
                let text = match (kind, button) {
                    (PadKind::Xbox | PadKind::Switch, B::LeftThumb) => "LS",
                    (PadKind::Xbox | PadKind::Switch, _) => "RS",
                    (PadKind::PlayStation | PadKind::Steam, B::LeftThumb) => "L3",
                    (PadKind::PlayStation | PadKind::Steam, _) => "R3",
                };
                self.on_round(|art, to, center, cap| {
                    art.letters.write(to, text, center, cap * 0.74, cap * 1.5, art.ink);
                })
            }
            (_, B::Start | B::Select) => self.on_round(|art, to, center, cap| {
                let (w, half) = ((cap * 0.15).max(art.px(1.2)), cap * 0.46);
                let bar = |to: &mut Bitmap, y: f32, half: f32| to.stroke(art.ink, w, |p| segment(p, (center.0 - half, y), (center.0 + half, y)));
                match (kind, button) {
                    // The Switch's plus and minus.
                    (PadKind::Switch, B::Start) => {
                        bar(to, center.1, half);
                        to.stroke(art.ink, w, |p| segment(p, (center.0, center.1 - half), (center.0, center.1 + half)));
                    }
                    (PadKind::Switch, _) => bar(to, center.1, half),
                    // Menu and Options: three lines.
                    (_, B::Start) => {
                        for row in [-1.0, 0.0, 1.0] {
                            bar(to, center.1 + row * cap * 0.3, half);
                        }
                    }
                    // View: two windows, one over the other.
                    (PadKind::Xbox | PadKind::Steam, _) => {
                        let side = cap * 0.3;
                        to.stroke(art.ink, w, |p| rounded_box(p, (center.0 + side * 0.4, center.1 + side * 0.4), (side, side * 0.8), w * 0.3));
                        to.fill(WHITE, |p| rounded_box(p, (center.0 - side * 0.4, center.1 - side * 0.4), (side + w * 0.5, side * 0.8 + w * 0.5), w * 0.3));
                        to.stroke(art.ink, w, |p| rounded_box(p, (center.0 - side * 0.4, center.1 - side * 0.4), (side, side * 0.8), w * 0.3));
                    }
                    // Create: a line with three rays over it.
                    (PadKind::PlayStation, _) => {
                        bar(to, center.1 + cap * 0.34, half * 0.8);
                        for lean in [-0.75f32, 0.0, 0.75] {
                            let from = (center.0 + lean * cap * 0.22, center.1 + cap * 0.08);
                            let to_point = (center.0 + lean * cap * 0.58, center.1 - cap * 0.42);
                            to.stroke(art.ink, w, |p| segment(p, from, to_point));
                        }
                    }
                }
            }),
            // The game's own HOME button for the pad's own.
            (_, B::Mode) => self.on_round(|art, to, center, cap| {
                let text = match kind {
                    PadKind::PlayStation => "PS",
                    PadKind::Switch => "H",
                    PadKind::Steam => "S",
                    PadKind::Xbox => "G",
                };
                art.letters.write(to, text, center, cap * if text.len() > 1 { 0.74 } else { 1.0 }, cap * 1.5, art.ink);
            }),
            (_, B::DPadUp) => self.original(Wii::DpadUp),
            (_, B::DPadDown) => self.original(Wii::DpadDown),
            // The game has the D-pad with its up arm lit: turned, it is the other two.
            (_, B::DPadRight) => self.original(Wii::DpadUp).turned(1),
            (_, B::DPadLeft) => self.original(Wii::DpadUp).turned(3),
        }
    }

    /// A key with `label` on it, widened for a long word up to `most` pixels across; a word's
    /// capitals are `word` of the height of a single letter's.
    fn key(&self, label: (&str, Option<&str>), most: u32, word: f32) -> Bitmap {
        let lines: Vec<&str> = std::iter::once(label.0).chain(label.1).collect();
        // The height of a capital: the Z's own for one letter, smaller for a word or two lines.
        let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1);
        let cap = self.key.cap * if lines.len() > 1 { 0.5 } else if longest > 1 { word } else { 1.0 };
        let edge = self.px(4.5);
        let wanted = lines
            .iter()
            .filter_map(|l| self.letters.line(l))
            .map(|m| m.width as f32 * cap / (self.letters.cap.1 - self.letters.cap.0).max(1) as f32)
            .fold(0.0, f32::max);
        let base = &self.key.art;
        let width = ((wanted + edge * 2.0).ceil() as u32).clamp(base.width, most.max(base.width));
        let mut out = widened(base, width);
        let center = (width as f32 * 0.5, self.key.center.1);
        let room = width as f32 - edge * 2.0;
        match lines.as_slice() {
            [one] => {
                self.letters.write(&mut out, one, center, cap, room, self.ink);
            }
            lines => {
                let step = cap * 1.45;
                for (i, line) in lines.iter().enumerate() {
                    let y = center.1 + (i as f32 - (lines.len() - 1) as f32 * 0.5) * step;
                    self.letters.write(&mut out, line, (center.0, y), cap, room, self.ink);
                }
            }
        }
        out
    }

    /// The game's stick with the letter of the stick it is on its cap.
    fn stick(&self, letter: &str) -> Bitmap {
        let mut out = self.original(Wii::Stick);
        let (w, h) = (out.width as f32, out.height as f32);
        self.letters.write(&mut out, letter, (w * 0.5, h * 0.36), h * 0.34, w * 0.5, self.ink);
        out
    }

    /// Four small keys as they lie on a keyboard: up over left, down and right.
    fn cluster(&self, keys: [Option<InputBind>; 4]) -> Bitmap {
        let small = |bind: Option<InputBind>| -> Bitmap {
            let full = match bind {
                Some(InputBind::Key(key)) => self.key((small_label(key), None), self.key.art.width, 0.62),
                Some(InputBind::Mouse(button)) => self.mouse(button),
                None => self.key.art.clone(),
            };
            let k = (self.cell.0 as f32 * 0.31 / full.width as f32).min(self.cell.1 as f32 * 0.46 / full.height as f32);
            full.resized(((full.width as f32 * k) as u32).max(1), ((full.height as f32 * k) as u32).max(1))
        };
        let [up, down, left, right] = keys.map(small);
        let gap = self.px(0.5).ceil() as u32;
        let column = up.width.max(down.width).max(left.width).max(right.width);
        let row = up.height.max(down.height).max(left.height).max(right.height);
        let mut out = Bitmap::new(column * 3 + gap * 2, row * 2 + gap);
        let place = |out: &mut Bitmap, key: &Bitmap, col: u32, line: u32| {
            let x = col * (column + gap) + (column - key.width) / 2;
            let y = line * (row + gap) + (row - key.height) / 2;
            out.lay(key, x as i32, y as i32);
        };
        place(&mut out, &up, 1, 0);
        place(&mut out, &left, 0, 1);
        place(&mut out, &down, 1, 1);
        place(&mut out, &right, 2, 1);
        out
    }

    /// A mouse with one of its buttons lit, as the game lights a D-pad arm.
    fn mouse(&self, button: MouseButton) -> Bitmap {
        let (w, h) = (self.px(19.0), self.px(27.0));
        let mut out = Bitmap::new(w.ceil() as u32, h.ceil() as u32);
        let line = self.px(1.7);
        let center = (w * 0.5, h * 0.5);
        let half = (w * 0.5 - line * 0.5, h * 0.5 - line * 0.5);
        let body = |p: (f32, f32)| rounded_box(p, center, half, half.0 * 0.96);
        out.fill(WHITE, body);
        let split = h * 0.42;
        let inside = |p: (f32, f32)| body(p) + line * 0.5;
        match button {
            MouseButton::Left => out.fill(LIT, |p| inside(p).max(p.1 - split).max(p.0 - center.0)),
            MouseButton::Right => out.fill(LIT, |p| inside(p).max(p.1 - split).max(center.0 - p.0)),
            _ => {}
        }
        out.stroke(OUTLINE, line, body);
        out.stroke(OUTLINE, line * 0.8, |p| segment(p, (line, split), (w - line, split)).max(body(p)));
        out.stroke(OUTLINE, line * 0.8, |p| segment(p, (center.0, line), (center.0, split)));
        let wheel = |p: (f32, f32)| rounded_box(p, (center.0, split * 0.52), (w * 0.1, split * 0.24), w * 0.1);
        match button {
            MouseButton::Middle => {
                out.fill(LIT, wheel);
                out.stroke(OUTLINE, line * 0.8, wheel);
            }
            MouseButton::Extra1 | MouseButton::Extra2 => {
                let digit = if button == MouseButton::Extra1 { "4" } else { "5" };
                self.letters.write(&mut out, digit, (center.0, h * 0.7), h * 0.26, w * 0.5, self.ink);
            }
            _ => {}
        }
        out
    }

    /// A gamepad, for "on the Nunchuk".
    fn pad_itself(&self, kind: PadKind) -> Bitmap {
        if kind == PadKind::Steam {
            return self.steam_pad_itself();
        }
        let (w, h) = (self.px(30.0), self.px(21.0));
        let mut out = Bitmap::new(w.ceil() as u32, h.ceil() as u32);
        let line = self.px(1.7);
        let body = |p: (f32, f32)| {
            let bar = rounded_box(p, (w * 0.5, h * 0.4), (w * 0.5 - line, h * 0.3), h * 0.26);
            let grip = |x: f32| rounded_box(p, (x, h * 0.62), (w * 0.15, h * 0.34), w * 0.14);
            bar.min(grip(w * 0.2)).min(grip(w * 0.8))
        };
        out.fill(WHITE, body);
        out.stroke(OUTLINE, line, body);
        let mark = line * 0.9;
        // The D-pad on the left, the face buttons on the right, the sticks where the kind has them.
        let cross = (w * 0.27, h * 0.36);
        let arm = w * 0.075;
        out.stroke(self.ink, mark, |p| {
            segment(p, (cross.0 - arm, cross.1), (cross.0 + arm, cross.1)).min(segment(p, (cross.0, cross.1 - arm), (cross.0, cross.1 + arm)))
        });
        for (dx, dy) in [(0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)] {
            let at = (w * 0.73 + dx * arm, h * 0.36 + dy * arm);
            out.fill(self.ink, |p| ((p.0 - at.0).powi(2) + (p.1 - at.1).powi(2)).sqrt() - mark * 0.55);
        }
        let sticks = if kind == PadKind::PlayStation { [(0.39, 0.56), (0.61, 0.56)] } else { [(0.4, 0.58), (0.6, 0.58)] };
        for (x, y) in sticks {
            out.stroke(self.ink, mark * 0.8, |p| ((p.0 - w * x).powi(2) + (p.1 - h * y).powi(2)).sqrt() - w * 0.05);
        }
        out
    }

    /// The Steam Controller itself, drawn as the other pads are, after Steam's own outline of
    /// it: a wide body whose underside arches up between its short grips, the D-pad and the
    /// face buttons at the top corners, the small sticks between them with the Steam button
    /// in the middle, and its two big square trackpads, turned a little outward, below.
    fn steam_pad_itself(&self) -> Bitmap {
        let (w, h) = (self.px(30.0), self.px(21.0));
        let mut out = Bitmap::new(w.ceil() as u32, h.ceil() as u32);
        let line = self.px(1.7);
        let round = |p: (f32, f32), at: (f32, f32), r: f32| ((p.0 - at.0).powi(2) + (p.1 - at.1).powi(2)).sqrt() - r;
        let body = |p: (f32, f32)| {
            let bar = rounded_box(p, (w * 0.5, h * 0.43), (w * 0.5 - line, h * 0.37), h * 0.25);
            let grip = |x: f32| rounded_box(p, (x, h * 0.7), (w * 0.14, h * 0.27 - line * 0.5), w * 0.13);
            let arch = round(p, (w * 0.5, h * 1.32), h * 0.5);
            bar.min(grip(w * 0.16)).min(grip(w * 0.84)).max(-arch)
        };
        out.fill(WHITE, body);
        out.stroke(OUTLINE, line, body);
        let mark = line * 0.85;
        // The trackpads first, under everything else: pale, outlined, each turned outward.
        let pad = w * 0.09;
        for (x, turn) in [(0.32_f32, -0.1_f32), (0.68, 0.1)] {
            let center = (w * x, h * 0.63);
            let (sin, cos) = turn.sin_cos();
            let square = move |p: (f32, f32)| {
                let (dx, dy) = (p.0 - center.0, p.1 - center.1);
                rounded_box((center.0 + dx * cos + dy * sin, center.1 - dx * sin + dy * cos), center, (pad, pad), pad * 0.3)
            };
            out.fill(TRACKPAD, square);
            out.stroke(self.ink, mark * 0.5, square);
        }
        let arm = w * 0.055;
        let cross = (w * 0.17, h * 0.27);
        out.stroke(self.ink, mark, |p| {
            segment(p, (cross.0 - arm, cross.1), (cross.0 + arm, cross.1)).min(segment(p, (cross.0, cross.1 - arm), (cross.0, cross.1 + arm)))
        });
        for (dx, dy) in [(0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)] {
            let at = (w * 0.83 + dx * arm, h * 0.27 + dy * arm);
            out.fill(self.ink, |p| round(p, at, mark * 0.5));
        }
        for x in [0.37, 0.63] {
            out.stroke(self.ink, mark * 0.6, |p| round(p, (w * x, h * 0.29), w * 0.045));
        }
        // The Steam button, where there are pixels enough for it to stand apart from the sticks.
        if self.scale > 1 {
            out.fill(self.ink, |p| round(p, (w * 0.5, h * 0.27), mark * 0.45));
        }
        out
    }

    /// An input of a VR headset's hand controllers of `kind`. The lettered buttons are the
    /// game's round button with their letter (an L before it for the Index's left A and B,
    /// which the right hand has too); a trigger is the game's B button and a grip its key, with
    /// the hand's letter; the stick is the game's stick with the hand's letter, with an arrow
    /// beside it when it is pushed one way, and the round button with LS or RS when pressed in;
    /// a trackpad is the round button with a ring on it, lit inside when pressed.
    fn vr(&self, kind: VrPad, input: VrInput) -> Bitmap {
        let letter = |hand: Hand| if hand == Hand::Left { "L" } else { "R" };
        let trackpad = matches!(kind, VrPad::Wand);
        let words = |text: &'static str| {
            self.on_round(|art, to, center, cap| {
                art.letters.write(to, text, center, cap * if text.len() > 1 { 0.74 } else { 1.0 }, cap * 1.5, art.ink);
            })
        };
        match input {
            VrInput::Primary(hand) | VrInput::Secondary(hand) => {
                let upper = matches!(input, VrInput::Secondary(_));
                match (kind, hand) {
                    (VrPad::Touch, Hand::Left) => words(if upper { "Y" } else { "X" }),
                    (VrPad::Index, Hand::Left) => words(if upper { "LB" } else { "LA" }),
                    (VrPad::Touch | VrPad::Index, Hand::Right) => words(if upper { "B" } else { "A" }),
                    // No lettered buttons: the trackpad's click, or a simple controller's one
                    // button, which is its trigger.
                    (VrPad::Wand | VrPad::Wmr, _) => self.trackpad(letter(hand), true),
                    (VrPad::Simple, _) => self.vr(kind, VrInput::Trigger(hand)),
                }
            }
            VrInput::Trigger(hand) => {
                let mut out = self.trigger.art.clone();
                let room = out.width as f32 - self.px(7.0);
                self.letters.write(&mut out, letter(hand), self.trigger.center, self.trigger.cap * 0.9, room, self.ink);
                out
            }
            VrInput::Grip(hand) => self.key((letter(hand), Some("Grip")), self.cell.0, 0.62),
            VrInput::Stick(hand) if trackpad => self.trackpad(letter(hand), false),
            VrInput::Stick(hand) => self.stick(letter(hand)),
            VrInput::Push(hand, way) => self.pushed(&self.vr(kind, VrInput::Stick(hand)), way),
            VrInput::StickClick(hand) if trackpad => self.trackpad(letter(hand), true),
            VrInput::StickClick(hand) => words(if hand == Hand::Left { "LS" } else { "RS" }),
            // Three lines, as a gamepad's menu button has.
            VrInput::Menu(_) => self.on_round(|art, to, center, cap| {
                let (w, half) = ((cap * 0.15).max(art.px(1.2)), cap * 0.46);
                for row in [-1.0, 0.0, 1.0] {
                    let y = center.1 + row * cap * 0.3;
                    to.stroke(art.ink, w, |p| segment(p, (center.0 - half, y), (center.0 + half, y)));
                }
            }),
            VrInput::Itself(hand) => self.hand_controller(letter(hand)),
        }
    }

    /// A trackpad: the game's round button with a ring on it and the hand's letter; pressed,
    /// the ring is lit inside as the game lights a D-pad's arm.
    fn trackpad(&self, letter: &str, pressed: bool) -> Bitmap {
        self.on_round(|art, to, center, cap| {
            let (r, w) = (cap * 0.74, (cap * 0.13).max(art.px(1.1)));
            let ring = |p: (f32, f32)| ((p.0 - center.0).powi(2) + (p.1 - center.1).powi(2)).sqrt() - r;
            if pressed {
                to.fill(LIT, ring);
            }
            to.stroke(art.ink, w, ring);
            art.letters.write(to, letter, center, cap * 0.78, cap * 1.1, if pressed { WHITE } else { art.ink });
        })
    }

    /// `base` (a stick or a trackpad) with an arrow beside it on the side it is pushed to, lit
    /// as the game lights a D-pad's arm.
    fn pushed(&self, base: &Bitmap, way: Way) -> Bitmap {
        let room = self.px(7.5).ceil() as u32;
        let (dx, dy) = match way {
            Way::Up => (0.0f32, -1.0f32),
            Way::Down => (0.0, 1.0),
            Way::Left => (-1.0, 0.0),
            Way::Right => (1.0, 0.0),
        };
        let across = dx != 0.0;
        let (width, height) = if across { (base.width + room, base.height) } else { (base.width, base.height + room) };
        let mut out = Bitmap::new(width, height);
        out.lay(base, if dx < 0.0 { room as i32 } else { 0 }, if dy < 0.0 { room as i32 } else { 0 });
        // The arrow's middle: half way into the room made for it.
        let middle = (
            if dx < 0.0 { room as f32 * 0.5 } else if dx > 0.0 { width as f32 - room as f32 * 0.5 } else { width as f32 * 0.5 },
            if dy < 0.0 { room as f32 * 0.5 } else if dy > 0.0 { height as f32 - room as f32 * 0.5 } else { height as f32 * 0.5 },
        );
        let (long, wide, line) = (self.px(2.7), self.px(5.0), self.px(1.3));
        // A triangle pointing along (dx, dy): inside all three of its sides.
        let tip = (middle.0 + dx * long, middle.1 + dy * long);
        let (sx, sy) = (-dy, dx);
        let a = (middle.0 - dx * long + sx * wide, middle.1 - dy * long + sy * wide);
        let b = (middle.0 - dx * long - sx * wide, middle.1 - dy * long - sy * wide);
        let side = |p: (f32, f32), from: (f32, f32), to: (f32, f32)| {
            let (ex, ey) = (to.0 - from.0, to.1 - from.1);
            let len = (ex * ex + ey * ey).sqrt().max(1e-6);
            ((p.0 - from.0) * ey - (p.1 - from.1) * ex) / len
        };
        // Wound so that the inside is negative on every side.
        let turn = side(tip, a, b).signum();
        let arrow = |p: (f32, f32)| (side(p, a, b) * -turn).max(side(p, b, tip) * -turn).max(side(p, tip, a) * -turn);
        out.fill(LIT, arrow);
        out.stroke(OUTLINE, line, arrow);
        out
    }

    /// A hand controller, for "on the Nunchuk" and a swing of the hand: a handle under a ring,
    /// with the hand's letter.
    fn hand_controller(&self, letter: &str) -> Bitmap {
        let (w, h) = (self.px(24.0), self.px(33.0));
        let mut out = Bitmap::new(w.ceil() as u32, h.ceil() as u32);
        let line = self.px(1.7);
        // The ring's middle line and half its thickness; its outline is half a line more, and
        // all of it is inside the picture, with a pixel to spare above.
        let (radius, thick) = (w * 0.5 - line * 2.1, line * 1.35);
        let hoop = (w * 0.5, radius + thick + line * 0.5 + self.px(1.0));
        let body = |p: (f32, f32)| {
            let ring = (((p.0 - hoop.0).powi(2) + (p.1 - hoop.1).powi(2)).sqrt() - radius).abs() - thick;
            let handle = rounded_box(p, (w * 0.5, h * 0.67), (w * 0.25, h * 0.33 - line), w * 0.2);
            ring.min(handle)
        };
        out.fill(WHITE, body);
        out.stroke(OUTLINE, line, body);
        // The stick on its face, and which hand's it is.
        let mark = line * 0.8;
        out.stroke(self.ink, mark, |p| ((p.0 - w * 0.5).powi(2) + (p.1 - h * 0.47).powi(2)).sqrt() - w * 0.085);
        self.letters.write(&mut out, letter, (w * 0.5, h * 0.77), h * 0.21, w * 0.4, self.ink);
        // Cropped to its art, as the other pictures are.
        match out.bounds() {
            Some(bounds) => out.crop(bounds),
            None => out,
        }
    }

    /// A keyboard: the game's key, wide, with rows of keys marked on it.
    fn keyboard_itself(&self) -> Bitmap {
        let width = (self.cell.0 as f32 * 0.86) as u32;
        let mut out = widened(&self.key.art, width.max(self.key.art.width));
        let (w, mark) = (out.width as f32, self.px(1.5));
        let center = self.key.center.1;
        for row in [-1.0f32, 0.0, 1.0] {
            let y = center + row * self.px(3.6);
            let count = if row > 0.5 { 1 } else { 5 };
            for i in 0..count {
                let (x0, x1) = if count == 1 {
                    (w * 0.3, w * 0.7)
                } else {
                    let x = w * (0.22 + 0.14 * i as f32);
                    (x - mark * 0.2, x + mark * 0.2)
                };
                out.stroke(self.ink, mark, |p| segment(p, (x0, y), (x1, y)));
            }
        }
        out
    }
}

/// Every prompt picture on one sheet, for looking at them: for each of the game's controls the
/// game's own picture, then what Xbox, PlayStation, Switch and keyboard prompts show for it under
/// `input`'s bindings and what each kind of VR hand controller shows; then the pictures of
/// inputs no default binding uses. Each is in a picture font cell, on a backdrop of the game's
/// message window colour.
pub fn sheet(art: &Art, input: &InputSettings) -> Bitmap {
    let mut styles = vec![
        Prompts::Wii,
        Prompts::Gamepad(PadKind::Xbox),
        Prompts::Gamepad(PadKind::PlayStation),
        Prompts::Gamepad(PadKind::Switch),
        Prompts::Gamepad(PadKind::Steam),
        Prompts::KeyboardMouse,
    ];
    styles.extend(VrPad::ALL.map(Prompts::Vr));
    let mut cells: Vec<Bitmap> = Vec::new();
    for wii in Wii::ALL {
        for &prompts in &styles {
            cells.push(match symbol(wii, prompts, input) {
                Some(symbol) => art.cell_with(wii, symbol),
                None => art.cells[&wii].picture.clone(),
            });
        }
    }
    // The second player's, as each of those plays that player.
    for wii in Wii::SECOND.into_iter().filter(|&wii| art.has(wii)) {
        for &prompts in &styles {
            cells.push(match second_symbol(wii, prompts) {
                Some(symbol) => art.cell_with(wii, symbol),
                None => art.cells[&wii].picture.clone(),
            });
        }
    }
    let mut extra: Vec<Symbol> = Vec::new();
    for kind in [PadKind::Xbox, PadKind::PlayStation, PadKind::Switch, PadKind::Steam] {
        extra.extend(PadButton::ALL.iter().map(|&b| Symbol::Pad(kind, GamepadBind::Button(b))));
        extra.push(Symbol::Pad(kind, GamepadBind::Axis(PadAxis::RightStickX, AxisDirection::Positive)));
        extra.push(Symbol::PadItself(kind));
    }
    extra.extend(Key::ALL.iter().map(|&k| Symbol::Input(InputBind::Key(k))));
    extra.extend(MouseButton::ALL.iter().map(|&b| Symbol::Input(InputBind::Mouse(b))));
    extra.push(Symbol::KeyboardItself);
    extra.push(Symbol::Unbound);
    extra.extend(vr_symbols());
    cells.extend(extra.into_iter().map(|symbol| art.cell_with(Wii::A, symbol)));
    let columns = 16u32;
    let (cw, ch) = art.cell();
    let gap = art.scale * 3;
    let rows = (cells.len() as u32).div_ceil(columns);
    let mut out = Bitmap::new(columns * (cw + gap) + gap, rows * (ch + gap) + gap);
    for p in out.rgba.chunks_exact_mut(4) {
        p.copy_from_slice(&[24, 96, 150, 255]);
    }
    for (i, cell) in cells.iter().enumerate() {
        let (col, row) = (i as u32 % columns, i as u32 / columns);
        out.lay(cell, (gap + col * (cw + gap)) as i32, (gap + row * (ch + gap)) as i32);
    }
    out
}

/// Every picture a kind of VR hand controller has, each once: what it shows for the game's
/// controls and for the port's menus, and both hands' controllers.
pub fn vr_symbols() -> Vec<Symbol> {
    let mut all: Vec<Symbol> = Vec::new();
    for kind in VrPad::ALL {
        let inputs = Action::ALL.into_iter().filter_map(move |action| kind.shown(action));
        let more = [kind.menu(true), kind.menu(false), VrInput::Itself(Hand::Left), VrInput::Itself(Hand::Right)];
        let wholes = [Hand::Left, Hand::Right].map(VrInput::Stick).into_iter().filter(move |_| kind != VrPad::Simple);
        for input in inputs.chain(more).chain(wholes) {
            let symbol = Symbol::Vr(kind, input);
            if !all.contains(&symbol) {
                all.push(symbol);
            }
        }
    }
    all
}

/// A button's art made `width` wide by drawing its middle column out: the ends stay as they are.
fn widened(art: &Bitmap, width: u32) -> Bitmap {
    if width <= art.width || art.width < 3 {
        return art.clone();
    }
    let mut out = Bitmap::new(width, art.height);
    let (left, right) = (art.width / 2, art.width - art.width / 2);
    for y in 0..art.height {
        for x in 0..width {
            let from = if x < left {
                x
            } else if x >= width - right {
                art.width - (width - x)
            } else {
                left
            };
            out.set(x, y, art.at(from, y));
        }
    }
    out
}

/// Takes the letter off a button: the dark texels well inside its art are filled in from what
/// is beside them. Returns the blank button cropped to its art with where the letter was, and
/// the letter's colour.
fn blank(cell: &Bitmap, scale: u32, fill: Fill) -> Option<(Blank, [u8; 3])> {
    let bounds = cell.bounds()?;
    let mut art = cell.crop(bounds);
    let (w, h) = (art.width as i32, art.height as i32);
    let solid = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && art.at(x as u32, y as u32)[3] >= 200;
    // Well inside: this far from the outline and from anything see-through.
    let reach = 4 * scale as i32;
    let step = scale as i32;
    let inner = |x: i32, y: i32| (-reach..=reach).step_by(step as usize).all(|dy| (-reach..=reach).step_by(step as usize).all(|dx| solid(x + dx, y + dy)));
    let mut letter = vec![false; (w * h) as usize];
    let mut ink = [0u32; 4];
    let mut found: Option<Bounds> = None;
    for y in 0..h {
        for x in 0..w {
            let p = art.at(x as u32, y as u32);
            if luma(p) < 112.0 && inner(x, y) {
                letter[(y * w + x) as usize] = true;
                let b = found.get_or_insert(Bounds { x0: x as u32, y0: y as u32, x1: x as u32 + 1, y1: y as u32 + 1 });
                b.x0 = b.x0.min(x as u32);
                b.y0 = b.y0.min(y as u32);
                b.x1 = b.x1.max(x as u32 + 1);
                b.y1 = b.y1.max(y as u32 + 1);
                if luma(p) < 84.0 {
                    for c in 0..3 {
                        ink[c] += p[c] as u32;
                    }
                    ink[3] += 1;
                }
            }
        }
    }
    let found = found?;
    // The letter's soft edge goes with it.
    let grow = if scale > 1 { scale as i32 } else { 1 };
    let mut mask = letter.clone();
    for y in 0..h {
        for x in 0..w {
            if letter[(y * w + x) as usize] {
                for dy in -grow..=grow {
                    for dx in -grow..=grow {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx >= 0 && ny >= 0 && nx < w && ny < h {
                            mask[(ny * w + nx) as usize] = true;
                        }
                    }
                }
            }
        }
    }
    // Each run of the mask along the fill's direction is blended between its two ends.
    let (lines, length) = match fill {
        Fill::Across => (h, w),
        Fill::Down => (w, h),
    };
    let place = |line: i32, along: i32| match fill {
        Fill::Across => (along as u32, line as u32),
        Fill::Down => (line as u32, along as u32),
    };
    for line in 0..lines {
        let mut along = 0;
        while along < length {
            let (x, y) = place(line, along);
            if !mask[(y * w as u32 + x) as usize] {
                along += 1;
                continue;
            }
            let start = along;
            while along < length && {
                let (x, y) = place(line, along);
                mask[(y * w as u32 + x) as usize]
            } {
                along += 1;
            }
            let before = (start > 0).then(|| place(line, start - 1));
            let after = (along < length).then(|| place(line, along));
            let (a, b) = match (before, after) {
                (Some(a), Some(b)) => (art.at(a.0, a.1), art.at(b.0, b.1)),
                (Some(a), None) | (None, Some(a)) => (art.at(a.0, a.1), art.at(a.0, a.1)),
                (None, None) => continue,
            };
            let run = (along - start) as f32;
            for i in start..along {
                let t = (i - start + 1) as f32 / (run + 1.0);
                let (x, y) = place(line, i);
                let mut p = [0u8; 4];
                for c in 0..4 {
                    p[c] = (a[c] as f32 + (b[c] as f32 - a[c] as f32) * t).round() as u8;
                }
                art.set(x, y, p);
            }
        }
    }
    let ink = if ink[3] > 0 { [(ink[0] / ink[3]) as u8, (ink[1] / ink[3]) as u8, (ink[2] / ink[3]) as u8] } else { [56, 56, 60] };
    Some((Blank { art, center: found.center(), cap: found.height() as f32 }, ink))
}

/// Fonts drawn for tests, in place of the game's, for this crate's tests and the renderer's.
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    use super::*;
    use sb4_formats::brfnt::{Glyph, Sheet};

    /// A picture font and a message font drawn for the test: round buttons with a dark letter
    /// block, a key, a trigger, a stick, D-pads; letters as solid blocks of differing widths.
    /// With `hd`, each sheet has a copy four times the size.
    pub fn test_fonts(hd: bool) -> (BitmapFont, BitmapFont) {
        fn font(cell: (u32, u32), chars: &[char], draw: impl Fn(char, &mut Bitmap), hd: bool) -> BitmapFont {
            let columns = 4u32;
            let rows = (chars.len() as u32).div_ceil(columns);
            let (width, height) = (columns * (cell.0 + 1) + 1, rows * (cell.1 + 1) + 1);
            let mut sheet = Bitmap::new(width, height);
            let mut glyphs = HashMap::new();
            for (i, &ch) in chars.iter().enumerate() {
                let (x, y) = ((i as u32 % columns) * (cell.0 + 1) + 1, (i as u32 / columns) * (cell.1 + 1) + 1);
                let mut picture = Bitmap::new(cell.0, cell.1);
                draw(ch, &mut picture);
                sheet.lay(&picture, x as i32, y as i32);
                glyphs.insert(ch, Glyph { sheet: 0, x, y, left: 0, width: cell.0 - 2, advance: cell.0 as i32 - 1 });
            }
            let big = hd.then(|| {
                let big = sheet.resized(width * 4, height * 4);
                (big.width, big.height, big.rgba)
            });
            BitmapFont {
                name: "test".into(),
                cell_height: cell.1,
                cell_width: cell.0,
                baseline: cell.1 as i32 - 4,
                line_feed: cell.1 as i32,
                height: cell.1,
                sheets: vec![Sheet { width, height, rgba: sheet.rgba, hd: big }],
                glyphs,
                fallback: None,
            }
        }
        let wii: Vec<char> = Wii::ALL.iter().chain(&Wii::SECOND).map(|w| w.glyph()).collect();
        let pictures = font(
            (36, 35),
            &wii,
            |ch, to| {
                let center = (17.0, 17.0);
                let shape = |p: (f32, f32)| match ch {
                    'I' => rounded_box(p, center, (12.0, 10.0), 3.0),
                    '1' => rounded_box(p, center, (10.0, 13.0), 3.0),
                    'C' | 'y' | 'z' => rounded_box(p, center, (12.0, 4.0), 1.0).min(rounded_box(p, center, (4.0, 12.0), 1.0)),
                    _ => ((p.0 - center.0).powi(2) + (p.1 - center.1).powi(2)).sqrt() - 13.0,
                };
                to.fill([200, 210, 220], shape);
                to.stroke(OUTLINE, 1.6, shape);
                match ch {
                    // The stick, D-pads, Remote and Nunchuk have no letter.
                    '?' | 'C' | '3' | '4' => {}
                    'y' => to.fill(LIT, |p| rounded_box(p, (17.0, 9.0), (3.0, 3.0), 0.5)),
                    'z' => to.fill(LIT, |p| rounded_box(p, (17.0, 25.0), (3.0, 3.0), 0.5)),
                    // A sign across for the minus, a letter block for the others.
                    'G' => to.fill([50, 50, 54], |p| rounded_box(p, center, (6.0, 1.5), 0.5)),
                    _ => to.fill([50, 50, 54], |p| rounded_box(p, center, (3.5, 5.5), 0.5)),
                }
            },
            hd,
        );
        let letters: Vec<char> = ('A'..='Z').chain('a'..='z').chain('0'..='9').chain("?+-*/.\u{2190}\u{2191}\u{2192}\u{2193}".chars()).collect();
        let text = font(
            (26, 32),
            &letters,
            |ch, to| {
                // Capitals and digits from row 6 to row 24; small letters start lower.
                let top = if ch.is_ascii_lowercase() { 12.0 } else { 6.0 };
                let wide = 4.0 + (ch as u32 % 5) as f32;
                to.fill([255, 255, 255], |p| rounded_box(p, (12.0, (top + 24.0) * 0.5), (wide, (24.0 - top) * 0.5), 0.5));
            },
            hd,
        );
        (pictures, text)
    }

    pub fn test_art(hd: bool) -> Art {
        let (pictures, text) = test_fonts(hd);
        Art::new(&pictures, &text, hd).expect("the test fonts have every button")
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{test_art, test_fonts};
    use super::*;
    use sb4_settings::Slot;

    fn solid(b: &Bitmap) -> usize {
        b.rgba.chunks_exact(4).filter(|p| p[3] >= 128).count()
    }

    /// The lettering holds the font's own pixels or the HD pack's copy of them, whichever it
    /// draws from, and draws what it would from the whole font.
    #[test]
    fn letters_keep_only_the_sheets_they_draw_from() {
        let (_, text) = test_fonts(true);
        assert!(text.sheets.iter().all(|s| s.hd.is_some() && !s.rgba.is_empty()));
        for hd in [false, true] {
            let letters = Letters::new(&text, hd);
            assert_eq!(letters.scale, if hd { sb4_hd::SCALE } else { 1 });
            assert!(letters.font.sheets.iter().all(|s| s.hd.is_some() == hd && s.rgba.is_empty() == hd));
            let whole = Letters { font: text.clone(), ..letters.clone() };
            for line in ["H", "Ab1", "x+y?"] {
                let (kept, all) = (letters.line(line).unwrap(), whole.line(line).unwrap());
                assert_eq!((kept.width, kept.height, &kept.coverage), (all.width, all.height, &all.coverage), "{line} at scale {}", letters.scale);
            }
        }
        // A font without the pack's copies is drawn from its own pixels, asked for HD or not.
        let (_, plain) = test_fonts(false);
        let letters = Letters::new(&plain, true);
        assert_eq!(letters.scale, 1);
        assert!(letters.font.sheets.iter().all(|s| s.hd.is_none() && !s.rgba.is_empty()));
    }

    #[test]
    fn keys_drawn_small_side_by_side_are_told_apart() {
        for keys in [[Key::Numpad8, Key::Numpad5, Key::Numpad4, Key::Numpad6], [Key::PageUp, Key::PageDown, Key::Home, Key::End], [Key::ArrowUp, Key::ArrowDown, Key::ArrowLeft, Key::ArrowRight]] {
            let labels = keys.map(small_label);
            assert!((0..4).all(|i| !labels[..i].contains(&labels[i])), "{labels:?}");
        }
    }

    #[test]
    fn a_blanked_button_has_no_letter_and_keeps_its_shape() {
        let (pictures, _) = test_fonts(false);
        let glyph = pictures.glyphs[&'6'];
        let cell = Bitmap::cut(&pictures.sheets[0].rgba, pictures.sheets[0].width, glyph.x, glyph.y, 36, 35).unwrap();
        let dark = |b: &Bitmap| b.rgba.chunks_exact(4).filter(|p| p[3] >= 128 && luma([p[0], p[1], p[2], p[3]]) < 112.0).count();
        let (blank, ink) = blank(&cell, 1, Fill::Across).unwrap();
        let before = cell.crop(cell.bounds().unwrap());
        assert_eq!((blank.art.width, blank.art.height), (before.width, before.height));
        assert_eq!(solid(&blank.art), solid(&before), "the outline is untouched");
        // What dark is left is the outline; the letter block (7 by 11) is gone.
        assert!(dark(&before) - dark(&blank.art) >= 60, "{} {}", dark(&before), dark(&blank.art));
        assert!((blank.cap - 11.0).abs() <= 1.0, "{}", blank.cap);
        assert!((blank.center.0 - before.width as f32 * 0.5).abs() <= 1.0 && (blank.center.1 - before.height as f32 * 0.5).abs() <= 1.0);
        assert!(ink.iter().all(|&c| c < 84), "{ink:?}");
    }

    #[test]
    fn every_input_has_a_picture_that_fits_a_cell() {
        for hd in [false, true] {
            let art = test_art(hd);
            assert_eq!(art.scale(), if hd { 4 } else { 1 });
            let mut symbols: Vec<Symbol> = vec![Symbol::Stick(true), Symbol::Stick(false), Symbol::Dpad, Symbol::KeyboardItself, Symbol::Unbound];
            for kind in [PadKind::Xbox, PadKind::PlayStation, PadKind::Switch, PadKind::Steam] {
                symbols.push(Symbol::PadItself(kind));
                symbols.extend(PadButton::ALL.iter().map(|&b| Symbol::Pad(kind, GamepadBind::Button(b))));
                symbols.extend(PadAxis::ALL.iter().map(|&a| Symbol::Pad(kind, GamepadBind::Axis(a, AxisDirection::Positive))));
            }
            symbols.extend(Key::ALL.iter().map(|&k| Symbol::Input(InputBind::Key(k))));
            symbols.extend(MouseButton::ALL.iter().map(|&b| Symbol::Input(InputBind::Mouse(b))));
            let wasd = [Key::KeyW, Key::KeyS, Key::KeyA, Key::KeyD].map(|k| Some(InputBind::Key(k)));
            symbols.push(Symbol::Cluster(wasd));
            symbols.push(Symbol::Cluster([None, Some(InputBind::Mouse(MouseButton::Left)), None, None]));
            symbols.extend(vr_symbols());
            for symbol in symbols {
                let picture = art.symbol(symbol);
                assert!(picture.width > 0 && picture.height > 0, "{symbol:?}");
                assert!(solid(&picture) > (picture.width * picture.height / 5) as usize, "{symbol:?} is mostly empty");
                // In any cell it is whole: nothing is cut off at the cell's edge.
                for wii in [Wii::A, Wii::Z, Wii::Remote] {
                    let cell = art.cell_with(wii, symbol);
                    assert_eq!((cell.width, cell.height), art.cell());
                    let b = cell.bounds().unwrap_or_else(|| panic!("{symbol:?} left {wii:?}'s cell empty"));
                    assert!(b.x1 <= art.cells[&wii].glyph_width && b.y1 <= art.cell().1, "{symbol:?} in {wii:?}: {b:?}");
                }
                // Asked for again, it is the same picture.
                assert_eq!(art.symbol(symbol), picture);
            }
        }
    }

    #[test]
    fn pictures_differ_by_kind_and_by_input() {
        let art = test_art(false);
        let south = GamepadBind::Button(PadButton::South);
        let xbox = art.symbol(Symbol::Pad(PadKind::Xbox, south));
        let playstation = art.symbol(Symbol::Pad(PadKind::PlayStation, south));
        assert_ne!(xbox, playstation);
        // Both are the game's round button, the size of its own.
        let own = art.original(Wii::Two);
        for picture in [&xbox, &playstation] {
            assert_eq!((picture.width, picture.height), (own.width, own.height));
        }
        let mut seen = Vec::new();
        for button in [PadButton::South, PadButton::East, PadButton::West, PadButton::North] {
            for kind in [PadKind::Xbox, PadKind::PlayStation] {
                let picture = art.symbol(Symbol::Pad(kind, GamepadBind::Button(button)));
                assert!(!seen.contains(&picture), "{kind:?} {button:?} looks like another button");
                // The mark carries the pad's colour.
                let tint = face_color(kind, button).unwrap();
                let near = |p: &[u8]| (0..3).all(|c| (p[c] as i32 - tint[c] as i32).abs() <= 24);
                assert!(picture.rgba.chunks_exact(4).any(near), "{kind:?} {button:?} has none of its colour");
                seen.push(picture);
            }
        }
        // A Switch pad's letters go by where its buttons sit, in the font's own ink: its bottom
        // button is drawn as the Xbox pad's right one is lettered, and none looks like another.
        let switch = |button: PadButton| art.symbol(Symbol::Pad(PadKind::Switch, GamepadBind::Button(button)));
        let faces = [PadButton::South, PadButton::East, PadButton::West, PadButton::North].map(switch);
        for (i, face) in faces.iter().enumerate() {
            assert!(!seen.contains(face) && !faces[..i].contains(face), "Switch face button {i} looks like another button");
        }
        assert_eq!(PadButton::South.label_for(PadKind::Switch), PadButton::East.label_for(PadKind::Xbox));
        // Its plus and minus are a plus and a minus, not the Xbox pad's lines and windows.
        let (plus, minus) = (switch(PadButton::Start), switch(PadButton::Select));
        assert_ne!(plus, minus);
        for other in [PadKind::Xbox, PadKind::PlayStation] {
            assert_ne!(plus, art.symbol(Symbol::Pad(other, GamepadBind::Button(PadButton::Start))));
            assert_ne!(minus, art.symbol(Symbol::Pad(other, GamepadBind::Button(PadButton::Select))));
        }
        // A trigger is the trigger's shape, a bumper the key's, whichever way it is bound.
        let trigger = art.symbol(Symbol::Pad(PadKind::Xbox, GamepadBind::Button(PadButton::RightTrigger2)));
        assert_eq!(trigger, art.symbol(Symbol::Pad(PadKind::Xbox, GamepadBind::Axis(PadAxis::RightZ, AxisDirection::Positive))));
        assert_eq!((trigger.width, trigger.height), (art.trigger.art.width, art.trigger.art.height));
        assert_ne!(trigger, art.symbol(Symbol::Pad(PadKind::PlayStation, GamepadBind::Button(PadButton::RightTrigger2))));
        // The D-pad's arms: up and down are the game's own, left and right those turned.
        let arm = |b| art.symbol(Symbol::Pad(PadKind::Xbox, GamepadBind::Button(b)));
        assert_eq!(arm(PadButton::DPadUp), art.original(Wii::DpadUp));
        assert_eq!(arm(PadButton::DPadRight).turned(3), arm(PadButton::DPadUp));
        assert_ne!(arm(PadButton::DPadLeft), arm(PadButton::DPadRight));
        // A long word makes a wider key, never taller.
        let letter = art.symbol(Symbol::Input(InputBind::Key(Key::KeyE)));
        let word = art.symbol(Symbol::Input(InputBind::Key(Key::Space)));
        assert!(word.width > letter.width && word.height == letter.height, "{} {}", word.width, letter.width);
    }

    #[test]
    fn a_hand_controllers_pictures_tell_its_inputs_apart() {
        let art = test_art(false);
        let of = |kind, input| art.symbol(Symbol::Vr(kind, input));
        // Every picture of one kind of controller is its own.
        for kind in VrPad::ALL {
            let mine: Vec<(Symbol, Bitmap)> =
                vr_symbols().into_iter().filter(|s| matches!(s, Symbol::Vr(k, _) if *k == kind)).map(|s| (s, art.symbol(s))).collect();
            for (i, (a, picture)) in mine.iter().enumerate() {
                for (b, other) in &mine[i + 1..] {
                    // A simple controller's one button is its trigger, drawn as one.
                    let same_by_design = kind == VrPad::Simple && matches!((a, b), (Symbol::Vr(_, VrInput::Primary(_) | VrInput::Trigger(_)), Symbol::Vr(_, VrInput::Primary(_) | VrInput::Trigger(_))));
                    assert!(picture != other || same_by_design, "{a:?} and {b:?} look the same");
                }
            }
        }
        // Left and right, and the two buttons of a hand.
        assert_ne!(of(VrPad::Touch, VrInput::Trigger(Hand::Left)), of(VrPad::Touch, VrInput::Trigger(Hand::Right)));
        assert_ne!(of(VrPad::Touch, VrInput::Primary(Hand::Left)), of(VrPad::Index, VrInput::Primary(Hand::Left)));
        assert_eq!(of(VrPad::Touch, VrInput::Primary(Hand::Right)), of(VrPad::Index, VrInput::Primary(Hand::Right)));
        // A push is the stick with an arrow on the side pushed to: wider or taller by its room.
        let stick = of(VrPad::Touch, VrInput::Stick(Hand::Right));
        let (up, right) = (of(VrPad::Touch, VrInput::Push(Hand::Right, Way::Up)), of(VrPad::Touch, VrInput::Push(Hand::Right, Way::Right)));
        assert!(up.height > stick.height && up.width == stick.width, "{}x{} against {}x{}", up.width, up.height, stick.width, stick.height);
        assert!(right.width > stick.width && right.height == stick.height);
        let lit = |b: &Bitmap, x0: u32, x1: u32, y0: u32, y1: u32| (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| b.at(x, y)[..3] == LIT).count();
        assert!(lit(&up, 0, up.width, 0, up.height - stick.height) > 4, "the arrow is over the stick");
        assert_eq!(lit(&up, 0, up.width, up.height - stick.height, up.height), 0);
        let down = of(VrPad::Touch, VrInput::Push(Hand::Right, Way::Down));
        assert!(lit(&down, 0, down.width, stick.height, down.height) > 4, "the arrow is under the stick");
        // The hand controller is whole: its ring's outline closes over the top, and nothing of
        // it is cut by the picture's edge.
        for hd in [false, true] {
            let art = test_art(hd);
            let whole = art.symbol(Symbol::Vr(VrPad::Touch, VrInput::Itself(Hand::Left)));
            let middle = whole.width / 2;
            let top = (0..whole.height).find(|&y| whole.at(middle, y)[3] > 200).expect("something is drawn");
            assert!(whole.at(middle, top)[..3].iter().all(|&c| c < 90), "the ring's top is its outline, not its white cut open");
            assert!(top <= art.scale() * 2, "cropped to its art");
            let edge = |x: u32, y: u32| whole.at(x, y)[3] > 200 && whole.at(x, y)[..3].iter().all(|&c| c > 200);
            assert!(!(0..whole.width).any(|x| edge(x, 0)) && !(0..whole.height).any(|y| edge(0, y) || edge(whole.width - 1, y)), "no white reaches an edge");
        }
        // A wand's trackpad: pressed, it is lit.
        let (pad, press) = (of(VrPad::Wand, VrInput::Stick(Hand::Left)), of(VrPad::Wand, VrInput::StickClick(Hand::Left)));
        assert_eq!(lit(&pad, 0, pad.width, 0, pad.height), 0);
        assert!(lit(&press, 0, press.width, 0, press.height) > 20);
    }

    #[test]
    fn the_hd_pictures_are_the_same_four_times_the_size() {
        let (small, big) = (test_art(false), test_art(true));
        for symbol in [
            Symbol::Pad(PadKind::Xbox, GamepadBind::Button(PadButton::South)),
            Symbol::Pad(PadKind::PlayStation, GamepadBind::Button(PadButton::West)),
            Symbol::Input(InputBind::Key(Key::Space)),
            Symbol::Input(InputBind::Mouse(MouseButton::Left)),
        ] {
            let (a, b) = (small.symbol(symbol), big.symbol(symbol));
            assert!((b.width as i32 - a.width as i32 * 4).abs() <= 6, "{symbol:?}: {} against {}", b.width, a.width);
            assert!((b.height as i32 - a.height as i32 * 4).abs() <= 6, "{symbol:?}");
            // Shrunk to the small one's size it covers the same texels, give or take the edge.
            let shrunk = b.resized(a.width, a.height);
            let differ = a.rgba.chunks_exact(4).zip(shrunk.rgba.chunks_exact(4)).filter(|(p, q)| (p[3] >= 128) != (q[3] >= 128)).count();
            assert!(differ <= (a.width * a.height / 8) as usize, "{symbol:?}: {differ} texels differ");
        }
    }

    #[test]
    fn a_prompt_names_the_input_that_does_it() {
        let mut input = InputSettings::default();
        let xbox = Prompts::Gamepad(PadKind::Xbox);
        let south = GamepadBind::Button(PadButton::South);
        assert_eq!(symbol(Wii::A, xbox, &input), Some(Symbol::Pad(PadKind::Xbox, south)));
        assert_eq!(symbol(Wii::A, Prompts::Gamepad(PadKind::PlayStation), &input), Some(Symbol::Pad(PadKind::PlayStation, south)));
        assert_eq!(symbol(Wii::A, Prompts::KeyboardMouse, &input), Some(Symbol::Input(InputBind::Key(Key::Space))));
        assert_eq!(symbol(Wii::A, Prompts::Wii, &input), None);
        // "Shake the Wii Remote" is the spin's input.
        assert_eq!(symbol(Wii::Remote, xbox, &input), Some(Symbol::Pad(PadKind::Xbox, GamepadBind::Button(PadButton::West))));
        assert_eq!(symbol(Wii::Remote, Prompts::KeyboardMouse, &input), Some(Symbol::Input(InputBind::Mouse(MouseButton::Right))));
        // The stick and the D-pad as wholes, and "on the Nunchuk" as the device.
        assert_eq!(symbol(Wii::Stick, xbox, &input), Some(Symbol::Stick(true)));
        assert_eq!(symbol(Wii::Dpad, xbox, &input), Some(Symbol::Dpad));
        assert_eq!(symbol(Wii::Nunchuk, xbox, &input), Some(Symbol::PadItself(PadKind::Xbox)));
        assert_eq!(symbol(Wii::Nunchuk, Prompts::KeyboardMouse, &input), Some(Symbol::KeyboardItself));
        let wasd = [Key::KeyW, Key::KeyS, Key::KeyA, Key::KeyD].map(|k| Some(InputBind::Key(k)));
        assert_eq!(symbol(Wii::Stick, Prompts::KeyboardMouse, &input), Some(Symbol::Cluster(wasd)));
        // Rebound, the prompt follows; with only an alternate left, it shows that; with
        // nothing, it says so.
        input.gamepad.assign(Action::A, GamepadBind::Button(PadButton::North));
        assert_eq!(symbol(Wii::A, xbox, &input), Some(Symbol::Pad(PadKind::Xbox, GamepadBind::Button(PadButton::North))));
        input.gamepad.set(Action::A, None);
        assert_eq!(symbol(Wii::A, xbox, &input), Some(Symbol::Pad(PadKind::Xbox, GamepadBind::Button(PadButton::RightTrigger))));
        input.gamepad.set_slot(Action::A, Slot::Alt, None);
        assert_eq!(symbol(Wii::A, xbox, &input), Some(Symbol::Unbound));
        // − has no button of its own on a gamepad: what the game shows for it is the other pause
        // button, until the player gives it one.
        let start = Some(Symbol::Pad(PadKind::Xbox, GamepadBind::Button(PadButton::Start)));
        assert_eq!((action_symbol(Action::Minus, xbox, &input), action_symbol(Action::Plus, xbox, &input)), (start, start));
        input.gamepad.set(Action::Minus, Some(GamepadBind::Button(PadButton::LeftPaddle1)));
        assert_eq!(action_symbol(Action::Minus, xbox, &input), Some(Symbol::Pad(PadKind::Xbox, GamepadBind::Button(PadButton::LeftPaddle1))));
        // Movement put on the D-pad shows the D-pad; the camera on the right stick, that stick.
        for (action, button) in STICK.into_iter().zip([PadButton::DPadUp, PadButton::DPadDown, PadButton::DPadLeft, PadButton::DPadRight]) {
            input.gamepad.assign(action, GamepadBind::Button(button));
        }
        assert_eq!(symbol(Wii::Stick, xbox, &input), Some(Symbol::Dpad));
        let axes = [
            (PadAxis::RightStickY, AxisDirection::Positive),
            (PadAxis::RightStickY, AxisDirection::Negative),
            (PadAxis::RightStickX, AxisDirection::Negative),
            (PadAxis::RightStickX, AxisDirection::Positive),
        ];
        for (action, (axis, way)) in DPAD.into_iter().zip(axes) {
            input.gamepad.assign(action, GamepadBind::Axis(axis, way));
        }
        assert_eq!(symbol(Wii::Dpad, xbox, &input), Some(Symbol::Stick(false)));
        assert_eq!(symbol(Wii::DpadUp, xbox, &input), Some(Symbol::Pad(PadKind::Xbox, GamepadBind::Axis(PadAxis::RightStickY, AxisDirection::Positive))));
        // A headset's hand controllers: fixed inputs, by their kind, whatever is bound.
        let touch = Prompts::Vr(VrPad::Touch);
        assert_eq!(symbol(Wii::A, touch, &input), Some(Symbol::Vr(VrPad::Touch, VrInput::Primary(Hand::Right))));
        assert_eq!(symbol(Wii::B, touch, &input), Some(Symbol::Vr(VrPad::Touch, VrInput::Trigger(Hand::Right))));
        assert_eq!(symbol(Wii::C, touch, &input), Some(Symbol::Vr(VrPad::Touch, VrInput::Grip(Hand::Left))));
        assert_eq!(symbol(Wii::Stick, touch, &input), Some(Symbol::Vr(VrPad::Touch, VrInput::Stick(Hand::Left))));
        assert_eq!(symbol(Wii::Dpad, touch, &input), Some(Symbol::Vr(VrPad::Touch, VrInput::Stick(Hand::Right))));
        assert_eq!(symbol(Wii::DpadDown, touch, &input), Some(Symbol::Vr(VrPad::Touch, VrInput::Push(Hand::Right, Way::Down))));
        assert_eq!(symbol(Wii::Remote, touch, &input), Some(Symbol::Vr(VrPad::Touch, VrInput::Secondary(Hand::Right))));
        assert_eq!(symbol(Wii::Nunchuk, touch, &input), Some(Symbol::Vr(VrPad::Touch, VrInput::Itself(Hand::Left))));
        let wand = Prompts::Vr(VrPad::Wand);
        assert_eq!(symbol(Wii::Remote, wand, &input), Some(Symbol::Vr(VrPad::Wand, VrInput::Itself(Hand::Right))));
        assert_eq!(symbol(Wii::One, wand, &input), Some(Symbol::Unbound));
        assert_eq!(symbol(Wii::Stick, Prompts::Vr(VrPad::Simple), &input), Some(Symbol::Unbound));
        assert_eq!(menu_symbol(true, touch), Some(Symbol::Vr(VrPad::Touch, VrInput::Primary(Hand::Right))));
        assert_eq!(menu_symbol(false, touch), Some(Symbol::Vr(VrPad::Touch, VrInput::Secondary(Hand::Right))));
        assert_eq!(menu_symbol(false, wand), Some(Symbol::Vr(VrPad::Wand, VrInput::Menu(Hand::Right))));
        // The port's own menus: fixed buttons, by kind.
        assert_eq!(menu_symbol(true, Prompts::Gamepad(PadKind::PlayStation)), Some(Symbol::Pad(PadKind::PlayStation, south)));
        assert_eq!(menu_symbol(false, Prompts::KeyboardMouse), Some(Symbol::Input(InputBind::Key(Key::Escape))));
        assert_eq!(menu_symbol(true, Prompts::Wii), None);
    }

    #[test]
    fn the_second_players_pictures_show_that_players_fixed_inputs() {
        let input = InputSettings::default();
        let mouse = |b| Some(Symbol::Input(InputBind::Mouse(b)));
        assert_eq!(second_symbol(Wii::SecondA, Prompts::KeyboardMouse), mouse(MouseButton::Left));
        assert_eq!(second_symbol(Wii::SecondB, Prompts::KeyboardMouse), mouse(MouseButton::Right));
        assert_eq!(second_symbol(Wii::SecondShake, Prompts::KeyboardMouse), mouse(MouseButton::Middle));
        let ps = |b| Some(Symbol::Pad(PadKind::PlayStation, GamepadBind::Button(b)));
        let playstation = Prompts::Gamepad(PadKind::PlayStation);
        assert_eq!(second_symbol(Wii::SecondA, playstation), ps(PadButton::South));
        assert_eq!(second_symbol(Wii::SecondB, playstation), ps(PadButton::East));
        assert_eq!(second_symbol(Wii::SecondShake, playstation), ps(PadButton::West));
        // A headset's controllers show what they show for the first player.
        let touch = Prompts::Vr(VrPad::Touch);
        for (second, first) in [(Wii::SecondA, Wii::A), (Wii::SecondB, Wii::B), (Wii::SecondShake, Wii::Remote)] {
            assert_eq!(second_symbol(second, touch), symbol(first, touch, &input));
            // Never the first player's bindings, and nothing of the second player's for the first.
            assert_eq!(symbol(second, Prompts::Gamepad(PadKind::Xbox), &input), None);
            assert_eq!(second_symbol(first, touch), None);
            assert_eq!(second_symbol(second, Prompts::Wii), None);
        }
        // The game's message text names them by number: three of its picture font's glyphs no
        // text uses, none of them a first player's picture.
        assert_eq!(Wii::SECOND.map(Wii::number), [34, 22, 20]);
        for wii in Wii::SECOND {
            assert!(Wii::ALL.iter().all(|first| first.glyph() != wii.glyph()));
        }
        // Painted in their cells as the other pictures are.
        let art = test_art(false);
        assert!(Wii::SECOND.into_iter().all(|wii| art.has(wii)));
        let painted = art.cell_with(Wii::SecondA, second_symbol(Wii::SecondA, Prompts::KeyboardMouse).unwrap());
        assert_eq!((painted.width, painted.height), art.cell());
        assert!(painted.bounds().is_some());
    }
}
