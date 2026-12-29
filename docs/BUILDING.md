# Building FaceShip

Back to the [README](../README.md).

## Optional setup and recovery in 1.1.5

**Install location.** To use a separate drive for local tools, run the setup executable
with `local-tools "D:\FaceShip Tools" setup` on Windows. Use an absolute path to a trusted
directory you control, outside the installed program so that updates leave it intact.
Prefix later commands with the same `local-tools "D:\FaceShip Tools"` arguments.
The child process uses this folder for Cargo and rustup. A new Rust install leaves the
system PATH unchanged. On Windows, a new Microsoft Build Tools installation requests
the BuildTools subdirectory. Windows still registers it, requires administrator approval
and can put shared components and the SDK on the system drive. Existing installations
stay in place. This does not create a fully self-contained compiler distribution.

**Windows.** Start setup from an already configured MSVC environment to reuse a local
toolchain. Use absolute directories. PATH must contain one directory with `cl.exe`,
`link.exe` and `lib.exe`. LIB must provide `kernel32.lib`, `libcmt.lib` and `ucrt.lib`,
and INCLUDE must provide `windows.h` and `stdio.h`. The tools must match your target.
These checks avoid asking for a second installation. FaceShip does not bundle Microsoft's
compiler, SDK or licences.

**HD pack.** For repeated graphics driver timeouts, set `SB4_HD_TILE=128` before starting
the build. Use `64` for smaller dispatches in full precision. Smaller work units can be
slower. The supervisor keeps completed work and stops retrying the smallest size when
successive attempts fail to report more completed textures. Updates skip disabled HD
textures even with a partial pack. To request them for a manual update, turn on
HD Texture Pack on the Updates page before installing.

**Linux.** Prefer a matched FidelityFX 2.x Vulkan pair in `hd/kits/fsr/sdk2`. The loader
and upscaler can also be beside `sb4-game` in the installed folder or `game/target/release`.
Both libraries must be from a trusted build and in the same folder. A partial pair cannot
replace the existing 1.x kit. Library detection alone cannot verify GPU or driver support.

**Movement reports.** To investigate a clipping report on a local build, run
`sb4-game --no-mods --trace-mario 1-18000` and reproduce the movement within the capture.
The trace records position, simulation tick and per-tick displacement on standard error.
Include the game ID, scenario, movement direction, start position, frame cap, and the trace
just before and after the first unexpected displacement. Avoid sharing disc or save data.

## Building

Windows (or macOS: see [macOS](#macos); or x86-64 Linux: see
[Building on Linux](#building-on-linux)), a Vulkan 1.3 GPU and a stable Rust of 1.99.1 or newer
([rustup](https://rustup.rs); on Windows with the Visual Studio Build Tools' C++ workload, which
rustup offers to install).

```
cargo build --release -p sb4                      # the tools
target/release/sb4 build                          # everything, from extracted/
```

`sb4 build` recompiles the game's code into `game/code`, builds the launcher
(`target/release/sb4-launcher.exe`) and the game (`game/target/release/sb4-game.exe`) with their
icons from your game's files (the ship for the launcher, the save file's icon for the game), and
fetches what you chose of the optional parts below. Each step skips what is already up to date,
and the launcher and the game build side by side (`--sequential` builds one at a time).
At the end it lists what was installed, what was not, and how to add it. The first build takes
a few minutes for the programs, and about 50 minutes more on a fast GPU if you choose the HD pack.

**Optional parts.** Each is your choice: `--hd` or `--no-hd` for the HD texture pack, `--dlss`,
`--fsr` and `--xess` (or `--no-...`) for the upscaler kits. The first build on a terminal asks
once what each is for, how long or how big, and its default (DLSS only where there is an NVIDIA
card); a build with no terminal asks nothing and takes the defaults. The choice is kept in
`hd/choices.txt` for the next build and for the launcher's updates, whose Updates screen has the
HD texture pack and NVIDIA DLSS as rows. Turning a part off never removes what is built or
fetched: a finished pack stays in use, and turning it on again goes on where it stopped. The
launcher also installs, rebuilds and uninstalls the pack itself (Graphics settings, HD textures; Updates, HD Pack):
it says what is there, what making it takes and the models it downloads, asks first, builds
in the background with a bar, and an uninstall frees the room and keeps updates from making it again.
The build uses the same graphics card as the game, so it stops when a game starts (what it made is
kept) and goes on by itself when the game ends.
`sb4 build --dry-run` says what would be built.

**Upscaler kits.** Each is its maker's own program, fetched from the maker's release page into
`hd/kits` (never into the repository), checked against a pinned hash, and optional: AMD FSR
(73 MB; FSR 3.1 upscaling and frame generation on any graphics card, and FSR 4 upscaling on a
Radeon RX 6000 or newer), Intel XeSS (77 MB; any graphics card),
and NVIDIA DLSS (276 MB; the Streamline kit with Ray Reconstruction, frame generation and Reflex;
GeForce RTX cards only). NVIDIA's programs come under NVIDIA's own licences, which are kept with
them in `hd/kits/dlss`, and while DLSS is on in the game, NVIDIA's driver updater runs at each
start and contacts NVIDIA. `sb4 kits --list` lists the kits; `sb4 kits <kit>` fetches one alone.

On Linux (x86-64) the DLSS kit is instead DLSS's own Linux programs from NVIDIA's DLSS SDK
310.9.16 (108 MB; super resolution and Ray Reconstruction, no frame generation), fetched from
`github.com/NVIDIA/DLSS` and pinned the same way. Streamline has no Linux release, so the game runs
them through NGX, which comes with NVIDIA's Linux driver (`libnvidia-ngx.so.1`;
`crates/render/src/kits/dlss_ngx.rs`). NGX starts the driver's updater (`nvidia-ngx-updater`)
too, which by the driver's README downloads newer DLSS from NVIDIA only where the system's NGX
configuration allows it (`allow_ngx_updater` in `nvidia-ngx-conf.json`). FSR 3's frame generation
and XeSS are Windows programs: on Linux they are neither offered nor fetched.

**AMD FSR 4.** Graphics, Upscaler offers "AMD FSR 4" beside "AMD FSR 3.1" on Windows when AMD's FSR kit was
fetched and a Radeon RX 6000 or newer (AMD's words) is among the graphics cards. It is FSR 4.1.2 of AMD's FidelityFX
SDK 2.4.0, a neural network, from the same kit as FSR 3.1 (nothing more
to fetch; it was not offered before only because the game asked the kit which versions it has without telling it the
graphics card). It runs through Vulkan, takes the same render resolutions and frame generation as FSR 3.1, and is the
anti-aliasing too. It has been run here on one Radeon RX 7900 XT and no other card. It costs the graphics card more: at a 3424x1346
window on that card the upscaler takes about 3 ms a picture at every render resolution from Ultra performance to Native
(FSR 3.1: 0.5 ms at Quality), so with path tracing fewer pictures between the game's own may fit. Where FSR 4 cannot start, the game can fall back to FSR 3.1.
The setting is `upscaler = "fsr4"`.

### Linux FidelityFX kits

On Linux, the existing `libamd_fidelityfx_vk.so` kit supports FSR 3.1. For experimental SDK 2.x
support, put a compatible Vulkan loader and upscaler together in `hd/kits/fsr/sdk2/` under
the checkout. The two files are `libamd_fidelityfx_loader_vk.so` and `amd_fidelityfx_upscaler_vk.so`.
Both names are accepted with or without the `lib` prefix. Only use trusted builds of these native
libraries. Setup does not fetch them.

A complete pair takes priority over the older kit. An incomplete pair is ignored. Seeing FSR 4
in the menu confirms file detection. Actual support depends on the provider, card and driver.
Check the game log to see which upscaler started. To return to the old kit, move the pair out
of `sdk2` and away from `sb4-game` with the game closed.

If the checkout is deep, the Windows linker can fail with `LNK1104` (paths over 260 characters):
`sb4 build` then points cargo's intermediate files at a short folder itself, and says when the
folder is too deep to build in at all. It also stops at once, saying what to do, when cargo or
the game files are missing, when the drive is too full, or when the launcher or the game is
still running.

**Gamepads.** Last, `sb4 build` puts `SDL3.dll` beside the game. It is from
[SDL](https://github.com/libsdl-org/SDL) 3.4.22, the official Windows release, downloaded once
into `sdl/` and checked against a pinned SHA-256, under the zlib licence. Through it, PlayStation,
Switch and Steam Controller pads point by turning and by their touchpad, spin with a shake, and
vibrate, a Steam Controller's back buttons and trackpad clicks are read, and its trackpads'
haptics and its grips (vibration and the Wii Remote's speaker) are played. If the
download fails, the build still finishes and those pads are read without these features;
`sb4 sdl` tries again on its own.

**HD texture pack** (optional, as above). Every texture stored in your game files (models, menus, HUD, fonts, effects)
upscaled 4x per side on your GPU by neural networks, with the game's own mipmaps rebuilt to
match, and compressed as BC7 into `hd/pack` (about 1.3 GB). The console's dither is taken out
of each texture first, so the networks do not redraw it as hatching; a copy takes strong lines
from one faithful network and finer detail only where every network draws it, so what one of
them invents (cells on stone, strokes on bark) does not get in; it may sharpen only where the
original has an edge or grain to sharpen, so glows and gradients stay soft; and colour the
networks shifted is put back. No texture is left out for a bad copy: one the networks cannot
draw well gets a gentler copy or a plain smooth enlargement. Only textures of one colour, ones
whose copy would be the same picture, and any the review's list marks to be left as they are
(one the game reads as numbers, where a changed texel would change the effect; the list names
none at present) have no copy in the pack. Nor do the parts of Mii faces: they are kept in the
Mii library's own file, which the builder does not read, and put together while the game runs.
In the game a few more still show their originals: the hundred or so textures whose smaller
mip levels are painted to change with distance (cloud layers, lava, some grass), whose copies
are not finished, and any texture while a draw reads it as numbers and not as a picture (warp
maps, depth). A first build can take hours on Steam Deck. The 50-minute estimate is for a fast
desktop GPU. Watch the live estimate after work begins. To play sooner, leave the HD pack
unchecked or pass `--no-hd`. When HD textures are off in the graphics settings, automatic updates
skip the pack. You can still choose it in a manual update.
`sb4 hd-pack` makes or finishes it alone and picks up where an interrupted
run stopped. The models' weights are downloaded once into `hd/models` and checked against a pinned
SHA-256. The game and the launcher both draw from the pack by default; Settings, Graphics, HD
textures turns it off for both. Like the rest of your game's files, the pack is git-ignored. Four models share
the work:
[4x-PBRify_UpscalerV4](https://github.com/Kim2091/Kim2091-Models) by Kim2091 (CC0), made for
material surfaces (rock, soil, wood, metal), and three of Venomalia's
[HDcube](https://github.com/Venomalia/HDcube) models, trained on GameCube and Wii textures:
4xHDcube3, the faithful one that draws strong lines (outlines, lettering, faces and eyes),
4xHDcubeDigital-A, a second faithful one, and 4xHDcube-Alpha for transparency and font letter
shapes, which keeps cut-out edges and text outlines smooth. `sb4 hd-pack --model <name>` picks
another surface model; `sb4-hd-pack build` also takes `--drawn-model`, `--agreeing-model` and
`--alpha-model`, and `tools/hd-pack/target/release/sb4-hd-pack models` lists them all.

By hand, the same steps are:

```
target/release/sb4 recompile extracted            # generates game/code from your files
target/release/sb4 hd-pack                        # the HD texture pack: hd/pack (optional)
target/release/sb4 kits fsr xess dlss             # the upscaler kits: hd/kits (optional)
cargo build --release -p sb4-launcher             # the launcher: target/release/sb4-launcher.exe
target/release/sb4-launcher --write-game-icon extracted game/app/icon.ico
target/release/sb4-launcher --write-icon extracted launcher/icon.ico
cargo build --release -p sb4-launcher             # the launcher again, now with its icon
cd game && cargo build --release                  # the game: game/target/release/sb4-game.exe
target/release/sb4 sdl                            # SDL3.dll beside the game (from the checkout)
```

### macOS

The macOS port is new: the game has been run through most galaxies on one Mac (an M5 Pro) and to the
start of the first level on another (an M6 Mac mini), so expect rough edges. The app, HDR, Low latency,
fullscreen modes and the GPU load below were tried with small test programs and tests, not yet with
the full game.
It needs an Apple Silicon Mac, a recent stable Rust and Apple's command line tools. Homebrew is not
needed: setup starts the tools' installer where they are missing (macOS shows it in a window of
its own; setup waits for it and goes on by itself), and gets MoltenVK (which draws Vulkan through
Metal) from Khronos' release on GitHub and SDL 3 from SDL's own `.dmg`, checked against the
SHA-256 GitHub lists for each, into `sdl/`. Homebrew's own are used where they are installed. The
game loads MoltenVK itself where there is no Vulkan loader, so no loader is needed. SDL 3 is
optional, for gamepad motion, touchpad and vibration. By hand, with Homebrew:

```
brew install molten-vk sdl3
cargo build --release -p sb4                      # the tools
target/release/sb4 build                          # everything, from extracted/
```

`sb4 build` on a Mac ends by making `target/release/FaceShip.app`: one app with the launcher and
the game, which plays on a Mac without Homebrew, because MoltenVK and SDL (and the Vulkan
loader, where Homebrew has it) are copied into it. Start it by double-clicking it, or with
`open target/release/FaceShip.app`.
`sb4 app` makes it again alone from the programs already built. Its icon is the ship from your
game files. It is signed ad hoc and not notarized, so on another Mac the first start has to be
allowed: System Settings, Privacy & Security, Open Anyway (on macOS 14 and older: right-click,
Open). It asks for the macOS the copied libraries were built for (Homebrew's, on the
Mac that builds it). It says it is a game, which is what macOS gives Game Mode to in fullscreen;
whether it does for the game the launcher starts has not been tried yet. Run
from the app, the game keeps its saves in `~/Library/Application Support/sb4-recomp/nand`, not
inside the app, and the launcher uses that folder too. An app left inside the checkout finds the
checkout for updates and the game files, and an update makes the app again. An app moved to
Applications uses the game folder the settings name, and says that updates need a checkout. The
programs also run on their own as before: `target/release/sb4-launcher` and
`game/target/release/sb4-game`, with their saves in `game/nand`.

`sb4 build` leaves out what is for Windows: the upscaler kits, which are Windows libraries (it
does not ask about them), and the programs' `.ico` icons. For gamepads it copies Homebrew's
`libSDL3.dylib` beside the game (or SDL's own release, which setup downloads); without SDL it goes on,
and the pads are read without motion, touchpad and vibration. `sb4 sdl` does that step alone.
`SB4_SDL3_PATH` names another SDL 3 library, and `SB4_VULKAN_LIB` another Vulkan loader. The HD
texture pack is made on the Mac's GPU, through wgpu onto Metal with WGSL kernels, with the same
models and the same checks (not yet run there since that change).

**HDR** uses EDR, on a screen that can show it: a MacBook Pro's XDR display, a Pro Display XDR,
or an HDR monitor with High Dynamic Range turned on under System Settings, Displays. Elsewhere
the Display page says so and the game stays in SDR. The picture goes out as extended linear
sRGB, so there is no HDR format to choose. A Mac says no nits, so 203 nits stands for the white
of the Mac's own windows, which follows the brightness setting: an automatic paper white makes
the HUD as bright as that white, and 406 makes it twice as bright. In the game the peak is how
far above that white the screen reaches now, which is less the brighter the screen is set; the
launcher, which shows no HDR itself, says the most the screen can reach. Calibrate HDR works as
on Windows.

**Low latency** (Display, under Frame rate, off by default) is the Mac's counterpart of NVIDIA Reflex: the screen
holds two frames and no more, and each frame starts as the one before reaches the screen, so
what you do shows sooner. It is for when the Mac keeps up with the screen; a frame that takes
longer than a refresh drops the rate a step (to 60 on a 120 Hz screen). With VSync off it keeps
one frame ahead of the screen. It needs a MoltenVK that can wait for a present, as Homebrew's
and the app's can. A Boost chosen on Windows is On here.

**Fullscreen** switches the monitor to the resolution and refresh rate you choose together in
the Screen mode list, as exclusive fullscreen does on Windows (a ProMotion screen lists 120, 60,
50 and 48 Hz; a size "at the desktop's rate" keeps the current rate, or the nearest that size has). The monitor keeps that mode only while the game is in front: Cmd+Tab, Cmd+H,
leaving fullscreen (Ctrl+Cmd+F or the green button) and the game's end, even a crash, give the
desktop its mode back. Where the monitor lists no such mode the game plays borderless and says
so in its log. Borderless is the system's own fullscreen at the desktop's mode.

The performance overlay's GPU load on a Mac is the whole graphics card's, marked "GPU (all)"
(macOS keeps no figure for one program), so other apps using it raise it too. Where macOS gives
none, the overlay estimates the game's own, marked "GPU", as before.

**MetalFX** (Graphics, Upscaler) is Apple's own upscaler, part of macOS, and the Mac's
counterpart of DLSS and XeSS: nothing to download. It is given what the other upscalers are
(the picture drawn smaller, depth, motion and the jitter) and runs on the graphics card through
Metal, between the picture's Vulkan work before and after it. It needs a MoltenVK that hands over
its Metal objects (`VK_EXT_metal_objects`), as Homebrew's and the app's do. On a Mac it is the
faster upscaler by far: on an M5 Pro at 3024x1896 MetalFX took 2.2 ms a picture, the game's own
FSR 6.9 (and 13 before its picture was decoded once a pixel).

**Frame interpolation** (frames drawn between the game's) works on a Mac as elsewhere. Apple's
graphics card lowers its clock while it has little to do, so a picture costs two or three times
as much drawn alone at 60 a second as with frames between: the game tries frames between again
after a while whatever a picture seemed to cost, and keeps them where they fit (on that M5 Pro at
1080p, 145 to 160 pictures a second in most galaxies, the game at 60).

**VSync** on a Mac shows fewer pictures than the screen could (40 to 58 a second on that Mac, and
fewer with Low latency on); with it off, the picture keeps up. Not yet known why.

Not on macOS: path tracing (MoltenVK has no ray tracing), DLSS and XeSS and the frame
generation (Windows libraries), and VR. The FSR upscaler is the game's own passes. In the game, Cmd+, opens the settings menu as F2 does,
and Ctrl+Cmd+F switches fullscreen. The settings file is kept in
`~/Library/Application Support/sb4-recomp`.

## Building on Linux

To try the Linux setup on your own PC or a Steam Deck and report back, see [tools/linux-test](../tools/linux-test/README.md).

x86-64 Linux, on Wayland or X11, with a Vulkan 1.3 driver (Mesa's RADV or ANV, or NVIDIA's
own) and a stable Rust of 1.99.1 or newer (`sh sb4.sh` offers to install or update it). Building needs nothing from the system's packages: not `pkg-config`,
not libudev's development files (the launcher reads gamepads through SDL, as the game does), and
not a C compiler that works, which a Steam Deck lacks. Some crates the build uses compile C
(bzip2, lzma and the TLS library), so `sh sb4.sh` and the setup program test the system's `cc` by
compiling and linking a small program, and where it cannot, download Zig (ziglang.org, 0.15.2,
checked against its SHA-256) into `toolchain/` and point cargo at it, through `.cargo/config.toml`
(a block between two marked lines, which you may delete to build with the system's compiler
again). That needs no password and touches nothing of the system. The folder must allow programs
to run from it (an SD card mounted `noexec` does not). The game and the launcher need the Vulkan
loader and SDL 3.2 or newer at run time. SDL gives the game its window, sound and gamepads, and
the launcher its sound, its gamepads and the list of screens. Both programs load SDL as they
start, so no ALSA or PipeWire headers are needed: SDL plays through whatever the system uses.

```
sudo apt install libvulkan1 mesa-vulkan-drivers libsdl3-0    # Debian 13, Ubuntu 25.04 and newer
sudo dnf install vulkan-loader mesa-vulkan-drivers SDL3      # Fedora 42 and newer
sudo pacman -S --needed vulkan-icd-loader sdl3               # Arch, with vulkan-radeon, vulkan-intel or nvidia-utils
```

None of that is needed for the build, only to run, and the SDL package not at all: where the
system has no SDL 3 (Ubuntu 24.04), the build puts Debian 13's `libSDL3.so.0` (SDL
3.2.10, from deb.debian.org, checked against its SHA-256) beside the programs, where they look
first. That build of SDL needs `libsndio.so.7`, which Ubuntu, Fedora and Bazzite do not install
(where it does not load, the programs say so in their log and load the system's SDL 3 instead),
and glibc 2.38 or newer: on an older system (Ubuntu 22.04, Debian
12) it does not load, the build says so, and SDL 3 has to be built from its source. On SteamOS nothing is installed into the system at all: its files are read-only and an
update would wipe them.

```
sh sb4.sh build                                   # builds the tools, then everything, from extracted/
```

`sb4.sh` builds `sb4` (fetching the C toolchain first where the system has no working compiler) and runs it; `cargo build --release -p sb4` and `target/release/sb4 build` do
the same. On Linux, `sb4 build` fetches of the upscaler kits only NVIDIA DLSS's Linux programs (on
x86-64, where the player chooses it; FSR 3's, XeSS's and frame generation's kits are Windows
programs, and the FSR upscaler is the game's own) and leaves out SDL3.dll. Each program's icon is a PNG file beside it:
`target/release/sb4-launcher.png` and `game/target/release/sb4-game.png`. Last, the build puts
`sb4-launcher.desktop` and `sb4-game.desktop` in `~/.local/share/applications`, so the launcher
is in the desktop's app menu as FaceShip Launcher, and the game's window has its name and icon.
`--no-desktop` leaves them out. The build also says where the game's SDL 3 is, or that none was
found. The programs are `target/release/sb4-launcher` and `game/target/release/sb4-game`.

What is different from Windows:

- **Graphics.** The AMD FSR 3.1 upscaler is there: the game runs its own passes of it (AMD's
  source, MIT licence), with nothing to download. On an NVIDIA RTX card, DLSS with Ray
  Reconstruction is there where its kit was fetched (on x86-64, run by NVIDIA's driver: see
  *Upscaler kits*). The XeSS row and frame generation are not shown (their kits are Windows
  programs). Path tracing uses the port's own denoiser, or DLSS Ray Reconstruction. Reflex is offered where NVIDIA's driver has `VK_NV_low_latency2`.
- **AMD cards.** Mesa 26.3.0 and 26.3.1 have a driver crash at the title screen, which the game
  works around by itself (it says so in its log). Mesa 26.3.2 or newer does not have it.
- **HDR.** HDR10 works where the desktop offers it to games: KDE Plasma 6 on Wayland, or
  gamescope. Elsewhere the picture is SDR. Linux does not say whether a screen can show HDR, so
  the settings say so. The brightness comes from the settings and the HDR calibration.
- **Windows and screens.** SDL uses Wayland where there is one, else X11
  (`SDL_VIDEO_DRIVER=x11` picks X11). Screens are named as SDL names them.
- **Sound.** The game and the launcher play on the device chosen in the settings, or follow the
  desktop's default device. The console's surround goes to rear speakers where the device has
  them.
- **VR.** The VR server that runs is used: WiVRn, Monado or SteamVR (ALVR through it), a
  Flatpak's too, by its own runtime. Then the runtime the system names as active:
  `active_runtime.x86_64.json` or `active_runtime.json` in `~/.config/openxr/1/`, then in
  `/etc/xdg/openxr/1/`. The VR page's VR server row puts one first; `XR_RUNTIME_JSON` names one
  alone. A contributor has played with WiVRn from Flathub and a Meta Quest 3 (Wayland, an NVIDIA
  GTX 1650 Ti): the theater, Immersive through the title, the file select and levels, and First
  person in levels. Monado and SteamVR on Linux have not been tried.
