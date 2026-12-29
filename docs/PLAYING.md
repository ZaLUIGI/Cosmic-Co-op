# Playing FaceShip

Back to the [README](../README.md).

## Trying the 1.1.5 changes

- **Low power** in Graphics selects 720p, 60 FPS, one sample and ordinary filtering.
  It switches off HD textures, upscaling, frame generation, interpolation, sharpening,
  stereo, low latency and path tracing. Try it after a GPU reset. Switching directly
  to another preset restores interpolation and the default frame cap. Reenable other
  options individually. Choosing a preset does not delete your HD pack.
- To go above 60 FPS, enable interpolation or supported frame generation in Display.
  With VSync off, path tracing respects your explicit cap even if the operating system
  reports a 60 Hz screen. Simulation still runs at 60 ticks per second.
- **Side-by-side 3D** in Graphics is experimental. Select half side-by-side on the TV.
  Use 8-bit SDR and turn off sharpening, upscaling, frame generation, VR and path tracing.
  The two views cost extra GPU time. The interface stays at screen depth.
- **Green sky for chroma key** replaces detected camera-centred sky geometry with green for
  an external compositor. It cannot identify every backdrop. FaceShip does not use room cameras.
- In **Immersive**, set World size independently and turn on **Aim around you** to turn
  the picking plane with your head in gameplay. Targets must still be in that plane's view.
  **Automatic camera motion** at 0% keeps tracking your position while holding the base
  orientation. It resets on large jumps. Cutscenes may still move the camera.
- **Physical remote speaker** is opt-in for a real Wii Remote connected through native HID.
  The [speaker protocol](https://www.wiibrew.org/wiki/Wii_Remote#Speaker) needs a two-way
  connection. If a Bluetooth adapter does not pass audio or the speaker is quiet, switch
  it off for the usual audio path. Start at a low volume.
- To convert a small list of [Gecko direct writes](https://wiigeckocodes.github.io/codetypedocumentation.html),
  run `sb4 gecko SB4P01 codes.txt new-mod` using the exact ID for your game and two eight-digit
  hexadecimal words per line. Pick a new folder in your mods directory and enable its
  Riivolution choice. Only use trusted lists for your version. These writes run once at
  startup. Types 00 through 07 are limited to MEM1. Conditional, repeated per-frame,
  pointer and injected-code programs are unsupported. The tool checks the whole list
  before creating a folder. It cannot tell whether the addresses are right for your game.

## What it does

- **The whole game.** Every one of the 250 missions and the eight world maps has been visited on
  Windows, with the game's music and sound (the Wii Remote speaker's sounds default to the PC's
  speakers), its languages (the North American disc's English, French and Spanish; see
  [The game's versions](INSTALLING.md#the-games-versions) for the others) and its saves.
- **Any screen.** Any aspect ratio (16:9, 21:9, 32:9 or custom) with the 3D view widened, not
  stretched, and the menus covering the whole width. Windowed, borderless or exclusive
  fullscreen, on any screen.
- **Any frame rate.** The game keeps its own 60 ticks a second, and frames are drawn between them,
  uncapped or up to a cap (on Linux, the screen's refresh rate by default), so the picture moves
  at your screen's rate.
- **Graphics.** Vulkan, MSAA, a render resolution from 50% to 800% of the window's, native HDR (HDR10 and
  scRGB) with a calibration screen, and on Windows the upscalers NVIDIA DLSS (with Ray
  Reconstruction and frame generation), AMD FSR 3.1 (with frame generation), AMD FSR 4 (a neural
  network, on Radeon RX 6000 cards and newer) and Intel XeSS; on Linux
  NVIDIA DLSS with Ray Reconstruction, through NVIDIA's driver (x86-64), and on Linux and macOS
  the game's own FSR 3.1 upscaler. Linux also accepts a [local SDK 2.x kit](BUILDING.md#linux-fidelityfx-kits) for experimental FSR 4 support. NVIDIA
  Reflex on Windows, and on Linux where NVIDIA's driver offers it. On macOS, HDR through EDR and a
  Low latency mode (experimental).
- **Path tracing.** The whole game can be path traced: light, shadows, light from around and
  reflections, on any GPU with Vulkan ray tracing. NVIDIA cards can use DLSS Ray Reconstruction
  as the denoiser; other cards use the port's own. With the HD texture pack built, surfaces are
  lit as what they are made of: relief, roughness, metal, and lava that gives light of its own.
- **HD textures.** An optional pack of the game's own textures upscaled 4x per side, made on your
  PC from your game files. Texture packs in the Dolphin emulator's format work too, and the
  game can dump its textures to make one.
- **Controls.** Keyboard and mouse, XInput gamepads, and PlayStation, Switch and Steam
  Controller pads through SDL 3 (pointing by turning the pad or by its touchpad, a shake for the
  spin, vibration). A Steam Controller is read as it is, wired or by its wireless puck, with no
  need to add the game to Steam: its gyro and right trackpad point, its back buttons jump (R4),
  spin (R5), crouch (L4) and put the camera behind Mario (L5) until they are bound to something
  else, and its right trackpad's click is A, where it points. Its trackpads tick and click
  under the thumb as Steam's do, the pointer glides on after a flick, and its grips play the
  vibration and the Wii Remote's speaker sounds, as the remote did in your hand. Its prompts
  are its own: A, B, X and Y, L1 to L5 and R1 to R5. On
  Windows, with Steam running, its desktop mouse and keyboard controls are switched off while the
  game runs, and back on when it ends. Every action
  can be rebound, with button prompts for the pad in use. A second player can join on a second
  pad, the mouse or a VR headset's controllers (Co-Star Mode). A real Wii Remote paired with the
  computer can be played as on the console, with its Nunchuk, its pointer by a sensor bar, its
  own shakes and tilts and its vibration (off until switched on; written to the remote's known
  protocol and tested against a simulated remote, and played with by players on Windows). While the game
  waits in a menu, the mouse's left button is A and its right one B.
- **In the game.** A settings menu (F2, a gamepad's View, or both sticks held in) with every option, a real pause, fast-forward, text speed,
  saves kept with backups, and crash reports that are kept. An optional Discord status shows the level,
  stars and lives you have (Game page; off with one switch; see PLAN.md for what it needs); it and
  the button prompts follow the game's language, in all seven of them.
- **VR.** Through OpenXR, three views: a theater mode (the game on a big screen in a room of its
  own), Immersive (the game's world all around you, from the game's own camera) and First person
  (you are Mario: you look round with your head, your hands hold his gloves, and you aim into the
  world in 3D), with snap or smooth turning, a comfort vignette and a World size. In First person
  a second player can play at the monitor, in third person.
- **Mods.** Mods made for Riivolution, as GameBanana's for the game are, replace the game's files
  without the disc's being changed. The launcher's Mods screen switches them on and off, and
  browses and installs GameBanana's with a click (see [Mods](#mods)).
- **The launcher.** Dressed in the game's own graphics, music and sounds (read from your files
  at run time), with every setting, the controls, the game files, the saves and updates.

Left out on purpose: the Wii Remote wrist-strap warning at boot and the HOME menu, which a PC game
has no use for.

## Platforms

| | Windows 10 and 11, x64 | Linux, x86-64 (experimental) | macOS, Apple Silicon (experimental) |
|---|---|---|---|
| Where it stands | played through | builds and passes its tests; played by contributors on an AMD card (the title screen and the intro) and an NVIDIA card (levels, on the monitor and in a headset) | the tools build; the game run through most galaxies on one Mac (an M5 Pro), and to the start of the first level on another (an M6 Mac mini) |
| Setup program | run from a disc's files to a built launcher | run up to the build, under WSL | built on GitHub; not yet run |
| Path tracing | yes | with the port's own denoiser; not yet seen on a Linux GPU | no (MoltenVK has no ray tracing) |
| FSR 3.1 upscaler | AMD's program, or the game's own passes | the game's own passes (run in the game on a Radeon 890M, an Xbox Ally X) | the game's own passes |
| FSR 4 upscaler | AMD's program, on a Radeon RX 6000 or newer | no (FSR 3.1 in its place) | no (FSR 3.1 in its place) |
| Apple MetalFX upscaler | no | no | yes |
| DLSS and Ray Reconstruction | yes | through NVIDIA's driver, on x86-64 (run by a contributor on an RTX 4080 SUPER) | no |
| XeSS, frame generation | yes | no | no |
| NVIDIA Reflex | yes | where NVIDIA's driver offers it | a Low latency mode in its place |
| HDR | yes | KDE Plasma 6 on Wayland, or gamescope | through EDR, on screens that have it |
| HD texture pack builder | yes | built by a contributor on an AMD card (RX 9070 XT: 3400 textures in 37 minutes) | wgpu on Metal, [confirmed on an M4 with 1.1.4](https://github.com/tangerineturtle1/Faceship/issues/21) |
| VR | yes | played in a Meta Quest 3 through WiVRn by a contributor | no |

The game needs a GPU with Vulkan 1.3: on macOS through MoltenVK. The launcher draws with Vulkan
on Windows and Linux, and with Metal on macOS.

Android 13 and newer, on 64-bit ARM, has an app of its own: see [Android](INSTALLING.md#android).

## Playing

Start `target/release/sb4-launcher.exe` (on Linux and macOS `target/release/sb4-launcher`, which
`sb4 build` on Linux also puts in the desktop's app menu as FaceShip Launcher), pick your game
folder or disc image if it does not find it on its own, set your controls, and press Play. The
launcher stays open while you play. The game can also be started on its own: from `game/`, run
`target/release/sb4-game` (`.exe` on Windows). [PLAN.md](../PLAN.md) lists its options.

On desktop, **Game Files → Game Program** selects the program that Play launches. Choose a
trusted build. Changing it can change where the launcher looks for saves. Clear the field to
return to automatic discovery. Neither action moves your saves.

**Center Pointer** can be assigned in the controls for a keyboard or gamepad. Without a gamepad
binding, pressing the right stick still recenters the pointer if the stick button is free.
With a headset, set **World size** separately in Immersive and First person. Immersive starts at
life size. Changing the scale leaves the game's camera movements in place.

On Linux, AMD Anti-Lag can stall after the computer sleeps. FaceShip stops asking the driver
to pace frames after a detected suspend or a half-second driver stall. Restart the game to try
Anti-Lag again. Your saved setting stays the same.

On devices without Vulkan dual-source blending, FaceShip uses a single blend source. Some
transparency and alpha effects may differ. Include the device name, driver and scene in a report.

To start it from Steam (Big Picture, or the Steam Deck's Game Mode), `target/release/sb4 steam`
adds the launcher to Steam as a non-Steam game, for every Steam user on the PC, on Windows and
Linux. Close Steam first (Steam > Exit): while it runs, it writes its own list over the one
added to. Running it again updates the entry instead of adding another, and keeps what you set
on it in Steam.

In the game, F2 opens the settings menu (on macOS also Cmd+,): graphics, sound, controls and the
game's own options, and Quit Game. On a gamepad, press View (Select, Create, −), or press both
sticks in and hold them a moment; on
a real Wii Remote, hold Home; in VR, press both controllers' sticks in and hold them (on Vive
wands and other controllers without sticks, both menu buttons). Settings are kept in one file the
launcher and the game share (on Windows in `%APPDATA%\sb4-recomp`, on Linux in
`~/.config/sb4-recomp`). Where the launcher does not find the game program (a launcher run in a
sandbox, say), `game_program = "<path to sb4-game>"` under `[game]` in that file tells it where
the program is. On a system where the launcher's first start cannot show its message box (on
Linux it needs zenity), `sb4-launcher --game-folder <extracted game folder>` gives it the game's
folder.

**A real Wii Remote.** Under Controls, switch on *Play with a real Wii Remote*, pair the remote
with the computer's Bluetooth and press a button on it. On Windows, as other programs that read
Wii Remotes describe it (not tried here): in Control Panel's Devices and Printers choose Add a
device, hold 1 and 2 on the remote so its lights blink, pick it (it is listed as Nintendo
RVL-CNT-01, a later remote as Nintendo RVL-CNT-01-TR), and when a code is asked for go on
without one (the remote has none that can be typed); a remote paired this way may want pairing
again each time it has been switched off. The remote's
buttons are the game's own, a Nunchuk plugged into it is read, and its shakes and tilts are
yours: the spin is a shake, and the Star Ball and Fluzzard are steered by holding the remote as
the game shows. It points by a sensor bar whose lights are on (the console's own bar with the
console on, a bar with its own power, or two candles a hand apart); say under Controls whether
the bar is above or below the screen. Without a bar the mouse keeps pointing. The keyboard, the
mouse and gamepads go on working beside it, its Home button held a moment opens the settings
menu, and a second remote can be the second player's (Second player, *Wii Remote 2*). To switch a
remote off, hold its power button. This was written to the remote's known protocol and tested
against a simulated remote; a player on Windows has since played with a real remote and Nunchuk
([issue 52](https://github.com/tangerineturtle1/Faceship/issues/52)), paired with a program of its
own for that, WiinUSoft ([PLAN.md](../PLAN.md), "A real Wii Remote", says what is and is not checked).
If yours does not work, the game's log (its `[input]` lines) says how far it got: please send it
with your report. On Linux the system's own driver also talks
to a paired remote and the device needs to be readable by your user. On macOS the game finds
and connects the remote itself over Bluetooth, as the Dolphin emulator's macOS build does: it
need not be paired in System Settings. With the setting on, press 1 and 2 together (or the
red button under the battery cover) so its lights blink, and the game's Bluetooth search
should find it within a few seconds. The first time, macOS asks whether FaceShip may use Bluetooth: allow it
(Privacy & Security, Bluetooth). This needs the game run from FaceShip.app, whose Info.plist
says why it uses Bluetooth; a remote that macOS has connected as a HID device itself is read
through SDL instead. The macOS way has not been tried with a real remote at all: its
`[input] Bluetooth:` lines say how far it got (a search, a remote found, the connection, each
of its two channels, the first report).

A texture pack made for the game in the Dolphin emulator's format (a folder of `tex1_...` PNG or
DDS pictures) can be shown too: choose its folder under Graphics in the launcher. Its pictures
come before the HD pack's copies; a texture it has no picture for, or whose file cannot be read,
keeps the HD pack's copy (or the game's own). A pack laid out as Dolphin has it, a folder for
each game ID (`SB4E01`, `SB4P01`, `SB4J01`, `SB4W01`, or `SB4` for any version), is read whole,
as a texture is the same picture in every version: where two folders have a picture for the
same texture, the one of the version you play comes first, then `SB4`. To make one, turn on
Dump textures there (the game then writes each texture it shows to `texture-dump` beside the
settings file, in a folder named for the version, `SB4E01` for instance; a texture another
version dumped already is not dumped again), or write them all at once with
`sb4-hd-pack export <game-folder> <out-folder>`; [PLAN.md](../PLAN.md), "Texture packs and texture
dumping", says what is read and what is not. Dumped pictures are game data: keep them out of the
repository.

## Mods

On desktop, **Game Files → Mods Folder** changes where the launcher installs mods and the game
reads them. Select the parent of the individual mod folders. Clear the field to use `mods`
next to `settings.toml` again. Existing files stay where they are. If you set `mods_dir` in the
`[game]` section by hand, a relative path starts at the settings file's folder.

Under **Mods → Loadouts**, save the enabled folders in their current order. Selecting a loadout
takes effect on the next start. Missing folders are listed and kept in the saved loadout so
you can reinstall them. A loadout does not copy mod files.

Mods made for Riivolution can be played, as GameBanana's mods for the game come: a folder laid
out as the root of an SD card for Riivolution (`riivolution/*.xml` and the files they name). In
the launcher, Home, Mods lists the mods in the selected folder, each
switched on or off for the game's next start (where two replace the same file, the one turned on
first wins), and browses GameBanana's mods for the game, with their pictures, descriptions and
credits. Install takes one with a click: only a file GameBanana's own scan calls clean, from
GameBanana's hosts, with its checksum checked; a zip is unpacked by the launcher, a 7z or rar by
a program of your system's (bsdtar, 7-Zip, unrar or unar), which must be there. The disc's files are never changed:
the game reads a mod's files in their place. A mod can replace the disc's files and add new
ones, change the game's code (its `<memory>` patches, run by a small interpreter) and keep a
save of its own; parts of a file, a whole `main.dol` and Ocarina hooks are not applied, and the
game's log says so (`[mods] not applied: …`). [PLAN.md](../PLAN.md), "Mods", has the details.
