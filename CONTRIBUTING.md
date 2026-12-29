# Contributing to FaceShip

Thanks for helping. This page is what a pull request needs; how the port works is in
[PLAN.md](PLAN.md) (read it by its headings, it is long), and how to build in the
[README](README.md#building).

## The rules

- **Nothing from the game.** No code, data, textures, sounds, text or keys from the disc, and
  nothing made from them: `extracted/` (and `extracted-<game ID>/`, where a second version of the
  game is kept), `game/code` (the generated Rust), `hd/`, `game/nand`, texture dumps,
  screenshots in the repository. They are made on each player's PC from their
  own copy. Pictures for a pull request go in its description, not in a commit.
- **Recompiled, not emulated.** The game's PowerPC code runs as the Rust that `sb4 recompile`
  makes of it; no interpreter or JIT is added.
- **Licences.** FaceShip is GPL-3.0-or-later. Code taken from another project has to have a
  licence that allows that (MIT, Apache-2.0, zlib, BSD, GPL-3.0-compatible) and names the
  project and its licence where it is used.
- **The game's pictures stay faithful.** A change to what is drawn says how it was compared with
  the picture before it, and an option that changes the look is off unless chosen.
- **Windows is the main platform.** It must not get slower or less stable for a change made for
  another system.
- **Downloads and installs.** Every download is https only and checked against a size and a hash
  that the program carries. Nothing is installed into the system, or changed outside FaceShip's
  folder, without the player's say.
- **Texts** are plain, short English a player understands, in every place a person reads them.
- **Tests** come with logic: what can be checked without the game (a parser, a decision, a
  layout) has a test in the same change.

## A pull request

- One topic, from current `main`. A follow-up goes in a new pull request.
- What changes and why, and **how it was tried**: the system, the GPU and driver, and what was
  checked (a run and what it reached, a test, a measurement). For code that only another system
  compiles, "not tried on Windows" is a fine thing to say. A change to code Windows runs too
  (the renderer, sound, input, the launcher) says so, and is tried on Windows before it is
  merged: by you, or by a maintainer.
- The README and PLAN.md change in the same pull request when what they say changes: PLAN.md
  keeps how each part works and what it was checked with.
- Commit messages say what the change does for the game or the player, after the part they
  touch: `Linux: ...`, `Launcher: ...`, `HDR: ...`.

## Before you push

```
cargo test --workspace
cargo clippy --workspace --all-targets
```

The CI runs both on Linux and Windows for every pull request. Only Clippy's errors fail it: its
warnings are many and only shown, so add none, and leave the old ones to changes of their own.

The game itself is built from your own game files (`target/release/sb4 build`), so a change to
the game's side is tried by running it.

## Trying the game without playing it

The game (`game/target/release/sb4-game`, `.exe` on Windows) takes options for runs that check
something on their own (PLAN.md, *Build and run*, lists them all). These runs need the game built
from your own files and a Vulkan 1.3 graphics card, so none of them can run on the CI:

- `--timeout <s>` ends the run; `--headless --mute` runs without a window or sound (frame-numbered
  presses, `--stick`, `--point` and `--dump-frames` need the window, so not with `--headless`).
- `--stage <galaxy>[:<scenario>]` goes straight to a galaxy, from a save that has reached
  Starship Mario (the game waits until it is there, then asks for the galaxy); `--press <button>@f<frame>`, `--stick` and `--point` play scripted input.
- `--dump-frames <dir> --dump-every <n>` writes the frames shown as PNGs; `--frame-log <file.csv>`
  writes each frame's CPU and GPU times.
- `--vk-validation` turns on the Khronos validation layer.
- `--settings <file>` and `--nand <dir>` keep a test's settings and saves apart from yours (a
  crash report then goes beside that settings file).

On Linux a run can draw out of sight inside gamescope, on the real GPU:
`gamescope --backend headless -W 854 -H 480 -- game/target/release/sb4-game --window 854x480 ...`.

A crash leaves a report in the `crashes` folder beside the settings file (`%APPDATA%\sb4-recomp`
on Windows, `$XDG_CONFIG_HOME/sb4-recomp` or `~/.config/sb4-recomp` on Linux,
`~/Library/Application Support/sb4-recomp` on macOS), with the game's threads and where each
was. Attach it to an issue or a pull request that fixes a crash, with `game.log` from the same
folder when the launcher started the game (run on its own, the game writes to the terminal).
