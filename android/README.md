# Cosmic Co-op on Android

The game and an app to start it from, for 64-bit ARM devices with Android 13 or newer: handhelds
with controls of their own (the port was made on an AYN Thor) and phones, on their touch screen or
with a gamepad. The port is Brian Jr's work
([FaceShip-Android](https://github.com/BrianJr03/FaceShip-Android)), taken into this repository; it
is under the same licence as the rest (GPL-3.0).

The app's screens are the launcher's own, the same program as on Windows, Linux and macOS, laid out
for a small screen and for fingers: everything on them is drawn from your copy of the game.

**Where it stands.** In the releases from 1.1.4 on. What the app and the game share with the other
systems is one source, tried and tested there. The port was played on its author's devices as the
fork had it; **what was changed since, the app's screens and the touch controls among it, has not
been run on an Android device yet**: please say how it goes in an issue. No path tracing, upscaler
kits or VR.

## Playing on the touch screen

While no gamepad is connected or played on, the Wii Remote's and Nunchuk's buttons are on the screen,
over the picture and beside it (a finger on the screen brings them back, even with a gamepad):

- the stick at the lower left, and above it the + Control Pad, which turns the camera;
- **A** at the lower right, with **B**, **Z**, **C** and the shake (a spin) around it. A thumb between two of
  them presses both: Z and A for a long jump, A and B at the title screen;
- **+** and **−** at the upper right, and at the upper left the Home button, which opens the settings
  menu. So does Android's Back.
- a star at the upper right, where the power-up bar can be opened;
- while others play with you, two people and a speech bubble beside the Home button: the player
  list and the chat, which a second tap closes.

The pointer goes where you touch the picture. A tap shoots a Star Bit there, or chooses what you
touched in a menu; a finger drawn along picks up Star Bits without shooting any.

**Settings, Controls, Touch screen** changes how large they are and how well they are seen, keeps them
there, or takes them away.

## Compatibility in the 1.1.5 draft

Gameplay needs Vulkan 1.3. The OpenGL ES requirement in the app manifest does not enable an OpenGL game renderer.
The single-source blend fallback is intended for devices without dual-source blending,
including some Mali devices. Startup and transparency still need testing on hardware.
The APK cannot compile a disc on the phone. A desktop-built bundle is still required.

## What you need to play

Two things go on the device:

- the app, `FaceShip-<version>-android-arm64.apk` from the
  [Releases page](https://github.com/tangerineturtle1/Faceship/releases), with nothing of the game in it.
  Open it on the device; Android asks once whether your browser or file manager may install apps.
- one zip made from your own copy of the game, on a computer: the game's program, its files and, if
  you like, the HD texture pack.

The app does not update itself: install a newer one over it, and your saves, settings and mods stay.
Uninstalling it deletes them, since they are in the app's own folder. Its ID is `io.github.zaluigi.cosmiccoopr`;
Brian Jr's own app has another, so the two go side by side and share nothing.

### The zip, from your game

The simplest way: start the setup program again on the computer, with the folder the game is in, and press
**Make the phone file**. It downloads Google's Android tools the first time (about 750 MB), which accepts
Google's licence, and leaves the zip in `Cosmic Co-op phone file` in your home folder. The rest of this section
is the same from a terminal.

Works on Windows, Linux and macOS. The computer needs:

- FaceShip, set up from your copy of the game (by the setup program, or built in a checkout);
- Android's NDK, version 28 or newer, which `--accept-android-license` after `android` downloads. Or your own: "NDK (Side by side)" in Android Studio's SDK Manager, or
  [on its own](https://developer.android.com/ndk/downloads) with `ANDROID_NDK_HOME` set to its folder.

Where the setup program made your copy, the same program makes the zip too, in a terminal. On
Windows, in PowerShell:

```powershell
Start-Process -Wait -NoNewWindow "$HOME\Downloads\FaceShip-Setup-v1.1.4-windows-x64.exe" "android"
```

What is to follow `android` goes inside its quotes there: `"android --hd"`. If FaceShip was updated
from its launcher, that program is not in your Downloads: get it from the Releases page first (nothing
has to be set up again).

On Linux: `~/Downloads/FaceShip-Setup-v1.1.4-linux-x86_64.AppImage android`. On a Mac, with the zip
unpacked: `"$HOME/Downloads/FaceShip Setup.app/Contents/MacOS/faceship-setup" android`. In a checkout:

```
sb4 android
```

(`sb4` is `target/release/sb4`, or `cargo run --release -p sb4 --` before it.) With `--hd` after
`android` the zip has the HD texture pack too, if you built it.

It is made from the version of the game that FaceShip plays on the computer. For another that is in
FaceShip's folder too (see [Changing version](../docs/INSTALLING.md#the-games-versions)), name its folder:
`android extracted-SB4P01`. If FaceShip is not found, go to its folder first (`cd <folder>`).

It says what is missing, has rustup add Rust's libraries for Android where they are not there,
recompiles the game, builds it for Android and writes `faceship-game-<game ID>-c<n>.zip`
to `Cosmic Co-op phone file` in your home folder; `--out` names another. `<n>` is the number the app and
the game's library have to agree on, so an app of a later version may ask for a new zip.

Copy the zip to the device (its Downloads folder will do) and pick it in the app with **Game Files,
Import Game Bundle**. It is 1.4 GB, about 2.6 GB with the HD pack, and the device needs that much room
twice while it is imported. After an update of FaceShip on the computer, make the zip again and import
it: the game's own changes come with it, and your saves stay.

Or, with Android's `adb` and the device on a cable: start the app once, put the zip in the app's own
folder, and choose Import Game Bundle, which then takes it without asking for a file and deletes it
once it is in:

```
adb push faceship-game-SB4E01-c2.zip /sdcard/Android/data/io.github.zaluigi.cosmiccoopr/files/import/
```

It is your copy of the game: keep it on your own devices.

The app can also extract a disc image on the device itself (ISO, WBFS, WIA, RVZ). That gives it
the game's files only: the game's program still comes from the zip.

Until there are game files the app has nothing to draw its screens from: it asks in Android's own
windows for one of the two.

### The app

For macOS and Linux (or Git Bash on Windows). It needs Rust with its Android libraries (`rustup target
add aarch64-linux-android`), the Android SDK and NDK, with `ANDROID_HOME` set to the SDK's folder, a JDK
(17 or newer), CMake and [`cargo-ndk`](https://github.com/bbqsrc/cargo-ndk).

```sh
android/fetch-sdl.sh              # SDL 3 for Android, checked against its SHA-256
android/build-front.sh            # the launcher, as the app's home screen (builds libarchive first)
android/build-adrenotools.sh      # loads a Vulkan driver of your choice
cd android && ./gradlew assembleRelease -Pfaceship.shared=true
```

`-Pfaceship.shared=true` is for an app that leaves your computer: it stops if anything of the game
is in the build. The app is signed with the key `keystore.properties` names (see
`keystore.properties.example`), or with your computer's own test key: Android then takes neither for an
update of the other, nor of the releases' app, which has to be uninstalled first. Without
`-Pfaceship.shared=true`, `android/build-game.sh` first puts the game's library in the app, and
`android/make-icon.sh` its icon, from your own files. `-Pfaceship.dev=true` makes a build that takes
the game's options from adb, which `scripts/check-mods.sh` needs; it is not for everyday use, since
any app on the device could pass it some.

## Graphics drivers

Qualcomm's own driver hangs on some of the game's shaders on the devices tried. **Game Files, Graphics
Driver** in the app takes another: Mesa's Turnip as a driver package, which `android/build-turnip.sh`
builds from Mesa's source (macOS and Linux). The app keeps it in its own folder and loads it for the
game alone, through [libadrenotools](https://github.com/bylaws/libadrenotools).

On an Adreno 7xx the app tells you this before the first Play, and when Qualcomm's driver stops the
game it names Graphics Driver. A driver of your own that crashes the game before its first picture is set aside:
the game then draws with the device's own, and Graphics Driver chooses yours again.

## What is where

| | |
|---|---|
| `../game/android` | The game as Android's library: a package of its own over the same `main.rs` |
| `../game/app/src/android.rs` | Where Android starts the game, and the number the app checks |
| `app/` | The app (Kotlin): the two activities, and what only Android can do: file pickers, the import, drivers, starting the game and hearing how it ended |
| `front/` | The launcher (`../launcher`) as the app's home screen: a library SDL starts, which talks to the app over JNI |
| `ndk.sh` | Finds the NDK for the build scripts |

`../tools/sb4/src/android.rs` is `sb4 android`. How it all works is in
[PLAN.md](../PLAN.md#android).
