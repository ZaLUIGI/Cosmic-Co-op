# Trying FaceShip's setup on Linux

The Linux setup and the Linux port are built and tested on Windows and in WSL, which has no graphics
card. Contributors have played on Linux with AMD and NVIDIA cards, but every system is another. This
folder is for the person who tries theirs. You need no Rust knowledge: run the script, send back what it wrote, and say what you saw.

## What you need

- Your own copy of the game, of any of the four versions (North America, Europe, Japan, Asia): a
  disc image (RVZ and WIA need no key; WBFS, ISO and CISO also need the Wii's common key as a file) or
  an extracted folder. A `.7z` archive is not read: unpack it first.
- A checkout of FaceShip (`git clone https://github.com/tangerineturtle1/Faceship`, or the source of a release unpacked), with this folder in it.
- About 8 GB of free room (another 5 GB if your game is an extracted folder, which the script copies; a disc image is used where it is) where the script puts its work (your home folder by default; on a Steam Deck
  prefer the internal drive first), and an internet connection: setup downloads Rust (rustup, into
  your home folder, as it does for any player) and, where the system has no working C compiler, Zig
  (54 MB) and, where it has no SDL 3, Debian's SDL 3 (under 1 MB). Nothing is installed into the system.
- `bash` and `tar`, which every distribution and SteamOS have.

## What to run, in this order

1. **A Steam Deck** (Desktop Mode, Konsole), in the checkout:

       bash tools/linux-test/check.sh <your disc image or extracted folder>

   Then again with the work folder on the SD card, which is the other case that went wrong before (it
   may be mounted so that programs cannot run from it, or be exFAT):

       bash tools/linux-test/check.sh <your game> "/run/media/deck/<card name>"

   A Deck has no C compiler, so the Zig path is exercised by itself; nothing needs imitating.

2. **An ordinary distribution** (Ubuntu 24.04, Fedora, Arch, anything with a Vulkan driver), same
   command. Where `cc` is installed, setup uses it and the Zig path is not tried. To try it anyway,
   hide the compiler from the script (this changes only what the script's setup run can see):

       IMITATE=steamos bash tools/linux-test/check.sh <your game>

   `HIDE="git curl"` hides more programs (try `HIDE=git`, `HIDE=curl`). `APOSTROPHE=1` puts an
   apostrophe in the folder's name. `SKIP_RUN=1` leaves out starting the launcher and the game.
   Ubuntu 24.04 forbids the user namespace that `IMITATE` uses to say the system is SteamOS; the
   script then says it skipped that and still hides the compiler.

3. **The real program, by hand**, once: the setup program of a release
   (`FaceShip-Setup-v<version>-linux-x86_64.AppImage`, `chmod +x`, double-click or start it). Its window needs
   Vulkan; without a display it asks in a terminal. Try its game choice with two versions in
   Downloads: it must list them with their names ("Super Mario Galaxy 2, Europe (SB4P01)") and ask which.

4. **Play**: start the launcher (`target/release/sb4-launcher` in the folder named
   `the source here` inside the work folder, or FaceShip Launcher in the app menu), look at the Controls page, press Play, and
   play a minute: a window, a picture, sound, a pad that moves the menus.

The script copies the checkout (without `target`, `.git`, `toolchain`, `sdl` and game files) into a
folder named like `FaceShip test [linux] (run 123456)`, with spaces and brackets on purpose, runs
`sh sb4.sh setup <game> --yes --no-start` there twice (the second must be quick and change nothing),
inspects what was built, starts the launcher for a screenshot, runs the game headless for 90 seconds
(`GAME_SECONDS=` changes that), and asks the launcher for its update check. Your own settings, saves and
menu entries are not touched: the script points `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME`
at `<work folder>/xdg`.

## What to send back

Everything in the work folder's `RESULT.txt` and `logs/` (zip them), plus: what the window showed, what
you heard, which pad, and anything that looked wrong. `RESULT.txt` has one line per check: `PASS`,
`FAIL`, or `SKIP` (this system could not show it: read those, they say what was not tried).

## Where the logs are

- This script's: `<work folder>/RESULT.txt` and `<work folder>/logs/`: `setup-run1.txt` and
  `setup-run2.txt` (what setup printed), `system.txt` (the system), `after-run1.txt` (what setup
  made), `ldd-*.txt` (libraries), `game-headless.txt`.
- Setup's own: `setup-log.txt` in the install folder (the windowed setup program writes it; for the
  script it is in the folder named `the source here` inside the work folder).
- The game's: `game.log` in the settings folder (`~/.config/sb4-recomp/`, or `<work folder>/xdg/config/sb4-recomp/`
  for the script's runs), with `crashes/` beside it.

## When something fails, what it most likely is

- **`exit status: 101`, or "linker `cc` not found"** (the first report, on a Deck): the Zig toolchain was
  not used or did not link. Read the `What the compiler said:` lines at the end of `setup-run1.txt`
  and the first `error:` in them; send `<install>/.cargo/config.toml` and `ls toolchain`. Most likely
  an option Zig 0.15.2 refuses that cargo passes: the mending is in `tools/sb4/src/toolchain.rs`.
- **"does not allow programs to run from it"**: the drive is mounted `noexec` (an SD card). Choose a
  folder on the internal drive. (`mount | grep <card>` shows it.)
- **"unpacking Zig fails on its links"**, or "the drive is read-only": the card is exFAT or FAT, or
  mounted read-only. Same answer.
- **"the server did not answer in time", "no connection"**: the network, or a blocked
  `ziglang.org`, `static.rust-lang.org`, `deb.debian.org`. Run it again: it resumes.
- **"has SHA-256 ..., and ... it was not used"**: a download did not match its pinned checksum. Send the
  line. (A newer Zig or Debian package than the pins is the likely cause.)
- **"there is not enough room on the drive"**: it needs about 8 GB; free some.
- **`ldd` lists `not found`**: a library the programs need is missing. For `libSDL3.so.0` taken from
  Debian: its own libraries differ on your system (`ldd sdl/libSDL3.so.0`), or it needs a newer glibc
  than yours (setup says so in words). Install your system's SDL 3 package instead.
- **The launcher or game says it needs `libvulkan.so.1`**: install the Vulkan loader and your driver
  (SteamOS has them).
- **The program is built but does not start, "No such file or directory"**: the system has no
  `/lib64/ld-linux-x86-64.so.2` (NixOS): use `nix-ld`, `steam-run` or a container.
- **A window opens but is black, or the launcher says no Vulkan device**: the driver. Send
  `vulkaninfo --summary`.
- **No sound, or no pad**: SDL's drivers. Send `SDL_AUDIODRIVER` if you set it, and the Controls page.
- **The game stops at once with a message about game files**: the game files chosen are of another
  version than the game was built for. Choose the other version's folder in the launcher, or run
  setup again with that disc.
- **A Korean copy**: "the Korean version is not supported yet". A `.7z`: unpack it first.

## What is known not to be there

- **DLSS frame generation**, **Intel XeSS** and **AMD's FSR frame generation**: their programs are
  Windows programs. NVIDIA DLSS and its Ray Reconstruction are there since 1.1.3, on x86-64 with an RTX
  card, through NVIDIA's driver. FSR is the game's own passes, and its own frame interpolation ("frames
  between") works without any of them.
- **Path tracing** is written for any GPU with Vulkan ray tracing; it has not been seen on Linux here, so
  expect it to need a recent Mesa or NVIDIA driver, and say what happens.
- **HDR**: Linux does not say whether a screen can show HDR; it works under gamescope, elsewhere the
  picture is SDR.
- The **Wine/Proton** build of the Windows setup program stops on purpose and points to the Linux
  one.
