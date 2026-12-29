//! The launcher's interface: how the game's text and pictures are drawn, and the controls
//! built from them. The game draws its own settings menu with the same controls.

pub mod text_field;
pub mod theme;
pub mod widgets;

use crate::assets::Sound;
use egui::{self, Color32, Id};
use std::cell::Cell;
use theme::{BoxKind, BoxStyle, Ink, Theme};

/// A menu move made on a gamepad: the D-pad or the right stick (a move a push), A to choose, B (or
/// Circle) to go back. The left stick does not move through the menus: it is for the game, and
/// for the stick test on Controls, where the right stick does not move through them either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Select,
    Back,
}

/// Where the interface sounds go: the launcher's own audio output, or nowhere.
pub trait Sounds {
    /// Plays `sound` at `level` (0.0 to 1.0).
    fn play(&self, sound: &Sound, level: f32);
}

/// Sounds that are never heard.
pub struct Silent;

impl Sounds for Silent {
    fn play(&self, _sound: &Sound, _level: f32) {}
}

/// Colours used to tint the game's pieces. The pieces themselves (frames, fills, marks) come
/// from the game files; these only say what colour each is drawn in. They follow the game's
/// title screen: deep night blue, with the gold and orange of its logo.
pub mod color {
    use egui::Color32;

    pub const TEXT: Color32 = Color32::from_rgb(44, 46, 54);
    pub const DIM: Color32 = Color32::from_rgb(96, 104, 120);
    pub const FAINT: Color32 = Color32::from_rgb(156, 162, 174);
    /// The logo's gold, and the orange of its "2".
    pub const GOLD: Color32 = Color32::from_rgb(255, 216, 72);
    pub const ORANGE: Color32 = Color32::from_rgb(255, 140, 26);
    pub const ORANGE_DEEP: Color32 = Color32::from_rgb(226, 78, 14);
    /// The line round a window: the blue of the first world's sky as the title strip shows it,
    /// a little lighter so the edge can be told from a dark desktop.
    pub const WINDOW_EDGE: Color32 = Color32::from_rgb(66, 98, 178);
    pub const ACCENT: Color32 = CHOSEN;
    pub const ON_ACCENT: Color32 = Color32::WHITE;
    pub const GOOD: Color32 = Color32::from_rgb(16, 160, 96);
    pub const WARN: Color32 = Color32::from_rgb(226, 120, 14);
    pub const BAD: Color32 = Color32::from_rgb(230, 90, 90);
    /// Dark edges around text.
    pub const INK: Color32 = Color32::from_rgb(12, 10, 34);
    /// The night-blue insides of panels, top and bottom.
    pub const NIGHT_TOP: Color32 = Color32::from_rgb(26, 38, 104);
    pub const NIGHT_BOTTOM: Color32 = Color32::from_rgb(9, 13, 46);
    /// Thin rules.
    pub const LINE: Color32 = Color32::from_rgba_premultiplied(70, 86, 150, 150);
    /// The inside of a panel, at its top and at its bottom.
    pub const PANEL_TOP: Color32 = Color32::from_rgb(250, 250, 250);
    pub const PANEL: Color32 = Color32::from_rgb(232, 237, 243);
    /// A field inside a panel, its edge, and both under the pointer.
    pub const FIELD: Color32 = Color32::from_rgb(218, 226, 236);
    pub const FIELD_EDGE: Color32 = Color32::from_rgb(176, 190, 208);
    pub const FIELD_HOT: Color32 = Color32::from_rgb(196, 234, 242);
    /// What is chosen: a setting's value, the menu bar.
    pub const CHOSEN: Color32 = Color32::from_rgb(0, 180, 180);
    /// The grey the game letters its white buttons in.
    pub const BUTTON_TEXT: Color32 = Color32::from_rgb(80, 80, 80);
    /// The slate the game letters its white information windows in.
    pub const PLATE_TEXT: Color32 = Color32::from_rgb(70, 80, 110);
    /// The cyan the game lights a pointed-at button with.
    pub const SHINE: Color32 = Color32::from_rgb(0, 255, 255);
    /// The grey of the game's dotted rules.
    pub const RULE: Color32 = Color32::from_rgb(200, 200, 200);
    /// Quiet lettering over the sky.
    pub const SKY_DIM: Color32 = Color32::from_rgb(194, 202, 228);
    /// The dark fade behind the menu column.
    pub const SHADE: Color32 = Color32::from_rgb(0, 13, 46);
}

/// Blends `a` towards `b` by `t` (0.0 to 1.0), channel by channel.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        f(a.r(), b.r()),
        f(a.g(), b.g()),
        f(a.b(), b.b()),
        f(a.a(), b.a()),
    )
}

/// Scales a colour's opacity by `alpha` (0.0 to 1.0).
pub fn fade(c: Color32, alpha: f32) -> Color32 {
    let a = alpha.clamp(0.0, 1.0);
    let f = |x: u8| (x as f32 * a).round() as u8;
    Color32::from_rgba_premultiplied(f(c.r()), f(c.g()), f(c.b()), f(c.a()))
}

/// The interface sounds: the game's own menu sound effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sfx {
    Hover,
    Select,
    Back,
    Play,
    /// A menu popping up over the game.
    Open,
}

/// Menu moves this frame, from the keyboard and the gamepad together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavInput {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub select: bool,
    pub back: bool,
}

impl NavInput {
    /// Reads the arrow keys, Enter (or Space) and Escape (or Backspace) from egui, and the
    /// gamepad's moves.
    pub fn read(ctx: &egui::Context, pad: &[Nav]) -> NavInput {
        let mut nav = ctx.input(|i| {
            use egui::Key;
            NavInput {
                up: i.key_pressed(Key::ArrowUp),
                down: i.key_pressed(Key::ArrowDown),
                left: i.key_pressed(Key::ArrowLeft),
                right: i.key_pressed(Key::ArrowRight),
                // Only a fresh press selects: a held key repeats, and the repeat would answer the
                // question that the first press has just opened.
                select: i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter | Key::Space, pressed: true, repeat: false, .. })),
                back: i.key_pressed(Key::Escape) || i.key_pressed(Key::Backspace),
            }
        });
        nav.add_pad(pad);
        nav
    }

    /// The gamepad's moves only: while a box is typed into, the keys are the text's.
    pub fn from_pad(pad: &[Nav]) -> NavInput {
        let mut nav = NavInput::default();
        nav.add_pad(pad);
        nav
    }

    fn add_pad(&mut self, pad: &[Nav]) {
        for n in pad {
            match n {
                Nav::Up => self.up = true,
                Nav::Down => self.down = true,
                Nav::Left => self.left = true,
                Nav::Right => self.right = true,
                Nav::Select => self.select = true,
                Nav::Back => self.back = true,
            }
        }
    }

    pub fn any(&self) -> bool {
        *self != NavInput::default()
    }
}

thread_local! {
    /// Whether the screens are a phone's (see [`phone`]).
    static PHONE: Cell<bool> = const { Cell::new(cfg!(target_os = "android")) };
    /// Whether keys or a gamepad did the last thing on a phone's screens (see [`by_finger`]).
    static BY_KEYS: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread's screens are a phone's or an Android handheld's: they are worked with
/// fingers (a page is dragged to scroll it), and what only a computer has is left out. So on
/// Android, and where [`set_phone`] asked for it: a test, or a look at them on a computer.
pub fn phone() -> bool {
    PHONE.with(Cell::get)
}

/// Draws this thread's screens as a phone's from now on (see [`phone`]), or as a computer's.
pub fn set_phone(on: bool) {
    PHONE.with(|phone| phone.set(on));
}

/// Whether a phone's screens are worked with a finger now, and not with keys or a gamepad: no row
/// is marked then as the one the keys are on, and no buttons are named that would do something.
pub fn by_finger() -> bool {
    phone() && !BY_KEYS.with(Cell::get)
}

/// Notes what this frame's input came from (see [`by_finger`]): `nav`, the moves of the keys and
/// the gamepad, or a finger put down. Called before anything of the frame is laid out.
pub fn note_hand(ctx: &egui::Context, nav: &NavInput) {
    if nav.any() {
        BY_KEYS.with(|keys| keys.set(true));
    } else if ctx.input(|i| i.pointer.any_pressed()) {
        BY_KEYS.with(|keys| keys.set(false));
    }
}

/// Sets egui up for fingers, on a phone (see [`phone`]): a tap may slip a little, and one beside
/// a control still finds it.
pub fn use_fingers(ctx: &egui::Context) {
    if !phone() {
        return;
    }
    ctx.options_mut(|options| options.input_options.max_click_dist = 10.0);
    ctx.style_mut(|style| style.interaction.interact_radius = 8.0);
}

/// How large a window is beside the 1180 x 720 points the screens are laid out for.
fn window_scale(screen: egui::Rect) -> f32 {
    (screen.height() / 720.0).min(screen.width() / 1180.0)
}

/// Whether `screen` is a phone's that is too small for a menu and its window side by side: one of
/// them has the whole of it then (see `settings::layout`). A tablet has room for both.
pub fn compact(screen: egui::Rect) -> bool {
    phone() && window_scale(screen) < 0.9
}

/// The interface scale for a window: 1.0 at 1180 x 720 points; on a small phone's screen, which
/// holds less, at 680 x 420.
pub fn interface_scale(screen: egui::Rect) -> f32 {
    if compact(screen) {
        return (screen.height() / 420.0).min(screen.width() / 680.0).clamp(0.7, 1.15);
    }
    window_scale(screen).clamp(0.7, 2.5)
}

/// Everything a control needs in order to draw itself and make a sound.
pub struct Cx<'a> {
    pub theme: &'a Theme,
    pub sounds: &'a dyn Sounds,
    /// Interface scale: 1.0 at a 720-point-tall window.
    pub s: f32,
    /// Seconds since the launcher started. What only moves (the sky, the logo's bob, a glow's
    /// pulse) goes by [`Cx::motion`] instead.
    pub time: f64,
    /// Menu moves this frame.
    pub nav: NavInput,
    /// The control the pointer was over last frame, to tell when it enters a new one.
    pub last_hovered: Option<Id>,
    pub hovered: Cell<Option<Id>>,
}

/// How loud each interface sound plays, and the shortest time between two of the same kind.
/// The game's menu sounds are mixed for a television across the room, so they play well
/// under full level here.
fn sfx_level(kind: Sfx) -> (f32, f64) {
    match kind {
        Sfx::Hover => (0.16, 0.09),
        Sfx::Select => (0.32, 0.12),
        Sfx::Back => (0.32, 0.12),
        Sfx::Play => (0.55, 0.5),
        Sfx::Open => (0.42, 0.4),
    }
}

thread_local! {
    /// When each kind of interface sound last played, and when any sound other than the hover
    /// tick last played.
    static LAST_SFX: Cell<([f64; 5], f64)> = const { Cell::new(([f64::MIN; 5], f64::MIN)) };
}

/// Whether a sound of `kind` may play at `now`, noting it if so: never the same kind twice
/// within its gap, and no hover tick on top of a louder sound just played.
fn sfx_allowed(kind: Sfx, now: f64) -> bool {
    LAST_SFX.with(|last| {
        let (mut times, mut loud) = last.get();
        let slot = kind as usize;
        let (_, gap) = sfx_level(kind);
        // A clock that went backwards (a new run in the same thread) starts afresh.
        if times[slot] > now || loud > now {
            times = [f64::MIN; 5];
            loud = f64::MIN;
        }
        if now - times[slot] < gap || (kind == Sfx::Hover && now - loud < 0.15) {
            return false;
        }
        times[slot] = now;
        if kind != Sfx::Hover {
            loud = now;
        }
        last.set((times, loud));
        true
    })
}

thread_local! {
    /// The clock what only moves is drawn by, where it is not the screen's own (see
    /// [`set_motion_clock`]).
    static MOTION: Cell<Option<f64>> = const { Cell::new(None) };
}

/// From now on, on this thread, what only moves (the sky, the logo's bob, a glow's pulse) is
/// drawn as at `time` (seconds), and not by [`Cx::time`]; with none, by `Cx::time` again. The
/// launcher sets it every frame: it holds it still while the game runs, so that nothing moves
/// on its window then. The game's own settings menu does not, and moves by its clock.
pub fn set_motion_clock(time: Option<f64>) {
    MOTION.with(|motion| motion.set(time));
}

/// The time what only moves is drawn at, on a screen drawn at `time`.
fn motion_at(time: f64) -> f64 {
    MOTION.with(Cell::get).unwrap_or(time)
}

/// Plays the interface sound of `kind` at `time` (seconds on the clock the screen is drawn by),
/// unless the look has none or one like it has only just played. For a sound that goes with
/// something happening to the screen as a whole, where there is no [`Cx`]: a menu popping up.
pub fn play_sfx(theme: &Theme, sounds: &dyn Sounds, kind: Sfx, time: f64) {
    let sound = match kind {
        Sfx::Hover => &theme.sounds.hover,
        Sfx::Select => &theme.sounds.select,
        Sfx::Back => &theme.sounds.back,
        Sfx::Play => &theme.sounds.play,
        Sfx::Open => &theme.sounds.open,
    };
    if let Some(sound) = sound {
        if sfx_allowed(kind, time) {
            sounds.play(sound, sfx_level(kind).0);
        }
    }
}

impl Cx<'_> {
    /// The time what only moves is drawn at: [`Cx::time`], unless [`set_motion_clock`] says
    /// otherwise. Not for anything that goes by the time (how long a prompt waits, when a
    /// screen changed): only for the look of what moves by itself.
    pub fn motion(&self) -> f64 {
        motion_at(self.time)
    }

    pub fn sfx(&self, kind: Sfx) {
        play_sfx(self.theme, self.sounds, kind, self.time);
    }

    /// Notes that the pointer is over `id`. Quiet: only menus and lists tick as the pointer
    /// moves through them (see [`Cx::hover_tick`]).
    pub fn hover(&self, id: Id) {
        self.hovered.set(Some(id));
    }

    /// [`Cx::hover`], with the hover tick when the pointer has just arrived on `id`.
    pub fn hover_tick(&self, id: Id) {
        self.hovered.set(Some(id));
        if self.last_hovered != Some(id) {
            self.sfx(Sfx::Hover);
        }
    }

    /// The game's system window as the game colours it: a white ring round its teal inside,
    /// over its own shadow moved down and right.
    pub fn panel_style(&self) -> BoxStyle {
        BoxStyle {
            kind: BoxKind::Window,
            rim: Color32::WHITE,
            top: color::CHOSEN,
            bottom: color::CHOSEN,
            edge: Color32::TRANSPARENT,
            shine: Color32::TRANSPARENT,
            shadow: Color32::from_black_alpha(100),
            shadow_offset: egui::vec2(5.0, 5.0) * self.s,
            corner: 22.0 * self.s,
        }
    }

    /// A box that holds text inside a panel: the game's galaxy name plate over its outline as
    /// a shadow. `hot` lays the outline over it in orange.
    pub fn field_style(&self, hot: bool) -> BoxStyle {
        let inside = if hot { color::FIELD_HOT } else { color::FIELD };
        BoxStyle {
            kind: BoxKind::Plate,
            rim: Color32::TRANSPARENT,
            top: inside,
            bottom: inside,
            edge: if hot {
                color::CHOSEN
            } else {
                Color32::TRANSPARENT
            },
            shine: Color32::TRANSPARENT,
            shadow: Color32::from_black_alpha(36),
            shadow_offset: egui::vec2(2.0, 2.0) * self.s,
            corner: 12.0 * self.s,
        }
    }

    /// A plate in one colour with no shadow, for bars and marks inside a panel.
    pub fn plate_style(&self, inside: Color32, corner: f32) -> BoxStyle {
        BoxStyle {
            kind: BoxKind::Plate,
            rim: Color32::TRANSPARENT,
            top: inside,
            bottom: inside,
            edge: Color32::TRANSPARENT,
            shine: Color32::TRANSPARENT,
            shadow: Color32::TRANSPARENT,
            shadow_offset: egui::Vec2::ZERO,
            corner,
        }
    }

    /// The game's select button, `height` tall: white with a blue rim over a shadow, as on
    /// its pause menu and system windows, with its cyan shine laid over it while `hot`.
    /// `primary` deepens the blue it fades to.
    pub fn button_style(&self, height: f32, primary: bool, hot: bool) -> BoxStyle {
        // The game has one button: white with a blue rim. A primary one ends in pale blue.
        let rim = Color32::from_rgb(0, 160, 255);
        let inside = Color32::WHITE;
        let shine = color::SHINE;
        let lower = if primary {
            Color32::from_rgb(170, 205, 240)
        } else {
            Color32::from_rgb(214, 230, 248)
        };
        BoxStyle {
            kind: BoxKind::Button,
            rim,
            top: inside,
            bottom: lower,
            edge: Color32::TRANSPARENT,
            shine: if hot {
                fade(shine, 0.35)
            } else {
                Color32::TRANSPARENT
            },
            shadow: Color32::from_black_alpha(60),
            shadow_offset: egui::vec2(0.0, 3.0) * self.s,
            corner: height * 0.5,
        }
    }

    /// The select button under the big menu's chosen item: white fading to the pale blue the
    /// game's lit buttons end in.
    pub fn menu_button_style(&self, height: f32) -> BoxStyle {
        let mut style = self.button_style(height, false, false);
        style.bottom = Color32::from_rgb(170, 205, 240);
        style
    }

    /// The button's shape in the game's cyan, drawn a little larger under it as its glow.
    pub fn glow_style(&self, height: f32, strength: f32) -> BoxStyle {
        let cyan = fade(color::SHINE, strength);
        let mut style = self.button_style(height, false, false);
        style.rim = cyan;
        style.top = cyan;
        style.bottom = cyan;
        style.shadow = Color32::TRANSPARENT;
        style
    }

    /// White lettering with the soft shadow the game's layouts put under their words, for the
    /// big menu over the sky.
    pub fn menu_ink(&self) -> Ink {
        Ink::plain(Color32::WHITE).shadowed(Color32::from_rgba_unmultiplied(0, 0, 64, 130))
    }

    /// The game's talk balloon, white inside its outline, for messages.
    pub fn balloon_style(&self) -> BoxStyle {
        BoxStyle {
            kind: BoxKind::Balloon,
            rim: Color32::TRANSPARENT,
            top: fade(Color32::WHITE, 0.94),
            bottom: fade(Color32::WHITE, 0.94),
            edge: Color32::TRANSPARENT,
            shine: Color32::TRANSPARENT,
            shadow: Color32::from_black_alpha(100),
            shadow_offset: egui::Vec2::ZERO,
            corner: 20.0 * self.s,
        }
    }

    /// Lettering for headings and menu items: gold fading to orange, with a dark edge.
    pub fn gold_ink(&self) -> Ink {
        Ink::gradient(Color32::from_rgb(255, 238, 140), color::ORANGE)
            .outlined(color::INK, 1.6 * self.s)
            .shadowed(Color32::from_black_alpha(120))
    }

    /// White lettering with a dark edge, for text over the sky.
    pub fn white_ink(&self) -> Ink {
        Ink::gradient(Color32::WHITE, Color32::from_rgb(214, 224, 255))
            .outlined(color::INK, 1.4 * self.s)
            .shadowed(Color32::from_black_alpha(110))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_helpers() {
        let black = Color32::from_rgb(0, 0, 0);
        let white = Color32::from_rgb(255, 255, 255);
        assert_eq!(mix(black, white, 0.0), black);
        assert_eq!(mix(black, white, 1.0), white);
        assert_eq!(mix(black, white, 0.5), Color32::from_rgb(128, 128, 128));
        assert_eq!(fade(white, 0.0), Color32::TRANSPARENT);
        assert_eq!(fade(white, 1.0), white);
        assert_eq!(fade(white, 0.5).a(), 128);
    }

    #[test]
    fn gamepad_moves_join_the_keyboard() {
        let ctx = egui::Context::default();
        let mut nav = NavInput::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            nav = NavInput::read(ctx, &[Nav::Down, Nav::Select]);
        });
        assert!(nav.down && nav.select && !nav.up && !nav.back);
        assert!(nav.any());
        assert!(!NavInput::default().any());
    }

    #[test]
    fn what_only_moves_goes_by_the_motion_clock_where_one_is_set() {
        // Each test runs on its own thread, so this starts from nothing: the screen's clock.
        assert_eq!(motion_at(12.5), 12.5);
        set_motion_clock(Some(3.0));
        assert_eq!((motion_at(12.5), motion_at(40.0)), (3.0, 3.0));
        set_motion_clock(None);
        assert_eq!(motion_at(12.5), 12.5);
    }

    #[test]
    fn a_phones_screen_holds_less_and_only_where_it_is_one() {
        let screen = |w, h| egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h));
        // (Each test runs on its own thread, and so sets its own.)
        assert!(!compact(screen(780.0, 360.0)));
        assert_eq!(interface_scale(screen(780.0, 360.0)), 0.7);
        set_phone(true);
        assert!(compact(screen(780.0, 360.0)) && compact(screen(960.0, 540.0)));
        assert!(interface_scale(screen(780.0, 360.0)) > 0.85, "large enough for a finger");
        // A tablet has the computer's screens.
        assert!(!compact(screen(1280.0, 800.0)));
        assert_eq!(interface_scale(screen(1180.0, 720.0)), 1.0);
    }

    #[test]
    fn sounds_do_not_pile_up() {
        // Each test runs on its own thread, so this starts from nothing.
        assert!(sfx_allowed(Sfx::Select, 10.0));
        assert!(!sfx_allowed(Sfx::Select, 10.05), "the same sound twice at once");
        assert!(!sfx_allowed(Sfx::Hover, 10.05), "a tick on top of a choice");
        assert!(sfx_allowed(Sfx::Hover, 10.2));
        assert!(!sfx_allowed(Sfx::Hover, 10.25), "ticks while sweeping across a menu");
        assert!(sfx_allowed(Sfx::Hover, 10.3));
        assert!(sfx_allowed(Sfx::Back, 10.31), "a different sound is not held back");
        assert!(sfx_allowed(Sfx::Select, 10.4));
        // Every sound plays well under full level.
        for kind in [Sfx::Hover, Sfx::Select, Sfx::Back, Sfx::Play, Sfx::Open] {
            assert!(sfx_level(kind).0 <= 0.6);
        }
        // A menu popping up is heard with whatever was pressed just before, and quiets the
        // tick of the row it opens on.
        assert!(sfx_allowed(Sfx::Open, 10.41));
        assert!(!sfx_allowed(Sfx::Open, 10.5), "opened, closed and opened again at once");
        assert!(!sfx_allowed(Sfx::Hover, 10.5));
    }
}
