//! The Mods screen's Loadouts, clicked and pressed through: saving the mods turned on, changing
//! them, and using the loadout to have them back.

use super::*;
use crate::mods_page::View;

/// A mod folder `name` in the test's mods folder, turned on after the others.
fn mod_folder(h: &mut Harness, name: &str) {
    std::fs::create_dir_all(h.state.mods_dir().join(name).join("riivolution")).unwrap();
    crate::mods_page::set_on(&mut h.state.settings.game.mods, name, true);
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn button(id: &str, column: usize) -> Id {
    Id::new(("loadout_button", id, column))
}

/// The texts drawn in a frame.
fn texts(h: &mut Harness) -> Vec<String> {
    h.theme.watch_text(true);
    h.frame(vec![]);
    let (_, drawn) = h.theme.take_watched();
    h.theme.watch_text(false);
    drawn.into_iter().map(|d| d.text).collect()
}

/// Backspace pressed `n` times.
fn backspaces(h: &mut Harness, n: usize) {
    for _ in 0..n {
        h.frame(vec![Event::Key { key: Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    }
}

/// The loadouts in the settings file, as the launcher wrote it.
fn on_disk(h: &Harness) -> Settings {
    Settings::load_from(&h.state.settings_path).unwrap()
}

#[test]
fn a_loadout_saved_brings_the_mods_back_after_they_change() {
    let mut h = Harness::new("loadouts-click");
    mod_folder(&mut h, "Alpha");
    mod_folder(&mut h, "Beta");
    h.state.settings.game.mods = names(&["Beta", "Alpha"]);
    h.click(Id::new("home_menu").with(2usize));
    h.click(Id::new("mods_menu").with(1usize));
    assert_eq!(h.state.mods.view, View::Loadouts);
    assert!(texts(&mut h).iter().any(|t| t.starts_with("No loadouts yet")), "the empty view says what to do");

    h.click(Id::new("loadouts_save_new"));
    let saved = &h.state.settings.launcher.loadouts;
    assert_eq!(saved.len(), 1);
    assert_eq!((saved["1"].name.as_str(), &saved["1"].mods), ("Loadout 1", &names(&["Beta", "Alpha"])), "in their order");
    assert_eq!(h.state.mods.status_text(), "Saved as Loadout 1.");

    // A mod turned off: Installed says the loadout is changed, and Save to is offered.
    h.click(Id::new("mods_menu").with(0usize));
    assert!(texts(&mut h).contains(&"Loadout: Loadout 1".to_string()));
    crate::mods_page::set_on(&mut h.state.settings.game.mods, "Beta", false);
    assert!(texts(&mut h).contains(&"Loadout: Loadout 1 (changed)".to_string()));
    h.click(Id::new("loadouts_open"));
    assert_eq!(h.state.mods.view, View::Loadouts);
    assert!(h.ctx.read_response(Id::new("loadouts_save_over")).is_some());

    // Use: exactly its mods, in its order; and the launcher writes them by itself.
    h.click(button("1", 0));
    assert_eq!(h.state.settings.game.mods, names(&["Beta", "Alpha"]));
    assert!(h.state.mods.status_text().contains("plays from the game's next start"), "{}", h.state.mods.status_text());
    h.frame(vec![]);
    assert!(h.ctx.read_response(Id::new("loadouts_save_over")).is_none(), "nothing to save over now");
    let now = h.time;
    assert!(!h.state.autosave(now, false), "not straight after a change");
    assert!(h.state.autosave(now + 5.0, false));
    let written = on_disk(&h);
    assert_eq!(written.game.mods, names(&["Beta", "Alpha"]));
    assert_eq!(written.launcher.loadouts, h.state.settings.launcher.loadouts);

    // A mod not installed any more is left out, said, and kept in the loadout.
    std::fs::remove_dir_all(h.state.mods_dir().join("Beta")).unwrap();
    h.state.settings.game.mods.clear();
    // (Save to is offered now, above the loadout's row: its place is read a frame later.)
    h.frame(vec![]);
    h.frame(vec![]);
    h.click(button("1", 0));
    assert_eq!(h.state.settings.game.mods, names(&["Alpha"]));
    assert_eq!(h.state.mods.status_text(), "In use. Not installed, so left off: Beta.");
    assert_eq!(h.state.settings.launcher.loadouts["1"].mods, names(&["Beta", "Alpha"]));
    assert!(texts(&mut h).iter().any(|t| t.contains("1 not installed")));
    let french = |text: &str| sb4_look::words::say_in(sb4_settings::Language::French, text);
    assert_eq!((french("1 not installed"), french("2 not installed")), ("1 non installé".to_string(), "2 non installés".to_string()));

    // Renamed by typing: the name as written; one another has is refused, and the box stays.
    h.click(Id::new("loadouts_save_new"));
    h.click(button("1", 1));
    assert!(h.state.typing_text(), "the keys type into the name");
    backspaces(&mut h, "Loadout 1".len());
    for c in "Été à 100%".chars() {
        h.frame(vec![Event::Text(c.to_string())]);
    }
    h.click(Id::new(("loadout_name_save", "1")));
    assert_eq!(h.state.settings.launcher.loadouts["1"].name, "Été à 100%");
    assert!(texts(&mut h).contains(&"Été à 100%".to_string()), "drawn as written");
    // Typed over with the other's name, in other capitals.
    h.click(button("2", 1));
    backspaces(&mut h, "Loadout 2".len());
    h.frame(vec![Event::Text("ÉTÉ À 100%".into())]);
    h.key(Key::Enter);
    assert!(h.state.mods.status_text().starts_with("Another loadout has that name"), "{}", h.state.mods.status_text());
    assert!(h.state.mods.loadouts.renaming_for_tests().is_some(), "the box stays");
    // A click elsewhere leaves the name as it was.
    h.click_at(pos2(2.0, 2.0));
    assert!(h.state.mods.loadouts.renaming_for_tests().is_none());
    assert_eq!(h.state.settings.launcher.loadouts["2"].name, "Loadout 2");
}

#[test]
fn loadouts_work_with_the_keys_alone() {
    let mut h = Harness::new("loadouts-keys");
    mod_folder(&mut h, "Alpha");
    mod_folder(&mut h, "Beta");
    h.state.screen = Screen::Mods;
    h.pointer_away();
    // Down to Loadouts in the menu, Enter: the keys are on Save as New.
    h.key(Key::ArrowDown);
    h.key(Key::Enter);
    assert_eq!((h.state.mods.view, h.state.focus, h.state.row), (View::Loadouts, Focus::Panel, 0));
    h.key(Key::Enter);
    assert_eq!(h.state.settings.launcher.loadouts["1"].mods, names(&["Alpha", "Beta"]));

    // Beta off on Installed, with Enter on its switch.
    h.key(Key::Escape);
    assert_eq!(h.state.focus, Focus::Menu);
    h.key(Key::ArrowUp);
    h.key(Key::Enter);
    assert_eq!(h.state.mods.view, View::Installed);
    h.key(Key::ArrowDown);
    h.key(Key::Enter);
    assert_eq!(h.state.settings.game.mods, names(&["Alpha"]));

    // Back to Loadouts: Save as New, Save to Loadout 1, then its row; Enter on Use.
    h.key(Key::Escape);
    h.key(Key::ArrowDown);
    h.key(Key::Enter);
    assert_eq!(h.state.row, 0, "no loadout is in use: on Save as New");
    h.key(Key::ArrowDown);
    h.key(Key::ArrowDown);
    h.key(Key::Enter);
    assert_eq!(h.state.settings.game.mods, names(&["Alpha", "Beta"]));
    // Opened again, the keys start on the loadout in use.
    h.key(Key::Escape);
    h.key(Key::Enter);
    assert_eq!(h.state.row, 1);

    // Right twice to Remove; the press that asks does not also answer.
    h.key(Key::ArrowRight);
    h.key(Key::ArrowRight);
    h.key(Key::Enter);
    assert_eq!(h.state.mods.loadouts.asking_remove(), Some("1"));
    assert_eq!(h.state.settings.launcher.loadouts.len(), 1);
    // Enter on Keep It, where the question starts, removes nothing.
    h.key(Key::Enter);
    assert_eq!(h.state.mods.loadouts.asking_remove(), None);
    assert_eq!(h.state.settings.launcher.loadouts.len(), 1);
    // Back closes the question, and nothing else.
    h.key(Key::Enter);
    assert_eq!(h.state.mods.loadouts.asking_remove(), Some("1"));
    h.key(Key::Escape);
    assert_eq!(h.state.mods.loadouts.asking_remove(), None);
    assert_eq!((h.state.mods.view, h.state.focus), (View::Loadouts, Focus::Panel));

    // Rename with Left to its button; Back leaves the name as it was, then the panel, then the
    // screen.
    h.key(Key::ArrowLeft);
    h.key(Key::Enter);
    assert!(h.state.typing_text());
    h.frame(vec![Event::Text("!".into())]);
    h.key(Key::Escape);
    assert!(!h.state.typing_text());
    assert_eq!(h.state.settings.launcher.loadouts["1"].name, "Loadout 1");
    assert_eq!(h.state.focus, Focus::Panel);
    h.key(Key::Escape);
    assert_eq!((h.state.screen, h.state.focus), (Screen::Mods, Focus::Menu));
    h.key(Key::Escape);
    assert_eq!(h.state.screen, Screen::Home);

    // Remove, answered Remove.
    h.state.screen = Screen::Mods;
    h.key(Key::Enter);
    h.key(Key::ArrowRight);
    h.key(Key::ArrowRight);
    h.key(Key::Enter);
    h.key(Key::ArrowLeft);
    h.key(Key::Enter);
    assert!(h.state.settings.launcher.loadouts.is_empty());
    assert_eq!(h.state.settings.game.mods, names(&["Alpha", "Beta"]), "the mods stay as they are");
}

/// A loadout with the longest name used with mods not installed: the foot names the mods left
/// off in full, at each window and phone size, in each language. (A mod's name can be of any
/// length: a list of long ones is cut in its middle, the count before it kept.)
#[test]
fn the_mods_left_off_are_named_in_full_in_the_foot() {
    let Some(game_files) = extracted_game() else {
        eprintln!("skipped: no extracted game in the checkout to measure the game's font with");
        return;
    };
    let mut failing = Vec::new();
    for phone in [false, true] {
        sb4_look::ui::set_phone(phone);
        let game = crate::assets::tests::build_test_game(&format!("loadouts-foot-{phone}"));
        let mut h = Harness::with_look(game, load(&game_files, &ThemeOverrides::default()), false);
        for name in ["Alpha", "Kaizo Mario Galaxy 2", "Beta"] {
            mod_folder(&mut h, name);
        }
        h.state.screen = Screen::Mods;
        h.state.mods.view = View::Loadouts;
        h.frame(vec![]);
        h.click(Id::new("loadouts_save_new"));
        h.state.settings.launcher.loadouts.get_mut("1").unwrap().name = "W".repeat(crate::loadouts::NAME_MOST);
        for (gone, said) in [(1, "In use. Not installed, so left off: Kaizo Mario Galaxy 2."), (2, "In use. 2 not installed, so left off: Kaizo Mario Galaxy 2, Beta.")] {
            for name in ["Kaizo Mario Galaxy 2", "Beta"].iter().take(gone) {
                let _ = std::fs::remove_dir_all(h.state.mods_dir().join(name));
            }
            // (Save to may come and go above the row: its place is read a frame later.)
            h.frame(vec![]);
            h.frame(vec![]);
            h.click(button("1", 0));
            assert_eq!(h.state.mods.status_text(), said);
            for language in [sb4_settings::Language::English, sb4_settings::Language::French, sb4_settings::Language::Spanish] {
                h.state.settings.play.language = language;
                for &size in window_sizes() {
                    let place = format!("{language:?}, {gone} left off{}", if phone { ", phone" } else { "" });
                    failing.extend(watched(&mut h, size, &place).into_iter().filter(|f| !f.allowed));
                }
            }
            h.state.settings.play.language = sb4_settings::Language::English;
        }
    }
    sb4_look::ui::set_phone(false);
    assert!(failing.is_empty(), "text not shown in full:\n{}", report(&failing));
}
