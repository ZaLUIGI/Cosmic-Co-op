//! The Game page of the settings screen: how the game is played on a PC (what it does in the
//! background, its language, fast-forward). Its rows are the same in the launcher and in the
//! game. On a phone, where an app that is not on the screen rests, there is no background to
//! choose for, no Discord and no headset.

use crate::page;
use crate::settings::{CaptureKind, Host, Online, Pages};
use crate::ui::widgets::{self, BindState, Rows};
use crate::ui::{Cx, Sfx, color, phone};
use egui::{Id, Rect, Ui, vec2};
use sb4_settings::{AimAssist, Character, CometMode, FAST_FORWARD_SPEEDS, Gameplay, InBackground, Language, Region, SPEEDY_TIMES, TextSpeed, ToadColour, YoshiColour};

/// A row that picks one of `all`, with a note under it.
fn pick<T: Copy + PartialEq>(ui: &Ui, cx: &Cx, rows: &mut Rows, name: &str, note: &str, all: &[T], label: impl Fn(T) -> String, value: &mut T) {
    let names: Vec<String> = all.iter().map(|c| label(*c)).collect();
    let labels: Vec<&str> = names.iter().map(String::as_str).collect();
    let current = all.iter().position(|c| c == value);
    if let Some(i) = page::choice_row(ui, cx, rows, name, name, &labels, current, true) {
        *value = all[i];
    }
    rows.note(ui, cx, note, color::FAINT);
}

/// The rows under "Gameplay" that change how a galaxy plays, looks and sounds.
fn gameplay_choices(ui: &Ui, cx: &Cx, rows: &mut Rows, online: Online, gameplay: &mut Gameplay) {
    // The first says whether the row is there.
    let switches = [
        (true, "Free camera", &mut gameplay.free_camera, "The D-Pad, or the mouse with its middle button held, turns the camera all the way around and up and down, and it stays there. C puts it back to the game's own camera. 2D sections keep the game's camera. D-Pad up tilts it instead of the first-person view."),
        (!online.follows_host, "Non-stop Green Stars", &mut gameplay.nonstop_green, "Grabbing a Green Star keeps it and lets you play on, while another new one is still in the stage."),
        (true, "Green Star radar", &mut gameplay.green_radar, "A soft chime plays near a Green Star you don't have yet, faster as you get closer."),
        (!online.follows_host, "Odyssey mode", &mut gameplay.odyssey, "Grabbing a Power Star saves it and lets you keep exploring the stage; leave from the pause menu. Grand Stars end the stage as usual."),
        (true, "Audio effects", &mut gameplay.audio_effects, "The game's echo (reverb), muffling filters (underwater, distance) and synthesized tones. Off plays every sound dry."),
        (!online.follows_host, "Power-up switcher", &mut gameplay.power_up_switcher, "Press 2 (or 1) during play to switch to the next (or previous) power-up: Normal, Fire, Ice, Bee, Spring, Boo, Cloud, Rock, Flying and Rainbow Star. G opens a bar to pick one with the pointer. Yoshi uses 1 and the bar. Applies when a stage starts. In co-op the host decides for everyone, and it's off in Hide and Seek."),
        (true, "Player names", &mut gameplay.player_names, "Shows the other players' names over their heads online, and an arrow to anyone off the screen."),
    ];
    for (_, label, value, note) in switches.into_iter().filter(|row| row.0) {
        page::switch_row(ui, cx, rows, label, label, value);
        rows.note(ui, cx, note, color::FAINT);
    }
    pick(ui, cx, rows, "Pointer aim assist", "Gently pulls the pointer toward nearby targets while you aim with the gamepad stick.", &AimAssist::ALL, |a| a.label().into(), &mut gameplay.aim_assist);
    if online.follows_host {
        return;
    }
    pick(ui, cx, rows, "Comet mode", "Plays missions as a comet: Daredevil (1 health, coins don't heal) and/or Speedy (beat the clock). Applies when a mission starts; missions with their own comet are unchanged.", &CometMode::ALL, |m| m.label().into(), &mut gameplay.comet_mode);
    pick(ui, cx, rows, "Speedy time", "How long Speedy gives you to get the star. Applies when a mission starts.", &SPEEDY_TIMES, |t| format!("{}:{:02}", t / 60, t % 60), &mut gameplay.speedy_time);
}

/// The rows under "Title": how the game starts, and how Play Solo goes on.
fn title_choices(ui: &Ui, cx: &Cx, rows: &mut Rows, host: &Host, gameplay: &mut Gameplay) {
    let switches = [
        ("Intro on startup", &mut gameplay.play_intro, "Plays the game's opening logos and intro when Cosmic Co-op starts. Off goes straight to the title."),
        ("Cosmic Co-op logo", &mut gameplay.show_logo, "Shows the Cosmic Co-op logo over the title screen."),
        ("Remember last choice", &mut gameplay.remember_menu_item, "Opens this menu on the item you picked last time."),
        ("Classic file select", &mut gameplay.classic_file_select, "Play Solo goes to the game's own file select, with its three files kept apart from your saves, in place of the list of saves."),
    ];
    for (label, value, note) in switches {
        page::switch_row(ui, cx, rows, label, label, value);
        rows.note(ui, cx, note, color::FAINT);
    }
    let (logo, classic) = (gameplay.show_logo, gameplay.classic_file_select);
    host.next_start(ui, cx, rows, |r| r.play.gameplay.show_logo != logo, "The logo changes the next time the game starts.");
    host.next_start(ui, cx, rows, |r| r.play.gameplay.classic_file_select != classic, "The file select changes the next time the game starts.");
}

impl Pages<'_> {
    pub fn game(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, host: &Host) {
        let play = &mut self.settings.play;

        if !phone() {
            rows.heading(ui, cx, "Window");
            let choices = InBackground::ALL;
            let labels: Vec<&str> = choices.iter().map(|c| c.label()).collect();
            let current = choices.iter().position(|c| *c == play.in_background);
            if let Some(i) = page::choice_row(ui, cx, rows, "In the background", "in_background", &labels, current, true) {
                play.in_background = choices[i];
            }
            let note = match play.in_background {
                InBackground::KeepRunning => "The game goes on, with its sound, while another window is in use.",
                InBackground::Pause => "The game holds still while another window is in use. Online it goes on, without its sound.",
                InBackground::Mute => "The game goes on without its sound while another window is in use.",
            };
            rows.note(ui, cx, note, color::FAINT);
            rows.space(8.0);
        }

        rows.heading(ui, cx, "Language");
        // The languages the version has, after Automatic. A version with one says so, and is no
        // choice; and a choice made for another version is not written over: it comes back with
        // that version (meanwhile the one played in is shown).
        let region = host.region;
        let languages = region.languages();
        if languages.is_empty() {
            let name = match region {
                Region::Asia => "Traditional Chinese",
                _ => "Japanese",
            };
            page::choice_row(ui, cx, rows, "Game language", "language", &[name], Some(0), false);
            rows.note(ui, cx, "This version of the game has one language.", color::FAINT);
        } else {
            let languages: Vec<Language> = std::iter::once(Language::Automatic).chain(languages.iter().copied()).collect();
            // Automatic says which it comes to here: "Automatic (Español)".
            let automatic = format!("Automatic ({})", region.language(Language::Automatic).label);
            let labels: Vec<&str> = languages.iter().map(|l| if *l == Language::Automatic { automatic.as_str() } else { l.label() }).collect();
            let played = region.language(play.language);
            let current = languages.iter().position(|l| *l == play.language).or_else(|| languages.iter().skip(1).position(|l| region.language(*l) == played).map(|i| i + 1));
            if let Some(i) = self.choices_row(ui, cx, rows, "Game language", "language", &labels, current) {
                self.settings.play.language = languages[i];
            }
            let language = self.settings.play.language;
            host.next_start(ui, cx, rows, |r| region.language(r.play.language) != region.language(language), "The language changes the next time the game starts.");
        }

        let play = &mut self.settings.play;
        rows.space(8.0);
        rows.heading(ui, cx, "Gameplay");
        let gameplay = &mut play.gameplay;
        let follows_host = host.online.follows_host;
        let choices = [
            (!follows_host, "Cosmic Guide", &mut gameplay.cosmic_guide, "Off stops the Cosmic Guide from offering to finish a level for you after repeated deaths."),
            (true, "Low health beep", &mut gameplay.low_health_beep, "Off silences the beep that repeats while Mario has 1 health left."),
            (!follows_host, "Skip galaxy intros", &mut gameplay.skip_intros, "A or + skips a galaxy's opening fly-in, even on your first visit."),
            (!follows_host, "Skip cutscenes", &mut gameplay.skip_cutscenes, "A or + skips boss intros, even the first time. Holding + speeds up other cutscenes and talks."),
        ];
        for (_, label, value, note) in choices.into_iter().filter(|row| row.0) {
            page::switch_row(ui, cx, rows, label, label, value);
            rows.note(ui, cx, note, color::FAINT);
        }

        let offered = Character::OFFERED;
        let current = offered.iter().position(|c| *c == gameplay.character);
        if let Some(i) = page::choice_or_list(self.popup, self.picked, ui, cx, rows, "Character", "character", &offered.map(Character::label), current) {
            gameplay.character = offered[i];
        }
        rows.note(ui, cx, "Who you play as. Pick from the pause menu's Character button to switch at once; a change here applies from the next stage.", color::FAINT);
        let colours = ToadColour::ALL;
        let current = colours.iter().position(|c| *c == gameplay.toad_colour);
        if let Some(i) = page::choice_or_list(self.popup, self.picked, ui, cx, rows, "Toad's color", "toad_colour", &colours.map(ToadColour::label), current) {
            gameplay.toad_colour = colours[i];
        }
        let colours = YoshiColour::ALL;
        let current = colours.iter().position(|c| *c == gameplay.yoshi_colour);
        if let Some(i) = page::choice_or_list(self.popup, self.picked, ui, cx, rows, "Yoshi's color", "yoshi_colour", &colours.map(YoshiColour::label), current) {
            gameplay.yoshi_colour = colours[i];
        }
        rows.note(ui, cx, "The color of every Yoshi you ride, and of you when you play as him.", color::FAINT);

        gameplay_choices(ui, cx, rows, host.online, gameplay);

        rows.space(8.0);
        rows.heading(ui, cx, "Title");
        title_choices(ui, cx, rows, host, gameplay);

        rows.space(8.0);
        rows.heading(ui, cx, "Text");
        let speeds = TextSpeed::ALL;
        let labels: Vec<&str> = speeds.iter().map(|t| t.label()).collect();
        let current = speeds.iter().position(|t| *t == play.text_speed);
        if let Some(i) = page::choice_row(ui, cx, rows, "Text speed", "text_speed", &labels, current, true) {
            play.text_speed = speeds[i];
        }
        rows.note(ui, cx, "How fast the words appear when someone talks.", color::FAINT);

        if !phone() {
            rows.space(8.0);
            rows.heading(ui, cx, "Discord");
            page::switch_row(ui, cx, rows, "Discord status", "discord_status", &mut play.discord_status);
            if sb4_presence::Presence::available() {
                rows.note(ui, cx, "Your Discord shows the level you are in, and friends can join your room from there.", color::FAINT);
            } else {
                rows.note(ui, cx, "This build has no Discord application yet, so nothing is shown on Discord.", color::FAINT);
            }
        }

        rows.space(8.0);
        rows.heading(ui, cx, "Fast-forward");
        let names: Vec<String> = FAST_FORWARD_SPEEDS.iter().map(|n| format!("{n}x")).collect();
        let labels: Vec<&str> = names.iter().map(String::as_str).collect();
        let current = FAST_FORWARD_SPEEDS.iter().position(|n| *n == play.fast_forward_speed);
        if let Some(i) = page::choice_row(ui, cx, rows, "Speed", "fast_forward_speed", &labels, current, true) {
            play.fast_forward_speed = FAST_FORWARD_SPEEDS[i];
        }
        if !phone() {
            self.fast_forward_input(ui, cx, rows, host, CaptureKind::Keyboard);
        }
        self.fast_forward_input(ui, cx, rows, host, CaptureKind::Gamepad);
        rows.note(ui, cx, "Held, the game runs that much faster: through cutscenes, text and anything else.", color::FAINT);
        if !phone() {
            rows.note(ui, cx, "In a headset, hold the left controller's stick down.", color::FAINT);
        }
    }

    /// A row with the fast-forward input of one device: a click (or Select) asks for another,
    /// a right click clears it.
    fn fast_forward_input(&mut self, ui: &Ui, cx: &Cx, rows: &mut Rows, host: &Host, device: CaptureKind) {
        let s = cx.s;
        let input = &self.settings.input;
        let (name, id, label, held) = match device {
            CaptureKind::Keyboard => {
                let bind = input.fast_forward_key.0;
                ("Hold on the keyboard", "fast_forward_key", bind.map(|b| b.label()).unwrap_or_default(), bind.is_some_and(|b| host.held.contains(&b)))
            }
            CaptureKind::Gamepad => {
                let bind = input.fast_forward_button.0;
                let held = bind.is_some_and(|b| host.pad.is_held(b, input.trigger_threshold));
                ("Hold on the gamepad", "fast_forward_button", bind.map(|b| b.label_for(host.pad.kind())).unwrap_or_default(), held)
            }
        };
        let control = rows.labeled(ui, cx, name, true);
        let pressed = rows.keys().is_some_and(|k| k.select);
        let listening = self.capture.as_ref().is_some_and(|c| c.fast_forward && c.kind == device);
        let state = if listening {
            BindState::Listening
        } else if held {
            BindState::Held
        } else {
            BindState::Idle
        };
        let rect = Rect::from_min_size(control.min, vec2(control.width().min(260.0 * s), control.height()));
        let (clicked, cleared) = widgets::bind_button(ui, cx, rect, Id::new(id), &label, "Not bound", state);
        if clicked || pressed {
            if pressed {
                cx.sfx(Sfx::Select);
            }
            self.start_fast_forward_capture(device, cx.time);
        } else if cleared {
            match device {
                CaptureKind::Keyboard => self.settings.input.fast_forward_key.0 = None,
                CaptureKind::Gamepad => self.settings.input.fast_forward_button.0 = None,
            }
        }
    }
}
