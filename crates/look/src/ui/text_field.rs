//! A box that is typed into: GameBanana's search on the Mods screen, and a loadout's name. Drawn
//! as the boxes that hold text are ([`Cx::field_style`]), with a blinking caret while it is
//! typed into; the keyboard's letters, pasted text and its editing keys come from egui's events.

use super::theme::Face;
use super::{Cx, Sfx, color, widgets};
use egui::{self, Align2, Id, Rect, Sense, Stroke, Ui, pos2, vec2};

/// The keys that ended the typing this frame, if any did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Typed {
    pub enter: bool,
    pub escape: bool,
    /// Down, or Tab: on to the row below.
    pub down: bool,
}

impl Typed {
    /// Whether nothing more is typed into the box.
    pub fn left(&self) -> bool {
        self.enter || self.escape || self.down
    }
}

/// What was typed this frame into `text`: letters and pasted text (no more than `most` letters
/// in all), Backspace (with Ctrl or Alt, a word), and the keys that end the typing.
pub fn type_into(ctx: &egui::Context, text: &mut String, most: usize) -> Typed {
    let mut typed = Typed::default();
    for event in ctx.input(|i| i.events.clone()) {
        match event {
            egui::Event::Text(more) | egui::Event::Paste(more) => {
                for c in more.chars().filter(|c| !c.is_control()) {
                    if text.chars().count() < most {
                        text.push(c);
                    }
                }
            }
            egui::Event::Key { key, pressed: true, modifiers, repeat, .. } => match key {
                egui::Key::Backspace if modifiers.ctrl || modifiers.alt => {
                    let kept = text.trim_end().rfind(' ').map_or(0, |at| at + 1);
                    text.truncate(kept);
                }
                egui::Key::Backspace => {
                    text.pop();
                }
                egui::Key::Enter if !repeat => typed.enter = true,
                egui::Key::Escape => typed.escape = true,
                egui::Key::ArrowDown | egui::Key::Tab => typed.down = true,
                _ => {}
            },
            _ => {}
        }
    }
    typed
}

/// The end of `text` that fits in `room` across at `size`: a long text shows what is being
/// typed. Not noted as cut, as a box being typed into is not.
fn tail_that_fits(cx: &Cx, text: &str, size: f32, room: f32) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    let mut shown: String = chars.iter().collect();
    while !chars.is_empty() && cx.theme.measure(Face::Body, &shown, size) > room {
        chars.remove(0);
        shown = chars.iter().collect();
    }
    shown
}

/// The box `field`, holding `text` (`hint`, faint, while it is empty). Typed into once chosen: a
/// click on it, or `chosen` (Enter on its row); a click elsewhere ends that. Lit while `keys_on`
/// (the keys are on its row), the pointer is over it or it is typed into.
#[allow(clippy::too_many_arguments)]
pub fn text_field(ui: &Ui, cx: &Cx, field: Rect, id: Id, text: &str, hint: &str, typing: &mut bool, keys_on: bool, chosen: bool) {
    let s = cx.s;
    let response = ui.interact(field, id, Sense::click());
    if response.hovered() {
        cx.hover_tick(id);
    }
    if (response.clicked() || chosen) && !*typing {
        cx.sfx(Sfx::Select);
        *typing = true;
    } else if *typing && response.clicked_elsewhere() {
        *typing = false;
    }
    cx.theme.game_box(ui.painter(), field, cx.field_style(*typing || keys_on || response.hovered()));
    let inner = field.shrink2(vec2(16.0 * s, 0.0));
    let size = widgets::TEXT * s;
    let end = if text.is_empty() {
        widgets::left_text(ui, cx, inner, hint, size, color::FAINT);
        inner.left()
    } else {
        let shown = tail_that_fits(cx, text, size, inner.width() - 8.0 * s);
        let drawn = cx.theme.text(ui.painter(), Face::Body, inner.left_center(), Align2::LEFT_CENTER, &shown, size, color::TEXT);
        drawn.right()
    };
    if *typing && (cx.time * 2.0).fract() < 0.6 {
        let x = end + 2.0 * s;
        ui.painter().line_segment([pos2(x, field.center().y - 11.0 * s), pos2(x, field.center().y + 11.0 * s)], Stroke::new(2.0 * s, color::TEXT));
    }
}
