//! The settings menu's look for the panel: the game's pieces, read on a thread of their own into the panel's egui context the first
//! time they are wanted. Until they are there the list and the party's screens are not drawn.

use std::cell::Cell;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use sb4_look::assets::{ThemeOverrides, load_menu};
use sb4_look::gamefiles::GameDir;
use sb4_look::ui::theme::Theme;
use sb4_look::ui::{Cx, NavInput, Silent};

pub(super) enum Look {
    /// Not asked for yet.
    Unread,
    Loading(Receiver<Option<Theme>>),
    Ready(Box<Theme>),
    Failed,
}

impl Look {
    /// Starts reading the look from the game's `files` folder into `ctx`, unless that was done already.
    pub fn start(&mut self, ctx: &egui::Context, files: &Path) {
        if !matches!(self, Look::Unread) {
            return;
        }
        let (tx, rx) = channel();
        let (ctx, files) = (ctx.clone(), files.to_path_buf());
        let spawned = std::thread::Builder::new().name("coop-panel-look".into()).spawn(move || {
            let game = GameDir { sys: files.parent().map(|parent| parent.join("sys")), files };
            let theme = Theme::from_assets(&ctx, load_menu(&game, &ThemeOverrides::default()));
            let _ = tx.send(theme);
        });
        *self = match spawned {
            Ok(_) => Look::Loading(rx),
            Err(e) => {
                eprintln!("[panel] the player list cannot be drawn: could not start reading the game's look: {e}");
                Look::Failed
            }
        };
    }

    /// The look, once it is read.
    pub fn theme(&mut self) -> Option<&Theme> {
        if let Look::Loading(rx) = self {
            *self = match rx.try_recv() {
                Ok(Some(theme)) => Look::Ready(Box::new(theme)),
                Ok(None) | Err(TryRecvError::Disconnected) => {
                    eprintln!("[panel] the player list and the party's screens cannot be drawn: the game's look could not be read");
                    Look::Failed
                }
                Err(TryRecvError::Empty) => return None,
            };
        }
        match self {
            Look::Ready(theme) => Some(theme),
            _ => None,
        }
    }
}

/// What the controls need to draw at scale `s`: the panel makes no sounds and takes no keys.
pub(super) fn cx(theme: &Theme, s: f32, time: f64) -> Cx<'_> {
    Cx { theme, sounds: &Silent, s, time, nav: NavInput::default(), last_hovered: None, hovered: Cell::new(None) }
}
