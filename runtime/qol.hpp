#pragma once

// Optional single-player conveniences ("quality of life"). Each option is one row of kQolTable:
// its settings.ini key, its label on the Settings > Gameplay page, and its choices. A value is the
// index of a choice; `def` is the choice a fresh install gets. Most options default to the game's
// own behaviour; the ones marked "on by default" below were asked for as defaults (settings files
// from before get them once: LauncherSettings, defaults_version).
//
// The table is shared by the frontend (settings file and menu) and the runtime (Machine::qol), so a
// new option is one enum entry plus one table row; its hooks read Machine::qolValue().

#include <array>
#include <atomic>
#include <cstdint>
#include <cstring>

namespace g2c {

enum class Qol : int {
    CosmicGuide,  // the Cosmic Guide may appear after repeated deaths
    MusicVolume,  // music (streams and sequences), 0..100% in steps of 10
    SfxVolume,    // sound effects, 0..100% in steps of 10
    LodDetail,    // model detail and shadow distance: normal, high (3x), maximum
    FastText,     // holding B speeds up dialogue text
    BackupOnSave, // back up GameData.bin after each in-game save too (not only at start)
    LowHpBeep,    // the repeating beep at 1 HP
    SkipIntros,   // A or Start skips a galaxy's opening fly-in, even the first time
    SkipCutscenes,// A or Start skips a cutscene the game lets you skip once seen (boss intros), even the first time;
                  // holding Start fast-forwards the others and talks
    AimAssist,    // gamepad pointer without gyro: off, light, strong
    FreeCamera,   // the D-Pad and the mouse (middle button) turn the camera freely (off: the game's camera)
    PauseRestart, // in a stage's pause menu, - (Minus) asks to restart the stage
    PauseSwitch,  // in a stage's pause menu, 1 asks to switch between Mario and Luigi
    ButtonPrompts,// button icons in text: auto (last device used), wii, xbox, playstation, switch, keyboard
    FastBank,     // the Star Bit bank's arrows move Star Bits 5x as fast
    KeepMedals,   // a Comet Medal goes into the save data when picked up, not only when the stage is cleared
    NonStopGreen, // a Green Star is kept and play goes on, while another new one is still in the stage
    QuickPause,   // + or - opens the pause menu as soon as it is pressed (the game wants it held 0.2 s)
    Character,    // who you play as (characters.hpp); picked from the pause menu's Character button
    ToadColor,    // Toad's colour: the game's own Toad colours (Kinopio's ColorChange.brk)
    YoshiColor,   // Yoshi's colour (his green repainted)
    CometMode,    // a mission without a comet of its own plays as a comet: off, Daredevil (1 health), Speedy (a timer), both
    CometTime,    // Speedy's time limit
    BankLimit,    // the Star Bit bank holds 65,535 (its 16-bit save field) instead of 9,999
    GreenRadar,   // a chime that quickens near a Green Star you don't have yet
    Odyssey,      // a Power Star (not a Grand Star) is kept and saved, and play goes on in the stage
    AudioEffects, // the sound DSP's echo lines, per-voice filters and oscillator voices
    PowerUps,     // Wii Remote 1 and 2 switch power-ups during play (off by default)
    PauseUnfocused, // the window in the background mutes the game, and in solo play stops it (on by default; last: kMsgQol sends these in order)
    Count
};
constexpr int kQolCount = static_cast<int>(Qol::Count);

struct QolInfo {
    const char* key;        // settings.ini key
    const char* label;      // menu label, before ": <choice>"
    const char* ids[16];    // settings.ini values, one per choice
    const char* names[16];  // menu names, one per choice
    int count;              // choices
    int def;                // default choice
};

inline constexpr std::array<QolInfo, kQolCount> kQolTable = {{
    {"cosmic_guide", "Cosmic Guide", {"on", "off"}, {"On", "Off"}, 2, 0},
    {"music_volume", "Music volume", {"0", "10", "20", "30", "40", "50", "60", "70", "80", "90", "100"},
     {"0%", "10%", "20%", "30%", "40%", "50%", "60%", "70%", "80%", "90%", "100%"}, 11, 10},
    {"sfx_volume", "Effects volume", {"0", "10", "20", "30", "40", "50", "60", "70", "80", "90", "100"},
     {"0%", "10%", "20%", "30%", "40%", "50%", "60%", "70%", "80%", "90%", "100%"}, 11, 10},
    {"lod_detail", "Detail distance", {"normal", "high", "max"}, {"Normal", "High", "Maximum"}, 3, 0},
    {"fast_text", "Hold B for fast text", {"off", "on"}, {"Off", "On"}, 2, 1},  // on by default
    {"backup_on_save", "Back up after saving", {"on", "off"}, {"On", "Off"}, 2, 0},
    {"low_hp_beep", "Low health beep", {"on", "off"}, {"On", "Off"}, 2, 1},  // silenced by default
    {"skip_intros", "Skip galaxy intros", {"off", "on"}, {"Off", "On"}, 2, 1},  // on by default
    {"skip_cutscenes", "Skip cutscenes", {"off", "on"}, {"Off", "On"}, 2, 1},  // on by default
    {"aim_assist", "Pointer aim assist", {"off", "light", "strong"}, {"Off", "Light", "Strong"}, 3, 1},  // light by default
    {"free_camera", "Free camera", {"off", "on"}, {"Off", "On"}, 2, 1},  // on by default
    {"pause_restart", "Pause: - restarts stage", {"off", "on"}, {"Off", "On"}, 2, 1},  // on by default
    {"pause_switch", "Pause: 1 swaps Luigi", {"off", "on"}, {"Off", "On"}, 2, 1},  // always on
    {"button_prompts", "Button icons", {"auto", "wii", "xbox", "playstation", "switch", "keyboard"},
     {"Auto", "Wii", "Xbox", "PlayStation", "Switch", "Keyboard"}, 6, 1},
    {"fast_bank", "Fast Star Bit bank", {"off", "on"}, {"Off", "On"}, 2, 1},  // always on
    {"keep_medals", "Medals count at once", {"off", "on"}, {"Off", "On"}, 2, 1},  // on by default
    {"nonstop_green", "Non-stop Green Stars", {"off", "on"}, {"Off", "On"}, 2, 1},  // on by default
    {"quick_pause", "Pause on a quick press", {"off", "on"}, {"Off", "On"}, 2, 1},  // on by default
    {"character", "Character", {"mario", "luigi", "wario", "waluigi", "toad", "princess_luigi", "peach", "rosalina", "chimp", "yoshi", "daisy", "custom1", "custom2", "custom3", "custom4"},
     {"Mario", "Luigi", "Wario", "Waluigi", "Toad", "Princess Luigi", "Peach", "Rosalina", "Chimp", "Yoshi", "Daisy", "Custom 1", "Custom 2", "Custom 3", "Custom 4"}, 15, 0},
    {"toad_color", "Toad colour", {"red", "blue", "yellow", "green", "purple"}, {"Red", "Blue", "Yellow", "Green", "Purple"}, 5, 0},
    {"yoshi_color", "Yoshi colour", {"green", "red", "blue", "yellow", "pink", "light_blue", "purple", "orange", "black", "white", "fire", "cyan", "olive"},
     {"Green", "Red", "Blue", "Yellow", "Pink", "Light blue", "Purple", "Orange", "Black", "White", "Fire", "Cyan", "Olive"}, 13, 0},
    {"comet_mode", "Comet mode", {"off", "daredevil", "speedy", "both"}, {"Off", "Daredevil", "Speedy", "Daredevil + Speedy"}, 4, 0},
    {"comet_time", "Speedy time", {"60", "90", "120", "180", "240", "300", "420", "600"},
     {"1:00", "1:30", "2:00", "3:00", "4:00", "5:00", "7:00", "10:00"}, 8, 4},
    {"bank_limit", "Star Bit bank limit", {"65535", "9999"}, {"65,535", "9,999"}, 2, 0},  // always 65,535 (asked for)
    {"green_radar", "Green Star radar", {"off", "on"}, {"Off", "On"}, 2, 0},
    {"odyssey", "Odyssey mode", {"off", "on"}, {"Off", "On"}, 2, 0},
    {"audio_effects", "Audio effects", {"on", "off"}, {"On", "Off"}, 2, 0},
    {"powerup_switcher", "Power-up switcher", {"off", "on"}, {"Off", "On"}, 2, 0},
    {"pause_unfocused", "Pause in background", {"off", "on"}, {"Off", "On"}, 2, 1},  // on by default
}};

// The Settings > Gameplay page's explanation line for each option, in table order.
inline constexpr std::array<const char*, kQolCount> kQolHelp = {{
    "Off stops the Cosmic Guide from offering to finish a level for you after repeated deaths.",
    "Volume of the music.",
    "Volume of sound effects and voices.",
    "How far away models keep full detail and shadows stay visible. High and Maximum ask more of the GPU.",
    "Hold B while someone talks to make the text appear about 5x faster.",
    "Also keeps a backup copy of your save after every in-game save, not only when the game starts.",
    "Off silences the beep that repeats while Mario has 1 health left.",
    "A or Start skips a galaxy's opening fly-in, even on your first visit.",
    "A or Start skips boss intros, even the first time. Holding Start fast-forwards other cutscenes and talks.",
    "Gently pulls the pointer toward nearby targets while you aim with the gamepad stick.",
    "The D-Pad, or the mouse with its middle button held, turns the camera all the way around and up and down, and it stays there. C puts it back to the game's own camera. 2D sections keep the game's camera. D-Pad up tilts it instead of the first-person view.",
    "In a stage's pause menu, - (Minus) asks to restart the stage.",
    "In the pause menu, on the World Map or on the Starship, button 1 asks to switch Mario and Luigi.",
    "Which controller's button pictures the game shows. Auto follows the device you used last.",
    "Holding the Star Bit bank's arrows moves Star Bits 5x faster. You can still stop at any amount.",
    "A Comet Medal counts the moment you pick it up, even if you leave the stage without a star.",
    "Grabbing a Green Star keeps it and lets you play on, while another new one is still in the stage.",
    "The game opens the pause menu only after + (or -) is held for 0.2 s, so quick taps do nothing. On: it opens as soon as you press.",
    "Who you play as. Pick from the pause menu's Character button to switch at once; a change here applies from the next stage.",
    "Toad's colour (his spots and vest), from the game's own Toad colours. Applies the next time Toad is picked or a stage starts.",
    "Yoshi's colour. Applies the next time Yoshi is picked or a stage starts.",
    "Plays missions as a comet: Daredevil (1 health, coins don't heal) and/or Speedy (beat the clock). Applies when a mission starts; missions with their own comet are unchanged.",
    "How long Speedy gives you to get the star. Applies when a mission starts.",
    "How many Star Bits the Banktoad can keep. The game stops at 9,999; 65,535 is as many as the save file holds. Mario still carries up to 9,999.",
    "A soft chime plays near a Green Star you don't have yet, faster as you get closer.",
    "Grabbing a Power Star saves it and lets you keep exploring the stage; leave from the pause menu. Grand Stars end the stage as usual.",
    "The game's echo (reverb), muffling filters (underwater, distance) and synthesized tones. Off plays every sound dry, as before.",
    "Press 2 (or 1) during play to switch to the next (or previous) power-up: Normal, Fire, Ice (only with its files added as a mod), Bee, Spring, Boo, Cloud, Rock, Flying and Rainbow Star. Applies when a stage starts. Solo play only: it's off while you host or join co-op.",
    "Clicking another window pauses the game and its sound until you come back. In co-op the game keeps running (the others still play) and only goes quiet."
}};

inline const QolInfo& qolInfo(Qol q) { return kQolTable[static_cast<int>(q)]; }

// Options that are always on now (asked for): they have no row on the Gameplay page, and the
// settings file can't turn them off (LauncherSettings::load puts them back to the table's default,
// which is their "on").
inline constexpr std::array<Qol, 8> kQolAlwaysOn = {{Qol::FastText, Qol::BackupOnSave, Qol::PauseRestart, Qol::PauseSwitch, Qol::BankLimit,
                                                     Qol::FastBank, Qol::KeepMedals, Qol::QuickPause}};
constexpr bool qolAlwaysOn(int i) {
    for (Qol q : kQolAlwaysOn)
        if (static_cast<int>(q) == i) return true;
    return false;
}
// The power-up switcher (CMake G2C_POWERUP_SWITCHER, on by default) works in solo play only: hosting
// or joined it is off and its Settings row is hidden.
#ifdef G2C_POWERUP_SWITCHER
inline constexpr bool kPowerUpSwitcher = true;
#else
inline constexpr bool kPowerUpSwitcher = false;
#endif
// The power-up bar (src/powerup_bar.cpp): the player mode picked there (-1: none), and, from the switcher, the
// modes it can give now (bit 1 << mode; 0: switcher not usable) as of VI frame gPowerUpTick, and Mario's mode.
inline std::atomic<int> gPowerUpPick{-1};
inline std::atomic<std::uint32_t> gPowerUpModes{0};
inline std::atomic<std::uint64_t> gPowerUpTick{0};
inline std::atomic<int> gPowerUpNow{0};
constexpr bool qolHidden(int i) { return qolAlwaysOn(i) || (!kPowerUpSwitcher && i == static_cast<int>(Qol::PowerUps)); }
// The options the Gameplay page shows, in table order.
inline constexpr int kQolShownCount = [] {
    int n = 0;
    for (int i = 0; i < kQolCount; i++) n += qolHidden(i) ? 0 : 1;
    return n;
}();
inline constexpr std::array<int, kQolShownCount> kQolShown = [] {
    std::array<int, kQolShownCount> out{};
    int n = 0;
    for (int i = 0; i < kQolCount; i++)
        if (!qolHidden(i)) out[n++] = i;
    return out;
}();

// Online co-op: the options the host decides for everyone (stage rules, pace, what reaches the
// shared save). The others stay each player's own.
inline constexpr std::array<Qol, 10> kQolHost = {{Qol::CosmicGuide, Qol::SkipIntros, Qol::SkipCutscenes, Qol::KeepMedals, Qol::NonStopGreen,
                                                  Qol::CometMode, Qol::CometTime, Qol::BankLimit, Qol::Odyssey, Qol::PowerUps}};
constexpr bool qolHostDecides(int i) {
    for (Qol q : kQolHost)
        if (static_cast<int>(q) == i) return true;
    return false;
}

// The choice index for a settings.ini value (also accepts 1/0/true/false for two-choice on/off
// options), or -1 if it isn't one of the option's choices.
inline int qolParse(const QolInfo& info, const char* v) {
    for (int i = 0; i < info.count; i++)
        if (std::strcmp(info.ids[i], v) == 0) return i;
    if (info.count == 2 && std::strcmp(info.ids[0], "on") == 0) {
        if (!std::strcmp(v, "1") || !std::strcmp(v, "true")) return 0;
        if (!std::strcmp(v, "0") || !std::strcmp(v, "false")) return 1;
    }
    return -1;
}

}  // namespace g2c
