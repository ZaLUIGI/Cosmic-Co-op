# Installing FaceShip

Back to the [README](../README.md).

## Bring your own game

This repository and its releases hold no game code, data, assets or console keys. The game's
program is made on your PC from your own copy of the game, so it is never in a release. The
launcher's look and sound also come from your game files, read at run time.

You need your own copy of the game, of any of its versions, extracted to a folder: `extracted/` in
the checkout (a second version goes in `extracted-<game ID>/`, such as `extracted-SB4P01/`). Either
let the tools do it:

```
target/release/sb4 extract <disc image> --out extracted
```

or let the setup program do it (see [Installing](#installing)), or use the launcher's Extract
Disc, or Dolphin (right-click the game, Properties, Filesystem, Extract Entire Disc). WIA and RVZ
images need nothing else. WBFS, ISO and CISO images are encrypted: they also need the Wii's
common key, which you supply as a file with `--common-key <file>` (the setup program looks for a
small file with "key" in its name beside the image or itself, checks it against the disc, and
otherwise asks for it).

The recompiler reads the extracted folder and generates the game's code into `game/code`. That
folder, the extracted files, saves (`game/nand`), the HD pack and build output are all
git-ignored and stay on your machine.

## The game's versions

Four versions of the disc can be used. A disc image or an extracted folder of any of them is
found and named by the setup program, and the launcher.

| Version | Game ID | Languages |
|---|---|---|
| North America | `SB4E01` | English, French, Spanish |
| Europe | `SB4P01` | English, French, German, Italian, Spanish |
| Japan | `SB4J01` | Japanese |
| Asia (Taiwan and Hong Kong) | `SB4W01` | Traditional Chinese |

Korea's (`SB4K01`) is not supported yet: setup says so. Another game is refused, and a `.7z`
archive is not read (unpack it first, then give setup the disc image or folder that comes out).

- **The same in all four:** the levels, the art and the music, the controls, the graphics, the HD
  texture pack (one pack serves all four) and the saves: a save made in one version also loads in
  the others, though each version keeps its own.
- **What differs:** the game's own text and fonts, and so its languages (the table above; Japan's
  and Asia's have one, so the language setting cannot be changed there), about a hundred
  textures that have words in them (Europe's 165, Japan's 114, Asia's 103), and the game's
  program, which is built from your disc and is for one version at a time. The launcher's own
  words are in English, French and Spanish, and in English for the other languages. The button
  prompts and the Discord status are in the game's language, in all seven: English, French,
  German, Italian, Spanish, Japanese and Chinese.
- **Changing version:** run the setup program again with the other disc image or folder (it
  asks which one when it finds several). The copy is changed to that version: the first
  version's game files stay in `extracted/`, the next one's go in `extracted-<game ID>/`, no
  save is touched, and the game's program is built again for the new version, some minutes the
  first time for each. In the launcher, choose the other version's folder on the Game Files
  screen: Play then offers to put the right program in place, in a second where it was built
  before. In a checkout, `sb4 build <folder> --game-only` makes the game's program for that
  folder's version and nothing else.

## Installing

The simplest way is the setup program, one file that does everything. From the repository's
Releases page, download the one for your system:

- Windows 10 and 11: `FaceShip-Setup-v1.1.4-windows-x64.exe`
- Linux, x86-64 (experimental): `FaceShip-Setup-v1.1.4-linux-x86_64.AppImage`
- macOS, Apple Silicon (experimental): `FaceShip-Setup-v1.1.4-macos-arm64.zip`

For Android there is an app beside them, and a computer is needed too: see [Android](#android).

Put your disc image (or extracted game folder) beside it, or leave it in your Downloads, Desktop
or Documents folder, and start it:

- **Windows:** double-click it. It is not signed, so Windows may say "Windows protected your
  PC": choose More info, then Run anyway.
- **Linux:** allow it to run as a program (in the file manager's Properties, or
  `chmod +x FaceShip-Setup-v1.1.4-linux-x86_64.AppImage` in a terminal), then double-click it or
  start it from a terminal. Its window needs Vulkan; where none can open, it asks in a terminal
  instead. It is an AppImage, which runs in place through the system's FUSE; where there is none,
  start it from a terminal with `--appimage-extract-and-run` after its name.
  On a Steam Deck, do this in Desktop Mode (Steam button, Power, Switch to Desktop). Playing in
  Game Mode still needs device testing. For a library mismatch that happens only inside
  Steam, close Steam and run `target/release/sb4 steam --native` from the installed
  checkout. Choose **FaceShip (Native)** after restarting Steam. Leave Proton off. This optional entry point clears the inherited Linux library search
  path and preloads for the launcher and its children. The Steam overlay can be unavailable.
  To go back, start the normal launcher directly.
- **macOS:** the download is a zip with one app in it, `FaceShip Setup`. Safari unpacks it by
  itself; otherwise double-click the zip. Then double-click `FaceShip Setup`. It is not signed
  with an Apple developer account, so the first time macOS says it could not verify it and
  does not open it: press Done, open System Settings, Privacy & Security, scroll down to
  "FaceShip Setup was blocked", press Open Anyway and confirm. (On macOS 14 and older:
  right-click the app, Open, Open.) After that a double-click starts it. The same from
  Terminal, in the folder it was downloaded to:
  `xattr -dr com.apple.quarantine "FaceShip Setup.app"`, then `open "FaceShip Setup.app"`.
  macOS asks whether it may look in your Downloads folder, then your Desktop, then your
  Documents: that is where it looks for your copy of the game. Keep the game in one of those
  three, or choose it with the button in the window: the first time, macOS starts a downloaded
  app from a place of its own, so a game put beside the app is not seen.

A small window opens, with everything on one page: your game (found by itself and named, with a
list to choose from where several versions are found; or chosen with a button or dropped on the
window), the Wii's common key if your image is encrypted, where FaceShip goes (a `FaceShip`
folder in your home folder, unless you choose another; a copy that version 1.0.0 put in a
`Starship` folder is found and updated where it is), the optional
parts (see [Building](BUILDING.md#building)), on Windows the desktop and Start menu shortcuts, and where
Steam is found, adding FaceShip to it (for Big Picture and the Steam Deck; Steam has to be
closed when the setup ends, or run the setup again later). It says
what it installs first and how much room it needs. Press Install, and it works on its own,
showing how far it has got:

1. It installs what building needs where it is missing: Rust (from rust-lang.org, checked
   against its checksum, and added to your PATH); on Windows, Microsoft's C++ build tools
   (through winget, or by Microsoft's own installer where winget is not there, about 5 GB,
   and it waits until Microsoft's installer is done); on Linux, a C toolchain of its own (Zig,
   from ziglang.org, about 54 MB) and SDL 3 (Debian's build of it) where the system has none,
   downloaded into FaceShip's folder with no password; on macOS, Apple's command line tools (it
   starts their installer and waits for it), and MoltenVK and SDL 3 from their makers'
   releases. What it will install is said in the window before Install is pressed, with the
   sizes.
2. It unpacks FaceShip's source, which it carries, into its folder.
3. It extracts your game into `extracted/` there (or `extracted-<game ID>/` where another
   version is in `extracted/` already).
4. It builds the launcher and the game from your game's files, as `sb4 build` does.
5. It adds the shortcuts, and the Steam entry if you chose it. Then Play starts the launcher.

What it printed is kept in `setup-log.txt` in FaceShip's folder.

What each system needs first:

- **Windows:** nothing; the setup program installs the rest.
- **Linux:** a system with glibc 2.39 or newer for the setup program itself (Ubuntu 24.04,
  Debian 13, Fedora 40, a Steam Deck's SteamOS and newer ones; on an older system, build from a
  checkout with `sh sb4.sh build`), and the Vulkan loader (`libvulkan.so.1`), which comes with
  the graphics driver (a Steam Deck has it). Nothing else is needed to build: no compiler, no
  `pkg-config`, no development packages. Where there is no working C compiler (SteamOS has
  none), setup downloads its own, and where there is no SDL 3 (Ubuntu 24.04), it downloads
  that too, both into FaceShip's folder with no password. Only where the Vulkan loader or SDL 3
  is missing and the system's packages can give it (never on SteamOS) does setup offer to
  install it with your password, which you may decline.
- **macOS:** nothing. Setup starts Apple's command line tools' installer where they are
  missing, which macOS shows in a window of its own (press Install, agree, wait), and goes on
  by itself when it is done. (Where Xcode is installed and its licence was never agreed to,
  setup says so and stops: agree to it, then run setup again.) Homebrew's packages are used
  where they are installed.

If a Windows setup program is started on Linux through Wine or Proton, it says so at once and
tells where the Linux one is: use the Linux one.

The first time takes about 15 minutes on a recent PC: more when Rust or the build tools are
installed first. The optional HD pack takes about 50 minutes on a fast graphics card and can
take hours on Steam Deck. You can leave it unchecked and build it later. Your game is
never downloaded; the internet is needed for Rust, the build's libraries and the optional parts.
If your image is encrypted and you have no key file, make an RVZ image of it with Dolphin (right-
click the game, Convert File), which needs none.

To update, choose Check for Updates on the launcher's Home (see [Updates](#updates)), or run a
newer setup program yourself: it offers the folder it used last, and keeps your game's
files, your choices and the HD pack. (Version 1.0.0 was called
Starship: a copy in a folder named Starship is updated where it is.) To add or leave out an optional part, run it again and
change them. `SHA256SUMS.txt` on the release lists the programs' checksums. The setup program is
`sb4` with the release's source in it, so it takes `sb4`'s commands too, from a terminal:
`FaceShip-Setup-v1.1.4-windows-x64.exe setup <disc image> --out <folder>` asks its questions
there instead (`--common-key <file>`, `--no-shortcuts`, `--no-steam`, `--no-start`, `--yes` to agree to the
installs beforehand, and `sb4 build`'s options also work). On Windows it is a windowed program,
so start it with `start /wait` in cmd, or `Start-Process -Wait -NoNewWindow` in PowerShell, for
the terminal to wait for it.

Or clone the repository with git (or take the source of a release from its page) and build it
as [Building](BUILDING.md#building) says. In a checkout, `target/release/sb4 setup` does all of the above
but the unpacking, with the checkout's own source. In a git checkout the launcher's updates fetch the
new source and build it from your game files (see [Updates](#updates)).

### With RecompLauncher

FaceShip can also be installed with [RecompLauncher](https://recomplauncher.com). A release has a
file for it for each system, `FaceShip-<version>-windows-x64.zip`,
`FaceShip-<version>-linux-x64.tar.gz` and `FaceShip-<version>-macos-arm64.zip`: the setup
program, as `FaceShip`, with [`recomplauncher.json`](../recomplauncher.json) beside it, the file that
tells RecompLauncher how to set FaceShip up and start it.

On RecompLauncher's setup screen, pick your copy of the game (and the Wii's common key for an
ISO, WBFS or CISO image), and tick Rust's licence and, on Windows, Microsoft's for its C++ build
tools, with the HD texture pack if you want it and, on Windows, any of the upscaler kits (each
with its maker's licence). It then builds FaceShip in the game's folder with `FaceShip prepare`,
its setup step: setup itself, with no window and no questions. What setup installs first where it
is missing (Rust; on Windows, Microsoft's C++ build tools) is installed only with its licence
ticked: where one is missing and not ticked, the step says which. (What else a system lacks,
setup installs as it does by itself: on Linux the desktop asks for your password where one of
the system's packages is missing, the Vulkan loader say; on macOS Apple's installer of its
command line tools opens.) Play starts the game itself
(`FaceShip play`), without FaceShip's launcher. Its settings, its saves and its log are in the
game's folder (`recompdata`), where RecompLauncher backs the saves up; RecompLauncher installs
each new release and builds it again, and the launcher's own updates are off there.

The two steps are as RecompLauncher's guide for developers describes them, and were tried as it
runs them, on Windows (a wrong file, a whole build, the same again, and a start), but not yet in
RecompLauncher itself, nor on Linux or macOS.

## Android

There is an app for handhelds and phones (64-bit ARM, Android 13 or newer), begun by Brian Jr as
[FaceShip-Android](https://github.com/BrianJr03/FaceShip-Android). It is this launcher, laid out for a
small screen, with the mods and the settings, and the game can be played on the touch screen or a
gamepad. **It is new in 1.1.4 and has not been tried on a device yet**: the port was played on its
author's, before the app's screens and the touch controls were made anew.

1. Install `FaceShip-v1.1.4-android-arm64.apk` from the Releases page on the device. It holds nothing
   of the game.
2. On a computer with FaceShip installed, make a zip from your copy of the game: the setup program does
   it in a terminal, given the word `android`. It needs Android's NDK beside what setup installed.
3. Copy the zip to the device, and choose it in the app (Game Files, Import Game Bundle).

[android/README.md](../android/README.md) says each step in full, and how to build the app yourself.

## Updates

The launcher looks for a new version as it starts (Home, Check for Updates has the settings).

A copy made by the setup program follows releases. Its launcher asks GitHub which release is the
newest, and installs one as you would by hand, with that release's own setup program: it
downloads the program for your system, checks it against the release's `SHA256SUMS.txt`, and
runs it on the copy with its questions answered. It is built on your PC from your own game
files, you can keep playing meanwhile, and the launcher starts again when it is done. (Copies
of 1.1.1 and earlier have no such launcher yet: run a newer setup program once.) A copy
RecompLauncher installed is updated by RecompLauncher.

In a git checkout, the launcher
follows releases (`vMAJOR.MINOR.PATCH` tags on `main`, whose notes it shows), or every new commit
of `main` if you choose nightly. An update fetches the new source into the checkout and builds it
with `sb4 build` from your own game files, keeping your choices of the optional parts. The
launcher holds no password or token: it goes through the git program, signed in as you are.

Nothing about you is sent either way: only the question which versions exist.
See [launcher/README.md](../launcher/README.md), "Updates".
