//! A phone's touch screen: which finger is on which of the controls over the picture, or on the
//! picture itself, and what the game is told of it. (The settings menu hears fingers as the
//! mouse they also are.)

use super::{CURSOR, MENU_SHOWN, SCREEN, Screen, picture_point};
use crate::touch_controls::Shown;
use crate::{coop_panel, power_up_bar};
use sb4_input::touch::{Control, Said, Scene, Touch, layout};
use sb4_settings::InputSettings;
use std::cell::RefCell;
use std::time::Instant;

/// What a finger did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(super) enum Did {
    Land,
    Move,
    Lift,
    /// The system took it away.
    Cancel,
}

struct Fingers {
    touch: Touch,
    start: Instant,
    script: Vec<Scripted>,
}

thread_local! {
    static FINGERS: RefCell<Fingers> = RefCell::new(Fingers {
        touch: Touch::default(),
        start: Instant::now(),
        script: std::env::var("SB4_TOUCH").map(|text| script(&text)).unwrap_or_default(),
    });
}

/// The finger `id` did something at `at`, in the window's pixels. Returns whether that opens the
/// settings menu.
pub(super) fn finger(id: u64, did: Did, at: [f32; 2]) -> bool {
    let Some(screen) = SCREEN.with(|s| s.get()) else { return false };
    let point = at.map(|v| v / screen.scale);
    let in_menu = MENU_SHOWN.with(|m| m.get());
    let chooses = sb4_input::menu_pick() || power_up_bar::is_open();
    let said = FINGERS.with(|f| {
        let Fingers { touch, start, .. } = &mut *f.borrow_mut();
        let now = start.elapsed().as_secs_f64();
        let said = match did {
            // The settings menu's own, for as long as it stays down.
            Did::Land if in_menu => Said::Nothing,
            Did::Land => touch.down(id, point, now),
            Did::Move => touch.moved(id, point),
            Did::Lift if !in_menu => touch.up(id, point, now, chooses),
            Did::Lift | Did::Cancel => {
                touch.canceled(id);
                Said::Nothing
            }
        };
        sb4_input::touch_held(touch.held());
        said
    });
    match said {
        Said::Pressed(Control::PowerUps) => sb4_input::touch_power_up_bar(),
        Said::Pressed(Control::Players) => sb4_input::touch_players(!coop_panel::list_held()),
        Said::Pressed(Control::Chat) if coop_panel::chat_open() => coop_panel::close_chat(),
        Said::Pressed(Control::Chat) => coop_panel::open_chat(),
        Said::Nothing | Said::Pressed(_) => {}
        Said::Land(p) => sb4_input::touch_lands(on_picture(p, screen)),
        Said::Drag(p) => sb4_input::touch_drags(on_picture(p, screen)),
        Said::Tap => sb4_input::touch_taps(chooses),
    }
    said == Said::Pressed(Control::Menu)
}

/// The place on the game's picture of a point on the screen.
fn on_picture(p: [f32; 2], screen: Screen) -> [f32; 2] {
    let [x, y] = p.map(|v| (v * screen.scale).floor() as i32);
    let at = picture_point(screen.pixels, x, y);
    CURSOR.with(|c| c.set(Some(at)));
    at
}

/// The window is no longer the one in use: no finger on the screen is for it.
pub(super) fn clear() {
    FINGERS.with(|f| f.borrow_mut().touch.clear());
}

/// Puts the controls where they belong now, and says how they look; `None` while there are none.
pub(super) fn show(input: &InputSettings, menu_open: bool) -> Option<Shown> {
    let screen = SCREEN.with(|s| s.get())?;
    play_script(screen);
    let (size, insets) = (screen.size(), screen.insets());
    let wanted = sb4_input::touch_wanted();
    let online = coop_panel::in_session();
    if !online || menu_open {
        sb4_input::touch_players(false);
    }
    let scene = Scene { menu: sb4_input::menu_pick(), power_ups: power_up_bar::usable(), bar: power_up_bar::is_open(), online, players: coop_panel::list_held() };
    let places = (wanted && !menu_open).then(|| layout(size, insets, input.touch_size));
    let held = FINGERS.with(|f| {
        let touch = &mut f.borrow_mut().touch;
        touch.set(places, scene);
        touch.held()
    });
    sb4_input::touch_held(held);
    // (Under the settings menu the game's prompts stay as they were.)
    sb4_input::touch_shown(wanted);
    places.map(|places| Shown { places, scene, held, opacity: input.touch_opacity, size, pixels_per_point: screen.scale })
}

// ---------------------------------------------------------------------------------------------
// Scripted fingers
// ---------------------------------------------------------------------------------------------

/// Development aid, `SB4_TOUCH=<from>-<to>:<where>,...`: fingers on the screen of `SB4_PHONE`, to
/// try the controls without one. The times are seconds since the window opened; `<where>` is a
/// control (`stick`, `cross`, `a`, `b`, `z`, `c`, `spin`, `plus`, `minus`, `menu`, `powerups`,
/// `players`, `chat`), with
/// `@<x>/<y>` so many of its radii beside its middle (`stick@0/1` pushes it up), or
/// `picture@<x>/<y>` a place on the screen, 0 to 1 across and down it. (`menu` opens nothing here:
/// `SB4_MENU_TOGGLE` does.)
#[derive(Clone, Debug, PartialEq)]
struct Scripted {
    from: f64,
    to: f64,
    /// `None` for a place on the picture.
    on: Option<Control>,
    at: [f32; 2],
    down: bool,
}

fn script(text: &str) -> Vec<Scripted> {
    let read = |entry: &str| -> Option<Scripted> {
        let (times, place) = entry.split_once(':')?;
        let (from, to) = times.split_once('-')?;
        let (name, at) = place.split_once('@').unwrap_or((place, "0/0"));
        let (x, y) = at.split_once('/')?;
        let on = match name {
            "stick" => Some(Control::Stick),
            "cross" => Some(Control::Cross),
            "a" => Some(Control::A),
            "b" => Some(Control::B),
            "z" => Some(Control::Z),
            "c" => Some(Control::C),
            "spin" => Some(Control::Spin),
            "plus" => Some(Control::Plus),
            "minus" => Some(Control::Minus),
            "menu" => Some(Control::Menu),
            "powerups" => Some(Control::PowerUps),
            "players" => Some(Control::Players),
            "chat" => Some(Control::Chat),
            "picture" => None,
            _ => return None,
        };
        Some(Scripted { from: from.parse().ok()?, to: to.parse().ok()?, on, at: [x.parse().ok()?, y.parse().ok()?], down: false })
    };
    let entries = text.split(',').map(str::trim).filter(|entry| !entry.is_empty());
    entries
        .filter_map(|entry| {
            let scripted = read(entry);
            if scripted.is_none() {
                eprintln!("[window] SB4_TOUCH: `{entry}` is not <from>-<to>:<control or picture>[@<x>/<y>]");
            }
            scripted
        })
        .collect()
}

fn play_script(screen: Screen) {
    let due: Vec<(u64, Did, [f32; 2])> = FINGERS.with(|f| {
        let Fingers { touch, start, script } = &mut *f.borrow_mut();
        let now = start.elapsed().as_secs_f64();
        let place = |scripted: &Scripted| match scripted.on {
            Some(control) => {
                let place = touch.place(control)?;
                Some([place.centre[0] + scripted.at[0] * place.radius, place.centre[1] - scripted.at[1] * place.radius])
            }
            None => Some([scripted.at[0] * screen.size()[0], scripted.at[1] * screen.size()[1]]),
        };
        let mut due = Vec::new();
        for (id, scripted) in (1_000_u64..).zip(script.iter_mut()) {
            let did = match scripted.down {
                false if (scripted.from..scripted.to).contains(&now) => Did::Land,
                true if now >= scripted.to => Did::Lift,
                _ => continue,
            };
            if let Some(at) = place(scripted) {
                scripted.down = did == Did::Land;
                eprintln!("[window] SB4_TOUCH: {did:?} {:?} at {now:.2} s", scripted.on);
                due.push((id, did, at.map(|v| v * screen.scale)));
            }
        }
        due
    });
    for (id, did, at) in due {
        finger(id, did, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_of_fingers_is_read() {
        let read = script("1-2.5:stick@0/1, 3-3.1:a,4-5:picture@0.5/0.25,oops,6-7:nose");
        assert_eq!(
            read,
            [
                Scripted { from: 1.0, to: 2.5, on: Some(Control::Stick), at: [0.0, 1.0], down: false },
                Scripted { from: 3.0, to: 3.1, on: Some(Control::A), at: [0.0, 0.0], down: false },
                Scripted { from: 4.0, to: 5.0, on: None, at: [0.5, 0.25], down: false },
            ]
        );
    }
}
