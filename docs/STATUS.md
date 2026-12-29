# Status and safety

Back to the [README](../README.md).

**Version 1.1.4.** Windows is the main platform: the whole game has been played on it. The Linux
and macOS ports are experimental: contributors have played on Linux, on the monitor and in a VR
headset, and on a Mac the game has been run through most galaxies. The Android version is new in
1.1.4 and has not been tried on a device yet (see [Android](INSTALLING.md#android)). 1.1
is the first update with new features since 1.0: all four versions of the game, mods, a real Wii
Remote, two new ways to play in a VR headset (Immersive, and First person through Mario's eyes),
path tracing that lights surfaces by what they are made of and runs much faster, AMD FSR on every
system and Apple's MetalFX on a Mac, and many fixes (see [Status](#status)). From 1.1.2 on, a
copy the setup program made updates itself from its launcher (see [Updates](INSTALLING.md#updates)). 1.1.4
brings an app for Android and AMD FSR 4, reads the Steam Controller without Steam, and mends what
a reading of the whole code turned up.

## Status

1.0.0 was the first release. 1.0.1 repaired its setup programs on all three systems, worked around
a crash of one graphics driver on Linux and gave the programs the name FaceShip;
[its release notes](https://github.com/tangerineturtle1/Faceship/releases/tag/v1.0.1) say how far
those repairs were tried.

1.1.4 brings an app for Android, AMD FSR 4 and evenly spaced pictures with path tracing on Radeon
cards on Windows with VSync off (a contributor's work, tried on one card), reads the Steam Controller
as it is, reads an Index controller's grips by how hard they are squeezed, mends a build stopped by a
damaged download by itself, and has the repairs from a reading of the whole code, Change Version from
the launcher among them
([its release notes](https://github.com/tangerineturtle1/Faceship/releases/tag/v1.1.4)).
1.1.3 makes Linux's setup program an AppImage, brings DLSS with Ray Reconstruction to Linux
through NVIDIA's driver, and has fixes for Linux's speed and pictures, gamepads in a VR headset,
the launcher on minimal Linux systems and the Mac's pack builder, and contributors' work for
Qualcomm's Adreno driver and a watch for the game's failures
([its release notes](https://github.com/tangerineturtle1/Faceship/releases/tag/v1.1.3)).
1.1.2 lets a copy the setup program made update itself from its launcher
([its release notes](https://github.com/tangerineturtle1/Faceship/releases/tag/v1.1.2)).
1.1.1 is the first update with new features since 1.0
([its release notes](https://github.com/tangerineturtle1/Faceship/releases/tag/v1.1.1) list them
all; 1.1.0 was tagged the same day and not published: 1.1.1 is that with its headset wipes and
fades and steadier pictures between Ray Reconstruction's):

- all four versions of the game, each in its own languages, and Language: Automatic;
- mods, GameBanana's among them, installed from the launcher;
- a real Wii Remote, and mouse clicks in the game's menus;
- the Immersive and First person views in a VR headset, with comfort settings, and two players
  with one headset;
- path tracing that lights surfaces by what they are made of and runs much faster, with Mario's
  shadow falling straight under him while he is in the air;
- AMD FSR 3.1 on every system, a steadier picture with DLSS and Ray Reconstruction (the stars stay
  in the sky), and many fixes;
- Discord status, and Add to Steam on Windows and Linux.

How far it was tried. On Windows the whole game plays: every mission and world map has been
visited, and each option above was tried in the game ([PLAN.md](../PLAN.md) has the measurements).
On Linux, contributors have played with a GPU: on an AMD card to the title screen and the intro
(KDE Plasma 6, and inside gamescope), and on an NVIDIA card in levels, on the monitor and in a
Meta Quest 3 through WiVRn; several of this release's Linux changes are checked by builds and
tests only. On a Mac the game has been run through most galaxies on an M5 Pro, with MetalFX, the
game's own FSR passes and frames drawn between the game's, and by a contributor up to the start
of the first level on an M6 Mac mini. Not yet tried: FSR 4 on any card but a Radeon RX 7900 XT, the
path tracer's new passes for what is seen through on Intel cards and on Linux, the Android app on a
device, a real Wii Remote
on Linux or macOS (players have used one on Windows), Discord status with a real
Discord, Add to Steam with a real Steam client or in the Steam Deck's Game Mode, FaceShip
inside RecompLauncher itself (its two steps were run as it runs them, on Windows), the VR
servers Virtual Desktop, Meta Link, Monado and ALVR, and SteamVR on Linux, the fades and the
wipe over the whole view of the Immersive and First person views in a headset (they were
checked in pictures of what an eye is shown, drawn without one), and the switch to Rust for
Microsoft's tools on a PC whose default Rust is the GNU one.

Known gaps:

- In the HD pack, the textures whose smaller mip levels are painted to change with distance
  (cloud layers, lava, some grass) still show their originals.
- In the Immersive and First person views, some of the game's screen effects are not yet right
  in the headset: wipes the game draws in 3D, and effects it places by where they are on the
  screen.
- On Linux, the game's sound and pads have not been reported on; the HD texture pack builder has
  been run by one contributor (on an AMD card); and HDR needs KDE Plasma 6 on Wayland or
  gamescope.
- On macOS there is no path tracing, DLSS, XeSS or VR: the upscalers are Apple's MetalFX and the
  game's own FSR passes, a Low latency mode stands in for Reflex, and HDR goes through EDR. With
  VSync on, a Mac shows fewer pictures than its screen could (not yet known why: with it off the
  picture keeps up). `sb4 build` makes `FaceShip.app`, which has not yet been tried on another
  Mac.

[PLAN.md](../PLAN.md) has the design, the measurements and what is open.

## Is it safe?

Only what was checked is written here; [PLAN.md](../PLAN.md), "Is it safe? The audit of 16 December
2026", has the numbers.

- **Which Rust.** The stable one from [rust-lang.org](https://www.rust-lang.org), never nightly: the
  code uses no unstable feature. Rust 1.99.1 is the oldest asked for, because 1.96.1, 1.97.1,
  1.98.1 and 1.99.1 are point releases that fixed bugs in the compiler (code it compiled wrongly),
  and the newer the stable release, the fewer such bugs are left in it. Setup, `sb4 build` and
  `sh sb4.sh` update an older Rust that came with rustup (`rustup update stable`) and say what to
  do for any other. The newest stable one is fine, and is what rustup gives. On Windows it is the
  one for Microsoft's tools (`x86_64-pc-windows-msvc`, rustup's default there): where the default
  Rust is for the GNU tools (`x86_64-pc-windows-gnu`), setup and `sb4 build` add rustup's stable
  Rust for Microsoft's tools beside it, and builds use that one.
- **What "unsafe" means.** Rust checks memory use for you, except in blocks marked `unsafe`, where
  the programmer promises it by hand. It is not a label for dangerous software, and not another
  version of Rust: it is part of the stable language, and every program that talks to a graphics
  card, a window system or a C library (Vulkan, SDL, Windows) has such blocks, as the libraries it
  uses do. This project has about 1,200 by hand, and three in ten say in a comment why they are sound.
  They are in the graphics, window, audio, gamepad and system-call code and in the memory the
  recompiled game runs in, and the code that translates the game has about 50,000 more
  (calls between its parts, written by `sb4 recompile`). The crates that read your game's disc
  image and files, the settings, the texture packs and the downloads have none, and the compiler is
  told to refuse any (`#![forbid(unsafe_code)]`); the readers are also tried with damaged and
  hostile files in the tests.
- **What it downloads, and from where.** All over https, from the maker's own page, and each file
  is compared with a fixed SHA-256 (a git object id for AMD's files) before it is used; one that
  does not match is deleted. Rust's installer (static.rust-lang.org, checked against the checksum
  rust-lang.org gives); the upscaler kits you choose, from AMD, Intel and NVIDIA's GitHub pages;
  SDL 3 (libsdl-org's GitHub on Windows and macOS, Debian's package archive on Linux); MoltenVK
  (Khronos' GitHub, macOS); Zig, a C compiler, on a Linux that has none (ziglang.org); the
  upscaling models for the HD pack, from their authors' GitHub pages; the Rust libraries
  (crates.io, locked to exact versions by `Cargo.lock`). For updates, a copy the setup program made asks
  GitHub (api.github.com) for the newest release and downloads its setup program from there, checked
  against the release's SHA-256 list; a git checkout goes through your own `git`. The launcher's Mods screen, while you use it, reads GameBanana's list of the
  game's mods and their pictures (gamebanana.com's API and image host), and Install downloads a
  mod's file from GameBanana's hosts only (after a redirect too), only when GameBanana's own scan
  calls it clean, and keeps it only when its MD5 is the one GameBanana gives: that catches a
  damaged download, but as the checksum comes from the same site as the file, it is no proof of
  who made it. On Linux and macOS setup asks before installing system packages (your system's
  package manager, Homebrew); on Windows, before installing Microsoft's build tools (winget).
- **What it sends.** Nothing but those requests, which carry no account, name or identifier of
  yours (the Mods screen's say they come from FaceShip's launcher, with this repository's
  address). The game has no network code of its own; the launcher's is the Mods screen's and the
  question for a new version, which it asks as it starts until you switch Check at Start off;
  and setup and the build tools fetch the files above. The Discord status is on until
  you switch "Discord status" off on the Game page. While it is on and the Discord app is open on
  the same computer, the game tells that app (over a local pipe or socket, not the internet) the
  level you are in, your stars and your lives, when you began playing, the game's name and the
  game's process number; Discord then shows it on your profile. Off, the game does not even connect
  to Discord.
- **How to check.** `rustc --version`; `git grep -n "https://"` lists every address in the source;
  `cargo tree --locked` lists every library; `git grep -nw unsafe -- crates launcher tools` lists
  every `unsafe` (more lines than there are blocks: functions and comments are among them); the pinned checksums are in `crates/kits/src/lib.rs`, `tools/hd-pack/src/models.rs`
  and `tools/sb4/src/sdl.rs`.
