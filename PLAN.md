# FaceShip: a Static Recompilation of Super Mario Galaxy 2 — Plan

Target: the user's own copy of the game, of any of its four versions (North America's `SB4E01`,
Europe's `SB4P01`, Japan's `SB4J01`, Asia's `SB4W01`: see "The game's versions"), as a disc image
or extracted. North America's disc's internal name is `SUPER MARIO GALAXY MORE`. Everything is
written in Rust.

## 1.1.5 platform changes

The manual CI run builds a shared Android APK without any release keys and checks its
contents. Release signing is a separate local step. Test that the prior app accepts it
as an update. Linux Anti-Lag compares the boot and monotonic clocks before the input
and presentation calls. A system clock correction cannot trigger the suspend guard.
For desktop Vulkan, test a display with separate presentation and drawing queues as
well as a combined one. Optional texture uploads leave room in the reported GPU budget.

## 1.1.5 release checks

Keep this version in draft until the distribution builds have been assembled and checked.
Test the new settings first with defaults, then independently. On a 3D television verify
eye order, overlays, resize and mono fallback. Test sky keying on a sky and a menu. On
OpenXR check a rearward target after turning, camera motion at 0%, recentering and leaving
Immersive. Try the remote speaker with and without the extension and unplug during audio.
Compare the same lava and point-light scenes with tracing on and off. Run a normal and
a small-tile HD build, interrupt one, resume it, then update with the pack disabled.

The Android-only build and OpenGL gameplay request remains open. For the Freezy Flake
collision report, compare unmodified play with a movement trace around the same stair.
Avoid applying position corrections until the first divergent tick is understood.

## Maintenance verification

The desktop launcher and game share the mods directory recorded in the settings. Regression
tests cover the default and custom directories, installs interrupted halfway through, stale
job cleanup, loadout matching, and resetting a custom program. Automatic updates respect
disabled HD textures. An explicit update still uses the choices on its own page.

For a release, check suspend and resume with Anti-Lag on AMD Linux, the SDK 2.x provider
on a supported Radeon, and first launch plus transparent effects on a Mali without dual-source
blending. Compare an Adreno's stock driver and a custom driver. Check the two world sizes
in an OpenXR headset and confirm the pointer binding on a controller. A stand-in build and
the shader tests cannot establish the visual results or frame time on those devices.

## Goals

1. **Full static recompilation in Rust.** Every PowerPC function in the game's executable is
   translated ahead of time into Rust source, compiled to a native x86-64 binary, and run against a
   Rust reimplementation of the Wii hardware and OS layer. No interpreter or JIT on the hot path.
2. **Native ultrawide.** Any aspect ratio (16:9, 21:9, 32:9, custom) with the 3D view widened
   instead of stretched, the culling widened so nothing pops at the screen edges, and the 2D HUD
   anchored to the screen edges or kept in a centered 16:9 safe area.
3. **Uncapped framerate.** Game logic keeps its native fixed tick (60 Hz); the renderer runs at any
   rate (144, 240, unlimited) by interpolating camera and object transforms between ticks.
4. **Custom launcher** (built in a separate session, in parallel). A Rust launcher dressed in the
   game's own graphics, music and sounds (read from the user's files at run time), with graphics
   and audio settings, input remapping, and game-folder selection. It writes the settings file the
   game runtime reads, then starts the game.

## Left out of the PC port

Two console screens a PC port does not need are removed, through hooks in `game/sb4.cfg`
handled in `game/app/src/removed.rs`:

- **The wrist-strap warning** at boot. The boot scene skips its first three states (fade the
  warning in, wait for a button or 20 seconds, fade it out) and starts in the one that waits
  for the system and then starts the next scene: about a second of black, then the title.
- **The HOME menu.** No binding sends the HOME button, and the game never reads the menu's
  files: its six entries in the game's startup file table (the module
  `ModuleData/HomeButtonMenuWrapperRSO.rso`, `product.sel` to link it, the layout archive
  `HomeButton.arc`, and `SpeakerSe.arc`, `home.csv` and `config.txt` from `HomeButton2/`, about
  730 KB, the table's only entries of "type 0") are skipped. The menu's constructor no longer
  looks them up, the module loader does nothing, and the seven functions the game would reach
  the module through (`HBMCreate`, `HBMInit`, `HBMCalc`, `HBMDraw`, `HBMGetSelectBtnNum`,
  `HBMSetAdjustFlag`, `HBMStartBlackOut`) return 0, which from `HBMGetSelectBtnNum` means
  "closed, back to the game" (the game ignores what `HBMCalc` returns). With no code loaded at
  run time left, a call to an address that has no recompiled function stops the game with an
  error.

## Ground rules

- **Bring your own game.** The repository holds no game code, data, or keys. The tools read the
  user's disc image at build time; generated code and extracted files go in git-ignored folders
  (`extracted/`, `generated/`) and are never published.
- **No embedded console keys.** Wii disc partitions are AES-encrypted. The disc reader takes the
  Wii common key from a file the user supplies (`--common-key`), or takes a folder the user has
  already extracted with Dolphin (`Right-click game → Properties → Filesystem → Extract Entire
  Disc`).
- **The launcher uses only the game's own assets.** Nothing in its look or sound is created,
  generated or a stand-in: it reads the game's pictures, fonts, music and sounds from the user's
  extracted folder at run time, so none of it is stored in the repository. The one exception
  is the button prompts of Xbox, PlayStation and Switch pads, the keyboard and mouse and VR hand
  controllers (see *Button prompts*): they are built in code on the game's own button art and lettered with its font,
  with a few plain drawn marks. No picture file of them exists anywhere.

## Architecture

```
disc image ──► crates/disc ──► extracted/ (main.dol, files/…)
                                   │
main.dol ──► crates/dol ──► crates/ppc (decode) ──► crates/recomp (analyze + emit Rust)
                                                              │
                                                     generated/sb4-game (Rust crate)
                                                              │
launcher ──► settings.toml ──► sb4 runtime binary ◄───────────┘
                                 ├─ crates/runtime  memory, OS threads/alarms, IOS, DVD, NAND saves
                                 ├─ crates/gx       GX command stream → per-frame draw lists
                                 ├─ crates/render   draw lists → Vulkan (ash) in a Win32 window
                                 ├─ crates/audio    the DSP's audio program, high level → WASAPI
                                 ├─ crates/input    Wii Remote + Nunchuk from gamepad/keyboard/mouse, or a real one
                                 └─ patches/        per-function overrides (ultrawide, frame pacing)
```

| Crate | Job |
|---|---|
| `crates/disc` | WBFS, CISO, WIA, RVZ and ISO containers, Wii partition table, ticket/title-key decryption, 0x8000-byte cluster decryption, file-system table, extraction. WIA and RVZ (Dolphin's formats: bzip2, LZMA, LZMA2, Zstandard or none, and RVZ's junk filler made again from its seed) keep the partitions' data decrypted, so they are read with no key; checked against Dolphin: see *Disc images and the game folder* |
| `crates/dol` | DOL executable loader: text/data sections, BSS, entry point |
| `crates/ppc` | Broadway (Gekko-family) decoder and disassembler: integer, branch, FPU, paired-single, load/store-quantized, system instructions |
| `crates/recomp` | Function discovery, control-flow graphs, jump-table recovery, Rust code generation |
| `crates/runtime` | Big-endian guest memory (MEM1 24 MiB, MEM2 64 MiB, mirrored address ranges), CPU state, hardware registers, OS thread scheduling, interrupts, IOS file and NAND services |
| `crates/gx` | Command stream framing, CP / XF / BP register state, vertex loaders, texture decoders (I4…CMPR, palettes) with a content-hash cache, and per-frame draw lists for the renderer. No GPU code |
| `crates/render` | Vulkan renderer (`ash`) and the game window (plain Win32): uber shaders for transform, lighting, texture coordinate generation and TEV, the embedded framebuffer at a multiple of native resolution, display copies to the window |
| `tools/shaders` | Compiles `crates/render/shaders/*.wgsl` to the SPIR-V the renderer embeds (`cargo run -p sb4-shaders`); its test fails while a compiled shader is stale |
| `crates/audio` | The game's DSP audio program run at a high level (voice decoding, resampling, volume ramps, main and reverb mixes) and sound output through WASAPI |
| `crates/input` | Wii Remote buttons, pointer (mouse or right stick), motion shake, Nunchuk stick; a real Wii Remote read in its own reports (`wiimote/`) |
| `crates/settings` | The settings schema shared by the launcher and the runtime |
| `crates/look` | The launcher's look and its settings screen, drawn with egui from the game's own files: shared by the launcher and the game's settings menu |
| `tools/sb4` | Command-line tool: `info`, `extract`, `disasm`, `analyze`, `recompile` |
| `launcher` | The launcher application |

## How the recompiler works

1. **Load** `main.dol` at its real addresses. (The disc's one relocatable module, the HOME
   menu, is left out.)
2. **Find functions** from the entry point, every `bl` target, address tables in data sections,
   and prologue patterns; split at `blr` and tail calls.
3. **Recover jump tables** behind `bctr` (switch statements) by pattern-matching the bounds check
   and table load.
4. **Identify SDK functions** (OS, GX, VI, AX, DVD, WPAD/KPAD, NAND) by byte signatures with
   relocations masked, so they can be replaced by native Rust implementations.
5. **Emit Rust**: one Rust function per guest function, operating on a `Cpu` context (GPRs, FPRs as
   paired f64 lanes, CR, XER, LR, CTR, GQRs, FPSCR) and guest memory. Direct calls become direct
   Rust calls; indirect calls go through an address → function lookup table. Output is split across
   many files so it compiles in parallel.
6. **Overrides**: any guest function can be replaced by a hand-written Rust function by address
   (SDK calls, memcpy and friends, plus the ultrawide and frame-pacing hooks).

Accuracy notes: single-precision rounding is applied where `frsp`/single ops require it, fused
multiply-add uses `mul_add`, paired-single quantized loads and stores honor the GQR scale and type,
and condition-register, carry and overflow semantics follow the ISA exactly (the overflow-enabled
forms, `addo` and the like, set XER's OV and SO from the operands as they were; the game has
none, but they are no longer a stop). `eciwx` and `ecowx`, which need an external device the
Wii does not have, stop the game with a message if they are ever reached; the game has neither.

## The game's versions

Four versions of the game can be built from: North America's (`SB4E01`), Europe's (`SB4P01`), Japan's (`SB4J01`) and Asia's
(`SB4W01`, in traditional Chinese). Korea's (`SB4K01`) is recognised and refused in words: no copy of it was there to make a map from.
Their levels, art and saves are the same but for texts and what has text in it (Europe's differs by 165 textures, Japan's by 114, Asia's
by 103 and five zones' small changes); their programs are the same code compiled again, so everything in them stands elsewhere.

- **Addresses.** `game/sb4.cfg`, the hooks and every fixed address in `game/app` are written once, as America's. `game/regions/<ID>.map`
  says where each stretch of America's program is in the version's (`range <from> <to> <moved>`: four for Europe and Japan, 69 for Asia),
  with the SHA-256 of the `main.dol` it is for. The recompiler names a function by its American address wherever it has one
  (`fn_own_<address>` where it has none), so the hooks link in every version; data goes through `sb4_code::at(<American address>)`, a
  `const fn` of the generated table, so it costs nothing at run time. `tools/region-map.py` made the maps, by matching the two programs'
  functions and data, and `--check game/app/src` looks every address the hooks use up in both. `--peek f<frame>` prints what the
  game's memory holds at those addresses, for a comparison between versions.
- **The console.** `crates/settings/src/region.rs` has what else differs: the languages, the folder of each on the disc, the save's title
  folder, and the number the console's language setting has to hold (Asia's discs are for Japan's consoles: 0, or the game finds no text).
  `setting.txt` is made for the version's console (`EUR`/`PAL`, `JPN`, `USA`), and made again when another version is started.
- **One build is of one version**, as the code is made from one disc. The game's program carries a mark of its version
  (`crates/settings/src/built.rs`), and refuses game files of another. `sb4 build <folder> --game-only` makes the program for the
  version in the folder, alone: the launcher, the HD pack and the kits serve all. Each version's program is kept in
  `game/target/release/versions`, and is put back in a third of a second when the sources are the same (on a Ryzen 7 5800X3D the
  first build of another version takes two minutes; newer sources take away the copies of the old).
- **Setup and the launcher** (`tools/sb4/src/setup.rs`, `gui.rs`). Setup finds a disc image or folder of any of the four (in the
  places it looks: beside itself, the folder it was started in, Downloads, Desktop, Documents, the home folder), names it ("Super Mario
  Galaxy 2, Europe (SB4P01)"; the line it prints is "Game found: SB4P01, Europe (RVZ image)"), and where it finds several, in the order
  of the versions with North America first, asks which. Given a copy on the command line it takes that one, whatever is in the folder.
  Nobody to ask (the window runs it so): the version in use stays. A Korean copy is refused with "the Korean version is not supported
  yet", another game as another game. A `.7z` archive is not read (the name says so; found as the only thing, the words say to unpack
  it first).
  **Where the files go:** the first version's in `extracted/` as always, each next version's in `extracted-<ID>/`
  (`extracted-SB4P01`, with its own `.partial` and `.old-N` names); a version whose files are in the folder already is not extracted or
  copied again, and no game files are ever deleted. Before this, setup took `extracted/` whatever it held and ignored the copy it was
  given, so a player who ran it with another version's disc got the first version's game again.
  **Changed to another version:** when the game's program (`built_for`) is of another version than the chosen, setup says that the copy
  is changed, that the saves stay (each version has its own) and where the other version's files stay; the whole build runs then
  (setup does not use `--game-only`). **The launcher is told the folder** by its settings (`game.extracted_dir`): written only where it
  has none and the files are not in `extracted/` (which it adopts by itself), or where its choice is a folder of this copy (another
  version's); a folder the player chose elsewhere stays theirs, and a settings file that cannot be read is not written over.
  Tried end to end on 17 December (Windows, the setup program built with the source in it, `--yes --no-start --no-shortcuts --no-hd --no-kits`,
  the network shut so that nothing but the build's own libraries was needed): Europe's RVZ into an empty folder (extracted in `extracted/`,
  built for Europe), then America's extracted folder over it: setup said the copy is changed to North America and that Europe's files stay,
  put America's in `extracted-SB4E01/`, wrote that folder into the settings (of a folder given in place of the user's `%APPDATA%`), and the
  game's program carries America's mark. Not tried: the questions in a terminal (the choice among several copies), the setup window with
  several versions, any Linux or macOS run.
- **In the launcher** (`launcher/src/updates/change.rs`). The game files of any of the four are taken (`gamefiles.rs`: the disc's or the
  folder's game ID says which, "Game found: SB4P01, Europe"; Korea's is refused in words), and every place that said the North American
  game's name, ID or save folder says the version chosen's. The program's version is read from its mark on a thread, once for each
  state of the file. Where it is not the files', Home's plate says so, the Game Files and Updates screens have Change Version, and Play
  asks instead of starting. The kept program is put in place at once (never on a Mac, where the app is made again, and never while the
  game runs: Windows cannot write over its program, and the launcher does not move a running game aside); else, after a question,
  `cargo build -p sb4` and `sb4 build <folder> --game-only` run as an update's build does (same lock, log and progress; closing asks
  first; refused while an update, the pack or the game runs, and an update or a pack build wait for it), and the program is read again
  at the end to see that it is of the version asked for. A failed build leaves the old program, which the screens say is of its
  own version. Saves are per version in the storage (`<nand>/title/00010000/<title folder>`), with each version's backups apart
  (`Region::backups_in`: `saves` for North America's, `saves/SB4P01` and so on; the game's backups of the save as it was go to the same
  place), the language row has the version's languages (one for Japan and Asia, shown and not changeable; a language chosen for
  another version is not written over), and Import Save offers the other versions' saves in the launcher's own storage.

## Threads and timing

The Wii has one CPU core. Each guest OS thread runs on its own host thread, but a global CPU lock
lets only one run at a time. Thread switches happen where the guest OS would switch: sleeping,
waking, yielding, message-queue and mutex waits, and alarm/interrupt delivery. Interrupts (video
retrace, alarms, audio DMA, GPU draw-done and token) are raised by host timers and delivered at
loop back-edges, and where the game turns its interrupts on, through a single cheap flag check.

**The guest's clock** (`crates/runtime/src/clock.rs`). Everything the game reads as time is told
by one clock, in nanoseconds of guest time: the time base (`mftb`), the decrementer and its
alarms, the display's fields and beam position, the audio DMA and its block counter, the audio
interface's sample counter and Hollywood's timer. The timer thread (`crates/hw/src/timers.rs`)
keeps its deadlines in that time and asks the clock how long the host must wait for each. The
clock runs with the host's, can be stopped (`sb4_hw::set_held`) and can run at another speed
(`sb4_hw::set_speed`, in thousandths). Stopped, no deadline comes due: guest code runs on until
it waits for one (the main loop for the next retrace, within the frame it is in) and then sits in
the scheduler's idle loop; started again, every deadline is exactly as far away as it was, so
there is no jump, nothing to catch up on and no frames in a burst. Only the real-time clock chip
(the date and time of day) follows the host's wall clock. The frame's `due` time for the window's
pacing is worked out from the guest time of the next field as the clock runs at that moment
(none while it stands still).

## Ultrawide

The game draws a 640×456 picture that the console shows at 16:9. Its own code already knows a
"layout width" (812 at 16:9) that the camera aspect, culling and 2D layouts all follow, so the
port widens the game by changing that one number rather than every projection:

- **Layout width.** `hook 80058560 layout_width` returns `2·round(406·A/(16/9))` for aspect A
  (1082 at 21:9, 1624 at 32:9). The camera's projection follows it, so the 3D view widens
  instead of stretching; `hook 801117d0 cull_aspect` widens view-frustum culling to match.
- **2D layouts** (menus and HUD, 608×456 in layout space). The game's own location-adjust
  scale (`0x807e14f4`, `608/812` on the console) becomes `608/W`, so panes keep their shape.
  Panes flagged for location adjust ("anchors") spread to the screen edges; by default
  (HUD "centered 16:9") the top-level anchors are pulled back in by `812/W` so the HUD sits
  where it does at 16:9; HUD "edges" leaves them at the edges
  (`hook 805a7390 pane_matrix`, nw4r `Pane::CalculateMtx`). On top of that, so no menu shows
  through at the sides:
  - Backdrops: pictures made to cover the 16:9 screen (810–832 units wide under an anchor,
    the 26 menu backdrops and cinema bars) are stretched edge to edge, with 0.2% to spare.
    They are known by their own size, so a glow growing through that width is never taken
    for one.
  - Banners: groups with no anchor at all ("You got a Star!", "Welcome to the Galaxy!", "Time's
    up!", the race and countdown texts) are narrowed about the group's position. Pictures get
    their 16:9 shape back; lettering gets the shape the font was made in, which the console
    itself stretches from 4:3 to 16:9. A group of nothing but text is narrowed as a whole, as
    some are animated letter by letter from the group's matrix.
  - An anchor inside an anchor (the pointer's arrows) keeps the console's `608/812`, so the
    two levels together keep the console's shape.
  - Centred HUD: a pane hanging from an anchor docked to the screen is not drawn while it lies
    wholly outside the 16:9 area, where the console's screen edge hides it, so panels parked
    just past that edge do not sit beside it (`hook 805a7690 pane_draw`, nw4r `Pane::Draw`).
    Nothing is cut: a glow or a sliding panel that reaches into the area is drawn whole.
- **Positions shared by the 3D view and the layouts.** The sparkles that go with a HUD pane (a
  star bit reaching its counter) are placed by a constant `812/608` (`0x807e14f8`), which becomes
  `W/608`, and the pointer's starting point by half of 812 (`0x807e1738`), which becomes `W/2`.
  The conversions between framebuffer and layout positions (`hook 80058780 to_screen`,
  `80058840 to_framebuffer`) and the edges kept clear for markers that follow something off the
  screen (`80058590`, `80058670`, `800586c0`) have 812 written into their code and scale with the
  picture instead.
- **Mario's shadow** is drawn into a 160×160-pixel corner of the framebuffer and faded out
  towards its edge by a circle given in layout units, so on a wide screen the circle was too
  narrow and an arm held out (a spin) left a hard-edged piece of shadow beside it. `hook 80064190
  shadow_edge` draws the circle as round in the framebuffer, as it is in the game at 4:3.
- **3D framed to 16:9.** The prologue's story-book page keeps the 16:9 projection for its
  one pass (`hook 8001cf00 set_fovy`), and its sky model is widened by `W/812`, plus a tenth
  for the off-centre camera (`hook 80141060 prologue_init`). Other models drawn to fill the
  16:9 screen are widened across by how much wider the picture is than what they cover, with a
  little to spare: the three screen-wipe models (galaxy, space and cloud wipes; `hook 80454010
  wipe_init`, once at start), the scenario select's sky (`hook 8048d650 scenario_sky`) and the
  heat-shimmer board, which the game re-scales every frame (`hook 80474780 shimmer_board`).
- **The wipe with Mario's head.** A window pane (`WinMario` in `LayoutData/WipeMario.arc`) with
  his head cut out of its texture, whose animation stops once a 16:9 picture is inside the head,
  and which stays there, still drawn. The notch between his cap's peak and his nose ends some 411
  units from the middle, against 406 for the edge at 16:9 and 541 at 21:9, so a wider picture kept
  a black wedge at its right edge till the next wipe. `pane_matrix` draws the pane bigger, both
  ways, by how much wider than 16:9 the picture is (`wipe_stretch`), and the head opens past any
  picture. The round wipe (`WipeRing.arc`) opens to 925 units and is only grown for pictures wider
  than 3.9; Bowser's face (`WipeKoopa.arc`) fades out as it opens.
- **Renderer.** The framebuffer becomes a render target scaled separately across and down,
  so its picture has the shape and size the picture has on screen (times the internal
  resolution setting); framebuffer copies are scaled the same way; the picture is
  letterboxed in the window at the chosen aspect, and the pointer maps across it.
- **Aspect.** Settings' "auto" takes the window's shape when it opens; 4:3, 16:10, 16:9, 21:9,
  32:9 and custom are fixed, with bars if the window's shape differs.
- **Narrower than 16:9.** The game has a second layout width of its own, 608, for a console set
  to 4:3. A picture between 4:3 and 16:9 gets a width between the two, evenly (730 at 16:10;
  `layout_width`), and at 608 everything is as that console has it: the location-adjust scale
  is 1, the HUD is at the picture's edges whatever the HUD setting says (there is no 16:9 area
  inside a narrower picture), pictures made to cover a 16:9 screen run past the sides as they
  are, the story-book page and the wipes are framed by the game's own camera, and of the
  port's corrections only the narrowing of lettering and of an anchor inside an anchor is left,
  by 608 over the width, which is nothing at 4:3. Before, such a picture was the 16:9 view
  squeezed. Seen at 4:3 and 16:10 in dumped frames: the title, the file select and the first
  galaxy with its HUD.
- **Never narrower than 4:3** (`sb4_settings::NARROWEST_ASPECT`). A window or screen narrower
  than that (5:4, a screen on its side) or a custom shape such as 9:16 gets the 4:3 picture
  with bars above and below, as the game has no narrower view; before, the 4:3 view was
  squeezed into it. The Display page's preview shows the bars. Seen in a game (14 Dec): a
  720x900 window with the aspect on auto draws a 720x540 picture, the first galaxy's intro
  framed as at 4:3.

## Uncapped framerate

- **No unseen redraw where the next frame paints over the last** (20 December 2026). A game frame
  drawn only blended is drawn again as the game made it before the next, unless nothing it leaves
  can be read (`exact::needed`). Super Mario Galaxy 2's display copy clears nothing, so every
  frame was drawn again: 180 pictures a second for 120 shown at 120 Hz. It starts each frame with a
  flat, unblended picture over the whole screen, writing depth whatever is there: the next frame
  painting all of it over before anything reads it now counts as a clear (`painted_over_first`).
  On the Ally X at 120 Hz: 120 pictures a second for 120 shown, the card's time 461 to 421 ms a
  second with FSR, 768 to 516 at 1080p with 4x MSAA. The storybook, which reads its copies across
  frames, is still drawn again, as it must be. A picture held against depth, also this frame's
  own, paints nothing where it fails its test, and does not count as painting it over (a review
  on Windows found it counted once any depth was written; no place in the game was found that
  does so). Nor does one that culls both faces, and the draws must cover the picture shown where
  it is, with all of the usual 640 by 456 beside it. One that culls one face is taken to show its
  front, as the game's flat picture does.
- **Frames between tried again on Linux too** (`Pace::probes`, as on a Mac): the 890M's clock is
  low as the game starts, and nearly every run gave frames between up in its first seconds and
  never took them up again. Now at 120 Hz with FSR, or 4x MSAA at 1080p: 120 shown a second
  throughout; with HDR at 1080p, which does not fit, tried and left again as on a Mac.
- **Capped at the monitor's refresh rate by default on Linux** (20 December 2026; uncapped is
  still a choice in the menu; on Windows and a Mac the default stays uncapped, as nothing was
  measured there to ask for another, and on a desktop card the pictures past the screen's rate
  cost no clock). On the Ally X (Radeon 890M, FSR Performance from 961x541 to 1080p, 120 Hz,
  vsync off), uncapped drew 320 pictures a second, of which some 120 could show: the card was busy
  all the time and its clock fell to about 1690 MHz under the chip's power limit. Capped: 180
  pictures a second (120 shown, the rest each game frame drawn as the game made it), the card half
  busy at about 2065 MHz, the game at 60 and the picture as smooth. A settings file that says
  `uncapped` keeps it.
- The game's frame loop still waits for a 60 Hz retrace, driven by a host timer, so game speed and
  physics are unchanged.
- Each game frame is recorded as a list of draws with their register blocks, each draw tagged
  with the display list it came from (`crates/gx`).
- Between game frames the window draws the latest game frame again with its transforms put
  part of the way from the frame before (`crates/render/src/interpolate.rs`), so the picture
  runs one game frame behind the game.
  - The camera's movement between the two frames comes first: each draw that is alone of its
    kind in both frames gives the movement that would take it from one to the other if it stood
    still in the world, and the one shared by the most things (each matrix counted once,
    however many draws use it) is the camera's. Where little stands still, more things may drift
    side by side; a sky, which is drawn around the camera wherever it goes, shows just how the
    camera turned, and what turned exactly so is asked first (`View::shown_by_the_sky`). Without
    that, things that came into view started far off and swept across the picture for a frame.
  - Draws are matched by source (display list, or for immediate draws their index count), state,
    primitive type and first texture; several instances of one source pair with their mutual
    nearest neighbour by position once the camera's movement is taken out. So what stands still
    (a field of flowers, coins, shadows) is matched exactly, however fast the camera goes, and
    particles that are born and die keep their own partners. Models alike, as many as the frame
    before and none much further from the one in its place in the order than from the nearest,
    are paired in order: a few enemies close together swapped arms and heads otherwise, and were
    drawn torn between frames. What is left over is matched
    again without the texture, for animated ones.
  - Not everything moves as most of the scene does. The four movements that the next most things
    share are kept too, and a group of like draws goes with the one that leaves it nearest to
    where it was, then with the drift its own members share. On the title screen the camera's
    movement is the planets' and clouds', while the sparkles Mario leaves hang still in the
    picture: moved with the planets, each was paired with another sparkle, and they flickered.
  - Nearest counts size and turn as well as place: the glow round a rock to break is several
    particles of different sizes at one spot, which took each other's size as one was born or died.
  - Blended: position and normal matrices, the positions and directions of lights that kept their
    colour, and the projection when its type is unchanged. Of the texture matrices, those that
    place a texture by where a surface is or faces (the shine on a Star Bit, light and shadow
    cast on the ground) and those that place a copy of the picture (the world map zooms away as
    one when a level or Starship Mario is entered). Left as the later frame has them, they ran a
    frame ahead and slid back with the surface sixty times a second: shines flickered, and the
    whole map shook. Those that move a texture over its surface are blended where it moves by up
    to a 32nd of its width (rivers, lava, waterfalls, conveyor belts): further than that it has
    started over, or shows another picture of several on one texture. A projected texture has
    started over when its rows changed by about as much as what they are divided by, the last
    column left out, which is how things are at the world's origin.
  - A draw without a partner (a particle just born), or one that jumps (moved far for its
    distance from the camera, or turned more than about 37°), is taken to stand still in the
    world: it moves with the camera. Unmoved, it would slide against everything round it and
    jump into place at the next game frame.
  - When the camera turns more than 30° in a frame, or most matched draws jump and the camera
    was not already moving that fast the same way, it is a camera cut and nothing is blended.
- Timing: each game frame carries when the console would show it, the next field after the
  game finished it. The window starts towards a game frame as long before that time as 95% of
  the last 120 frames arrived ahead of it, holding one that comes earlier (`window.rs`,
  `start_time`), and the share of the way is the time since that start over the console's time
  between the two frames. The game takes more or less of its 60th of a second over a frame, so
  frames arrive a few milliseconds early or late; started as they arrived, everything that moved
  stopped or skipped by up to 2 ms twenty to thirty times a second. The host's timers are kept
  at 1 ms also while the window is covered or silent, when Windows 11 would go back to 15.6 ms
  and the game's 60 Hz with it (`crates/hw`, `raise_timer_resolution`); the console's fields
  are timed by them. Frames are drawn as fast as they can be, at the frame-rate cap
  (the monitor's refresh rate or a custom number; a frame missed by waking late does not lower
  the rate), or with vsync at the screen's rate: FIFO presentation, each frame waiting until the
  one before is on screen where the GPU offers present wait, and a cap 2% over the refresh
  rate, as some drivers present faster than the screen with vsync on. Vsync at half rate (a
  frame for every second refresh): Vulkan has no swap interval, so each frame waits for
  itself to be on screen (present wait) and is followed by the next no sooner than one refresh
  later, which FIFO presentation then shows at the refresh after that; the cap is 2% over half
  the refresh rate, which alone sets the pace where the GPU has no present wait.
- Framebuffer copies: before the next game frame is drawn, the one before is drawn as the game
  made it (unshown if it was last shown blended, or if the cap kept it from being shown), so
  the next reads the game's own copies; not when the next makes all those copies again before it
  reads them and the framebuffer was cleared (`exact.rs`), as in most frames. Drawing a game frame again reads the copies it read
  the first time: its first copy into a texture goes into a second image kept for that
  texture, and until a drawing has made that copy, its draws read the image as it was.
- Costs on an RTX 5090, from the title screen (150 draws) to the first level (760): 10 to 50 µs
  to blend a frame (the blended blocks, 0.7 MB of them in the level, are written straight into
  the GPU's buffer), 80 to 290 µs to pair one game frame with the next, 0.1 ms to record a
  frame; uncapped frame rates are under *Performance*.

## Performance

Measured with `--frame-log <file>`: one row per window frame (CPU, GPU-timestamp, present and
wait times, what was drawn and uploaded; the theater room's frames too), one per game frame,
GPU memory, working set and CPU use every 250 ms, one row per frame the game thread handed over
(how long it worked, idled and waited for the queue), and a line for whatever took long on any
thread (a disc read, a late timer, a wait for a pipeline, a call into the window system). The
route is scripted: title and file select, the story intro, and a minute of the first level.
Windowed 1920×1080, 21:9, 4× MSAA, uncapped, interpolation on, RTX 5090. Pictures are checked
by dumping every 30th frame (`--dump-frames`, exact and with `--dump-blend 0.5`) and comparing
them pixel by pixel with the build before.

Two things to know before measuring:

- **The driver keeps its compiled shaders by the program's file name.** A copy of the same
  build under a name the driver has not seen compiles every pipeline again on its first run
  (generic ones up to 0.35 s each, a material's up to 0.18 s; the first picture comes after 1.1
  to 2.0 s instead of 0.35 to 0.45 s, and the background threads compile for some ten seconds).
  The same name with other contents, or in another folder, is warm. `pipelines.bin` made no
  difference either way with this driver: a new name with it was as slow, a known name without
  it as fast. So builds are compared under one and the same file name.
- **Dumped frames are not the same from run to run.** The same build gives one of three or
  four sets of pictures (alike up to frame 60, then all a little further on or behind until
  the story's pages bring them together again), depending on how its start-up happened to be
  timed, and under load its later frames come out differently again. A build is compared with
  a run of the build before that gave the same pictures up to there.

- **Pipelines**: made ahead and kept between runs, see *Pipelines made for one material*.
- **Per draw**: the pipeline, textures, dynamic state, push constants and buffers are bound only
  when they change (`Bound`); of the textures and samplers only those that changed are pushed,
  and of the dynamic state only the part that changed (viewport, scissor, culling, depth). A
  texture unit with nothing bound looks nothing up.
- **Materials**: which pipeline a draw's material has is worked out once for a game frame and
  kept while the frame is drawn again between game frames (45 to 60 times in the first level);
  blending changes none of the registers a material is made of.
- **Drawing a game frame again** (unshown, for its framebuffer copies): the display copy is
  skipped. Nothing else can go: in 85% of level frames, the next frame reads a copy made 98% of
  the way through the frame before, before remaking it.
- **Pacing**: see the timing bullet under *Uncapped framerate*. Game frames arrive unevenly
  (12–24 ms apart for 16.7 ms frames), and starting from arrival made the picture speed up and
  stall.
- **Memory**: device memory comes in 64 MiB blocks, and an emptied block goes back to the
  driver (one spare is kept). An image over 32 MiB (render targets at high resolutions) gets a
  block of its own size, so it leaves no holes too small for the next. When a frame uploads more than 16 MiB (HD textures), texture data
  goes into the staging buffer on up to four threads. A frame whose new textures and kept
  geometry need a bigger staging buffer than its slot has finds one already made: the game's
  side asks for it, on a thread of its own, when it sends the frame (Starship Mario's arrival
  takes 21 MiB, and a buffer that size took the driver 5 ms to make while the frame waited).
  The buffers for kept geometry start at 17 MiB of vertices and 2 MiB of indices, each further
  one twice the one before up to 132 and 16 MiB (the first used to be that big, for the 4 MiB
  the title screen keeps and the 15 MiB the first level does). A staging buffer over 4 MiB is
  let go when no frame has needed that much for ten seconds (host buffers after the level has
  loaded: 106 → 77 MB), besides one over 64 MiB going as soon as frames need a quarter of it.
  The button prompts' lettering keeps only the font sheets it draws from (the game's own or the
  HD pack's, not both for each size).
- **Arriving at Starship Mario** (the file select's Start to control returned, `--frame-log`, 3440×1440,
  4× MSAA, uncapped): the ship's models and textures (105,000 vertices, 79 textures, 21 MiB with the
  vertices) show up in one game frame. They used to be decoded again in each of the next ten
  frames, until their memory had gone ten frames unchanged (see *Kept geometry*): the game
  missed eight to fourteen frames of its 60 (up to 47 ms apart) and the picture stood still for
  up to 39 ms. Now one game frame is late (about 30 ms) and the picture stands still for 12 to
  17 ms, once: that frame decodes the vertices (10 ms, not 20: attributes read a format at a
  time, not a component) and textures (16-bit formats a block row at a time), and the staging
  buffer for them is made before it is drawn. What is left is a game frame that takes two of
  the console's fields. Steady state is unchanged (a 3 ms stream a frame, mostly hashing).
- **Alt-tab**: when the window covers its monitor (borderless or fullscreen), the swapchain is
  made with full-screen exclusive mode disallowed (`VK_EXT_full_screen_exclusive`, where the
  driver has it). The desktop then always composes the game: switching away no longer blacks out
  the screen, minimises the window or remakes the swapchain. Composing costs about 5% of the
  frame rate at 5120×2160. A framed window is left to the driver, because there the flag only
  slows presenting. Fullscreen at the desktop's own mode does not switch modes.
- **Launcher**: frames are given their times from the desktop's refresh, because a driver setting
  can turn vsync off (it drew 5,500 frames a second). Minimised, or with none of its window
  showing (covered by the game's), it checks four times a second instead of drawing; shown beside
  the game (on another monitor, or in what the game's window leaves of the screen) it draws the
  Now playing screen smoothly. See *Ninth pass*.

Before → after, windowed 1920×1080 with the HD pack (3 and 2 runs), and 5120×2160 borderless:

| Scene | avg FPS | peak FPS | 1% low | 0.1% low | CPU per frame |
|---|---|---|---|---|---|
| Title and file select | 752 → 746 | 1057 → 866 | 330 → 366 | 320 → 331 | 152 → 95 µs |
| Story intro | 858 → 836 | 5332 → 5324 | 308 → 299 | 226 → 216 | 200 → 142 µs |
| First level | 450 → 590 | 612 → 608 | 276 → 323 | 187 → 213 | 617 → 336 µs |
| 5K title | 227 → 213 | 351 → 318 | 97 → 95 | 94 → 93 | 175 → 134 µs |
| 5K intro | 207 → 194 | 654 → 605 | 88 → 86 | 70 → 72 | 385 → 329 µs |
| 5K level | 175 → 168 | 196 → 184 | 93 → 90 | 88 → 85 | 825 → 619 µs |

- Without the HD pack the windowed figures move the same way (level 464 → 592 FPS, 1% low
  275 → 317). Windowed at 2.67× scale (a 5K-sized GPU load the desktop does not compose),
  before and after are level: level 174 → 175 FPS.
- The title's peak was one second where frames piled up around a late game frame (40 in one
  game frame, 11 normally); its frame times are now steadier (rms 0.74 → 0.52 ms).
- Pipelines: base compiled 5 in the title and 12 in the intro (2.8 ms) on every run. This was
  measured before the merge with the specialised pipelines, which replaced that scheme (see
  *Pipelines made for one material*).
- Device memory reserved: 256 → 192 MB through the title and intro, with the same 256 MB peak
  in the level; at 2.67× scale, 1040 → 948 MB through the level, peak 1040 → 1034 MB.
  Composing 5K borderless costs the driver about 320 MB more.
- Private bytes in the level: 943 → 884 MB. Uncapped, CPU and GPU time per second hardly
  change, because more frames are drawn; per frame, the CPU does about half the work in the
  level.
- Alt-tab, six switches each: fullscreen used to minimise and remake the swapchain on every
  switch (15–36 ms, gaps up to 99 ms) and now does neither (longest gap 12.3 ms); borderless's
  longest gap went from 22.4 to 12.3 ms.
- Launcher: a full core → 5.6% of one, drawing the monitor's 165 frames a second; minimised,
  3.1% → 0.6%.
- Heavy GPU loads (5K, 2.67× scale) make the game itself miss about 100–200 of its 60 Hz ticks
  on this route, before and after alike: a lead for later. (Followed up below, under what was
  left alone.)

### Second pass (13 December 2026)

The table above was measured before the specialised pipelines were merged, at 21:9. With them the
same route runs several times as fast, and what limits an uncapped frame rate at 1920×1080 is the
render thread's own time per frame, no longer presenting. So this pass went after that time, and
after memory. Windowed 1920×1080, 16:9, 4× MSAA, uncapped, interpolation on, RTX 5090, the scripted
route cut to 112 s (48 s of the level); every build run as `sb4-game.exe`, with a warm driver
cache; two runs each with the HD pack, the range between them in brackets where it matters. The
machine was shared with other work while this was measured: a run was stopped when the HD pack
builder started, and the half seconds in which other programs took 1.5 cores more than usual are
left out (0 to 8% of a run).

Before → after, with the HD pack:

| Scene | avg FPS | 1% low | 0.1% low | render thread per frame | GPU memory | working set |
|---|---|---|---|---|---|---|
| Title and file select | 5095 → 5562 | 1034 → 867 | 447 → 389 | 100 → 68 µs | 553 → 424 MB | 714 → 614 MB |
| Story intro | 4592 → 4638 | 692 → 490 | 353 → 357 | 131 → 94 µs | 618 → 489 MB | 913 → 803 MB |
| First level | 2632 (2578–2686) → 3643 (3633–3653) | 824 → 619 | 476 → 364 | 309 → 190 µs | 618 → 489 MB | 930 → 825 MB |

Without the HD pack (one run each): level 2675 → 3586 FPS, render thread 301 → 190 µs, GPU
memory 490 → 361 MB, working set 666 → 609 MB; title 5379 → 5394 FPS and intro 4746 → 4718, both
held by the graphics card.

- The game thread's time per frame is unchanged (2.1, 2.7 and 3.4 ms in the three scenes), as is
  the graphics card's (150, 170 and 207 µs); the process uses 1.24 → 1.15 cores in the level
  while drawing 38% more frames. Private bytes in the level: 1593 → 1370 MB.
- **The lows are lower, and why:** before, the slowest 1% of frames were the ones in which a game
  frame arrives (pairing, a drawing of the frame before, then the new one: 1.2 ms). After, the
  graphics card is busy 75% of the time in the level instead of 55%, and presenting now and then
  waits a millisecond for it (the slowest 1% present in 1.1 ms on average, 0.09 ms before). Those
  frames are 1.6 ms long: nothing a screen shows, but the figure is lower. The title and the
  intro are at the graphics card's limit already, so their frame rate barely moves.
- What each change did, in the level, one run each on top of the one before: materials worked
  out once per game frame 309 → 237 µs a frame (2632 → 3189 FPS); blending written straight into
  the GPU's buffer, and the commands' block table made once per game frame, → 208 µs (3480);
  only changed descriptors and dynamic state sent → 191 µs (3611); the pairing's maps hashed
  with the fast hash → pairing 387 → 292 µs per game frame (3638, the frame rate within the
  runs' spread); kept geometry's buffers sized to need → GPU memory −129 MB; the prompts'
  lettering keeping only the sheets it draws from → working set −100 MB with the HD pack; a big
  staging buffer let go when idle → host buffers 106 → 77 MB once the level has loaded.
- The table's "after" is the build as it was before two last corrections (the rule for letting
  a staging buffer go, and a change to the pacing that was taken out again, see below); neither
  touches what the table measures.
- Where a frame's 400 µs went in the level before (section timers, 769 draws): materials 66,
  blending 57 and copying the blended blocks 22, presenting 52, binding pipelines 36 (148 a
  frame), framebuffer copies 25 (5 a frame), pushing descriptors 22, push constants 20, dynamic
  state 13, the draw calls 13.5, submitting 12, texture lookups 10. What is left is mostly the
  driver's (presenting, binding, pushing, drawing) and the blending, which is memory traffic:
  660 matrix blocks a frame.
- Pictures (HD pack off, every 30th frame of the route): the exact dumps are the same, 129 of
  129, as the build before's in a run that started alike, and the half-blended ones 128 of 128
  (the build as it is now; steps on the way to it the same, three times over). The build before
  does not give the same pictures twice either (see above; from Peach's letter on they also go
  with how loaded the machine is), and a run that started as no run of the build before did has
  nothing to be compared with. The theater room's pictures cannot be compared so at all: its
  animation goes by the clock, and two runs of one build differ along the sky's moving clouds
  (up to a fifth of the pixels, by a level or two); side by side, before and after look the same.
- The settings menu open over the title (taken while another program used the graphics card, so
  only against each other): 10–15 µs more of the render thread per frame and 30–40 µs more of the
  graphics card's, before and after alike.
- The theater room without a headset (`SB4_VR_PREVIEW`, a room frame per game frame, taken
  beside the same other program): drawing a room frame takes the render thread 0.08–0.10 ms and
  the graphics card 0.04–0.07 ms (97 draws in World 1's room, 125 on Starship Mario), but making
  it takes 0.39 ms (World 1) to 0.80 ms (Starship Mario), per eye: every model is posed and its
  animations worked out again for each eye. That is the next thing to take up for the headset
  (not measured in one). GPU memory with a room: 746 → 654 MB (Starship Mario), 686 → 557 MB
  (World 1).
- Start-up to the first picture, warm: 0.35–0.46 s, before and after.
- Launcher (the build of the same day, on a copy of the settings): window after 0.7 s, 6% of a
  core at rest and 8% on its pages (165 frames a second), 0.3% minimised, working set 330–380 MB,
  GPU memory 203 MB. Left alone. It draws at the screen's rate also when it is not the window in
  front (5.5% of a core); slowing that would show in its moving sky, so it is the user's call.

**The stall with the background pipeline builder.** Not reproduced: none in 11 runs of 112 s
(20 minutes), where the earlier measurements had one in every run of 140 s. Their logs, read
again, say where it was: at each of the 7 stalls the window thread is between two drawings for
1.04 s (none takes long, none starts), and the game thread stops in two parts of about 0.55 and
0.45 s, each right after it handed a frame over, with exactly one frame made in between. Handing
over ends in posting the window a message. So both threads were held inside the window system
(the game thread in `PostMessageW`, the window thread in one of its own calls into it), not in
the renderer and not in the compiling threads, which only make the frame rate what it is: every
run with a stall drew 4,000 to 4,500 frames a second in a window, the runs without (generic
pipelines, and the build before the merge) 760 to 840. What held the window system is not
known, nor why the same rates went without a stall this time. Ruled out by those logs and
these: the compile threads' priority (the earlier test), the render thread waiting for a
pipeline or building one (noted in the log now; only in the first 1.3 s of a run with a cold
driver cache), the pipeline cache being saved (34–40 ms every 20 s on a compile thread, and no
frame late for it), a late timer, a disc read, the queue. The frame log now also times the
title being set, the frame message being posted, and the window's messages and ticks, so the
next one names its call.

Measured and left alone:

- **The game waiting for the window under a heavy load.** Each game frame costs the window two
  drawings (the frame before as the game made it, for its copies, then the new one part of the
  way), and when the two take longer than a 60th of a second the queue fills and the game waits.
  Drawing the waiting frames once each, as the game made them, until the queue is empty again
  was tried: at the 5K-sized load (2.67× scale, 21:9, 230–430 frames a second, beside another
  program on the graphics card) the game kept 59.0–60.0 of its 60 frames a second without it
  and 59.7–60.0 with it, two runs each that differ more among themselves than the two builds
  do, so it was taken out again. It changes what is shown when, so it wants a case that shows
  the gain first.
- **Blending** (10–50 µs a frame): memory traffic, see above.
- **Framebuffer copies** (5 µs each on the render thread: a resolve, the copy pass, and the
  barriers round them): a resolve could be kept for the next copy when nothing was drawn in
  between. Counted in the third pass: 3.3, 4.0 and 6.0 resolves a frame in the title, the intro
  and the level, of which 0, 0.6 and 1.0 had nothing drawn since the one before; at most one
  resolve a frame to save, so it was left.
- **The texture cache's hashing** on the game thread: every bound texture is hashed once per game
  frame; it was not timed apart, the game thread taking 3.4 of its 16.7 ms in the level.
- **`pipelines.bin`** (28 MB, read and checked at start, written as the game ends when new
  pipelines came): no use with this driver, kept for those whose own cache does less. It only grows while
  the shaders stay the same: the play copy's reached 124 MB, which takes 0.16 s more to start
  with than none (after the third pass's changes to it; 0.35 s before).
- **The settings menu's look** is read at start whether or not the menu is opened, and stays in
  memory, as do the button prompts' pictures and the HD title bar's (104, 103 and 35 MB of
  live heap before the lettering change, which took 100 MB off the working set between the
  first two): reading them at first use instead would make the first F2 wait for the disk.

### Third pass (14 December 2026)

FXAA and SMAA were taken out first (MSAA is the one anti-aliasing setting), then the render thread
again, on the condition that the upscalers lose nothing and keep working. Same set-up as the
second pass: windowed 1920×1080, 16:9, 4× MSAA, uncapped, interpolation on, mailbox presenting, the
HD pack on, an RTX 5090 with resizable BAR, the 112 s route, every build run as `sb4-game.exe` with
a warm driver cache. Each mode's before and after were run one after the other, alternating, the
same hour.

Before → after, average frame rate:

| Upscaler | Title and file select | Story intro | First level | Render thread per frame, level |
|---|---|---|---|---|
| None | 5308 → 5725 | 4238 → 4585 | 3297 → 3604 | 210 → 171 µs |
| FSR 3 | 2816 → 2975 | 2765 → 2893 | 2216 → 2692 | 341 → 261 µs |
| XeSS | 687 → 1244 | 714 → 1262 | 817 → 1250 | 372 → 268 µs |
| DLSS | 989 → 1359 | 969 → 1347 | 1294 → 1298 | 325 → 239 µs |

- Blending the matrices and the frame before for the motion vectors: 60 → 25 µs a frame in the
  level without an upscaler, 114 → 50 µs with one. The 660 matrix blocks of a frame are blended a
  whole block at a time and then the kept rows put back (row by row took 88.7 µs, now 17.9 µs; a
  plain copy of them is 8.0 µs), the same to the bit (a test holds it to the row-by-row way,
  NaNs and infinities included); the picture before, which only the motion vectors read, has
  only the matrices and the transform registers worked out, not the normals and lights.
- The upscalers' per-draw values (the LOD bias, the jitter, the bias taken back for alpha) and
  each draw's test for framebuffer copies are worked out once per picture; their ~18 barrier
  commands a frame went down to 4, and the resolve's and the frame start's are batched too. The
  full-window clear before the final copy is skipped when the picture covers the window.
- Vertex, index and the frame's word buffers go in the card's own memory where the processor
  can write all of it (resizable BAR), read-back buffers in cached memory; `SB4_HOST_MEMORY=system`
  keeps the old placement.
- The interface's motion-vector pipelines (drawing over with alpha takes a second pass with an
  upscaler) are made ahead with the others: on a cold driver cache the first such draw made one
  on the render thread, a quarter of a second.
- The texture log setting is read once, not every frame; one-level textures skip the painted-mip
  pass; the texture decoder writes whole blocks a row at a time in every format (palettes looked up
  once per level; a test holds every format to the texel-by-texel way); the sky's grading for the
  settings menu and the title bar works out its weights once per row and column and grades rows on
  several cores (the same bytes as before, tested).
- The frame counter alone no longer starts the system sampler or the GPU timing: only the full
  overlay shows them. The overlay's pictures go straight into the staging buffer.
- The theater room works out each model's draw matrices once for both eyes: Starship Mario 815 → 731 µs a
  room frame (World 1 358 → 348 µs), the card's time 55 → 39 µs.
- `pipelines.bin` (version 2, version 1 files still read): checked with a fast hash, read and
  written without extra copies, not written again when nothing changed. The compiling threads now
  share one pipeline cache: each had been given all of the file, so with the play copy's 124 MB file
  the threads held 1.3 GB, and reading took 0.18 s more. With it: ready 0.61 → 0.42 s, first
  picture 0.78 → 0.59 s, working set 2244 → 958 MB. Compiling with nothing in the driver's cache
  goes as fast shared as apart (pipelines made by 5/15/30/60 s: about 75/108/129/198 both ways).
- The frame log has three more columns: the upscaler's GPU time, its render-thread time, and the
  wait for the swapchain image.

**Presenting held up with DLSS and XeSS.** Partway through, DLSS in the level fell from 1323 to
1110 frames a second, while the card's time per picture stayed 510 µs. After each game frame arrived,
presenting the next pictures held the render thread up 1.1 to 1.9 ms, and the card sat idle for
it: busy 70% of the time instead of 84%. The trigger was the faster matrix blending (putting the
old loop back brought the frame rate back), not anything it does: the render thread got to
presenting sooner after handing over a frame while the card was still on the one before. XeSS everywhere
and DLSS in the title and the intro were held up the same way already before this pass (XeSS:
40% of the presents over 0.5 ms in the level).
More swapchain images (4 and 5 instead of 3) made it worse. The driver takes Vulkan pictures to a
window through DXGI on NVIDIA's windowed path; a forum report describes the same block in
`vkQueuePresentKHR` there. What helped: with DLSS and XeSS, whose work keeps the card busier
than the render thread (500 to 650 µs a picture against 170 to 260), a picture for the window
waits for the frame before to finish before it is handed over, so the queue holds one frame as
it is presented; never with vsync. Where the card keeps up the wait only costs (no upscaler,
level: 3612 → 2855; FSR 3 to 5%), so it is not done there. Doing it only while presents were
held up was tried and dropped: with XeSS it went off and on again and lost up to a third (and
waiting after handing the frame over, before presenting, made DLSS 13% faster in the level but
XeSS's title and intro a third slower). The XeSS and DLSS rows above are from the build that
waits for every picture, which takes the same path with them; the others from one that never
waits.

- Start-up: unchanged by this pass (ready 0.18 s, first picture 0.33–0.35 s, with no
  `pipelines.bin`). Some builds started 80 ms later, three times in a row each, also builds with
  the same code as a fast one: the time goes before the game opens its window, and follows the
  exe file, not the code: run again from the same copy, a slow one was ready in 0.16 s, not
  0.27 s. It is the first start of a freshly copied exe (most likely Windows checking the new
  file), once per update for a player.
- Validation layer (80 s runs): nothing with no upscaler, XeSS or DLSS. FSR 3 gives 10 warnings
  inside AMD's FidelityFX 3.1.6 shaders (32-bit float storage images written through 16-bit views),
  the kit's own.
- Pictures: with each upscaler, dumped every 600 frames through the title, the intro and into
  the level, all four look right. DLSS in the level is held by the card in both builds.

### Fourth pass (15 December 2026)

The question this time: which upscalers cost speed instead of gaining it. Measured on a Radeon RX
7900 XT with its player's settings: the picture 3424×1346, 4× MSAA without an upscaler, 16×
anisotropic filtering, the HD pack, uncapped, interpolation on, HDR off. The seconds counted are those in
which no other copy of the game ran on the PC, two rounds of 17 for each number, taken in turns.

Before → after, average frame rate (the slowest 1% in brackets):

| Upscaler | Hub | Honeyhop Galaxy | Tall Trunk Galaxy |
|---|---|---|---|
| None | 777 → 797 (323 → 310) | 750 → 785 (236 → 257) | 621 → 648 (249 → 251) |
| FSR, Quality | 175 → 1187 (82 → 372) | 169 → 1207 (82 → 320) | 169 → 1082 (81 → 337) |
| FSR, Performance | 190 → 1422 (90 → 415) | 190 → 1447 (89 → 350) | 190 → 1379 (91 → 397) |
| XeSS, Quality | not upscaling → 951 (303) | not upscaling → 956 (262) | not upscaling → 873 (270) |
| XeSS, Performance | 467 → 1102 (274 → 318) | 460 → 1123 (215 → 281) | 451 → 1081 (243 → 303) |

XeSS at Quality refused the picture's size before, and the small picture was shown stretched (about
1050 a second). What was wrong with each upscaler, and what was done, is under *Upscalers, motion
vectors and Reflex*: FSR ran as FSR 4, XeSS was asked for a size a pixel short, and both make one
and a half pictures for each refresh of the screen now, with the last of them moved for those between.

After, in Honeyhop Galaxy, one round: FSR at Native 804, Balanced 1245, Ultra Performance 1627; XeSS
at Native 707, Balanced 1046, Ultra Performance 1221. With HDR: none 500 → 534, FSR at Quality
152 → 980, XeSS at Quality 782. (That was with HDR as it was then. With the interface kept apart from
the world, see *HDR*, in play in the same galaxy: none 446 → 478, FSR at Quality 858, XeSS at Quality
701; two runs each.) XeSS at Native is the one mode slower than no upscaler (by a
tenth): it draws as many pixels and adds its own work, as anti-aliasing. DLSS was not run: no card here has it.

- **Pictures between two game frames are recorded once** (`SceneKey`, `KeptScene` in `renderer.rs`).
  Ten or more pictures are drawn between two of the game's frames by the same commands; only the
  words of the blocks put between the frames are others. Recording them took the render thread
  0.65 ms a picture, more than all else it does, and with an upscaler that was what held the frame
  rate. The commands up to where the picture is shown have a command buffer of their own, which is
  handed over again for the next picture drawn alike: the same game frame, blocks, buffers, and
  `epoch`, which moves on with whatever else the commands are made from (pipelines, the render
  target, settings, textures put in place of others). What differs from picture to picture belongs
  in the words, not in push constants (the jitter went there), and what recording leaves behind
  on the renderer has to be in `KeptScene` (with HDR, how far on the interface's marks are). The pictures are the same to the byte without an
  upscaler (24 of 24 dumped), and the same on average with FSR. `SB4_KEEP_SCENES=0` records each
  picture; `=dumps` keeps them for dumped frames too, to compare the two.
  With HDR's marks of the game's interface (see *HDR*), a kept scene marks by the number it was
  recorded with, which its picture reads (`Cover::tag`), and empties its frame's coverage first
  each time it is handed over: what it marks moves from picture to picture with the words, and
  the picture before's marks by the same number would count too (they did, a row or three along
  the edges of a title card's sliding bars). A frame that marks its interface after a picture is
  shown keeps no scene, nor does one recorded as the coverage is made or emptied. Tried on 15 Dec
  (the merge of hdr and level-perf-pass): with `SB4_HDR_DEBUG=hud`, `--dump-blend 0.5` and nine
  `SB4_DUMP_STEPS`, Yoshi Star Galaxy's title card dumped with `=dumps` and `=0` is the same
  but for the background's twinkle and the FPS counter; and 60 s of HDR10 with FSR under the
  validation layer, nothing reported.
  No scene is kept while the scene is path traced (see *Path tracing*): each picture's light is
  traced where its camera is, before its draws, so there is nothing alike to hand over.
- **A new game frame's draws are matched with the last one's on a thread of its own**
  (`pairer.rs`), while the frame waits for its turn: it comes 4 ms before it as a rule, and 95% come
  2 ms before. The matching takes 1 to 2 ms, which came between two pictures.
- **A picture waits for its place with the card before it chooses the moment it shows**
  (`Renderer::wait_for_place`), not after: with the recording gone the render thread ran further
  ahead of the card, and pictures were as old as the queue was long. Without these two the
  slowest 1% without an upscaler had gone from 233 to 219 (Honeyhop) and from 322 to 280 (hub).
- Tried and left alone: a third frame in flight, 2 to 6% faster, for a picture more of delay.

**Every mission was visited** for this pass, all 250 of the galaxies' and the eight world maps, with
the player put at up to twelve places of each (`--stage`, `--place`), and the pictures looked
through for faults; what looked wrong was drawn by Dolphin from a recording of the same frame
(`SB4_RECORD`). All of those were the game's own (the magenta Mario of Starshine Beach, the dark box in
HomeCenter, the triangles in Flipsville's sky) but one: the sun's glare shining through planets (see
*Framebuffer reads by the CPU*). That one also had the pointer pick up Star Bits through the ground.

### Fifth pass (15 December 2026, night): path tracing on an RTX 5090

Measured on an RTX 5090 with its player's settings: 5120x2160 windowed, DLSS Performance with Ray
Reconstruction, four bounces, HDR10 (1500 nits, paper white 480), Reflex, interpolation on, along
the route from the title into Starship Mario (`bench/run.sh`, seconds 40 to 70, the driver's shader
cache warm). Game frames a second, and the card's median time for a picture:

| | Game fps | Card (ms) |
|---|---|---|
| Before | 35.4 | 27.9 |
| Path tracing pass | 58.6 | 16.9 |
| And DLSS's | 58.2 | 17.1 |

`SB4_TRACE_TIMER=1` (new) prints the card's medians for each of the tracer's passes every 240
frames: the trace itself is 13.4 ms of the 17, the bottom-level structures 0.55, the top-level
0.03, Ray Reconstruction 2.35 (`SB4_UPSCALE_TIMER`), the tracer's own denoiser nothing (RR does
it). One bounce is 15.7 ms and two 16.9: the bounces after the first are cheap, the first hit and
its light are what cost.

- **The trace** (`pathtrace.wgsl`): a hit's corners are put through the draw's vertex code only
  where its colour is needed (`transform` skipped for a shadow or occlusion test); paths end by
  Russian roulette from the first bounce on (the survivors weighed up by the chance they had);
  a bounce's shadow rays skip what is not opaque (`RAY_FLAG_CULL_NO_OPAQUE`: no texture stages
  run for alpha-tested leaves and fences under a bounce's dim light); the glow ray only where a
  picture has glowing draws (flag 128) and the see-through test only where it has see-through
  ones (flag 64).
- **The blocky shadows** a player saw on 15 Dec (square steps along every shadow's edge on the
  ground): the shadow ray left a lifted surface into the back faces of its own model near it.
  Back faces within the lift of the ray's start are passed (`shoot_off`, with the triangle's
  size), see-through surfaces let their share of light through (`light_through`), and the lift
  is held to the surface's own size.
- **DLSS** (`upscale.rs`): it ran on every picture even where the others run on one and a half a
  refresh, with the last moved for those between, and every picture copied the render target, its
  depth and its motion into images of its own. DLSS now keeps the others' interval, is given the
  render target, depth and motion as they are (tagged, `TARGET_USAGE`), and only its 16-bit mask
  is a copy. Without path tracing, at the same settings: 508 pictures a second shown before, 735
  after (no upscaler: 1173); the card's median 1.72 ms to 0.43; the same picture (mean
  difference 0.02 of 255, interpolation off). With Ray Reconstruction it no longer runs as
  upscaler and then again as denoiser while the tracer starts: the picture is stretched once
  until the tracer's guides are there. The card is no longer waited on for the frame before while
  path tracing (`card_bound`).
- **Hitches loading levels**: with the driver's cache cold (a new name for the program), turning
  path tracing on had the render thread make four traced pipelines, up to 443 ms each, in one
  1.3 s stop. `make_ahead` now makes the traced copies of the pipelines it makes ahead (and, with
  HDR, the ceiling pass's for draws that add light) on the pipeline thread, and runs again when
  path tracing is turned on. Warm runs had no game frame over 40 ms.
- **The game waits for the drawing, not for the hand-over** (`sb4_hw::set_field_gate`,
  `sb4_render::frames_full`): where drawing fell behind the game (path tracing at 20 frames a
  second), the guest's video field came on time and the game thread then blocked handing its
  frame over, inside a field, while the sound it had queued for that field ran out: the sound
  cut out, or a track played only its start (title to Starship Mario). Now the video field
  interrupt itself waits, 1 ms at a time and at most 1 s, while the renderer holds as many of
  the game's frames as it takes (`QUEUE`), so the game's time and its sound slow down together.
  At 20 frames a second: 740 buffers the game had not queued in time and 314 silent 20 ms
  windows in a 60 s recording before, 1 and 0 after; at 58 frames a second nothing changes.
  `SB4_FIELD_GATE=off` hands over as before. A buffer the DSP starts that the game did not queue
  (`Dsp::queued`) is played as silence, not as what was left in memory, and the log says how
  many in a row (`[audio] the game queued no sound for ...`).
- **Frame generation**: it starts over (no frame made between a picture and one from long
  before) after a gap of more than 250 ms and when the menu closes, makes no frames while the
  menu is open, and presents without waiting for the screen with FSR's as with DLSS's. While it
  makes none (it failed) the frames between the game's are FaceShip's again, and its again once
  it does; a minimised window, which has no swapchain, changes neither (it had turned FaceShip's
  back on for good, so both ran after it was restored). Along the route with path tracing (70 s,
  the window behind others): DLSS's made no picture at all before (2632 shown, all the game's,
  29 game frames a second) and 1583 now (5087 shown for 3504, 49.5 a second); FSR's 3054 (6780 for
  3726, 52.5 a second). Why DLSS's makes one for under half of the game's frames is not known: it
  says nothing keeps it from them (its state's status is clear).
- **The count of frames waiting** (`WAITING` in `window.rs`, read by the field gate) never goes
  below none: it is set to none when drawing fails, while a frame may still be on its way, and a
  count wrapped round would have held every video field for the gate's second.
- **Watching for a hang**: a stop that no guest thread answers names what the drawing thread
  was doing, for how long, and how many of the game's frames were in its queue
  (`watch::drawing_now`).
- **The boot hang** (the game stood still 10 to 85 frames in, the guest in its frame hand-over
  from the store at 0x804be108, the drawing thread waiting for a frame; Windows then closed the
  game as hung): `App::draw_pending` takes the game's frames from the queue, after the one held
  for its turn, until 50 ms have gone (`MESSAGES_EVERY`), and left the rest to their own
  `WM_FRAMES` messages. A call could use a frame's message up and take no frame (it drew the
  held one first and ran out of time, or held the next again); with two left, as many as the
  queue takes, the game waited for room and posted no other message, nothing was held, and the
  window thread waited for messages for good. A drawing thread slow at the start does it: path
  tracing with the driver's shader cache cold (a new build, or a new program name; a pipeline
  compiled on the drawing thread took half a second), or the validation layer. With
  `bench/run.sh` and a program name the driver had not seen, it stopped 3 times in 3 before
  and 0 in 2 after. Now a call that runs out of time with frames left posts another message,
  and the window's loop never waits for messages while a frame is in the queue.
- **The pointer trailing the hand with path tracing** (a player: slow and stuttering at a low
  frame rate): with the card at its limit (17.2 ms a picture, the game at 57 frames a second),
  the field gate let the game run two frames ahead, and a game frame waited 32 ms in the queue:
  52 ms from the game reading the pointer to its picture shown, against 8 without path tracing.
  The game's next field is now held while one frame waits (`GATE_AT` in `crates/render/src/lib.rs`;
  `SB4_FIELD_GATE=2` holds it at two as before, to compare): 35 ms, at the same 57.5 frames a
  second (two runs of each, alternated, the pointer circling: `bench/latency.py`, from the
  game thread's hand-over log). Without path tracing nothing changed (60 frames a second, 8 ms).
  Frame dumps of the pointer jumping across the screen show it there three game frames later,
  with Ray Reconstruction and without: the denoiser does not smear it. What is left is the
  frame rate itself: with three pictures not fitting in a game frame, none are drawn between
  them (`Pace::keep_up`), so the screen shows the game's 57 a second.

### Sixth pass (15 December 2026, evening): the trace in under a third of the time

The same machine, settings and route as the fifth pass (`bench/run.sh`, seconds 40 to 70), the
build before and after run in turns under one program name, the driver's cache warm:

| | Game fps | Card a picture (median, 90th) | Trace | Parts |
|---|---|---|---|---|
| Before (2c7e8e1) | 57.5 | 17.2 ms, 18.2 | 13.43 ms | 0.54 ms |
| After | 60.0 | 7.0 ms, 7.2 | 3.78 ms | 0.32 ms |

(Two runs of each; the second before-run 57.6 and 17.2 ms. The drawing thread waited on the card
for 15.5 ms of each frame before, 0.5 after.) The game now keeps its 60 frames a second with
9.7 ms of the card's time to spare; frame interpolation still gives way (`Pace::keep_up` wants
three pictures to fit in 85% of a game frame, 4.7 ms each, and Ray Reconstruction alone is 2.35).

- **The game's vertex work once a corner** (`cs_scene`, `made`): every time the tracer shaded a
  surface or alpha-tested what a ray met, it ran the draw's vertex code (`transform`: matrices,
  colour channels, eight texture coordinates) for all three corners of the triangle, for every
  ray of every bounce. Run for one corner and used for all three, the trace took 7.0 ms against
  11.1 in the same run (a test, not a picture): a third of its time. Now `cs_scene` runs it once
  for each of the scene's corners (some 232,000 a frame on the route) and keeps the colours, the
  normal and the texture coordinates the draw makes (11 words, and 3 for each coordinate: the
  renderer lays the records out by transform register 0x3F, `Record::made_words`), and
  `stages_color` and `surface` read them, with the corners' places from `corners`. 11.06 ms to
  3.83 in the same run; then taking the corners' places and normals from there too, 3.84 to 3.79.
- **Material code in one place**: NVIDIA's driver puts a function's code at each place it is called,
  so the texture stages were in the shader at every ray that alpha tests (3.8 MB of code, a minute
  to compile). Each function that meets surfaces or shades them is now called from one place, in a
  loop (`shoot_off`, `light_through`, `shares`): 1.35 MB, 9 s to compile, and the trace some 11.1 ms
  (13.4 before, in separate runs). A ray query no longer runs material code while it is open:
  `gather` holds the four nearest surfaces that are not opaque, and the caller alpha tests them
  after it, nearest first, looking along again past them where there were more (`GATHERS`, 16 times
  at most: 64 such surfaces a ray). Kept as calls instead (`DontInline`), the functions lost the
  graphics device at the first level, every time, and were slower up to then.
- **Fused arithmetic**: the path tracer may fuse multiplications and additions (`//#fuse`, see
  `tools/shaders`), as it has one pipeline and no picture to match exactly.
- **The picture is the same**: a test shader that shaded each camera pixel both ways (the code
  before and after) and marked where any of the surface's colour, normal, place, lift, ambient
  light, highlight or motion differed by over 1/1024 marked no pixel in 15 frames from the title
  to Starship Mario; the same test with every pixel marked lit 52% of the picture (the rest is
  sky and interface, drawn by the raster pass).
- **Where the rest goes** (each left out in turn, timed side by side): the camera's shadow rays
  0.47 ms, the shadow rays of the surfaces paths meet 0.31, the camera's colour and reflections
  next to nothing; the rest is the rays themselves and the shading of the bounces.
- **Development aids**: `SB4_PT_SHADER=<file>` traces with another build of pathtrace.spv,
  `SB4_PT_SHADER_B=<file>` makes a second tracing pipeline of one, and `SB4_PT_CYCLE` (with
  `SB4_TRACE_TIMER=1`) traces each frame in turn one of a list of ways (`0,b0,16384,0x2`: the
  `b` pipeline, a debug value, `x` paths a pixel) and gives each way's medians apart: two ways
  side by side tell a tenth of a millisecond apart, where the same build's time changed by a
  millisecond from one run to the next. `SB4_PT_DEBUG` has five more parts to leave out (8192
  the colour of a path's first surface, 16384 the camera's, 32768 the camera's shadow rays,
  65536 reflections, 131072 what is cut out in the camera's rays). `SB4_PT_PATHS` (1-4) makes
  each pixel's light from around the average of more paths (see below). Scripts and logs:
  `C:\dev\sb4-test\ptlook`.
- **What the time to spare buys** (asked of the user, not made a default): DLSS Quality in place
  of Performance keeps 60 game frames a second (card 11.1 ms a picture, 11.1 at the 90th; trace
  6.5 ms). Two paths a pixel (`SB4_PT_PATHS=2`) cost 2.0 ms (trace 3.78 to 5.78, side by side):
  without a denoiser the speckle of the light from around is clearly less (the difference of
  each pixel from its neighbours 11% less, texture detail included); under Ray Reconstruction a
  still picture is the same (0.03 of 255 darker on average, 0.5% of pixels over 4 apart, where two
  runs of one path are 0.05% apart). Left at one path.

### Seventh pass (15 December 2026, night): the look, the world maps, and what the user saw

Asked for: the card's time to spare spent on a richer picture, in path tracing only and on by
default; then, from the user's play of that build, the world maps' dark lighting, the textures that
looked wrong, frame interpolation going off, and path tracing coming on late.

- **Glows light what is seen, with shadows** (`glow_light`): the game's glows (see `GLOWS`) are
  taken for surfaces that give the light the console adds where it draws them. Each pixel the
  camera sees is lit by one point on one glow, with a shadow ray to it, picked from eight random
  ones (a glowing draw, one of its triangles, a point on it) by the light each would give with
  nothing in the way, and weighed to be right on average (resampled importance sampling). Before,
  the first bounce of each path added the glows it passed through: the same light on average, but
  found by chance, in specks the denoisers smoothed away, and shaded by nothing.
- **Colour at every bounce**: each surface a path meets tints the light it passes on a little
  (35% of its hue, as the first did alone before): a red wall reddens the floor by it.
- **The world maps' dark clouds**: the game's lights from afar go with the camera. They stand in eye
  space up and behind it (100000 units up and as far behind; in the galaxies too, at places like
  (65088, 100000, 76400)), so that what is seen is lit from where it is seen. Their shadow rays went
  on behind the camera, and on a world map, clouds all round it, never in the picture, shaded all
  that was seen: the part of the lights that reached the clouds was none (`SB4_PT_DEBUG=4`), and
  the map came out grey where the game draws it white. Shadow rays toward lights from afar now end
  at the camera's plane (`direct_light`; `SB4_PT_DEBUG=262144` leaves this out). The straight-edged
  dark shapes on the map's sea of clouds went with it: the outlines of its see-through cloud cards,
  shaded darker than what is behind them. What stays is the shadow of what is in the picture: a
  cloud near the camera darkens the sea of clouds below it.
- **The sky's seams** (Yoshi Star Galaxy's flyover, looking up): the same in the raster picture,
  with HD textures off too (`C:\dev\sb4-test\ptlook\ys-seam*.png`): how the game's sky model is drawn,
  not the light. The black bar is the flyover's own letterbox.
  Looked into on 16 December at 3141x1346 (21:9), in raster and with path tracing, HD textures on
  and off, Yoshi Star's flyover and Starship Mario's hub (walked round and under the ship), with the
  draws of a picture skipped or their textures unbound one by one (a development hook, not kept):
  the sky is two draws of one dome (Yoshi Star: 860 vertices in 540 triangles, a draw's 1620
  indices; the hub: draw 11 of the picture, 1548), both textures read in it (unit 0 clamped down,
  repeated across, unit 1 a projected layer: texture generation from the position through a
  matrix, `STQ`, whose `q` is 100000 minus the height, so below zero on all of the dome). Its
  faint straight-edged patches (3 to 4 levels of 255, seen with the contrast raised 4 times) follow
  the dome's own triangle edges and are gone when unit 1 is sampled without its mip levels, so
  they are the level of detail of that layer, which the game paints (see *Painted mip levels*)
  and which here changes from one flat facet of the dome to the next; they do not change with
  anisotropy 1 against 16, multisampling 1 against 4, or HD textures. The wedges of the dome
  also each have their own texture coordinates for unit 0 (the same place has others in the next
  wedge), which meet only where the texture's clamped edge is one colour. The line in the
  user's picture is the same step, where it is strongest: seen from the ground in Yoshi Star (from
  its start, the top right of a 3424x1346 picture) and in Cloudy Court, a straight line down the
  streaks of cloud, sharper and bluer on one side by up to 16 levels.
  **Mended** (16 December): a sky's layer made from the position picks its mip levels as if the dome
  were round (`as_if_round`, uber.wgsl). How the coordinate changes from pixel to pixel has a part
  that runs along the dome and a part that comes from its flat triangle slanting towards the eye or
  away; the first goes on across an edge and the second jumps there, and is taken away (it needs what
  the coordinate is at the eye, which the vertex shader gives: `Varyings::at_eye`). Only for draws
  with painted mip levels and the eye at their middle. The four skies looked at change nowhere else
  (0 to 0.14 of 255 on average, with the clouds' levels).
- **Frame interpolation goes off with path tracing**: by design (`window.rs`, `Pace::keep_up`):
  frames between take three pictures a game frame, so they need a picture in under 4.7 ms at 60;
  at the user's settings one takes 6.1 ms (the log: "drawing falls behind the game (6.1 ms a
  picture)"), Ray Reconstruction 2.35 of it. DLSS frame generation (*Frame generation*: DLSS,
  with the DLSS upscaler) makes the frames between from two traced ones and was checked with Ray
  Reconstruction on 15 December (6,288 shown for 3,144 drawn).
- **Path tracing comes on late on the first start of a build**: the driver compiles the tracer's
  pipeline once and keeps it (by the program's name): 8.83 s for `cs_trace` alone, the five others
  under a second; the next start takes 0.00 s. The six are now made each in a thread of its own
  (one call made them one after another): 9.71 s to 8.85 s on a cold cache.
- **The yellow box under Yoshi's aiming arrow** (the user's screenshot: Yoshi Star Galaxy, a
  Spiny in Yoshi's mouth, the game's aiming tip on screen): the game draws the line on the ground
  under the arrow as it draws its shadows, a box's faces adding to and taking from the
  framebuffer's alpha so that it is left only where the box meets the ground, then the arrow's
  colour added by that alpha. The pass taking from the alpha is a `shadow_volume`, so it was hidden
  with the shadows, and the colour was added over the whole box. Volumes are now the game's
  shadows only once the first draw after them blended by that alpha into its colour is the
  darkening (`game_shadows`; what is blended by it into alpha alone, as Island Fleet's shadows do
  between their volumes, does not decide); the others are drawn as they are, and the line is back.
  Found by reaching the lesson in a scripted run (scenario 2, `--place` by the egg, a spin, A, the
  stick round the wall, `--point` at the Spiny and B twice; `C:\dev\sb4-test\ptlook\ysrun.sh`).
  The arrow, a solid model, now also casts a traced shadow, as everything in the scene does.
  Checked on the same frames: under the arrow the ground is as raster has it (yellowness 25.3
  against raster's 24.4 and 28.6 before); the route and six levels as before (0.13 to 0.60 apart on
  average, no 64-pixel block more than 3.4 darker but Kachikochi Lava's pulsing sky). A first try,
  ending a run at any other draw blended by that alpha, drew a Luma's round shadow in Island Fleet
  as the game does (a block 20 darker): its shadows multiply that alpha by itself between their
  volumes, in alpha alone.
- **Measured** (the user's settings; before is play7's tracer, `spv\r11.spv`): the look changes cost
  0.51 ms of the trace on the route (3.79 to 4.30, side by side) and 0.27 in Kachikochi Lava; the
  route stays at 60 game frames a second, the card 7.52 ms a picture (7.58 at the 90th). The same
  frames of the route and six levels (`C:\dev\sb4-test\ptlook\look-pictures`): World 1's map went from
  110 to 144 of 255 on average (raster 150; 40 apart from it before, 6 after); Island Fleet 0.4
  brighter; the route, Kachikochi Lava, the haunted labyrinth, the waterfall and Yoshi Star Galaxy's
  start are what they were (0.15 to 0.75 apart on average, as two runs of one build are).

### Eighth pass (16 December 2026): path tracing on an AMD card, and what its player saw

A player on a Radeon RX 7900 XT (3424x1346, FSR Quality, so 2283x898 drawn, four bounces, HDR10):
ledges and characters grainy, shadows that come in late, edges with a second outline beside them.

- **The trace in two, and a new denoiser** (*Path tracing*, "Two kinds of light"). The old denoiser
  told a surface by its distance from the camera, 1% of it a pixel: a ledge or a floor at a slant
  found nothing like itself round it and stayed as traced; shadows were gathered with the light
  from around, over 32 pictures. The card's times, the same view of Starship Mario, medians:

| | Structures | Trace | Denoiser | Picture | Game fps |
|---|---|---|---|---|---|
| Before | 0.24 ms | 11.5 ms | 2.1 ms | some 16 ms | 50 to 57 |
| After | 0.24 ms | 3.0 + 2.0 ms | 1.0 ms | 8.0 ms | 60 |

  (Structures built to be fast to trace took 0.76 ms more to make and gave back 0.44.) The driver's first compile of the tracer:
  37 s before, 18 after (a busy PC; the parts side by side).
- **Pictures between two traced ones are not traced** (`Upscale::plan`, `Renderer::traces_some`,
  `light_before`): with an upscaler that makes one picture in several, only its own are traced, the
  first shown of each game frame; the others are lit by that light, taken where each surface was
  then (the motion vectors), and moved on from it as ever. Their count is held to the screen's
  refresh rate. Nor is a picture traced that is drawn for the game's copies alone: each had started
  the light's history over. Not with DLSS Ray Reconstruction, which is as it was.
- **The main lights stay the same** (`far_lights`, `main_lights`): the lights that light what the
  game does not were those of the largest lit surface in sight, whichever that was.
- **The upscalers had no depth** (`Renderer::scene_depth`, `fills_depth`): before its interface's
  models and the pointer, the game writes one depth over the whole picture, and the upscaler, run
  where the picture is shown, was given that: the same everywhere. So FSR could not tell what had
  been hidden, and left the outlines of whatever moved behind it, four or five deep, and cut its
  edges into steps (XeSS, which goes by the colours more, showed little of it); DLSS and frame
  generation were given the same. The scene's depth is copied before that draw now (0.03 ms), and
  all of them go by it: the trails are gone with FSR as it comes.
- **The pictures between two upscaled ones** (`moved.wgsl`) had such outlines too: what was hidden
  in the last is told by its depth now, kept for that (`Upscale::keep_depth`): another thing was
  there where the two depths are further apart than the surface's slant explains, over nine pixels
  here and a pixel wider there, and, where this pixel stands still, what was there has moved off.
  Colours are held within those of nine pixels, not four, which had cut the upscaler's smooth
  edges back into steps.
- **All 52 galaxies looked at** (contact sheets, path traced beside raster, in motion), and what
  came of it: the light from around is at least 0.4 of a surface's light in the open and half of
  its own colour (shade came out black, or blue on wood), and up to 0.75 where the game's lights
  reach next to nothing of what is seen (`openness`, counted as it is traced, followed slowly: the
  game lights its caves as if they had no roof); lava and embers, told by their colour
  (`glows_by_color`: next to no blue), are not shaded and light what is near them; what is seen
  through shades a third of what its alpha says and nothing further off than 600 units (thin water
  made a dungeon's floor black), and smoke is shaded half as much as a solid; ropes and ribbons the
  game draws as it goes do not shade themselves (`NOT_BY_ITSELF`: Honeybloom's vine is drawn inside
  out and was black); undersides that lie flat over a surface, culled from above, are passed
  (`is_lid`).
- **A pipeline waited for a minute**: the threads that make pipelines run a step below everything
  else; on a PC busy with other work the drawing thread waited for one of them 62 and 118 seconds.
  They take their turn with it while it waits (`Pool::hurry`).

**What stands just outside the picture.** The game leaves out what its camera does not see (a
sphere round each thing against six planes, at one of eight distances: `80231210`), and what is left
out is not in the traced scene either, so a shadow came and went at the picture's edge with the thing
that cast it. With path tracing on, `hook 80231210 cull_frustum` moves the six planes out by 2000
units (Mario is about 170 tall): nearer than that, a thing is drawn, and moves, though only its shadow
is seen. It changes with the setting while the game runs. `SB4_CULL_MARGIN` sets another distance, 0
the console's.

**Under a roof.** Slimy Spring's cave had a floor as dark as the shade all over: its roof, thousands
of units up, stood between it and the main light, which the game shines as if there were none. One
pixel in 64 now sends a ray to all sides of the main light; where next to none of them see the sky
(`Openness::roofed`), what shades from that light shades the less the further off it is, and not at
all from 1400 units on (`ROOF`): what stands in a cave has its shadow, and the roof none. The crust
on lava (a dark red with no green or blue, `glows_by_color`) is not shaded either, as its bright
cracks were not: Melty Monster's planets had a black patch under each other.

**What the game shows only near the player.** Haunty Halls draws its whole path first, then volumes
into the framebuffer's alpha (as its shadows' are drawn), copies and blurs that alpha, and cuts away all
of the path the volumes do not hold (`cuts_by_alpha`: over the whole picture, blended by the copy,
depth written whatever is there), then draws the rest of the scene. With path tracing on, the volumes
were taken for shadows and left out, as the next darkening by alpha was a shadow's, and the whole path
was seen. They are drawn now; what is cut is lit where it is seen and is met by no other ray
(`trace::CUT_OFF`), so that the part that is not there casts no shadow.
With no volume before the cut nothing of it is seen, and it is not in the traced scene at all: Sweet
Mystery's hidden floor (a Bulb Berry's glow shows it) lies just over its tables, and laid the shadows of
its panels on them as thin streaks.

**Shade, when much of what is seen lies in it.** The shade's least light goes from `LEAST_AROUND` to
`LEAST_AROUND_INSIDE` as the part of the picture the game's lights reach goes from three quarters to a
fifth (`openness.open`; it was from a half to a tenth), and out of doors up to half of the main light
comes round what stands far off (from 1000 to 4000 units, `ROUND_FAR`): the main light's ray finds the
nearest thing in its way and not any, which took no more time that could be measured. Chaos Gravity's
rooms and Flower Highland's cliffs were the darkest against the game's own picture.

**What it comes to** (RX 7900 XT, the player's settings: 3424x1346 in a window, FSR Quality, path
tracing with four bounces, HDR10, a 175 Hz screen; nothing else on the card; two runs each in the hub,
one in Yoshi Star): main 6750e67 showed 60.0 pictures a second, 8.55 ms of the card each, as pictures
between the game's own were off. This shows 175.1, the screen's rate, the game at 60: a traced picture
takes about 7.9 ms (the 90th of a hundred), one made between them 1.0, and from one picture shown to
the next it is 5.7 ms in the middle and 7.1 at the 99th. With FSR's frame generation on, each picture is
traced and the screen gets 120 a second, so it is better left off on such a card. What is left in a
traced picture is mostly rays: 3.0 ms for the light that comes straight and 2.0 for the light from
around, at 2283x898.

**Flicker, measured (16 December, evening).** `SB4_DUMP_SHOWN=1` with `--dump-frames` writes every picture the window
shows after the upscaler, in order, and `tools/flicker.py` counts the pixels that go above (or below) all the pixels
within two of them in the pictures before and after, one picture or one game frame (three pictures) away, by more than
14 of 255 in luma, not counting the HUD's corners; `--dump-blend 0.34` and `SB4_DUMP_STEPS=0.67,1.0` give three pictures a
game frame, the first made by the kit and traced, whatever the card's load. The hub and the 52 galaxies, 40 game
frames standing still and 40 walking forward, 1720x720, FSR Quality, path tracing with four bounces, against the plain
raster picture (no upscaler, no path tracing) drawn the same way: path tracing and FSR add next to nothing that the
raster picture does not have (the mean over the stages of the pixels flickering from game frame to game frame while
moving: 25.9 and 24.3 in ten thousandths), apart from the light of what is seen through: far layers (Dig Mine's nebula
and Cloudy Court's clouds: the far clouds' branch) and, standing still, the clouds under Puzzle Plank, whose planks'
shadows on them were a different stipple each picture (the light of a surface seen through is not denoised): 784 of
every 10000 cells of 64 pixels flickered where the raster picture had 91. `traced_light` in `uber.wgsl` now averages that
light over the 5 by 5 pixels round it that show the same surface: 94. XeSS, FSR and no upscaler come out alike
(Yoshi Star, Puzzle Plank, Dig Mine), as does no frames between (the last two); so does HDR10 in Yoshi Star. Fast turns (Abekobe,
Jungle Glider, Flower Highland) read high with or without path tracing: a pixel moves further than the measure
follows. Not measured: the water (another branch), 3424x1346 beyond the hub and Yoshi Star, DLSS.

### Ninth pass (16 December 2026): starting, restarting, and the Now playing screen

Asked for: the launcher's Now playing screen, which ran at a few frames a second, smooth; the game's
start, from Play to the title, and Restart Game, as fast as they can be, with nothing lost. The
machine was shared with other work (compiles, other helpers' games), so figures come from runs one
after the other on the card alone (`g.sh -x`), 2 to 6 of each, and the spread is said; the
processor was not alone, and a run beside a compile is two to three times slower. `[start]` and
`[closing]` lines in the game's log say when each step came, in milliseconds after the process was
created (the launcher writes its own, `[start] launcher:`, first).

- **Now playing** (`launcher/src/app.rs`, `drawing`): the cause was a deliberate throttle. While a
  game ran and the launcher's window was not the one in front, it drew four times a second, to
  leave the card to the game. But the window is often not covered (another monitor, or the part
  of the screen the game's window leaves), and there it showed the screen at four frames a second.
  Now the launcher asks Windows whether any of its window is seen (`window_in_view`: not
  minimised or on another desktop, and at one of 54 points over it the window on top is its own;
  four times a second at most) and draws smoothly where it is, as it always did in front.
  Beside a running game every frame it draws takes some of the card from the game: hub with path
  tracing, the game's GPU time a frame 14.8 ms alone (14.9, 14.6), 15.4 ms with the launcher at
  175 frames a second (+4.5%), 15.2 ms at 60 (+2.7%). So where a game runs, the frames come an
  even share of the refreshes apart that leaves 60 a second or more (`refreshes_per_frame`: a
  screen of 144 gets 72, 175 gets 87, 120 gets 60). The game's frame rate was 59.9 in all of
  them (that scene is held at 60 by the game's own frames, with 1.3 ms to spare), so the cost shows
  in the card's time, not in the rate there; in a scene that fills the card it is about that share.
  Measured through the launcher starting the game: beside its small window 60.0 frames a second,
  under its big window (covered) 4.3, and minimised only the clock is read. Frames are given their
  times from `DwmGetCompositionTimingInfo` and `request_repaint_after`, not by waiting in
  `DwmFlush`, which does not return while the desktop does not compose (a locked screen; the
  hidden test desktop) and held the launcher's whole window thread: it saw the game end seconds
  late. The launcher also wakes at once when the game ends (a thread waits on the process,
  `wake_when_ended`), where it looked every quarter second behind the game. (The frame rates of
  this bullet were counted with a line per drawn frame in the launcher and a switch back to the old
  behaviour, which were in the working copy only and are not in the repository: they cannot be
  repeated from it. What the repository has is the choice itself, `drawing`, `window_in_view` and
  `refreshes_per_frame`, with tests; the desktop's own composing, a real screen, was not tried
  with the launcher beside a game, only on the hidden desktop.)
- **The start, in order** (warm, FSR and path tracing as played, 3424x1346). Before: arguments
  40, settings 45, game program and boot files 50, console 70, HD pack listed (3,057 files) 80,
  upscaler kit 180, Vulkan device 370, swapchain 840 (its one call to the driver), `pipelines.bin`
  890, renderer 1150, **game code starts 1160**; its first frame at 1500, FSR's upscaler made on
  the drawing thread for it (0.3 s warm, 1.7 s when the driver has not seen the program), **first
  picture 1300 to 3300**; then the game's black screens and loading, 70 frames of real time,
  **the title at 2700 to 4800**. The game's start was the longest wait there is, and it waited
  for nothing but the clock.
- **What was changed.** The game starts as soon as the window's shape is known (`Start`,
  `sb4_render::EarlyStart`, 90 ms), in the middle of the renderer's making; its frames are kept in
  order until the renderer is there (`Late`, passed on by a thread of its own, since a frame may
  wait for the renderer's answer). Its black screens and loading (frames with fewer than 10
  draws; there are 2 to 4) run at 8 times its speed (`sb4_render::boot_fast`, the fast-forward's
  clock; there is no sound to speed); from the first frame that draws something it is at its own
  speed, and the title waits (the clock held) for the renderer, so that nothing a player is to see
  is skipped. A run that must come the same each time (scripted, `--stage`, dumped, traced) starts
  at its own speed. At 8 times the speed the game's start takes more frames (the first title
  frame is 170, not 71: what it waits for, like loading, takes the same real time). FSR's upscaler
  is made on a thread of its own from the device on (`Upscale::warming`, for the sizes the first
  picture has, checked when it is used). The launcher counts the game's files on a thread
  (`State::check`; at Play it waits for it, with 8 threads: 140 to 600 ms before) and lists the
  sound devices on a thread beside its start (`State::list_devices`) and no longer before its
  first picture (0.3 s and more); the list is there before the Settings screen is opened. A
  scripted screenshot waits for the list, so that it shows the same each time.
- **Measured, warm, the game alone, same program, taking turns** (milliseconds after process
  creation): first picture 1639, 1313, 747 before; 1060, 576, 688 after; the title's first
  picture 3040, 2723, 1970 before; 1515, 790, 896 after. **Cold** (the program under a name the
  driver has not seen, no `pipelines.bin`; the first start of a build; 2 each): first picture
  6976, 3943 before; 2583, 2511 after (FSR's 3.3 s of shaders made from nothing now beside the
  start); the title 16471, 5883 before; 5582, 5368 after: the title then waits for the pipelines
  the driver compiles, which the start does not shorten.
- **The title's first seconds ran at half the game's pace, and no longer do.** After the faster
  start the title's opening came at 27 to 29 game frames a second for about 1.5 seconds and took
  2.25 s to reach 60 (game frames after each 250 ms from the title's first picture, the window's
  frame log, alone on the card: 8, 15, 22, 30, 37, 46, 56, 69, 82, 97; at 60 a second it is 15 for
  each). It was not the compiling of pipelines, as first guessed. The cause: the window starts
  drawing towards a game frame as long after its time as nearly all of the latest 120 came
  (`Pace::start_time`, so that the picture moves evenly), and the 170 frames of the start, kept
  until the renderer was there (`Late`) and taken from it long after their time, were among those
  120: every frame after them was held 50 ms (the most there is) before it was drawn, a frame
  waiting for its turn holds the display's next field back (`frames_full`), and the game ran at
  half pace until the 120 had gone by. Now the frames that waited for the renderer have no time
  to be shown at (`Late::hand_over` takes it from them; they are drawn at once, as they were),
  and frames that come while the game runs at another speed than its own (the start's 8 times, or
  a held fast-forward, which did the same on letting go) are not counted (`Pace::start_time`).
  After: 16, 31, 46, 61, 75, 90, 105, 120, 135, 150 (3 runs, the first 4 steps equal in all, 15 to
  16 each step): 60 a second from the first moment, the title's first picture at 197 to 214 ms
  after the first picture.
- **Restart Game** (F2, Restart, Yes; exit code 64, the launcher starts the game again), the
  launcher running it, shutdown to the new first picture, quiet machine: 891, 1075, 923 ms before;
  741, 1145, 720, 783, 959, 1241 after: a median of the same size, since the first picture was
  not the slow part when warm; the title is (above). What moved: the game's own close, from the
  choice to the end of its work (compile threads stopped, `pipelines.bin` written, the card idle,
  the save), 65 ms (130 to 1,190 under load) to 13 ms; the launcher's work before it starts the
  game again, 55 to 85 ms to 25 to 40 (the files are not counted again); seeing the old game end,
  up to a quarter second late, to the process itself; the new game's first picture, 700 ms to
  600. The renderer's objects are not given back one by one at the end any more
  (`Renderer::settle_for_exit`; not where Streamline's DLSS has to be shut down in order, nor in
  a headset) and the process ends with `TerminateProcess` once the save is whole (`before_exit`
  runs beside the pipeline cache's writing): the work of giving the card's memory back goes to
  the system, which takes 95 ms of it in the title and 260 to 430 ms in the hub, where the old end
  took 197 ms in one run and 1,041 in another (2 each: the whole end is no quicker on the
  median, but it no longer grows with what is in the card). Nothing is lost: the save and
  `pipelines.bin` are written before the process ends, the settings by the menu as it closes.
- **The new game starts while the old one is taken apart.** The system's taking of the old
  process apart (the card's memory, the windows) takes 120 ms or more in the title and 120 ms to a
  second in the hub (median 270 there, from the save being whole to the process being gone), and
  the launcher used to wait for it. Now the game raises an event the launcher made
  (`sb4_settings::restart_event_name`, from the launcher's process id; the launcher's thread waits
  on it and the process) once everything is on disk: the save whole (`before_exit`), the pipeline
  cache written, the game held still so that it starts no save (`sb4_hw::hand_over_saves`), and the
  save's storage let go (`nand::release`: its `.in-use` file, which keeps two games out, would
  otherwise be held until the process is gone, and the next game would wait for it in steps of 250
  ms). The launcher then starts the game again at once, not counting the process that is leaving
  (`process_running_besides`); a launcher that does not look for the event sees the process end, as
  before. The window is hidden when the closing begins, so that it is gone from the screen at once.
  Measured in the hub (the F2 menu opened there by a script, path tracing, FSR, HDR; 10 each,
  taking turns, the machine shared with other work, so the tails are long), from the choice to
  the new game's first picture: median 1082 ms, mean 1183, range 823 to 2023 before; median
  878, mean 998, range 730 to 1711 after. The new game's process is created 281 ms after the choice
  (median) before and 89 ms after. In the title the gain is not to be seen (12 each: median 969
  before, 1096 after, created 176 and 80 ms after the choice): a close that takes 100 ms is the
  first part of a start that takes longer while it is going on, as the new process's own start-up
  and the old one's end share the processor and the driver. The cost of the first picture itself
  is the new game's start (below). The game's log of the game that ended is kept beside the new
  one as `game.previous.log` (the first of its `[closing]` lines, and the first `[start]` line of
  the new log, say when by the wall clock, so that the two can be put on one line of time).
- **Where the new game's 650 ms go** (warm, alone on the card; the `[start]` lines): arguments and
  settings 25, the game's files and the console 75, the window's shape known 75 (the game starts
  there), the Vulkan instance 280 (200 ms in the driver's first instance of the program), device 310,
  **the swapchain 590 (280 ms in `vkCreateSwapchainKHR`; the surface's questions before it take
  nothing)**, `pipelines.bin` 630, the rest of the renderer 650, the first picture 675 to 695.
  Tried and left: making an instance on a thread from the program's start and letting go of it (to
  have the driver loaded when the renderer's own is made): the second instance still took 55 ms and
  the first was ready as late as the renderer would have made its own (instance made 277 to 287 ms
  against 277 before), since the window's shape is known only 50 ms after the start. Making the
  renderer's own instance there and passing it on would save at most those 50 ms. The swapchain's
  call is one call to the driver, with nothing in the renderer's set-up after it that does not
  need it, but the 40 ms of reading `pipelines.bin`. The new gpu lines (`Vulkan instance made`,
  `surface asked what it offers`, `swapchain created by the driver`) are there for the next try.
- **The launcher's own start** (hidden desktop, warm): 100 ms of state, 160 for the game's look, 540
  for the window and Vulkan (eframe), 330 to 980 for the sound devices (gone from the way), the
  first update 1,100 ms after it begins; the first picture comes at the end of that. Not changed:
  the look is still read before the window opens, because the window's icon is made from it (a
  window opened with another icon and given this one later would flash the system's), and the
  swapchain (about 250 ms, one call to the driver) is still made before the rest of the window's
  setup, which holds nothing for it to be made beside.
- **`--game-arg <argument>`** gives the game one more argument when the launcher starts it, and the
  launcher's `--nand` is now the game's too (it was only the Game Files screen's).
- **Tests.** The updater's tests (`updates::`) wait up to 4,000 ticks of 10 ms or more for a git
  clone and a build script, and fail with "the update never finished" when the machine is loaded
  with other builds and games (two did, once, while the card was shared); nothing of the updater
  was changed here, and they passed in all of the full runs on a quieter machine (4 runs, 171 to
  172 tests). New: the drawing choice and pacing, `window_in_view`, the files count, the order of
  the frames kept for the renderer (and that they carry no time), the pace not counting
  fast-forwarded frames, the devices listed at the start, the event of a game that is leaving, the
  storage let go of.

### Tenth pass (17 December 2026): materials, lava, and the tracer's time

The user asked for the path traced picture to be lit by physically based materials, for every
object to be traced as it would look, and for it to be faster; and sent a picture of a lava
level with the platforms' shadows lying on the lava. What was built is under "Path tracing"
("Surfaces that give light of their own", "Materials") and "HD texture pack" ("Material
maps"). The time, on the RTX 5090 (driver 621.47), a 1920x1080 window, each level from its
start with Mario standing, the card's time by `SB4_TRACE_TIMER` (medians; the same build varies
by some hundredths from run to run, so each change was timed against the shader before it in
one run, `SB4_PT_SHADER_B` and `SB4_PT_CYCLE=0,b0`):

| Yoshi Star Galaxy, the game's denoiser | parts | direct | bounce | denoise | card a frame |
|---|---|---|---|---|---|
| before (main) | 0.34 | 0.68 | 0.37 | 0.38 | 2.07 ms |
| the first build with materials | 0.34 | 1.37 | 0.52 | 0.40 | 2.97 ms |
| now, materials off | 0.34 | 0.72 | 0.39 | 0.38 | 2.15 ms |
| now, materials on | 0.34 | 0.78 | 0.46 | 0.40 | 2.28 ms |

- *Half a millisecond was not the materials at all.* The pass that tells which draws give
  light of their own had a thread a draw look at 64 places one after another: the card waited
  for the slowest thread, 0.56 ms every picture in any level with a surface whose textures
  move, and the timers put it on `cs_direct`, the pass after it (found by leaving the pass out:
  `SB4_PT_GIVES=0`, direct 1.37 to 0.81). Now a thread a place, their sums added up with
  compare-and-exchange, and a second small pass: nothing to measure.
- *The lights of a draw are told once, by the renderer* (`told_lights`: which of its eight
  light from afar and which of those is the brightest, in the record's flags), not found for
  every ray from every light's words; and the second ray for what is seen through (water and
  ice that show a copy of the screen) is sent only where the scene has such a draw. Direct 0.87
  to 0.79, bounce 0.49 to 0.46; the airship 0.63 to 0.55 and 0.59 to 0.56.
- *Reflections only where a surface mirrors*: see "Materials". With Ray Reconstruction and
  four bounces (traced at 1280x720), bounce 0.95 to 0.87 in Yoshi Star Galaxy.
- *What it comes to.* The tracer is not faster than it was: what was won (the lights told
  once, the ray not sent) pays for what telling lava costs, so without the materials (then a
  switch; now `SB4_PT_MATERIALS=0`) a frame is as before (Yoshi Star Galaxy 2.07 to 2.15 ms of the card, the airship 1.88 to
  1.87), and the materials cost a tenth to a fifth on top: the maps read at every pixel, two
  more pictures written, the highlights, and a reflection ray wherever a surface mirrors. Yoshi
  Star Galaxy 2.07 to 2.28 ms a frame (direct 0.68 to 0.78, bounce 0.37 to 0.46), the airship
  1.88 to 2.14. With Ray Reconstruction (DLSS Quality, four bounces, traced at 1280x720): Yoshi
  Star Galaxy 2.53 to 2.74 ms (direct 0.44 to 0.51, bounce 0.68 to 0.81); the airship, where
  every pixel of the deck is a metal that mirrors, 2.42 to 2.87 (bounce 0.56 to 1.00).
- *Tried and left out*: sending a faint reflection's ray for some pixels only, by chance
  (the card works a tile's pixels together: no time saved); the place in the picture before
  taken from `cs_scene` instead of worked out at each hit (0.05 ms); no colour at the
  surfaces paths meet (0.2 ms of the bounce pass with four bounces, but it is the colour lava
  lights by).
- The six levels after it all, the game's denoiser, then Ray Reconstruction with two bounces
  (direct, bounce):
  Yoshi Star 0.78 0.46, 0.51 0.77; lava 1.00 0.24, 0.65 0.41; the airship 0.55 0.56, 0.38 0.95;
  Sky Station's fleet 0.71 0.50, 0.48 0.86; the dark maze 1.10 0.35, 0.63 0.60; the waterfall
  0.49 0.24, 0.33 0.40. The render thread 0.43 to 1.06 ms a frame, as before. Scripts, logs
  and pictures: the session's `pt-work` folder (`levels.sh`, `edits/variant.py`).

### Eleventh pass (17 December 2026): the tracer's memory, and pictures between the traced ones

The user asked next for a pass over the whole game: less memory of the card and of the
machine, and better frame rates and lows. Measured first, on the route (title, file select,
story intro, level; `bench.py` and `analyze.py` of the earlier passes), with the user's own
settings in a copy (4x MSAA, HD textures, frame interpolation, no upscaler, eight-bit colour)
and, since test windows are 1920x1080, the game drawn at 2160 lines inside one (internal
resolution 2160p: 3840 by 2160 shown of a render target of 3840 by 2502, three quarters of the
pixels of the user's 5120 by 2160). RTX 5090, driver 621.47.

- *Where the memory was.* Without path tracing the game held 1.3 GB of the card there (the
  render target with its four samples 0.4 GB, textures and HD copies the rest) and ran at
  some 700 pictures a second with lows near 300 and 215 (the slowest hundredth and
  thousandth): nothing in it was changed, and its pictures are the same to the bit. With
  path tracing and no upscaler it held 4.5 GB: the tracer kept 29 pictures of 16-bit
  floats as large as the render target whatever was used of them, and kept them when path
  tracing was turned off, until the game ended.
- *The rows nothing shows.* The console's picture is 528 lines and the game draws on 456 of
  them (`SB4_PT_LOG` now says the camera's viewport against the render target: 640 by 456,
  1920 by 1080 of 1920 by 1251). The tracer traced, denoised and kept all 528: a seventh of
  every pass and every picture for rows no one sees. Its pictures now have the rows the
  scene's camera draws on (`rows_of`), its passes go over those, and new pictures are
  emptied once, so that a row no pass writes says "no surface" to whatever looks there. (A
  scene whose cameras take turns on other rows has the pictures made whole from then on: made
  again for each, they were made every frame.)
- *Only what the way it is denoised uses* (`Targets`, `History`, `Tracer::guides`): the game's
  own denoiser's twelve pictures are made when it first runs (with DLSS Ray Reconstruction it
  runs only for pictures between two traced), the two for those pictures when one is first
  wanted, Ray Reconstruction's three guides when they are first written; a frame with nothing
  traced makes the guides alone, not the whole set to empty three of it. The light from
  around and the specular light, traced for one pixel in four, have pictures a quarter the
  size. The scene's buffers are made half as large again as what they hold, not two to four
  times.
- *Let go of when not in use* (`Tracer::release`): when path tracing is turned off (after the
  frames that still use them), and before the render target is made again at another size
  (not beside the new ones for some frames: twice 3 GiB at 5120 by 2160). The pipelines stay.
- *Pictures between two traced, with no upscaler.* Every picture shown was traced: at this
  size a picture took the card 11 ms, and the game's sixty frames were all that fitted. As
  with an upscaler, a picture between two traced is now drawn lit by the light of the last
  one traced, each surface taking it from where it was then (`lit_again`; the draws' words
  of the picture before are given to the raster pass for that alone, with no motion vectors
  written). One picture of each of the game's frames is traced; how many are shown is what
  the card has time for between two game frames (`shown_of_traced`, see "Played" below for
  the rule). Looked at in the airship level's opening, the camera sweeping: a picture lit again
  is 2.4 of 255 from the same picture traced at most, on average over it, in what metals
  reflect, which is from where the camera was (`SB4_PT_BETWEEN_DUMPS=2` dumps such pictures).

| the route's level, 2160 lines | pictures a second | lows (1%, 0.1%) | card a picture | card's memory | the game's own on it |
|---|---|---|---|---|---|
| no path tracing, before and after | 718, 717 | 295 211, 299 230 | 0.87 ms | 1,305 MB | 1,094 MB |
| path traced, before | 60 | 56, 50 | 11.3 ms | 4,492 MB | 3,794 MB |
| path traced, after (materials on) | 118 | 58, 55 | 10.5 ms traced, 1.2 lit again | 3,698 MB | 3,015 MB |
| path traced, DLAA and Ray Reconstruction, before | 165 | 129, 94 | 1.6 ms | 1,586 MB | 690 MB |
| the same, after (materials on) | 165 | 134, 95 | 1.6 ms | 1,621 MB | 678 MB |

  In the story's opening, path traced: 77 to 109 pictures a second. The process's own
  memory with path tracing, 5.5 to 4.8 GB committed (the card's is counted in it). At
  1920x1080 the pictures of the three levels looked at again (Yoshi Star, lava, the airship)
  are as before (the game's denoiser: 0.00 to 0.03 of 255; with Ray Reconstruction two runs of
  one build differ by 0.4, in grain), the card's
  time is 4.5% less (Yoshi Star Galaxy 2.29 to 2.19 ms a frame: direct 0.78 to 0.70, denoise
  0.40 to 0.37), and the tracer's share of the card's memory 828 to 664 MB (361 to 223 MB
  with Ray Reconstruction). The validation layer says nothing, traced and lit again.
- *Played* (the user, eight minutes at 5120 by 2160 on a screen of 165 pictures a second,
  their own settings, with the first rule for the pictures between): 129 pictures a second
  shown on average, lows of 56 and 42 (the slowest picture 174 ms, as the game started); all
  165 the screen shows in the lighter scenes; a traced picture 5 to 11 ms of the card, one
  lit again 0.7 to 1.3 ms for the most part; 4.7 GB of the card's memory (3.6 GB the game's own) and 5.9 GB
  committed. No fault in its log. And for 95 seconds of one scene, sixty pictures a second,
  where a traced picture took 10.9 ms and two pictures a game frame fitted. Two rules had
  decided it, each with margins of its own: the renderer counted the pictures that fit, and
  the window's `Pace::keep_up` left frames between by what it was told a picture costs and
  took them up again only where a traced picture and one lit again took less than 10.6 ms
  together. Some costly pictures as the scene began, and it never did. And
  each time fewer pictures were shown, three, then two, then one, the wait before one more
  was tried was twice as long, up to a minute, whether a try had failed or the scene had
  only become heavier.
  One rule now (`shown_that_fit`). One picture shown is the game's frame as it comes,
  traced, and nothing else drawn; of two or more, one is traced, the others are lit again,
  and the frame before is drawn once more, unshown, for its copies. One more is shown where
  they would take no more than 85% of the time between game frames by what a traced picture
  costs on average and no more than 92% by the costliest of the last seconds, once a dozen
  traced ones have been timed since the count changed; fewer where those shown take more
  than 90%. Fewer is followed by four seconds with no more; twice that, up to a minute, only
  where one more did not hold for twice the wait before it (half a minute at most). The
  window goes by the count (`Pace::traced_shown`): fewer than two, and the game's frames are
  shown as they come. A render target of another size, or path tracing set otherwise, starts
  the count from one with nothing known and no wait left over. No more are counted than the
  screen shows of a game frame (one at sixty a second: the game's frames as they come, with
  no frame drawn unshown beside them).
  On the route at 2160 lines, the build before against this one, the same hour: 115 to 129
  pictures a second over the whole of it (129 twice), the lows 56 and 50 to 58 and 55, the
  slowest picture 21 to 18.5 ms, the game at its sixty throughout; in its level 101 to 118
  (86 when first measured: by where the waits fell). With other margins (80, 88 and 86%;
  90, 97 and 95%: `SB4_PT_FITS=<a>,<b>,<c>`) 129 and 131: it does not hang on them. With
  DLAA and Ray Reconstruction (165; lows 130 and 91) and with no path tracing (666 against
  664 in the level) nothing changed, run one after the other, and the validation layer says
  nothing in either way of denoising. Two more readings of the code (three readers each)
  found, and these are mended: new guide pictures emptied twice with
  no order between the two, a wait left over after a resize, the window's own rule starting
  from where the count had left it.
- *Left*: what the mapping of the code turned up and was not done, by what it would give:
  the arrivals of compiled pipelines and of HD copies each drop the kept scene of the game
  frame being drawn (taking them at a game frame's start would not); one very large copy
  (a pack's 4096 by 4096 picture, uncompressed) goes into the card in one frame; garbage and
  emptied memory blocks are freed all at once; the largest buffers are made on the drawing
  thread. None showed in these runs' lows (the slowest pictures here are those in which a
  game frame arrives). Of the pictures between: the count goes by one traced picture a game
  frame, and where a traced one costs little and the screen shows many of a game frame the
  plan traces a second; what one lit again costs is a guess (13% of a traced one) until some
  are drawn, and wears off to it over some seconds while one picture a game frame is shown;
  and the heaviest scene played (10.9 ms traced, 1.2 to 1.6 ms lit again, of 16.7 ms) is at
  the edge of two pictures a game frame, so it may go between one and two there.

(Two lines of work numbered their passes alike. The two above were made in the local build; the
passes below, numbered tenth and eleventh too, were made at the same time on the
`faceship-performance` branch and brought in on 18 December 2026. Where both changed the same
code, each keeps what it was for: see *The two lines of work together* at their end.)

### Tenth pass (17 December 2026, evening): swimming

A player (RX 7900 XT, 3424x1346, FSR Quality, four bounces, HDR10, HD textures, a 175 Hz screen) saw the
frame rate "drop to very poor" in water. Measured with the card to itself (`tools/excl.sh`), by the game's
frame log and `SB4_TRACE_TIMER`, in Cosmic Cove's pool under water (`--stage StarCreekGalaxy:1@f1400
--stick 0,1@f2900 --hold Z:400@f3300`), before (the build installed on 16 December) and after, two runs each:

| | Before | After |
|---|---|---|
| Card, a picture traced (frame log) | 17.0 ms | 10.0 to 10.4 ms |
| Light of each pixel (`direct`), and the layer seen through | 11.7 ms | 4.0 ms and 1.0 |
| Game frames a second | 57.3, 57.7 | 59.9, 60.0 |
| Pictures shown a second | 61 (nothing between the game's frames) | 137 to 158 (2.5 to 2.7 a game frame) |

Where it went, found by leaving parts out (`SB4_PT_CYCLE` with `SB4_PT_DEBUG`, in one run, side by side):
the layer seen through (the sea's sheets, foam, spray) was 4.5 to 5 ms. It was two rays a pixel that
list every sheet along them, in the pass that finds each pixel's first surface, where the few threads
of a group that needed it held up the others (one pixel in four traced, the rest idle, cost as much as
all of them). Without the alpha tests (the samples of the HD textures) it was 1 ms less, with the water's
own sheets put in a mask of their own, and out of every other ray, nothing less. And a shadow ray listed
every surface seen through along its whole length (a sea level has 1,000 to 1,500 draws of them): 2.4 ms
of the light in the pool.

- **`cs_layer`** (pathtrace.wgsl, trace.rs): the layer is traced in a pass of its own, for every second
  pixel each way (`LAYER_STEP`), at the distance `cs_direct` left in `Met::t`. One walk finds what is
  seen through and the copy of the screen before it: the nearest surface again and again from just past
  it (`RAY_FLAG_FORCE_OPAQUE`), its alpha tested only until one counts, in place of two queries that list
  them all. The raster pass (`traced_light`, uber.wgsl) gathers it for each pixel from the traced ones
  round it, with weights spread (`exp(-0.35 d^2)`, over 4 by 4) so that their sum is the same wherever the
  pixel stands between them, and the reflection between the four nearest. 0.2 to 1.0 ms in the places
  below, the more the more water is in view. The same frames, before and after, at full size, in the
  pool, Starshine Beach's sea, Fluffy Bluff and Underground Dungeon: two runs of one build differ more
  (0.2 to 1.4 of 255 on average) than the two builds do (0.15 to 0.5); looked at side by side (water,
  foam, glints, shadows on water, reflections), nothing is worse.
- **Shadow rays** list what is seen through only as far as it shades (`OPEN_DISTANCE`), in a query of
  its own (`light_between`); the solids and cut-outs along the whole ray as before. The same picture, as
  it shades nothing past there: the light of each pixel in the pool, 5.3 to 3.8 ms.
- **`Pace::keep_up`** (window/mod.rs) and `Renderer::between_share`. It goes by the card's time for one
  traced picture and two between, as a share of the time between game frames: given up above 0.85 for
  three. What a picture between costs, while none is made, went back to a fifth of a traced one; here it
  is 0.12 (1.3 ms of 10.3; 1.0 of 7.9 in Starship Mario), so coming back needed a traced picture of 9.5 ms
  or less, and in the pool, where three pictures take 77% of the time, never came. It goes back to the
  least share it has been lately now, with a seventh over. And going over 0.85 was acted on after 10
  game frames: diving in, the figure crossed it and back four times in a few seconds (175 shown a second,
  60, 175, 60). Now after 10 only where the three take the whole time (1.0), after 120 where they take less.
- **Not reached.** In the pool 2.5 to 2.7 pictures a game frame are shown, not 2.92, and the gaps are
  uneven (p99 15.7 ms against a median of 5.4; the game 59.0 to 59.9). The card has the time (10 ms and
  two of 1.3 of 16.7), but its 10 ms for a picture traced is longer than a screen refresh (5.7 ms) and
  the pictures come from one queue, so a gap of that length stands between two shown each game frame; and
  the drawing thread takes 3.4 to 5.6 ms for a traced picture and 2.4 to 3.8 for each between (1,600
  draws, 1,100 of them seen through, each its own), against 1.3 of the card's. Cutting either further
  needs the trace on a queue of its own, beside the pictures between (async compute), or less CPU time
  for the draws; neither was tried.

Other places, card to itself, one run each, before to after (pictures shown a second; the card's time for
a picture traced; p99 of the gaps): Starshine Beach's sea, 174.6 to 175.0; 10.4 to 7.7 ms; 9.9 to 7.6 ms.
Fluffy Bluff, 173.4 to 175.0; 9.1 to 8.7 ms; 10.9 to 9.1. Underground Dungeon, 60.0 to 174.9; 12.5 to 10.7 ms (`direct` 6.3
to 3.5 and the layer 0.7); p99 10.9 ms. `KoopaJrLv2Galaxy:1`, 175 both; 6.3 to 5.7 ms. Honeybloom, 175 both; 8.4 to 7.4 ms.
With `hd_textures` off the pool is the same (10.2 to 10.4 ms): the HD textures are not what costs. With the dev
overlay on, 148 pictures a second and the game at 59.6.

### Eleventh pass (18 December 2026): the card's time for a traced picture

Where the card's 11 ms for a picture traced went in the levels that sat at 60 pictures a second
(Big Tree, Fleet Glide, Toy Time's room, Wild Glide, Ancient Excavation) and what was done. Measured
as before (card to itself, 3424x1346, FSR Quality, four bounces, HDR10, HD textures, `tools/excl.sh`),
`SB4_TRACE_TIMER` for the parts, the frame log for the rest, one stage twice before and twice after in
turns (before: the build of the tenth pass's merge, b06006d).

| Stage | Card, a picture traced (frame log) | Pictures shown a second |
|---|---|---|
| Big Tree (`BigTree2Galaxy:1`) | 11.2 and 11.1 to 10.4 and 10.2 ms | 105 and 69 to 174.5 and 174.5 |
| Fleet Glide | 11.3 and 11.7 to 10.8 and 10.8 | 67 and 120 to 174.7 and 174.5 |
| Toy Time's room | 10.6 to 10.1 | 123 to 174.7 |
| Cosmic Cove's pool, under water | 9.9 and 10.5 to 9.4 and 9.4 | 132 and 153 to 158 and 165 (p99 gap 14 to 15 ms, both) |

Per part in Big Tree (medians, ms): the light of each pixel (`direct`) 5.3 to 4.4, the light from around
(`bounce`) 2.7 to 2.1; the denoiser 1.25 (its passes, new in the timer's lines: temporal 0.41, the
four filter steps 0.22, 0.17, 0.15, 0.12, the last 0.17); the structures 0.4; FSR 0.63 and the raster
pass about 0.9 are the rest of the picture. A picture between costs 1.26 ms (0.12 of a traced one) and
the game's own unshown picture 0.87.

What the time was. Left out in turn, side by side (`SB4_PT_CYCLE`), in Big Tree's worst view: the
shadow ray of what the pixel shows 2.4 ms of `direct`, the alpha tests of the camera's rays 1.25 (0.55
the texture stages, 0.65 listing the leaves), the see-through part of the shadow rays 0.4; in the light
from around the shadow rays 0.4, the colours of the surfaces paths meet 0.3 to 0.6, and, where there
are glows (the room), their light 1.25 and the shadow rays 1.4. Nothing in the rays was wasteful:
shadow rays that stop at the first thing met (and only look for the nearest where it is far off), a
split of the see-through query, structures made to be fast to trace (+0.7 ms to make, -0.34 to trace),
a wave size told to the driver (32 or 64: the same), the list of leaves held in named variables
(none of them faster).

What it was: the card's registers. `SB4_PT_STATS=<folder>` (AMD's `VK_AMD_shader_info`: new) says what
the driver made of each pipeline: `cs_direct`, `cs_bounce` and `cs_layer` took all 256 vector registers
a thread has and spilled 272, 672 and 320 bytes of them, and `cs_direct` was 21,300 instructions of
which 14,000 were three copies of the raster pass's texture stage code (`tev_combine`), each in a
place a ray meets a surface, with the private arrays it indexes (`regs`, `konst`, `ind`, `st`, `ddx`,
`ddy`) and the loops over what the console has that the game's draws never use. Leaving that code out
of the shader, even where it is not run (`colored` false in `cs_direct`), took `direct` from 5.8 to
3.6 ms in a test that gave every surface the alpha of its first texture: it is the code the processor
holds and the registers a thread has, not what runs, that cost. Not the shadows' rays, not the
structures.

- **`stages_lean`** (pathtrace.wgsl): the texture stages run for a ray, in a third of the code,
  with their own state in variables (the colour registers, the indirect lookups, the constants read
  from the draw's words when used), the texture coordinates made where a stage takes them
  (`coordinate`, `coordinate_step`; they were made for all eight each time) and the textures of a draw
  looked up in its record (`unit_tex_of`; two private arrays of eight before), and with no colour
  combiner where only the alpha is wanted (an alpha test: `candidate_stages`). It does what
  `tev_combine` does for the draws the game has, indirect texturing too, and not a stage that compares
  or the bump alpha: the draws of 50 levels were counted while they were traced (a development
  build, not kept): none has the bump alpha, some have a colour combiner that compares (which it does)
  and none an alpha combiner that does, as the checks below found no alpha it got wrong. `tev_combine` is left as it was, for the
  raster pass. Checked against it on every candidate a ray met (counters the shader added to, in a
  development build): over 10 levels, 5.0e9 alpha tests and 1.0e9 colours, the two differ in 3 of a
  million, at the edge of a texel (the texture coordinate's last bit: the tracer's kernels are compiled
  with fused multiply-adds and the raster pass's are not). The same frames before and after, at full
  size, in the stages above: two runs of the old build differ from each other by 0.0 to 0.3 of 255 on
  average, the two builds from each other by 0.0 to 0.6, and no more than 0.06% of the pixels by
  over 24 (Big Tree, Wild Glide, Fleet Glide, the room, the pool and Ancient Excavation looked at
  side by side).
- **Where a corner was in the picture before** (`cs_scene`, last of a corner's words in `made`:
  `Record::made_words` is 14 + 3 a coordinate now) is made once a corner, not by each ray from the
  corner's vertex (three vertices fetched and moved by the draw's matrices for each pixel).
- **The pipelines**: `cs_direct` is made twice where the card has Ray Reconstruction (NVIDIA's): the
  plain one, specialised without what that is given (the colour of what each pixel shows and its
  guides: `pt_plain`, a specialisation constant), and one that does it all. Not run: the second, on
  any card of this PC's. The layer's dispatch and the light from around's no longer wait for each other.
- **`SB4_PT_STATS`**, and the denoiser's passes in `SB4_TRACE_TIMER`'s line, are new development aids.
- **Pace.** With the traced picture at 10.2 to 10.8 ms, three pictures fit under `keep_up`'s line in
  Big Tree, Fleet Glide and the room (175 shown, the game at 59.9); they did not at 11.1 to 11.7. The line
  is 0.85 of the time between game frames for a traced picture and two between, a between taken for
  a fifth of a traced one while none is made (measured, 0.12). At a seventh the stages at 11 to 11.6
  ms would keep up too; not changed here.

Left: the light from around is 2 to 4 ms in the rooms (a path's ray, its surface's colours and its
shadow ray each bounce, 49,000 instructions in `cs_bounce`, a third of them for reflections, which
are rare: folding them into the path's loop would save that code); the denoiser, 1.25 ms in six passes
(its temporal pass alone 0.41); the pool, whose card time is 9.4 ms and whose gaps (p99 14 to 15 ms) are
a game frame's second and third pictures waiting behind a traced one that takes 9.4 of 16.7 ms and a
drawing thread that takes 3.4 to 5.6 ms of it: on three game frames in ten a picture or two are not
shown. Not measured: Wild Glide and Ancient Excavation (before and after) in turns (the card was held by others), the cold
start (every shader of the tracer is new: 12 s to compile on a cold driver cache, once), anything on
NVIDIA's or Intel's cards, and Linux.
### The two passes of 17 and 18 December, checked together

The build installed on 17 December (0bc8f31) against the two passes joined, the owner's settings (3424x1346, HDR10, FSR Quality, MSAA 4,
four bounces, the recipe 8 HD pack), the card to itself, Mario walking (the pool: swimming, then diving), 80 s a run, two runs each in
turns, pictures counted from game frame 3000:

| Place | Pictures a second, before / after | Game frames a second, before / after | Gap p99, ms, before / after | Traced picture, ms, before / after |
|---|---|---|---|---|
| Cosmic Cove's pool | 64, 63 / 173, 173 | 57.7, 57.6 / 59.9, 59.9 | 19.1 / 12.5 | 16.9 / 9.4 |
| Big Tree | 60, 60 / 174, 174 | 59.9 / 59.9 | 17.5 / 9.0 | 11.0 / 10.1 |
| Wild Glide | 60, 60 / 175, 175 | 59.9 / 59.9 | 17.5 / 13.4 | 11.8 / 11.2 |
| Ancient Excavation | 124, 125 / 175, 175 | 60.0 / 59.9 | 17.4 / 13.4 | 11.0 / 9.0 |
| Bowser's gravity fight | 60, 167 / 175, 175 | 59.9 / 59.9 | 17.8, 14.2 / 8.2 | 10.2 / 8.1 |
| Ghost Conveyor | 139, 148 / 174, 175 | 59.9 / 59.9 | 14.2 / 11.8 | 7.4 / 6.7 |
| The hub | 175 / 175 | 59.9 / 59.9 | 6.6 / 6.8 | 6.1 / 5.5 |
| Honeybloom | 175 / 175 | 59.9 / 59.9 | 6.9 / 7.1 | 7.2 / 6.5 |

No gap over 33 ms in any run. Left: where a traced picture takes 9 to 11 ms the pictures of a game frame are finished close together on
the card and the p99 gap is 12 to 13.5 ms against a median of 5.6 (see the eleventh passes: the trace on a queue of its own, or the
presents held apart).

### Eleventh pass (18 December 2026): the drawing thread's processor time

Ghost Conveyor Galaxy and Dig Mine Galaxy (about 2,500 draws a picture) showed 144 to 158 pictures a second at the player's settings
(3424x1346, FSR Quality, four bounces, HDR10, HD textures, uncapped) with the card half busy, the drawing thread taking 10 ms of each 16.7
between game frames. Measured with the card to itself (`tools/excl.sh`), by the frame log (`--frame-log`) and by sampling the thread
(below), before (`b06006d`, the first round's) and after, two runs each, alternating, pictures counted from game frame 3000 of a run of
70 s (the pool 64 s: `--stage StarCreekGalaxy:1@f1400 --stick 0,1@f2900 --hold Z:400@f3300`; the others walk Mario about from frame 2800).
Dig Mine had 1,650 draws a picture over those frames (its 2,500 come later in the walk).

**How it was found.** The Windows Performance Toolkit samples the process: `wpr -start` with a profile of `SampledProfile` and its stacks
alone (16 s of a level from game second 52 is 40 MB), `xperf -i trace.etl -symbols -o dump.txt -a dumper`, then the samples of the drawing
thread (the process's main thread) by function, by caller and, through DbgHelp from the instruction's address, by source line. A release
build has no names for its private functions (the samples fall to the public one before them: a third of the thread was `Renderer::new`
and `Pairing::new`); `cargo build --release --config 'profile.release.package.sb4-render.debug=1'` gives the renderer's, in a pdb beside
the exe that `_NT_SYMBOL_PATH` points `xperf` to. A clock read in each step of a draw costs 30 ns here and with nine to a draw was a fifth
of the thread: the timers went round the steps of a picture, the sampling inside them.

**Where it went.** The thread took 10.9 ms of each game frame (sampled: 10,441 samples in 16 s, 960 game frames; 4.7 ms a picture shown at
2.3 a game frame). By picture, the frame log's `cpu_us` (which counts waits for the card as well) was 4.8 to 5.3 ms for the one traced, 2.0
to 3.0 for each between and 1.5 to 2.4 for the game's frame drawn for its copies. Timers round the steps of a picture said: finding the
traced scene among the draws (`find_scene`: which are solid, seen through, glowing, mirrors or shadows; which lights light them) took 2.6,
1.4 and 0.7 ms of those, on each, though the last two are lit by the light of the first and need only the answer; and 40% of it was asking for
the blended words of a picture between one by one (`Pairing::word`: a binary search and a lookup each, thirty a draw). Then, with the
names in: textures looked up draw by draw (hashes of eight textures and a sampler each), 0.6 ms; the draws' own work 0.2 microseconds each, 1.7 ms of
three pictures; the Vulkan driver 2.4 ms (1.6 in the draws' calls, 0.5 recording the acceleration structures); the blended words written into
the card's memory (`Job::fill`) 1.0; copying the frame's vertices, indices and words into the slots 0.5.

- **The kinds of the draws are kept for the game frame** (`Renderer::traced_kept`, in `trace_scene`): a picture that is not traced and comes
  after one of its game frame takes how the draws are lit from it, by the frame's number and its commands' count, and finds nothing again
  (1.4 and 0.7 ms to nothing).
- **Blended words are worked out once each** (`Remembering` in front of `Between::word`, kept by place for the picture); and what finds the
  scene reads the frame's own words for whether a model is mirrored (twelve words) and where it is (six, now three unless it is at the eye),
  once for a model's blocks: a model does not turn inside out between two game frames.
- **A bone's turn is found once for the pair of frames** (`Pairing::turns`, `Job::turns`). A character's bone that turned by much between
  two game frames is turned part of the way about its axis in each picture between (`Turn`); the axis is found by an iteration over the
  matrix (twelve inverses of three by three), which was done again for each such bone in each picture between, for the motion words of
  the picture shown before, and for each word asked for alone. Filling the blended words (`blend_us` in the frame log) took 0.26 ms a
  picture in Big Tree and 0.17 in Jungle Glider, where Mario walks among creatures, against 0.10 and 0.085 on 17 December, which had no
  turns; with the turns found once, 0.13 and 0.09. A picture now asks for `Turn::at` alone. (The log's `cpu_us` is not that work: it
  includes the thread's waits for the card where the card is the limit. `blend_us` is the work.)
- **What a set of textures shows is kept** (`units_cache`) until a picture begins, a copy of the framebuffer is made (it changes what a
  texture is), or the upscaler's bias is not the one it was made with (the interface's draws leave it off). What finds the scene takes
  the slots of a set's views and samplers once, and looks for a draw among those that reflect by a binary search (a scan of a thousand
  in a sea level).
- **The same pictures.** With the HD textures off (the moment their copies come at is in the pictures otherwise: FSR's pictures of Ghost
  Conveyor differed by 39% of samples between the old build and the new, not between two runs of the old) and path tracing off, frames
  3000, 3250 and 3500 of both levels are the same to the byte before and after, with FSR and without (9 of 9); with them on, 9 of 12 are, the three
  with FSR in Ghost Conveyor not. With path tracing on, the pictures traced differ by what two runs of the old build differ (2.1 to
  2.3% of samples by 0.03 of 255 on average); and 36 pictures shown at the real pace, those between among them, were looked at beside the old
  build's (surfaces lit, shadows, reflections): nothing differs.

| | Pictures a second | Game frames a second | Gap median, ms | Gap p99, ms | Traced, ms | Between, ms | For copies, ms |
|---|---|---|---|---|---|---|---|
| Ghost Conveyor, before | 145.0, 156.3 | 59.9, 59.9 | 5.7, 5.7 | 13.8, 13.9 | 4.8, 5.3 | 2.0, 2.0 | 2.1, 1.5 |
| Ghost Conveyor, after | 174.8, 173.9 | 59.9, 59.9 | 5.8, 5.8 | 11.7, 12.1 | 4.3, 3.9 | 1.6, 1.0 | 0.7, 0.7 |
| Dig Mine, before | 173.6, 166.5 | 59.9, 60.0 | 5.5, 5.7 | 10.7, 13.2 | 3.5, 3.7 | 2.3, 2.2 | 1.0, 1.1 |
| Dig Mine, after | 175.0, 175.0 | 60.0, 59.9 | 5.8, 5.6 | 9.7, 9.3 | 2.5, 2.7 | 1.0, 1.5 | 0.7, 0.7 |
| Cosmic Cove pool, before | 145.4, 140.6 | 59.1, 58.7 | 5.4, 5.7 | 15.8, 15.6 | 3.7, 3.3 | 2.5, 2.4 | 1.4, 1.4 |
| Cosmic Cove pool, after | 158.3, 162.1 | 59.8, 59.7 | 5.1, 5.1 | 15.4, 15.2 | 2.7, 2.4 | 1.2, 1.1 | 1.2, 0.8 |

(Medians of the frame log's `cpu_us`, in ms, for the picture traced, a picture between and the one drawn for its copies; each pair of
figures is its two runs.) Sampled the same way after (Ghost Conveyor): 9.0 ms a game frame and 3.1 ms a picture shown, at 2.9 pictures a
game frame instead of 2.3. Finding the scene, summed over a game frame's pictures (timers): 4.9 ms before, 2.0 after.

The card has room: of the 16.7 ms between game frames it takes 9.6 in Ghost Conveyor (7.2 ms for a picture traced, 1.3 for each between,
0.7 for the one for copies), 8.7 in Dig Mine and 13.0 in the pool (10.7, 1.3, 0.85). The drawing thread's time for a game frame by the frame
log was 7.4 to 9.3 ms before and is 4.7 to 7.7 now: under the card's time in each.

**What it did not reach.** Even gaps. The shown pictures' times in the frame log are when the drawing thread finished each, and the p99 of
their gaps is 11.7 and 12.1 ms against a median of 5.8 in Ghost Conveyor (before 13.8, 13.9) and 9.3 and 9.7 against 5.7 in Dig Mine.
That is the thread's view; the screen shows each when the card finishes it, and one queue does them in the order they were recorded: the
traced picture takes it 7.2 ms and the one or two between that follow it (1.3 ms each) are done just behind it, so a game frame's three come
within 2 to 3 ms of each other, then about 14 ms of none (a model of the queue from the frame log's card times, picture by picture: the
gaps between pictures finished, p10 1.1 to 1.3 ms, p50 1.8 to 5.1, p90 13 to 16, p99 16 to 21, before and after alike; this was
not measured on the screen). Recording faster does not change it. A third frame in flight (`FRAMES_IN_FLIGHT` 3) took the wait for a place
out of the thread (the picture for the copies waited 3 to 5 ms for the traced one to leave its slot) and changed neither the pictures a
second (173.7 twice, against 174.9 and 173.8, the same but for the last commit) nor the gaps (p99 11.9 against 12.7 and 13.4), for a picture more of delay: it is not made.
Even gaps need the card's finish of the pictures after the first spaced out (their presents held to a refresh after the one before's
finish, as `half_rate_hold` does at half rate; the thread, which now uses 4.7 to 7.7 of 16.7 ms, can wait, or hand its presents to the loop's
wake-ups) or the trace on a queue of its own beside the pictures between. Neither is done. Not changed either: the driver's 2.4 ms (a
fifth of a microsecond a draw; 160 bytes of push constants each) and the blended words' writing (1.0 ms).

### The two lines of work together (18 December 2026)

Where the local build's passes and the `faceship-performance` branch's changed the same code:

- **The layer seen through** (uber.wgsl, `traced_light`): the branch gathers each pixel's from
  the traced ones round it (written for a layer traced for one pixel in four; it is traced for
  every pixel here, see below); the local build lights a surface
  seen through that is not the nearest one as the nearest is where it is within 120 units of it,
  or half as the solid surface behind it. Both hold: the nearest one's light for a surface behind
  it is gathered from the same traced pixels, with that much more room in how far off it may be.
- **The tracer's pipelines** (trace.rs, `compile`): the scene's, the sky's, the tracer's three
  (`cs_direct`, `cs_bounce`, the branch's `cs_layer`), the denoiser's three and the local build's
  two that tell which surfaces give light (`cs_material`, `cs_material_end`), then the one made
  for Ray Reconstruction where the card has it, then a second shader's three. `SB4_TRACE_TIMER`
  names fourteen spans: corners, parts, scene, materials, sky, direct, layer, bounce, temporal,
  the filter's four steps and finish.
- **What each pixel met** is kept in 20 bytes (the branch's), in a buffer as large as the rows
  that are traced (the local build's).
- **`see_through_light`** (pathtrace.wgsl) finds the nearest surface seen through and the copy of
  the screen before it in one walk (the branch's `find_layer`); the local build's test that left
  the second ray out where a scene has no such copy is no longer needed there. (Every sheet that
  lies in one place is looked at in that walk now: see below.)
- **What a picture between costs** (`read_gpu_time`): with an upscaler, the branch's measured
  share of a traced one; with none, the local build's fixed share for a picture lit again, which
  wears off slowly. The most a traced one cost lately and the count of those timed are kept as
  before for the pictures of a game frame that fit.
- **`Pace::keep_up`** goes by the game's steady pace (`steady_period`, the local build's) and by
  the branch's two waits (10 game frames where three pictures take the whole time, 120 where
  they take most of it).

Where git joined the two without a word and the result was wrong (found by a reviewer, put right):
the local build's `material_at` and `texel_light` counted a corner's texture coordinates as
`(made_words - 11) / 3`, and the branch adds three words to every corner (where it was in the
picture before), so it is `(made_words - 14) / 3` there too; `material_at` read the draw's texture
slots from the arrays the branch took out (`unit_tex_of`, `unit_smp_of` now); and the timer's sum of
the denoiser's spans started one span early.

What five Sonnet reviewers found in the branch itself, each finding checked by a second:

- **Put right here**: *Build Now*, pressed while a game runs, started a build that the new pause
  stopped again a moment later (`despite_game`: a build the player has go on beside a game is not
  stopped for that game); a paused build went on by itself even while an update was making the
  pack (it waits for that now); the file of pipelines, which holds the tracer's since this
  branch, was told by the drawing's shader alone and kept the pipelines of every tracer shader
  there had been (`cache_shaders`).
- **Left as the branch has it**: `find_layer` walks at most 12 sheets along a pixel's ray where
  the code before could take some 64, which a sea seen at a low angle may exceed (Cosmic Cove's
  pool does not: with 64 its pictures were the same). A paused build can be given up only by
  closing the launcher, as a build waiting for the game could before.
- **Of what the branch's text says**: `tools/excl.sh`, which its measurements name, is not in
  the repository; the cold start's times were taken before the tracer's last shaders; that the
  HD pack builder's cut layers give the same values to the bit was seen on one card with one
  picture, and no test holds it; its measurements were made without the local build's
  materials, lava and memory work, on one Radeon RX 7900 XT.

What the pictures showed (Cosmic Cove's pool and Yoshi Star at 1920x1080, path traced with the
HD pack, the same inputs: the build before the merge beside the merged one), put right here:

- **Specks of light all over the water.** `find_layer` took the nearest sheet a query met and
  stepped past it. The game draws a pool's water as several sheets in one place (what shows a
  copy of the screen, the surface itself, its ripples), and the nearest to the query is any one
  of them: where that one was the copy, or failed its alpha test, the others were never looked
  at, the pixel got a sheet further back or none, and was lit as in the open. 4,036 pixels of
  three pictures of the pool were more than 24 of 255 from what they were before the merge.
  Every sheet as near as the one met is looked at now, in the order `before` has them: 58
  pixels, which is what two runs of one build differ by. (The 12 sheets were not it: 64 changed
  nothing.)
- **The layer is traced for every pixel** (superseded by the twenty-first pass: one pixel in four, and
  again where the traced ones round a pixel disagree; `LAYER_STEP` is 1 in uber.wgsl and trace.rs; the
  branch has 2). For one pixel in four, the rows between the traced ones found no traced pixel
  of a surface seen edge-on (the pool's far shore: a dashed line of light) nor round what stands
  in the water: 432 pixels against the 58, for 0.11 ms less of the 2.44 ms a picture takes the
  card. Given what a surface's slant puts between two rows, the gather took in the light of
  other sheets (807). The gather stays, three pixels by three round each, for the edges of
  shadows on such a surface. The picture comes first; the branch's rate is that one number.

With both, and the pack's materials: Yoshi Star's pictures are what they were (no pixel of five
pictures more than 24 off, at most 16 of two million more than 4), Cosmic Cove's within what
two runs differ by (13 to 82 pixels a picture). The card's time for a picture went from 2.63 to
2.56 ms in Cosmic Cove and from 2.21 to 2.19 ms in Yoshi Star (RTX 5090, no upscaler, the
median of the last third of a minute's run, the game held at 60 pictures a second: what the
branch gives at start-up, in the launcher and on other cards was not measured here).

### Twelfth pass (18 December 2026): the halo, the shifting light, materials and reflections

The user sent pictures of Shiverburn's lava level with a halo round things as the camera moved,
of the lava castle of Bowser's Gravity Gauntlet (star 1, `LavaBabble2D01Zone`) where the light
moved as Mario walked, and of Mario gone in a wall slide there; and asked for the materials to
be as accurate as they can be and for the traced light to be as impressive as a modern path
traced game's.

- **The halo.** The heat that shimmers over lava is a two-triangle sheet that shows a copy of
  the screen, stood across the view, and it was reflected as water is: the light coming back off
  it met star bits, Mario and the switch again, some way up the picture, and they slid over the
  ground as the camera moved. What is placed with no turn of its own against the eye is flagged
  `OVER_THE_VIEW` (`over_the_view` in renderer.rs) and reflects nothing (`reflection`,
  `find_layer`).
- **Lava's light.** `given_light` picks one point on the draws that give light of their own
  (lava, embers) a pixel, out of eight, by the light each would give, with a shadow ray to it:
  the stone by a sea of lava is lit by all of it, not in specks found by the paths by chance.
- **The shifting light.** The game slides its main light from one part's set to the next over
  ten frames as Mario crosses a part's border (the castle's eye-space light 0 went from about
  (140600, 35397, 129950) to (28369, 70000, 70000)); the shadows swung with it, by 2 to 6.5
  degrees a frame. The shadows' light is now held still (`hold_sun`, `Trace::sun_turn`): turned
  with the camera where the game's light keeps still in the world (told by which of the two,
  the light carried by the camera's turn or left where it was, is much the nearer to where it is
  now; the camera's turn is the one the largest still draws agree on, `agreed_turn`), kept where
  it goes with the camera, coming round to the game's own half of the way in two seconds and
  never more than 0.7 radians from it. Its brightness is the game's. Measured on the castle walk:
  the game's light turned 2 to 6.5 degrees a frame through each slide, the shadows' 0.00 to 0.16.
  Shiverburn, where the game's light never turned, is as before.
- **Mario gone in a wall slide.** Not reproduced: about 40 wall slides and kicks by the brick
  block of the picture, at 1920x1080 and with placements beside it, all showed Mario and his
  shadow. A draw placed by a matrix that is not a number is now left out of the scene the rays
  meet (its corners made NaN in `cs_scene`), as the raster leaves it out, and counted in the
  `SB4_PT_LOG` log, so that a pose gone wrong cannot hide the rest of the light.
- **Materials.** GGX's light reflected from facet to facet is given back (`many_bounces`, Kulla
  and Conty 2017, Turquin 2019: a rough metal a fifth to a half brighter, a stone a few
  hundredths); a stone's diffuse light keeps what it does not reflect at any roughness
  (`diffuse_keeps`), and what it reflects where it is too rough to mirror is found along the
  first path's first ray, weighed by the GGX lobe over that ray's chance (the sheen: no ray of its
  own); reflections are less in the material map's hollows (`hollows_keep`, Lagarde 2014); a
  mirror-smooth metal takes no diffuse light from lava or the game's glows, it reflects them;
  glass reflects a twenty-fifth head on (was 0.08). The game's water and ice keep 0.25, as the
  game makes a mirror of them (it draws the models turned over under them), which real water (a
  fiftieth) is not.
- **Reflections.** A reflection ray that meets lava shows its light, glows and all, and what it
  meets is lit by lava as what the camera sees is (`light_along`, two points of `given_light`):
  ice and polished things by lava show it.

Measured (RTX 5090, 1920x1080, DLSS-RR off): the lava level's traced picture 2.22 ms before the
materials and reflections and 2.31 after (median of 40 frames standing still); the pictures differ
by 0.9 of 255 on average, on the switch's top, the star bits and the gold ring, which reflect the
lava now. Not done: light of its own above white for displays that show no more (the user's HDR
is off; on an HDR display what is over white is shown, see `hdr_gain`); shadows of the game's
other lights from afar, as they go with the camera on most levels and their shadows would swing
as it turns, the shifting the user saw (the light from around them is traced, with what hides
it); a GGX lobe ray for rough surfaces.

Two reports checked, nothing changed:

- **The music fading in onto Starship Mario** is the game's own, not the launcher's (whose music is
  silent while the game runs) or the output's. Logged in `hle_sound_mix`: the ship's tune
  (sequence `0x01000073`) starts, is brought to nothing within a tenth of a second, held there
  for 0.85 s, then raised evenly over about a second, while its fade (`f1`), its own volume and
  its kind's stay as they were; the sea stream (`0x02000055`) plays at its level from the start.
  The mix routine works that volume out from the sound's moves, which the game sets.
- **165 to 44 pictures a second, the game slowed.** The log: "drawing falls behind the game (5.6
  ms a picture)". The drop to 60 is `Pace::keep_up`, and it is needed: at that same figure
  (3550x1498 with no upscaling, Cosmic Cove), the game went on at 59.8 to 59.9 frames a second
  once the frames between were left, the card taking 14.9 ms for each; with them kept (tried,
  and taken out again), it slowed to 56 to 58. Below 60 the traced picture alone takes more
  than the time between game frames: about 22 ms at 44, against 8.4 ms in Cosmic Cove at the
  user's settings. Not found where.

### Thirteenth pass (19 December 2026): the sky's stars, flicker, the slide, the jump shadow, a sweep

The user saw DLSS smear the stars of the skies, the traced light flicker again, and Mario vanish
for a moment when he skids round from a run (the stick pulled the other way) or slides off a
wall; asked for a sweep of the code and a performance pass; and, from a comment on how Infinity
Nikki shows its heroine's shadow, for something like it under path tracing.

- **The stars.** Ray Reconstruction is given the sky's own colours as its albedo (`sky_albedo.wgsl`,
  `sky_albedo.rs`, run before the upscaler where the sky is shown): with the black it was given
  before, it took the stars for noise and wiped them out as the camera turned. DLSS keeps what
  the picture before showed where `moved.wgsl` finds the picture changed (`kept_color`, the
  picture before at binding 7, `POINT_SHARE` 3, `CHANGED` 0.1): a star is a point the size of a
  pixel, and the history slid it into a streak. Counted on the same turn: stars left in the
  picture, DLSS about 230 → 272, Ray Reconstruction about 50 → 190.
- **The flicker.** Where the picture is traced and Ray Reconstruction denoises, it is told the
  scene went on as before (`again` at 1000 in `renderer.rs`), not that it started over every
  few frames: each new start threw its history away, and the light shimmered as it filled again.
  Three synchronisation hazards the validation layers found (`renderer.rs`, `trace.rs`,
  `upscale.rs`) are closed. Counted on the Flip-Swap platforms (pixels that changed by more than
  a little between two still frames, first and second half): DLSS 2009/2034 → 96/153, Ray
  Reconstruction 1760/1744 → 38/100, path tracing with the game's denoiser 2011/2036 → 56/126;
  in Yoshi Star, path tracing 101/174 → 23/107, Ray Reconstruction 241/287 → 63/137.
- **The slide.** A frame drawn between two of the game's (`interpolate.rs`) could carry a group
  of a character's parts through a turn right round (Mario skidding round, or turning to the wall
  he slides down) as one movement, its matrices blended through the middle, where the model is
  squashed flat: he vanished for a picture. A movement that turns further than a draw may turn and
  be blended (`MIN_TURN_COS`, about 37°) is no longer one such a group goes with: the parts are
  put in their new places (test `a_character_turned_right_round_is_not_squashed_flat`). Not seen
  again in play here; the scripted skids did not reproduce the moment exactly.
- **Mario's shadow in the air (path tracing).** As in Infinity Nikki: while Mario is in the air
  his traced shadow fades out over a few frames and the game's own drop shadow, which falls
  straight down and shows where he will land, fades in; on landing they swap back. The game side
  (`game/app/src/shadow_swap.rs`) marks Mario's model and the drop shadow's picture with BP
  register `0x6E` (`PLAYER_MARK`: 1 his model, 2 the shadow's picture, bits 2 up how far into
  the air he is, 0-63) and asks the game whether he is on the ground, once a frame (swimming counts
  as on it; a demo or VR full dive turns the swap off). The renderer gives his draws `trace::PLAYER`,
  lets the shadow's draws through (`Traced::Faded`, its alpha scaled by a pass of its own:
  `FADE_ALPHA`), and the tracer lets light past him by the same share (`player_fade`,
  `blocked_by_player` in `pathtrace.wgsl`). A switch on the Lighting page (Drop shadow when
  jumping, `path_tracing_jump_shadow`, on by default); `SB4_PT_JUMP_SHADOW=0` turns the game side
  off. Checked on the Yoshi Star with path tracing and with Ray Reconstruction: the swap takes
  about five frames each way.
- **The sweep.** Read by Sonnet agents, every finding checked by another before it was changed:
  - Renderer: a texture uploaded again while its HD copy loads no longer gets the old content's
    copy (each asking is numbered: `Loaded::ask`); a copy's clear of the colour or the alpha
    alone keeps the other (`clear.wgsl`, `ClearPass`: a plain clear writes all four); a
    borderless window moved to another monitor goes on following it; a settings menu the
    renderer cannot draw closes and lets go of the game; the VR room is written into the half of
    its memory not shown; a dead pairing thread is started again; the stall watch no longer
    blames an old stop on a new one; what the GPU setup, the tracer and the overlay made before a
    step that fails is let go of.
  - Elsewhere: the update lock is taken over by moving the stale one aside first; the menus' A
    and B callers and the title's "press A and B" are found in the European and Japanese versions
    too (`sb4_code::at`); the HD pack's intensity textures (stars, glows) are filtered plainly at
    every level; under pkexec each package that fails is named; SDL 3 is found on ARM Linux; a
    build's output that is not UTF-8 is shown, not cut off; empty files on the disc no longer hide
    the file that starts where they do; a guest's negative printf width is read as C has it; a
    mod searching for nothing is refused; the GPU counter is not read in the turn it opens; the
    launcher's pads open again when they could not at the start; its restart keeps the frame log
    and the state options; the Updates cursor stays on its line; a half-written save key reads as
    such; the Discord status is sent again to a Discord that restarted; the trash on Linux works
    across drives; snap turning in full dive counts the snap; SteamVR's manifest is looked for
    where SteamVR installs it on Linux; VR buttons held when the headset loses focus are let go.
  - A second review, of all of this pass's changes: the package report under pkexec is written
    in a new folder of the player's own (not a file in `/tmp` that root made and the player
    could not take away, under a name another could have taken first); a drive's own Trash notes
    where a file was from the drive's top, as the spec has file managers read it there; a GPU
    counter that cannot be opened again shows no reading rather than its last; and a darkening of
    the jump shadow is not faded again where the alpha it goes by was faded already
    (`faded_shadow`: the game's own write the alpha again between them, so it did not happen in
    Yoshi Star). Not changed: with Ray Reconstruction a game frame that takes more than 50 ms is
    traced twice (it is the pause after a stall, where the picture should not wait).
- **Performance.** Sonnet agents read the renderer, the tracer, the upscaler and the game's
  stream for work done more often than it need be, and others checked each proposal. Done: a
  draw's lights and how its textures are placed are worked out once a scene for each set of
  registers they are read from (`told_by`, `placing_by`, `far_by` in `find_scene`: a model's
  draws share them), with one look-up of `moving` a draw; the scene's record lists and the
  tracer's geometry lists are made as long as they will be from the start; the sizes the driver
  gives for the acceleration structures are kept while the scene's shape (each draw's corners and
  geometry flags, the build's flags) stays the same (`Sized` in `trace.rs`); the blend state's
  lists are on the stack; the eight largest records are found without sorting them all; a
  material is looked up before it is boxed; the first picture shown of a frame is found once;
  the streamed vertices' texture coordinates are looked over only for cut-out draws, the only
  ones that ask (`stream.rs`). Tried and taken out: not keeping the depth and colour of the
  upscaler's picture where its pictures came far apart. With path tracing they come far apart
  because the pictures between are made from them, and every picture went through the tracer and
  DLSS (the card's time 0.8 → 1.4 ms a picture). Measured on the Yoshi Star route (112 s, the
  sweep's build and this one in turns): raster 2978–3638 → 3034–3752 fps, ahead in each pair,
  1% low 396–462 → 398–485; path tracing with DLSS at the 165 cap as before within the runs'
  spread (card 788–830 → 772–842 µs, render thread 458–480 → 451–475 µs, 1% low 126–132 →
  127). Not done: skipping the passes that gather the light surfaces give where none gives any
  (10–20 µs), and keeping the tracer's descriptor writes from one frame to the next.

### Fourteenth pass (19 December 2026, night): the slowdown, the lava drops, VR's death wipe

The user's play log showed the game and path tracing slowing down after a while in Bowser's lava
level, with its fireballs flickering; in VR the death screen's black left the world in sight round
it; and "full dive" was to be called First person.

- **The slowdown.** Two things. DLSS chosen in the settings while the game ran takes effect at
  the next start: till then the picture was traced at the window's full size (5120×2160 here).
  The log now names the upscaler at the start (`[render] upscaler: …, the game drawn …x smaller
  than the window`). And the pacing of pictures between the game's frames ratcheted: each try of
  one more picture a frame that did not hold doubled the wait before the next, up to a minute,
  and only new settings undid it, so the longer a session ran, the longer each stretch at one
  picture a frame lasted. A new scene (a cut, a warp, another galaxy) starts the tries over
  (`pace_scene_anew`).
- **The lava drops.** The "fireballs" are the lava bubbles round the lava tower and the drops
  they throw when they burst: models mixed in by their alpha, writing no depth. They wrote no
  motion of their own, so in a picture made between two of Ray Reconstruction's (`moved.wgsl`)
  they were moved with the tower behind them, and held to the tower's colours drawn there now:
  faint green rings where they had been, gone in the next picture of Ray Reconstruction's. Now
  the pairing of draws (`interpolate.rs`) marks a draw that flies across the view on its own
  (`own`, `moves_alone`: its place is off by more than a hundredth of its distance from where
  the camera's movement, or its turn alone, would take it) in bit 1 of the motion word of the
  picture before; such a draw, mixed in or added by its alpha with no depth written, is a
  particle (`particle` in `renderer.rs`) and takes a motion pass of its own (mode 5 of
  `motion_out`) that marks the mask 1.0 where its alpha is 0.1 or more. The mask of the last
  picture of the upscaler's is kept (`kept_mask`, beside `kept_depth` and `kept_color`), and a
  moved picture takes what is drawn where either picture had a particle (`last_mask`, binding 8,
  `PARTICLE` 0.975). A first try marked what grows where it is too, and the plume of Yoshi
  Star's volcano flickered: only what flies is marked now. Checked: the rings are gone from the
  pictures between (the lava tower, f3125–3128); Yoshi Star's count of flicker is as before
  (cells moving 129/383 → 129/391, standing 58/88 → 55/93). Test
  `what_the_camera_takes_along_does_not_move_on_its_own_and_a_drop_of_lava_does`.
- **VR's death wipe and First person.** The game's wipe at a death (Bowser's face, one quad with
  it cut out and four that fill the rest) is found as a whole (`cover_draws`) and drawn over all
  the eye sees, not on the interface's panel with the world round it. In first person the panel
  goes with the head as it is now (eye words 26–29: the eye's offset in the head, and a flag),
  and a frame whose camera is not put at Mario's eyes (`not_dived`) tells the renderer no head
  turned it. The view's name in the menus and the launcher is First person; the settings file
  keeps `full_dive`.
- **macOS's window loop** (pull request 49, xvertile's): see *The window's loop* under *macOS*. Not built here (no macOS target on this machine): the GitHub job builds it.

### Fifteenth pass (20 December 2026): the airship's decks, a sweep of everything, the Mac's commits, RecompLauncher

Before 1.1.0 goes to `main`. The user's picture of Fearsome Fleet (`KoopaJrLv2Galaxy`) with path
tracing on showed a striped lift and the decks beside it as flat as the game draws them; asked
for besides: a sweep of all the source, a speed pass for the upscalers, Linux and macOS, a flicker
pass in motion, the Mac's twelve commits (`macos-test`) brought in and swept the same, and
FaceShip's file for RecompLauncher.

- **A level's own surfaces under path tracing.** At the lift (`--place -33850,500,0`) the traced
  picture was the game's own, pixel for pixel, but for Mario's drop shadow, which was gone. Three
  things. (1) The scene's lights there are a warm one from beside the camera and a brighter blue
  one from below it, the planet's glow; the brightest light from afar is the one that casts the
  shadows, and a glow from below casts none on a floor. What the game does not light now takes
  its shadows from the brightest light that is no such glow (`told_lights` tells it in four more
  bits, `OVER_SHIFT`; draws the game lights keep the glow, as the hull's highlights need).
  (2) Such a surface's light was shared out as the game's lights fall on it: a low light on a
  floor is next to none of its light, so its shadow took a fifth at most, and a face turned from
  the light was lit in full. The main light's part is now at least `KEY_LEAST` 0.35 (as far as
  `least_around` leaves room), all of which a shadow takes, and the surface's own turn from the
  light takes a little over half of it (`TURNED_KEEPS` 0.45), from a cosine of 0.2 down to -0.5:
  a first try with all of it over a narrow angle picked out single triangles of a cave's wall,
  whose normals are coarse. (3) `glows_by_color`, by which lava is told pixel by pixel, was given
  the colour in linear light: the lift's yellow counted as lava in full and took no shadow. It
  now counts only for a draw whose textures move over it (`Traced::Relit { flows }`, bit 10 of
  the draw's `samples` word) or that is seen through. Looked at old beside new in twelve levels
  (`C:\dev\sb4-test-rf\shade-batch.sh`, pictures in `shots\sh1`): Fearsome Fleet (shadows on
  the lift and its bolts, the hull shaded), Yoshi Star and Honeyhive (the far sides of hills and
  cliffs darker, shadows firmer), Sky Station, Starship Mario, Cosmic Cove, Freezy Flake, Tall
  Trunk (little changed), the cave and the haunted house (as before), and three lava levels
  (Shiverburn, Bowser's Lava Lair, the Gravity Gauntlet: the lava glows as before). Not looked
  at: the other forty galaxies, and none of it in a headset.
- **The sweep.** Sonnet agents read every file of the source in sixteen areas (37 agents; each
  finding checked by a second): 75 findings, 53 held, none worse than medium in the code. The
  24 defects mended are listed in commit c6d0ee3; the ones a player could meet: Reset This Page
  reset the wrong page's rows on Display and Graphics (the frame rate rows are kept with the
  graphics settings); two gamepads of one name pressed each other's buttons in the launcher; a
  setting changed in the game's menu within a tenth of a second of closing the game was not
  written; a kit's files replaced half way kept its old stamp; Linux's own C toolchain was not
  written anew in a folder that was moved. Not done: `draw_on_efb` for an anti-aliased picture
  the upscaler gave nothing for (the interface is drawn with the scene for two seconds instead).
- **Speed.** Linux (none of it measured on a Linux graphics card: built and tested under WSL):
  the window loop sleeps the last part of a millisecond where it spun (`exact_sleeps`); memory
  is given back to the system after a run of compilations, not after each (each time holds the
  C library's locks for 10 to 20 ms); the gamepad thread wakes four times a second with no pad;
  large pages are asked for the game's 88 MB. Upscalers: the game's own FSR passes, the picture
  between and the sky's albedo pass are made with the renderer's pipeline cache, and XeSS is
  given it (kept in `pipelines.bin`: no compile at every start and resize); the game's own FSR
  reads an HDR picture as it is, with no copy to 16-bit floats; its picture is decoded once a
  pixel (the Mac's commit). Timed against the release's build over the whole route at
  1920x1080, each twice in turn (`C:\dev\sb4-test-perf\up-n1.sh`; frames a second in the
  route's three parts): the game's own FSR 4077/3998/3411 before, 4804/5117/4339 after (a
  fifth to a quarter more, the picture's decoding); AMD's FSR 4792/4931/4241 and
  4681/4875/4221, XeSS 3697/3913/3606 and 3703/3963/3614, DLSS 2407/2406/2162 and
  2410/2403/2148, path tracing with Ray Reconstruction at its 165 with 390/584 and 395/587
  millionths of a second of the card a picture: all as before. macOS: the compiling threads are lifted to the class of work a
  person waits for while the drawing thread waits for one (`pthread_override_qos_class`); Game
  Mode is asked for by name. Looked at and left: the picture between's pass at the render's
  size (some 70 texture reads a pixel of the window; a pass of its own would do most of them
  once a pixel drawn, but its pictures were tuned over many passes and it is not changed the
  night before a release); DLSS's mask converted from 8 bits and its HDR picture copied to and
  from 16-bit floats (whether Streamline takes the render target's own formats is not known).
- **Flicker.** Counted standing and walking in eight levels, with Ray Reconstruction (RR) and
  with the game's own denoiser (`flick-batch.sh`: 40 game frames of each, three pictures a
  frame, `tools/flicker.py`; the 64-pixel cells with any flicker, in ten thousandths, from one
  picture to the next / from one game frame to the next):

  | level | RR standing | RR walking | own standing | own walking |
  |---|---|---|---|---|
  | Yoshi Star | 75/110 | 138/397 | 20/58 | 115/427 |
  | Sky Station | 99/253 | 101/260 | 47/225 | 45/257 |
  | Cosmic Cove | 112/166 | 161/374 | 20/63 | 68/313 |
  | the cave (`UnderGroundDangeon`) | 78/204 | 188/660 | 79/272 | 181/790 |
  | Shiverburn | 85/242 | 100/819 | 68/244 | 72/895 |
  | Honeyhive | 22/53 | 380/1838 | 22/93 | 379/1938 |
  | Fearsome Fleet | 102/199 | 714/2134 | 90/294 | 844/2405 |
  | Freezy Flake | 7/23 | 64/531 | 3/17 | 52/532 |

  Of all pixels, none to two in ten thousand flicker from one picture to the next in any of
  them. What flickers in the pictures is what moves (Mario's limbs, bats' wings, drops) and, at
  the test window's 640x360 drawn, thin lines of floors and leaves as the camera moves. In
  Honeyhive and on the Fleet the camera sweeps four pixels a picture as Mario sets off, and the
  count is that sweep: the heat maps are streaks along it, over all of the picture. Looked at
  picture by picture there (24 in a row, their steps and sharpness measured): the steps are
  even (4.03, 4.04, 4.04, 4.00 pixels), and the upscaler's own picture of each game frame is
  about 4% sharper than the two moved from it, each time (resampled through the Catmull-Rom
  filter at a part of a pixel, and held to the colours drawn): a ripple in fine detail while
  the camera pans, known and left. Mended from reading: a draw that
  is on its own in a picture was still taken as known from the picture before by the tracer,
  with a motion vector from stale matrices (`KNOWN_BEFORE` only where `motion & 1` is clear);
  the denoiser's mirrored light and glow light went by the light from around's change test
  (a reflection trailed a second behind what moved); nothing that is no number goes into the
  light kept. Known and left: Ray Reconstruction is given no specular hit distance; the light
  looked up for a picture between under FSR and XeSS is off by the difference of two jitters
  (half a pixel at most); the light from around's own change test is lax (0.04 and 2.5 times
  its noise) and was not changed without a count that shows it helps.
- **The Mac's commits** (twelve, from `macos-test`, pull request 48's branch: MetalFX, frames
  between on a Mac, a real Wii Remote through IOBluetooth, FSR decoded once a pixel, the control
  channel's `stick`, `point`, `place` and `stage`). Merged as 33afc48; nine files met tonight's
  work (the pipeline's blend state is made apart here, so the Mac's dual-source rule sits where
  the formats are named now). Rust's macOS target was added to this PC (the user's yes), and
  `C:\dev\sb4-test\mac-check\check.sh` type-checks `sb4-render` and `sb4-input` for a Mac with
  a stand-in for the C compiler (nothing is linked): the first check found a match that did not
  know MetalFX. A second sweep (eight agents) of the commits and the merge: nine findings held,
  all mended (MetalFX left out where MoltenVK hands over no Metal objects; its host signal
  waits ten seconds; Objective-C's yes or no read as its own type, which an Intel Mac's debug
  build would have stopped at; the Bluetooth thread's idle polling; `stage` checked against the
  disc; `stick` and `point` did nothing with the window in front). Not possible here: running
  any of it.
- **RecompLauncher** (recomplauncher.com). `recomplauncher.json` at the repository's top, and
  `sb4 prepare` and `sb4 play` in the setup program (`tools/sb4/src/recomplauncher.rs`): see
  README, "With RecompLauncher". The work of 18 December on the 1.0 branch (never merged) kept
  a Rust of its own in the game's folder and a switch that forbade every other install; 1.1.0's
  setup finds and updates Rust in ways that did not fit under it (18 conflicts in `setup.rs`),
  so the step is setup itself, started as setup's window starts it, with `--yes` only once the
  licences for what it would install are accepted (`planned_installs`): Rust's, and on Windows
  Microsoft's for the C++ build tools. Tried as RecompLauncher runs it, on Windows, offline
  (`C:\dev\sb4-test\rl-sim-logs`): a file that is no game (`wrong-input game`), a whole build
  (184 s, 180 progress lines, `faceship-built.txt`), the same again (`Already built`), and
  `play` headless (the game's files, saves and log in the data folder; its exit code passed
  on). RecompLauncher's guide asks for a zip for each system with the program and the file at
  its top: `FaceShip-v1.1.0-windows-x64.zip`, `-linux-x64.tar.gz` (made with the setup programs,
  `make-rl.py`) and `-macos-arm64.zip` (the workflow). Not tried: in RecompLauncher itself,
  and which of a release's two macOS zips it takes.
- **A review of the night's changes** (eight Sonnet agents, the four commits read through
  git): ten findings held. One would have stopped every build of the setup tool on Linux and
  macOS (`MICROSOFT_LICENCE` was there only on Windows or with the window: the new step names
  it everywhere), which the Mac's type check of `sb4` then confirmed mended. The others:
  `Already built` was said for another version of the game picked later (the game's ID is in
  the stamp now); `--yes` in the usage text had gone under `play`; a checkout that was moved
  and has a system compiler by now kept its old toolchain block (`sb4.sh`); a picture that is
  not there was asked for every ten seconds without end (three times now); the interface
  taken out of a picture every two seconds by an upscaler that fails for good (the wait
  doubles); a draw with no number to know it by keeps the glow by its colour.
  Tests at the end: 1,542 on Windows; Linux under WSL builds every crate and passes its
  tests but the one WSL 1 cannot (a rename in `/tmp`); the Mac's type check of `sb4-render`,
  `sb4-input` and `sb4` passes.

### Sixteenth pass (20 December 2026, day): the wipe in a headset, the crystals, fades, the lava tower's in-between pictures

Played in a headset before 1.1.0 was to be published: the wipe at a death left the sides of the
view open, crystals that hold star bits were plain white, nothing in the headset faded, and on
the monitor the fireballs of Bowser's lava level still flickered.

- **An eye's picture without a headset.** `SB4_VR_EYE=immersive` (or `first_person`) with
  `--dump-frames` tells the game it is played in that view and draws each dumped frame once more
  as a headset's left eye would see it, to `eye-NNNNNN.png` (`EyePreview` in `window/mod.rs`,
  `Renderer::render_immersive_preview`). The head is the room preview's (`SB4_VR_PREVIEW_STEP`,
  `SB4_VR_PREVIEW_AT`); `SB4_VR_EYE_FOV=<left>,<right>,<up>,<down>` gives the eye a lens off
  centre as a headset's is, `SB4_VR_EYE_FADE=<0 to 1>` shows that much of the picture, and
  `SB4_VR_TRACE_COVERS=1` lists each frame's flat draws with what `cover_draws` made of them.
  All three faults in the eyes were found and checked with it; the wipe fix of the fourteenth
  pass had only a test of made-up quads to go by, and the game draws them otherwise.
- **The wipe.** The game draws a wipe as one quad with the hole in its texture and four that
  fill the rest, the four as one draw of 24 indices. `cover_draws` knew only single quads, so
  nothing was found: the whole wipe stayed on the interface's panel, the hole as small as the
  panel, black as far as the four reach on the panel's plane (some 67° to each side), and past
  that the world. It now takes draws of up to `COVER_QUADS` quads (`flat_triangles`), and with a
  run that covers the picture what is drawn next to it and belongs to it: the hole's quad once
  it is smaller than a cell of the grid, and the four while the hole's quad still covers all the
  picture (as a wipe begins and ends, when they were a dark frame round a square of the world).
  A cover is marked for the shader (`EYE_COVER`: bit 30 without the panel's) and drawn about
  where the eye looks straight ahead, as round as the game draws it on 16 by 9, no smaller than
  reaches every edge of the eye's picture: the hole is in one place for both eyes, whose lenses
  are off centre each its own way. Checked through a death and the return in Yoshi Star
  (`--place 0,-90000,0`), a picture every ten frames, with a lens off centre: every frame covered,
  Bowser's face and the round wipe both round. A picture with no draw of the world keeps its
  interface on the panel, as before (the game clears to black round it).
- **The crystals.** In an eye's pass each eye has copies of the picture of its own, and a draw
  that reads a copy before the frame makes it read the eye's spare, which no eye ever had: the
  white stand-in. The crystals that hold star bits show the picture of the frame before through
  them. A draw of the world now reads the window's copy in an eye's pass (`Renderer::copy_shown`):
  the game looks the copy up where its own camera sees each point, and the window's copy is that
  picture; an eye's is another lens's. Flat draws keep the eye's own, and an eye has its own
  account of what it has copied of a game frame (`eye_copied`), with a spare only for the copies
  a flat draw reads before they are made (`eye_spared`, `read_before_copied`: each is as large
  as an eye's picture). Checked in Yoshi Star beside the crystals, both views.
- **Fades.** One factor multiplies all an eye is shown and the headset's screen with it
  (`fade` in `copy.wgsl`'s `fs_show`, `Renderer::eye_fade`, `show_faded` for the screen). `Vr`
  drives it (`Fade` in `vr.rs`): black at the session's start until there is a picture; to black
  in 0.18 s before the view, the room or the eyes' size changes, or the theater at the helm
  takes over at a world map and gives way again, with the change made while it is black (it
  makes the eyes' pictures anew, which held the game up in full view) and back in 0.35 s once
  there is a picture; black at once and back in 0.25 s over a cut of the game's camera, the
  camera passing to or from Mario's own in first person, the view put straight, and the headset
  having the game back. A slider's worth of settings is in effect at once, as before; a snap
  turn is left to the comfort vignette. Tested: the levels' course and which changes wait
  (`vr.rs`), and half a fade in an eye's picture. Not tried in a headset: none of the switches.
  A review (Sonnet agents, five areas of this pass, each finding checked by another) found two
  things here and nothing elsewhere: a room that cannot be read kept the theater black for good
  (`Room::settled` counts it as there, empty, with the screen in it); and all round the picture
  could come back with the old view's last frame and go black again at the new view's first, so
  it waits for a frame drawn since the change, or `FADE_WAIT` where the game is held still.
  A second reading before the release (four readers: what goes public, the fades as they stood,
  what is written here against the code, the layouts shared with the shaders and the path
  without a headset) found two more in the theater. Another room chosen is read on a thread
  while the one before stays, and that one counted as settled: the picture came back with the
  old room and the new one took its place at full brightness. `Room::settled` is now the room
  *wanted* being the one shown, with none being read. And a room whose thread could not be
  started, or whose models do not fit, left nothing to wait for and nothing settled, black for
  good: both count as failed now, and in the theater the picture comes back after
  `FADE_GIVE_UP` (5 s) of black with whatever there is (`comes_back`). Left as it is: with
  the VR options open the theater's screen does not dim with the room (the options are drawn
  on it after the fade's copy, and dimming them needs an image more; not to be tried without a
  headset), so over a change made from the options the panel stays lit while the room goes.
- **Pictures between two of an upscaler's** (`moved.wgsl`). Round the lava tower the camera goes
  fast by what is near, and nearly all the picture between two upscaled ones was the one drawn.
  (1) What the camera has come nearer to, or gone further from, was taken for another thing: its
  distance then is now allowed anywhere between its distance now and that over how many times
  as large it was then, which the motion vectors tell from one pixel to the next
  (`larger_then`). (2) With Ray Reconstruction the picture drawn between two of its own is in
  the traced light before it is denoised, grainy and paler: the last picture is no longer held
  to its colours (`relit`; what changes without moving stays as it was until the game's next
  frame). (3) A particle's mark needs half its alpha (`PARTICLE_SHOWS` 0.5), and only a large
  one (`PARTICLE_LARGE`: five of nine places some 2% of the picture's height across) is taken from
  the picture drawn: a spark stays with the last picture, where it had left a pale disc of the
  wall behind it in two pictures of three. Tried and dropped: adding what changed between the
  two pictures drawn (their grain, under Ray Reconstruction), putting the picture drawn in the
  upscaled one's light by how the two stand round a place (it doubled Yoshi Star's flicker,
  and trebled it without a blur), and a steadier light for what is seen through with none
  traced for it (it changed nothing to see). The lava tower's count is the fast camera's and a
  bubble's across the view, the same before and after, and is judged by eye there
  (`C:\dev\sb4-test-rf\shots\fb1` against `fb17`). `flick-batch.sh` dumps with the first
  picture of each game frame from the upscaler and the rest moved on, as played. Measured with
  it in the eight levels of the fifteenth pass, cells with any flicker in 10,000 from one picture
  to the next, before and after, standing and walking:

  | Level | Ray Reconstruction | The game's own denoiser |
  |---|---|---|
  | Yoshi Star | 75 → 42, 138 → 116 | 20 → 19, 115 → 112 |
  | Sky Station | 99 → 34, 101 → 38 | 47 → 46, 45 → 51 |
  | Cosmic Cove | 112 → 24, 161 → 77 | 20 → 24, 68 → 68 |
  | The cave | 78 → 34, 188 → 117 | 79 → 43, 181 → 121 |
  | Shiverburn | 85 → 75, 100 → 76 | 68 → 65, 72 → 75 |
  | Honeyhive | 22 → 10, 380 → 375 | 22 → 20, 379 → 390 |
  | Fearsome Fleet | 102 → 61, 714 → 681 | 90 → 87, 844 → 854 |
  | Freezy Flake | 7 → 3, 64 → 51 | 3 → 3, 52 → 50 |

  From one game frame to the next the counts are as they were (within a tenth), but for Cosmic
  Cove standing with the game's own denoiser, 63 to 98: that is the level's own spread from one
  run to the next (run again, the build before gave 100 and this one 106).

### Seventeenth pass (20 December 2026, evening): updates for a copy the setup program made

A player who had installed with the setup program pressed Check for Updates and was told that
the launcher was not inside a git checkout and could not update itself. That was the design
(the launcher asked GitHub only through git, written while the project's page was private),
and it left out everyone who installs the usual way.

- **How it updates now** (`launcher/src/updates/copy.rs`; `git::own_folder` tells the kinds of
  copy apart). The launcher of a setup-made copy asks GitHub's releases which is the newest
  (the page is public: HTTPS, no git, no signing in, nothing about the player), compares it with
  its own version, and shows the release page's notes as plain lines. Update downloads that
  release's setup program for the system into `target/update`, keeps it only if its SHA-256 is
  the one the release's `SHA256SUMS.txt` gives (and GitHub's digest, where given), moves the
  programs in use aside and runs it as `setup --yes --no-start --no-shortcuts --no-steam
  --no-desktop --out <the copy>` with the choices of the optional parts: the command the setup
  program's own window and RecompLauncher's step already run, so nothing of the setup tool had
  to change, and every release's setup program so far can be driven this way. Its output is the
  update's progress; the lock, the log, the saved state, the programs moved aside, the question
  on closing and the restart are the checkout's own (`update::run_commands`, split out of
  `apply`). What could not be kept from a checkout: there is no older source to go back to. A
  failure puts the old programs back and leaves the new source for the next try.
- **What is trusted**: GitHub's answer about the project's repository over HTTPS, a file only
  from that release's own download addresses (checked before and after GitHub's redirect), and
  only with the checksum the release lists. That guards against a damaged or swapped download,
  not against a release that is itself bad: nothing can, without signing.
- **Tried for real** on Windows, in a copy an earlier setup trial had made
  (`C:\dev\sb4-test\setup-test\v110`, 1.1.0, with its own settings folder): told it was 1.1.0
  (`SB4_UPDATE_AS`), the launcher found v1.1.1 on GitHub with its notes, downloaded the published
  setup program (its checksum the one uploaded), moved its own running program aside, and the
  setup program wrote 79 files and built five steps: "Updated to v1.1.1" in 1 min 13 s, the
  copy's source and both programs the new ones, and no state, lock, download or old program left.
  GitHub answered 500 to the same question several times within a minute while this was tried
  (with its own media type named in the request, not without): the launcher asks plainly, and
  asks a server's error twice more. Then through the window, with *Install by Itself* on as it is
  by default: it looked at its start, installed, and started again after its five seconds.
- **Never twice by itself.** That second trial went round: the launcher that started again was
  still told it was 1.1.0, found 1.1.1 again, and installed and restarted every ten seconds
  until it was stopped (five or six times, each a download of the release's setup program). Out
  there the new launcher is the new version and nothing goes round, but a release whose
  programs did not say its number would do this to every copy at once. So an update that went
  through notes which version installed which release (`target/update-installed.txt` in the
  copy), and a launcher that is still that version is offered that release and does not
  install it by itself again (`copy::installed_before`; Update Now still does).
- **Nothing that waits for an administrator.** `--yes` agrees to everything the setup program
  would install, and on Linux that is also the system's packages, through pkexec: a password
  window in the middle of an update, where SDL 3 is the setup program's own copy and the
  system has none (found by the review, in `plan_linux`). The launcher sets `SB4_NO_ADMIN` for
  the setup program it runs, and from this release on setup then leaves what the system's
  administrator has to allow (Linux's packages, Microsoft's build tools, Apple's command line
  tools: `Ask::install_as_admin`) and goes on or stops as when the question is answered with
  no. A variable and not a flag, because a setup program from before this release would stop
  at a flag it does not know; such a one (1.1.1's and older) is never the newer release a
  launcher with this code runs, but the trial above ran one.
- **A review** (Sonnet agents: what is trusted, the steps and what they leave on disk, how it
  sits in the launcher, the three systems; each finding checked by another) found nothing in
  the checks of addresses and checksums, and six things elsewhere, all mended: the password
  window; an update broken off and then gone on with while GitHub was out of reach put the old
  programs back and forgot it was broken off, while saying nothing was changed (it now stays as
  it was); it was said to go from the new version to itself; "Nothing was changed." twice; a
  found release forgotten when Follow was pressed, though a copy is offered releases whichever
  is followed; a release file gone from its page told as GitHub having nothing to answer; and
  Go Back said to put the version from before back, where only the programs come back.
  A second reading, of the mending, found that the update left broken off (after going on with
  it had failed) lost its old programs to the next Update pressed in the same session, which
  started afresh and cleared them away as leftovers: an update on record is now what any Update
  goes on with (`run_update` reads the state itself). It also had the note of what was
  installed moved from beside the settings into the copy, which two copies may share, and found
  the setup tool's rule sound: every install that asks an administrator is behind it.
- **Not tried**: on Linux, a real copy (its tests run under WSL, where the downloaded program
  is made runnable and run as the plan's own command); on a Mac, anything (the unpacking of the
  setup app with `ditto` type-checks on its own for the Mac, and the launcher's Mac build cannot
  be checked on this PC); an update that needs a newer Rust installed on the way (the setup
  program is told `--yes`, as its own window tells it); a setup program that honours
  `SB4_NO_ADMIN` run by the launcher (there is none published before this release: the rule
  has a test of its own in the setup tool).

### Eighteenth pass (20 December 2026, evening): the game's own FSR on a Linux graphics card

On the user's Xbox Ally X (Radeon 890M, RDNA 3.5, Linux), for a Linux speed pass and FSR's
pictures there, which the user found badly wrong. The game itself could not be run in the session
(no extracted disc or install where it ran), so the own FSR passes were run outside it: a harness
(kept out of the repository) compiles `fsr3.rs` and `fsr.spv` as they are, over stand-ins for
`Gpu` and `Image`, on Mesa 26.2.4's RADV, and gives them a scene drawn on the processor with the
renderer's jitter, depth (0 near to 1 far) and motion vectors (a panning background, a nearer
object crossing it, a thin pole and wire fixed to the screen, a light that flashes), against the
same scene drawn at the output's size with 16 samples a pixel.

- **The shading change pass read only level 0 of its pyramid.** `fsr3.rs` made the passes'
  sampler with Vulkan's default `maxLod` of 0, so `textureSampleLevel` at levels 1 and 2 in
  `shading_change` read level 0 three times; AMD's backend makes its samplers with
  `VK_LOD_CLAMP_NONE`. A change of light was then found only in the pixels it was in, not the 8
  to 16 round them, and the history there was kept: a rim of the old light round a flash or a
  light that moves. Now `sampler_info` (with a test). In the flashing scene 1.4% of the
  picture's channels change, at the lit region's edge; the rest is as it was.
- **Checked and as AMD's** (a second reading of every pass against the SDK's shaders, and the
  host code's formats and options): the history's taps clamped to one in from the edge and its
  fraction taken before the clamp, luma instability at the unjittered position, the locks, the
  formats. RADV runs the passes as written: still, the picture is 28.2 dB from the truth against
  23.4 stretched; panning, 25.5 against 23.7. A thin object fixed to the screen over a panning
  background is lost into a pale band some five pixels drawn wide (the nearest depth's motion
  taken by its neighbours), as FSR 3.1 does by its design.
- **Speed on the 890M** (the card kept busy, so at its clock; 1920x1080 shown): 2.03 ms a picture
  from 1280x720, 1.6 ms from 960x540. Of the 2.03: accumulate 0.81, luma instability 0.41,
  prepare inputs with its clears 0.39, reactivity 0.23, the shading pyramid 0.14, the rest 0.05.
  The passes are held by memory (luma instability moves some 37 MB a picture, at about 90 GB/s
  of the card's 128), and their images are the formats AMD's are. RADV takes them as wave64;
  wave32 (`RADV_PERFTEST=cswave32`) was 13% slower. The history's Lanczos weights are now one sine
  and one cosine a tap row instead of eight sines (the same weights within rounding: pictures
  within a level of 255 in 0.007% of channels): 7% of accumulate at the card's lower clock
  (946 MHz), within the noise at its full one.
- **Looked at and left** for Linux: precise sleeps, Anti-Lag, compile threads at `SCHED_BATCH`,
  large pages, the host memory types (cached for reading back, the card's own for vertices) and
  the present modes are as they should be. Not measured in the game, nor the FSR pictures the
  user saw: what they show is still to be found.

**Then on the Ally X itself: the stripes were the renderer's, not FSR's.** Run on the machine, in
the game (Mesa 26.3.0), from storage with no saved game and the opening route of the testing
section, the storybook's first page (frame 2490) measured by column mod 4 over the page:

- FSR off at half size (961x541, 4x or 1x MSAA): flat, 0.3 levels. FSR Performance: 52 levels,
  and the same with `SB4_UPSCALER=stretch`, no jitter, no texture bias, the interface not split,
  frames between off, specialised pipelines off, or dynamic blend off. So not FSR, nor the drawing
  at a fraction of the console's size (the guess before), nor jitter.
- `SB4_DUMP_INPUT` (new: the picture the upscaler is given, not what it made) showed it there
  already: every odd column of the render target paper grey (244), the even ones right (178.3,
  as without FSR); and the page washed out, its top left quarter lighter, a seam down the middle.
- A render target dumped before each command of the frame, with FSR and without, found where
  it began: the clouds the game mixes in by alpha (blend 34a9, by the shader's second colour) and
  the glows added by it (f42d). Blending by `SRC_ALPHA` in place of `SRC1_ALPHA` mended it.
- So: with an upscaler the scene pass had the motion vectors and the mask beside the picture,
  in attachments 1 and 2. On AMD's cards the second colour of dual-source blending goes out
  through attachment 1's slot; with the motion vectors there, RADV blended by the wrong alpha in
  every other column (a quad's odd lanes). Vulkan has the second colour count as no attachment,
  and naming the motion targets unused in the pipeline (the Mac's way) changed nothing: with
  dynamic blend RADV takes the formats from the pass. So attachment 1 is now left empty
  (`MOTION_SLOT`: the motion vectors at 2, the mask at 3, a null view in the pass), everywhere.
  The page is now as without FSR: 0.3 levels across columns, 0.3 between pictures (it was the
  flicker too: the jitter moved the wrong columns about), and the title's motion vectors as before.

### Nineteenth pass (21 December 2026): 1.1.3, the open issues and pull requests

The user asked for the Linux fixes of the eighteenth pass to be made ready, for Linux's setup
program to be an AppImage, and for the open issues and pull requests to be gone over and taken
in where they can be. Issue and pull request texts were read as reports, not instructions.

- **Linux's setup program is an AppImage** (`FaceShip-Setup-<tag>-linux-x86_64.AppImage`):
  AppImage's own type 2 runtime (its static build) before a SquashFS of an AppDir with the
  program, a start script, a desktop entry and the setup icon, made by the release scripts in
  WSL. Run from it, the program finds its own file through the runtime's `APPIMAGE` (its folder
  is the one a run in place suggests) and takes the runtime's variables out of what the build
  and the launcher it starts are given. A copy's launcher runs a downloaded AppImage unpacked with
  its own `--appimage-extract` into `target/update`, so that it needs no FUSE, and removes the
  unpacked folder afterwards. 1.1.2's launchers look for the plain program, so the release has
  that too; the README names only the AppImage.
- **Pull requests taken in**: 62 (Qualcomm's Adreno driver: pipelines made from one entry point a
  module, `entry_split.rs`; Brian Jr's commit, then the workarounds kept to Qualcomm's own driver
  with a switch, and the ids the cut keeps read per instruction), 15 (`sb4 watch`, Adrià's: with gdb
  stopped after a minute and its pipe in a folder of its own that only the user may open), 50
  (Blanktarget's: an SDL beside the program that cannot load gives way to the system's, and the
  README's note on `libsndio.so.7` and the pack builder run on an AMD card) and 3 (DLSS on Linux,
  Josh Davey's, ported: see *Linux*). 51 (RetroAchievements) was left out, the user's choice.
- **Issues mended**: 57 (gamepads play in a headset whatever window is in front:
  `sb4_input::headset`, from the window's headset state); 61 (with no zenity the launcher's first
  start could not show its question and closed with exit code 0 and nothing said: it now says
  what to do, and `--game-folder` gives the folder); 31 (`game_program` under `[game]` names the
  game program the launcher starts); 21 (the Mac's pack builder through wgpu with WGSL kernels:
  see *macOS*); 54 and 59 (the README names every way into the settings menu); 53 (the pack
  builder's C++ runtime also at the end of the link line, for `--as-needed` linkers; mended in
  1.1.2 already, this is the contributor's surer way, and its reporter has yet to say).
- **Already mended, or waiting on their reporters**: 60 (as 25), 25, 52, 38, 32, 23, 28, 2 and
  24 were mended in earlier releases. 56, 13, 58, 16, 33, 6 and 20
  need more from their reporters; 34, 22, 5, 45 and 55 are larger, or the user's to decide.
  Nothing was posted on GitHub: replies and closing are the user's.
- **The Discord reports** (the user asked for the recent bugs in the project's Discord to be
  mended; its channels and tickets were read as reports):
  - A mod on Linux could make no save. The cause was not proven; one found is an archive made on
    Windows unpacked with its files read-only. The launcher makes what it unpacks owner-writable,
    the game a mod's save folder and its files before it starts, and a save file or folder that
    cannot be made is said with the system's error (and kept for a crash report).
  - The HD pack builder on an AMD card stopped with "the device is lost" (the driver reset under
    it). `sb4-hd-pack build` now makes the pack in a process of its own and, where that loses its
    device, starts it again where it stopped with tiles of 128 and then 64 texels, pieces of GPU
    work four and sixteen times shorter, and last in full precision (`SB4_HD_TILE`,
    `SB4_HD_DISPATCH_MACS`), again while each try gets on; the launcher says to update the driver
    when even that fails.
  - The launcher's pointer lagged: its frames come a little faster than the screen's refreshes,
    so the queue of frames waiting to be shown stayed full. It now holds one (Fifo, frame latency 1).
  - An undeletable old "Starship" icon on the desktop after a 1.0 copy was updated: the setup
    program removes an old-named shortcut whose launcher is gone (not one on a drive that is not
    there) and tells the shell of each shortcut it makes or removes (`SHChangeNotify`).
  - A crash with DLSS on an RTX 4090 that does not happen on the RTX 5090 here, with the same
    driver and settings: a crash report now names the program file the fault is in (the
    mappings' names: no lock the failing thread could hold), the log lists the Vulkan layers
    installed, and start milestones mark each step of the upscaler kit's with the device.
  - A DualSense the launcher said was not there, and a picture blurrier than before, were from
    1.0.1 (the launcher reads gamepads through SDL since 1.1.0) and from an HD pack not built yet.
- **Not tried**: DLSS on Linux (no NVIDIA card on Linux here; its contributor ran it), the
  Mac's pack builder (type-checked for macOS only), gamepads in a headset (no headset session
  was run), the launcher without zenity (its check has a test; run in WSL, which has no
  desktop), and the AppImage on a desktop (unpacked and run in WSL, which has no FUSE). A setup
  program that honours `SB4_NO_ADMIN` run by a copy's launcher is first tried by 1.1.2's copies
  updating to this release. The pack builder's new start after a lost device (no device was lost
  here: its smallest way was run by hand, and its choices have tests), and the mods' read-only
  files on a real Linux desktop (tested in WSL).

### Twentieth pass (21 December 2026, day): everything read again, a broken download mended by itself, the Steam Controller, the Index's grips, Android

The user asked for a bug from a player's setup log to be mended and for "a complete optimization
pass and debugging of the entire code", then for pull request 65 and issues 63 and 64. The whole
of 1.1.3 was read in 31 areas by reviewing agents, each area's findings checked by another; what
held up was mended by hand. Not all of it could be tried: see the end.

- **The setup log.** The build stopped in `openxr-sys` with errors on every line: its source in
  the player's Cargo cache was all zero bytes, what a crash or a power cut leaves of a file that
  was being written. Cargo looks only for its marker file, so every later try failed the same
  way. A build that fails now has its crates looked at (`crates/kits/src/mend.rs`): the packed
  crate in Cargo's cache against the checksum in `Cargo.lock`, and the unpacked source against
  the packed one. A damaged one is taken away, said, and the build is run once more, which fetches
  it again. `sb4 build`, setup and the launcher's build of the pack builder do so. Tried on a
  crate filled with zeros on purpose.
- **Bugs that lost or broke something**, the worst first:
  - *Change Version never worked from the launcher* on Windows and Linux in 1.1.3:
    `sb4 build --game-only` refused to run while the launcher that had started it was running.
  - An update of a copy the setup program made was built from the files in the copy's own folder,
    not from the ones the player had changed to; the launcher now passes the game's folder on.
  - A mod that keeps a save of its own could make none where the mods folder is on another drive
    than the storage, and a whole save there was called corrupt for want of its banner.
  - A settings file that could not be opened at the launcher's start (held by another program) was
    replaced by the defaults: it is tried for a second, and then left alone, and said.
  - Making the HD pack again deleted files of the player's own in `hd/pack`. A build paused for
    the game after its pack was finished started again from nothing; one broken off could be taken
    for whole, as could a pack made while a game file could not be read.
  - Setup went round in a circle for a player whose default Rust is a pinned older one, refused a
    folder it had half filled itself, and asked for the console's key for files it had already.
  - The game could stay held still for good when its clock was stopped just as it started.
  - Yoshi's lock-on marks were looked for at America's address in every version (in a headset).
  - Each eye's copies of the framebuffer were never freed in the Immersive and First person views.
- **Sound**: on a Mac a stream was never stopped when its device changed and a one-channel device
  was silent (from cpal's and Apple's documentation: no Mac here); on Windows, a device held by
  another program broke the sound up every 30 seconds; the sound waiting when a device goes is
  kept on Linux and macOS too; a device slower than 32 kHz gets a low-pass filter first.
- **Input**: a mouse button held while a menu opens keeps its meaning until it is let go; with
  both Shifts held, the first let go is let go; a real Wii Remote reaches the whole screen at a low
  pointer speed, and does not jump when one light of the bar is lost.
- **The left grip of an Index controller** (issue 64) is the Nunchuk's C, which puts the camera
  behind Mario, and was held for as long as the controller was in hand: what an Index gives as its
  grip's value is how closed the hand is. Its grips are read by how hard they are squeezed now
  (`input/squeeze/force`, pressed at 0.3 and let go at 0.15, `crates/xr/src/controls.rs`), or as
  before where a runtime does not have that. Not tried on an Index.
- **Pull request 65** (xXJSONDeruloXx's: the Steam Controller of 2026) is in, with its part beside
  Steam reworked so that Steam is always given its layout back: see *Phase 6* above and below.
  One choice of its author's changes every gamepad: View opens the settings menu at once, and
  no longer pauses as + does.
- **Android** (issue 63) is in: see *Android*.
- **Speed.** What was found to be done twice, or for nothing: the guest's threads woke one
  another all at once at every switch (now only the one to run), interrupts were asked for at every
  block of the game's code (now only where a loop goes back), a model's whole vertex arrays were hashed
  for every part drawn of it, the pairing of game frames ran on the drawing thread where a frame
  had been waiting anyway, a frame between two chose its moment before Reflex's sleep and not
  after, the pass between two upscaled pictures read a third of its texture samples for nothing, and
  the gamepad threads woke 250 times a second with nothing to read. Measured against 1.1.3 on an
  RTX 5090, in the same level, runs of 90 seconds in turn, two of each: the game's thread
  takes 3.26 ms a frame instead of 3.49; with path tracing at 165 Hz the drawing thread takes
  0.48 ms a picture instead of 0.56; and 6.4 GB of the models' data is hashed in 5,100 frames
  instead of 13.1. The average frame rate and the 1% and 0.1% lows are the same as far as such
  runs can tell them apart: this is work saved for slower processors, not a higher rate here.
  Keeping the data the graphics card reads each picture in the system's memory was tried too
  (`SB4_HOST_MEMORY=system`) and left: the card took 1.12 to 1.24 ms a path traced picture instead
  of 0.87.
- **The launcher in French and Spanish** says everything now (some 230 texts were still in
  English, and a mod author's own sentences are left as they were written), numbers and sizes are written
  the way each language does, and two rows of the settings menu whose choices were drawn half size are readable: the
  languages of the European version are a list, and the second player's choices have shorter names.
- **Checks.** Windows: all tests of the workspace, the setup window's, the pack builder's and the
  game's own. Linux (WSL): the same but for the crash report's test, which WSL cannot run. The
  launcher and the game's program are type-checked for the Mac as a whole for the first time (with
  cpal's Mac part left out), and so is the Rust code only Android has, in a copy where it is
  Linux's. CI compiles the game's program too now, with a stand-in for the code
  made from the game (`game/stand-in`), for Linux and for Android.
- **Not tried**: a Steam Controller (its contributor tried the original, not the rework), an Index,
  an Android device, a Mac, a real Wii Remote, and a headset session of any of
  it. Left as it was, for being worth less than its risk: disc reads on the game's own thread,
  and the interface and scene split worked out again for each picture.

### Twenty-first pass (20 December 2026, night; merged on the 21st): FSR 4, how many pictures fit, and when they are shown

On the Radeon RX 7900 XT of the eighth pass (3424x1346, FSR Quality, four bounces, HDR10, HD textures, uncapped on a 175 Hz
screen), the card to itself. Main showed 60 pictures a second in Cosmic Cove's pool and Big Tree where the build of
17 December had shown 174 and 138, and FSR 4 60 everywhere. Three things were in it.

- **What a picture costs was measured with the card's clock down.** A Radeon lowers its clock as soon as it has time to
  spare. In Starship Mario, with three pictures of each game frame shown, a traced one takes 8.0 ms and one between 1.4;
  with one or two shown, up to 9.7 and 3.3. The rule for the pictures between (`Pace::keep_up`) gave them up where they did not fit
  and had them back when four thirds of them would, at what they cost *then*: never. (The Mac's rule had met the same,
  see `PROBE_SETTLE`.) With FSR and XeSS, and with no upscaler on any card but NVIDIA's (whose rule was found out on one, and
  is as it was), the count of the pictures a game frame has time for (eleventh pass, `Renderer::shown_of_traced`) decides now,
  by a rule of its own (`crate::fit`): as many as the screen shows to begin with, one fewer where they take most of the time
  between game frames *and* the game's next frame waits already when one is taken up (that they take nearly all of it says
  nothing: the clock goes down until they do), and one more *tried*, not reckoned, after a wait that grows from 1 s to 64 with
  each try that does not hold, or at once when a traced picture costs an eighth less than when it was given up. FSR 4's pictures are counted
  so with no path tracing as well: it is the network that costs then (60 pictures a second before). So there is
  something between all and none too: 120 a second where three pictures do not fit and two do. `SB4_PT_LOG` says each change and why,
  `SB4_PT_SHOWN=<n>` has it at n.
- **Pictures came to the screen in clumps.** A traced picture is on the card for 8 to 12 ms and those between for 1.4 each, after
  it: 175 pictures a second were 2 to 3 ms apart and then 13 to 15. The frame log hid it, as it had the times the drawing thread
  was done; it has the card's now (`gpu_end_us`). A picture between is right for its time and was shown at another.
  `crate::presenter` hands pictures over from a thread and a queue of their own, each as long after the one before as
  the game frame's pictures are apart: a present on the game's queue would wait behind the next traced picture, which is on the card by
  then. The first picture of a game frame is shown when it is done, as before, so nothing newer is held back; those between
  move into the time the card needs for the next. When the pictures came up on the screen
  (`SB4_PRESENT_SEEN=1`, by present wait; the hub):

  | Time from one picture to the next (ms) | a tenth under | half under | nine tenths under | 99 of 100 under |
  |---|---|---|---|---|
  | as the card is done with them | 1.7 | 3.1 | 13.4 | 15.1 |
  | by the presenter | 5.7 | 5.7 | 8.2 | 8.6 |

  The swapchain has two images more for it, shared between two queue families (nothing to measure in what a picture costs). On AMD's cards on Windows,
  where it was measured, without vsync, low latency, frame generation or a headset, and only while pictures go between
  traced ones; `SB4_PRESENT_APART` is 0 to leave it out and 1 to have it elsewhere (Linux's Radeons have the queue it needs;
  not run there).
- **The tracer itself had become slower**: see *Twenty-first pass, the tracer*.

- **Three pictures on their way at once** while the presenter shows them (`Renderer::in_flight`; two elsewhere, as before). With two, a
  game frame's traced picture, which takes the drawing thread three milliseconds and more to record, was begun when all but one of
  the frame before were done, and the card stood idle meanwhile: three pictures asked of Cosmic Cove's pool slowed the game to 56
  frames a second with a tenth of the card's time to spare.

What it came to: main and this branch one after the other in one hold of the card, 21 December, some 12 to 20 seconds of play each (the
time between two pictures on the screen: half and 99 of 100 are under; main's are not measured there, its pictures come in clumps):

| Place, upscaler | Pictures a second, main | now | On the screen (ms) | A traced picture (ms), main | now |
|---|---|---|---|---|---|
| Cosmic Cove's pool, FSR 3.1 | 60 | 175 | 5.7 and 6.5 | 13.8 | 10.6 |
| Big Tree, FSR 3.1 | 59 | 154 | 5.7 and 8.8 | 12.6 | 12.1 |
| Jungle Glider, FSR 3.1 | 72 | 175 | 5.7 and 6.6 | 13.7 | 12.9 |
| Ancient Excavation, FSR 3.1 | 112 | 175 | 5.7 and 6.6 | 11.7 | 10.5 |
| Bowser's gravity stage, FSR 3.1 | 107 | 126 | 5.7 and 11.0 | 9.3 | 7.8 |
| Ghost Conveyor, FSR 3.1 | 160 | 174 | 5.7 and 7.9 | 8.4 | 7.3 |
| Starship Mario, FSR 3.1 | 175 | 171 | 5.7 and 8.3 | 7.9 | 6.9 |
| Starship Mario, FSR 4 | 124 | 175 | 5.7 and 6.6 | 11.3 | 10.0 |
| Cosmic Cove's pool, FSR 4 | 54, the game at 54 | 128 | 8.2 and 11.4 | 18.0 | 13.2 |
| Big Tree, FSR 4 | 55, the game at 55 | 99 | 8.2 and 10.5 | 16.9 | 14.5 |
| Starship Mario, FSR 4, no path tracing | 60 | 175 | 5.7 and 6.3 | | |
| Starship Mario, FSR 3.1, no path tracing | 592 | 642 | (uncapped) | | |

The card's own speed varies by a fifth with what it did in the hours before (after eight hours of runs FSR 4 in the hub showed 94 to 127, not
175), so only runs of one hold are compared. Tried and left out: where one traced picture alone takes longer than a game frame (the first two
seconds of Big Tree, 18 to 23 ms: the game slows to 45 to 55 frames there, as on main), tracing every other one and making the other from
it kept the game at 60, and showed doubled flowers and ragged smoke in every other picture of that fast pan.

### Twenty-first pass: what the merge's reading mended (21 December)

The branch was read by five readers, and what they found by five more, as it was merged. It was measured on one Radeon;
most of this is about every other card:

- **FSR 4 that does not start** left the picture stretched for good, the settings page saying that FSR 4 ran. FSR 3.1 is made
  in its place now, and stays (`Ffx::upscaler`; `SB4_FSR4_FAILS=1` has FSR 4 fail on any card).
- **FSR 4 on a Radeon RX 9000** is another network than on the cards before (8-bit floats and the card's own matrices). FidelityFX
  picks it by what the card has and does not see that the device was made without it. The device has now what such a card says of
  `VK_KHR_cooperative_matrix`, `VK_EXT_shader_float8` and what goes with them (`kits::ffx::NetworkFeatures`), and has it with FSR's
  frame generation as well, whose library picks a network in the same way there and had none of it in any release before.
  **Not tried: there is none here.**
  `SB4_FSR4_DEVICE=1` asks for it on any card that has cooperative matrices, for the validation layers to look at.
- **Three pictures on their way** were made on every Radeon on Windows, also where the presenter shows none (no path tracing, or
  vsync): a card that was the limit showed what the player did a whole picture later. Two, there (`Renderer::wait_for_slot`).
- **A staging buffer too many** (64 or 128 MB) was made for nearly every level on all other cards: the least of the buffers in use
  counted a third place that is never used there.
- **NVIDIA's count of pictures between** had its wait of 4 to 64 seconds for the first time (it was forgotten at every change
  before), and nothing but a cut ended it: out of a heavy view into a light one, 60 a second for up to a minute. A view that costs an
  eighth less ends it (`fit::GivenUp`, the same rule as the others'), and so does a warp (`Pairing::elsewhere`).
- **Every second row of a reflection** could be missing near the far shore of water or ice with nothing else to see through: the pick
  of what is traced again looked at the colour and not at how far the sheet is. (By reckoning, not seen: 5 to 13 rows.)
- **Shadows on conveyor belts and quicksand** were fainter than beside them, as what flows was taken out of the main light's rule
  altogether. The light's least part is whole there now where the light stands 12 degrees or more above the surface, and wears off to
  none along it, where a waterfall's sheet may be (their shadows are still fainter under a light that low).
- A launch star's flight could be taken for a cut where pictures between came or went; the screen's HDR numbers were told
  while the presenter's thread might be using the swapchain; the tracer's last long shader is compiled among the first on Linux; no
  more groups are asked of a card than it takes; the ray tracing check counts the tracer's buffers itself.
- The pick of what is traced again kept its list in an array the group shares, and naga gives every array the stride of one in a buffer,
  which Vulkan does not allow there (VUID-StandaloneSpirv-None-10684, on every start with the validation layers): each thread keeps its
  own three at most. The game's own FSR passes had the same since 1.1; the shader tool takes such strides off (`shared_arrays`), and a
  test looks for one in every compiled shader.
- FSR 4's note in the settings goes by the card the game draws with, not by any there is.

Run here on an RTX 5090 with the validation layers on: path tracing with no upscaler, the presenter at work
(`SB4_PRESENT_APART=1`) and the layer traced again for 0.1 to 2.5% of the pixels in Cosmic Cove; FSR 4 asked for (3.1.6 in its
place), the same with FSR 4 made to fail, and the device made with what an RX 9000's network takes, all of whose structures that
card's driver knows.

### Twenty-first pass, the pictures: 25 places beside the fast build's

The same frames of 25 places from the build of 17 December and from main, side by side and looked at (FSR 3.1, SDR; six
of them again with no path tracing and with no upscaler, four in HDR10; eight in motion). With no path tracing nothing
had changed. Two faults came with "Path tracing shades a level's own surfaces" (c6d0ee3), which gives the scene's main
light a part of at least `KEY_LEAST` in what the game does not light:

- **A waterfall was a wall** (Cosmic Cove's pool): the sheet, turned from the sun, came out as an opaque grey-green slab at its
  foot where it had been pale water. What flows (its draw's textures move over it) is not shaded by its turn from the main light
  now, and the light's least part wears off there with that turn (see *What the merge's reading mended*).
- **A boulder all crinkles** (Yoshi Star Galaxy): on what the game does not light, half of the relief showed in the main light's part, which had been
  small and is a third at least now, with a hard edge where the boulder's own shadow began. A fifth shows now (`Relief`).

Left as they are, being how that change means to look: a level's walls turned from the light up to a fifth darker (Flower
Highland's 144 to 116 of 255), the airship's deck and other metals glossy, lava's red on the blue louvres beside it.

The finished build was looked at beside main once more in 22 places. With FSR 3.1 its pictures are main's (0.1 to 0.6 of 255 apart
on average in the six places compared frame by frame, more only where the waterfall and the globes were put right). What FSR 3.1 tears is torn
in main and in the build of 17 December as well, and not by FSR 4:

- A waving flag (Bowser's banners in his gravity stage), its emblem a smear. The game moves its points itself, and motion vectors know
  matrices alone (`clip_position_before`): the whole flag says that nothing moved, and is trusted.
- What is seen through (the light bars of the glass sign on Starship Mario, where the sky is behind it): it writes no motion and leaves that
  of what it lies on. Its own, where it covers half or more, would take a pass more for each such draw (as the interface has).

Neither is done: each touches every level. (To compare FSR 3.1 with main's, look in the log for the version: a main that tells the kit the
graphics card runs 4.1.2 under the name of 3.1, and looked better for it.)

### Twenty-first pass, the tracer: the layer seen through, and the tracer's code

The fast build of 17 December (branch `perf`, b715d73) took 9.5 to 9.7 ms of the card for a traced
picture of Cosmic Cove's pool (RX 7900 XT, 3424x1346, FSR 3.1 Quality, the owner's settings, the pool
reached by a warp, the median of the traced pictures after game frame 3500); main took 14.3. Both were
timed again in turns with this branch's, twice each, with one game program on the card (the running
programs counted every 8 s): the card's state had changed by then, old 12.0 and 12.1, main 15.6 and
15.7, this branch 12.3 and 12.0 (the hub, Starship Mario: old 7.9 and 7.9, main 8.6 and 8.7, here 8.1; a
first run 11.4 in which something else must have been on the card). So: **the same as the fast build
(+0.0 to +0.3 ms), 3.4 ms under main; not the 9.5 ms asked for**, which the card was too slow to show in
that hour, and which its first runs (old 9.5 against this branch's 10.1 to 10.6 before the last
changes below) would put near 9.7 (not measured so). Two runs of one build differ by 0.1 to 0.3 ms; the per-pass lines
of the trace timer (`SB4_TRACE_TIMER`) change with the place in the run and are compared only between
ways of one run (`SB4_PT_CYCLE`).

- **The layer seen through** (`cs_layer`, `cs_layer_pick`, `cs_layer_fix`; `layer_disagrees` in
  pathtrace.wgsl; `traced_light` in uber.wgsl). `cs_layer` traces one pixel in four (`LAYER_STEP` 2) and
  keeps each result (draw met, the sheet that shows a copy of the screen, whether anything, depth, light,
  what it reflects, how far the pixel's first surface is: eight words) in `layer_work`, a part of the
  pixels' buffer (`layer_work_at`). `cs_layer_pick` looks at each of the others with the two or four
  traced pixels round it: they differ if the draws or sheets differ, if one found something and not the
  other, if what they reflect or their light differs by more than 0.05 in any colour, if their depths
  differ by more than half what the raster pass gathers over (3% and a half unit: the slope of a
  surface seen edge-on), or if the pixel's own first surface lies within a gather's reach of the
  layer's depth (the foam on the ground; whether it is in front is not told by the traced ones); where
  none found anything, if a traced pixel's first surface is nearer than the pixel's own (they did not
  look as far). Those pixels go into a list (one `atomicAdd` a group of 16 by 16, `atomicMax` on the
  indirect dispatch's group count) and `cs_layer_fix` traces them in 64-thread groups, so that every
  thread of a wave has a ray to trace. The raster pass gathers three by three round each pixel as
  before; an untraced pixel has alpha 0 in the picture and takes what its reflection is from those
  round it (a traced pixel that reflects nothing has alpha -1). In the pool `cs_layer_pick` picks 45 to
  55 thousand pixels of 2.05 million (3%; the reasons by count: depth spread 40 to 75%, another draw or
  sheet 30%, reflection 8%, the first surface within reach 8%, light under 1%): the layer goes from
  3.5 to 1.6 ms (traced for every fourth pixel alone it was 0.85 to 0.9, the old build's 0.35 to 1.1).
  Looked at beside main's, full size, in the pool from above and under water, its far shore, the foam,
  the splash and the spray: no dashed light, no specks; but see below for what could be counted.
- **The nearest-sheet rule stays** (every sheet in one place looked at, `LAYER_SAME_PLACE` 4): with
  the rule cut to one sheet (side by side in one run, `SB4_PT_SHADER_B`) the layer was 1.73 ms against
  1.74: the loop ends after the first call where the sheets are few. It costs nothing to keep.
- **What the direct and bounce passes had gained was code, not work** (as the eleventh pass found for
  registers: here lines of AMD's disassembly, `SB4_PT_STATS=<folder>`):

  | | direct | bounce | layer |
  |---|---|---|---|
  | 17 Dec (b715d73) | 13.5k lines, 96 B scratch | 49k, 480 B | 44.5k, 144 B |
  | main | 20.9k, 576 B | 85k, 1232 B | 64.8k, 384 B |
  | now | 14.9k, 384 B | 59k, 928 B | 46k, ~370 B |

  Every call of `light_through` puts its ray queries and texture stages in place (some 6,000 lines),
  and `direct_light` had two (the second for Mario's shadow gone over to the game's), `light_along` two
  calls of `given_light_by`, and `cs_bounce` called `glow_light` and `given_light` each with a shadow
  ray of its own. They are one call each now, in a loop or a `Lighter` (`glow_light_to`,
  `given_light_to`, `shadowed`), the same maths in the same order. Side by side in one run
  (`SB4_PT_CYCLE=0,b0`, before in the `b` pipelines): direct 4.25 to 3.44, layer 1.54 to 1.39, bounce
  1.97 to 1.47 ms (1.5 ms of the card).
- **The materials** cost 0.28 ms now (direct 3.66 to 3.59, bounce 1.53 to 1.32 with them left out by
  the new debug value 524288, in one run), of 0.77 in main: the same code size.
- **Not found**: the shadow rays of what the camera sees took 1.1 ms of the pool's direct pass
  (3.66 with, 2.54 with what is seen through left out of them, debug 64) and the same on the card's
  slower days. A try that took the sheets that show a copy of the screen out of every ray but the layer's
  (a part and a mask of their own) changed none of it (the water's sheets that shade are not those), and
  was left out.
- **Development aids**: `SB4_PT_LAYER=1` says every 300 pictures how many pixels were traced again
  (words 4 to 15 of `layer_work` are for a shader's own counts, as the one that found the reasons
  above); debug value 524288 leaves the materials out. The build's two tests: `the_layers_list_has_room_for_every_pixel_it_may_pick` (the buffer's sizes and offsets, and that the shader's constants
  are trace.rs's).
- **Not tested**: Intel cards, Linux and macOS (NVIDIA: as it was merged; the new passes use nothing of AMD's; a
  workgroup's shared list, `atomicMax` and an indirect dispatch are plain Vulkan 1.3), HDR, FSR 4 with
  it; pictures against main by pixel count: the game's frames are not the same in two runs (Mario's
  pose, a Koopa, the splash differ by what the PC was doing: one build against itself, mean 0.09 to
  0.11 of 255 and 48 to 70 pixels more than 24 off in the pool, this branch against main 0.12 to 0.21
  and 47 to 330), so the edges were looked at in crops and not counted.

## Graphics API

The PC build renders with **Vulkan only**: no Direct3D, OpenGL or Metal path, and no API choice
in the settings. This applies to the game and the launcher.

- **Game renderer** (`crates/render`): Vulkan used directly through `ash`, not through a portability
  layer. GX uses framebuffer logic ops, which wgpu does not expose, and the uncapped framerate
  needs direct control of present modes (immediate / mailbox / FIFO) and frame pacing.
- **Baseline**: Vulkan 1.3 (dynamic rendering, synchronization2), with `logicOp`,
  `dualSrcBlend` and `samplerAnisotropy` required. This machine's driver reports Vulkan 1.4
  (RTX 5090).
- **Shaders**: one "uber" shader pair reads each draw's raw GX registers and decodes them the
  way the hardware does, so every material uses the same shaders and nothing is compiled while
  the game runs (no stutter). Written in WGSL and compiled ahead of time to SPIR-V with `naga`
  (pure Rust) by `tools/shaders`; the `.spv` is checked in next to the source. Pipelines vary
  by blend/logic-op state and primitive type, and are specialised per material in the
  background (see *Pipelines made for one material*).
- **Launcher**: egui drawn through eframe's wgpu renderer restricted to the Vulkan backend
  (`Backends::VULKAN`), so it never falls back to OpenGL or DirectX.
- **MSAA**: with 2×, 4× or 8× (the most the GPU offers up to the setting) the render target is
  multisampled; before a framebuffer copy, the screen or a dumped frame reads it, the region
  read (and a pixel around it) is resolved into single-sample images with a dynamic-rendering
  resolve (colour averaged, depth from sample zero).
- **Picture options** (Graphics page): MSAA is the only anti-aliasing offered (FXAA and SMAA
  were taken out on 14 December 2026, by the user's choice; a settings file that still has
  `post_aa` loads, the word left out), besides an upscaler's own. *Sharpening* (0 to 100) is
  contrast-adaptive sharpening after AMD's CAS, in the present pass, so on the picture shown
  only. It does not touch the framebuffer, so what the game copies back from it is as it was.
  *Render resolution* without an upscaler: a slider from 50% to 800% of the window's size in
  steps of 25%, which shows the size drawn (above 100% the game is drawn larger and shrunk to
  the window). A size named in a settings file from before, such as 720p, shows as the share it
  is and is kept until the slider moves. (This is pull request 46's, 19 December 2026; the user
  kept it over the list of 15 December, which read Native, 480p to 4320p and Custom.) With an
  upscaler see *Upscalers, motion vectors and Reflex*. *Preset*: Performance, Balanced, Quality (what a new settings file
  has) and Ultra (200%) set the render resolution, MSAA (off for Performance, which had FXAA
  until it was taken out), anisotropic filtering and HD textures together; nothing is stored for
  a preset, the settings that match one show it, and any other mix shows as Custom.
  *Graphics card*: by the name Vulkan gives it; unnamed, or named and not there, a discrete
  card before a built-in one, as before.
- **What the window is sent** (`gpu.rs`, `pick_format`): 8 bits a channel by default
  (`B8G8R8A8_UNORM`), 10 where the settings ask and the surface offers it
  (`A2B10G10R10_UNORM_PACK32`), and with HDR an HDR10 swapchain (the same format with the
  `HDR10_ST2084` colour space: PQ in BT.2020 primaries) or, where the surface offers only
  that, scRGB (`R16G16B16A16_SFLOAT`, `EXTENDED_SRGB_LINEAR`). The HDR colour spaces are listed
  through `VK_EXT_swapchain_colorspace`; `VK_EXT_hdr_metadata`, where the GPU has it, tells the
  screen the peak and paper-white settings. See *HDR*.
- **The present pass** (`shaders/present.wgsl`): the default picture is copied to the window
  with a blit, as before. With HDR, when the picture is sharpened, and to dither a 16-bit
  render target into an 8-bit window, a pass of its own puts it there instead.
- **Vsync** (`off` / `on` / `half`): `half` shows each picture for two refreshes, through
  `VK_KHR_present_wait` and the screen's refresh rate; where either is missing it is the frame
  cap at half the refresh rate (or 30). The wait holds the drawing thread until the picture
  before is on screen, so the processor and the graphics card take turns: that is the point
  of it (even pacing), not a fault.
- **Upscalers and Reflex**: see *Upscalers, motion vectors and Reflex*. An upscaler's kit can
  ask more of Vulkan, and only while it is chosen: XeSS its instance and device extensions and
  features (`VK_EXT_mutable_descriptor_type` and `shaderStorageImageWriteWithoutFormat` among
  them, as `libxess.dll` lists them), FSR the optional compute features its shaders use where
  the card has them (16-bit and 8-bit numbers, `VK_KHR_compute_shader_derivatives`), DLSS the
  instance and device extensions and Vulkan 1.2 and 1.3 features NVIDIA Streamline lists for it
  (`slGetFeatureRequirements`). Each is checked against what the system and card have: one
  that lacks any is drawn without the upscaler; nothing changes with no upscaler. With DLSS the
  swapchain's functions are taken through Streamline's `vkGetDeviceProcAddr` (its present hook);
  the rest of Vulkan is the game's own, through `vulkan-1.dll`.
- **Qualcomm's Adreno driver** (vendor ID `0x5143`; seen with driver 0676.53 on an Adreno 740,
  Android 13): it fails every graphics pipeline made from a SPIR-V module that holds more than
  one fragment entry point (`VK_ERROR_UNKNOWN` at `vkCreateGraphicsPipelines`: the other entries'
  input and output variables trip it, though they are not in the pipeline's interface), and
  every pixel shader that writes the sample mask beside dual-source colors. On a Qualcomm card
  with Qualcomm's own driver (or one that gives no driver ID; not Mesa's Turnip, which does not
  have these faults; `SB4_ONE_ENTRY_MODULES=1` or `0` forces it either way:
  `Gpu::one_entry_modules`) each pipeline gets a module cut to its own entry points
  (`crate::entry_split`: the entries asked for, the functions they reach, the input and output
  variables their interfaces list, and the names and decorations of what is kept; `spirv-val`
  passes all 94 vertex and pixel pairs of the uber shaders and the copy shader), and alpha-tested
  edges keep the console's hard cut instead of the samples' (`Gpu::mask_with_dual_source`). Every
  other GPU builds as before. The swapchain also takes `INHERIT` composite alpha where `OPAQUE`
  is not offered (Android's surfaces offer only that).

## HDR

Display, HDR in the settings (`[display] hdr`), where Windows has HDR on for the window's screen
(asked through the display configuration API, `crates/look/src/hdr.rs`; where it has not, the
picture is SDR and the menu says why). Not in a VR headset, whose images are 8-bit.

**Where brightness above paper white comes from.** The game's picture is a display signal:
gamma-encoded colours with white as the top. Every material is held to white by the hardware
(each TEV stage clamps), so no surface is brighter than white, and none is made so here. What
passes white is what the console cuts off: the sums of the game's own blending. The game draws
glows, sparkles, flames, magic and its bloom by adding light to what is already in the
framebuffer, and on the console, as in the 8-bit picture here, the sum stops at white. With
HDR the render target keeps the sum (`renderer.rs`, `Color::Hdr`), and the output pass shows
it, the world and the interface each in its own way (`hdr::Tone`):

- **The world** (the 3D scene, its sky and its effects) is shown by a midpoint: at 1.00 its
  white is HDR's reference white, 203 nits (ITU-R BT.2408), and its middle grey 37; everything
  scales with it. Automatic (0, the default since settings version 4) puts the world's white at
  paper white, as the picture is without HDR: at 1.00 under a 480-nit Windows white the world
  had looked dimmer than its own HUD and than SDR, which is why a player set 2.00 by hand (a
  version 3 file's 1.00 was everyone's default and becomes automatic; any other value stays).
  Its colours are the console's: what is darker than half of white is shown as
  it is, nit for nit. From there up the highlights setting raises luminance smoothly (white by
  a quarter of its strength, so to 1.4 times at the default 40 % and to twice at 100 %) and the
  light the game adds over white goes on up from there, all three channels by the same factor,
  so hue and saturation stay; a screen with little room over the world's white is raised less,
  or not at all. How bright a colour counts as is the larger of its luminance and three
  quarters of its brightest channel (`highlight_key`): by luminance alone a pure red is a fifth
  of white and a pure blue a fourteenth, so lava, fire, magic and blue sparkles were never
  raised and coloured scenes looked as flat as SDR. The shadows setting (`hdr_black_level`, -50
  to 50) bends the world's darks below a tenth of white's light by a power of how deep they
  are (`Tone::toe`): black stays black, the curve meets the rest at the same slope, and 0 is
  the console's. Then the brightest channel is eased into max brightness, the others in
  proportion: nothing is ever brighter than that, by the output code itself.
- **The interface** (the game's HUD, menus, text and fades, and the port's own) is shown as an
  SDR screen shows it, with white at paper white, and never raised.

Raising the whole finished picture was decided against: it brightens the HUD's lettering, white
paper and clouds as much as a sun. The interface is kept apart so that only the world is, and
the highlights setting says how much.

- **The interface's coverage** (`Renderer::hud_kinds`, `fs_cover` in `uber.wgsl`, `cover_at` in
  `present.wgsl`): the game draws each picture in one order, seen in every scene looked at (title,
  file select, the hub, the world map, dark, bright and snowy galaxies, the pause menu): a flat
  backdrop, the world in perspective (with screen effects among it, which are flat but read copies
  of the framebuffer, or blend as no interface does), then its interface, flat. So a flat draw that
  comes after the last of the picture's draws in perspective, writes colour, reads no framebuffer
  copy and blends as the interface does (solid, over by alpha, or added) is the interface; a picture
  with nothing drawn in perspective, nor from a copy of the framebuffer (which shows the world too),
  is all interface (`mark_interface`). The frame's list of draws is known before it is drawn, so
  this is worked out first. Each such draw is drawn a second time writing no colour but how much of
  each pixel it covers (by its alpha, or the light it adds) into a storage buffer, a word for each 2
  by 2 pixels; the most of all draws stays (an atomic maximum, so their order does not matter). Each
  mark carries the number of the picture it is for, above its amount, so a newer picture's always
  wins and an older one's counts for nothing: the buffer is emptied only when it is made and when
  the numbers run out. The number is among the words written anew for each picture, beside its
  jitter, not in the draws' push constants, which are kept for several pictures (`SceneKey`); those
  have only how many times the marks so far were dropped (by a clear, or as a picture was shown),
  and `KeptScene` how far on that was. Each frame in flight has a buffer of its own, free once its slot is, so no
  frame's marks wait for the one before to be shown. The HUD lays panes over the whole screen, all
  but clear, so a quad over all of its viewport, where that shows over at least half the picture
  (`is_pane`, worked out from its corners), is marked half as large, a pixel for each word, its
  edges taken out to whole pixels there; everything else is marked in full, as lines a pixel wide
  and the edges of letters would fall between such pixels. All of it, marking and reading, takes
  about 0.1 ms a picture at 3424 by 1346 on an RX 7900 XT (measured: 468 pictures a second become
  447 in play, 551 become 525 in a fly-in). The output pass mixes the two kinds of light by the most
  of the words its signal was read from (`cover_reach`: one where the picture is shown as large as
  it is; those around it where it is scaled, sharpened, made by an upscaler or has its lines mixed),
  so that the interface's edges are never raised. A transparent margin covers nothing, so there is
  no box of unraised world around a HUD element. Without `fragmentStoresAndAtomics` (no card this
  runs on is known to lack it) or where there is no room for the buffers, a picture with any world
  in it is shown as the world, its interface with it.
  `SB4_HDR_DEBUG=hud` tints the interface magenta; `SB4_HDR_HUD=off` turns the coverage off.

- **The render target** is `R16G16B16A16_UNORM` whose colour channels hold the signal divided
  by 8 (`hdr::HEADROOM`; alpha is not divided, the game uses it as data). A normalised format,
  not a float one: sums stop at its top and differences at zero as the console's do
  (subtractive blending, which the game's shadows use, would go negative in a float target and
  darken what is added later), destination alpha stays within 0 to 1, and GX's logic
  operations still apply. A signal of 8 is 97 times paper white through the display's gamma,
  more than any peak over any paper white; 13 bits are left for the range up to white.
- **Blending** (`Builder::build`, `hdr_out_scale`, `outputs` in `uber.wgsl`): a draw writes its
  colour divided by 8, so sums and alpha blends come out as on the console, only without the
  cut at white. A draw whose colour is multiplied by the framebuffer's (source factor
  "destination colour") writes it undivided, the framebuffer's being divided already; where the
  source's colour is the destination's factor, the shader's second blend output gives it
  undivided (`SRC1_COLOR`; that output's alpha is the blending alpha, as before). The one blend
  that cannot be had exactly is a source factor of one minus the destination's colour, which no
  draw seen in the game uses.
- **What may pass white, and what may not** (`Renderer::draw`): a draw that adds its colour to
  the picture (blend factors one and one, or source alpha and one) passes white when it is
  drawn in perspective (light in the 3D scene) or reads a copy of the framebuffer (an effect
  made of the picture itself: the game's bloom). Any other flat draw that adds is the HUD's or
  a screen effect's, and stops at white as on the console: the title's fade to white is
  additive layout panes, and unclipped it was a full-screen flash at the screen's peak
  (measured: 1,000 nits over the whole picture; now 480, paper white). Such a draw is followed
  by a second pass of the same shape that writes a ceiling with the `MIN` blend operation: the
  top of the range where the draw added nothing, white where it added a sixteenth of white or
  more.
- **Framebuffer copies** are kept as 16-bit textures in the same encoding (`copy.wgsl`,
  `copy_gain`): the copy is made of the colour up to white in the copy's format, as the console
  makes it, and what the picture held over white is put back on it (a channel for the colour
  formats, the brightness for the intensity ones; alpha and the two-channel formats, read as
  data, not at all; depth copies are the depth's bytes as ever). A draw that reads such a copy
  runs its TEV stages on the colour up to white and puts the rest back on what it writes
  (`sampled_gain`, `hdr_gain` in `uber.wgsl`), so a picture drawn back from a copy (heat haze,
  the paused screen, a wipe) keeps its highlights. A copy handed back to the game's memory is
  the console's 8 bits.
- **The glow setting** (`hdr_glow`, 100 to 400 %): how much light the light added in the 3D
  scene is (the signal it is drawn with is multiplied by the 2.2th root). 100 %, the default,
  is as the game draws it; more is a taste, not the game's.
- **The output pass** (`present.wgsl`, the arithmetic again in `crates/render/src/hdr.rs`, which
  the tests check): signal to light with gamma 2.2 (a television's; the sRGB curve Windows
  decodes SDR programs with is what makes their blacks grey in HDR), so black is no light at
  all; the saturation setting, which moves colours away from grey at the same luminance as far
  as no channel goes below 0; then the world's and the interface's light as above, mixed by the
  coverage; then BT.2020 and PQ (HDR10), dithered to 10 bits (a step either way, less within
  half a step of black so it adds no light there on average; not past the peak's code), or
  divided by 80 (scRGB, held to the peak too). The metadata the screen is given says the peak as
  both its mastering and content maximum, which is true, the primaries of the signal sent, and
  as the frame average (MaxFALL) the brighter whites, at most what the screen says it sustains
  over the whole picture (DXGI's full-frame luminance, not below 203): told of more, a screen
  that tone-maps dims everything to make room. New brightness settings reach the present pass
  at once but the screen only once they have stayed the same for 250 ms (`METADATA_SETTLE`), and
  kept scenes are recorded again only for a new glow, the one setting recorded into them: a
  slider dragged in the calibration had sent the metadata, and recorded every kept scene again,
  at each step.
- **The interface** (the settings menu, the FPS counter and panel) is drawn into an 8-bit layer
  of its own, as the SDR picture it always was, and laid over the game in the signal's own
  units before the light is worked out: it looks as it does without HDR, dims the game under
  the menu as it does without HDR, and its white is paper white. The title bar of a framed
  window is a window of Windows' own, shown at Windows' SDR brightness, which is what
  "automatic" paper white is, so the two agree unless paper white is set by hand.
- **Settings** (`[display]`): `hdr`; `hdr_signal` (`"hdr10"`, or `"scrgb"` for a screen or driver
  that shows HDR10 wrongly: the same light either way); `hdr_peak` (max brightness: 0,
  automatic, is what the screen says it shows, from DXGI, where its EDID or Windows' HDR
  Calibration app says so; else 200 to 4000 nits); `hdr_paper_white` (0: automatic, as bright
  as Windows shows its own windows on that screen; else 80 to 500 nits); `hdr_midpoint` (10 to
  300 hundredths, 0 automatic); `hdr_highlights` and `hdr_saturation` (0 to 100 %); `hdr_glow`;
  `hdr_black_level` (the shadows, -50 to 50 hundredths). HDR and the
  signal change at the next start (the render target and every pipeline are made for one
  format); the rest changes at once, HDR on or not, and while the game runs, automatic values
  follow Windows and the screen the window is on (asked once a second on a thread of its own).
  A version 2 file's peak of 1000 was written for everyone, never chosen, and becomes automatic.
  What Windows says (peak, full-frame, SDR white) is in the log with what it came to.
- **Calibration** (Display, Calibrate HDR; `settings::draw_calibration`), always there to open,
  its settings always there to change: a panel down the left in four steps, with the game's own
  picture beside it (the settings page is not drawn under it, and nothing dims the picture).
  Each step has Back (Close on the first; the B button too), Reset (that step's settings to
  their defaults) and Next (Done on the last). 1, max brightness: a box at the top of the HDR
  signal (10,000 nits, brighter than any screen) with a star as bright as the setting, which
  cannot be seen while the setting is above what the screen shows, and what Windows says of the
  screen. 2, paper white: a box of the interface's white beside one of Windows' own. 3, shadows:
  five of the game's stars on the world's black, at 0.02 to 0.11 of the signal shown as the world
  is (all seen on a screen that shows the console's darks, the first only just). 4, the world:
  midpoint, highlights, saturation, glow and Compare, which shows the left half of the picture
  as without HDR (all of it as the interface is: white at paper white, nothing over it) beside
  the right half in HDR. The test pictures are patches of the page whose brightness the output
  pass replaces with the levels asked for; Compare is mode bit 14 with patch 1's rectangle, and
  the shadows setting rides in mode bits 16-23, so the push constants stay at 128 bytes, what
  every Vulkan device takes. Where the picture is not in HDR they mean nothing, and the page says why
  instead of what to do with them. In the game the F2 menu opens it over the
  picture; the launcher, whose own window is not HDR, starts the game with `--hdr-calibration`,
  which runs the game silent and deaf under it, not held, so the title screen (sky, clouds, the
  logo, a passing planet; reached by frame 450 with no press) is what it is seen on, and ends
  the program when it is closed. `SB4_CALIBRATION_STEP=<1-4>[c]` opens it on a step (`c`:
  compared).
- **Not done, from the 15 December review** (hypotheses, untested): the upscalers get the HDR
  target as it is, the signal over 8 (DLSS SR told it is not HDR, so it sees white at 0.125;
  Ray Reconstruction told it is, but given a gamma-encoded signal, not light); and frame
  generation is given the finished picture with the HUD in it, no HUD-less or interface buffer.
  Both want a comparison of dumped pictures before anything is changed.
- **10-bit colour without HDR** (`color_depth = "10"`): the render target is the 16-bit one
  with nothing divided, so nothing is rounded to 8 bits between one blend and the next, shown
  through a 10-bit swapchain where the surface offers one (dithered to 8 bits where it does
  not). Off by default: the default picture is the console's bit for bit.
- **Measured** (RX 7900 XT, a screen that says 1000 nits, Windows' SDR white at 240; every 300th
  frame of the title, the file select, the hub and six galaxies, dark (GhostConveyorGalaxy,
  TeresaLabyrinthGalaxy), dim (HoneyBeeVillageGalaxy), bright (WhiteSnowGalaxy,
  CloudGardenGalaxy) and fiery (KachikochiLavaGalaxy), against the same frames with HDR off):
  the brightest value sent was 999 nits; black is 0; the HUD's white is 240 and the world's
  darker colours are the SDR frame's light at 203 (ratio 1.00) and saturation (0.98 to 1.01 of
  it); raised highlights keep theirs (1.00); the title's fade to white is 240 nits; the
  calibration's patches read 10,000, 999, 240, 0 and 0.28 nits. Earlier (RTX 5090, 480 nits SDR
  white; dumped frames are the swapchain image read back, written as 16-bit PNGs marked
  PQ/BT.2020 with a `cICP` chunk), before the world and the interface were told apart: the HDR10 swapchain is `A2B10G10R10_UNORM_PACK32`; the validation layer is silent
  through the title, a level, the menu, the FPS panel and the calibration; with HDR off, 25
  dumped frames from the logos to the file select are the unchanged build's pixel for pixel;
  with HDR on, a file-select frame is the SDR frame's signal to 0.4 to 1.0 of 255 a channel on
  average with no bias (the 10-bit signal's own steps and dither); the calibration's patches
  read 10,000, 999 (set: 1,000), 477 (480) and 0.66 nits; the title's fade to white is 480
  nits over the whole picture; in the first galaxy 0.2 to 3 % of a frame is over paper white
  (the sling stars' trails, Kamek's magic, the volcano's glow), up to the peak.
- **Not seen by eye**: everything above was read from dumped frames. How it looks on an HDR
  screen (whether the highlights suit at 40 %, the calibration's patches) is for the player to
  judge.

## Upscalers, motion vectors and Reflex

- **Own FSR** (`crates/render/src/fsr3.rs`, `shaders/fsr.wgsl`, `fsr.spv`/`fsr16.spv`): AMD's FSR 3.1
  upscaler passes (FidelityFX SDK 1.1.4, MIT; its notice is in the shader) as compute passes the
  renderer runs itself: prepare inputs (dilated depth and motion, previous nearest depth in a
  storage buffer, farthest depth, luma), farthest depth at half size, the shading change pyramid
  (three levels in one workgroup, no atomic counter) and pass, reactivity (disocclusion, motion
  divergence, accumulation count, thin-feature locks), luma instability, accumulate (Lanczos
  upsample, Lanczos history reprojection, variance box, locks) and RCAS (off; the present pass sharpens, as with
  the kit; `SB4_FSR_RCAS=<0 to 1>` turns it on). Left out, as the kit is given exposure 1: auto exposure
  and its luminance pyramid. The picture is the game's gamma encoded signal: made linear on load and
  encoded again on output. It is used for FSR where AMD's program is not there (Linux, macOS, Windows
  without the kit) or with `SB4_FSR_OWN=1`; the output is written by compute shaders in the
  format of the picture (8 bits, or the 16-bit floats of the kit's output image, two builds of the
  shader by `OUT16`). It needs `shaderStorageImageExtendedFormats` and every working image's format as a storage and
  sampled image (`fsr3::runs_here`); where the card lacks either, the log says so, the game is drawn at the window's own size
  (not smaller and stretched) and the game's own menu does not offer FSR, with a note of its own. (The launcher, which does
  not know the card, offers it always.) Not run on a card that lacks it: no such card here.
  Measured on the RX 7900 XT against AMD's program, same scenes and settings (1720x720, Quality):
  mean difference 0.7 to 1.3 levels of 255 (PSNR 33 to 40 dB), change from picture to picture
  equal within 5% (still and moving, SDR, HDR10, with and without path tracing); in HDR 0.38
  levels of 255. Cost (3440x1440 window, hub, every picture through the upscaler, `-x`, the card's median time a
  picture, two runs each): own 1.22 and 1.70 ms, AMD's 1.24 and 1.62 ms: the same within the runs' noise.
  A 1280x800 window starts and draws (the Steam Deck's size; not its GPU). Not measured: Linux, macOS, an NVIDIA or Intel card, the Steam Deck.

**Where it stands (2026-12-15):** AMD FSR 3.1 (the upscaler program reports 3.1.6), Intel
XeSS (SDK 3.0.2, its program reporting 2.0.2) and NVIDIA DLSS super resolution and DLAA
(through NVIDIA Streamline 2.14.16) are bound and run on Vulkan, each from its kit, which
`sb4 build` fetches; the Graphics page offers each where its kit was fetched (DLSS where an
NVIDIA card is there too). AMD FSR 3 frame generation is bound too (*Frame generation* below).
With no upscaler the default picture is drawn as before.

- **What an upscaler is given** (`crates/render/src/upscale.rs`), at the display copy
  (`Command::Present`) of a game picture shown on the window, copied out at the size of the
  copy's region: the picture (after the copy's own filter and gamma), depth (0 near to 1 far,
  as the hardware has it), motion vectors and a mask of where not to trust the pictures before;
  and the picture's jitter, the camera (near, far and vertical field of view, out of the last
  solid perspective draw's projection), the time since the picture before, and whether to
  forget the pictures before. What it makes, the size of the window's picture, is shown as the
  picture is otherwise (the present pass, sharpening included, or a blit).
- **While one is on**: the render target is the window's picture divided by the quality's
  ratio (Native 1, Quality 1.5, Balanced 1.7, Performance 2, Ultra Performance 3), with one
  sample; MSAA is left off, the upscaler being the anti-aliasing. Not in a VR
  headset. What the game copies back from the framebuffer is of the smaller picture, as with a
  lower internal resolution.
  The drawn size is the shown one over the ratio rounded up to whole pixels (`efb_scale`,
  `whole`): XeSS refuses a picture a pixel short of it, and did at most window sizes (1141x449
  for 1712x673), which left the picture only stretched.
- **How often a kit runs** (`Upscale::plan`). A kit's work takes as long as the game's whole
  picture: on a Radeon RX 7900 XT at 3424x1346, FSR 3.1 0.64 ms and XeSS 1.35 ms, where the game
  takes 1.03 ms with 4x MSAA. Uncapped, pictures come several times as often as the screen shows
  one, so a kit makes one and a half for each refresh of the screen, and a picture between two of
  those is the last of them moved to where things are now, by the motion vectors it was drawn with
  (`crates/render/src/moved.rs`, `shaders/moved.wgsl`): the movement of the nearest of the four drawn
  pixels round a shown one, the last picture read there through a Catmull-Rom filter, and the colour
  kept near those drawn now, so what has changed is not a ghost; what has come into sight is told by
  the last picture's depth (eighth pass). That takes
  0.05 ms or less (an RTX 5090 at 1080p; 0.23 ms for 3424x1346 on a Radeon RX 7900 XT, the card of the
  hub's pictures between on 17 December). By 20 December the pass read twice as many places a pixel
  (particles, what has changed since, the size then: 0.50 ms there, a fifth of the card's time of
  every picture shown between), because it asked for all of them at every pixel. Now what each tells is
  read only where it can matter (the particles' places where a particle is, the wide depth and the
  slant where the depth is far enough off to be another thing, what has changed round it where the
  colour is past those drawn): the same pictures, to the bit, and 0.30 ms (hub, path tracing off,
  `SB4_UPSCALE_TIMER`; the card reads textures at about a fetch a clock, so the pass costs what it
  fetches). Motion vectors are from the kit's last picture then, not from the last one shown
  (`Renderer::upscaled_last`), for its own next picture too, and a picture between has no jitter.
  Where each picture is far enough from the one before (a frame cap, vsync, interpolation off) the
  kit makes them all, as it does while frames are dumped; `SB4_UPSCALE_EVERY=<n>` has every nth
  picture go through it whatever the time. DLSS makes every picture: this has not been tried with it.
  Water, looked at for flicker with `--dump-between 3` and `SB4_UPSCALE_EVERY=4` (Starshine Beach's
  shore and Cosmic Cove's pool, Mario still in them; the mean change between pictures, of 255, and the
  share of pixels that jump and jump back): with FSR the picture the kit makes differs by 0.35 from the
  moved one before it, where the moved ones differ by 0.07 from each other (HDR10: 0.45 against 0.05),
  most in the pool, its walls and what swims in it; with the light traced, shadows of things that
  move step the same way (a moved picture is lit by the last light traced). It is what the motion
  vectors do not carry (a texture scrolling over a surface, a shadow's caster moving) arriving
  in the kit's pictures: its own steps, at its rate. Taking a fifth of the difference between what is
  drawn and what the moved picture shows into the moved pictures, or all of it, or holding their colours
  nearer to those drawn (no room past the nine pixels'), only moved the step to the pictures beside
  it, or made them noisier (pixels that jump and jump back, four times as many). Left as it is.
  A second cause was found swimming on Starshine Beach's open sea (second round, path tracing): the
  shadow rays of the layer seen through began a hair from the sheet, and the sheets of the sea, its
  shallows and its foam, and the sea floor, lie a few units apart, so which of them a ray met
  followed the waves and the camera: a pale patch with a ragged edge that changed shape from picture
  to picture (not in raster, nor with `SB4_PT_DEBUG=16`, which leaves the layer out; gone with its
  shadow rays off). `LAYER_CLEARANCE` in `pathtrace.wgsl` starts them 32 offsets out (40 units at
  3000 from the camera). In the patch's region (400x200 pixels), FSR with path tracing, 183 pictures
  as shown: 0.78% of pixels jumping by over 12 before, 0.23% after; up and back 0.035% before, 0.010%
  after; the whole picture's figures barely move (0.068% and 0.063%), as the patch is faint (10 to 20
  of 255) and small.
  The third and the plainest (17 December), seen only with the pictures side by side at full size: **the
  white glints**. The game cuts them, and the pale patches round them, out of two patterns that slide
  over each other with the alpha test (below 40 or above 160 of 255, joined by "one of the two"), so
  they are another shape each frame, with edges a pixel hard. They are mixed in, so the upscalers were
  told nothing of them, and took the last picture's glint for detail of this one: in Cosmic Cove's
  pool every glint was torn, with ragged edges, gaps and leftover lines, other ones each picture. Now
  (`cuts_softly`, with MSAA or an upscaler on; the plain picture keeps the console's edges) such a draw
  fades across the cut over one of the console's pixels (`soft_cut` in `uber.wgsl`), and is drawn once
  more into the upscaler's mask, over a little more than it covers, so that where a glint was a
  picture ago is not trusted either (mode 4 of `motion_out`). They are whole, as without an upscaler:
  160 pictures swimming at 3424x1346 with FSR and path tracing, pixels off the pictures before and
  after, in ten thousandths: 37 in the game's own picture, 15 now (11 with them torn, as a torn one
  is fainter). That there are so many of them is the game's: drawn at the console's size the pool
  has the same ones. The easy way to that pool: `--stage StarCreekGalaxy:1@f1400 --stick 0,1@f2900`.
  And what shallow, bright water reflects (the palm and the flowers on Starshine Beach's islands) was
  added to its colour, and came out as white cut-outs along the shore: it counts as far as there is
  room to white now (`traced_light`), which on dark water is all of it.
  Which draws are cut softly (a sweep of 52 galaxies and the hub, 18 December): the glints' pattern
  (test `below 40 or above 160`, in every level with water), foam and spray at shores, the game's flames and smoke
  (`above 0`, no visible change), and a few alpha-cut mixed layers (`above 32`); looked at with the soft cut
  on and off at 3440x1440 with MSAA, none came out worse. The pass that marks them for the upscaler is of a
  pipeline made ahead of time for the blends that add by alpha, too (`has_motion_pass`).
- **FSR's version**: FidelityFX takes the newest upscaler the card can run unless asked for
  another, which on recent Radeons is FSR 4, a network: 3.9 ms a picture on an RX 7900 XT (the game
  fell from 663 to 178 frames a second). `Upscaler::Fsr` asks for 3.1 by name (`Ffx::versions`) and
  `Upscaler::Fsr4` for 4.x (see *FSR 4* below); `SB4_FSR=<start of a version>` asks for another whatever the
  setting says, `SB4_FSR_SET=<key>=<value>,...` sets its settings.
- **FSR 4** (`upscaler = "fsr4"`, "AMD FSR 4" in the lists; FSR 4.1.2 of FidelityFX SDK 2.4.0, Vulkan, Windows):
  the same kit as FSR 3.1, nothing more to fetch. It was never offered because FidelityFX tells which
  upscalers there are by the device it is asked about, and `QueryVersions.device` was left empty: the answer
  had 3.1.6 and 2.3.4 and no 4.1.2 (`[render] FSR: FidelityFX has 4.1.2, 3.1.6, 2.3.4` in the log with the device; Linux's library, SDK
  1.1.4, takes none and has one version). AMD names the Radeon RX 6000 series and newer; here it ran on an RX 7900 XT and on nothing else
  (no other Radeon, and no Intel or NVIDIA card, where it is the fall back below). The launcher offers it with AMD's kit
  and a Radeon RX 6000 or newer in the card names (`settings::may_run_fsr4`: of the processors' own graphics only those
  AMD names, 880M, 890M and 8040S to 8060S, and not the RX 500 and 5000); the game's menu says the same by the names Vulkan gives. Where the card or its driver
  has none, the kit's FSR 3.1 runs: the log says "FSR 4 was asked for, and this graphics card or its driver has none"
  and the page puts `FSR4_CARD_NOTE` under the row (`Renderer::lacks_fsr4`, `SettingsMenu::fsr4_falls_back`); with no kit at all, which is always so on
  Linux and macOS, the game's own FSR 3.1 passes run (the log: "AMD's program for it is not there"; the page: `FSR4_MISSING_NOTE`). Chosen and not offered, FSR 4 stays what the file says, the row's list keeps it so that it can be put
  back to Off, and the rows under it are FSR 3.1's (`Kits::stands_in`: render resolution list, no MSAA, sharpening, FSR 3 frame generation),
  never "kit not fetched". `SB4_FSR=3.1` with `upscaler = "fsr4"` makes the fall back happen on a Radeon. The counter says "FSR 4  2283x898 to 3424x1346".
  What it costs (3424x1346 window, RX 7900 XT, card to itself, `SB4_UPSCALE_TIMER`, median of the card's time for the upscaler, Big Tree Galaxy, path
  tracing on, one run each, 20 December): Native 3.43 ms, Quality 3.26, Performance 2.96, Ultra performance 3.11, against FSR 3.1's 0.51 at Quality (2.7 ms more);
  HDR10 3.33, scRGB 3.33, with FSR 3 frame generation 3.37.
  It hardly follows the size drawn (1142x449 to 3424x1346 all between 3.0 and 3.5 ms), so the smaller steps save the tracer's time and
  not the upscaler's. It is
  the anti-aliasing, as FSR 3.1 is, and goes with FSR 3 frame generation. The kit's stamp text (`crates/kits`) still says
  "FSR 3.1 upscaling and FSR 3 frame generation": it is compared word for word, and changing it would have every player fetch the 73 MB again.
- **What FSR 4 is given, and its noise (20 December, evening)**. Checked against AMD's guide for SDK 2.4.0
  (`ffx.rs`, `upscale.rs`), item by item:
  - *Colour*: SDR is the console's gamma-coded picture, told as sRGB (`ENABLE_NON_LINEAR_COLORSPACE` at creation,
    `NON_LINEAR_COLOR_SRGB` at each dispatch): true. HDR was not: the render target holds the signal divided by eight, which
    FSR 4 was told was sRGB, so white arrived at a seventieth of its brightness and `ENABLE_HIGH_DYNAMIC_RANGE` was never
    set. Now FSR 4 in HDR is given linear light (white 1, highlights up to 97, `Context::linear`) with the HDR flag and no
    non-linear flags: a compute pass makes it from the render target's picture, another brings the kit's picture back to
    the signal divided by eight in place (`linear.rs`, `shaders/linear.wgsl`), so the pictures between two of the kit's, the
    interface and the present pass see what they saw. FSR 3.1, XeSS, DLSS, SDR and the stretch are untouched (they take
    the gamma picture as it is); `SB4_FSR4_SRGB=1` gives FSR 4 the old input to compare. Exposure 1, pre-exposure 1, no auto
    exposure, as before (a larger exposure on the old input did not help).
  - *Depth* 0 near to 1 far with the camera's near, far and field of view out of the projection, motion in render-target
    pixels from here to where it was, jitter as drawn with the picture's content shifted by it, phases ceil(8 n^2), mip bias
    log2(render/display) - 1: as the guide says. The jitter's sign was tried both ways (wrong: a still hub picture changes
    2.8 times as many pixels by over 4/255 and 8 times by over 8), a fixed frame time and a mip bias half a level coarser
    changed nothing. Depth is not inverted: with near 10 and far 100000 the 32-bit float's step at 1000 units is 0.006
    units, far finer than a surface needs, so it was left.
  - *The mask* is given as FSR 3.1 has it. FSR 4 needs none; with none at all the pool's and the hub's pictures were the same to
    three digits, so it is left (the pictures between two of the kit's still need it).
  - *Measured* (3424x1346 Quality, path tracing on and off, 32 consecutive game frames of a still hub, per-pixel deviation over
    the pixels the no-upscaler picture holds still): FSR 4 moves fine detail (the flower ring, the compass inlay, the far sea)
    about six times as often over 4/255 as FSR 3.1 (0.66% against 0.11% of pixels with no tracer, 0.48% against 0.10% with it)
    and is much closer to the native picture (mean difference 0.97 against 1.40 of 255); it is the detail's own variation under
    jitter, not noise: no setting changed it. In motion (Mario running, the pool, Freezy Flake) the second difference between
    consecutive pictures and the share of up-and-back pixels are those of FSR 3.1 within a tenth.
    The pictures between two of the kit's are as sharp as the kit's own (Laplacian within 3%), so nothing pulses.
  - *What stands still is steadied* (`steady.rs`, `shaders/steady.wgsl`): right as each picture is, that detail flickered to the
    eye. Where nothing moves (under a third of a shown pixel, for the four drawn pixels round it), the mask trusts the pictures
    before, and a pixel is within 14 of 255 of what it was, up to 0.85 of what it was is kept, less the more it changed; anywhere
    else the network's picture is as it is, and what moves is never read from another place, which would blur it. From one
    picture to the next, over the pixels of the still hub that hold still with no upscaler: 0.24 of 255 on average and 3.0 for the
    hundredth that changes most before, 0.10 and 1.3 after (FSR 3.1: 0.15 and 1.2); as sharp as before, and no trails behind Mario
    running or the gulls (looked at enlarged). `SB4_FSR4_STEADY=0` leaves it out.
- **A window being dragged** has a new size each picture, and FSR takes 70 to 130 ms to be made for
  one: the picture is stretched until a size has stayed for 150 ms (`Upscale::settled`).
- **Jitter**: Halton (2, 3) less half a pixel, ceil(8 × ratio²) pictures before it comes round
  (8 to 72), added in the vertex shader as a shift in clip space, so every draw of the picture
  has it, flat ones too. It is among the words written anew for each picture, not in the draws'
  push constants, as those are kept for several pictures (see *Fourth pass*).
- **Motion vectors** (`motion_out` in `uber.wgsl`; beside the colour, a second attachment
  `R16G16_SFLOAT`, motion in render-target pixels from here to where it was, and a third
  `R8_UNORM`, the mask). Per draw (`Renderer::draw`):
  - a solid draw in perspective writes its own motion: where its vertices are, against where
    they were in the picture shown before (the same draw's matrices then); mask 0, but 0.95 for a
    draw that is new or jumped between the two game frames (`DrawJobs::alone`; Mario in a spin
    turns by more than is blended), as it was not where its motion says: told that it stood
    still, the kits smeared it;
  - a solid flat draw (not of the picture itself) writes none; mask 0;
  - the interface, flat and blended over the scene with alpha (not drawn from a framebuffer
    copy), writes none and mask 1, as much as it covers. These draws blend with the shader's
    second output (dual-source blending), which allows no other outputs, so each is drawn again
    for its motion alone, with depth compared for equality and not written, as the HDR ceiling
    pass is;
  - anything else (blended in perspective, logic operations, the picture drawn back from a
    copy, an effect added on) leaves what is there, so it moves with what it lies on.
  Both are cleared (no motion, full trust) as a frame begins and with each colour clear. What is
  solid writes them without blending, and what leaves them alone has their writing masked off
  (`motion_mode`, `MOTION_SOLID`, `MOTION_LEFT`, `MOTION_PASS`).
  The game draws its interface into the same picture as the scene, so, drawn there, it is upscaled
  with it (the mask tells the upscaler to take it as it is now) and shifted by the jitter with it.
  Where it can be it is drawn over the upscaled picture instead (next).
- **The interface over the upscaled picture** (`Split`, `split_run`, `Renderer::draw_over`): the
  jittered, upscaled interface smeared and shimmered (text prompts flickered), however the mask
  was set. Where the picture is shown on the window through a kit (or the stretch stand-in), the
  draws `mark_interface` takes for the interface (HDR's list, worked out for the upscaler too:
  `hud_kinds`) are left out of the scene's pass and drawn after the upscaler, in a pass of their
  own over the picture it made, at the shown size: viewport and scissor scaled to it (a console
  pixel is as many of its pixels as it is wide over the console picture), one sample, no motion
  vectors (the pipelines are those of a draw with no upscaler, made ahead too), no jitter, and
  textures with no upscaler bias, so their level of detail is the shown size's own. The
  upscaler's picture is copied first into an image of its own for the frame slot (the kit's own
  stays what pictures between are made of; one image for all pictures would have each wait for
  the one before to be shown), which is what the interface is drawn on and the present pass
  shows; for a picture between two of the kit's it is `Upscale::moved`, where it was made.
  - *Which pictures*: `split_run` (tests in `renderer.rs`) takes the first picture of a frame
    when its interface is a run of draws up to where it is shown, with no draw the game marked as
    interface left before it, no copy of the framebuffer or pixel the game reads back after the
    run's first draw (they would be of a picture without it), and a display copy that leaves the
    picture as it is (no filter or gamma). Draws held against depth (the game draws the pointer
    and some HUD models so) go over it where the run first writes depth over all the picture
    with a flat draw of a z texture (`Fills`), which is drawn again with them on a depth
    attachment of the shown size. Any other picture has its interface drawn with the scene as
    before, per picture: where it must, as the run is not at the picture's end (a draw that gives
    its own depth, a copy after the interface) and while the upscaler has no picture of the
    shown size to draw on (a first picture, a new size). A scene kept for pictures between two
    game frames is made without the interface's draws, the choice being a part of its key; the
    draws are recorded apart as well (`KeptUi`, a secondary command buffer run inside the pass
    over the picture), for the pictures drawn alike, and read each picture's own words from the
    GPU's memory, so they move between game frames as before (recorded for each picture, they
    cost the render thread about a third as much again as the scene). Should the upscaler give
    no picture after all, they are drawn into the render target at that point.
  - *HDR*: the coverage marks (`hud_cover`) of such a picture are made at the shown size, in the
    same buffers (made large enough for either; `Cover::stride` tells the present pass which
    size a picture's marks are at), and the present pass reads them without the margin an
    upscaler's reading needed.
  - `SB4_UI_SPLIT=off` draws the interface with the scene as before (to compare).
  - **Measured** (RX 7900 XT, FSR Quality, 1280x720 window, the game's own frames dumped one after
    another: how much a pixel changes from one picture to the next, in 8-bit levels, on the
    pixels of the interface's lettering and the one around each; a still scene, so what is left is
    the jitter's doing and the scene's own motion). The hub's HUD over 71 pictures (life meter,
    coin and star counts, star count top left, lives bottom left): before 8.33, 6.01, 9.98,
    2.99; after 0.014, 0.91, 1.77, 0.72; with no upscaler 0.014, 0.91, 1.77, 0.70. In HDR 5.09,
    4.57, 6.74, 2.31 -> 0.006, 0.71, 1.22, 0.57 (no upscaler 0.006, 0.70, 1.22, 0.56). XeSS 14.3,
    10.8, 16.7, 5.3 -> 0.017, 0.98, 1.77, 0.78. FSR with path tracing (4 bounces, Ray
    Reconstruction on) 8.33, 5.84, 9.98, 2.96 -> 0.014, 0.94, 1.77, 0.72; path tracing without an
    upscaler is as without it (0.014, 0.94, 1.77, 0.70): the interface does not shimmer there,
    since the tracer leaves flat draws out and nothing is jittered. A level's HUD (Honeyhop
    Galaxy) 7.0, 8.2, 2.0, 6.4, 3.6 -> 0.03, 1.8, 0.4, 1.6, 0.7 (no upscaler 0.02, 1.8, 0.4, 1.6,
    0.7). The title's copyright line over 41 pictures 19.1 -> 0.13 (no upscaler 0.12); its "Press"
    prompt, which pulses by itself, 13.5 -> 4.5 (4.5). Enlarged crops of the lettering are as
    smooth as without an upscaler, where they had been grainy. The same frame with the interface
    over an FSR picture and with no upscaler in HDR is the same to 0.06 to 0.43 levels in the
    interface's areas (paper white is kept), and pictures between two of the kit's (dumped with
    `--dump-blend` and `SB4_DUMP_STEPS`) are the same with the scene kept or not. 95.6% of the
    4,717 pictures from the title to the hub (FSR, SDR) had it drawn over the picture; the rest
    (the opening logos, whose draws give their own depth, and pictures with no interface) had it
    as before.
    Speed (`-x`, the hub's game frames 2900 to 3400, FSR Quality, pictures shown a second as the
    uncapped game makes them between its frames; the machine was busy with other work throughout,
    so runs of one build differed by up to a factor of two or three, and pairs are given as
    before -> after): at 1280x720 in SDR 699 -> 720 and 506 -> 1,708; at 3440x1440 in HDR 789 ->
    789 (the card's median time a picture 755 -> 778 us) and 364 -> 572; at 3440x1440 in SDR
    1,145 and 1,156 -> 779 (the card's median 441 -> 487 us, +11%, and 800 to 1,000 -> 1,000 to
    1,500 us for the pictures the kit makes, which cost a copy of the picture and a pass over it
    at 3424x1346; 19 -> 13 pictures for each game frame). So where the card is the limit, the
    interface over the picture costs it about a tenth more on a picture between two of the kit's
    and a third more on one the kit makes, and uncapped, fewer of the surplus pictures (those the
    screen does not show) are drawn; in HDR that did not show in these runs. The render thread's time a picture did not
    rise (median 210 -> 231 us at 1280x720; kept scenes record the interface once).
    With no upscaler the title's frames in SDR are byte for byte the build before's; HDR dumps of
    one build differ from run to run (2.7 levels on average, a build against itself), so those
    cannot be compared so.
  - Not tried: DLSS (no NVIDIA card here); the Vulkan validation layer (not installed on this
    machine).
  - Tried since: the pause menu over Yoshi Star with path tracing and FSR at 3424x1346 (30 pictures,
    the game held still: 0.87 to 1.54 levels of change a picture on its panels and buttons before,
    with 2.1 to 2.9% of their pixels jumping by over 12, and 0.007 to 0.014 and none now); speech
    bubbles in a dozen galaxies; the window resized, maximised, minimised and moved between two
    monitors with it on (`stressrun.sh`).
- **Where things were**: `interpolate::Pairing` pairs each draw with the same draw of the game
  frame before. With interpolation the picture shown before was some way between two game
  frames (`Pace::shown_at`, a game frame further back each time one arrives), and
  `Pairing::blend_more` blends the draws' registers there, after the frame's own words (before
  the earlier frame, things go on as they were moving). Without it, the picture before is the
  game frame before. A camera cut, the first picture, a gap of more than one and a half game
  frames or a new size tells the upscaler to forget.
- **The bindings** (`crates/render/src/kits/`): the kits' C interfaces declared by hand as
  their headers lay them out (`ffx_api.h`, `ffx_api_vk.h`, `ffx_upscale.h`; `xess.h`,
  `xess_vk.h`; Streamline's `sl.h`, `sl_struct.h`, `sl_consts.h`, `sl_core_types.h`,
  `sl_core_api.h`, `sl_dlss.h`), nothing of theirs copied into the repository, with tests of
  the structures' sizes and offsets. The game finds the kits in `hd/kits` of its checkout, else beside its program
  (`game/app`, `kits_dir`), and loads a kit's program only when its upscaler is chosen, before
  the Vulkan device is made, since XeSS and DLSS ask for more of it (see *Graphics API*); a kit that is
  missing, fails to load or fails as it runs is said in the log, and the picture is stretched
  instead (a failure as it runs stops the kit for the rest of the run).
  - The inputs are the copies described above in the kit's formats: the picture as it is for an
    8-bit render target, converted to `R16G16B16A16_SFLOAT` for a 16-bit one (FidelityFX has
    no 16-bit UNORM), and FSR's output then a picture of that format, stretched into the
    output; depth `D32_SFLOAT`. Inputs in `SHADER_READ_ONLY_OPTIMAL`, the output in `GENERAL`
    with storage use, on the compute stage.
  - The picture is perceptual (gamma), not linear light: FSR is made with
    `NON_LINEAR_COLORSPACE` and dispatched with `NON_LINEAR_COLOR_SRGB`; XeSS is readied with
    `LDR_INPUT_COLOR` and the reactive mask (`RESPONSIVE_PIXEL_MASK`). FSR is given an exposure
    of 1 (a 1x1 image), as it otherwise warns each picture.
  - Jitter and motion: the picture's content is shifted by + the jitter (x right, y down), as
    both kits take it, so it is passed as it is; motion vectors are in render-target pixels
    (scale 1, 1). FSR is told 1 unit is 1 cm (`viewSpaceToMetersFactor` 0.01), and takes the
    camera's near, far and field of view.
  - DLSS (`kits/dlss.rs`) through Streamline, as its guide calls manual hooking: the game
    loads `sl.interposer.dll` (its Windows signature checked first, offline, with
    `WinVerifyTrust`), starts it (`slInit`) before the Vulkan instance is made, makes the
    instance and device with what DLSS needs, tells it of the device (`slSetVulkanInfo`), and
    takes only the swapchain's functions through it. Streamline's own updates over the
    internet (`eAllowOTA`, `eLoadDownloadedPlugins`) are off, so only the fetched files load;
    its log goes to the game's (warnings and errors), no files of its own. Engine "custom" with
    a project id of the project's own, as there is no NVIDIA application id. Each picture:
    a frame token, the constants (jitter as it is; motion in pixels, scaled by 1 over the drawn
    size; depth not inverted; the camera's motion in the vectors, which are not jittered;
    near, far, field of view and a projection from them), the images tagged (picture, output,
    depth, motion, the mask as `BiasCurrentColorHint`, exposure 1), then `slEvaluateFeature`.
    The mode is the one whose ratio the quality has (Native: DLAA), the drawn size checked
    against its range (`slDLSSGetOptimalSettings`); a new size lets go of what DLSS made
    (`slFreeResources`, the GPU idle). Streamline shuts down with the swapchain gone and before
    the device is. The game restores its own command-buffer state after DLSS (Streamline's
    state tracking off), as after the other kits.
  - FSR's context is made for one pair of sizes, again when they change; XeSS's once, readied
    again (`xessVKInit`, with the GPU idle) for new sizes, its quality mode the one whose range
    holds the ratio (Native: its anti-aliasing mode, ratio 1).
  - Texture LOD bias while an upscaler is on: −log2(ratio) (as fine as at the window's own
    size: XeSS's rule, its guide's −1 at twice the size), and with FSR and DLSS one level finer
    still: FSR's guide gives `log2(render / display) − 1`, and NVIDIA's Streamline sample uses
    the same as "the formula of the DLSS programming guide". None while no kit is at work (stretched), and
    none on painted mip levels, which are picked as at the console's resolution: a texture
    whose colour's are painted has no bias, and one whose alpha's are takes it back for the
    alpha (the top byte of the shader's `native_lod`).
  - The jitter: Halton 2 and 3 from index 1, less 0.5, over `ceil(8 × ratio²)` pictures
    (FSR's header and guide; its code rounds down, which differs only at ratios like 1.7). It
    moves the scene right and down by the offset the kits are told of, as the projection
    examples of all three (FSR's guide, XeSS's guide, NVIDIA's Donut) move it. Motion vectors in
    render-target pixels, from this picture to the one before, without the jitter.
  - The interface's reactive mask is 0.9 at most: FSR's guide finds values near 1 rarely look
    good and asks for about 0.9 (XeSS holds its own at 0.8; DLSS takes 1 as no history).
  - A flat draw of a copy of the picture (a glow, a blur) is not jittered: the copy was taken
    from the jittered picture already. The picture drawn again under the settings menu is
    drawn with nothing moved, so a kit gathers it up instead of starting over each time.
  - A kit is never given a drawn size larger than the shown one (a pixel over, from rounding,
    at Native, is left out). A size a kit cannot be made or readied for is stretched while it
    lasts; a kit that fails as it runs is stretched for the rest of the run. Jitter only while
    a kit is at work.
  - A kit that cannot be started is said once in the log and the game goes on: tried on 15 Dec
    with each kit's main DLL cut short in a copy of the game (`C:\dev\sb4-test\kitfail`, 30 s
    runs, each ending normally): FSR's runtime refused (FidelityFX code 2) and the picture was
    stretched; XeSS's DLL could not be loaded (os error 193) and DLSS's interposer had no valid
    signature, and both were drawn without the kit. No crash, and the title drawn in each.
  - With HDR the picture the kits are given is the signal over the headroom, not linear light:
    they take it as a perceptual picture within 0 to 1, as without HDR.
- **Menus**: *Upscaler* (Off, FSR 3.1, FSR 4 on Windows where AMD's kit was fetched and a Radeon RX
  6000 or newer is there, and XeSS and DLSS where their kits were fetched) and, while one
  is on, *Render resolution*: a list of the share of the window's size drawn, each with its size
  (Native 100%, Quality 67%, Balanced 59%, Performance 50%, Ultra performance 33%: the game drawn
  1, 1.5, 1.7, 2 and 3 times smaller across and down; and Your own, a slider from 33% to 100%),
  on the Graphics page, in the launcher and the F2 menu (`crates/look/src/settings.rs`,
  `resolution_rows`, `Kits`). While one is on there is no MSAA row, as the upscaler is the
  anti-aliasing; the render resolution without one is kept for when it is off. (Until pull
  request 46 the list said the quality names alone, at the player's asking; on 19 December the
  player kept the pull request's list.) In the game a change of
  render resolution takes effect at once (the render target is made again at its new size, and the
  upscaler starts its pictures over; `Renderer::set_upscale_quality`); a change of upscaler
  at the next start, as each kit is part of how the graphics card was set up (its device
  extensions, and Streamline's own swapchain functions), and the page says so. The quality
  change was tried in a running game through all five, with FSR and XeSS (15 December 2026; FSR
  3.1 at 1280x720, Quality to Balanced to Performance from the F2 menu: the log has 853x480,
  then 753x424, then 640x360 drawn, the frames after each whole and sharp, the settings copy
  saying "performance"). The launcher offers a kit where it finds
  `hd/kits/<kit>/kit.txt` beside itself or in its checkout, as the game does.
- **Development aids**: `SB4_UPSCALER=stretch` turns on a stand-in that only stretches the
  picture, to try everything above without a kit; `SB4_DUMP_MOTION` writes each dumped frame's
  motion vectors and mask beside it (`motion-NNNNNN.png`: red and green the motion, 8 pixels
  either way, blue the mask).
- **Measured** (RTX 5090, 2026-12-14, the level route of `C:\dev\sb4-test-rf`): with no
  upscaler, the level's dumped frames are the unchanged build's pixel for pixel, with MSAA 4 and
  without, wherever the two runs' warp to the level landed on the same frame (a run that warps
  a frame late, as one with a cold shader cache or a busy machine can, shows the level a frame
  on throughout). The
  stand-in at quality 1.5x (1280x720 shown at 1920x1080): the validation layer silent with frame
  interpolation, without it, and through the present pass (sharpening). Reflex on and with
  boost: the validation layer silent, the frame rate as without it (4,306 game frames in 75 s
  with boost against 4,305 off), the pictures unchanged. The kits (same route, 1920x1080):
  FSR and XeSS at Native, Quality, Performance and Ultra performance, with frame interpolation
  and without, at 8 and 10 bits a channel: no validation errors and no fallback. XeSS is
  silent; FSR's own shaders draw the layer's warning
  `Undefined-Value-StorageImage-FormatMismatch` throughout (they declare 32-bit formats for
  their own 16- and 8-bit images as for ours), which on this card does not show in the
  picture. It is the kit's own (its internal `rw_dilated_motion_vectors` is made 16-bit and
  read as 32-bit) and cannot be changed from here; the layer's own repeat limit (on unless
  `VK_KHRONOS_VALIDATION_ENABLE_MESSAGE_LIMIT=false`, as the test scripts set it) says it ten
  times. Both pictures are clean: edges smooth where the stretch steps, the title text and
  Kamek sharp, 10-bit within 0.2 levels of 8-bit. FSR with HDR10: an HDR picture (highlights to
  959 nits under a 1,000-nit peak), the layer as above. Native in a 1366x768 window (1365x768):
  both clean. With the kits fetched and no upscaler, the pictures are the unchanged build's,
  MSAA 4 and none (11 of 11 frames against five runs each). DLSS (310.9.16 through Streamline
  2.14.16): Quality, Ultra performance, DLAA in a 1366x768 window, HDR10 and with frame
  interpolation, each in its mode with no fallback; the validation layer silent and no
  Streamline errors. As sharp as XeSS and FSR at Quality, cleaner than XeSS at Ultra
  performance; HDR highlights to 918 nits (FSR 910 at the same frame). With its kit there and
  no upscaler, the pictures are the unchanged build's (12 of 12).
  - What Streamline does of its own: its release build starts NVIDIA's driver updater
    (`NGX updater -api update`) at `slInit` whatever the game's flags (they stop only the
    optional updates), and where the NVIDIA app's DLSS override is on it loads NVIDIA's own
    signed copies of its plugins from `C:\ProgramData\NVIDIA\NGX\models` in place of the
    kit's. Neither can be turned off by the game. Over the test runs the updater reached
    NVIDIA's servers: it rewrote three small configuration files in
    `C:\ProgramData\NVIDIA\NGX\models\config` (a deny list, a mapping and a server
    configuration, 4.5 KB in all); no programs or models were downloaded (all else there dates
    from 2026-12-01). The user, told of this, chose to keep DLSS (2026-12-14) and to say so
    in the menu: with DLSS chosen (and able to run), the Graphics page, in the launcher and the
    F2 menu alike, notes under the Upscaler row "While DLSS is on, NVIDIA's driver updater runs
    at each start and contacts NVIDIA." (`Kits::upscaler_note` in `crates/look`).
- **Kits** (`crates/kits`, shared by `sb4` and `sb4-hd-pack`; `sb4 kits`; a step of `sb4 build`
  that runs beside the launcher's and the game's compile, whose failure leaves the game built
  without the kit): each kit is fetched into `hd/kits/<kit>/` (git ignores `hd/`, so the makers'
  programs are never in the repository), every file checked against its pin and kept only if it
  matches, and `kit.txt` written last. Fetching them used to be `sb4-hd-pack kits`, which built the
  pack builder's whole neural network stack (about 5 minutes) to download files; it is a crate of
  its own now, and `sb4-hd-pack kits` is the same code. Which kits `sb4 build` fetches is the
  player's choice (`--fsr`, `--xess`, `--dlss` and their `--no-` forms; see "Build choices"
  below); `sb4 kits --all` fetches every one. All three were fetched on 2026-12-14 and matched
  their pins (Streamline's on the user's yes for its 276 MB). Fetching DLSS's 276 MB archive
  (and unpacking it) was not tried again after the move into the crate: the code is the same
  but no network was used in testing, which went through the pins' checks on local files, the
  unpacking of a made-up archive, and local servers for the download limits.
  - AMD FidelityFX SDK 2.4.0 (FSR 3.1 upscaling for Vulkan; MIT): `amd_fidelityfx_loader_vk.dll`,
    `amd_fidelityfx_upscaler_vk.dll` and `license.md`, from the repository at the tag v2.4.0
    (the release has no downloads of its own), each by its git blob id and size. Its frame
    generation program (`amd_fidelityfx_framegeneration_vk.dll`, 36 MB) comes back with its
    bindings; FSR runs without it.
  - Intel XeSS SDK 3.0.2 (Vulkan; the Intel Simplified Software License): the release's
    `XeSS_SDK_3.0.2.zip` (77 MB) by its SHA-256, and `libxess.dll` (78 MB) and `LICENSE.txt` out
    of it.
  - NVIDIA Streamline SDK 2.14.16 (DLSS super resolution and Ray Reconstruction on Vulkan;
    Streamline MIT, DLSS under NVIDIA's RTX SDK licence, `nvngx_dlss.license.txt`, the one NGX
    licence of the archive, for both of NVIDIA's programs): the release's
    `streamline-sdk-v2.14.16.zip` (276 MB, SHA-256
    `32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b`), and out of it, by
    their paths (the release programs, not the development ones beside them),
    `bin/x64/sl.interposer.dll`, `sl.common.dll`, `sl.dlss.dll`, `sl.dlss_d.dll` (Ray
    Reconstruction's plugin), `nvngx_dlss.dll` (59 MB), `nvngx_dlssd.dll` (Ray Reconstruction,
    48 MB) and `nvngx_dlss.license.txt`, `license.txt` and `3rd-party-licenses.md` (a kit
    fetched before Ray Reconstruction is put together again from the archive kept in
    `hd/kits/downloads`, with no download). Kept a separate,
    optional folder, as the user chose: nothing of NVIDIA's is linked into the game. The DLSS
    licence asks for NVIDIA's credit where DLSS is used: the launcher's Updates screen (its
    version and commit) has a *Credits* line naming NVIDIA DLSS wherever the kit is there (the
    user's choice of a text line, no NVIDIA logo).
- **Left out, and why**:
  - The DLSS SDK itself (rather than Streamline): its functions come from a static library
    (`nvsdk_ngx_s.lib`) linked into the program, which the user's choice of a separate,
    optional file rules out (and its licence, 4e, forbids making it subject to an open-source
    licence). Streamline's programs are NVIDIA-signed and loaded at run time. (On Linux, where
    Streamline has no release, the game calls NGX's own core in NVIDIA's driver, with no static
    library: see *Linux*.)
  - Intel's frame generation (XeSS-FG) and XeLL: XeSS 3.0.2 (July 2026, the latest) still has
    them for DirectX 12 only; Intel's release notes say frame generation is not on Vulkan.
- **Frame generation** (`[graphics] frame_generation`: `off`, `fsr`, `dlss`; the Graphics page's
  *Frame generation* row, under the upscaler; applied at the next start). A picture made between
  each two the game draws, so the screen shows twice as many: 60 drawn, 120 shown.
  - It needs an upscaler of its maker's kit or one it takes, as it uses what the upscaler is
    given (depth, motion vectors, jitter, camera): FSR's with the FSR 3.1, FSR 4 or XeSS upscaler, DLSS's
    with DLSS. Without an upscaler the row is not shown (unless one is already chosen, so that it
    can be put back to Off); with another upscaler it shows a note and the game is shown without
    it. FaceShip's own frame interpolation is off while it is at work (one or the other).
  - It is handed what the upscaler's kit read (`Upscale::record`'s `then`): the copies, or the
    render target's own depth and motion vectors where the kit reads them in place
    (`Upscale::copied`: the picture drawn from the top left, not with DLSS), with the size drawn.
    While it is at work every picture goes through the kit (`Upscale::plan` is not allowed to
    move the last one on instead): one moved would have nothing to make a picture from, and be
    shown alone.
  - **AMD FSR 3** (`crates/render/src/framegen.rs`, the bindings in `kits/ffx.rs`): its program,
    `amd_fidelityfx_framegeneration_vk.dll` (36.8 MB, git blob `ed7b4c75…`), comes with the FSR
    kit and is found by the FidelityFX loader beside itself. On Vulkan it puts a swapchain of its
    own in place of the game's: the handle it gives back is a stand-in, and every call (images,
    acquire, present, HDR metadata, made again on a resize or vsync change, destroyed) goes
    through the functions it gives (`gpu.rs`, `FsrChain`). It presents from queues of its own:
    the device is made with two more queues (one that can present, one to take the window's
    images with; `frame_generation_queues`), where the card has them. Each frame, after the
    upscaler has run, the swapchain is configured (frame number, where the picture is on the
    window, the callback that records the generated picture's work) and the upscaler's depth and
    motion vectors are handed over (`PrepareV2`); a frame without the upscaler (a menu with no
    game picture) is shown alone. The game's picture is handed back in
    `SHADER_READ_ONLY_OPTIMAL`, as AMD's swapchain reads it in shaders. Reflex, present-wait and
    the half-rate hold are off with it (the stand-in is not Vulkan's handle; it paces itself).
    The FPS counter counts the pictures the screen gets: FSR's swapchain's own count of
    those shown, not the pictures asked for (see *Performance overlay*).
  - Checked on the RTX 5090 with the validation layer, windowed: 2,074 drawn, 4,148 shown, through
    three window resizes; HDR10 (A2B10G10R10) and vsync (FIFO) the same, two shown for each drawn.
    What the layer still reports is AMD's: its output shader writes three components into a
    four-component image (`VUID-vkCmdDispatch-OpImageWrite-08795`), one of its graphics
    pipelines has a line width of 0 (`…pDynamicStates-00749`), and 13 of its objects (three
    semaphores, a render pass and pipelines) are left at the end; the count stays 13 however
    often the swapchain is made again.
  - With XeSS's upscaler (15 Dec): the device is made with FidelityFX's optional compute
    features whenever FSR frame generation is on, not only with FSR's upscaler (its shaders
    declare derivatives in compute shaders: the layer said so 12 times before). And the device
    is waited on (`Gpu::wait_idle`, as when the upscaler's quality or the window's size
    changes) only once AMD's swapchain has shown all it was given, as its threads submit on the
    device's queues. Tried at 1280x720 with the layer, the quality changed twice in the game
    (753x318, then 640x270 drawn): 6,653 shown, 4,538 drawn, only AMD's three messages above.
  - **The interface stays still in a generated picture** (16 Dec): where the game's interface is
    drawn over the upscaled picture (see *The interface over the upscaled picture*), or the dev
    overlay is on, the picture as it is before that is drawn as the window's image is (the present
    pass, or the copy) into an image of its own (`Renderer::hudless_for`), and FSR is given it
    (`hudless_color`): what differs from it on the window is the interface, and is shown as it is.
    Six generated pictures of the hub while Mario ran, read back from AMD's own image: the counter's
    pixels were off by 1.23 levels on average, 3.59% of them by over 12, and are now off by 0.06,
    none by over 12. `SB4_FG_HUDLESS=off` leaves it out. DLSS's frame generation is not given one
    (no NVIDIA card to try it on).
  - **NVIDIA DLSS** (`FrameGen::Dlss` in `framegen.rs`, the bindings in `kits/dlss.rs`): through
    Streamline 2.14.16 like the upscaler. The DLSS kit takes `sl.dlss_g.dll`, `nvngx_dlssg.dll`,
    `sl.reflex.dll`, `sl.pcl.dll` and Reflex's licence from the same SDK zip; the row offers
    DLSS where they are there (`frame_generation_fetched`). Streamline is loaded with DLSS-G,
    Reflex and PCL (its latency markers) only when it is chosen, so DLSS alone runs as before.
    Before the device is made, Streamline is asked what each feature needs (instance and device
    extensions, Vulkan 1.2 and 1.3 features, graphics and compute queues): the device is made
    with them (`plan_queues`: its queues after the game's and FSR's in each family, compute in a
    family of its own where there is one), and with the card's own optical flow
    (`VK_NV_optical_flow`, a queue alone in its family) where the card has it, else DLSS-G's
    interop mode; where the card cannot give them all, frame generation is let go and the log
    says why. The window's surface is made again through Streamline's `vkGetInstanceProcAddr`
    once it has the instance (DLSS-G finds the window by the surface it saw made), and the
    swapchain's functions and `vkDeviceWaitIdle` go through its `vkGetDeviceProcAddr`, as it
    presents from a thread of its own. Reflex is Streamline's while it is there (its sleep and
    PCL markers with the frame's token, set once a frame); the game's own `VK_NV_low_latency2`
    is not used with it. Each frame the upscaler's depth and motion vectors are tagged as valid
    only then (Streamline copies them, as the upscaler moves them afterwards) and the window's
    region as the backbuffer; DLSS-G is turned on at present while the frame had the upscaler,
    and off for a frame without it (a menu with no game picture), a failed tag and the window
    being made again. Without vsync the swapchain presents at once (DLSS-G has no vsync of its
    own on Vulkan); with vsync, FIFO. The FPS counter counts what Streamline says it presented.
    A state DLSS-G reports that passes (the window too small, Reflex not seen yet, one frame's
    camera values) pauses it, said once in the log; one that lasts (an HDR kind it does not
    take, the swapchain's picture not asked for) or a failed call stops it until the swapchain
    is made again. Given up before Streamline has the device (a feature it cannot run, too few
    queues), its plugins are let go of once it has it, and the game's own Reflex is used: the
    device is made with `VK_NV_low_latency2` either way.
  - Checked on the RTX 5090 (driver 621.47) with the validation layer, windowed, with the card's
    optical flow: 1,553 drawn and 3,106 shown in 30 seconds; with vsync (FIFO) 1,587 and 3,174;
    HDR10 (A2B10G10R10) through three window resizes, 1,595 and 3,048 (none generated while the
    window was being made again). What the layer still reports is Streamline's: semaphores of
    its own submits (`vkQueueSubmit`, which the game never calls; `…pSignalSemaphores-00067`,
    `…pWaitSemaphores-03238`), its first copies into images of its own that it never moved
    out of `UNDEFINED` (`VUID-vkCmdDraw-None-09600`, once per image), and its Reflex calling
    `vkLatencySleepNV` and `vkSetLatencyMarkerNV` on the game's thread while its pacing thread
    presents (`UNASSIGNED-Threading-…`).
  - Not understood: on the morning of 15 Dec, for about half an hour, DLSS-G presented one
    picture for each drawn (2,753 for 2,753; its state said nothing was wrong), in every run,
    with or without the validation layer, at 1280x720 or 1920x1080, by the build of the night
    before as well; then two for each again (4,386 for 2,193 by the same build, the same run),
    with nothing changed in the game, its kits, the driver or Windows' GPU scheduling. The
    display may have been asleep (nobody was at the computer). FSR's count, two for each in
    those runs, is of the pictures it is asked to make, not of those the screen gets, so it
    would not have shown the same.
  - Before the window's swapchain is made again, and at the end, frame generation is stopped
    and its presents waited for first, then the whole GPU (FSR's threads present on queues of
    their own, which a wait for the whole GPU must not overlap); a swapchain whose images or
    views fail to be made is let go of whole, FSR's own with it.
- **Reflex** (`[graphics] reflex`: `off`, `on`, `boost`; `VK_NV_low_latency2`, no kit):
  where the graphics card, its driver, present-wait and timeline semaphores have it, the
  swapchain is put in low-latency mode (with boost, the card kept at full clock), the drawing
  thread sleeps in `vkLatencySleepNV` before it takes the next frame, and the frame's markers
  are set: simulation and render submission around recording, present around
  `vkQueuePresentKHR` (after the half-rate hold). The F2 menu shows the row where the extension
  is there; the launcher, which cannot ask Vulkan, where an NVIDIA card is listed.
- **What is left**: the interface kept out of FSR 3's and DLSS's generated pictures (above;
  DLSS-G takes it as a picture with alpha, `UIColorAndAlpha`); the kits on Intel cards (an RTX
  5090 has run all three, a Radeon RX 7900 XT FSR and XeSS); DLSS with pictures between its own
  (above); play with each, beyond frame dumps. The DLSS programming guide is a
  PDF and was not read itself: its bias is as NVIDIA's Streamline sample quotes it.

## Path tracing

**Where it stands (2026-12-15):** an option on the Graphics page (Lighting: Path tracing, Light
bounces 1-4), off by default and shown only where the graphics card traces rays: in the game,
where the device has `VK_KHR_acceleration_structure`, `VK_KHR_ray_query`, buffer device
addresses, non-uniform descriptor indexing and the limits below; in the launcher, which cannot
ask Vulkan itself, where wgpu lists a Vulkan adapter with ray queries. It changes at once. It
works in the levels: checked in scripted runs, set against the raster picture, in Yoshi Star
Galaxy, Sky Station, and the galaxies `KachikochiLavaGalaxy` (lava), `TeresaLabyrinthGalaxy` (a
dark maze), `BigWaterFallGalaxy` and `KoopaJrLv2Galaxy` (Bowser Jr.'s airship), and in
Starship Mario's hub; Vulkan only, as the rest.
With DLSS as the upscaler, NVIDIA's DLSS Ray Reconstruction denoises the light where it can run
(a switch under Lighting, on by default); otherwise, and on AMD and Intel cards, the game's own
denoiser does. Since 17 December surfaces are lit as what they are made of, where the HD texture
pack has its material maps: see "Materials" below. (A switch under Lighting at first, on by
default; since 18 December always, with no row: the key an older settings file has is ignored.)

**Joined with HDR, the kept scenes and frame generation (15 Dec):** the uber shader's layout keeps
HDR's interface coverage at binding 17 and has the light traced at 18-20; no scene is kept while
tracing (each picture's light is traced anew, after the coverage is emptied, before the render
pass); the motion of the picture before is kept for the tracer as for an upscaler; Streamline
loads Ray Reconstruction beside DLSS-G, Reflex and PCL, and DLSS's evaluation takes frame
generation's frame token and Ray Reconstruction's guides together; the interface's coverage pass
never takes a traced pipeline. Checked in Yoshi Star Galaxy at 1920x1080: the traced pictures are
those of the path-tracing build (0.06 of 255 apart on average); DLSS with Ray Reconstruction and
DLSS frame generation together, 6,288 shown for 3,144 drawn, the validation layer reporting only
Streamline's (above); FSR with FSR frame generation in HDR10, 6,470 for 3,240, only AMD's 13;
path tracing alone and FSR without it, nothing reported.

**When drawing falls behind (15 Dec):** the first play of the joined build (5120x2160 borderless,
DLSS Performance with Ray Reconstruction, 4 bounces, HDR10, frame interpolation on) was closed by
Windows as hung (exit code 0xCFFFFFFF, an Application Hang event) in Starship Mario's hub: with frame
interpolation each game frame was drawn twice (as the game made it, unshown, then one between
shown), each taking some 20 ms of the card, so the game came down to 22 frames a second and the
window's `draw_pending` always found the next game frame waiting and never went back to its
messages. Now the window looks at its messages, input first, at least every 50 ms
(`MESSAGES_EVERY`), and frame interpolation gives way where it cannot keep up (`Pace::keep_up`,
from `Renderer::picture_cost`: the card's time for a picture, timed while path tracing, or the
drawing thread's for one shown where longer): where two pictures take more than 85% of the time
between game frames for 10 game frames, the game's frames are drawn as they come; frames between
come back where three fit, after 2 s, twice as long each time they fall behind again soon after.
(Since 17 December three of them, one traced and two moved on, have to take 80% of the time to come back, having been left at
85%: it was four at 85%, which a traced picture of 8 ms never gave, so that in the hub, at 3424x1346 with four bounces, a few
seconds at 12 ms were followed by three minutes at 60 pictures a second instead of 175. And the time between game frames it goes by
is the shortest of the last 20: with the latest alone, a game held up by the drawing, whose frames come a field late every few,
was never found to be behind for ten in a row.)
A picture between two game frames costs the thread far more than one drawn as it came while path
tracing (8.7 ms against 1.8 ms at 1280x720: its scene is found and laid out again), which slowed
the game to 49 frames a second at 1920x1080, DLSS Quality, 2 bounces, before. Checked with the
user's save in the hub: their settings 48 game frames a second (was 22) with the window answering
throughout; 2 bounces at their size 59.5; 1920x1080 with DLSS Quality and 2 bounces 60 (was 49).

**Without path tracing too (18 Dec, issue 24):** a player found the game at about half speed with the
frame-rate cap at Uncapped (the default) or 144, and at full speed with 59 or with the screen at
60 Hz. The card's time was taken only for the overlay, the frame log or path tracing, so in plain
play `picture_cost` was `None` and frames between were never given up, however much a picture cost.
Now every game picture is timed where the card has timestamps. Reproduced on the RTX 5090 at a
load that costs some 7 to 9 ms a picture (1920x1080 window, internal scale 6, 8x MSAA), 50 s runs
with no frame log, game frames finished: 1.0.1 Uncapped 2180, custom 144 2260, custom 59 2957;
with the frame log on (the card timed) Uncapped 2991. This branch: Uncapped 2986, 144 2988, 59
2990 ("drawing falls behind the game (8.4 ms a picture)" within the first 80 game frames), and at the
usual load (internal scale 1, 4x MSAA) Uncapped 2973 with frames between kept. The custom cap
now moves a frame a second a step (it was five, so 59 could not be had).

**The main choices, and why** (made while the user was away; each is described further below):

- *The scene is taken from the GX draws*, not from the game's objects: the draws are all the
  renderer is given, and they hold everything the raster pass uses (vertices, matrices, texture
  stages, light settings), so the tracer sees just what is drawn, in any level, with nothing
  known of the level beforehand.
- *Built again each frame, in the camera's eye space, fast to build; never refitted*: GX has no
  world space and no lasting objects, the draws' matrices change each frame for everything that
  moves (and for all of it when the camera moves or a frame is interpolated), and a refit would
  need each frame's triangles matched to the last's. At a level's size (some 400 draws) a full
  build is a small part of the frame times below.
- *Materials are the draws' own texture stages*, run where a ray meets a surface (`stages_lean`,
  the raster shader's `tev_combine` in less code: see the eleventh pass), so textures, vertex colours and alpha tests are
  the raster pass's, with no conversion of materials to keep in step.
- *Lights are the game's own GX lights* of each draw, worked out as the console does (its
  attenuation, spotlights and diffuse functions); no lights are added. *Every surface is relit
  relative to its light in the open*: the picture is the game's own colours times the part of
  the open light that reaches the surface, so a surface's look in the open is the game's and
  only shadows, corners and bounced light change it. (Lit with the traced light itself, the
  game's lit objects came out bluer or darker than it draws them, as the Sky Station's floor and
  coins did: its lights and ambient colours are made for the console's clamped, per-vertex way
  of lighting. The levels, whose light is baked, could only be relit this way.)
- *The light from around is the game's ambient light, which the scene hides in part*: a bounce
  that leaves into the open brings all of it (in a closed room too: it is all the light the game
  gives a room from around); a surface a bounce meets passes it on as much as that surface is
  lit itself (as a part of its own light in the open), with a little of its colour; what stands
  close takes some. (Taken as light, what the bounces met came out much darker than the game in
  closed rooms such as `TeresaLabyrinthGalaxy`'s maze: its walls, lit by little but the
  ambient light, gave far less than the ambient light, which already counts them.)
- *Of the lights from afar, only the brightest casts shadows*: the others are the levels' fill
  lights (one from below on Sky Station), which stand for light from around; shadowed by the
  ground, they made walls a sixth darker than the game. Nearby lights (Mario's lamp in the maze)
  all cast shadows.
- *A glow from below the camera is shaded three tenths as deep* (17 December; the user's
  pictures of Mario on a warp pad in Yoshi Star Galaxy, flat and blue). The game changes its
  lights while Mario stands on such a pad, where the galaxy's light table names the set "on
  top of the porter" (eleven of the twelve galaxies with a pad do): for Mario and for
  strongly lit things, blue
  (9, 55, 145) from above and behind the camera, yellow (144, 108, 18) from below it, and a
  blue ambient light; the planets' lights stay. That is the game's own doing, and in its
  own picture too. The yellow light is the brighter: it cast the shadows, the ground under
  Mario took all of it, and the blue light cast none. The game's light data
  (`LightData.bcsv`, 406 sets of two lights each for Mario, strongly lit things, weakly lit
  ones and planets) has a flag for the lights that go with the camera, which the game gives
  the graphics chip as written; their places are read once (`room::lights_with_camera`: 491
  of them) and a draw's brightest light from afar is told as a glow (`told_lights`) where it
  is one of those and comes from thirty degrees under the camera's level or lower: 63 of the
  1,624 pairs of lights (30 of Mario's: the final battle, six bosses, the airship level,
  where it is the planet's light under the ships). A shadow takes three tenths of such a
  light, not all (`GLOW_KEEPS`). Passed over for the light from above, which then cast the
  shadows, the airship's hull lost the highlights of the planet's light and came out a
  quarter darker than the game draws it: tried, and not kept. The pictures of Yoshi Star
  Galaxy, the lava level, Island Fleet and the maze are as before (none has such a set
  where they were taken), the airship level's 1.5 of 255 from before (undersides lighter;
  Mario nearer the game's own picture, 62 against 56 of its 64 in green). Not seen on a pad:
  the one a scripted walk reaches (Tall Trunk Galaxy's) is in the one galaxy whose table has
  no such set, and Mario keeps his colours there, as the table says. Left: the cut is by the
  camera's level, not the ground's (a light ahead of a camera that looks down is under the
  ground and still shaded whole, as in some levels' own sets); a light the game is moving
  from one set's place to another's is in no table for those frames; and what is strongly
  lit all over the level takes the pad's blue while Mario stands on it, as the game has it.
- *Only surfaces with the game's specular lighting reflect the traced scene, as much as the
  game's highlights shine*: what is textured by the direction it faces is the game's own
  reflection, drawn from a picture, or a lighting ramp; reflecting the scene too, grass came out
  a quarter brighter and grey stone bluer. A reflection is as strong as the specular channel's
  material colour (the game's highlights are that colour times its lights'): Sky Station's
  grass, which the game gives a faint highlight, reflected the sky at full strength, seen from
  low down, and came out a fifth brighter and paler.
- *The game's own shadows are left out where the light is traced*: its shadow volumes (drawn
  into the framebuffer's alpha) and the darkening by them, which fell straight down, over the
  traced shadows, which fall from the light.
  Haunty Halls' hidden path is not one of them: a darkening by a copy of the volumes' alpha that
  comes before the draw cutting the picture to those volumes belongs to the path (`game_shadows`).
- *Far surfaces fade to the game's own light*: the pictures of the traced light hold half floats, so
  distances are clamped to 65000 (the world maps' sea lies further, and its shadows need a match).
  The light traced on sheets of far clouds (Cloudy Court, some 200000 off) and on Dig Mine's far
  layer is noise, as grain on them, so from 100000 on it fades to the light as in the open (whole
  at 160000). Not on the world maps: the game tells the renderer whether its scene is one (every
  fourth main loop frame, from its stage name, `sb4_render::set_world_map`; bit 9 of the shader's
  `samples`), and there the sea, up to a million off, keeps the shadows traced on it, in the
  overview and the zoomed view alike (they were taken off at first, by the fade alone). A distance
  rule cannot tell them apart (the sea is further than the clouds), and averaging the light over
  the pixels round it, which kept the sea's shadows, did not stop Dig Mine's layer flashing (moving,
  ten-thousandths of pixels flickering at game rate: 25, with the fade 5). With the flag, 1720x720 /
  1280x800, no HD textures (they arrive at other frames in each run), path tracing: world 1's map
  differs from v1.0.0's picture by 0.02 levels of 255 on average (the fade alone: 0.75; world 3:
  0.04 and 1.2), its zoomed view by 0.24 (the fade: 3.8; worlds 2, 4 and 5 differ by their nebulas'
  animation, whichever build), and
  Cloudy Court and Dig Mine flicker as with the fade (10 and 5; v1.0.0 38 and 26).
- *A sky is known by being where the eye is, give or take the game's rounding*: the game takes the
  camera's place away from the sky's in 32-bit floats, which leaves up to 0.013 in Puzzle Plank
  (`HomeCenterGalaxy`, some 34000 out) and 0.025 in Cloudy Court. With 0.01 allowed, the sky was a
  solid surface now and then: for a picture at a time the shadow of its own clouds lay on it, a dark
  copy of them (issue 72), and in Cloudy Court, where it lasted (frames 2516 to 2564 of a run standing
  still), the ground was 8 levels of 255 darker, and came back over a second. 1 is allowed now
  (`AT_THE_EYE` in renderer.rs); in those two, the hub, Cosmic Cove and Peach's castle nothing but a
  sky came within 50. Checked on an RTX 4090 (driver 621.47) with DLSS Ray Reconstruction, the same
  scripted run before and after (`--stage HomeCenterGalaxy:1 --place 30900,4250,36050@f2440`): the
  shadow at frames 2572 and 2595 each time, and at none.
- *A model that is mirrored is a stand-in reflection only if it is drawn as one*: the game draws Mario
  upside down under Cosmic Cove's ice, his depth and then his colour added over it, and those draws are
  left out, as the light traced reflects him for real. They were told by their matrices alone, all of
  which mirror, but so do Mario's own as he slides down a wall on one side (the game turns him inside
  out to have him do it with the other hand): he was gone until he kicked off or let go, which the
  passes of 18 and 19 December did not come upon. What is drawn solid, or leaves his shape in the
  framebuffer's alpha for his shadow, is drawn now (`drawn_as_reflection` in renderer.rs). Checked on an
  RTX 4090 with Ray Reconstruction, in wall jumps off the red crate of Puzzle Plank
  (`HomeCenterGalaxy`, about 31556,35684 across): gone for the whole slide (10 to 13 frames) in 3 of 4
  kicks before, there in all 4 after, in the poses raster shows; and on Cosmic Cove's ice (scenario 2)
  the stand-ins are hidden as before. Shiverburn's boss draws none on its ice. Not looked at:
  Shiverburn's two skating planets (put at their places at the start of a star, Mario falls: they are
  not there yet).
- *What is seen through and the game's glows are in the scene too*: grass cards, leaves, smoke,
  particles and water let the light through as much as what is behind them shows through them
  (what their alpha leaves, and their colour in the rest, as the console blends them: a dark
  leaf casts a shadow, a pale bubble of water hardly any; taken for whole shadows where their
  alpha was half or more, a sea level's bubble put its fish in shadow), and are lit as the
  nearest of them at each pixel is; glows (a lamp's halo, sparkles) hide nothing and light what
  is near them, gathered by each pixel's first bounce.
- *The traced light goes into the raster pass*, which still draws the picture: only the lit part
  of each traced draw is replaced, so the HUD, effects and framebuffer copies, which the tracer
  cannot stand for, stay as they are.
- *One path per pixel, at the upscaler's input size with its jitter*, then denoised: a cost that
  stays near 3-5 ms at 1080p on an RTX 5090.
- *Denoisers*: the game's own (over time, then à-trous filtering, see below), as it needs no
  download and runs on every card; DLSS Ray Reconstruction on NVIDIA cards as the user asked,
  from NVIDIA's files where its driver has them (nothing was downloaded for it).

- **The scene** (`Renderer::find_scene`), from the frame's GX draws, each frame: triangle
  draws in perspective that write colour, test depth and are drawn over what is behind
  (unblended, or blended by alpha or ONE/ZERO, as the levels' own models are) and write depth;
  not those drawn from a framebuffer copy. The camera is the viewport and projection with the
  most such triangles; the draws of others (a picture in a picture) are left as they are.
  Five parts: solid one-sided, solid two-sided, the sky (drawn with no depth write, or with its
  first position matrix where the eye is: a sky that goes with the camera), what is seen
  through (blended by its alpha over what is behind, depth tested and not written) and glows
  (added, by their alpha or as they are, depth tested and not written); neither of the last two
  round the camera (a sky's clouds). A draw's
  record is its blocks (the push constants the raster draws it with), where its vertices and
  indices are (the kept-geometry arenas, at most 16, or the frame's own), its texture units as
  slots in a bindless list (4096 views, 512 samplers) and flags: alpha tested (its alpha test
  can drop a pixel), front faces culled, its matrices of the picture before known, lit by the
  game's lights, seen through, a glow added by its alpha. The game's own shadows are found here
  too (`shadow_volume`: blended into the alpha only, adding or taking away, depth tested and not
  written; then, after them, what is blended by the framebuffer's alpha) and not drawn.
- **Acceleration structures** (`trace.rs`): rebuilt each frame, fast to build rather than to
  trace (the scene moves all the time, and an interpolated frame moves all of it): `cs_scene`
  transforms every corner into the camera's eye space with the draws' own vertex code
  (`transform` in `uber.wgsl`, the shader built again with `PATHTRACE`) and keeps the rest of
  that work for the shading (each corner's colours, normal and texture coordinates: `made`, see
  the sixth pass), a bottom-level structure per part, and a top-level one of the five, each
  with its own mask. Alpha-tested, see-through and glowing draws are not opaque: a ray that
  meets one runs its texture stages and alpha test after its query, the nearest four at a time
  (`gather`; a see-through surface stops a ray where its alpha is half or more, and takes its
  part of a shadow ray's light, `light_through`; a glow never stops one).
- **Shading** (`pathtrace.wgsl`, `cs_trace`, one path per pixel at the render target's size):
  what the pixel shows is found by a ray, with the upscaler's jitter. Its colour is the draw's
  own texture stages with the lit colour channels giving the material's colour (albedo).
  - *Lit draws* (a colour channel with the game's lights in its mask: Mario, the objects): the
    light of each of the draw's lights (`light_factor`, as the console works it out) where a
    shadow ray (a cone of 0.02 radians, for soft edges) reaches it, as a part of the light
    there would be in the open (`shares`). Shadow rays are cast for every nearby light and for
    the brightest of those from afar; the other lights from afar (fill lights) light without
    shadows. The light from around is the game's ambient light (as a part of the open light
    too), which the bounces hide in part: up to the set number of bounces, cosine-weighted,
    each looking 600 units (Mario is some 150 tall) for a surface; one that finds none brings
    the light from around as in the open; a surface met passes on its own parts (its lights'
    part, and its share of the light from around, on to the next bounce), tinted a little
    (35%) by its colour's hue (each surface's, since the seventh pass: the first's alone before),
    and less when it is closer than 120 units (down to 60%). What
    is seen through shades the light only for what the camera sees: bounces go through it, and
    the surfaces they meet are shaded by what is solid only (each of their shadow rays met grass
    cards and particles). Past its first surface a path goes on only by chance where that
    surface is lit much as in the open (at least a quarter of the time; always where it is lit
    a quarter less, or more, and carries half the light from around, as in closed rooms), and
    ends as in the open otherwise; what one that goes on finds past that end counts the more
    for it, so the noise is small (the end is near what is found) and the light is unchanged.
  - *Unlit draws* (the levels: their light is baked into their vertex colours): lit the same
    way by the lights of the scene's largest lit draw, those of them that light from afar (no
    fall-off with distance or angle). A light that falls off is an object's own (a Luma's glow,
    Mario's lamp in a dark level): the levels were never lit by it, and traced it cast its
    object's shadow on them (Mario's, of the Luma's yellow light, a blue streak on Sky Station's
    floor). A scene with no lit draw leaves them as the game draws them (they still cast
    shadows and pass light on).
  - A light is where what gives it is, inside it: what is within 80 units of a light (Mario is
    some 150 tall) does not shade it. (The Luma beside Mario on Sky Station hid its own light
    from every shadow ray, so the light in the open counted it and the light traced never did:
    the level came out blue, missing the light's red and green.)
  - Either way the parts found add up to the part of the open light that reaches the surface
    (at most 1.2), which multiplies the game's own colours.
  - *Seen through* (`see_through_light`): each pixel also finds the nearest surface seen
    through in front of what it shows (alpha an eighth or more), lit the same way but with the
    light from around as in the open (no bounces: no noise, so it needs no denoiser), into a
    picture of its own with its distance in front of the camera. A thin surface lets the light
    behind it through, and others seen through do not shade it (a column of smoke shaded
    itself grey).
  - *Glows* (`glow_light`, since the seventh pass): each glow is taken for a surface that gives
    the light the console adds to the picture where it is drawn (its colour, by its alpha where
    it is added by it; cut out by its alpha test, where it has one), within 600 units. What the
    camera sees is lit by one point on one glow a pixel, with a shadow ray to it: picked from
    eight (a glowing draw, one of its triangles, a point on it, each at random) by the light each
    would give with nothing in the way, and weighed so that the light is right on average
    (resampled importance sampling). That light, times the surface's colour, is added to what
    the surface shows (as reflections are), so a surface the game draws dark is lit by it too.
    (Before, the first bounce of each path added up the glows it went through, the nearest four:
    the same light on average, but found by chance, in specks the denoisers smoothed away, and
    shaded only by what that bounce met.) A surface the game does not light that the first
    bounce meets (lava,
    a lit window) glows by what its colour is past the light that reaches it in the open, or
    past three quarters of white if that is less (a level's light is baked into its colours, and
    the game's lights do not show all of it).
  - Surfaces with a specular channel also send a glossy reflection ray, its light times the
    channel's material colour (and Fresnel's); their highlights are the console's own, from
    those channels. (Where nothing is told of what the surface is made of: see "Materials".)
  - *Surfaces that give light of their own* (`cs_material`, 17 December; the user's picture
    of a lava level with the shadows of its platforms lying on the lava): lava and embers are
    not shaded and light what is around them. A draw is one when three things say so
    together: the game does not light it, its textures move over it (the renderer sees its
    texture matrices change from one picture to the next: it flows), and the colour it shows
    on the whole, with the game's glows that lie on it added, is one only what glows has (red
    to orange with next to no blue). The colour is taken at 64 places spread over its
    triangles, a thread a place (`gathered`, then `cs_material_end` makes `emits` of the sums:
    a thread a draw looking at its places one after another took as long as the slowest
    draw's 64 in a row, half a millisecond of the card every picture). By colour alone a
    platform painted yellow, a red plant and a tower of orange wood gave light in other
    levels; told pixel by pixel, lava's bright parts were unshaded and the red between them
    shaded, in patches. Such a draw gets no shadow ray and is lit as in the open; a path that
    meets it takes its colour there as light (an orange patch lights what is over it orange,
    the crust beside it hardly) and ends, as nothing of the light from around comes through
    it; the game's glows that lie on it are marked and left out of `glow_light`, or their
    light would be counted twice. Checked in `KachikochiLavaGalaxy`: the lava sea (3,185
    triangles) and its pillars are told (all of their light their own), nothing in the five
    other levels is, and those are as before to 0.02 of 255.
  - Light is added in the console's way, to the display's values, not in linear light (that
    made the lit surfaces a third darker than the game's).
- **Materials** (17 December; "fully PBR textures", the user's words): where the HD texture
  pack says what a texture's surface is made of, the tracer lights it so. The pack's builder
  makes, for each of the game's textures, an entry in `materials.txt` (roughness, how much of
  a metal, and what the texture is for: a surface's colour, a reflection's or a highlight's
  picture, or numbers the stages read) and, for surfaces with a grain, two maps at twice the
  original's size: a normal map (`<key>.n.dds`, BC5) and a material map (`<key>.m.dds`, BC7:
  roughness, metal, how much light its hollows keep, and in alpha which texels give light of
  their own). See "HD texture pack". They are for the tracer alone and are read whether or not
  the pack's colour copies are shown.
  - *In the game*: every texture upload carries its key in the pack (`TextureUpload::content`);
    `find_scene` decides for each solid draw which of its stages' textures its colour is from
    (`materials::told`: a texture read by the vertices' own coordinates, not bent by another
    texture; a reflection's or a highlight's picture among the stages makes the surface glossy,
    a metal's reflection a metal; two surface textures mixed give numbers and no maps), asks a
    loader thread for that texture's maps the first time it is seen (no more read ahead than
    48 MiB the renderer has not taken; put in place within the HD copies' share of a frame and
    of the card's memory; let go of when unused for 1,800 scenes or when the setting is turned
    off) and gives the draw's record three words: the maps' slots, their sampler (linear, the
    texture's own wrapping), the coordinate and unit, and the numbers.
  - *Relief* (`material_at`): the normal map is read in a frame made from the triangle itself,
    the two ways its corners' places change with their texture coordinates, made square to the
    game's normal (the game's vertices carry no tangents), the other way out seen from behind
    and leaning the other way on every other tile where the texture repeats mirrored. A relief
    turned from the ray is bent back to face it.
  - *The lights' part*: found by the game's normal, as before, and denoised as before; what
    the relief makes of it is multiplied in after the denoiser, from two pictures `cs_direct`
    writes for every pixel with no noise (`out_shade`, `out_highlight`), so a surface's relief
    is as sharp as its texture whatever is smoothed of the light. For each light, the relief
    is lit as much more or less than the game's normal as light falling on the one and on the
    other is (with a tenth of the light added to both, so it fades where the game's normal
    turns from the light; at half strength on what the game does not light, whose light is
    baked by other lights). The lights that cast shadows and those that do not are kept apart,
    so that the relief in a shadow is the fill lights'. The part of the light from around that
    was taken from the lights' part (`LEAST_AROUND`) shows the lights' relief too: without it
    a wall in a room showed a quarter of its relief. The hollows multiply the light from
    around, on what the game lights (the others' baked light has theirs).
  - *Highlights*: of each light that casts shadows, by the GGX distribution with Smith's
    shadowing and Schlick's Fresnel term, from the relief's normal (a light's colour here is
    what a white matt surface gives back, so the light that falls is pi times it); as much of
    them as those lights reach the surface, which is told from the lights' part as denoised.
    A metal reflects by its texture's own colour, anything else a twenty-fifth, uncoloured.
    The console's own highlights (a specular channel) are left out of these draws (bit 23 of
    the raster draw's flags), and where the game gives a surface highlights it is taken for no
    rougher than 0.4.
  - *Reflections*: one ray a pixel of `cs_bounce`, reflected by one of the microfacets seen
    from the camera (Heitz 2018), times what such a surface reflects of all the light around
    it (Karis' fit), for surfaces smoother than a roughness of 0.62 (fading in from there to
    0.45); a rougher one reflects in all directions, as its diffuse light does already, and
    sends none. A smooth metal has no diffuse light, a rough one keeps the game's. Reflections
    of less than a hundredth of the light are not traced. (The game gives much of a level a
    faint highlight, grass too: with rays for all of it, two fifths of a picture were traced
    for a hundredth of the light, a fifth of the pass. Left out by the surface, not by chance
    from pixel to pixel: the card works a tile's pixels together, and thinning them by chance
    saved nothing.)
  - *Texels that give light of their own* (a lamp's glass, the cracks of a crust: the material
    map's alpha, for textures whose name says so and whose texels are hot or bright): not
    shaded, and a path that meets one takes its colour as light, on draws the game lights too.
  - *Ray Reconstruction* is given the relief's normal and the roughness, the albedo times what
    the diffuse light keeps, and what the surface reflects of the light around as its specular
    albedo. The denoiser's own guide stays the game's normal: it tells surfaces apart by it.
  - *Seen through*: only whether such a surface reflects is told (`reflection`): grass, leaves
    and smoke, rough by the pack, no longer mirror what is behind the camera; water and ice
    that show a copy of the screen always do.
  - Checked in the six levels with the game's denoiser and with Ray Reconstruction, HD copies
    on and off, the validation layer silent: stone and rock show their grain and cracks, the
    airship's statues and deck are metal with sharp highlights and reflections, the lava level
    is as above; a level with nothing glossy differs from the picture without materials by 2
    of 255 on average. `SB4_PT_MATERIALS=0` gives the picture without them.
- **Two kinds of light, traced apart** (since the eighth pass): `cs_direct` finds what each pixel
  shows and how much of the game's lights reaches it, for every pixel of every picture; `cs_bounce`
  traces the light from around, the glows and the reflections for one pixel of each two by two, in
  turn (`PHASES`), where the game's own denoiser follows, and for every pixel for Ray
  Reconstruction. What `cs_direct` met is handed on in a buffer (`met`). The first bounce's
  direction, the point of the light a shadow ray goes to and the reflection's spread are taken from
  a sequence that fills the square evenly over the pixels around and over the frames (`even_pair`).
- **Denoiser** (`denoise.wgsl`, written here): the game's lights' part is kept over the pictures
  before only within the least and the most of it that the pixels round it on the same surface show
  now (3x3), so a shadow is where it is now and only its soft edge is smoothed, with a 5x5 filter
  where such an edge is near. The light from around takes a pixel's from those traced round it
  (3x3 of them, the same surface), is gathered over up to 48 pictures (fewer where it changed by
  more than its noise), then 4 à-trous steps (3x3, steps 1 to 8) weighted by normal, by how far a
  place is off the other's plane, and by luminance against the variance. `cs_finish` puts the two
  together, with the surface's distance in alpha: the raster pass (`traced_light`) takes the light
  of the pixel round it whose surface is its own, where the one at its centre is not (an edge), and
  with none, lights it as in the open.
- **DLSS Ray Reconstruction** (`kits/dlss.rs`, `upscale.rs`): Streamline is asked for
  `kFeatureDLSS_RR` beside DLSS. Where its plugin loads (`sl.dlss_d.dll`, which loads
  `nvngx_dlssd.dll`: both in the DLSS kit, or NVIDIA's own newer copies where the NVIDIA app's
  DLSS override has put them in the driver's folder), runs on the card and the device has what it needs (else DLSS goes on
  without it, and the log says why), and Ray Reconstruction is on with DLSS upscaling: the
  tracer skips its own denoiser and writes three guides (albedo, specular albedo, and the normal
  with the roughness in w, in eye space, which is the tracer's world, so both of its matrices
  are the identity); the raster pass composes the light as traced; and the upscaler runs DLSS-D
  in place of DLSS, in the same modes (DLAA too), with the guides tagged at the drawn region. The
  picture is given as HDR light. A frame with nothing traced (no 3D scene, or the pipelines
  still compiling) gives it guides that change nothing (white, no specular, facing the camera),
  so that it is not swapped for DLSS and readied again at each (a wait for the GPU). If DLSS-D
  cannot be readied, or fails as it runs, DLSS upscales and the game's denoiser takes over from
  the next frame, for the rest of the run.
- **Into the picture**: the raster pass draws each traced draw with `fs_traced*`, its texture
  stages run twice (lit as the console lights it, and with the lit channels black: what the
  surface shows of itself, a glow), and the part of the light read at the pixel: own + (lit -
  own) x part + reflection and glow light (for an unlit draw, own is nothing: all of its colour
  is light). A draw seen through (bit 20 of its flags) takes the part of the nearest surface
  seen through at the pixel where it is that surface (its distance in front of the camera, the
  w its vertices give, within 3%; traced for every second pixel each way and gathered from those round
  it, see the branch's tenth pass, swimming); one further back is lit as that one where it is within 120
  units of it (a blade of grass behind another), or half as the solid surface behind it where
  it is that near to it (grass on the ground), and as in the open otherwise (17 December:
  all of them as in the open, grass in a wall's shadow was lit but for its nearest blades).
  The game's own shadows are not drawn. Everything else (the HUD, 2D layouts, other blended
  draws, the glows themselves, framebuffer copies, screen effects) is drawn as before, over or
  with it. The upscalers (DLSS, FSR 3, XeSS) get the picture, depth and motion
  as before: the tracer runs at their smaller size with their jitter.
- **Pipelines** are compiled on a thread of their own when path tracing is first wanted (the
  path tracer's is large: some 6 s the first time, the driver keeps it after); the game draws
  as ever until they are ready.
- **The tracer's pictures** (17 December, the eleventh pass): as wide as the render target and
  of the rows the scene's camera draws on, those the way the light is denoised uses, let go
  of when path tracing is off; and with no upscaler the pictures between two traced are lit
  by the last light too, as with one. See the eleventh pass under "Performance".
- **Where two lines of work met** (17 December: the materials and the tracer's memory and
  pacing on one branch, the four versions, the own FSR and the fixes for water and far clouds
  on the other, merged). The world maps' flag is bit 9 of the shader's `samples`: bit 23 of
  `native_lod`, which both had taken, says that the tracer gives a draw its highlights, and
  that word is full. `traced_light` clamps to the traced pictures' rows, then fades what is
  far; the nearest surface seen through is averaged over the pixels round it, and those
  behind it take its light as traced. The pass that marks water's glints for the upscalers
  is drawn only where motion is written: with no upscaler a picture lit again has the words
  of the picture before for the light alone, and that pass went into a render pass with no
  pictures of motion (the validation layer said so on Starshine Beach with four samples a
  pixel, every other picture lit again; nothing since). The count of the pictures that fit
  goes by the game's steady pace (`Pace::steady_period`), as the other rule does. The maps
  of the pack's surfaces are the builder's own files for the launcher (their size, and
  taking the pack away), are carried over with the other versions' textures when a pack is
  made again, and are made once the pack is in place: maps that cannot be made are said, and
  are no failed pack. Left: a pack that has no maps yet gets them from `sb4 build` or
  `sb4-hd-pack maps`, not from the launcher's row, whose Rebuild makes the whole pack again.
- **Limits checked**: 4096 + 16 sampled images and 512 + 16 samplers per stage, 42 storage
  buffers, 12 storage images, a storage buffer range of 256 MiB (the geometry arenas are read
  whole).
- **Development aids** (environment): `SB4_PT_DEBUG` (1 normals, 2 facing, 3 draw, 4 the
  lights' part, 5 the part from around, 6 albedo, 7 no reflections, 8 reflections alone with
  shiny surfaces red, 9 the glows' light alone; each times the surface's colour, as the light
  is; plus, to time each part, 16 without the layer seen through, 32 without the glows, 64
  without what is seen through in shadow rays, 128 without the draws seen through and the
  glows in the scene, 256 and 512 without what is cut out in the shadow rays and the rays of
  the paths past the first surface, 1024 and 2048 with their shadow rays at most 600 units
  long, or none, 4096 with no path ending by chance, and the five of the sixth pass),
  `SB4_PT_LOG` (what was taken, by part,
  and why the rest was not, the blended draws left out by their blend and depth modes, the
  draws of framebuffer copies, and the main lights: their channels and each light's colour and
  place),
  `SB4_PT_LIST=<records>` (the large draws once), `SB4_PT_FLIP=0`, `SB4_PT_LIGHT`, `SB4_PT_SKY`
  (gains), `SB4_PT_DENOISE=0`; to time and compare builds of the tracer, `SB4_TRACE_TIMER`,
  `SB4_PT_SHADER`, `SB4_PT_SHADER_B`, `SB4_PT_CYCLE` and `SB4_PT_PATHS` (see the sixth pass), and
  `SB4_PT_STATS=<folder>` (the registers and code of each pipeline, AMD: see the branch's eleventh pass).
  Since 17 December: `SB4_PT_DEBUG` 10 (how much each surface gives light of its own: green
  for all of it, blue for none), 11 (the colour it was told by), 12 (which way the relief
  faces), 13 (roughness red, metal green, hollows blue; 12 and 13 dark where nothing is told),
  14 (the lights' part and the highlights alone); `SB4_PT_EMITS` (the log says, every 600
  pictures, each unlit solid draw's share, colour and whether its textures move);
  `SB4_PT_MATERIALS=0` (nothing told of any material) and `SB4_PT_GIVES=0` (no draw told to
  give light: to time that pass). `SB4_PT_FITS=<a>,<b>,<c>` gives other shares of the time
  between game frames for the pictures shown with no upscaler (see the eleventh pass). `SB4_PT_LOG`'s line also says which shapes were left out
  (points, lines, depth textures, glow working draws, culled) and how many draws' kept
  geometry was not placed or lay past the arenas read: in the six levels, one or two depth
  texture draws a picture and nothing else.
- **Facing**: on an RTX 5090 the ray tracer takes a triangle's front from the other winding
  than GX's (found with `SB4_PT_DEBUG=2`), so it is turned by default.

**Frame times** (RTX 5090, driver 621.47, 1920x1080 window, Yoshi Star Galaxy from its start,
frames 2500 to the end of a 56 s run; GPU time per frame, median):

| Picture | Raster | Path traced, 2 bounces | Before closed rooms, see-through and glows |
|---|---|---|---|
| 1920x1080, MSAA 4x, no upscaler | 0.14 ms | 6.73 ms | 4.63 ms |
| DLSS, Quality (1280x720 drawn) | 0.47 ms | 3.75 ms | 2.79 ms |
| DLSS, Quality, with Ray Reconstruction | - | 4.09 ms | 3.11 ms |
| FSR 3.1, Quality (1280x720 drawn) | 0.24 ms | 3.53 ms | 2.56 ms |
| XeSS 2, Quality (1280x720 drawn) | 0.65 ms | 3.95 ms | 2.98 ms |

(The frame log's `gpu_us`: the graphics card's time for the whole frame, upscaler included. The
runs drew the game's own 60 frames a second and none between, each alone on the graphics card;
95% of frames are within 0.1 ms of the median. What the light of closed rooms, see-through
draws and glows added, timed part by part with DLSS Quality (`SB4_PT_DEBUG`'s timing switches,
on the build before reflections were scaled by the game's highlights, 4.7 ms): the see-through
draws and glows 0.3 ms, the shadow rays of the surfaces paths meet 0.4 ms, the second bounce
0.85 ms (0.6 ms with paths ending by chance), the rest the shading of the surfaces paths meet,
with their lights, which the game's levels' surfaces had none of before; reflections only where
the game's highlights are not dark then took a millisecond off. Scripts and logs:
`C:\dev\sb4-test\pt` (`t7-runs.sh`, `p5-runs.sh`, `levels.sh`). The Vulkan
validation layer says nothing, with the game's denoiser, with Ray Reconstruction and with XeSS.)

**Approximate or missing**

- Only the nearest surface seen through at a pixel has its light traced; those further back
  in the same pixel take its light, or the solid surface's behind them, where they are near
  either, and are drawn as in the open otherwise. Surfaces seen through get no bounces (the light
  from around as in the open), and are lit from the side the light is, by the middle of each
  light (hard shadows): this layer is not denoised, and a point of the light that changed from
  pixel to pixel and picture to picture (`even_pair`) speckled foam and spray where a shadow
  ended in a checker of dots that came out different each picture (Starshine Beach's shore, seen
  without an upscaler: 5.6 times the raster's up-and-back changes of a pixel, 1.0 times after).
  They cast shadows on what the camera sees, not on what is seen in a bounce, and hide none of
  the light from around.
- Glows light only what the camera sees (not the surfaces bounces meet), and surfaces that
  give light of their own (lava) others through the paths that meet them (no shadow rays
  toward them: their light is gathered by chance and smoothed by the denoiser). A lit
  surface's own glow lights others only where the pack's material map marks its texels.
- With no upscaler too, a picture between two traced is lit by the last one's light, each
  surface by what it had where it was: what moved in the light since (a shadow's edge, what a
  metal reflects, a highlight) is a picture late there, some eight milliseconds.
- A surface is told to give light of its own only where its textures move: one that glows and
  stands still (a lamp drawn unlit) does so by its texels alone, where the pack marks them.
- Materials are told by the textures' names and pictures (see "HD texture pack"): a texture
  with no telling name is a plain surface of middling roughness, and the relief is that of
  the picture's own light and dark, not of a modelled surface. The game's vertices have no
  tangents: a normal map's frame is each triangle's own, so the relief's light can change a
  little across the edge of two triangles the texture is laid on differently. The relief of
  the lights that cast no shadows is added without their colour (a hue's worth of error where
  a fill light is strongly coloured). Highlights are of the lights that cast shadows only, and
  where such a light gives less than a thirtieth of a surface's light in the open (it grazes
  the surface as the game has it) there are none. Reflections are of what the scene holds:
  the sky's picture and the game's ambient light stand in for what a ray leaves the scene to.
- What shows a framebuffer copy (the game's screen effects, a picture of the screen) is drawn
  as it is, not traced.
- The levels' baked light is relit by the lights of the scene's largest lit draw: a level whose
  lit draws are lit otherwise than the level looks lit gets shadows in the wrong direction.
- Corners and narrow passages are darker than the game draws them (by up to two fifths, as what
  stands within 120 units takes some of the light from around): the game has no such
  shading.
- Only the main camera's view: a picture in a picture is drawn as before.
- Kept geometry past the first 16 arenas is left out of the scene (not reached in the levels
  played).
- Not in a VR headset (the picture made for it is drawn as before).
- AMD's own denoiser (FSR's "Ray Regeneration") is for DirectX 12 only, so AMD cards keep the
  game's denoiser (with FSR 3 as the upscaler). Run on a Radeon RX 7900 XT (the eighth pass); not
  on Intel cards.
- The shadows are of what the game draws: it does not draw what is out of sight, so a thing just
  past the picture's edge casts none into it.

## HD texture pack

Built on the player's machine from their own files, never shipped: `tools/hd-pack` (its own
cargo workspace, for its GPU inference stack) finds every texture in `extracted/` (J3D models,
TPL layout pictures, BRFNT font sheets, JPA particles, BTI files, inside Yaz0/RARC/U8
archives, and the parts of Mii faces), 3,553 distinct ones. Every one with a picture in it gets
a copy four times as large each way (recipe 8): 3,399 copies, and 99 more for textures with
painted mip levels, 1.31 GB, about 50 minutes on a Radeon RX 7900 XT (80 before the builder was made faster, see *Build speed* below). The 154 without are of one colour
(78) or would be the same picture (76), see *What has no copy*. Until recipe 6, 257 textures were left as the originals because their copies were bad
and 25 because they were small; all of them have copies now.

- **The original, cleaned first**: most of the game's colour textures carry ordered dither from
  when their colours were cut down for the console: one checkerboard of a few 255ths, in step
  over the whole texture (a single sharp peak at the corner of its spectrum). A network takes it
  for drawn detail and turns it into hatching, weave and brush strokes, which is what earlier
  recipes' copies were most often found wrong for. So it is taken out before anything is made
  (`clean::without_checker`, by up to two and a half times its strength over the whole texture;
  a texture without one is left alone), and the 5- and 6-bit formats are unrounded by half a
  step (`clean::unrounded`: the smoothest picture that still stores to the same texels). The
  copy is made from, and measured against, that cleaned original.
- **Upscaling**: 4x models run on the GPU with Burn (Vulkan), in tiles of up to 256 texels with
  16 of padding that follows each texture's wrap mode (clamp, repeat, mirror), so tiles and
  repeating edges meet without seams. Alpha is upscaled on its own; cut-out alpha stays cut-out.
  Intensity and gray textures go through once.
- **Build speed**: nearly all of the time is the graphics card's, in the networks (the checks, the
  mip levels and the cleaning are about a twentieth; BC7 compression runs on other threads), and
  DAT, the surface network, is about half of it. What makes it quicker, all of it without
  changing the recipe (a pack half built by the older builder goes on with this one, and the
  stamp is the same): the networks run in half precision where the card supports it (the two
  ESRGANs and the transparency network wholly; DAT in the layers that hold its work, with the
  norms, the sums over a whole image and the stream that runs through its blocks in full
  precision, because every part of it in half precision draws noise), checked at the start of the
  build by drawing a test picture both ways (a card or driver whose half precision differs is
  run in full precision, as is a build with `--full-precision`; and a tile that comes out of half
  precision with values that are not numbers is drawn again in full precision); the networks' drawings of a
  texture are kept when its copy is made again gentler, so they are not drawn twice; and two
  textures are made at once, so the card has the next one's tiles queued while the first one's
  checks and mip levels are on the processor, within a budget of texels in the making
  (`pack::TEXELS_AT_ONCE`) that keeps large textures from filling the memory. A copy in half
  precision differs from one in full precision by under 1/255 in 99.97% of its texels (6 at
  most), and all 36 copies of a test slice came out the same way (network, gentle, smooth).
  Measured on the Radeon RX 7900 XT with other work running on the card, the old and the new
  builder back to back on slices of 28 and 47 textures (0.7 and 1.3 M texels), five pairs: the
  copies took 1.6 to 2.7 times less time (the middle one 2.0), about 9k texels a second before
  and about 18k after. The model start-up is longer by the half-precision check (35 to 90 s with
  the card busy), which a build of the whole pack does not notice. From that, the whole pack
  takes about 50 minutes there, against 80.
  Short dispatches (`nets/dispatch.rs`): every convolution and linear layer is cut into pieces of at most
  1.7 billion multiply-adds, rows of the picture and tokens at a time, so that no dispatch of the card holds up the
  windows that draw beside the builder for more than a few milliseconds (20 to 50 ms before; see *Launcher frame
  times*). The values come out to the bit as before, in full and half precision (checked by drawing a test picture
  with and without through `sb4-hd-pack raw`, in half precision with a temporary switch of it); a build of 200 textures takes 8 to 12 per cent longer, the first use of the
  new shapes, and the frames of a launcher beside it over 25 ms are a quarter as many.
  Not done: persisting the tuning of the card's kernels between runs (the library needs a new
  crate for that), fewer distinct tile shapes (square tiles would cost a fifth more work), and
  tiles of small textures in one run (the card's per-run cost shows on the 64-texel ones, about
  a tenth of the time).
- **Which model**: four share the work (`tools/hd-pack/src/upscale.rs`, `Upscaler::make`).
  Alpha channels and the letter sheets of fonts go through 4xHDcube-Alpha. Colour is drawn by
  three: the faithful 4xHDcube3, 4x-PBRify_UpscalerV4 (made for material surfaces) and
  4xHDcubeDigital-A, and on a texture of one value per texel (a mask, a glow, a shade map) by
  the alpha model as well. Each of them invents things of its own on some textures (HDcube3
  cells on smooth stone and specks in grass, PBRify strokes, scratches and jagged outlines on
  drawn art), and no two the same; what they draw alike is what the texture has. So a copy
  starts from the original enlarged smoothly (a cubic through the texels, `clean::cubic`), takes
  strong lines (rough, and running one way: an outline, a letter's stroke, the rim of an eye;
  `clean::lines`) from HDcube3 alone, which draws their whole length one way, and takes
  everything finer only where every network differs from the smooth enlargement the same way,
  by the least of them (`clean::agreed`).
- **Held to the original**: a copy may differ from the smooth enlargement by twice the
  original's roughness around the texel and no more (`clean::gate`): a hard edge has the
  roughness for being drawn as sharp as it can be, a glow or an even gradient has none and stays
  as soft as it is. And no texel of a copy may leave the range of the original's 3x3 texels
  around it by more than 15% of that range (`clean::within_range`): no bright fringe beside an
  edge, no outline darker than what it outlines. CMPR textures get their colour spread under
  transparent texels first, so edges do not darken. Only black see-through texels are filled this way and stay
  black in the copy: a CMPR block's see-through texel has the colour half-way between the block's two, the
  game's decoder keeps it, and a surface that ignores alpha shows it. Hundreds of the game's opaque textures
  have such texels, most often a one-texel border in the surface's own colour (the miniature galaxies' grass
  and stone); painted black, as every see-through texel was until recipe 3, they drew a grid of black lines
  wherever the texture repeats. The weights are downloaded at build time, pinned by SHA-256,
  into `hd/models`; DAT, ESRGAN and Compact networks are implemented in Rust.
- **Fidelity, and no refusals**: each copy is brought back to the original's size and compared with it
  (`tools/hd-pack/src/fidelity.rs`). Colour or brightness the networks shifted over areas is put
  back in every copy; where they smoothed away fine grain (keeping under three quarters of what
  plain magnification keeps), the cleaned original's fine detail is put back too, leaving out
  differences of 2/255 or less. Until recipe 6 a copy that differed from the original by over
  5.75/255 more than plain magnification does was refused and the game kept the original; now
  it is made again *gentle* (the gate at three tenths: sharper than the original drawn larger,
  but a soft thing stays soft), and if that strays too, *smooth* (the smooth enlargement alone,
  which cannot stray). A smooth copy is the cleaned texture drawn larger and nothing
  else: nothing is put back into it. A texture that is noise from texel to texel (fine detail of 25/255 or
  more making up most of its variation) goes straight to the smooth copy: a network can only
  invent something else there. `made.txt` in the pack says how each copy came out.
- **By hand** (`tools/hd-pack/src/reviewed.txt`): no measure tells a soft glow that should stay
  soft from a blurred shape that should come out crisp when both have the same texels, so the
  textures whose copy by the rule was found wrong (on review sheets, or in the game) are listed
  by key with how they are made instead: `gentle` or `smooth`, or `leave` for one the game
  reads as numbers or one that cannot be told from another: a copy is known by the largest level
  alone, and three gratings have other levels below it in one model than in another (a fence of
  Bowser Jr.'s fleet has twice the bars from its second level on, and showed every other one
  missing). Recipe 7's copies were all laid out beside their originals
  (`sb4-hd-pack audit --worst 4000 --min-detail 0 --sheets`) and looked through by fourteen
  Sonnet viewers, each flag checked by a second: 142 flagged (4%), 126 confirmed, mostly soft
  effects drawn crisp (steam, sparkles, clouds) and patches with hard borders on a few rocks.
  Those were made again gentle and looked through once more; the 29 still found wrong are made
  smooth. A last pass over the finished pack flagged 57 more (56 confirmed, six of them plain
  at a glance): its gentle ones went to smooth and its 22 others were listed as gentle, and
  those 22 have not been looked at again. A viewer's row number is checked against the key
  printed on the sheet: eight flags in all named the right texture on the wrong sheet. Viewers
  do not agree with themselves from pass to pass (each pass flags about one copy in a hundred
  the pass before let through), so "a pass with nothing flagged" is not to be had; what is
  flagged and confirmed steps down a level, and a smooth copy cannot be wrong that way. The
  list has 166 textures (94 gentle, 69 smooth, 3 gratings left): one of the smooth ones is from the
  game, a miniature's water effect whose softness is what the effect is made of, and six are from
  recorded frames of every level drawn with the pack and without (see *Checking pictures against the
  console's*), reflection maps whose soft spots of light came out as hard dots. (Recipe 6 drew 42 such
  maps wrong, small in a picture that is faithful otherwise: the shine on the glass of Bowser Jr.'s
  machines. Recipe 7 draws the other 36 as soft as they are.) Before those nine were listed, the pack had 3,061
  copies by the networks, 102 gentle and 103 smooth (19 of those noise, the rest listed or of a
  listed one's group).
- **What has no copy** (the game keeps the original): a texture of one colour; a texture whose
  copy would be the same picture (no texel differing from the original drawn larger by more
  than 2/255: even gradients, soft fills; `pack::same_picture`); a texture the list says to
  leave. In the game, whatever the pack holds: a draw that reads a texture as numbers (an
  indirect map's offsets, a depth texture) binds the exact original, and framebuffer copies
  and textures the game makes while it runs are not in the pack at all.
- **One pack for every version** (SB4E01, SB4P01, SB4J01, SB4W01; 17 Dec): a copy is found by the
  key of what is in the texture, so a pack made from the North American files works with the
  European, Japanese and Asian programs as it is: what the versions share (3,517 of Europe's
  3,682 textures, 3,410 of Japan's 3,524 and of Asia's 3,513) has its copy, and what each has
  of its own (Europe 165, Japan 114, Asia 103; their translated pictures, font sheets and
  controller-strap pictures, Asia's title logo) keeps the game's own, which the game says once in
  its log. `sb4-hd-pack build <that version's files>` makes those and keeps everything there:
  a pack built the same way is added to in place, never cleared for being another version's
  (`prepare` clears only a pack of another stamp), and a pack made anew beside a finished one
  (`--again`, an older recipe of the same stamp) copies in what the old one holds of textures
  the new one was not made for (`carry_over_other_versions`; a pack of another recipe is not
  carried, its copies are not this recipe's). The manifest (`pack.toml`) gains
  `versions = "SB4E01 SB4P01"`, the game IDs whose files a whole build was made from (not a
  `--limit` or `--only` one); a manifest without the line, a pack of recipe 8 and older, stays
  valid and is a pack made for SB4E01. Its `textures` counts what is in the pack, not what the
  last build's files hold. `sb4-hd-pack missing <files> --pack <dir>` says how many textures a
  build from those files would make (3 s): against a pack that has all of America's it says 165, 114 and 103
  with 4.63, 2.66 and 3.31 million texels, as `run/fg-play/hd-summary.txt` counts them.
  The launcher asks it (`manage::lacking`, once for the files chosen and the pack as it is, kept
  while neither changes, from one start to the next too, in a file beside the settings) and, for a pack of the recipe made now that lacks something, says so
  ("The pack lacks 165 textures of the version for Europe") with what making them takes, and its
  button is *Add Textures*, which runs the build without `--again`, in place. Without the builder
  built, the manifest's versions answer, without a number. Measured (the owner's recipe 6 pack,
  copied and stamped as recipe 8 for the test, as a pack of recipe 8 America's would be; the
  builder alone on the card by the scripts' lock, two runs each): Europe's files made 324 copies
  (4.9 M texels, 161 of them America's textures that a recipe 6 pack does not have) in 436 and
  378 s with the models' start, Japan's 114 in 117 and 107 s, Asia's 82 (21 more came out the
  same picture and are left as they are) in 122 and 115 s; 38,000 texels a second for a version's own
  textures, 15,000 with the older ones among them, 35 to 105 s to start; the pack grew by 292 MB
  (28 bytes a texel). The launcher says about 5 min for Europe's own (20,000 texels a second and
  90 s: over for the other two, which took 2). The new copies were laid beside their originals
  (German, Japanese and traditional Chinese text of the controller-strap pictures and the Asian title logo):
  sharper, no invented letters. Not tried: a pack that is wholly America's recipe 8 (the
  owner's is recipe 6, and is not to be rebuilt), so the Europe figure includes the 161.
  The game shows the pack of each version; a pack of another is told in its log.
  The room: a whole pack is 1.31 GB, the models 276 MB, and the builder's own build folder
  (`tools/hd-pack/target`, a clean release build, 12 min) 3.16 GB; a rebuild needs the new pack
  beside the old one. So `PACK_ROOM_GB` is 1.5, `BUILDER_ROOM_GB` 3.3 (asked only while the builder is not built)
  and the models are asked for apart, in the launcher and in `sb4 build` (4 GB was none of these).
  A swap cut off between `pack` becoming `pack.old` and `pack.next` becoming `pack` is finished by
  the launcher at its next look (`manage::finish_swap`, under the build lock, the builder's own
  `settle`); a build is started with a pipe on its input and `--watch-stdin`, and ends when
  the launcher ends however abruptly (the system closes the pipe; also Cargo, by
  `PR_SET_PDEATHSIG` on Linux; not run on Linux or macOS); and a finished build says that a game
  that is running shows the textures from its next start.
- **Mipmaps**: the HD texture has two more levels than the original. Level 0 is the copy and
  level 1 halves it. From level 2, the original's size, the levels are the original's own: each
  halves the one above, except levels the game drew differently from a filtered copy (some are),
  which are kept as drawn. Surfaces no larger on screen than the console drew them look as they
  did. Below the original's smallest level the chain goes on down to one texel (plain means for
  the intensity formats, whose alpha is brightness; colour weighted by alpha otherwise): the game
  never samples that far, but the VR theater's room draws its scenery much smaller than the
  console did, and without those levels a sky's stars sparkle as the head moves.
- **Painted mip levels** (see *Painted mip levels* under graphics): a texture whose levels are
  painted to change with distance is picked level by level as the console picks them, so the
  chain above is no use to it. Such textures (101, among them cloud layers, lava and
  Starship Mario's turf) get a second copy (recipe 8): the game's own levels, each four times the
  size of the game's level, under `sb4_hd::painted_key`, a hash of the usual key and every one
  of the game's levels. The game asks for it and samples it at the console's levels (where the
  colour is painted the sampler's bias takes back the two levels a texture four times the size
  answers further down; where only the alpha is, the shader names the level itself), when the
  picture is at least 1.75 times the console's size; smaller, such a copy is finer than the
  pixels, and the texture shows its original. The key holds every level because one largest
  level comes with different smaller ones: Yoshi Star's far cloud layer is two textures with the
  same largest level (`W1SkyFarCloud`), whose levels 3 to 5 are painted two ways (an average grey
  of 195, 240 and 255 in one, 145, 162 and 164 in the other); one copy, known by the largest
  level, stood in for both, and the layer came out thinner. The scanner keeps every texture that
  shares a largest level with others, and the builder makes a copy for each way its levels are
  painted (99 copies for 95 textures; the other six are of one colour or keep the game's own
  for the usual reasons). With them, the sky's average colour over the clouds is the original's to
  a tenth of a level (frames 2,800 to 3,200 of a Yoshi Star run at 1920x1080), and Starship Mario's
  far clouds are the same clouds, sharper. `SB4_PAINTED_HD=0` leaves the copies unused; a pack
  built without them (recipe 7) says so in the log, and the textures keep the game's own.
- **Files**: one BC7 DDS per texture in `hd/pack`, named by a 64-bit XXH3 of the texture's format, size, palette and largest level's
  bytes, the same key the game computes from the bytes it uploads. `pack.toml` is written last
  and marks the pack complete; `build.txt` holds the layout version, how copies are made (the recipe),
  the four models and their SHA-256, the treatment and the fidelity thresholds, and a pack
  built with different ones starts over (every copy of recipe 7 differs from
  recipe 6's). Recipe 8 only adds to recipe 7 (the Mii face parts and the copies for painted
  mip levels), so a recipe 7 pack is brought up to it in place: `sb4 build` keeps its 3,160
  copies and makes the 320 textures' worth that recipe 8 adds, about 8 minutes (measured before the builder was made faster). A texture left without a copy leaves an empty `<key>.original` file, so a
  repeated build does not make it again. A build that only adds to a pack, or makes some of it
  again (*A change to the list*, below), works in its folder and keeps its manifest meanwhile. A pack
  that has to start over (another recipe, layout or models) is built beside a finished one, in
  `hd/pack.next`, so the old one stays in use for the hour or so it takes and after a build that
  breaks off; a build cut off there is picked up when its stamp fits, else cleared. When it is
  finished `hd/pack` is renamed to `hd/pack.old`, `pack.next` to `pack`, and the old one deleted.
  A rename refused (a running game has a file open) leaves the finished `pack.next`, and the next
  build puts it in place first thing, making nothing again; a build killed between the renames is
  put right the same way. One build at a time works on a pack (`hd/pack.lock`, beside the folder so
  that renaming it is not blocked; held by the running program, so a build that is killed leaves
  none). The launcher's updater builds the pack when `sb4_hd::is_wanted` (one finished, or begun
  in `hd/pack` or `hd/pack.next`), so a pack broken off is finished by the next update.
- **In the game**: the texture cache keeps the original and the HD copy as separate GPU images.
  Copies are read and decoded on four background threads and swapped in, about 6 MB (and 16
  copies) a game frame, less in one that has textures and models of its own to put in place, so
  loading never stalls a frame and a texture shows its original until its copy is ready (the
  copies of a whole level take a few tenths of a second to come in). One copy always goes in. The
  sampler's LOD range is moved down by the levels the copy adds (two for the pack's 4x; worked out
  from the copy's size, see *Texture packs and texture dumping*), so the game's own LOD bias and clamps keep their
  meaning. Indirect-texture maps and textures read as depth always use the exact original, and so
  does a draw that reads a texture without smoothing, texel by texel: the wall of lights behind the
  bosses' tower has one for the colour of each light, and its copy put several colours in each (a
  picture of the player's own pack is shown there all the same, and where that picture is refused
  the texture keeps its own texels, never the built copy). GPUs
  without BC7 get the copies decoded to RGBA8. `SB4_HD_PACK=<folder>` names another pack to
  try, and `SB4_TEX_LOG=<file>` lists every texture the game binds with its key and whether it
  is shown as a picture or read as numbers (with `SB4_TEX_LOG_BYTES=<folder>` beside it, the raw
  bytes of each one's largest level too, for `sb4-hd-pack find`: a development aid for the
  builder, not the texture dump of *Texture packs and texture dumping*, which writes pictures).
- **In the launcher**: every game picture and font sheet it draws takes its copy from the same
  pack, uploaded at 4x and 2x beside the original; with no mipmaps in egui, each draw picks the
  sharpest one that is not shrunk by more than half again. It follows the HD textures switch as
  it is flipped. A picture the look uses twice (its font for two faces, a sky in two layers) is
  uploaded once, matched by its pixels; with the pack the launcher settles at the same working
  set as without it (about 230 MB), and starts in about 1.2 s.
- **A change to the list**: `made.txt` records, beside how each copy came out, what the list
  asked for it then; a build compares that with what the list asks now (a texture's own entry or
  the gentlest of its group's) and makes again the textures for which it differs, and no
  others, so an entry added, changed or taken off reaches a finished pack with the next build.
  What decides a copy and is in neither the list nor `build.txt` (the flatness and line
  thresholds, the noise share, the most dither taken out) is tied to the recipe by a test:
  changing one without raising the recipe fails it. A group is made alike in as many passes as
  it takes: a copy made again gentle can come out smooth, and the rest of its group follows.
- **Mii faces**: the parts of Mii faces (eyes, brows, mouths and the rest) are stored in the Mii
  library's own resource file (`ObjectData/MiiFaceDatabase.arc:RFL_Res.dat`): its size, then
  eighteen sections' offsets, and in each section a count, a largest size and the parts'
  offsets; the parts of eight of the sections are BTI pictures. The game puts faces together
  from them while it runs. The scanner reads them (141 textures) and the builder draws them as
  the game's drawn art (136 copies; the other five are blank). Of 638 textures the game bound in
  eleven runs (title, hub, a world map, eight galaxies), 628 were ones the scanner listed before
  it read the Mii parts; the other ten were such parts, blank buffers, a 4x4 built into the
  program and textures made while the game runs. In a run through the file select and
  Starship Mario, six of the seven textures bound that the scanner did not list were Mii parts, found
  in the file at the offsets the reader gives them.
- **Material maps** (17 December, `tools/hd-pack/src/maps.rs`; for the path tracer, see
  "Materials" under "Path tracing"): after the colour copies, the builder says of every
  texture what its surface is made of, in `materials.txt` (a line a texture: its key, flags,
  roughness and metal as bytes, and a mark), and writes for surfaces with a grain a normal
  map `<key>.n.dds` (BC5, x and y of the relief's normal) and a material map `<key>.m.dds`
  (BC7: roughness, metal, how much light the hollows keep, and in alpha 255 less how much of
  the texel is light of its own), both at twice the original's size with every mip level
  (roughness raised in the smaller ones by what their normals average away, Toksvig's way).
  No network and no download: 3,553 textures in 12 s, a pack of 1.2 GB grows to 1.5 GB
  (1,214 normal maps, 1,592 material maps; 1,961 textures are plain surfaces by their numbers
  alone, 244 a reflection's or a highlight's picture, 25 give light of their own).
  - *What a texture is* is told by its name's words (`told`; never by the file it is in): a
    reflection's picture (`Env`, `Kankyo`, `Ref`) or a highlight's makes the surface drawn
    with it glossy; what the stages read as numbers (indirect, mask, noise, ramp, shadow) is
    nothing of a surface; then the material the name says, each with a usual roughness (rust,
    metal, ice and glass, rock and stone and wood, grass and leaves, cloth, snow, the parts of
    a body, signs and pictures), then water (smooth), smoke and cloud (rough), the sky (plain),
    and otherwise a surface of middling roughness. Rock that lies in water is rock: the
    materials come first.
  - *Relief* is made from the picture's own light and dark, with what is slow across it taken
    out (a shade painted across a texture is not a slope) and long lines kept down (a drawn
    seam is not a ridge), as strong as the class says against the picture's usual slope, and
    never steeper than 50 degrees. Only for textures that repeat over a surface: a sheet painted
    for one model (a face, a sign: clamped) has none. Half as much for what is cut out or seen
    through.
  - *Light of its own* is marked only where the name says so (lava, magma, fire, lamp, glow,
    light, window) and the texel is hot (red to yellow with next to no blue) or bright.
  - *By hand*: `pbr.txt` (empty as shipped) takes a word a key: `plain`, `flat`, `metal`,
    `glows`, `dull`, with the same tests as `reviewed.txt`.
  - *Kept up to date*: each entry's mark is its colour copy's with that of what was decided
    of it, so a new copy, a changed rule or a word in the hand list makes that texture again
    and no other (a second run keeps all 3,553, in under a second); a recipe number
    (`maps::RECIPE`) makes all of them again. `sb4 build` and `sb4 hd-pack` run it after the
    colour build, under the same lock; `sb4-hd-pack maps <extracted> --pack <dir>` alone, and
    with `--sheets <dir>` writes pictures of colour, normals, material and light side by side.
  - The game reads the list at its start where the pack has one, whether or not the HD copies
    are shown, and the maps as surfaces are seen (see "Materials"). A pack built before this
    has none: the tracer then lights every surface as before.
- **Tools for looking**: `sb4-hd-pack stock` lists every texture and what the pack holds for
  it; `try` makes some textures' copies several ways side by side; `audit --sheets` lays every
  copy beside its original; `find` says which game file holds given bytes.

## Texture packs and texture dumping

Beside the pack it builds, the game shows a texture pack made by other people, and writes its
own textures out for people who make one. Both use the Dolphin emulator's format, taken from
Dolphin's source (`VideoCommon/TextureInfo.cpp`, `HiresTextures.cpp`,
`Assets/TextureAssetUtils.cpp`, `Assets/CustomTextureData.cpp`, `TextureUtils.cpp`), so a pack
made for the game in Dolphin works here and a dump made here suits a pack for Dolphin.

- **Names** (`crates/hd/src/dolphin.rs`): `tex1_<width>x<height>[_m]_<texture hash>[_<palette
  hash>]_<format>`. `_m` is there when the game samples the texture with a mipmap filter,
  whatever number of levels that leaves it (the texture cache's key carries it, `mipmapped`).
  The texture hash is XXH64, seed 0, of the largest level's bytes as the console stores them
  (the same bytes the built pack's key is made of); the palette hash, for the paletted formats
  only, is XXH64 of the palette's entries from the lowest to the highest index the texture
  uses (for the 14-bit format Dolphin reads one byte of each texel there, and so does this).
  Sixteen lower-case hex digits each; the format is the console's number in decimal. A pack
  may put `$` for the palette hash (any palette) or for the texture hash (any texture with that
  palette); a file is looked for by the exact name first, then those two, as Dolphin does.
  Then, which Dolphin does not do, the same two as the other way of sampling would name the
  texture (`_m` taken off or put on: one texture is drawn both ways by different models, and a
  pack made by hand holds one picture of it, which would otherwise show in some places and the
  built pack's copy or the original in others), and last the wildcard for any texture of the
  size (not carried over to the other name: too broad). Capitals in a file's name make no
  difference (a pack made on Windows may have its hashes in capitals).
- **A pack** (`crates/hd/src/community.rs`) is a folder with any folders inside it: every
  `tex1_*.png` and `tex1_*.dds` is a texture's picture, of any size. Where two files have one
  name the first by path is used. PNG of any kind (palette, grey, 16-bit) is read as RGBA8.
  DDS is read as BC1, BC2, BC3 or BC7 blocks (the old DXT1/3/5 headers or the DX10 one) or as
  plain texels of 24 or 32 bits, with the levels the file holds. Smaller levels may also be
  files of their own, `<name>_mip1`, `_mip2` and so on, each half the one before; a level of
  another size ends the chain, as in Dolphin. Levels still missing are made by halving,
  colours weighted by how opaque they are, for which a compressed picture without all its
  levels is decoded (Dolphin shows such a picture with the levels it has, so a lone PNG
  shimmers in the distance there; here it does not).
- **In the game.** The setting names a folder (`graphics.texture_pack_folder`) and a switch
  (`graphics.texture_pack`); the folder is read once at the start. A texture the pack has a
  picture for shows that; any other keeps the built pack's copy if that is on and has one, or
  the original (`TextureCache::resolve`, `HdCopy::Community` before `HdCopy::Built`). The
  rules for what must stay as the game has it are the built pack's own: a draw that reads a
  texture as data (an indirect map, a depth texture) gets the exact bytes, framebuffer copies
  are never replaced, and a texture with painted mip levels keeps its own levels unless the
  picture has one painted by its maker for each of them: a file marked `_arb` (as Dolphin
  marks them) whose levels, in the file or in its `_mip<n>` files, reach the texture's
  smallest (a `_mip<n>` file whose header gives another size ends them, as reading it does;
  one damaged further in is found when it is loaded, and the picture is then turned away, said
  in the log, for the built copy where there is one). Such a picture is sampled level for
  level, the game's level n its level n (as the built pack's copies for those textures are,
  `HdShown::Painted`), and like them only while the picture is drawn at 1.75 times the
  console's size or more: below that the game's own levels are kept. One with fewer levels,
  or not marked `_arb`, leaves the game's own. The pictures are read
  and decoded on the threads that read the built pack's copies (`crates/render/src/hd.rs`),
  PNG included, and put in place within the same budget a frame; the original shows until
  then. A picture that cannot be read or is larger than a picture may be (said in the log), or
  that the GPU does not take once read (no room for its image or for staging it), gives way
  to the built pack's copy, as if the pack had no picture for that texture; where a draw reads
  the texture without smoothing, to the game's own (see *HD texture pack*).
- **A pack is a stranger's files**, so what one picture may cost is bounded before anything is
  decoded (`community::Limits`): at most 16 times its texture each way, 4096 by 4096 texels
  (the game's largest texture is 512 by 512), the GPU's largest side, and a file of 96 MiB,
  asked of the file system before the file is read. A PNG's rows are decoded into the buffer
  they stay in. The loading threads read far faster than a frame takes copies in, so all they
  hold, copies being read and copies read and not yet put in place, stays within 128 MiB
  (`hd::WAITING_BYTES`): before reading a copy a thread sets aside what it will take, worked
  out from the file's size and its header alone (`community::bytes_to_read`), and waits while
  that does not fit; a copy larger than all of it is read once nothing else is held. The
  renderer says when a copy has left its hands. A frame slot that made a very large staging
  buffer for one copy lets go of it once frames need far less. Measured with 18 pictures of
  4096 by 4096 in Yoshi Star Galaxy: the process's private memory grows by about what the GPU
  holds for them (85 MiB each with their levels; the NVIDIA driver counts its images there),
  and the rest comes and goes with the staging. A button-prompt texture is repainted on the
  pack's picture as it is on the built pack's. The VR room's scenery takes the pack's pictures
  too.
- **Any size.** A copy's sampler no longer assumes two extra levels: when a copy is put in
  place the renderer works out how far above the texture's own its largest level is
  (`hd::lod_shift`: the base-2 logarithm of the larger of the two enlargements, in eighths of a
  level) and moves the game's least and most level of detail by that, so 2x, 3x, 4x, 8x and
  pictures enlarged more one way than the other are all sampled where the game's own levels
  would be. The built pack's copies go the same way and come out as before (two levels).
- **The launcher's own art** does not take a pack's pictures, nor does the settings menu in
  the game: both show the game's own pictures or the built pack's enlargements of them and
  nothing made by anyone else (the launcher's rule), and their drawing needs copies of exactly
  four times the size with a matching half-size one.
- **Not read**: Dolphin's graphics mods and anything else that is not a `tex1_` picture (`efb1_`, `xfb1_`
  dumps, materials, shaders, meshes, `gameids` text files, which need no reading: the folder is
  chosen by hand); DDS with other compressions (BC4, BC5, BC6H, ASTC, premultiplied DXT2 and
  DXT4) or rows padded out, cube maps, volumes and arrays; pictures past the limits above (the
  built pack's copy or the original stays). Left so on purpose (15 Dec): Dolphin's own loader
  takes none of these (its custom textures are DXT1, DXT3, DXT5, BC7 and plain texels), so no
  pack made for it holds them, and the one-channel and HDR compressions would need a meaning
  for the game's colour textures that no pack maker has been given. Graphics mods change how
  Dolphin draws (its shaders, materials and mesh replacements) and `efb1_`/`xfb1_` files are
  dumps, not replacements: nothing in this renderer could take them as they are.
- **While the game runs.** Switching the pack on or off in the F2 menu, or its **Read Again**
  button (for a pack being made: the folder's files changed), reads the folder on a thread of
  its own and puts the pack in place: the texture cache takes it at the start of its next
  frame (`TextureCache::set_community_pack`) and lets go of every texture then, so each is
  decided afresh with the new pack as it is used; the ids decided before are let go of a frame
  later, as a draw of that frame can hold one it was given just before the frame began (a
  frame can end while a draw's maps are bound). That frame carries the pack to the renderer
  (`Frame::texture_pack`, from the game's frames only); each copy asked for names the pack it
  was decided with (`HdLoader::request`; a loader is started if the game had none), so copies
  still on their way from the pack before are read from it and passed over when they come.
  A pack read after a later one was asked for is not put in place. The menu shows the folder's
  new count. The VR room keeps the pack its scenery was made with, and its copies are read from
  that one. Tested in parts (the cache's swap, the loader's, the button), and in a game
  (14 Dec, `lfcmp` batch9: a red-tinted pack of 163 textures switched on from the F2 menu at
  25 s turned those textures red from then on, the rest unchanged). Read Again tried in a game
  on 15 Dec (`C:\dev\sb4-test\readagain`): a pack of 20 files at the start, its other 162
  put in the folder at 20 s, Read Again pressed from the F2 menu at about 40 s: the menu said
  20 textures before, the log "163 textures ... (read while the game runs)" after, and the
  frames after it show the whole pack.
- **GPU memory.** The copies shown, the built pack's and a texture pack's together, take at most
  half of the graphics card's largest memory heap of its own (no less than 256 MiB;
  `SB4_HD_MEMORY=<MiB>` sets another figure). A copy that would take them past it is not put
  in place, and its texture keeps its original until it is put in place again (when its copy
  is asked for anew); the log says so once. The built pack takes about 130 MB in a level, so
  only a texture pack at a large scale comes near it. Tested for the figure, and in a game with
  the built pack and `SB4_HD_MEMORY=48` (14 Dec): said once, the game went on, the textures
  past it kept their originals.
  The game has no paletted textures (none in its
  files, none seen at run time), so palette names are held to Dolphin's rule by tests alone; and
  textures the console keeps loaded in its texture memory, which Dolphin names by those bytes,
  are not something this renderer reads (the game was not seen to use them).
- **Dumping** (`crates/hd/src/dump.rs`, `graphics.dump_textures`): every texture the game
  decodes is written once as a PNG under its name, as the game decodes it, to `texture-dump`
  beside the settings file, on two threads of its own. The folder is worked out from where the
  settings file really is and is never inside a git repository: a settings file kept in a
  checkout sends the dump to the usual settings folder, and with none of those to the system's
  temporary folder (`Settings::texture_dump_dir`; the `.gitignore` line is a second guard).
  Switched on or off in the F2 menu it starts or stops at once; started, every texture in use
  is let go of at the next frame and decoded again, so the ones on screen are written too
  (`TextureCache::set_texture_dump`). Tried in a game (14 Dec): switched on from the F2 menu
  at 25 s, 182 textures were written, the ones on screen among them.
  The game's thread never waits for the disk: pictures wait in memory up to 256 MiB, past
  which a texture is left out until the game decodes it anew (after it has gone unused a
  while, or changed). A run writes 20,000 files at most, and the first file that cannot be written (a full disk) stops the dump for the run;
  both are said once in the log. A file that is already in the folder, or in a folder
  inside it, is not written again, so a pack maker can sort them. Each version dumps into a folder
  named for its game ID under `texture-dump` (`SB4P01`, as Dolphin names it), and a texture dumped
  by another version or by an earlier game into `texture-dump` itself counts as dumped. A pack
  in Dolphin's layout, a folder for each ID and `SB4` for any version, is read whole (textures are found by content), with
  the player's own version's folder first where two have a picture for one texture, then `SB4`
  (`Pack::scan_for`). A texture the player's pack
  has a picture for is left out, as in Dolphin. A texture with painted smaller levels is written with
  them, `<name>_arb.png` and `<name>_arb_mip<n>.png`; others with their largest level alone
  (Dolphin writes every level of every texture by default, and marks `_arb` by a measure of
  its own, so the two can differ in which textures carry the mark; a pack's file is found with
  or without it). A texture the game redraws every frame gets a file for each state, as in
  Dolphin, until the run's limit. The builder's `SB4_TEX_LOG` and `SB4_TEX_LOG_BYTES` (see *HD
  texture pack*) are development aids of another kind: a list and raw bytes, not pictures.
- **All of them at once**: `sb4-hd-pack export <game-folder> <out-folder>` writes every
  texture the scanner finds in the game's files the same way, with `index.tsv` saying where
  each is stored (3,412 textures, 3,771 files, under three seconds). A folder that already
  holds an export is filled in: files there are left alone and the index keeps their lines. `_m` is the mipmap filter
  the file that stores the texture names for it (`sb4_assets::textures::textures_and_filters_in`),
  not whether smaller levels are stored: some models store them and sample the largest alone,
  and a texture that different files sample differently is written under both names. Of 322
  textures a run into Yoshi Star Galaxy dumped, the 315 that are in the game's files all have
  the export's name; the other seven are made at run time. It refuses a folder inside a git
  repository that is not ignored there: the pictures are game data.
- **Checked in the game** with a pack made by hand from dumped textures (Mario's cap at 4x, his
  body at 2x, interface icons at 3x, 4x and 2x by 4x, a rock as a one-level DXT5 DDS, walls
  whose every level is painted a colour of its own through `_mip<n>` files, a file that is not
  a picture, and a magenta picture for a painted-level grass that must not show), with the
  built pack on and off: the pictures show, the rest keeps the built pack's copies or the
  originals, the grass keeps its own, and the walls show the same level's colour whether the
  pack's picture is 1x, 2x or 4x.
- **Overlaps with the built pack, checked in the game on 16 Dec** (Starship Mario's hub, frame
  3100 at 1280x720, MSAA 4, HD pack on or off; two runs of the same settings gave the same picture
  to the pixel where nothing moves). A pack made from a dump of the 209 textures in view, one way
  for each twelfth of them (same size, 2x, 3x, 4x, 8x, 4x wide by 2x tall as PNG; DDS BC1 at 4x and
  BC3 at 2x with all their levels, BC1 with only two levels; a file of random bytes; a PNG cut in
  half; the same texture in two folders), each tinted to tell them apart: every picture shows
  at its own size and tint, none twice or beside the built copy, no seam or flicker seen. A
  pack with only the random and cut files: the picture is identical to the one without a pack,
  on every pixel of three frames, i.e. each such texture shows the built pack's copy (the log
  says "is not used" for each, again when the texture is let go of and drawn again); with the HD
  pack off the parts that do not move equal the picture without a pack (the original). A wildcard
  `tex1_32x32_$_1.png` took the one texture of that size and format in view (the Luma's body).
  Button prompts: a pack holding every texture of the title screen in the intensity formats with
  a quarter of its alpha made the text faint, and the keyboard and mouse pictures the game paints
  into the line "Press Space and the mouse" stayed at full strength: the buttons are painted over
  the player's picture as over the built copy. Switched on from the F2 menu while the game ran
  (Graphics, Texture pack, 60 s in): the picture after the menu closed had the whole pack, as
  with it from the start; switched off again 3.5 s later: the one without a pack, as at the
  start. Names with capitals, and the other way of sampling, are in unit
  tests. With both packs and `SB4_HD_MEMORY=24` the log said once that the copies had reached
  24 MiB and the game went on through the run (4,400 pictures, no error). Not tried: a BC7 file of
  the player's in the game (a built copy's file reads the same in a test), the F2 menu's Read
  Again with a pack being changed (tried on 15 Dec).

## Launcher contract

The launcher and runtime share `crates/settings` (TOML at `%APPDATA%\sb4-recomp\settings.toml`):

- **Game**: disc image path, common-key file path or extracted-folder path.
- **Display**: window mode (windowed / borderless / fullscreen), resolution, monitor, aspect ratio
  (auto / 4:3 / 16:10 / 16:9 / 21:9 / 32:9 / custom), HUD placement (centered 16:9 / stretched to edges), HDR
  (`hdr`, `hdr_signal`, `hdr_peak`, `hdr_paper_white`, `hdr_midpoint`, `hdr_highlights`,
  `hdr_saturation`, `hdr_glow`) and the colour depth
  without it (`color_depth`: `"8"` or `"10"`); see *HDR*. The monitor is known by its own device
  path (`monitor_id`), not by `\\.\DISPLAY1`: Windows gives those names out anew as monitors come
  and go, and a game set to the wide monitor opened on the upright one beside it
  (`DisplaySettings::choose_monitor`).
- **Graphics**: framerate cap (uncapped / monitor refresh / custom), vsync (`off` / `on` /
  `half`; a file from when it was a switch says `true` or `false`, which read as on and off),
  internal resolution (`internal_resolution`: `auto`, `480p` to `4320p`, or `scale` with the
  `internal_scale` multiple, which is what a file without the key means), MSAA level (the only
  anti-aliasing; an old file's `post_aa` is left out), sharpening (0 to 100), the graphics card
  (`gpu`, by name; empty: automatic), Reflex (`reflex`: `off` / `on` / `boost`), an upscaler
  (`upscaler`: `off` / `fsr` / `fsr4` / `xess` / `dlss` / `metalfx`, and `upscale_quality`: `native`, `quality`, `balanced`,
  `performance`, `ultra_performance`; an unknown word reads as off and quality; offered where
  `sb4 build` fetched the kit, `hd/kits/<kit>/kit.txt` beside the launcher or in its checkout;
  see *Upscalers, motion vectors and Reflex*), anisotropic filtering, texture filtering, interpolation on/off, the FPS counter
  (`performance_overlay`: off / on / dev, see "Performance overlay"); HD textures on/off, a
  texture pack of the player's own (`texture_pack`, `texture_pack_folder`) and dumping textures
  (`dump_textures`), see "Texture packs and texture dumping". There is no graphics API
  choice: the PC build renders with Vulkan only.
- **Audio**: master, music, and effects volume; output device. The game applies all four: the
  master volume and the device at its sound output, the music and the effects volume inside
  its own sound system, where the two kinds of sound are still apart (see *Phase 6: what
  exists (audio)*).
- **Input**: for every action two bindings on the keyboard and mouse and two on the gamepad
  (`name` and `name_alt` in `[input.keyboard]` and `[input.gamepad]`), the pointer's source
  (`auto`, `mouse`, `right_stick`), the shake binding, dead zones, the trigger threshold, and
  which buttons prompts show (`prompts`: `auto`, `xbox`, `playstation`, `switch`, `steam`, `keyboard`, `vr`,
  `wii`),
  what plays the second player (`co_star`: `off`, `mouse`, `gamepad`, `wii_remote`, `headset`; see
  *Co-Star Mode*), a real Wii Remote (`wii_remote`, off by default, with `wii_remote_sensitivity`
  and `sensor_bar`: `below` or `above`; see *A real Wii Remote*),
  whether and how hard the gamepad shakes (`rumble`, `rumble_strength`), and an inverted stick
  pointer (`invert_pointer`).
- **Versions**: `version` is 2. A version 1 file is brought up to date as it is read
  (`InputSettings::from_version_1`): whatever still has version 1's default takes today's
  (a layout never changed, the pointer on the mouse, 15% dead zones, the 50% trigger threshold);
  everything the player changed stays, and a changed layout gains only the alternates whose
  inputs it left free. A binding the file states always keeps its input from a default the file
  does not mention, so no input ends up doing two things. A word a setting does not know
  reads as `auto`. Nothing fails on an older file, and the file is only rewritten when
  something is changed. A value that cannot be used at all (a word of a newer version, a number
  written as text) reads as its default and costs none of the others; a file that is no TOML any
  more is kept as `settings.unreadable.toml` before a new one takes its place.

- **Loadouts** (`[launcher.loadouts]`, launcher only): the player's sets of mods, a table of
  tables by a number, one more than the largest there is (`[launcher.loadouts.1]`), each with its `name` and its
  `mods` (folders, in the order `[game] mods` has them). A table and not a list, so that one that
  cannot be read is left out by itself (`each_loadout`) and costs none of the others; none is
  written while there are none, so a file without loadouts stays as it was. At most 100, names
  of up to 40 letters, none the same as another whatever its capitals (`launcher/src/loadouts.rs`,
  with its tests). Using one turns on exactly its mods still installed, in its order; the one in
  use is the one with exactly the mods turned on, so none is stored. The game's own settings menu
  keeps them as it writes its changes (tested in `crates/settings`).

- **Updates** (`[updates]`, launcher only): `check_at_start` (on), `install_by_itself` (on) and
  `follow` (`releases`, or `nightly` for the newest commit of `main`). The launcher asks
  GitHub through the git program (the launcher holds no token; a copy the setup program made asks
  GitHub's API instead and runs the new release's setup program, see `launcher/README.md`), and in a
  checkout an update is the new source fast-forwarded into the
  checkout and built there with `sb4 build` from the player's own game files, since the game's
  program holds code made from the disc and can never be a release. Releases are annotated tags
  `vMAJOR.MINOR.PATCH` on `main` whose message is the notes. See `launcher/README.md`, "Updates".
  Each release on GitHub also carries a setup program for each system and `SHA256SUMS.txt`
  (GitHub adds the source at the tag itself). A setup program is `sb4` built with
  `SB4_SETUP_SOURCE` naming a zip of the tag's source (`git archive --format=zip`, so only what git
  tracks), which `tools/sb4/build.rs` puts inside it. Built with the `gui` feature (as the
  setup programs are), started with nothing it opens a small window (egui, drawn with Vulkan, Metal
  on macOS; `tools/sb4/src/gui.rs`) that asks everything on one page and says what it installs
  first, then runs itself out of sight as `sb4 setup --yes ...` and shows how far that has got;
  where no window can open, it asks in a terminal. It installs what building needs (Rust through
  rustup, its installer checked against rust-lang.org's `.sha256`; on Windows the C++ build tools
  through winget, or, where winget is not there or leaves them out, by Microsoft's own installer
  (from aka.ms, run only where Windows finds Microsoft's signature on it whole), and either is
  waited for until Microsoft's installer is done before the tools are looked for; on Linux a C
  toolchain of its own and SDL 3 where the system has none, with no password, and the system's
  packages only for the Vulkan loader, and for SDL 3 where the system has a package of it; on macOS Apple's command line tools, MoltenVK and SDL 3:
  see "Linux" and "macOS" below), unpacks the source into a folder
  (`~/FaceShip` by default; `.setup-files` lists what it wrote, so that a newer one removes what
  is gone), puts the game's files in `extracted/` (a second version's in `extracted-<ID>/`), builds
  as `sb4 build` does, makes Windows'
  shortcuts and starts the launcher (`tools/sb4/src/setup.rs`). Such a folder is not a git
  checkout: a newer setup program updates it, which from 1.1.2 on its launcher fetches and runs
  itself (see the seventeenth pass). The
  Windows and Linux setup programs are built on this PC (Linux's under WSL 1, Ubuntu 24.04, so it
  needs glibc 2.39 or newer), with the crates vendored and `--remap-path-prefix`, so that no
  folder of the PC that built them is in them; the macOS one by `.github/workflows/setup-macos.yml`,
  started by hand with the tag: it builds the program, makes it an app in a zip
  (`tools/sb4/setup-app.sh`: "FaceShip Setup.app", signed ad hoc, packed with ditto), tries the
  app on the runner (unpacked, still allowed to run, its signature whole, running 25 s after
  being opened) and adds the zip to the release; given a branch as a trial, it publishes
  nothing. Never the game's program, the HD pack, the kits, the icons or anything else made
  from the game's files.
  1.0.1 (17 December) is a repair of the three setup programs, on a branch of its own
  (`hotfix/1.0.1`) cut from 1.0.0, with none of the other work since. Windows: a PC with a
  Visual Studio and no C++ tools was told they "were not added" and sent to a page of
  Microsoft's that is gone (visualstudio.microsoft.com/visual-cpp-build-tools, 404); the
  Visual Studio Installer hands its work to another process and may be back first, so setup
  now looks for the tools for as long as one of Microsoft's installers runs, and falls back on
  Microsoft's installer of the Build Tools. Linux: a Steam Deck's build stopped with "linker
  `cc` not found"; the setup work of the `faceship` branch that mends it was picked whole (its
  commits on the rename, Rust 1.99.1, https-only downloads, the launcher's gamepads through
  SDL, the toolchain and its wrapper), and with it the new name in the programs. macOS:
  1.0.0's setup program was the program's bare file, which a download leaves without the
  permission to run, so a double-click did not start it, and the README's Terminal lines
  named a file the release did not have. Tried on 17 December: the macOS workflow as a trial
  of the branch built the app on GitHub's macOS 26 runner and opened it as a double-click does,
  and its window came up (the picture is the run's artifact). Under WSL (Ubuntu 24.04) the
  Linux setup program, on a path with no compiler, linker, pkg-config or package manager and
  with the game's files, said there was no C compiler, fetched Zig 0.15.2 (its SHA-256
  matched), unpacked its 18104 files, and then stopped at its own test of the toolchain: Zig
  does not run under WSL 1 ("failed to check cache ... Unexpected", also for a bare `zig cc`),
  and this PC has no WSL 2 (virtualization is off). So a build with the toolchain cannot be
  run on this PC at all: `.github/workflows/linux-toolchain-trial.yml` does it on a real
  kernel, in a bare Ubuntu 24.04 with no compiler (sb4.sh from nothing, then `sb4 toolchain`,
  the launcher, the setup program with its window, SDL 3, and the tests), started by hand or by
  pushing a branch named trial/<anything>. `sb4 toolchain` is the build's first step on Linux
  alone, added for that trial. Its first run, 17 December (Linux 7.0, glibc 2.39, no `cc`, `gcc`,
  `ld`, `ar`, `pkg-config`, `cargo` or `/usr/include/stdio.h`): sb4.sh installed Rust 1.100.1
  through rustup, fetched Zig and built sb4 (1 min 19 s); `sb4 toolchain` from nothing fetched
  Zig again by itself, unpacked its 18104 files in 3 s, and its test program compiled, linked
  and ran in 4 s; the launcher (3 min 21 s) and the setup program with its window (1 min 30 s)
  were compiled and linked through `sb4 zig-wrap`, and `ldd` names nothing but libm,
  libpthread, libc, libdl and the loader; `sb4 sdl` put Debian's libSDL3.so.0 (3.2.10) in
  `sdl/`; and 1114 of the workspace's 1115 tests passed, the one failure being
  sb4-perf's the_sampler_sees_a_busy_thread_and_the_memory, which asks a test program for more
  memory of its own than one holds on Linux (it passed under WSL; pull request 8 is about it),
  so that run ends red. What took long was ziglang.org: 54 MB in 4 min 15 s with curl and in
  8 min 51 s with sb4's own download, from GitHub and at about the first rate from this PC too.
  Not tried anywhere: the game's own build with the toolchain, and a Steam Deck.
  Windows, the same day, after Visual Studio Build Tools and the Windows SDK had been removed
  from this PC (no `vswhere.exe`, no `link.exe`, winget knowing of no Build Tools): the trial
  setup program, `setup <the game's folder> --out C:\dev\sb4-test\setup-101\FaceShip --yes
  --no-start --no-shortcuts --no-hd --no-kits`, said the tools were needed, ran winget
  (17:42:35), which waited for Microsoft's installer until it was done (17:44:06, a minute and
  a half: the packages were still in the PC's cache, 3.4 GB installed), said "Microsoft C++
  build tools: installed.", wrote its 304 source files, copied the game's files, recompiled
  and built the launcher and the game in 2 min 26 s, fetched SDL 3.4.22 and ended well at
  17:46:36, four minutes in all. The launcher it built opened (FaceShip Launcher v1.0.1,
  "Installed - North America") and the game ran its 35 s at the title at 60 fps, on copies of
  the settings and a save. While it installed, the programs seen running were winget.exe,
  vs_setup_bootstrapper.exe, vs_buildtools.exe and setup.exe (twice), which are among those
  setup waits for. Then the rest, the same evening, with the Visual Studio Installer's own
  `modify --remove` and `uninstall` to put the PC in each state (that PC has UAC switched off,
  EnableLUA 0, and everything runs with the administrator's rights, so no prompt is ever shown
  and Microsoft's installer never has to hand its work to an elevated copy of itself).
  For real: (1) Build Tools without the C++ part, the report's state: the released 1.0.0 setup
  (checksum as on the release) did not fail there, `setup.exe modify --add` stayed 70 s until
  it was done and setup said "added"; this branch's setup likewise, 75 s. So the report's
  message does not come about on such a PC. (2) Microsoft's installer from aka.ms (4 472 384
  bytes) passed the signature check as setup makes it ("Valid", CN=Microsoft Corporation,
  O=Microsoft Corporation ...) and took `modify --installPath ... --add
  Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive --norestart --wait`,
  staying until done (77 s), the tools there after. (3) No Visual Studio product at all and
  winget taken off the path: "winget could not start (program not found)", the download, the
  check, "Starting Microsoft's installer", 81 s, "Microsoft C++ build tools: installed.", and
  the build. Against stand-ins for Microsoft's programs (`vswhere.exe`, the Installer's
  `setup.exe`, `winget.exe`, and a PowerShell that confirms no signature, so that the real
  installer could never be run by a trial; the step that installs alone, stopped where setup
  goes on to its source): an installer that hands its work on and is back at once with 0,
  done 75 s later: 1.0.0 says the report's words the same second ("the C++ tools were not
  added to Visual Studio. Install Visual Studio Build Tools ... visual-cpp-build-tools"), this
  setup says it waits, says so again after a minute, and says "added" 3 s after the installer
  is done; the same through winget with no Visual Studio ("the C++ build tools were not
  installed" from 1.0.0, "installed" from this one); 1001 gives "the Visual Studio Installer is
  open, or another install is running", 1602 "was cancelled", neither with a second installer;
  3010 the note about a restart and "added"; an installer that fails, or works and installs
  nothing, or a winget that fails: Microsoft's installer is fetched, and not run where its
  signature is not confirmed, its folder removed; and the setup program named setup.exe does
  not wait for itself. Seen in those runs and mended: half a minute of silence before the way
  out where nothing had been started. Not tried anywhere: a PC with UAC on, where the real
  Visual Studio Installer would show whether it does hand its work on as the stand-in does;
  nor Windows 10.
  How 1.0.1 is published, and in which order: `main` is moved forward to the hotfix's tip
  first (the launcher's updater refuses a checkout that is ahead of `origin/main`, so a release
  that `main` does not hold would leave a checkout that took it unable to update again), then
  the annotated tag is pushed on that commit (its message is the notes; a release published
  before its tag exists gets a plain tag of GitHub's making, which shows the commit's message
  instead), then the release, which until then is a draft with no tag, is published. The
  files: the Windows and Linux ones as 1.0.0's were made (scripts beside 1.0.0's, in
  `C:\dev\sb4-test\release\v1.0.1`: the commit exported as each system has it, the vendored
  crates of the 1.0.0 build, the build PC's folders taken out, Linux's stripped), the macOS
  one by the workflow as a trial of the branch, which publishes nothing.
  The candidates, built that way from the commit before the last (603f3c5; the release
  differs from it in README and PLAN only), were tried once more on 17 December. Windows, each
  of the three states for real, to the end, into a new folder, the launcher and the game
  started each time: Build Tools without the C++ part (added in 76 s, built in 2 min 17 s),
  no Visual Studio and no winget (Microsoft's own installer at once, 80 s, built in 2 min
  15 s), no Visual Studio with winget (80 s, built in 2 min 13 s). Visual Studio's own answer
  to what setup asks was watched through one install: the compiler's folder is there after
  9 s, but the tools are listed only 3 s before the installer ends, so setup cannot take them
  as there too early by much, and gives the installer up to six looks more to end. macOS: the
  workflow's trial of that commit passed, the program without a terminal of its own (its
  window, not Terminal), and the setup tool's 87 tests passed on the Mac, the first time the
  tests of its macOS parts were compiled anywhere. Linux: the trial again, every step passing
  with the sampler test left out, 1114 tests.
  Later the same day a player's first run of those candidates on Linux (Bazzite: a read-only
  system with no C compiler) brought three more things into 1.0.1, on the same branch.
  Setup's window drew its last lines over the Extras box: what is installed first and the
  notes were laid out from the window's bottom up with no limit, and Linux has up to four
  notes. Each page now lays its buttons out first, in a row of a known height (`buttons_row`),
  and scrolls the rest in the room over them (`above`); what setup installs first and the
  notes have a box of their own. The window is made taller where its page needs it and the
  screen has the room (`tallest`, `fitted_height`: a window that opened in the screen's middle
  has half of what the screen has over 610 points below it, less the bars; where the desktop
  says where the window is, what is left under it), each height asked for once and never while
  an edge is dragged, and it can be resized. The pages are drawn in tests with a headless egui
  context (`drawn`).
  The game stopped with signal 11 two seconds after its window opened. Pull request 7
  (adriadam10, 77ffd58), the workaround for RADV of Mesa 26.3.0 and 26.3.1, was merged as it
  is (see "AMD cards" under Linux). Whether the player's crash is that one is not known:
  neither the log nor the crash report named the card. The log now does at every start
  (`driver_line`), and the launcher's box after a crash shows the game's own "[crash]" lines
  and the report's path once, in place of the log's last three lines.
  The name is written FaceShip (it was Faceship in the programs since the rename) everywhere a
  person reads it, the release files' names included; the repository's address stays as GitHub
  has it, and so do the small-letter names nobody reads (`faceship-setup`, `faceship-cc`, the
  mark in cargo's settings). Three places needed more than the spelling: the toolchain's block
  in `.cargo/config.toml` is found by the start of its first line (`block_start`), since the
  words after it changed; a copy is looked for under today's name, the trial builds' and
  1.0.0's (`copy_in`); and on Windows this copy's shortcut is removed before it is made again,
  as Windows keeps the letters a file already has.
  Setup's texts were read through against the code and corrected: the Linux notes say each
  thing once (they said "no password" up to five times on one page), the room needed counts
  Microsoft's tools where FaceShip goes on the system's drive, the stage shown while it works
  is the step without its folders, and the last page no longer says "ready to play" over a
  line saying that the game cannot start.
  How these were tried. Every test on Windows (1,306) and on Linux under WSL (1,206). The
  candidates built from ce420f8: the Windows one run twice to its
  end on this PC, into a new folder (built in 3 min 15 s) and over a 1.0.0 copy unpacked into a
  Starship folder, which it found and updated where it was, the launcher and the game started
  each time; the Linux one as far as WSL goes (a dry run). The launcher's update of a 1.0.0
  checkout against a local copy of the repository holding the tag: "New release: v1.0.1",
  installed, "FaceShip Launcher v1.0.1", up to date. The window looked at on Windows, filled
  with the report's lines through a switch that is not in the code, at full height and
  squeezed to 610 points. On GitHub's runners, of ce420f8: the Linux trial, every step
  passing, 1,118 tests; the macOS trial, the app built, signed and opened (its window, not
  Terminal), and the setup tool's 93 tests passed on the Mac. The Mac's picture of the window
  showed the toolkit's light look in it (grey buttons, dark words on the dark blue): the
  runner is set to light, and egui keeps what `style` sets for the theme in use when it is
  called (dark, before the system's is known) and takes its default light style once the
  system says light, as Windows does as it comes; 1.0.0 had the same. `style` now sets the
  theme to dark for good, and a test draws the window under both (8d895f5, the commit after).
  Not tried: the window on a Linux or macOS desktop with such
  notes; the workaround on a card of ours (its author's Radeon 660M is the only one).
  1.1.0 (20 December) is the first release with new features since 1.0: `main` takes rc-test's
  work (pull requests 8–12, 14, 18, 19, 26–29, 35–43, 46 and 49 merged, the Mac's twelve
  commits of pull request 48's branch, and the passes recorded above), published in 1.0.1's
  order. Its setup programs are built as 1.0.1's were (scripts in
  `C:\dev\sb4-test\release\v1.1.0`), but from crates vendored anew from this PC's cache, as the
  release has crates 1.0.0's did not, and the Linux one is built under WSL in that folder. With
  them go the archives RecompLauncher installs (see the fifteenth pass): the same programs as
  `FaceShip`, each with `recomplauncher.json` beside it.
  1.1.1 (the same day) is what is published. 1.1.0's tag was pushed with `main`, which already
  offers it to git checkouts through the launcher, and the faults of the sixteenth pass were
  found before its release was published. The launcher would have found a 1.1.0 made anew (it
  goes by whether the newest release's commit is in the copy, and fetches the tag as GitHub has
  it: `decide`, `check`), but a tag once pushed is not moved: plain git keeps the tag a checkout
  has, and one name would have stood for two builds. So the mended build has a version of its
  own, and 1.1.0's tag stays where it was, never a published release. Built with 1.1.0's
  scripts and vendored crates, in its folders (`C:\dev\sb4-test\release\v1.1.1`).
  1.1.2 (the same day) has the launcher's updates for a copy the setup program made, and the
  setup tool's `SB4_NO_ADMIN` (the seventeenth pass): the first release whose own later
  releases reach such copies without their players' doing. Built the same way
  (`C:\dev\sb4-test\release\v1.1.2`).
  1.1.3 (21 December) has the Linux fixes of the eighteenth pass and those found in their
  review, Linux's setup program as an AppImage, and the issues and pull requests of the
  nineteenth pass. Built the same way (`C:\dev\sb4-test\release\v1.1.3`), with Linux's setup
  program twice: the AppImage, and the plain program as before, for 1.1.2's launchers, which
  look for that name.
  1.1.4 (the same day) has the twentieth pass, pull request 65, the twenty-first pass (epicmeme546's
  branch `fsr4`: FSR 4, and pacing on Radeons), pull request 68 and the Android app, which is in the
  release beside the setup programs: `FaceShip-v1.1.4-android-arm64.apk` (see *Android*). Built the
  same way (`C:\dev\sb4-test\release\v1.1.4`).
  What an update builds is chosen on the same screen (*HD Texture Pack*, *NVIDIA DLSS*) and kept in
  the checkout's `hd/choices.txt`, not in the settings (see "Build choices and build speed").
  Tried end to end on 15 Dec with a copy one commit behind a local copy of the repository
  (`C:\dev\sb4-test\upd`): following releases, `--check-updates` said no release has been
  published yet; following nightly, it named the new commit, and `--install-update` went
  through its ten steps (the HD pack and the kits already in place, so nothing was fetched),
  ending "Updated to 7918cb5 in 4 min 51 s", with the launcher, the game and SDL built anew and
  the old launcher kept as `sb4-launcher.exe.old`. That was main's updater; this branch's
  changes to it are in its texts only.

The launcher starts the game executable with `--settings <path> --from-launcher <its process
id>` and stays out of the way; when the game ends with exit code 64 (Restart Game), it starts
it again.

- **Play** (`[play]`): `in_background` (`keep_running`, `pause`, `mute`: what the game does while
  its window is not the one in use), `language` (`english`, `french`, `spanish`, `german`,
  `italian`: the languages the version of the game has, see *Language*), `fast_forward_speed` (2, 3, 4 or 8, see
  *Fast-forward*; its two inputs are `[input] fast_forward_key` and `fast_forward_button`) and
  `text_speed` (`normal`, `fast`, `faster`, `instant`, see *Text speed*). On
  the Game page of the settings screen, in the launcher and in the game.

**Disc images and the game folder.** The game plays from an extracted folder and never from
the image itself. `sb4 extract`, and the launcher's Extract Disc (Game Files; and at start-up,
where with no folder the launcher asks for the folder or a disc image), write Dolphin's whole
layout: `sys/` and `files/`, and from outside the encrypted data `disc/header.bin`,
`disc/region.bin`, `ticket.bin`, `tmd.bin`, `cert.bin` and `h3.bin`, read where the partition
header says (`crates/disc/src/extract.rs`, `extract_image`). Files are written in the order they
lie on the disc: in the list's order a compressed image unpacked the same group again at each
jump (an RVZ of 8 MiB groups took ten times as long). The launcher extracts beside its program
into `game-files` (or `game-files-2`, …: never into a folder that is there), first into
`<name>.partial` with a marker file, renamed when whole; a failed one clears it away. Extract
Disc is offered only while no game folder plays. Closing the launcher during one asks first, and
Close Anyway stops it and waits up to 10 s while it clears what it wrote; restarting the
launcher is refused until it ends. A `.partial` folder left all the same (a crash, a power cut,
a clearing that outlasted those 10 s) is removed by the next extraction when it has the marker
or is empty; one that has anything else is the user's, and is left. When an extraction ends, its
folder becomes the game folder unless another was chosen meanwhile (`launcher/src/extract.rs`).
A folder counts as ready only when it has `sys/main.dol`, `sys/boot.bin`, `sys/bi2.bin`,
`sys/fst.bin`, `tmd.bin` and `ticket.bin`, none of them empty, and every file the disc's list names is there, no shorter than the list says
(a longer one is read up to that size, as a changed file may be); otherwise Game Files
says which file and to extract again (`crates/look/src/gamefiles.rs`, `missing_files`). The
game says the same in its log (`[disc] … missing or cut short …`), since it reads zeros for a
missing file. The user's own folder lacked one of the disc's 3,935 files
(`StageData/TimerSwitchingPlatformGalaxy/TimerSwitchingPlatformGalaxyUseResource.arc`), never
extracted, which is what turned this up.

Checked on 14 December 2026 against Dolphin 2609b's DolphinTool, from the USA disc: 12 RVZ
images (Zstandard levels 3 to 19, LZMA, LZMA2, bzip2 and none; groups of 32 KiB to 8 MiB; one
scrubbed) and 4 WIA images (groups of 2 MiB; none, bzip2, LZMA, LZMA2) give a folder identical
to Dolphin's own extraction, all 3,946 files; the game plays from it. Half-written images are
refused with the reason. An extraction takes 2 to 7 s for an RVZ in Zstandard or a WIA with no
compression, 40 to 45 s in bzip2 or LZMA (Dolphin itself: 150 s for the bzip2 WIA, 49 s for
the LZMA2 RVZ). Two of Dolphin's own faults, which images made with them carry: converting a
WBFS straight to RVZ or WIA asserts (`DataSizeType::Accurate`, `WIABlob.cpp`) and, if told to
go on, records the size of a dual-layer disc (9,399,959,552 bytes); convert from an ISO
instead. And DolphinTool crashes writing a WIA with groups over 2 MiB, in every compression,
leaving a half-written file. Not checked: a `.wbfs` or `.iso` with a real common key, as none
was set on this PC.

The launcher also looks after the game's save (Game Files: Import Save, Save Options;
`launcher/src/saves.rs`). The save is `GameData.bin` in the console's storage (12,448 bytes,
big-endian): a check number (the sum of the 16-bit words after it in its upper half, the sum
of their complements in its lower half), version 3, seven blocks named `user1`, `config1`, `user2`,
`config2`, `user3`, `config3`, `sysconf`, each of chunks (tag, a word, total length, contents). What the
game's file select shows of a file is in `configN` (`CONF`'s byte: begun; `MISC`: the time of the
last save as 64-bit timer ticks at 60.75 MHz since 2000-01-01) and in `userN`'s `GALA` chunk (a
record per galaxy; a mission's Power Star is the lowest bit of its record's last 6-byte entry).
These were found by changing bytes of a copy and looking at the file select. The game also
refuses a save without `banner.bin` beside it ("the data is corrupted"), so an import makes
one when there is none. The save is only ever written whole (beside, flushed, renamed), after
a dated copy of what it replaces in `saves` beside the settings file; nothing is changed while any
`sb4-game` runs.

Saves from elsewhere (checked 16 Dec 2026; no Dolphin save was on this machine, so all with
made-up files of the real layout, and the PC's own save for the game): a save is found as
`GameData.bin` in the places a console or Dolphin keeps it under a folder the player picks
(Dolphin's user folder, its `Wii`, a portable Dolphin's folder with `User` inside, the title's
folder, `data`), else in the nearest folder below it that has such places (a backup of a whole Wii
is some folders down; the search is breadth first, in name order, seven folders deep and at most
3,000 folders), or as a file of any name; the places the launcher offers as Dolphin's are the registry's `UserConfigPath`, the
system's Documents folder as the system names it (OneDrive moves it), `%APPDATA%`, and each
one's `NANDRootPath` from `Config/Dolphin.ini`. A console's `data.bin` (a Wii's SD card,
`private/wii/title/SB4E`, or exported by Dolphin) has 0xF0C0 locked bytes, then a header of its
length (0x70) and `Bk`, then locked files: the launcher recognised it by those letters at the
file's start before, which no real one has, and so called a real one "not a save of this game".
It is opened with a key file the player supplies (`wiisave.rs`; Game Files, Save Options, Save
Key File; `save_key` in the settings): 32 raw bytes or 64 hex digits, the AES key and then the
starting value that lock the first 0xF0C0 bytes. The rest of the format (the "Bk" header, then each
file as a 0x80-byte header that is not locked and its bytes, padded to 0x40 and locked with the
starting value its header holds) is read from the published description of the archive, never
tried on a real console's file (none was on this machine), and is tested against archives built
by the tests with made-up keys (`Aes128::encrypt_cbc` was added to the disc crate for that). The
file's picture file (banner.bin) comes from its locked first part. With no key, or a wrong one,
the message says so and names the other way, Dolphin's Import Wii Save; a key chosen after a
refused file tries that file again. A save marked read-only (a card's or an archive's files
come so) could not be replaced by the launcher on Windows (renaming over it is refused, deleting
it is not); the mark now comes off first, the old save being backed up before. Another program holding the file
open is said so, a zip and a `SYSCONF` are said to be what they are, and an export called
`GameData.bin` takes `banner.bin` along. The region folders 53423450, 5342344a, 53423457 and 5342344B are
read as the North American game's file is. (Runs showed that a save of one version loads in the others; the launcher now says where a save
is from and that it works here, and offers the other version's save in its own storage. Only Korea's, not supported, is not promised.)
Tried in the game (16 Dec, file select at 640x360, frames 640 to 1100): the PC's save copied
from a folder laid out as Dolphin's (`Wii/title/00010000/53423445/data`), from a portable
Dolphin's (`Dolphin-x64/User/Wii/...`), from the European folder's `GameData.bin`, and from a
file called `odd-name.bin`, each imported with the launcher's own code into a copy of an empty
storage, shows file 1 with its name, one star and date, as the storage that has the save from the
start does, and an empty storage shows none; a save cut to 5,000 bytes, or with one byte
changed, gets the game's own "The file cannot be used because the data is corrupted. Would you
like to delete the file?", which is what the launcher says of such a file before it is imported.
A save copied into the storage by hand with no `banner.bin` beside it (what one does with
Dolphin's folder open) got the same message from the game though it is whole; the game now puts
a plain picture file of the size it checks beside such a save at its start
(`hw::nand::stand_in_banner`; one of 0x72A0 bytes holding only `WIBN` was enough in a run), and
writes the real one at its next save. The game only needs the file to be there: with a `banner.bin` of
5,000 bytes, and with an empty one, beside a whole save, the game went on to the hub
as it does with a real one (frame 1380, no corrupt-save question), so a short or empty one is left alone.

**How the game saves, and how that is made safe** (`crates/hw/src/ios/fs.rs`,
`crates/hw/src/saves.rs`). Seen with file logging (`-v`) on a run that makes a save and saves
again: each time, the game creates `/tmp/banner.bin`, writes it, closes it; opens
`GameData.bin` where it is (creating it first if there is none) and writes all 12,448 bytes
into it with one write; then renames `/tmp/banner.bin` over the title's `banner.bin`. So the
picture goes through `/tmp` and a move, but the save itself is written in place. On the host:

- A file opened for writing is a copy beside the real one (`<name>.<n>.writing`, one of its
  own for each open); reads, writes and
  seeks through that handle go to the copy, and closing it flushes the copy to the disk and
  renames it over the real file in one step. A crash or power cut leaves the file as it was or
  as the game wrote it, never a mixture. A handle let go without being closed (the game ended)
  puts nothing in the file's place; a copy left by a crash is removed at a later start (once it
  is a minute old: a younger one may be another game's on the same storage), with a line in
  the log. The game never sees the copies (they are left out of folder lists and of
  the space used). If the file cannot be replaced in one step (another program holds it open
  and does not let go within a quarter of a second), the bytes are written into it as before
  (over what is there, then cut to length: never emptied first), rather than lost; if that
  fails too, closing the file fails, so the game knows.
- **The game hears what it heard before there were copies.** Every failure the file service
  reported before keeps its code: opening fails with "not found" (-106) where opening the file
  itself did (not there, a folder, marked read-only, a mode that asks for nothing, or a copy
  that cannot be made), and "invalid" (-101) for a path outside storage; a write that fails
  fails with -101; closing is fine. A handle opened only for writing reads nothing. A rename
  still replaces a target marked read-only, and a folder moved onto a file still takes its
  place, as deleting the target first did. The only new answers: a file open for writing is not deleted or moved
  (-111, "in use"), and a close fails if what was written cannot be put in place at all.
- **A full disk** (or a full quota). With no room for the copy, the file opens as it did and every write to it
  fails as it did then; with room for the copy but not for what is written, that write and
  every one after it fail. Either way closing the file puts nothing in its place: the save
  stays as it was, nothing is backed up, and the log says "the save could not be written: the
  disk is full. It is kept as it was." The same line goes into a crash report if the run later
  crashes. (Before there were copies the save was written in place, which usually needs no new
  room; now it needs room for one more copy of the save, 12 KB.)
- A rename replaces its target in one step (it used to delete the target first).
- **Backups while playing.** Before the game replaces its save, the save as it was is copied to
  `saves` beside the settings file (the launcher's folder of backups) as
  `playing-YYYYMMDD-HHMMSS.bin`: at the first save of a run, so each is the save as it stood
  before a play session, and again when the run's last one is over an hour old. Not when the
  run itself created the save, nor when what is written is what was there. The newest ten (by
  when they were written) are kept; the launcher's own (`automatic-`, `by-hand-`) are never touched. The launcher lists them
  with its own under Save Options, Restore a Backup, as "before playing". A backup that cannot
  be made is reported in the log and never fails a save.
- Checked in runs: a save made through the copy is the same file as one made in place (the
  picture byte for byte, the save but for its time and check number); with the development aid
  `SB4_DIE_IN_SAVE=<n>` (the program ends in the middle of its nth save, written and not yet in
  place) the save is afterwards the one from before, the next start clears the copy away and the
  game reads the save.

### Launcher frame times

`sb4-launcher --frame-log <file.csv>` writes one line per frame (seconds since the start, milliseconds since the last
frame began, milliseconds the frame's own work took on the drawing thread, the screen, how long a refresh was taken to
be and who said so (`dwm`: the compositor, `mode`: the display mode of the screen the window is on, `none`: a sixtieth
of a second), the time of day in milliseconds since 1970 (to lay beside another program's log), and which parts of the
work took 0.5 ms or more); `--tour <seconds>` walks the screens unattended and `--start hd-build|check` starts the HD
pack build or an update check, so that a window nobody touches can be timed. A run with a frame log is drawn as if seen
(it is looked at in a window that may be covered). On a hidden desktop, idle, through every screen, with an update
check, at the first start and beside a running game, the launcher draws every frame in 17 ms or less at 60 a second
(its own work 0.5 ms at the median and 3 ms at most); the cargo build of the HD builder (16 jobs, below normal priority)
costs no frame.

**The refresh the launcher goes by.** `DwmGetCompositionTimingInfo` refuses a window that has not presented and one on a
desktop the compositor does not draw (0x88980090 in every case tried without showing a window), and the launcher then
paced itself at a sixtieth of a second on any screen: that is the likeliest reason a covered window of the first round,
on the 175 Hz screen, also drew 60 a second (not proven for that run: it did not log the refresh). It now falls back to
the refresh rate of the display mode of the screen the window is on (`mode`), which a hidden desktop gets too, so the
launcher's own work at the owner's rate could be timed there: at 175 a second (period 5.714 ms) the work is 0.5 ms at the
median, and the frames come 4.2 and 8.3 ms apart (mean 5.7): on this PC the compositor's own beat, `DwmFlush` with no
window, is 4.17 ms (240 Hz, the portrait screen beside the primary one), and a present waits for it, so a 175 a second
pace lands on that beat in twos and ones. What a window on the 175 Hz screen shows of that cannot be seen without a
window on it, and none was shown: whether the compositor answers `DwmGetCompositionTimingInfo` for it (and what rate
it says) is the first thing the new `period_ms`/`period_from` columns tell from the next run of a window that is shown.

**The pace against Fifo presenting.** The frames are spaced by a timer, `Pacer`, and presented Fifo (two frames
deep): a present waits for a free place, which a refresh frees. With frames spaced exactly a refresh apart and the
rate told a hair off the panel's (the system gives whole hertz, panels run a hundredth off), a pace slower than the
panel slides against the refreshes and leaves one without a new frame every `1/(error)` frames (a stand-in screen in
the tests of `app.rs`: 2 in 30 s for 0.05 per cent, 14 for 0.3 per cent); a pace faster than the panel only fills the
two places, and the presenting holds the frames back, so that none is missed and none is shown twice (Fifo never
shows two on one refresh). The frames are therefore spaced `AHEAD_OF_REFRESH` (0.99) of a refresh apart where the
launcher alone draws, and the screen sets the pace; beside a game (`refreshes_per_frame`) the timer alone holds the
launcher back, as there is no refresh to wait for between its frames, and the share is a whole number of refreshes.
Not measured on a screen (see above).

**Frames nobody waited for** (2026-12-18). The launcher lagged while it was used, and in the background beside other
windows: on this PC the presenting does not wait for the screen (a driver setting), so `Pacer` alone holds the frames back,
and not every frame is one it asked for. The window library draws one for every move of the mouse, click, wheel notch and
focus change, and egui asks for one at once while something of its own moves. Each was counted as an interval of the pace:
the next timed frame was put an interval further off by every one, and came only once the clock had caught up. And egui
takes the length of the frame it expects (`predicted_dt`, a sixtieth of a second: eframe never sets it) off every wait it is
asked for, so that any wait under 16.7 ms meant "at once"; the pace had held only because it ran 16.7 ms ahead of the clock.
Measured with `--frame-log` on the 165 Hz screen (`mode`), a 1280x800 window driven by posted window messages, on a copy of
the settings and save (`C:\dev\sb4-test\launcher-lag`: `run.py`, `batch.sh`, `table.py`), median / p99 / worst frame interval and
the share of frames more than one and a half refreshes after the one before, before and after:

| | before | after |
|---|---|---|
| in front, idle | 6.01 / 6.41 / 6.5 ms, 0% | 6.02 / 6.13 / 6.4 ms, 0% |
| in front, mouse moving (1,000 moves a second) | 0.34 / 0.43 / 0.7 ms (2,919 frames a second) | 6.02 / 6.10 / 6.4 ms, 0% |
| in front, idle after the mouse | no frame for the 8 s that were left | 6.02 / 6.13 / 6.4 ms, 0% |
| in front, clicks (20 a second) | 6.03 / 21.85 / 21.9 ms, 12% | 6.04 / 6.26 / 6.4 ms, 0% |
| in front, a slider dragged / the wheel | 1,500 / 2,575 frames a second, then none for 3.8 s and more | 6.02-6.03 / 6.09-6.25 / 6.5 ms, 0% |
| not in front, seen, mouse over it | 2,991 frames a second, then none for 6 s and more | 6.02 / 6.09 / 6.4 ms, 0% |
| minimised, and brought back | a look every 233.8 ms; 6.01 / 6.40 / 6.4 ms | every 250.3 ms; 6.01 / 6.40 / 6.5 ms |
| the screens walked through (`--tour 2`), no input | 1.39 / 6.40 ms, frozen 7.4 s (Audio and Music never drawn) | 6.02 / 6.34 / 6.5 ms, 0% |

By the same arithmetic five seconds of moving the mouse put the next frame about a minute off, until the next input drew
one. Now (`Pacer::frame`, `LauncherApp::pace`, from `raw_input_hook`, before anything of the frame is drawn) a frame asked for
ahead of its time waits for it where the refresh is known, is drawn for the time it is then with the pointer where it is then
(`GetCursorPos`), and the next is an interval after it; the pace is never more than an interval off; and egui is told the
wait with its `predicted_dt` added back (`ask_for_frame_in`). Where no refresh is known (Linux, macOS, where the presenting
waits for the screen) a frame for input is drawn as it comes, as before, and no longer puts the timed ones off. Input events
that come during a wait are taken by the next frame together (eframe asks for a frame for them, `RepaintNext`, which the
system folds into one paint), so they do not queue up. What started the bursts of the walk through the screens without input
was not found; they were frames egui or eframe asked for at once, and are no longer counted. Not measured: beside a running
game (the same code with an interval of two refreshes; the card was in use), a real mouse and keyboard (posted messages
only; moves injected with `SendInput` drew nothing extra in either build, so whether eframe's frame for raw mouse motion
anywhere on the screen, `device_event`, did the same is from its code alone), and a window covered all over (a run with a
frame log is drawn as if seen).

**Still while the game runs** (2026-12-18). While a game it started ran, the launcher went on moving wherever its window
could be seen (the sky, the logo's bob, the glow round the menu bar), at an even share of the screen's rate. Now nothing
on it moves then. What only moves (the sky, the logo, the menu bar's pulse, a binding's blink, the note beside the playing
track) goes by a clock of its own, `Cx::motion` (`sb4_look::ui::set_motion_clock`, set every frame from `Motion` in
`app.rs`), which stops while the game runs and goes on from where it stopped when it ends, so that nothing jumps; and no
fade is drawn into the running screen. The game's own settings menu never sets that clock and moves as before. What goes
by the time and not only moves (a prompt's countdown, a toast's fade-out, the "Saved" mark) still goes by `Cx::time`.
A window that is seen is then drawn (`Drawing::Still`) for input, paced as beside a game before, and otherwise only for a
look every 250 ms (`SELDOM_MS`), as a hidden one is: the next track, an HD build's progress, and the game's end where
nothing wakes the launcher for it (elsewhere than on Windows) come with the next look, which draws the same picture. In
front with a gamepad connected it waits only 16 ms instead (`still_wait`, `PAD_READ_MS`), drawing the same picture each
time: the pads are read only in a frame, and a press of A on "Show the game" would otherwise wait up to a quarter of a
second, or on Linux, where a pad's state is read rather than its presses, not be seen at all if it was shorter (gilrs, on
Windows and macOS, keeps the presses). On Windows the game's end wakes it at once (`wake_when_ended`), and it asks for its
next frame straight away. A frame taken up more than an interval late now begins the pace afresh, the next an interval
after it (`Pacer::frame`): drawn at once, as it was, the next was only drawn over, and the first frame for input after a
still window's look, which is late by all the time since that, let the one after it through at once too. Measured as
above, with a stand-in for the game beside the launcher (`fake-game/` in the test folder: no window and no work; it ends
with 0 when `run.py` says so), started with `--play`, so that the launcher waits on a child process as it does on the game;
frames a second, median / p99 / worst interval, and snapshots of the window on the screen four a second (`snaps@4`):

| a game running, the window seen | the lag fix alone | held still |
|---|---|---|
| in front, idle | 82.6 a second, 12.05 / 12.59 / 12.6 ms; 11 snapshots, all changed (up to 2,155,348 of 2,304,000 pixels) | 4.1 a second, 250.4 / 250.5 / 250.5 ms; 11 snapshots, none changed |
| mouse moving (1,000 moves a second) | 82.6 a second, 12.05 / 12.57 / 12.6 ms | 82.6 a second, 12.05 / 12.57 / 12.6 ms; the first two frames for it after a look 12.3 ms apart (0.47 and 0.43 ms before the late frame began the pace afresh) |
| idle after the mouse | 82.4 a second | 3.8 a second, 250.5 / 250.7 / 250.7 ms |
| not in front, mouse over it; idle after | 82.4; 82.3 a second | 82.4; 4.9 a second |
| the game ends | 166.7 a second from then | seen 7.1 ms after the stand-in was told to end (it looks every 5 ms); moving from the next frame, 7.0 ms later (it waits for the pace), then 166.6 a second (6.02 / 6.14 / 6.2 ms, none late), every snapshot changed |

The runs of the lag fix again on this build, without a game (in front idle, mouse, clicks, a drag, the wheel; not in front;
minimised and brought back): 166.5 to 166.8 frames a second, median 6.01 to 6.04 ms, p99 at most 6.43 ms, none late but one
28.8 ms gap where `unfocus` minimises the window and shows it again, which the build with the lag fix alone has there too.
Not measured: a real game beside it (its window, and its use of the card); a window covered and uncovered while the game
runs (a run with a frame log is drawn as if seen); a track change or an HD build while it is still; the reads of a gamepad
(none was connected: `still pads` in the frame log marks them).

**While the HD pack is built.** The builder's use of the card is what is left, and it is a matter of how long one
dispatch of the card is: the compositor itself is hardly touched (`DwmFlush` without a window of ours: no gap over
6.2 ms in 130 s of a build, two of 38 ms in the first seconds of a benchmark of the largest tile), but a window of
another program that draws in the middle of a dispatch is delayed by the whole of it. Per tile size (the launcher's frames
laid beside the builder's own trace by their time of day) the frames over 25 ms went with the tile area: 0.5 a second
in tiles of 96x96 (a 64 ms tile), 5.5 to 7.7 in 160x160 and 160x288 tiles (116 and 320 ms), with no more of them for
the cargo build, the processor priority or affinity, `tasks_max` or the length of the builder's submissions. The
`cubecl-wgpu` setting `CUBECL_WGPU_MAX_TASKS` (compute tasks gathered in one submission, 32) was tried at 32, 8, 4, 2
and 1 on the same 200 textures, one run each: the upscaling took 141, 147, 160, 177 and about 250 s (191 textures of 200
by then), and the frames over 25 ms were 167, 164, 156, 154 and 119 (in 141 to 250 s): it makes the build slower for hardly fewer stalls, since each
dispatch stays as long as it was. Resting the card for as long as it worked (waiting for it to finish every 4 or 8 ms of
work and sleeping 2 to 8 ms) did the same: the same stalls per tile, 25 to 40 per cent more time. What the stalls were:
with every layer waited for, one 3x3 convolution of 180 channels over a 160x160 tile is a single dispatch of 22 ms (7 of
them per forward), a convolution of 64 channels over 320x320 (the network's upsampling) one of 53 ms, and the `MatmulEntry` kernels
44 ms at most in a 288 tile; the launcher's present waits behind such a dispatch. `tools/hd-pack/src/nets/dispatch.rs`
now cuts the layers: a convolution (padded once with the zeros it would add) a few rows of the picture at a time and a
linear layer a few tokens at a time, each piece of at most 1.7 billion multiply-adds (`DISPATCH_MACS`, a few
milliseconds; `SB4_HD_DISPATCH_MACS` changes it, 0 leaves layers whole). The cut by rows gives the networks' values
to the bit (the three networks, full and half precision, a test picture of 160x160: 0 values of 1.2 million differ;
plain against plain was also bit-equal in half precision), where cutting convolutions by output channels instead
changed 14 per cent of DAT's values in half precision by up to 1.2/255 (the card picks another kernel for another
shape); it is quicker, too (a DAT forward of a 160x160 tile 0.64 s, 0.58 s cut). Measured the same way on 200
textures (launcher on its tour at 175 a second on the hidden desktop, whole against cut layers, alternating, two runs
each): the upscaling took 143 and 134 s whole, 155 and 150 s cut (8 to 12 per cent more, most of it the first use of
the new shapes: in the tiles themselves the cut layers were quicker); frames over 25 ms 385 and 365 whole, 92 and 97 cut
(2.7 a second, 0.6), over 50 ms 133 and 141, 15 and 17, the slowest 175 and 154 ms, 79 and 75, p99 of the frame interval
41.7 and 16.7 ms. In the steady tiles (a 100 texture run with the builder's trace beside the log) no frame went over
21 ms (93 over 25 ms before). Not cut: the attention's matmuls (about 8 ms), the loading of the networks (30 s at the
start of a build, 150 to 190 frames over 25 ms as before) and the first use of each tile shape (compiling and tuning
kernels, a few seconds each, the rest of the stalls).

**A game and a build at once.** On the owner's settings (Cosmic Cove, path tracing, HD, frame interpolation, 175 a second
without a build, two runs each, alternating): the game runs 59.9 game frames a second and 175 pictures a second with
no gap over 12 ms; with the builder on the card, 59.5 game frames a second, 1.00 picture per game frame (60 a second:
the frames between are left out, since a picture costs the card 7.5 to 9 ms instead of 3) and 22 to 23 gaps over 33 ms,
up to 182 ms. So the launcher stops a build when the game starts (`State::hd_pause_for_game`: any program of the
game, also one it did not start) and goes on at the game's end, as a build asked for while a game runs waits
(`hd.waiting`); what the build made is kept, and the loading of its networks and the texture in the making are done
again. The row says so (`The build is paused while the game runs ...`, in the three languages). A build the player
stopped stays stopped, and the cargo build of the builder is not stopped (it does not use the card).

## Settings menu in the game

F2, a gamepad's View button (Create, Select or −; while nothing is bound to it), or both sticks
pressed and held a moment, opens the launcher's settings screen over the darkened game: the same menu of pages down the left under the game's logo, the open page in
its window on the right, the button hints at the foot. It is not a copy: the screen, its pages
and the prompt that takes a key or button for a binding are one piece of code
(`crates/look/src/settings.rs`, with the rows, lists and the VR page in `page.rs`) that the
launcher draws over its sky and the game over its own picture
(`crates/render/src/settings_menu.rs`), laid out with egui as the launcher lays it out at
1280x720 (wider for a wider picture) and painted by the renderer (`painter.rs`) as the
launcher's egui renderer paints it. The look is read from the game's files on a thread of its
own (`assets::load_menu`: the fonts, the logo, the window pieces and one world sky for the
Display page's preview; the HD pack's copies when it is on), with the launcher's look
overrides.

- **Pages.** In a normal game: Display, Graphics, Audio, Controls and Game, every option the
  launcher's pages have. The VR page is offered only while the game is played in a headset,
  where the menu opens on it (see *VR theater mode*); a normal game never shows it. The Game
  page (`crates/look/src/play_page.rs`, the `[play]` table) has what the game does in the
  background, its language, the text speed, and fast-forward's speed and inputs.
- **The game holds still while it is open** (`crates/render/src/hold.rs`, applied by the window):
  the guest's clock stops (see *Threads and timing*), so the game's 60 Hz tick, its alarms and
  its sound all stop, and nothing can happen to Mario while a setting is changed. The game's own
  sound and the remote's fade out over 25 ms at the sound output (`Output::hush`: within what is
  queued there, about 40 ms, so the fade is over before the queue runs dry, which is then no
  "gap") and back in when the game goes on, once the queue has refilled; the menu's own sounds
  play all the while. The rumble stops as it does under any of the port's menus and behind
  another window (*Host input*, phase 6), and runs again afterwards if the game still wants it;
  a headset whose session is not focused takes no vibration from the game. The picture under the
  menu is the game's last frame, drawn again each time the menu's screen changes (the frame
  kept for the frames between, or, where frames are drawn as they come, the last whole one:
  `Pace::whole`). A frame the game cut in parts (seven at start-up, none seen after) is not
  drawn again, since its parts' textures and copies were made for one drawing; until there is
  a frame to draw again (F2 in the first moments) the game runs on, since the menu could not
  be drawn, and is held from the next whole frame. Frame-dump runs and windows opened with `--background` never hold
  (development aids). In a headset it is the same: the headset's frames go on showing the room
  and the screen with the menu over the kept picture.
- **In the background** (Game page, `play.in_background`): `keep_running` (the default: the game
  goes on with its sound, as before), `pause` (it holds still, as under the menu) or `mute` (it
  goes on, its sound faded out). The background is the window not being the one in use
  (`WM_KILLFOCUS`, acted on at once, not at the message loop's next turn); in a headset the
  window does not count, and the game is in the background while the player is in the headset's
  own menu (the session not focused) or the headset is not showing the game. Input is dropped
  and the rumble stops in the background whatever is chosen, as before.
- **Working it.** Up and down choose, left and right change, A, Enter or Space selects (steps
  into a page, opens a list, asks for a binding), B, Escape or Backspace goes back: out of a
  list, then from the page to the menu of pages, then out of the menu; Resume, first in the
  menu (the launcher has Back after the pages instead), and F2 close it too. The bar stays on
  the item the pointer was last over, and the keys go on from there; the open page follows only
  keys and clicks. Quit Game, last, in the window and in a headset, asks "Quit the game?"
  (what was done since the game last saved is lost) with Keep Playing chosen and lit, as the
  pointer lights a button (a slightly deeper blue alone was not seen; not lit while fingers are
  used, since they have no position to show), as in the launcher's questions, and on a yes ends
  the game as closing its window does. Restart Game, above it, asks the same way and then starts
  the game again from its beginning: the window closes and the renderer is settled as for
  quitting (the pipeline cache written, the card idle; its objects are left to the system),
  then, started by the launcher (which passes `--from-launcher` and its process id), the game ends with exit code 64 and the launcher starts it again, staying behind it as it
  was, after taking in what the game's menu last wrote to the settings file; started on its
  own, or with the launcher closed since, it starts itself again with the options it was given
  (`MenuHost::restart`). Tried on 15 Dec by posting the menu's keys to the game's window: with
  `--from-launcher` the game ended with 64 and said so in its log; without, it started itself
  again with the same options. The launcher's side (64 starts the game again) has not been
  tried, as the launcher reads keys only while its window is in front. A long
  menu (the headset's, with the VR page) is set a little smaller so that it ends above the
  button hints. The mouse clicks, drags and scrolls in the window. On Controls a binding is
  taken from the next key, mouse button, gamepad button, stick or trigger. While the menu is
  open the game hears nothing, nor does it hear the press that closed it.
  The hints at the foot show the buttons of what is played on (A and B, Cross and Circle, Enter
  and Esc, a headset's controllers' A and B or, where they have no B, their menu button, or the game's own A and B), as the game's prompts do.
- **Its sounds** are the launcher's, at the launcher's levels: the same four of the game's menu
  sound effects (and a fifth for popping up, below), read with the look (`assets::load_menu`), asked for by the same page code
  (`Cx::sfx`), handed to the program through `MenuHost::play_sound` and added to the game's
  sound at its output, at the effects volume times the master volume (`crates/audio`,
  `oneshot.rs`). Popping up, however it was opened (F2, both sticks held, in a headset or
  not), it makes the game's own sound for its pause menu appearing (`SE_SY_PAUSE_ON`; the look
  has it as `open`, and the override file's `[sounds] open` can name another). The launcher
  has no such moment and never plays it. A run that plays no sound plays none of these either. The Audio page's "Test
  effects" row with its "Play a Sound" button is the launcher's alone: in the game its own
  sound is the test.
- **What changes at once**, while the game runs: the frame-rate cap, vsync, frame
  interpolation and the FPS counter (the window's pacing and overlay), internal resolution
  (the render target is made again), sharpening (in the present pass), anisotropic and texture
  filtering (the samplers are made again, `Renderer::set_quality`; forced linear filtering
  applies to the textures a draw shows as pictures, while framebuffer copies and the textures
  read as data, indirect offsets and depth,
  keep the game's own filtering, which its blurs, glows and warps are made with; a copy the game
  reads back from memory in another format becomes an ordinary texture and is filtered like one,
  which nothing in the game has been seen to do), HUD placement (the layout hooks read it every frame),
  HDR's brightness settings (max brightness, paper white, midpoint, highlights, saturation,
  glow: the output pass and the draws read them every frame),
  master volume (ramped over about 10 ms), music and effects volume (the game's own sound
  system applies them to its music and to its effects, there within about 100 ms), the sound
  output device (opened on a thread of its own while the old one plays on), every control
  setting and binding
  (`sb4_input::configure`), the player's own texture pack switched on or off and Read Again
  (read on a thread of its own, then every texture decided afresh at a frame's start, so a
  frame's textures all come from one pack), dumping textures started or stopped, HD textures
  switched off and on again in a game that started with them (the same: every texture decided
  afresh at the next frame, with the pack's copies or without), the render resolution, and
  in a headset the VR settings as before. And, 400 ms after the last change to them (and
  once no mouse button holds a slider), the monitor, the window size and the screen mode (size
  and refresh rate)
  (`App::place`): a framed window takes the new size in the middle of the chosen monitor, a
  borderless one covers that monitor, and a fullscreen one switches that monitor to the new
  mode, the desktop's mode going back on a monitor it leaves; the swapchain follows the
  window as when it is resized by hand, and the pace follows the monitor's refresh rate (HDR
  follows the monitor the window is then on, as when it is dragged there: its brightness, and
  HDR turned off there; see *HDR*). Tried
  on 15 Dec in a framed window (1280x720 to 1360x720 to 1360x672 from the Display page, the
  picture following); borderless and fullscreen not tried, as they take a whole monitor.
- **What waits for the next start**, each saying so in the launcher's orange note under the
  option while it differs from what the game started with: window mode (framed, borderless
  or fullscreen draw on different windows: with the title bar the game is drawn in a window
  under it), aspect ratio (the game
  reads its layout width while it sets up its cameras and layouts, and the wipe models are
  widened once), anti-aliasing (the render targets and every pipeline are made for one sample
  count), HD textures switched on in a game that started without them (no reader for the
  pack's copies was started; the note says they come on at the next start), the texture
  pack's folder (chosen in the launcher, whose folder dialog the game does not have), HDR, its format and
  the colour depth (the render target, the swapchain and every pipeline are made for one
  colour format), the upscaler and frame generation (their kits are started with the
  swapchain), the graphics card, the speakers (stereo or surround: the game's sound program
  is told once, at its start), and the game's language (the console setting the game reads
  once, at its start).
  The launcher's music switch is saved for the launcher.
- **Saving.** A change is written to the settings file 300 ms after the last one, and within 2 s
  of the first (a slider being dragged, or a list gone through, is written once), and whatever is
  left when the menu closes or the game ends; a write that fails is tried again a second later.
  Only the values changed are written, into the file
  as it is then (`Settings::apply_changes`), so everything else in it stays. An open launcher
  looks at the file once a second and takes in each page the game changed, unless that page
  has unsaved changes of its own (`State::follow_disk`). The menu opens on the file as it is
  then, with the FPS counter as F3 left it.
- **Development aids**: `SB4_MENU=<page>` opens the menu at the start on that page
  (`display`, `graphics`, `audio`, `controls`); `SB4_MENU_KEYS=<seconds>:<press>,...` makes
  presses (`up down left right accept back`) once the menu has been open that long, for frame
  dumps of it being worked in runs where the keyboard is not read; each press is written to
  the log with where the keys are then (page, row, and the label of the row). Presses in the
  menu's first seconds can be lost while its look is still being read: start them 4 s in. On
  the Graphics page of a game with a graphics card listed, the last rows are Dump textures,
  (where the card traces rays, Path tracing and Light bounces,) Graphics card and the page's reset. `SB4_WATCH_MS=<ms>` has the drawing thread's stage
  watch report waits from that long (400 ms otherwise); `SB4_TEX_LOG` also writes, for a frame
  of the game's that took over 50 ms to draw, how long each step took (fence, letting go,
  textures, geometry, recording, submitting, presenting), and for uploads over 20 ms where
  their time went. With `SB4_PIPELINES=wait` (as the test scripts run) the first frames of a
  new scene take 200 ms or so, waiting for their pipelines; as played they do not. `SB4_VR_MENU=1` opens the
  menu as a headset has it, with the VR page, without one; `SB4_MENU_TOGGLE=<seconds>,...`
  opens or closes it, as F2 does, at each of those times after the window opened. The game's
  log says when it holds still and for how long (`[hold]`).

## Checking pictures against the console's

A frame the game drew can be taken out and drawn by something else, so that the pictures show how
each draws and nothing of what the game was doing. `SB4_RECORD=<folder>` with
`SB4_RECORD_FRAMES=<n>,<n>,...` in the environment writes those shown frames as `<n>.dff`: the
registers at the frame's start, its commands with the display lists in place of the calls to them,
and the memory they read, where they read it (`crates/gx/src/record.rs`). They are Dolphin's FIFO logs,
so Dolphin opens them; `sb4-game --replay <folder>` draws them here, each six times
(`SB4_REPLAYS=<n>` for more: HD textures load meanwhile; what a picture takes from the one
before it settles, so compare as many times on both sides), and prints which dumped pictures are
whose. Three comparisons are worth making, each finding what the others cannot:

- Dolphin's hardware renderer at the same resolution, pixel by pixel, for wrong materials, textures
  and geometry. The two agree but for hairline edges.
- Dolphin's software renderer at the console's resolution, by large areas, for what depends on the
  resolution (the glows, painted mip levels): Dolphin drawn larger is off in the same way.
- The same frame here with the HD textures, anti-aliasing and filtering on and off.

The two renderers of Dolphin's disagree on one thing nobody seems to have measured on a console:
the software renderer spreads the colours of a triangle's corners straight across the screen, the
hardware ones in perspective, as this port does. It shows on large triangles close to the camera, as
a soft difference of up to 20 of 255 (a rock face of GoroRockGalaxy, the grass of a close-up).

Every mission but the green stars' was gone through this way on 2026-12-14 (each star and 20 to 30
places of it), with the title, the file select, the opening story, Starship Mario, the eight world
maps and the credits.

A frame's draws can be left out by overwriting their commands in the file with zeros (no-ops):
drawing ever more of a frame with both finds the first draw that differs.

## Phases

| # | Phase | Done when | Status |
|---|---|---|---|
| 0 | Plan, workspace, launcher kicked off in its own session | This document; launcher session running | Done |
| 1 | Disc ingestion | `sb4 info` reads the WBFS; game files extracted | Done (extracted with DolphinTool; built-in extraction also works given a key file) |
| 2 | Instruction decoding | Every instruction in the executable's text sections decodes | Done: 1,637,736 words, none undecoded in the main code section |
| 3 | Function discovery and code generation | All functions found, jump tables resolved; generated crates compile | Done: 50,013 functions, 157 switch tables, 96 code crates |
| 4 | Runtime core | Boots to the game's main loop headless, guest debug prints visible in the console | Done: the main loop runs at 60 frames per second and the game's own debug output prints |
| 5 | Graphics | GX to Vulkan: first logos, then title screen, then a full level with correct materials | Done: the title screen, file select, the opening story's 3D scenes, Starship Mario, the World 1 map and the first galaxy (Yoshi Star Galaxy) render at 60 game frames a second; materials were checked in every level against recorded frames (see *Checking pictures against the console's*) |
| 6 | Input, audio, saves | Playable with a controller, music and effects, saving works | In progress: input done (one Wii Remote with Nunchuk from keyboard and mouse, Xbox pads, PlayStation and other pads; prompts show the buttons of what is played on); music and effects play; saves open |
| 7 | Ultrawide | 21:9 and 32:9 with no stretching, no edge pop-in, HUD placed correctly | Done for the menus, Starship Mario, the World 1 map, the scenario select and the first galaxy, checked at 21:9 and 32:9 |
| 8 | Uncapped framerate | Smooth at 144/240 Hz with game speed unchanged | Done: frames between game frames by blending transforms; caps and vsync hold (144, 30, 165 Hz measured) |
| 9 | Launcher integration and polish | Launcher starts the game with its settings; performance pass | Done: the display, graphics (MSAA added), control and audio settings (the device and the master, music and effects volumes) reach the game; about 560 frames a second uncapped |
| 10 | HD texture pack | Every texture upscaled 4x per side at build time, on by default, switchable in the launcher; the launcher uses it too | Done: recipe 8 gives every texture with a picture in it a copy (3,399, the Mii face parts among them; 78 of one colour and 76 that would be the same picture keep the game's own), and the 95 of them with painted mip levels a copy for each way their levels are painted (99), made from the texture with the console's dither taken out, by four models (HDcube3 for strong lines; finer detail only where it, PBRify V4 and HDcubeDigital-A agree; HDcube-Alpha for transparency and font letters), held to what the original supports; about 50 minutes on a Radeon RX 7900 XT (1.31 GB), and a recipe 7 pack is brought up to recipe 8 in place in about 8; game and launcher load it, and the switch turns it off for both |

Honest scale: phases 1–3 are tooling and can move quickly. Phases 4–6 are the bulk of the work —
on the order of an emulator's high-level layer for this one game. Phases 7–8 build on a working
renderer. Each phase ends with something you can run.

## Build and run

```
cargo build --release -p sb4                      # the tools
target/release/sb4 info <disc image>              # disc header and partitions
target/release/sb4 extract <disc image> [--out extracted] [--common-key <file>]   # the game folder, as Dolphin lays it out
target/release/sb4 functions extracted            # function discovery statistics
target/release/sb4 recompile extracted            # writes game/code (generated, git-ignored)
cd game && cargo build --release                  # compiles the generated crates + sb4-game
cd game && target/release/sb4-game                # opens the game window (from game/)
```

**Closing does not wait for shaders half made** (16 Dec, the stress run with the game drawn as ever:
"did not close"): the compile threads were waited for, 7.2 s in one run, as one pipeline can take the
driver many seconds, and a restart waited with them. Where the program ends right after
(`Renderer::settle_for_exit(true)`) they get a tenth of a second (`Pool::leave`); what they are at goes
with the process. The pipeline cache is written all the same: it may be read while they add to theirs.
From "the window is closing" to the save whole on disk: 7,192 ms before, 114 ms after.

### Build choices and build speed

`sb4 build` builds and fetches what the player chose: the HD texture pack (`--hd`/`--no-hd`;
about 50 minutes on a fast graphics card) and each upscaler kit (`--dlss`, `--fsr`, `--xess` and their
`--no-` forms; 276, 73 and 77 MB). The choices are kept in `hd/choices.txt` (`crates/hd/src/choices.rs`;
git ignores `hd/`), written by `sb4 build` once it can begin and by the launcher's Updates screen
(the *HD Texture Pack* and *NVIDIA DLSS* rows). A part with no line is not chosen yet: on a
terminal the first build asks about each plainly, with what it is for, its size or time and a
default; with no terminal (the launcher's update, a script) nothing is asked and a part not chosen
is the HD pack where one is finished or begun (updates always went on with it, and do not start one
the player never asked for), a kit where it is fetched already, FSR and XeSS (any card), and DLSS only
on a PC with an NVIDIA card (`reg query` of the display adapters; elsewhere the NVIDIA driver's
folder). Where DLSS is chosen (the question, the launcher's rows) NVIDIA's words are said: its
licences are kept with it in `hd/kits/dlss`, its driver updater runs at each start of the game and
contacts NVIDIA, and it needs a GeForce RTX card. Turning a part off never removes anything: a
finished pack stays in use and untouched, a kit stays fetched; turning the pack on goes on in
`hd/pack.next` where its last build stopped. The update passes the build command each choice that
was made, so what the launcher shows is what is built. `sb4 build` says at its end what was
installed and what not, and how to add it; `--dry-run` says what it would build.

**The launcher looks after the pack too** (`launcher/src/hdpack.rs`, decisions in `crates/hd/src/manage.rs`; see
`launcher/README.md`, "The HD texture pack"): the Graphics page's HD textures row and the Updates screen's
HD Pack line say what is there (read from `hd/pack`, `hd/pack.next` and the builder's `hd/pack.progress`), what
making it takes (time, 1.5 GB less what is made, 3.3 GB more while the builder is not built, and the models not on the drive: the four files of
`manage::MODELS`, 276 MB, with a test in `tools/hd-pack` that they are the builder's), and install, rebuild
(`sb4-hd-pack build --again`: made anew in `hd/pack.next` beside a finished pack, which stays in use), continue,
stop and uninstall them. Uninstalling removes only inside `hd/` (links as links), the manifest first, and writes `hd = no`
in `hd/choices.txt`. `manage::PACK_RECIPE` is the builder's `RECIPE` (a test says so).

Before a long build starts `sb4 build` checks what has a plain remedy: cargo (also found in
`~/.cargo/bin` when the terminal's path lacks it), the game files, room on the drive for what is not on it yet (a
clean build of the three workspaces came to 3.3 GB, so 3.7 with a margin; 1 GB for a rebuild or an
update; each kit and the pack add theirs, 1.5 GB for the pack with 0.28 for the models and 3.3 for the pack builder's own build, only while they are missing), a folder shallow enough for Windows' 260 characters (the longest file path of the
checkout's own folders, with a short folder for cargo's files when the checkout is deeper than
110), and the launcher or game not running (their program files cannot be replaced). A cargo
step that fails anyway is read for the same causes (a full drive, a running program, a path too
long, no C++ build tools, no network) and the error says what to do.

**What a build does at the same time.** `sb4 build` fetches the kits in the process itself (the
shared `sb4-kits` crate; a step that built the pack builder's whole neural network stack, 4,082
CPU seconds, to download files), then builds the launcher (a quarter of the cores) and the game
(the rest; fewer when the free memory would not hold one compiler per core: 1 GB each, 0.85 GB
was the most seen) side by side with the kits downloading, writes both icons with the launcher as
built (not through `cargo run`, which would build it first), and builds both again, which is nothing
where an icon is as it was. Building the game's code crates alone first (`--exclude sb4-game`) left
its renderer and interface crates to the last step, serially: 88 s of a 250 s build; the game is
built whole instead. The game's build script ran `git status` without `--no-optional-locks`, which
writes the refreshed index back, a change in a file the script watches: the game's program was
compiled and linked again (10 s) at the next build after any change to a file. `game/code`
keeps a note of the game file, configuration and `sb4` it was made from, and a build with the
same ones skips the recompiler (1 to 5 s). `--sequential`, or fewer than six cores, builds one
program at a time; `SB4_BUILD_SEQUENTIAL` does the same.

Measured on this PC (Ryzen 7 5800X3D, 16 threads, shared with other builds, so the wall times
are padded and the CPU seconds, the user and kernel time of the whole process tree, are what to
compare), HD pack off, DLSS off:

| | before (main 6750e67) | after |
|---|---|---|
| tools (`cargo build -p sb4`), clean | 51 s, 332 CPU s | 112 s, 405 CPU s (+ `sb4-hd`, `zip`) |
| kits, 2 already fetched, through `cargo run` of the pack builder, clean | 587 s, 4,082 CPU s | 0.2 s |
| launcher, clean | 181 s, 851 CPU s | beside the game |
| game, clean | 291 s, 1,800 CPU s | beside the launcher |
| icons, and the programs again for them | 20 s, 47 CPU s (the launcher only) | 27 s (both programs, side by side) |
| everything above, clean | 1,142 s, 7,113 CPU s | 419 s, 3,160 CPU s |
| `sb4 build` after a change in `sb4-look` | about 70 s, 207 CPU s (+ 10 s the next time) | 52 s, 205 CPU s |
| `sb4 build`, nothing changed | 13 s | 6 s |

Tried and left as it was: `opt-level = 1` for the whole game (a clean build: 1,564 CPU s against 1,800, 13% less; but the game thread's busy time, the route from the title to Starship Mario with `-x`, was 5.68 ms against 5.30 ms per game frame, 7% more, one run each on a quiet PC: the generated code is the game's hot path, so the profile stays `opt-level = 2`; `codegen-units` was not tried, as the 97 code crates already fill the cores until the last 54 s, the renderer and the program itself); `debug = "line-tables-only"` in place of `debug = 1` (a clean launcher:
877 CPU s against 851, no gain); `rust-lld` (`rust-lld.exe` links the game here, with no `LIB`
set, 5.9 to 7.6 s against 7.3 to 8.2 s for the relink of the game's program with `link.exe`:
1.5 s; set as the target's linker it rebuilds every crate once, as it does build scripts, 844
CPU s for the launcher, so it was left out, and no fallback is needed); combining the tools' and the
launcher's `cargo build` (8 small crates are built twice, not the launcher's graphics stack);
one target folder for both workspaces (the game's flags, `target-cpu=x86-64-v3`, and its profile are
not the launcher's, so nothing is shared).

Game options for development: `--headless` (no window; frame-numbered presses, `--point`,
`--stick`, `--trace-gx`, `--trace-panes` and `--dump-frames` need the window and are refused
with it), `--scale <0.25-8>`
(internal resolution as a multiple of the picture's size on screen, over the settings
file's), `--aspect <w:h>` (the picture's aspect ratio, as `21:9` or a number, over the
settings file's), `--window <w>x<h>` (a framed window with that client size, over the
settings file's window mode), `--trace-panes <frame>[-<last>]` (prints every 2D layout pane laid
out in those frames, and each one the centred HUD leaves undrawn), `--vsync`, `--dump-frames <dir> [--dump-every <n>] [--dump-from <frame>] [--dump-to <frame>]`
(PNG of every n-th shown frame, starting at a frame and optionally ending at one; frames are the game's own, unless
`--dump-blend <0-1>` asks for each to be drawn that share of the way from the frame before, as
frames between game frames are; with `SB4_DUMP_STEPS=0.25,0.5,1` in the environment each is
dumped again at those shares, as `frame-<n>-0.25.png`: at 0.001 and 1, each frame should start
where the one before ended, and what does not flickers; `--dump-between <n>` (1 to 15) is `--dump-blend` at 1/(n+1) with
the other shares dumped too, so that each game frame writes the n pictures shown between it and the one before, and itself
last, in that order (`frame-<n>.png`, `frame-<n>-0.50.png`, ...: sort them by frame, then by share, as the first has none
in its name), after the upscaler; `SB4_UPSCALE_EVERY=<n+1>` then has the kit make one of each n+1 and move the others on,
as it does when pictures come several to a refresh; `SB4_DUMP_ONLY=100-106,900-906` dumps
only those of the frames; with `SB4_DUMP_SHOWN=1` every picture shown from `--dump-from` to `--dump-to` is written in order as
`shown-<n>-f<frame>.png`, after the upscaler, those between the game's frames too, which `tools/flicker.py` reads to count
the pixels that flicker: with `--dump-blend 0.34` and `SB4_DUMP_STEPS=0.67,1.0` there are three of each game frame, the
first made by the kit and traced, whatever the card's load; `SB4_DUMP_SHOWN=pace:<n>` keeps the first n pictures in memory
with nothing waited for and writes them once all are there, with the time each was drawn, so that the game goes on at its real pace),
`--replay <folder or .dff file>` (draws recorded frames instead of
running the game: see *Checking pictures against the console's*), `--vk-validation` (Khronos validation layer;
set `VK_LAYER_VALIDATE_SYNC=1` as well for synchronization checks), `--timeout <s>`,
`--settings <file>` (the launcher's settings file; default is the launcher's own),
`--overlay <off|fps|dev>` (the performance overlay, over the settings file's; F3 steps through them in the game),
`--hdr-calibration` (opens the window on the HDR calibration alone, in HDR whatever the settings
say, and ends when it is closed: what the launcher's Calibrate HDR starts; with HDR on, dumped
frames are what the screen is sent, 16-bit PNGs marked as PQ in BT.2020, and `SB4_HDR_SIGNAL=scrgb`
asks for scRGB where the surface offers both; `SB4_DUMP_SCREEN=1` dumps what is on the window,
scaled and sharpened, in place of the game's picture as it left the render target),
`--mute` (no sound; runs with `--headless`, scripted presses or pointing are silent anyway), `--sound`
(sound in a scripted run too), `--dump-audio <file.wav>` (writes the game's sound to a WAV
file as it plays, whether or not it is heard: with the music and effects volumes in it, and the
settings menu's sounds, but before the master volume; and what it sends to the
Wii Remote's speaker to `<file name>.speaker.wav`),
`--press <button>@<seconds>` or `--press <button>@f<frame>` (presses a Wii Remote button once
at that time or when that frame is shown, for scripted runs: `A B 1 2 + - UP DOWN LEFT RIGHT Z
C`, and `SPIN`, a shake of the remote; give several to press buttons together),
`--hold <button>:<frames>@f<frame>` (holds a button, not `SPIN`, for that many frames from that
frame on), `--point <x>,<y>@f<frame>` (from that frame on,
the remote points at x, y, each from -1 to 1 across the picture, x right and y down; until
then it points away from the screen), `--stick <x>,<y>@f<frame>` (from that frame on, the
Nunchuk stick is at x, y, each from -1 to 1, y up; any `--press`, `--point` or `--stick` makes
the run scripted only, so the keyboard, mouse and gamepad are ignored; so does `--hold`),
`--point2 <x>,<y>@f<frame>` and `--hold2 <button>:<frames>@f<frame>` (a second player, there
from the first of them on, whose remote points and holds buttons as `--point` and `--hold` make
the first player's; `--leave2 f<frame>` takes that player away again),
`--stage <galaxy>[:<scenario>][@f<frame>]` (once Mario has stood on Starship Mario for a few seconds,
and not before that main loop frame (counted in the game's own main loop frames, unlike the shown frames of
the other options; the hub script's request goes out at 1313), goes to that galaxy and scenario, 1 when not given, as the world
map does: the game's own request for a galaxy, then the scenario select answered as a click on
the scenario's star would; the level loads, its intro camera plays and Mario can then be moved.
Galaxy names are the folders of `StageData`, as `IslandFleetGalaxy` (Sky Station) or `YosshiHomeGalaxy` (Yoshi Star);
it needs a save that has reached Starship Mario's hub (the scenario need not be open in it); a galaxy
that is not on the disc, or a scenario beyond the galaxy's own, is refused before the game starts;
the world maps, `WorldMap01Galaxy` to `WorldMap08Galaxy`, are gone to as the game goes to them, without a select;
it is `game/app/src/warp.rs`), `--place <x>,<y>,<z>@f<frame>` (puts Mario at that place in the
level, in the game's own coordinates, when that frame is shown; give several), `--trace-mario <frame>[-<last>]`
(prints where Mario is in those frames, for finding such coordinates), `--peek f<frame>` (prints what
the memory the hooks use holds in that frame: each data address the hooks read or write, by the American
version's address, where it is in this version, and eight words there; for checking another version's map
of addresses), `--trace-gx <frame>[-<last>]`
(prints every draw, its textures and render state, and every framebuffer copy, with its filter and gamma, in those frames;
for draws of up to 12 indices also the screen rectangle, the TEV stages and the indirect
setup). Frame-numbered presses land at the same point every run, as long as the run keeps
pace: tracing hundreds of frames slows the game so much that parts timed in real time drift
and the route goes elsewhere, so trace a few frames per run. From storage with no saved game
(copy `game/nand`, empty `title/00010000/53423445/data` in the copy, and pass it with `--nand`),
this creates file 2 with the Mario icon and plays the opening to Peach's letter (settled from
about frame 2840): `--press A@f530 --press B@f530 --press LEFT@f770 --press RIGHT@f830
--press A@f890 --press RIGHT@f1070 --press A@f1130 --point -0.55,-0.33@f1380 --press A@f1440
--point 0.28,0.6@f1500 --press A@f1560 --point 0.5,0.78@f1800 --press A@f1860 --press A@f2300
--press A@f2600`.

**Starting from a given save.** The game keeps its save in `<nand>/title/00010000/53423445/data/GameData.bin` (12,448 bytes, the
same file the launcher's Saves page imports and exports), and writes to it. To test with a finished game (the 100 % save of 242 stars), make a
copy of a storage folder, put the file there under that name, and pass the copy with `--nand <copy>`; never the real `game/nand`, and never
put a player's save in the repository. `sb4-launcher --nand <copy>` does the same for the launcher's Saves page. The hub route above then
chooses file 1, which the save fills.

**Commands to a running game.** With `SB4_CTL=<path>` in the environment, the game reads
commands from that path, one per line, so that a run is looked at and steered where it is, by a
person or an agent, instead of in a new run with other options (`game/app/src/ctl.rs`, after
mkw-recomp's `ctl.c`). On Linux and macOS the path is a named pipe, made if missing
(`echo frame > <path>`); on Windows a file whose lines the game takes and removes
(`echo frame >> <path>`). Each command answers with a `ctl:` line in the log: `frame` (the last
shown frame, as frame-numbered presses count them), `shot <file>` (the next game frame drawn, as
a PNG, as `--dump-frames` writes one, with no dump folder needed), `press <frames> <buttons>
[<held>]` (that many frames from now, the buttons, as `A` or `A+B`, pressed once, or held for
that many frames; a hold that ends lets go only of its own buttons, not of what a `--hold`
still holds) and `exit` (ends the game as closing its window does). The commands go by the
window's frames, so `--headless` reads none. The channel's first line says the game's process
(`ctl: reading commands from <path> (process <n>)`), and on Linux `SB4_PTRACER=<pid>` lets that
process and its children read the game's stacks where Yama's `ptrace_scope` is 1 (most
distributions), which otherwise lets only the game's parents in.

**Watching a run.** `sb4 watch [--log <file>] [--match <text>]... -- <game> [<its options>]`
runs the game with everything it prints in the log (`watch.log` by default) and says on the
terminal only what changes what to do next, for a person or an agent who cannot sit and look
at it (`tools/sb4/src/watch.rs`, after mkw-recomp's `tools/runner/watch.py`): the log's lines of
a failure (a crash report, a panic, a lost graphics device) and of each `--match` text;
`STALLED` when the frame has not moved on for 60 s while the game is not paused, with every
thread's stack written beside the log by `gdb` on Linux; `BLACK` when the picture has stayed
black for 2 minutes while frames come; and a last line with how the game ended. It asks through
`SB4_CTL` (a pipe of its own, unless one is given, which is left where it is, in a folder of the
watch's own that only the user may open and that is removed at the end; gdb is stopped after a
minute, and the game when the watch itself fails), `frame` every 15 s and
`shot` every 30 s, and passes `SB4_PTRACER` so that the stacks come out even when the game runs
inside another program such as gamescope.

**Path length.** Windows' linker cannot open files whose full path passes 260 characters. This
workspace sits in a deep folder, so crates with long names (naga's `codespan-reporting`,
winit's `unicode-segmentation`) push paths over the limit. The game build avoids them (shaders
are precompiled, the window is plain Win32). Build the main workspace with a short target
folder, e.g. `CARGO_TARGET_DIR=<short path> cargo test --workspace`.

`extracted/` holds the files from your own disc image (`DATA/sys/main.dol`, `DATA/files/…`),
laid out as Dolphin's Extract Entire Disc lays it out, `tmd.bin` and `ticket.bin` included: the
game does not start without them.

## Is it safe? The audit of 16 December 2026

Players asked whether the project uses an "unsafe" Rust. What is true, as found on 16 December
2026 (the README has the short version for players).

**The toolchain.** Stable Rust only: nothing in the repository uses a nightly feature
(no `#![feature]`, `cargo-features`, `RUSTC_BOOTSTRAP` or `-Z` flag; no `rust-toolchain` file; the
only `.cargo/config.toml` is `game/.cargo/config.toml`, which sets `target-cpu`). The oldest Rust
the setup took was 1.95. Read from Rust's `RELEASES.md` and blog for 1.93 to 1.100.1, what
matters for a program like this one:

| Release | Fix | Matters here |
|---|---|---|
| 1.94.1 (March) | Cargo's `tar` (CVE-2026-33055, CVE-2026-33056) | Only for crates from other registries; crates.io is not affected |
| 1.95.0 | musl patches (CVE-2026-6042, CVE-2026-40200) | No: the repository has no musl target |
| 1.96.0 | Cargo, third-party registries (CVE-2026-5222, CVE-2026-5223) | No: only crates.io is used |
| 1.96.1 (30 June) | miscompiled MIR optimization (the release notes and blog say no more of it); libssh2 in Cargo (CVE-2025-15661, CVE-2026-55199, CVE-2026-55200); Cargo's timeout and retry | The miscompilation, yes: it is in every build and its trigger is not published. libssh2 only for git over ssh, which Cargo does not do here |
| 1.97.1 (16 July) | miscompiled LLVM optimization, "present since at least Rust 1.87", made likelier by a change in 1.97.0 that the release also disables | Yes: any build; its symptoms are not published |
| 1.98.1 (3 September) | trait object vtable with a null function pointer where a function pointer belongs (only 1.98.0) | Yes for 1.98.0 |
| 1.99.1 (15 October) | a Rust function that returns `bool` through FFI left bits 1 to 7 of the return register unspecified on x86-64 (the caller could see a value other than 0 or 1) | Not by a path found here: the bug is in functions Rust defines and C calls, and the project defines none that return `bool` (its calls of SDL's `bool` functions are the other direction). It is the floor all the same, because 1.97.1 and 1.98.1 are miscompilations of any code |
| 1.100.0 | soundness of `sgx::waitqueue` | No: not a target here |
| 1.100.1 (27 November) | a regression in which some types were not inferred as `Iterator`; no security fix | No |

So the oldest Rust accepted is **1.99.1** (`OLDEST_RUST` in `tools/sb4/src/build.rs`, compared as
major, minor and patch, a nightly or beta counting as older than its release). Setup, `sb4 build`
(its preflight), `sb4.sh` and the macOS setup workflow ask for it. A Rust that came with rustup is
updated with `rustup update stable` (setup asks first; `sb4 build` and `sb4.sh` say so and do it);
if it is still older after that (the default toolchain is pinned), the message says to run
`rustup default stable`. Any other Rust gets a message to install rustup's. The launcher's update
runs `sb4 build`, so it goes through the same check; its own message for a missing cargo is
unchanged. Not done: pinning one exact Rust in a `rust-toolchain.toml`, which would make every
player download it and which the owner has not asked for.

**A Rust for the GNU tools on Windows (18 Dec, issue 1).** A player's setup said "Rust: found." and
then built nothing: their default Rust was `x86_64-pc-windows-gnu`, whose `rustc` makes the import
libraries of `raw-dylib` crates (`windows-sys`, `windows-link`, `getrandom`) with the `dlltool` on
the PATH, and theirs was an old 32-bit MinGW's in `C:\MinGW\bin` ("Invalid bfd target"). The
Microsoft C++ tools setup found went unused. The version was checked, never the host. Now, on
Windows, a Rust whose `rustc -vV` host is `*-pc-windows-gnu` (or `-gnullvm`) is not built with:
cargo gets `RUSTUP_TOOLCHAIN=stable-<processor>-pc-windows-msvc` (`GnuRust` in
`tools/sb4/src/build.rs`, `msvc_toolchain` in the launcher's `updates/update.rs`), and the
player's default stays as it is. Setup lists adding it ("Rust for Microsoft's C++ tools", about
1 GB, `rustup toolchain install … --profile minimal`) with its other installs; `sb4 build` adds it
itself, as it updates an old Rust; a GNU Rust without rustup gets rustup's installer (setup) or a
message saying to install it (`sb4 build`). The build tool sets the variable only once rustup has
the toolchain; the launcher sets it wherever cargo is rustup's and the host is GNU. Left alone:
a toolchain chosen already, by `RUSTUP_TOOLCHAIN` or a `rust-toolchain` file in the checkout or
above (as a build without Visual Studio, with the GNU tools, would write). Tested by unit tests of the
parsing; not on a PC whose default Rust is the GNU one.

**The crates.** Names and versions only, to OSV (`api.osv.dev/v1/querybatch`, crates.io), for the
three lock files (499, 370 and 712 packages; 476, 255 and 706 of them from crates.io). Hits, and
whether the project's use is touched (`cargo tree --target all -e all` on each workspace):

| Lock file | Crate | Advisory | Kind | In the build? |
|---|---|---|---|---|
| root | paste 1.0.15 | RUSTSEC-2024-0436 | unmaintained | Yes, as a macro that runs while building (it makes names for other crates' code); no code of it is in the programs. There is no fixed version: the crates that use it (the GPU libraries, `burn`) would have to move to its fork `pastey` |
| root, game | ttf-parser 0.25.1 | RUSTSEC-2026-0192 | unmaintained | Yes, in the launcher and the game: egui's text drawing (`cargo tree` of both workspaces). It reads the fonts the programs give it, not files from the network. No vulnerability is listed; moving off it means a newer egui |
| root | zbus_names 4.3.5, zvariant 5.15.1, zvariant_derive 5.15.1 | RUSTSEC-2026-0370, -0371, -0372 | unmaintained (merged into zbus 6) | Linux only: file dialogs through `rfd` and `ashpd`. No vulnerability; the next `rfd` that uses zbus 6 removes them |
| hd-pack | chrono 0.4.46 | RUSTSEC-2026-0543 | unmaintained | No: in the lock file, not in the build |
| hd-pack | zip 0.6.6 (8 advisories) | GHSA-8hxf-qr8p-62x4 and others | vulnerabilities, fixed in 9.0.0 and 9.0.5 | No: it comes from `tch`, an optional part of `burn` that is off. The build uses zip 9.9.0, which has the fixes |
| hd-pack | zstd-safe 5.0.2 (9 advisories) | RUSTSEC-2026-0395 to -0406 | vulnerabilities, fixed in 7.4.0 and 8.2.0 | No: same, not in the build |

No crate with a fixed version is in a build, so there was nothing to update with `cargo update
--precise`; the lock files are unchanged. Yanked crates are not in OSV's data: not checked.
`cargo update --dry-run` shows only small updates of the same versions, none for an advisory.

**`unsafe` in the project** (blocks written by hand, outside the code the recompiler generates, its examples and its
tests): 871 `unsafe { }` blocks in these crates, counted again by a script on 17 December (a first
count of 16 December said 713, and had left out files), with what they are for. The last column
counts the `unsafe fn`, `unsafe impl` and `unsafe extern` declarations. (Counted again on 20
December for 1.1.0, with the Mac's Metal and Bluetooth code and the work since: 1,100 blocks,
331 of them with a comment within four lines that says why they are sound. The table below is
17 December's.)

| Crate | Blocks | Declarations | For |
|---|---|---|---|
| render | 580 | 117 | Vulkan through `ash` (`gpu.rs` 119, `renderer.rs` 112, `trace.rs` 46); the upscaler kits' C interfaces (DLSS 88, FSR 24 and 17, XeSS 15); window code (SDL 41, Win32 34, macOS 9); the title bar, window placement and painter (Windows calls) |
| input | 41 | 27 | SDL 3 (loaded as a library) and XInput function pointers |
| perf | 39 | 3 | Windows system calls for thread, process and performance counters |
| launcher | 37 | 2 | Windows and macOS system calls (windows, process lists, capture) |
| look | 35 | 11 | Windows monitor and HDR (DXGI, COM) calls |
| sdl | 35 | 32 | SDL 3 through function pointers (window, sound, pads) |
| hw | 30 | 19 | Crash handler (signals, exception filters), the console's services, the local time for saves |
| runtime | 17 | 3 | Guest memory: one reserved 1 GiB mapping, of which MEM1 and MEM2 are backed |
| tools/sb4 | 16 | 2 | Windows calls of the setup program (console, job objects, free disk space, Wine's version) |
| xr | 15 | 3 | OpenXR runtime loading and Vulkan hand-over |
| presence | 14 | 3 | The named pipe to Discord on Windows (Unix sockets elsewhere are plain Rust) |
| audio | 5 | 35 | WASAPI through raw COM |
| gx | 4 | 0 | Reading a vertex as bytes and back (plain floats and bytes, no padding) |
| game/app | 3 | 10 | The game's entry point and its calls into the generated code |

The generated game code (`game/code`, about 96 files on this PC) has about 50,000 more: its calls
between parts of the program, which `sb4 recompile` writes.

No crate that reads a file a player can load has `unsafe`: `disc`, `formats`, `assets`, `dol`,
`j3d`, `hd`, `ppc`, `recomp`, `kits`, `settings`, the shader tool and the HD pack builder now have
`#![forbid(unsafe_code)]`, and the others have `#![deny(unsafe_op_in_unsafe_fn)]` (an `unsafe fn`
must name each unsafe operation in a block of its own, with its reason). The one module that
cannot yet is `crates/audio/src/wasapi.rs`, which keeps its `allow` (every function of the file
is a COM call; it needs a pass of its own).

Faults found by reading (parsers, allocations, sizes, loading) and what was done:

- `Mem::write_bytes` (guest memory) asked whether the range was RAM with the host slice's length
  cut to 32 bits, so a slice of 4 GiB and a few bytes passed for one of a few bytes and was copied
  whole. It asks with the whole length now (test: `a_host_buffer_of_over_four_gigabytes_...`).
- `HostBuffer::write`, `write_many` and `words_mut` (the mapped GPU buffers) added offset and
  length without a check: in a release build the sum wraps, and the check passed. They use a
  checked sum. `HostBuffer::read` made a slice from a null pointer for a buffer never made, which
  is not allowed even for no bytes; it returns an empty slice. (Test in `gpu.rs`.)
- The names of a disc's files are made safe for the host's folders (`sanitize` in `crates/disc/src/fst.rs`),
  but a name ending in dots or spaces, such as `.. `, is the way up on Windows. They are replaced now.
- `Settings::load_from` read a file whole at any size; it reads at most 8 MiB.
- `crates/kits/src/net.rs` fetched any address, `http` included, and followed a redirect to one.
  It is `https` only now (the tests use a local server over `http` through their own way in).
- `// SAFETY:` comments were added where there were none in the guest memory (`runtime`) and the
  mapped buffers (`render/gpu.rs`). Of the 871 blocks, 253 have such a comment within four lines
  of them; the rest (`render` 515 of 580, `input` all 41, `xr` all 15, `audio` all 5, `runtime` 11 of 17, and others) do not.
  Their reasons are the same few (a function loaded from SDL, a Vulkan call with handles the code
  made) and are not yet written out: that is the work that is left.

What was looked at and found sound: the disc readers (WBFS, CISO, WIA and RVZ) cap every size they
read and check the sums; Yaz0, the J3D, BCSV, BRFNT, AST, BAA and JAudio readers cap their counts
before they allocate and read through checked lookups; the community texture reader (PNG, DDS)
has size limits and checks them before decoding; the downloads of the kits, SDL and the models
are pinned and compared before use, written to a `.part` file and renamed; the zip files are
read for named files only, to names the code chose (never to a name the archive gives), with a
size cap; rustup's installer is made in a folder only this user can write (Linux, macOS) or the
user's own temporary folder (Windows), is compared with rust-lang.org's checksum before it runs,
and runs from there.

Not fixed, with the reasons: `Mem::bytes` returns a `&'static [u8]` over memory the game's threads
may be writing, which Rust calls a data race even though the game's own accesses are plain words
(it is how the graphics stream reads a command buffer; a copy would cost time on every draw, and
performance may not change); a Rust nightly is not refused, only counted as older than its
release; the mutable `main` addresses of four of the HD models (`raw.githubusercontent.com/.../main/`)
are not pinned to a commit, so a changed upstream file stops the download (it is never used
unchecked); rustup's checksum comes from the same server as the installer (rust-lang.org's own
practice; the installer then installs from the same site). The Linux and macOS code was checked
only by reading: it was not built here.

## Linux

The game, the launcher and the builder kit build for x86-64 Linux (`x86_64-unknown-linux-gnu`),
on Wayland or X11, with the same code as on Windows wherever the system does not matter. Where it
does, the Windows code is kept as it was and Linux has a branch of its own:

- **SDL 3, loaded at run time** (`crates/sdl`). The game's window, sound and gamepads, and the
  launcher's sound and screens, go through the system's `libSDL3.so.0` (3.2 or newer). It is
  opened with `dlopen` (one beside the program first; if that one does not load, say because it
  needs a library the system lacks, the log says so and the system's is opened instead), never
  linked, so nothing of SDL is needed to build. SDL's video is started on the thread that draws the window (SDL takes that one as its
  main thread). Its other parts (sound, gamepads) start from any thread, one at a time. Gamepad
  events are left off for the window's event loop, and the gamepad thread updates the pads
  itself.
- **The window** (`crates/render/src/window.rs`). The pacing, the menus, VR and the frame logic
  are shared. Windows' message loop and window procedure are in `window/win32.rs`, unchanged,
  and SDL's event loop is in `window/sdl.rs`. The SDL window is made with `SDL_WINDOW_VULKAN`.
  Its Wayland surface (`wl_display`, `wl_surface`) or X11 window (`Display`, `Window`) is handed
  to the renderer, which makes the Vulkan surface itself (`VK_KHR_wayland_surface`,
  `VK_KHR_xlib_surface`), as it does `VK_KHR_win32_surface` on Windows. Exclusive fullscreen
  takes the screen's mode nearest the settings, borderless covers the screen, and a framed
  window is sized in the screen's pixels. A minimised, hidden or covered window draws nothing
  until it is seen again. Keys come as USB usages (`scancode::usb`), the same physical keys as
  Windows' scan codes. The program's icon is `sb4-game.png` beside it, and the window's app id is
  `sb4-game`. SDL catches SIGINT and SIGTERM as a request to close.
- **Screens** (`crates/look/src/monitors.rs`): read through SDL, named as SDL names them (a
  second screen of the same name gets " (2)"), with the modes in pixels. The launcher starts
  SDL's video on its main thread before its own window, with SDL's signal handlers off.
- **Sound** (`crates/audio/src/sdl.rs`): 32-bit float at the device's own rate, stereo or the
  console's surround on four channels where the device has rear speakers (else folded into the
  front, as on Windows). Both Wii Remote speakers are mixed in. On the default device it follows
  the desktop's default, and opens the stream again where the new one has rear speakers and the
  last did not (or the other way). A named device that is missing, or will not take the sound,
  is played on the default until it comes back (or, as on Windows, for 30 s before it is tried
  again). SDL's sound is started again later where the desktop's sound server was not up yet.
  The launcher's own sound goes through SDL too (`sb4_sdl::Playback`), so its device list is the
  game's. On Windows it is cpal on WASAPI, as before.
- **Gamepads** (`crates/input/src/sdl.rs`): XInput is Windows', so on Linux every pad is read
  through SDL (motion, touchpad and vibration where the pad has them). The launcher reads pads
  through the same SDL reader (`launcher/src/pads.rs`, over `sb4_input::SdlPads`), so that building needs no libudev and no pkg-config. (Since 19 Dec Windows' launcher reads them that way too, beside XInput, and falls back to gilrs only without `SDL3.dll`; macOS' reads them through gilrs.)
- **Upscaler kits**: DLSS, ray reconstruction and frame generation through Streamline, FSR 3 and
  XeSS are Windows programs. `kit_program` gives none of them on Linux, so their rows are not
  shown, and a settings file from Windows that names one is drawn without it, with a note saying
  why. One exception is the FSR upscaler, which is offered everywhere and is the game's own passes
  (see *Own FSR* under "Upscalers"); its passes have been run on a Radeon 890M with RADV, first
  outside the game and then in it (see the eighteenth pass). The other is DLSS on x86-64 (PR 3, by a
  contributor, ported on the user's yes of 21 Dec): its kit there is DLSS's own Linux programs from
  NVIDIA's DLSS SDK 310.9.16 (`sb4_kits::DLSS_LINUX`, 108 MB, pinned by the SDK's git blobs, on
  the player's yes as on Windows), run through NGX, which comes with NVIDIA's Linux driver
  (`libnvidia-ngx.so.1`, loaded at run time; `crates/render/src/kits/dlss_ngx.rs`, which stands in
  for `dlss.rs` there with the same functions). NGX's core exports are called as the SDK's static
  library calls them (its `Init_ProjectID_Ext` takes the SDK's version before the common info,
  and its `Shutdown1` a count it writes), and its parameter maps through their C++ virtual table,
  in the order the header declares their `Set` and `Get`; the SDK's `CreateFeature` defaults for
  the preset hints are given by hand. Super resolution and Ray Reconstruction only: the SDK's
  programs fetched here have no frame generation (the game's is Streamline's, which has no Linux
  release), and Reflex stays the game's own. The NGX updater runs at NGX's start and, by NVIDIA's driver README, downloads only
  where `allow_ngx_updater` is set; the notice says so. The contributor ran it on an RTX 4080 SUPER
  (driver 620.85.02, CachyOS); nothing here has an NVIDIA card on Linux. Path tracing uses the
  port's own denoiser, or Ray Reconstruction. Reflex stays wherever the driver has
  `VK_NV_low_latency2` (NVIDIA's).
- **HDR**: Vulkan's HDR10 colour space where the surface offers it (KDE Plasma 6 on Wayland, or
  gamescope), with the brightness the settings and the calibration give. Linux does not say
  whether a screen can show HDR, so the settings say that and leave HDR to the surface.
- **VR**: the OpenXR runtime is found the Linux way, from `active_runtime.x86_64.json`, then
  `active_runtime.json`, under `$XDG_CONFIG_HOME/openxr/1` and then each of `$XDG_CONFIG_DIRS`
  (`/etc/xdg`). `XR_RUNTIME_JSON` still comes first. Time goes through
  `XR_KHR_convert_timespec_time`. The launcher's Recenter writes a file the game looks for
  (`$XDG_RUNTIME_DIR/sb4-recomp-vr-recenter`), where Windows uses a named event.
- **Crash reports** (`crates/hw/src/crash.rs`): SIGSEGV, SIGBUS, SIGILL and SIGFPE are reported
  with the faulting address and the thread's guest state. The handler then puts back the one
  before it (Rust's, which tells a stack overflow) and lets the fault happen again. A fault on
  another thread meanwhile waits for the first one's report, as on Windows. The same signal
  sent by another program (`kill`) is not a fault: it goes on, unreported, to the handler
  before. `abort()` is
  reported too. The log's last lines are read from the file the error output goes to
  (`/proc/self/fd/2`), as the launcher sets it up (`game.log`).
- **Guest memory** (`crates/runtime/src/mem.rs`): the guest's 1 GiB of address space is
  reserved as on Windows (`mmap` with no access, then the console's two memories made readable
  and writable). An access outside them faults and is reported, as on Windows, instead of
  reading zeros.
- **Other**: the storage lock (`nand/.in-use`) uses `flock` (`File::try_lock`). Local time and
  the save's clock come from the system's time zone (`localtime_r`). The performance overlay's
  numbers come from `/proc`: processor time, memory, and the GPU's busy time where the kernel
  driver counts its time (`drm-engine-*` in `fdinfo`: amdgpu, i915; not NVIDIA's driver, nor
  Intel's xe, which counts cycles). The launcher finds a running game through `/proc/<pid>/exe`
  (one moved aside or replaced by an update included). It cannot bring the game's window to the
  front: Wayland lets no program do that.
- **The builder kit**: `sb4.sh` builds `sb4` and runs it. `sb4 build` leaves out the kits and
  SDL3.dll. It writes each program's icon as a PNG beside it (`--write-icon` and
  `--write-game-icon` take a `.png`), says where the game's SDL 3 is, and puts
  `sb4-launcher.desktop` (in the app menu) and `sb4-game.desktop` (hidden: it names the game's
  window) in `$XDG_DATA_HOME/applications` unless given `--no-desktop`. Building needs no package of the system (see "Building with nothing from the system"); README.md lists what running needs.

**What was tried, and what was not.** This PC has no Linux with a graphics card. Everything was
built and tested under WSL 1 (Ubuntu 24.04), which has no display, no GPU and no SDL 3. The
launcher's gamepads (then gilrs) needed libudev's headers to build: libudev-dev was installed there with
the user's yes (a link to the system's `libudev.so.1` stood in until then). The first test
machine with a GPU is to be the user's Xbox Ally X20, over SSH. Done:

- The workspace checks with no warnings for Linux, and so do its tests (`cargo check --workspace
  --all-targets --target x86_64-unknown-linux-gnu`).
- The game's own workspace, the 96 recompiled crates and the app, checks for Linux.
- Every workspace test passes for Linux (973; 6 ignored), as on Windows (985; 7 ignored), with
  the shader crate's.
- `sb4 build --no-hd` runs from start to end, in a scratch copy of the checkout. It recompiles
  the code and builds the launcher and the game in release. It writes both icons as PNGs from
  the game's files, says SDL 3 is missing, and writes the two desktop entries (into a scratch
  data folder).
- The game built for Linux runs headless (`--headless --mute`, a fresh `nand` and settings of
  its own). It boots, the DSP and the sound start, and it makes about 1100 frames in 20 s.
- Every deliberate crash (`SB4_CRASH`: `panic`, `fault`, `overflow`, `guest-fault`) leaves a
  report naming the thread. The guest's read outside its memory is told as that, so the
  reserve works. A stack overflow's report is written on the signal stack, before Rust's own
  message. A SIGSEGV sent with `kill` goes on unreported. (WSL 1 does not give the page fault's
  error code, so there a write is reported as a read.)

Not tried: opening the window (X11 or Wayland), drawing, sound, keyboard, mouse and pads, the
launcher's window and its "Playing now", HDR, VR (no headset on Linux) and the HD texture pack
builder (its crates were not fetched for Linux). Those need a Linux machine with a GPU and SDL 3.
(Since then a contributor has seen the window, the title screen and the intro drawn on one
Radeon 660M, under KDE Plasma 6 on Wayland and inside gamescope: see "AMD cards" below. The
rest of the list is as it was.)
Known risks to look at there:

- With FIFO (VSync on) on Wayland, a compositor that stops a hidden window's frame callbacks
  without telling SDL (no `suspended` state) could hold the drawing thread at present until the
  window shows again.
- The launcher starts SDL's X11 connection before winit's. libX11 1.8 and newer make itself
  thread-safe on its own, but an older one may not.
- On X11 the launcher's first size is the screen's room divided by SDL's content scale (from
  `Xft.dpi`), which is meant to be the scale winit takes too. That match has not been seen on a
  scaled X11 desktop.
- The launcher's screen list is read again only while its settings are open, as on Windows.
- Two screens with the same name are told apart by SDL's order ("X", "X (2)"), which may not
  hold from one run to the next.
- A fault is reported on Rust's signal stack (about 8 KiB, less the kernel's frame). A stack
  overflow's report fitted under WSL 1, but a processor with AVX-512 has a larger frame.

**AMD cards on Mesa 26.3.0 and 26.3.1.** RADV in those two releases crashes (a null read in the
driver, inside `vkCmdDrawIndexed`) at the first draw whose pipeline takes the depth test's on and
off as dynamic state while its pixel shader writes depth: the Z-texture draws, about two seconds
after the window opens. Mesa 26.3.2 fixed it ("radv: segfault in radv_shader_part_cache_get when
depth test enable is dynamic and the FS writes depth"). On those two versions (driver ID
`MESA_RADV`, driver version 26.3.0 up to 26.3.2), `Gpu::static_depth_test` keeps the depth test
on in the pipelines that write depth, and a draw without a test there passes every fragment
(`ALWAYS`) and writes no depth, which comes to the same picture. It is only those pipelines: with
the test kept on in all of them, a Radeon 660M took 17 ms a frame on the title screen for 10.
Between a pipeline that keeps it and one that takes it as dynamic state, the dynamic depth state
is set again. `SB4_STATIC_DEPTH_TEST=1` or `0` forces it either way. Tried on a Radeon 660M
(Rembrandt), KDE Plasma 6 on Wayland and inside gamescope (X11): 26.3.1 crashed at the title in
seven runs out of seven and with it plays on; 26.3.2, on its usual path, is unchanged (8.1 ms a
frame on the GPU with the workaround forced, 9.9 without, within the noise between runs).

### Building with nothing from the system (Linux and macOS setup)

A Steam Deck player's log (SteamOS: Arch-based, read-only, no password set by default, no C
compiler, no system headers or C library development files, and pacman's work lost at each update)
showed setup's `pkexec pacman` refused, setup going on with no compiler, and cargo stopping with
"linker `cc` not found" and exit status 101. The setup therefore asks the system for nothing it
can get itself, and never starts a build that cannot link.

- **The C toolchain** (`tools/sb4/src/toolchain.rs`). What compiles C in the two lock files for
  Linux: `bzip2-sys` and `liblzma-sys` (the disc readers), `aws-lc-sys` (the TLS library under
  ureq, built by its `cc` builder, so no CMake) and nothing else needing a compiler: `libudev-sys`
  went with gilrs (above), `alsa-sys` is not built on Linux (the launcher's sound is SDL's),
  `wayland-sys`, `x11-dl` and `xkbcommon-dl` load their libraries with dlopen (their `pkg-config`
  build dependency is not run), and the HD pack builder's lock has no more than those. Whether the
  system's `cc` works is decided by compiling and linking a small program that includes the C
  library's headers (`system_cc_works`), not by looking for a file: SteamOS may have a `cc` that
  cannot link. Where it cannot, setup downloads Zig 0.15.2 from ziglang.org (checked against the
  SHA-256 in its `download/index.json`; 54 MB, about 0.4 GB unpacked) into `toolchain/` of the
  install folder, unpacks it with its own xz and tar readers (`archive.rs`: SteamOS may have
  neither program, and nothing in a hostile archive may leave the folder), and points cargo at it with
  a marked block in `<install>/.cargo/config.toml`: the linker, and `CC`, `CXX` and `AR` for the
  `cc` crate. Every cargo run under that folder uses it with nothing set by hand: the launcher
  and the game builds, the HD pack builder's, and the launcher's own updates. Each tool is a
  small script that runs `sb4 zig-wrap <zig> <tool> ...`, which does what `cargo-zigbuild` does
  (its `linker_args.rs`, read for rustc 1.99 to 1.100 and Zig 0.15.2; none of it was run on Linux):
  `-lgcc_s` becomes `-lunwind` (Zig has no libgcc_s), `--target`, `-target` and `-lgcc` are dropped,
  and the options Zig's linker driver would stop the link on as "unsupported linker arg" are left
  out (`-Wl,--no-undefined-version`, which rustc passes with every proc macro's version script,
  `-Wl,-znostart-stop-gc`, `-Wl,-O1`, `-Wl,-plugin-opt*`, the Cortex-A53 fixes; `-Wp,` but -MD,
  -MMD and -MT; `-Wl,--undefined=X` is `-Wl,-u,X`; a file given as `-Wl,<path>` is a plain input),
  CPU names are spelled as Zig does (`-march=x86-64-v3` is `x86_64_v3`; GCC's aarch64 `-march=armv8-a+crypto`
  is `-mcpu=generic+crypto`). What rustc 1.90 and later add for x86-64 (`-B<sysroot>/gcc-ld`,
  `-fuse-ld=lld`, the self-contained lld) is passed on as it is, as `cargo-zigbuild` does, and so are
  `-nodefaultlibs`, `-Wl,--as-needed`, `-Wl,-Bstatic`/`-Bdynamic`, `-Wl,-z,noexecstack`,
  `-Wl,--eh-frame-hdr`, `-Wl,--strip-debug`, `-pie` and `-static-pie` (all of them in a test, none run
  against Zig here). Zig is
  told `-target <arch>-linux-gnu.2.17` (so no header or library of the system's C library is
  looked for, which is the point: the target glibc is the oldest Rust's standard library runs
  on), `-fno-sanitize=undefined` (Zig turns it on at -O0, which the C of those crates is not
  written to pass) and, when linking, `-g` (without it Zig strips the program, and the
  backtraces name nothing). rustc's response file (`@.../linker-arguments`, for a long link line)
  is read as rustc writes it (a backslash before each space and backslash) and written as Zig
  reads it (a Windows command line's quoting), which matters for a folder with a space in its name.
  The copy of `sb4` that the scripts run is replaced when a different `sb4` runs setup or a build,
  so that an older copy's mending does not stay. The scripts quote the install folder as one shell word, so spaces,
  brackets and apostrophes in its path are what they are. `sb4.sh` does the same before `sb4` can
  be built, with a shell version of the scripts (the same options, without response files: the
  tools it builds link with short lines) and the same pin (a test keeps the two equal). The
  folder is tested first for allowing programs to run (an SD card is often mounted `noexec`, and
  the build runs programs it makes there): a clear error says to choose a folder on the internal
  drive. The cargo block puts each variable in its own `[env.NAME]` table, so that it can be added
  after a player's own `[env]`. What cannot be done with Zig's glibc 2.17: a call to a function
  newer than 2.17 does not link (`getentropy` 2.25, `memfd_create` and `copy_file_range` 2.27,
  `close_range` 2.34); aws-lc 0.48 asks for `getentropy` only when `linux/random.h` is missing
  (`HAVE_LINUX_RANDOM_H`, which Zig's Linux headers satisfy) and uses `syscall(__NR_getrandom)`
  and its own `getauxval` fall-back, and Rust's standard library takes the newer ones weakly.
  On NixOS (no `/lib64/ld-linux-x86-64.so.2`) a program made here does not start, and setup says so
  in words (nix-ld).
- **Why Zig, and not the others** (judged from the makers' pages; none was downloaded). A Bootlin
  toolchain is a plain gcc that rustc drives as it drives `cc`, with no wrapper and a sysroot of
  its own, but it is built for one glibc (and one architecture) per archive, so the programs it
  links need that glibc or newer on the player's system, which a pinned old one does not
  guarantee for SteamOS and a new one does not for Ubuntu 24.04; and nothing in it replaces a C
  library's headers for the build's own use unless it is the sysroot. conda-forge's compilers need conda or
  its package format (`.conda`, a zip of zstd-compressed tars) and a resolve of dependencies, each
  package its own download and hash. Zig is one archive and one pin from ziglang.org's own
  index, carries clang, lld, the headers and linking stubs of every glibc version (so one file
  builds for glibc 2.17 and runs on any newer), is the same program on both processors, and
  `cargo-zigbuild` has shown which of rustc's arguments it does not take. The cost is about 400 MB
  and the wrapper above.
- **SDL 3** (`libs.rs`). SDL's releases have no Linux binary, and building it from source needs
  CMake, and X11 and Wayland headers that SteamOS lacks. Where the system's `libSDL3.so.0` does
  not load or is older than 3.2, Debian 13's `libsdl3-0` (3.2.10, from deb.debian.org; its SHA-256
  from packages.debian.org) is fetched, its library taken out of the `.deb` with the same
  archive readers, and put beside the launcher and the game, where `sb4_sdl` and the game look
  first. If Debian replaces that file the pin needs a new one; the error says SDL could not be
  fetched and the build goes on.
- **Packages.** The system's own packages are used only for what cannot be got otherwise: the Vulkan
  loader (and an SDL package where one exists, tried before the download), each as its own
  command, with root, `sudo` at a terminal (or without a password) or `pkexec`'s desktop window,
  never on SteamOS or an image-based system (`linux.rs`: `plan` is a function of what was found, tested with
  a Steam Deck, an Ubuntu 24.04 and an Arch without `base-devel`). A refused password or a
  failed install is said, and the build goes on.
- **Rust.** `rustup-init` as before, with `RUSTUP_INIT_SKIP_PATH_CHECK` so that a Rust from the
  system's packages does not stop it, and rustup's folder (`~/.cargo/bin`) is put first on the
  builds' PATH and used by the launcher's updates, so that a too old system Rust is passed over
  with no password and nothing removed.
- **macOS.** `xcode-select --install` is started and waited for (every 5 seconds, 90 minutes at
  most, with a word each two minutes on what to press), then setup goes on. MoltenVK comes from
  Khronos' `MoltenVK-macos.tar` and SDL 3 from SDL's `.dmg` (mounted with `hdiutil attach`,
  copied from, detached), each checked against the SHA-256 GitHub lists, into `sdl/`; Homebrew's
  are used where installed. The game loads `libMoltenVK.dylib` itself where there is no Vulkan
  loader (`ash::Entry::load_from` on it: MoltenVK exports all of Vulkan), so no loader is needed;
  with one, the old direct-driver path is unchanged.
- **Errors.** A failed build says what went wrong, in the window and the log: the compiler's
  `error` lines (`compiler_cause`) after the cargo exit status, with what to do about the usual
  causes (`explain_failure`: no compiler, a full or read-only drive, a drive that does not allow
  programs, no network). A Windows setup program started under Wine or Proton says at once that
  the Linux one is needed, and where it is.

None of this has been run on a Linux or a Mac: this PC has none. The logic that can be run
without one is in plain functions with tests that run on Windows (`archive`, `toolchain`,
`libs`, `linux`, `launcher/src/pads.rs`), and the Linux and macOS code is type-checked for
`x86_64-unknown-linux-gnu` and `aarch64-apple-darwin` (C compiled by a stand-in, since there is
no cross compiler). The steps to try it on a fresh Ubuntu 24.04, an Arch with no `base-devel` and
a SteamOS-like system are in the lead's notes for this work.

### Steam

`sb4 steam` (`tools/sb4/src/steam.rs`), and the setup program where Steam is found, add the
launcher to Steam as a non-Steam game, so that Big Picture and the Steam Deck's Game Mode start
it. It writes an entry in every Steam user's `config/shortcuts.vdf`, the binary file Steam's own
"Add a Non-Steam Game" writes, in every Steam folder found. Not the Flatpak Steam's: its
sandbox cannot see or start a launcher in the home folder, so it would list a game that does not
start. An entry for the same program is updated instead of doubled, keeping what the
player set on it (launch options, collections); other entries are kept as they are, the file
before the first run is kept as `shortcuts.vdf.bak`, and a file that is not as Steam writes it (cut short,
text that is not UTF-8) is left alone. Steam keeps the list in memory while it runs and writes
it over the file, so nothing is written while Steam runs: the player is asked to close it
first (on Windows its registry's process id, checked alive; on Linux its `steam.pid`). In the
setup program that is a note at the end, and running the setup again adds it (its question says
Steam has to be closed by then); `sb4 steam` in a checkout. On Linux the icon is the PNG
beside the launcher, as Steam takes no icon from a Linux program; on Windows, the launcher
itself. Not on macOS, where the launcher is an app. The format and its rules are ported from
mkw-recomp's `tools/prepare/steam.py` (MIT).

Tried on CachyOS with a stand-in Steam folder: the file it writes reads back with ValvePython's
`vdf`, the app id is Steam's (CRC-32 of the quoted program and the name, top bit set), and a
file made with `vdf` keeps its other entry and tags while ours is replaced; with a pid file of
a live process it writes nothing and says to close Steam; the installed Steam reached through
`~/.steam/steam` gets the entry once. Not tried with a real Steam client.

## macOS

The macOS port (Apple Silicon) came in on its own branch, `macos-port`, whose commit says what
it does. The game draws with Vulkan through MoltenVK (the loader found where Homebrew and the
Vulkan SDK put it, or `SB4_VULKAN_LIB`), in a winit window with a Metal layer. The launcher draws
with Metal through wgpu, which has no Vulkan there: the one place the port is not Vulkan only.
Sound goes through CoreAudio (cpal), gamepads through SDL 3 (`libSDL3.dylib`) or gilrs, and the
HD pack builder through wgpu onto Metal (WGSL kernels, translated by naga: Burn's own Metal device
compiles its kernels to MSL itself, and on a contributor's M4 with macOS 15.8 Metal refused the
first of them, a copy kernel, whatever the precision or fusion: issue 21. In that report the
autotune at its default level also never finished, where `CUBECL_AUTOTUNE_LEVEL=full` went on;
the builder cannot set it itself, as it has no `unsafe`. Not yet run on a Mac). Left out: path tracing (MoltenVK has no ray tracing), the
upscaler kits and frame generation, Reflex and VR.

**The macOS release work** (merged from `macos-release`): `sb4 build` ends by making
`target/release/FaceShip.app` (`tools/sb4/src/bundle.rs`, also `sb4 app`), with the Vulkan
loader, MoltenVK and SDL copied in, signed ad hoc; HDR through EDR (extended linear sRGB, the
headroom from AppKit); a Low latency mode in Reflex's place (two drawables, each frame started
as the one before is shown); fullscreen that switches the display to the chosen mode, given back
whenever the game is not in front; and the overlay's GPU load from the system's whole-GPU figure.
These were checked with the examples (`display_modes`, `hdr_probe`) and the tests, not yet with
the full game on a Mac.

**The window's loop.** The system's own event loop runs for as long as the game does, and frames
are drawn from inside it (`Handler::about_to_wait` in `crates/render/src/window/mac.rs`), which
says when to wake next. It was left and entered again with winit's `pump_app_events`, up to three
times a frame: on an M6 Mac mini with macOS 27.3 and a 50 Hz main screen, a call that waits for
nothing took 19.7 ms (the median), and the title screen ran at 37 frames a second. It runs at 60
now, as does the game up to the start of the first level.

**What was tried.** By that commit, the game, the launcher and the tools were built and run on
an Apple Silicon Mac with a stand-in for the generated code only, there being no disc on that
Mac; `crates/render/examples` (`gpu_probe`, `window_smoke`), `crates/audio/examples/sound_probe`
and `crates/input/examples/pads_probe` check the Vulkan device, the window, the sound and SDL
without the game's files. Since then the full game was run through most galaxies on an M5 Pro, and as
far as said above on the M6. The HD pack builder and the launcher's update have not been run on a Mac.

## Android

Begun by Brian Jr as a fork (FaceShip-Android, for the AYN Thor and handhelds like it) and taken in
on 21 December 2026, at the user's wish to have it here and carry it on. `android/README.md` says how
to build and use it. It is built here (the SDK, the NDK and Gradle were downloaded with the user's
yes on 21 December 2026), but **nothing of it has been run on a device**: there is none here, and the
app is for ARM only, which the emulator on this PC does not run. So what is said below of behaviour on
a device is the fork's, or SDL's own source read. The Rust code shared with the other systems is
compiled and tested on Windows and Linux, the launcher's phone screens and its SDL window with it.

- **The game as a library** (`game/android`, package `sb4-game-android`). Android starts a program
  by loading `libmain.so` and calling `SDL_main`, so the same `game/app/src/main.rs` is built a
  second time as a `cdylib`, in a package of its own: a `[lib]` in `game/app` (the fork's way) made
  every plain build of the game on every system link it twice. Its dependencies must equal
  `game/app`'s and its version the workspace's; a test in `tools/sb4` holds them.
  `game/commit.rs` tells both build scripts the commit. Linked with 16 KB pages, as newer
  devices want.
- **The start** (`game/app/src/android.rs`). The app's activity passes the arguments, the app's
  folder (`--android-home`: settings, saves, log) and the environment (`--android-env KEY=VALUE`; the
  device's language as `LANG` among them, for the game's automatic language). The library exports
  `faceship_contract_v2`: the app loads only a library with its own number. Raise it on both sides
  (`android.rs`, the app's `GameLibrary.kt`) when the arguments, the environment or the SDL version
  change in a way an old library would not bear. (1 was the fork's, whose game has no touch controls:
  a zip made for its app is refused, with the word to make it again.)
- **`sb4 android`** (`tools/sb4/src/android.rs`) makes the zip the app imports, on every system: it
  finds the NDK (`ANDROID_NDK_HOME`, else the newest in the SDK; 28 or newer), recompiles the game
  (of the version the copy plays, unless a folder is named), builds the
  library with the NDK's clang (no `cargo-ndk`), reads the contract from the names it exports, and
  packs it with `extracted/` and, with `--hd`, `hd/pack`, uncompressed, under another name until it is
  whole. The zip holds the game, so a folder inside the checkout is refused, through links too.
  A release's setup program does it for the copy it finds as setup does (`suggested_folder`); where
  that copy is of another version than the program, the copy's own `sb4` is built and run instead, since
  the recompiler and the crates change together.
- **Leaving the game and coming back** (`window/sdl.rs`, `leave_the_screen`). SDL tells the program
  once that it goes to the background and then blocks its window thread until it is back; Android
  destroys the window meanwhile and may end the program with no more said. So at that word a save in
  progress is finished (its frames still drawn), the settings and the compiled pipelines are
  written, and the game and its sound hold still, whatever the background setting says. The Vulkan
  surface is made again from the window SDL has on the way back (`Renderer::set_window`): the
  fork's was made from the old, freed one. While there is no window, none is asked for.
- **What differs in the game**: no window mode, monitor or window size in the menu; Restart Game ends
  the process with the same exit code as on the other systems (64), and the launcher, back on the
  screen, starts it again; the Back button and gesture open and close the menu
  (`SDL_ANDROID_TRAP_BACK_BUTTON`; they closed the game); exact sleeps, the memory and processor figures and the threads' priorities as on Linux;
  HD textures take at most a quarter of the memory that is free at the start (a phone's
  graphics memory is all of its memory).
- **Drivers.** The app can load a Vulkan driver of the player's choice through libadrenotools
  (`Gpu`'s `android_driver`): Qualcomm's own hangs on the game's shaders on the devices tried, and
  Mesa's Turnip does not. One that does not load gives way to the system's; one that loads and has no
  device for the card still ends the start, and says so. The launcher (`launcher/src/app_driver.rs`)
  tells the player of it before Play on an Adreno 7xx with no driver of their own, until they choose
  Graphics Driver or Play Anyway (Cancel asks again at the next Play); names Graphics Driver first
  when the device's own driver loses an Adreno (the game's log says the device was lost); and sets the
  player's driver aside for the device's own when it was loaded and the game crashed, or lost the
  device, before `[start] first picture handed to the screen`, saying so (not when Android closed it,
  for memory say, and not from a log older than the run). Seen on an AYN Thor (Adreno 740, Android 13): Qualcomm's driver lost the device
  at the first frames, Turnip 26.3.2 ran the title screen and the opening. A panel mounted turned keeps the picture
  unturned (`turned_by_compositor`): the compositor turns it.
- **The app is the launcher** (the user's decision of 21 December 2026: the app's screens come from
  the game's own files, as the launcher's do). The fork had screens of its own in Jetpack Compose,
  with a font and symbols of its own; they are gone (they are in the history, at `3f0fd69`). Instead
  `android/front` builds `launcher/` as a library that SDL starts (`SDL_main`), in `HomeActivity`, an
  SDL activity as the game's is. `launcher/src/sdl_window.rs` is the launcher's window there: egui's
  frames through wgpu on a surface that comes and goes with the activity, SDL's fingers, keys and
  text as egui's events. It is made full screen, as the game's is: SDL lays any other window out
  below the status bar, whose place stayed black once the bar was hidden (seen on an AYN Thor). The
  feature `sdl-window` builds the same window on a computer
  (`cargo run --release -p sb4-launcher --features sdl-window -- --phone`), which is how it was tried.
- **What only Android can do** goes over one call (`launcher/src/host.rs`, trait `Calls`; the other
  end is `host/LauncherHost.kt`): file pickers, sharing a report, the import of a bundle, whether the
  game's program is usable, starting the game and how it ended, the licences. Everything in it is
  text, and the launcher's side is tested against a stand-in. The game runs in a process of its own
  (`:game`), as before: it ends with its activity and the launcher asks Android how
  (`ApplicationExitInfo`).
- **The phone's layout** (`sb4_look::ui::phone`, `compact`): on a small screen a page takes the whole
  of it in place of the menu, with an arrow back; rows are as tall as a finger; what is dragged
  scrolls, on past where it was let go; holding a finger on something is the right click; no hover,
  no pointer and no button hints while fingers are used; clear of the camera and the rounded corners. Left out on a
  phone: windows and monitors, VR, updates, folders Android has no way to choose, and the
  Steam Controller's and Wii Remote's rows.
- **The game's settings menu** has the same layout (`Room` in `crates/render/src/settings_menu.rs`):
  the page is as many points tall as the phone's screen is, by Android's own scale.
- **The touch controls** (`crates/input/src/touch.rs`, `crates/render/src/touch_controls.rs`,
  `crates/render/src/window/touch.rs`). `Touch` is told of each finger and says what they hold; the
  input host joins that with the other devices, so they work with a keyboard or a gamepad beside
  them. A press is heard once however short. They are drawn through the settings menu's painter, on
  the whole window and not only the picture, with the game's own pictures of the buttons in rings of
  ours (the user allowed the rings: the game has no art for a touch screen). In a menu of the game's only what
  it takes is there. A tap on the picture is a press only once it is lifted, and in a menu only after the pointer has
  been there for a few of the game's reads, as a menu lights up what is pointed at before it takes a
  press. A gamepad hides them, from the start where one is connected (they were over the title screen until
  its first press, and the prompts were the remote's: seen on an AYN Thor), and a finger brings them
  back once the gamepad has been left alone for a moment.
  To try them on a computer: `SB4_PHONE=390` (a screen that many points tall) and
  `SB4_TOUCH=<from>-<to>:<where>,...`, for example `24-27:stick@0/1,25-25.3:a,30-30.1:picture@0.5/0.5`.
  Played so on 21 December 2026: the title screen, choosing a file and a level's start, with a run, a jump, a spin and a
  long jump.
- **Mended while it was taken in**: an import whose last step failed is finished at the next start
  and no longer leaves the new program with the old files, or in the worst case none; a second home
  screen no longer clears an import under way; a mod update cut off half way does not hide the mod; the
  development options that let any app on the device pass the game arguments, and so a library to
  load, are only in a build asked for by name; Gradle and Mesa are pinned by hash; the scripts find the SDK on
  Linux and Windows too, not only on a Mac.
- **`--no-mods`** (every system) starts the game with no mod applied.
- **Not carried over from the fork's app**: a start without mods offered after a crash, the mods' order by dragging,
  GameBanana's categories and filters, and the panel on a second screen while playing. The launcher has
  none of these on any system.
- **Still open**: everything on a device, first of all; the phone's vibration for the remote's; the
  device's own motion sensors, which SDL can add to a gamepad; telling Android the refresh rate wanted
  (`ANativeWindow_setFrameRate`); drawing passes that spare a tile-based card its loads and stores;
  the system's driver tried after one that has no device; the game's zip made from the launcher, with
  the NDK fetched for the player.
- **In the releases** from 1.1.4 on (the user's wish: "posted officially as a real build"): the app,
  built with `-Pfaceship.shared=true` and holding nothing of the game, beside the setup programs of the
  same version. Never a release of its own marked Latest, which the desktop's updater follows and
  would find no setup program in. Its ID is `io.github.tangerineturtle1.faceship` (the user's choice; the code
  keeps Brian Jr's `jr.brian.faceship`), so his app stays another app. It is signed with FaceShip's own
  key, which is on the user's computer alone, outside the checkout: Android takes only an app
  signed with it for an update, and without that a player has to uninstall, saves and all. The
  version is the workspace's (`build.gradle.kts` reads it). Its icon is the setup program's star,
  since the ship's is the game's.

## Phase 4: what exists (runtime core)

`crates/hw` is the console behind the recompiled code. Run it with
`game/target/release/sb4-game [--timeout <s>] [-v]` from `game/`.

- **Guest threads** (`sched.rs`): each guest thread runs on its own host thread and a baton lets
  one run at a time; each waits on a condition variable of its own, so a switch wakes only the
  thread that is to run. The OS's save-context, load-context and init-context routines are hooked
  (`game/sb4.cfg`); a suspended thread resumes by re-entering the scheduler function at the
  instruction after its save call. The game currently runs 13 guest threads.
- **Interrupts** (`irq.rs`, `sched.rs`): delivered at poll points (loop back-edges, interrupt
  re-enable) as nested calls to the guest's own dispatcher; the scheduler's idle spin blocks the
  host thread instead of burning a core.
- **Timers** (`timers.rs`): video field at 59.94 Hz, the decrementer (OS alarms), audio DMA.
- **Hardware registers** (`bus.rs`, `exi.rs`, `dsp.rs`, and `crates/gx`): processor interface, video
  interface, expansion interface with the clock and settings block, serial interface (no pads),
  audio interface, DSP mailboxes with boot ROM and program upload, the audio DMA (see phase 6),
  the graphics command pipe with
  full command framing (vertex sizes from the descriptors), pixel-engine finish/token interrupts.
- **System software** (`ipc.rs`, `ios/`): the IPC request/acknowledge/reply handshake, with
  services for internal storage (host folder `game/nand`, default system configuration generated
  on first run; one game at a time, which holds `.in-use` in it open; quitting waits until a save
  being written is whole, `finish_saving`), title services, the disc drive (reads served from `extracted/`), the state
  manager, idle network services, and a Bluetooth adapter that answers setup and reports no
  remotes (the controller is injected above it, see phase 6).
- **The clock**: the CPU's time base is the date to a game (ticks since 2000-01-01), and the
  console's menu sets it before it starts one. It starts at the player's own local time
  (`set_clock`), so a save has the date and time it was made, on the game's file select and in
  the launcher. It then runs with the guest clock: the time the settings menu holds the game is
  missing from it, and fast-forwarding moves it on faster, so after those a save's time is that
  much off (the date and time of the next start are right again).
- **Boot state** (`boot.rs`): the low-memory globals IOS 56 leaves for the game, including its
  MEM2 layout (arena to 0x935E0000, IPC buffer up to 0x93600000). The game sizes its largest
  resident heap from the free MEM2, so a smaller arena makes it run out of memory as soon as it
  loads its resident objects during boot.
- **Diagnostics** (`diag.rs`): guest call stacks, a listing of every guest thread and what it
  waits on, the game's own debug prints (`[game] …`), and on Windows a crash report: a host
  access violation inside guest memory prints the guest physical address and the faulting guest
  thread's registers and call stack before the process ends.
- **Crash reports that are kept** (`crash.rs`). A failure leaves a file,
  `crashes\crash-YYYYMMDD-HHMMSS.txt` beside the settings file (the newest ten are kept): when,
  the program's version (the package's, and the commit it was built from, with `+` if files
  were changed since: `game/app/build.rs`, and the game it is built from, as `SB4W01 (Asia)`: the
  guest state's addresses are that version's own), the program and its options, what happened, the
  guest state (the failing thread's registers and guest call stack when it was running the
  game's code, and every guest thread), the settings the game started with, and the last 200
  lines of the log. Things that went wrong earlier in the run without ending it (a save that
  could not be written because the disk is full) are listed under "Noted during the run". A
  report is meant to be passed on, so the player's home folder (`C:\Users\<name>`) is written
  `%USERPROFILE%` everywhere in it: the program's place and options, the settings (also with
  TOML's doubled backslashes, forward slashes or other capitals), the log, and in its short
  8.3 form too (`C:\Users\ALSMIT~1`, which the temporary folder's path can have). Only where
  the name ends: `C:\Users\Al` leaves `C:\Users\Alex`, `Al.Smith`, `Al-Smith` alone. Checked with a crash run from a folder
  inside the home folder: no part of the home path was left in the report. What counts as a
  failure: a panic (the panic hook; the game's own fatal
  errors arrive as panics too) and any exception no handler takes (Windows' top-level filter:
  an access violation, told as a guest access when the address is in the guest's reserved
  space, a stack overflow, an illegal instruction and so on). The report is put together on
  a thread that waits for it from the start, since a thread out of stack cannot do it; the
  failing thread only hands over what happened and waits (up to five seconds; the report is
  written without a lock held, so a stalled write cannot hold the failing thread longer, and a
  second thread that fails meanwhile waits for the first report rather than ending the program
  under it). The log's last
  lines are read back from where the log goes: the file it is sent to (the launcher's
  `game.log`, a shell's redirect) or the console's own screen buffer, so nothing stands between
  the program and its log while it runs; a log piped to another program is not read. It is
  written whether or not the launcher started the game. The launcher's "The game stopped"
  message names the report the game just left (the newest in `crashes` written since it
  started the game) above the log's path. Only the first failure of a run is reported. Errors
  the game ends itself over with a message and exit code 1 leave a report too, from as soon as
  the settings are read: the game's files not found, the console that cannot be set up, sound
  or a window that cannot be had, and the renderer giving up while it runs (through
  `sb4_render::on_failure`); the guest threads are in it once the guest's memory exists. A
  panic is reported from then on too, before the machine's own hook (which adds the guest's
  state) takes over. So does the C runtime's `abort()`, which code that is not ours may call
  (a driver). Not
  covered: Rust's own abort (a panic while panicking, memory that cannot be had), which on
  Windows is a fast fail that no handler in the program sees, and anything before the
  settings are read (options that make no sense, a settings file that cannot be read: both
  say so on their own).
  Development aid: `SB4_CRASH=<panic|fault|overflow|guest-panic|guest-fault>@<seconds>` fails
  on purpose that long after the start; all five leave a report (checked from a log file and
  from a console).

## Phase 5: what exists (graphics)

Run `game/target/release/sb4-game` from `game/`: a window opens and, after about a second of
black while the game loads, shows the title screen at 60 frames per second, the same rate as a
headless run. The Khronos validation layer reports no
errors.

- **Command stream** (`crates/gx/src/stream.rs`): framing for every command, BP write masks,
  indexed transform loads, display lists, palette (TLUT) loads into texture memory, TEV colour
  and konstant registers. Register state goes to the renderer as raw word blocks (matrices,
  normal matrices, post matrices, lights, transform registers, BP registers), appended to the
  frame only when they change. Consecutive draws with identical state are merged. Display lists
  the game builds at run time are stored, not drawn: while the command processor is unlinked
  from the CPU FIFO (`GXBeginDisplayList`), writes to the pipe go to memory at the FIFO write
  pointer. The pointer wraps from the end of the FIFO to its base and raises the wrap flag
  (bit 29 of the write-pointer register), so `GXEndDisplayList` reports a list that overflowed
  its buffer, as on the console. On an unknown command byte the stream reports the last
  commands and pipe bytes.
- **Vertices** (`vertex.rs`): every attribute type, direct or indexed, fixed-point scaling,
  normal/binormal/tangent with one or three indices, matrix indices resolved per vertex; quads,
  strips and fans become triangle lists, and so do lines and points (see below).
- **Lines and points**: the hardware draws a line as a rectangle as wide as the line width
  register says and a point as a square of the point size, both in sixths of a pixel (register
  0x22), so they are not lines and points to Vulkan. The command stream makes each line segment
  (of a list or a strip) and each point two triangles whose vertices all sit on the line or the
  point and say which corner they are (`vertex::primitive`; a spare byte of the vertex), and the
  vertex shader moves the corners apart on screen (`vs_line`, `vs_point` in `uber.wgsl`). A
  line's ends are cut square to the screen, not to the line: a segment that runs more across
  than down (in console pixels) is widened up and down, any other left and right, half its
  width each way. To tell, the shader reads the segment's other end, which follows each corner
  in the buffer: a line's pipeline binds the vertex buffer a second time, one vertex on. The
  texture offset (a sixteenth, eighth, quarter, half or all of a texture, for the coordinates
  whose scale register asks for it) is added to s on a line's right or lower side and to s and
  t at a point's right and bottom, so a texture lies across them. A console pixel's width goes
  by the 16:9 picture, so lines are as wide on screen in an ultrawide picture as in a 16:9 one.
  Lines and points are never culled. All of this is as Dolphin has it from hardware tests; which
  side of a line takes the texture offset is as its hardware backends have it (its software
  renderer goes by the line's direction), and no test settles it. In the game: Mario's spin
  draws its ring as two line strips, 6 and 3 pixels wide, on every spin (before, the ring was
  disjoint Vulkan line segments). The particle library can draw points and lines with a full
  texture offset; one effect in the game's files is such a point (`SearchBeamerAttackSign00`),
  and it has not been seen drawn.
- **Kept geometry** (`geometry.rs`): most draws come from display lists over arrays that never
  change, so a run of consecutive draw commands in a list (nothing but no-ops between them) is
  decoded once, sent to the renderer as an upload into device-local buffers, and drawn from
  there in later frames by one draw per run. A run is found by the address it starts at and the
  registers it reads (descriptors, formats, matrix indices, base and stride of the arrays it
  indexes); it stays valid while its own bytes and the parts of the arrays it read are
  unchanged. Memory is watched in 256-byte chunks: the first and the last of what a run read are
  hashed at each display list call (the game's code runs between calls and may write), those in
  between once after each point where the console would see rewritten arrays (a new picture, a
  draw-done, a token, the command that empties the vertex cache). A run is kept the first time it
  is seen, as the memory a level has just loaded is written once and then stays as it is
  (decoding Starship Mario's models again in each of ten frames, as waiting for them to settle
  did, made the game miss ten frames as it appeared). Memory that changes again soon after it
  changed (skinned vertices, lists built every frame) is not kept again until it has gone 10
  frames unchanged: those runs are decoded into the frame each time. Kept runs unused for 600
  frames are dropped, and 24 MiB a frame are added at most. `SB4_CHECK_GEOMETRY=1` decodes every kept run again on
  each use and reports differences, `SB4_NO_GEOMETRY_CACHE=1` turns the cache off, and
  `SB4_GX_TIMING=1` prints the time the command stream and the renderer's recording take, and
  each second the frames shown, their 1% low and the slowest.
  Frames hand their buffers back when dropped (`FramePool`), so building one does not allocate.
- **Textures** (`texture.rs`): all formats including CMPR and the three palette formats,
  mipmaps, decoded to RGBA8 once and re-decoded only when their bytes change (hash checked
  once per frame); unused textures are released after 600 frames. CMPR's in-between colours are
  mixed in eighths (5:3), and the see-through colour of its three-colour blocks keeps the colour
  half way between its two, as on the console: black there showed as black lines along the
  edges of leaves and grass once filtered.
- **Painted mip levels**: many of the game's textures have mip levels that are not smaller
  copies of the largest but are painted to change with distance: clouds that thin out into haze,
  cracks and grass blades that fade out over another layer. A higher resolution and anisotropic
  filtering both pick larger levels than the console does, which put the near painting in the
  distance (streaks across the skies). They are known by the average colour or alpha of a level
  being more than 12 from the largest level's (`PaintedMips`; shrinking keeps the average).
  Where the colour is painted, the level is the one a console pixel would get; where only the
  alpha is, the colour keeps its detail and the alpha alone comes from that level. The console
  works a level out its own way (`console_lod` in `uber.wgsl`): by the steps across and down the
  picture added up, along each axis of the texture, and a logarithm that goes in straight lines
  between powers of two. A GPU's formula gave another shade of haze in the skies by the angle they
  were seen at, up to half a level off. Measured with a recorded frame in which every level of a
  sky was painted its own shade: Dolphin's software renderer and the port agree to 0.01 of a level.
  The HD texture pack gives such textures a copy of each painted level (recipe 8, see *HD
  texture pack*), sampled at the console's levels in the same way.
- **Renderer** (`crates/render`): Vulkan 1.3 with dynamic rendering and push descriptors. The
  embedded framebuffer is a colour + depth render target scaled across and down to the
  picture's shape and size on screen (see Ultrawide); display copies are letterboxed in the
  window at the chosen aspect; clears from framebuffer copies; viewport, scissor (with
  offset), cull mode, depth test/write/compare, blend factors including dual-source for the
  constant-alpha path, logic ops, colour/alpha write masks.
- **Uber shaders** (`crates/render/shaders/uber.wgsl`): position/normal transform, perspective
  and orthographic projection, GX depth range, both lighting channels with all eight lights
  (diffuse, specular and spot attenuation), all texture coordinate generation modes with
  post-transform matrices, up to 16 TEV stages with swap tables, konstant selection, every
  colour/alpha input, bias/scale/clamp and the compare modes, and the alpha test. A light's
  attenuation term with a factor of zero is left out rather than multiplied: the game leaves
  garbage in the directions of lights that do not use them, and infinity times zero made those
  enemies and trees go dark now and then.
- **Emboss** (texture coordinates of kind `GX_TG_BUMP0` to `7`): an earlier coordinate, as its
  own generation left it, moved along the direction from the vertex to a light as the surface
  sees it: s by that direction's share along the binormal and t by its share along the tangent,
  both through the normal matrix and not made unit length, so their length sets how far the
  texture moves. Drawn over the unmoved texture and subtracted, that shades a relief. The light
  is one of the eight, by the coordinate's own field, which a specialised pipeline has among its
  words. As Dolphin has it. Nothing in the game uses it: none of the 1,520 models in its files
  has such a coordinate, and the game's code only ever asks for plain ones; it is checked on
  the test card (below).
- **Cut-outs** (leaves, grass, fences: an alpha test on an opaque draw): with MSAA the alpha
  test decides how many of a pixel's samples are covered, by how far the alpha is from the
  threshold over the pixel's width, instead of all or none (`fs_cutout`). Magnified textures are
  read for the test through a cubic B-spline, so the outline is a smooth curve rather than the
  texture's own steps. `tools/shaders` makes the sample mask an array in the compiled shader,
  as Vulkan requires: naga writes a single number, which crashed AMD's driver.
- **Pipelines made for one material** (`specialize.rs`): the uber shader reads what a draw does
  from the raw registers, which costs a loop and a switch at every step. The registers that decide
  the shape of the work (stages, their inputs and operations, lights, coordinate generators, the
  alpha test's comparisons, fog's kind) are also Vulkan specialisation constants; what is only a
  value is not, so one pipeline serves every draw of a material. A draw asks for its material's
  pipeline and uses the generic one until it is ready; threads of a lower priority (half the
  processors, 3 to 8) make them, three at once and those most wanted first, into a pipeline cache
  they share, apart from the drawing thread's so that it never waits for theirs. The generic ones for the kinds of
  draw the game makes (`renderer.rs`, `KINDS`) are made first of all and on every thread, as a draw has to
  wait for its own; one that no thread has begun yet is made by the drawing thread itself. A kind that is not in `KINDS`
  is made there when its first draw shows (0.3 to 1.2 s with the driver's own cache cold: seen on 17 December in Starship
  Mario's arrival, blend `0x289`, and in Rightside Down, constant-alpha `0x819`, both added since; on 18 December six more, from the
  31 galaxies from Kachikochi Lava on, the eight world maps and scenarios 2 and 3 of five big galaxies, 0.3 to 0.4 s each, `0x1a9`, `0x589`,
  `0x109`, and the constant-alpha `0x111`, `0x179` and `0x639`); with `--frame-log` the
  log prints each as `[render] pipeline made on the drawing thread` with its key, which is what to add. All are kept in
  `pipelines.bin` beside the settings file, for this device, driver and shader only, written as the
  game ends. Should the drawing thread still stand still for longer than 0.4 s, `watch.rs` writes down
  in the log what it was doing, and whether the whole program stood still with it. **The first start with the driver's
  cache cold (18 December, Radeon RX 7900 XT, a new program name and no `pipelines.bin`; the owner's case after a driver
  update, and every player's after an update of ours)** stood still for 6.0 s in the first 20 s (1.0 to 1.3 s a pipeline,
  seven of them one after the other on the drawing thread, as the pool began its 150 in the order of `KINDS`) and for
  1.3 s at the first traced picture. Now the pool is told what the first pictures ask for (`FIRST` in `renderer.rs`, in
  the order they ask; a pipeline's place is `ahead_rank`): they are made first, side by side, and the drawing thread waits
  for them (the log says which, with `--frame-log`: `[render] waited N ms for the pipeline`). The 1.3 s was the driver
  making its own programs that build acceleration structures as the first build is recorded (0.8 s the bottom level,
  0.45 s the top's): `trace.rs` `warm_up` has it build one of each kind on a thread of its own, in a command buffer that is
  never submitted, as the tracer is made. The tracer's pipelines now go into the pool's pipeline cache too (they were made
  with none). Cold start, three runs each: stood still 5.2 to 6.0 s before, 1.7 s after; the first picture at 2.1 to 2.5 s
  before and 1.6 s after; no stand-still at the first traced picture (1.25 to 1.39 s before, under 40 ms after). What is
  left is the first pipelines' own compile time (about 1 s with eight of them side by side and the upscaler's own) and the
  few kinds not in `FIRST`. WGSL has no
  such constants in naga's SPIR-V writer, so `tools/shaders` makes them out of marked private
  variables, and marks the arithmetic `NoContraction`, so that folding cannot change rounding:
  pictures are the same bit for bit either way. `SB4_PIPELINES=generic` leaves them out, and
  `SB4_PIPELINES=wait` waits for each (for frame dumps). At 3440×1440 with 4× MSAA on an RX 7900 XT
  the heaviest places found went from about 75 to 360 frames a second (Haunty Halls) and from 130
  to 700 (Space Storm).
- **Framebuffer offset** (register 0x59): taken from the viewport and the scissor, and it wraps
  around at 2048 (`wrapped_offset`). For the soft focus of its cut scenes the game draws a small
  copy of the picture at line 464, below what is shown, with an offset of 1926 for -122, copies it
  from there and blends it over the next picture. Without the wrap nothing was drawn there, and the
  pictures of those scenes were a third too dark.
- **Whole numbers**: the console multiplies colours by blend factors in whole numbers and drops
  what is left over, where a GPU rounds to the nearest, and its factor for an alpha is 0 to 256 in
  256ths. One see-through layer differs by up to 1 of 255, but a glow is dozens of them over each
  other: twenty-four around the Lumas of ChildRoomGalaxy came out 18 of 255 too bright. So the
  shader gives blending a colour for which the sum comes out as the console's: exactly where a
  layer is added to what is there (the product is known in the shader), on average where it is mixed with
  it (`rounded_down` in `uber.wgsl`). This, and the glows' six bits below, holds on every render
  target: on the 16-bit one of 10-bit colour and HDR too, since what it changes is how bright a
  glow builds up, not only how finely. (Whole numbers of 255ths are exact in 16 bits, 65535 being
  257 times 255.) HDR lights the colour as written.
- **Constant alpha** (register 0x42): the alpha that goes into the framebuffer is the constant as
  it is, also where colours are blended (`CONSTANT_ALPHA`), and blending goes by the material's own.
  The game writes alpha 0 that way with nearly everything see-through, as it counts its shadows'
  volumes in the framebuffer's alpha. Blended like the colours it left some of the count behind,
  which showed as dark wedges on the floor of Haunty Halls.
- **Depth textures** (Z textures): the last TEV stage's texel, as an 8, 16 or 24-bit value,
  replaces or offsets the fragment's depth when depth is tested after texturing. The title
  screen's first draw clears depth this way; without it nothing behind the logo was visible.
- **Framebuffer copies to textures**: a copy to memory becomes a GPU texture rendered from the
  framebuffer at the internal resolution, converted to the copy's format (all colour, intensity
  and depth formats, half-size averaging). Two-channel formats give their first channel as
  intensity and their second as alpha, depth included: a depth RG8 copy is the high depth byte
  as intensity and the middle byte as alpha, which effects such as the sky haze behind Peach's
  letter combine into a 16-bit depth (swapped, it drew a line and bands across the sky). Copies
  from a framebuffer without alpha store alpha 255. A copy replaces earlier copies it overlaps
  in memory. When the game binds a texture at the copy's address, in the format and size the
  copy is stored as, and the memory there is unchanged since the copy, the draw samples the
  copy. Copies unused for 600 frames are released. The game makes its copies in formats 7 (alpha,
  for bloom), 4 (RGB565), 5 (RGB5A3, shadows), 6 (RGBA8), 1 (intensity) and, from depth, 11; it
  reads every one back as it made it.
- **Depth copies**: a depth copy is a copy of a pixel whose red, green and blue are the depth's
  high, middle and low byte and whose alpha is 255, in any of the thirteen formats, as Dolphin's
  encoder of copies into memory has it (the one it checks against hardware). So format 3 (RA8)
  is the high byte as intensity with alpha 255, and format 6 is the 24 bits with alpha 255. The
  SDK itself never asks for format 3 from depth: its `GX_TF_Z16` is sent as format 11. Dolphin's
  older path that keeps copies on the GPU gives format 3 the middle byte with the high byte as
  alpha; the two disagree and no hardware test of this one is on record. Formats 13 to 15 are
  not formats: no copy is made of them. The game only makes format 11.
- **Copies written to memory** (`CommandStream::write_back`): the console writes every copy
  into memory, where it can be read as another texture than it was made as (a palette format
  over an intensity copy, a larger texture the copy is a part of), or by the game's own code.
  Here a copy is written to memory when a texture is bound that reads the copy's memory some
  other way than as the copy itself (another format or size, or only overlapping it), and
  nothing else has been written there since the copy was made (its memory is cleared to 0x01 and
  hashed when it is made; cleared, it tells when the game frees the copy and loads there the
  very bytes it had before): the renderer hands the copy back at the
  console's size, each texel the average of what it keeps for it
  (`Command::ReadCopy`, `fs_read` in `copy.wgsl`), the command stream encodes it
  in the copy's format (`texture::encode_level`) and writes it, and the texture is then read
  from memory like any other; the copy still stands in for the texture it was made as. This
  costs the game a wait for the renderer: the frame so far is sent off (before anything of the
  draw that asked is in it) and drawn first, and the frames between the game's own stop for
  that game frame. (A frame cut short is paced like a whole one, which would tell on how the
  pictures are spaced if frames were cut all the time.) If the renderer does not answer within
  two seconds three times running, no more copies are asked for. If memory under the copy has changed, the copy is gone, as on the console,
  where that would have overwritten it: in Honeyhive Galaxy the game loads small textures into
  the memory an old full-screen copy went to, the only texture seen to overlap a copy in 51
  galaxies. `SB4_COPIES=ram` writes every copy to memory as it is made and reads all textures
  from there, the console's own way (slower, and at the console's resolution): for finding a
  copy the game's code reads, and it checks the way back: on Starship Mario at 640×456 its picture
  is the default's but for what moves between two runs. `SB4_COPIES=gpu` never writes one. A
  frame cut short this way does not count as a picture: dumps, scripted presses and traces go
  by display copies (`Frame::picture`).
- **Glows** (`CopyDetail::Console`): for the glow of bright places the game copies its picture at
  half size, draws that small into a corner of the framebuffer, copies it, keeps what is over a
  limit, and blurs that by drawing it over itself six and eight times shifted, copying again in
  between. Made at the internal resolution, as everything else is, this came out stronger the
  higher the resolution, because fine bright detail the console averages away went over the limit:
  in Tall Trunk Galaxy the dark forest behind the tree turned white. So a copy of a part of the
  framebuffer in which nothing but earlier copies was drawn, flat, since the last copy is made at
  the console's resolution, and those draws are cut to six bits a channel where the framebuffer
  keeps six (`Draw::six_bits`), as each of them loses up to 3 of 255 on the console and they add up.
  No other copies of the game's are made that way. Compared with Dolphin's software renderer, which
  works the console's integers out, the mean difference of the picture went from 42 of 255 to 7.
- **Copy filter**: each line of a copy is a weighted sum of the line above, itself and the line
  below (registers 0x53 and 0x54: seven weights in 64ths, of which the first two lie over the
  line above, the next three over the line itself and the last two over the line below), in the
  hardware's integers, on red, green and blue (for depth: its three bytes) and not on alpha;
  with the copy's two clamp bits the line above the first is the first again and the line below
  the last the last, otherwise the framebuffer beyond the copy is read (`CopyFilter`,
  `filtered_color` in `copy.wgsl`). As Dolphin has it from hardware tests. Texture copies are
  always filtered so. (At the console's resolution this is exact; drawn finer, the lines above
  and below are read a console line away, between the render target's own rows.) The game sets a filter of its own, half the line above and half the line
  itself, for two things. One is a few alpha copies (bloom in Shiverburn and Sweet Mystery
  galaxies), which the filter leaves alone, alpha not being filtered. The other is every picture
  it shows: on the console the whole picture is blended so, one console line into the next. Drawn
  finer than the console's 456 lines that softens the picture by a console line's height, so by
  default a display copy's lines are not mixed: the weights of the lines above and below go to
  the line itself, which keeps how bright the filter makes the picture and nothing else (as
  Dolphin does by default). `SB4_COPY_FILTER=console` mixes them as the console does.
- **Gamma**: a display copy raises each colour channel to the power 1 / gamma (bits 7 and 8 of
  the copy command: 1.0, 1.7 or 2.2); Dolphin finds the hardware does not do this for copies to
  textures. The game never sets one. A display copy goes through one more pass (`fs_show`) when
  it has a gamma, when its filter makes the picture brighter or darker, or when its lines are
  to be mixed; any other, the game's own among them, is shown as it was drawn, at no cost.
- **Test card** (`SB4_GX_CARD=1`, `crates/gx/src/card.rs`): draws, over every picture shown, what
  the game itself seldom or never draws: fans of lines 1, 3, 6 and 10 pixels wide, a strip,
  blended lines, lines and points with texture offsets, points of five sizes, and an embossed
  rectangle, with a texture it copies from the framebuffer. Its pictures are the same bit for
  bit with generic and with specialised pipelines. `SB4_GX_CENSUS=1` prints, once each, the
  less common things a run meets: line and point draws with their sizes and offsets, emboss and
  colour coordinates, every kind of copy with its filter and gamma, and copies written to memory.
- **Indirect texturing**: the four indirect lookups, the three matrices with their scales, the
  S and T dynamic matrices, biases, wrapping, adding the previous stage's offset, and the
  bump-alpha raster channels, all in the hardware's fixed point. The opening story uses it on
  most surfaces and for heat-haze effects over a framebuffer copy.
- **Fog**: all five fog functions, perspective and orthographic, and range adjustment. None of
  the screens reached so far turns fog on, so it has not been compared against the console.
- **Shutdown**: exit requests from any thread go to the window thread, which waits for the GPU
  and destroys every Vulkan object before the process ends. (Exiting while the window thread
  was inside the driver left processes that Windows could not finish terminating.)
- **Framebuffer reads by the CPU** (physical 0x08000000–0x08FFFFFF, `GXPeekZ`/`GXPeekARGB`;
  `crates/gx/src/peek.rs`). The game reads its own picture as it is drawn, from three callbacks
  the graphics processor's tokens call: the alpha of 17 points on the sun (how much of it is
  hidden, which the lens flare goes by) and the depth under each star pointer (what it points at).
  What is asked goes with the frame, at the token's place among its commands; the renderer reads
  the pixels as it draws the frame the first time (a resolve of their area with MSAA) and hands
  them back once the card has drawn it, so the game does not wait: it is given the answer to the
  same question two or three frames ago, or far away and black where there is none. Before
  (until 15 December 2026) the answer was always far away and opaque: a sun behind a planet shone
  through it. `SB4_GX_CENSUS=1` prints the kinds of answers as they first come. Writes are ignored.

### Performance overlay

The FPS counter (`graphics.performance_overlay`: `off`, `fps` or `dev`; F3 in the game steps through
them, and `--overlay` sets it for a run) is drawn by `crates/render/src/overlay` over the finished
picture, on the swapchain image of every frame that is shown, so it is sharp at the window's own
resolution, appears between game frames too, and is never part of a framebuffer copy or of a frame
dump of the game's own picture. With a dump running, the overlay's frames are dumped as they are on
screen instead. Everything it draws comes from the game's files, read when it is first switched on:
the HUD's gold numerals (`NumberFont`) and the menu lettering (`MenuFont64`) for the compact counter,
the message font (`MessageFont26`), the name plate, its outline and the dotted rule for the panel, and
the white fill texture for bars and the graph. If a piece cannot be read the overlay stays off and the
log says which, and nothing is measured then either. An unknown word in the settings file reads as `off`. While it is off nothing is measured (unless
`--frame-log` is writing a log, which reads the same GPU timestamps); on, it costs about 35 µs of the
render thread's time a frame.

- `fps`: the frame rate (frames shown a second over the last second), in the top left
  corner, refreshed
  four times a second.
- `dev`: a panel at the left with the frame rate now and on average, the 1% and 0.1% lows (the
  average frame rate of the slowest 1% and 0.1% of the frames of the last 8 seconds, at least one
  frame; `crates/perf/src/stats.rs`), game speed (game frames a second against 60), the pictures
  the renderer draws a second (*Drawn*) and what makes the rest where there is frame generation
  (*Frame gen*: `FSR x2`, `DLSS x2`, `FSR idle` while it makes no pictures, `off`), frame time now,
  on average and worst, a graph of the last frame times with lines at 16.7 ms and at the display's
  refresh interval (the top of the axis is printed), where the time goes per frame (the game thread, its hand-over waiting for room in
  the renderer's queue, the render thread, the GPU), processor use of the process and of its
  busiest thread, graphics card use and memory, memory committed by the game (its private bytes) and used by the system, and
  resolution, MSAA, presentation mode, draws and triangles.
- Measuring (`crates/perf`): the game thread's time for a frame is the time from the end of its last
  hand-over to the start of the next, less the time all guest threads were idle (`sched::idle`, waiting
  for the retrace); the hand-over's own wait is the queue wait. The render thread's time is that of
  its frame call less its waits (for the GPU, the swapchain image, the screen). The GPU's time is
  from timestamp queries: the work of the frame up to the picture being put on the swapchain image
  plus the rest from after the wait for that image. GPU use is Windows' own per-process counter
  (the busiest engine, as Task Manager shows), or those timestamps over wall time where Windows
  has none. Memory budget is `VK_EXT_memory_budget`. Processor, memory and graphics counters are read
  twice a second by a thread that runs only while the overlay is on.
- **With frame generation** (see *Frame generation*): everything but *Drawn* and the game's own
  speed counts the pictures the screen is given, the generated ones too: the rate, the average,
  the lows, the frame time and the graph (a generated picture is half the time between two drawn
  ones, so the frame time reads 8.3 ms for 60 drawn, not 16.7). *Drawn* is the renderer's own
  pictures, those between game frames from FaceShip's interpolation counted (each is shown).
  Which pictures were generated comes from what the swapchain says it has shown since the last:
  FSR's swapchain gives a running count of the pictures it has handed on, generated ones with the
  game's (`FsrChain::shown`; the count the log at the end gives), read after each present; where
  the count runs a picture behind, the next report is for two, and the time between is shared out
  between the pictures (`generated_flags`, `FrameGen::presented`), so a frame generation that
  pauses (no picture from the upscaler, as with the settings menu open) is one picture a frame
  again at once and is said so (`FSR idle`). DLSS's is Streamline's own count. Frame generation
  that fails shows `off`. The count is of pictures handed to FSR's own presenting thread, which
  paces them: what the screen finally shows of them cannot be asked of it, and no counter of the
  operating system's was read. While frame generation makes pictures, the graph is drawn once
  with the numbers (four times a second) and not moved with every picture, as the picture made
  between two others from their pictures would carry the bars twice, blended.
  Checked on the RX 7900 XT, 1700x720, FSR with FSR frame generation, the hub, 100 s
  (`--frame-log`): the panel read 120.6 shown, 59.4 drawn, `FSR x2`, and the log's own last
  second 59.5 drawn; the average over its 8 seconds 116.4 against 2 x 58.2 from the log, and the
  log at the end 9,296 shown for 4,683 drawn. Without it `Drawn` and the rate agree and the share
  generated is 0. Not seen: the generated pictures themselves (a frame dump has the game's pictures
  only, and the runs are on a hidden desktop), so that the overlay stays sharp and does not ghost in
  them is by its design (it is left unmoved between two numbers' readings), not by looking; the
  proper way, composing the interface over the generated picture in FSR's present callback, is not
  done.

### Still open in phase 5

- **A copy read by the game's own code** is only in memory with `SB4_COPIES=ram`: nothing tells
  when the game's code reads memory. No such read is known. Likewise what is left of a copy
  that a later copy covers in part is not in memory without it.
- **The console's blend of the pictures it shows** (see the copy filter) stays off by default,
  by the user's decision. The Graphics page's **Console line blending** (`console_line_blend`)
  turns it on, in the launcher and at once in the F2 menu (`Renderer::set_line_blend`); not yet
  looked at in a running game.
- **Not seen in the game**: points, texture offsets on lines and points, emboss, a copy read
  another way than it was made, a gamma. They are checked on the test card and by unit tests,
  not against a picture from the game.
- **HDR by eye**: HDR output is built and measured from dumped frames (see *HDR*), not yet
  seen on a screen. With HDR off the output is 8-bit SDR as before, and with Windows HDR on,
  Windows maps that into HDR itself (screenshots of the window come out grey).
- **HDR, a logic operation on the render target** works on the divided signal, not on the
  console's bits; no draw seen in the game uses one. **Fog** and the colour a copy clears to
  are the console's, up to white.

## Phase 6: what exists (input)

One Wii Remote with a Nunchuk on channel 0, played with the keyboard and mouse or a gamepad,
and for a second player a remote alone on channel 1 (see *Co-Star Mode*).

- **Host input** (`crates/input`): the window thread reports keys, mouse buttons, cursor and
  focus; gamepads are read when the game reads its controller. Each action counts by whichever
  of its bindings is pushed furthest. Rumble goes to XInput gamepads, if the console's rumble
  setting is on and the port's own is (`[input] rumble`, Controls' "Vibration"), at the strength
  of `rumble_strength` (10 to 100% of the motors' speeds). It stops while the port's menu is
  open or the window is behind another, and starts again after if the game still runs the
  motor. A headset's controller follows the switch and the menu too, whatever window is in
  front, at its own fixed strength. The second player's gamepad is left
  still: the motor is the first player's remote's. `invert_pointer` ("Invert stick pointer up
  and down") turns the stick's pointing over for both players. Checked by unit tests of when it
  shakes; the motors' speeds are not tested, and it was not felt on a gamepad.
- **Gamepads**: Xbox pads and whatever presents itself as one through XInput (`xinput.rs`), up
  to four, combined. DualShock, DualSense and other controllers Windows knows as game
  controllers but XInput does not serve are read through gilrs (`other.rs`), as the launcher
  reads its gamepads: it names their buttons by position from its table of controllers, so
  Cross is where A is. A pad the system itself presents with the Xbox layout is left to XInput,
  so it is not read twice. A pad's kind (`PadKind`: Xbox, PlayStation or Switch) comes from its
  USB vendor (Sony's, Nintendo's) or its name. Plugging in and pulling out work while the game runs: an empty
  XInput slot is asked again every second, gilrs reports arrivals, a pad that arrives starts
  with the motor as the game wants it, and nothing stays held from a pad that left. When the
  pad being played on (one that was touched, not merely connected) has been gone for a second
  and a half with no other connected, + is pressed once, which pauses the game (it also closes
  the pause menu if that happens to be open). A pad that fails to answer once and is back
  within that time pauses nothing.
  *A Switch pad plugged in closed the launcher (18 Dec, issue 23).* gilrs 0.11.2 (the newest)
  on Windows: its thread finds a new pad in Windows' list and reads it every 8 ms, and a pad
  that keeps sending reports, as Switch pads do (Nintendo's and 8BitDo's), gives an event before
  the pad's `Connected`, which comes from Windows' callback on another thread. gilrs then looks
  the pad up in a list that does not have it yet (`Gilrs::gamepad`, `gamepads_data[id]`) and
  panics in `next_event`. The launcher now catches that panic (`drain` in
  `launcher/src/capture.rs`; it has no panic hook) and starts gilrs again, which then lists the
  pad (a start that panics too, as for a pad pulled out meanwhile, is caught as well, and tried
  again every 2 s). Found by reading gilrs' code; not tried with such a pad. ("Plugging it in
  after launching the game works fine" fits: the launcher reads pads behind the game too, but
  the game is not ended with it, so a launcher gone behind the game is not seen.) The game reads these pads
  through SDL. Its gilrs fallback, used only where `SDL3.dll` is missing, has the same bug and
  cannot be guarded the same way: the game's panic hook ends it on any panic.
  *A DualSense was not seen by the launcher (19 Dec).* On the user's PC a DualSense on USB
  (`VID_054C&PID_0CE6`) was listed by none of Windows.Gaming.Input's lists, so gilrs, which
  reads them on Windows, never had it, plugged in before the launcher started or after (3 s and
  10 s of waiting; `RawGameController.RawGameControllers` was empty too). The game's SDL reader,
  run as the game runs it, listed it at once as "DualSense Wireless Controller" (a PlayStation
  pad), lost it when it was pulled out and had it back, buttons and all, when it was plugged in
  again. So the launcher on Windows now reads its gamepads as the game does: XInput's and SDL's
  (`launcher/src/pads.rs`, the logic Linux' launcher has used since PR 44, over
  `sb4_input::XInputPads` and `SdlPads`), with `SDL3.dll` looked for beside the launcher and then
  in the game program's folder, where `sb4 build` puts it (`Sdl::new_also_in`; always by its whole
  path). gilrs reads them only where neither has the library, or where SDL will not start, and
  the launcher's log says so. The game and the launcher now both name every pad that connects or
  goes (`[input] gamepad connected through SDL: …`, `… through XInput: …`, `[input] gamepad gone:
  …`), which is in `game.log` for the game. Both programs then hold the pad open at once, as on
  Linux; Windows lets them. A launcher left open holds the game folder's `SDL3.dll` open, so a
  build that brings a newer SDL while it runs keeps the old one, with a note, until the next.
  Plugging in was tried with a probe of the launcher's own code; the launcher's window with the
  pad in hand, by the user.
- **The device in use** (`device.rs`): the one touched last, where a touch is something done
  on purpose: a key or mouse button, a pad's button, a trigger past 30%, a stick past half way.
  Moving the mouse is not one, nor a stick resting off centre. Another device takes over only
  once the one in use has been left alone for three quarters of a second, so a stick held
  while the mouse shoots does not make prompts flicker. Before anything is touched, a connected
  gamepad is taken to be what will be played on. A PlayStation or Switch pad touched in the same
  moment as an Xbox pad counts as the one in use: the Xbox pad moving with it is a tool (Steam Input
  and the like) presenting that same pad as one.
- **Pointer**: `auto` (the default) follows whichever of the mouse and the right stick moved
  last; the stick, pushed past half way, takes the pointer over from where the cursor had it,
  and the mouse takes it back by moving while the stick is not pushed so. A tremble of the
  mouse (under a pixel and a half) or a stick resting off centre does neither. Played on a gamepad with the mouse
  not over the picture, there is a pointer from the start, in the middle, since the game's
  menus are worked by pointing. The stick moves the pointer at up to 1.2 picture widths a
  second, by the push to the power 1.8 (a small push is slow enough to stop on a star bit),
  as far on screen down as across, times the pointer speed setting; its click puts the
  pointer back in the middle unless it is bound. The pointer setting's `right_stick` is called
  "Gamepad" on the page: the gamepad's turning and touchpad move that pointer too (below).
- **Steam Controller** (`sdl.rs`, `lib.rs`'s `BACK_BUTTONS`): SDL 3.4's own driver
  (`SDL_hidapi_steam_triton.c`) reads Valve's controller of 2026 over HID, wired (`28DE:1302`)
  or through its wireless puck (`28DE:1304`), switches its keyboard-and-mouse "lizard mode" off
  while it is open, and gives its gyro, accelerometer, two trackpads and rumble; nothing of
  Steam's is needed. It is a pad of SDL's type `STEAM`, with prompts of its own (an Xbox pad's
  letters, View and Menu, but L1 to L5 and R1 to R5 around them, and its own picture). Its right trackpad, under the thumb that
  points, is the touchpad that drags the pointer (the left one is SDL's first). Its back
  buttons are the bindable `LeftPaddle1` (L4), `RightPaddle1` (R4), `LeftPaddle2` (L5) and
  `RightPaddle2` (R5), and its trackpads' clicks `LeftPad` and `RightPad` (SDL's touchpad
  button and, on Valve's pads alone, `MISC2`); a PlayStation pad's touchpad click is `LeftPad`
  too. Every action has only a main and an alternate binding, and the default layout's
  alternates for A and the spin are taken, so a back button bound to nothing does a thing of
  its own: R4 jumps, R5 spins, L4 crouches and L5 puts the camera behind Mario, and the right
  trackpad, which points, is pressed in for A (the left one does nothing until bound), as the right
  stick's click puts the pointer in the middle until it is bound. So do an Elite pad's four
  paddles, and a DualSense Edge's two back buttons (its upper two), but not the buttons SDL gives
  the same names elsewhere, which a hand rests on or which do something of the pad's own: a
  Joy-Con's rail buttons and the Edge's two under the sticks do nothing until they are bound. Started by Steam, a game is
  given `SDL_GAMECONTROLLER_IGNORE_DEVICES`, which hides the controller from SDL: Steam Input's
  virtual Xbox pad is read through XInput then, and the controller is not read twice (Steam's
  known practice and SDL's documented hint, not yet seen with this game).
  `cargo run -p sb4-input --example pad_watch` prints what the game makes of the pad in hand.
  - *Trackpads* (`sdl.rs`'s `triton`, `motion.rs`): the pads have no switch under them, and the
    controller's own click bit takes a hard press (about 3950 of the report's 32768; a thumb
    resting or drawn reads up to 1100, a press meant as a click 8000 to 20000), so a pad clicks
    in at 3000 and out at 1800. The haptics are the game's to drive, through HID output reports
    on a second handle to SDL's device (`SDL_GetGamepadPath`, `SDL_hid_open_path`), as Steam
    drives them: read off the USB in Steam's desktop layout (USBPcap), Steam sends only
    `0x82` (haptic command) effect 1, a tick, at -9 dB as the thumb is drawn and at 0 dB as a
    pad is clicked in and let out. On this controller side 1 is the right pad and 2 the left
    (felt by hand; the header's note for Valve's older pads says the other). The ticks follow
    the thumb every 0.02 pad widths, and the pointer's glide: a thumb lifted moving faster than
    0.6 widths a second leaves it gliding on, its speed falling to 1/e in a fifth of a second,
    until it is slow or the pad is touched again (Steam's trackball). Only Valve's trackpads
    glide: a PlayStation pad's touchpad, between the hands, stops where the finger leaves it.
  - *Grips* (`pad_speaker.rs`): report `0x86` puts each grip (channels 2 and 5) in a sound
    mode, and `0x88` carries 31 mu-law samples for each, every 3.875 ms at 8 kHz (format 8) or
    7.75 ms at 4 kHz (format 9) (RenHDrum's finding, `src/valve/grip.rs`, MIT or Apache-2.0).
    A thread of the controller's own keeps that pace and plays the Wii Remote's speaker there,
    taken from the PC's speakers (setting `pad_speaker`, on by default, while the pad is played
    on), resampled from the game's 6 kHz by a windowed sinc, and under it the remote's motor as
    one steady 160 Hz wave. The trackpads' own tones (`0x83`) restarted every 100 ms felt loose
    and rattly, SDL's rumble (`0x80`) coarse; the feature-report haptics of Valve's older pads
    (`0x8F`, `0xEA`) are refused. Through the puck, 8 kHz as on the cable, though RenHDrum
    gives it 4: the remote's sounds lie mostly between 2.5 and 3 kHz (72% of the star bits'
    shot), muffled at 4 kHz, and wrong when shifted down to fit (by 1 kHz, or an octave). The
    puck passes at most 250 reports a second (each write waits 4 ms), 3% short of format 8's
    258, and the controller plays that without a crackle; the game waits on its speaker that
    much more, as on a slow remote. The sounds follow the player's volumes as they would on the
    PC's speakers (none while the game is hushed or fast-forwarded), and come from the grips only
    while the controller is the one in hand: put down for a keyboard or another pad, the PC's
    speakers have them again. A controller that refuses a tenth of a second of reports in a row is
    given up: its sounds go to the PC's speakers and its motor to SDL's rumble. Felt on the cable and through the puck (Dec 2026); over
    Bluetooth (`1303`, untried) left at 4 kHz.
  - *Beside Steam* (`injected.rs`, Windows only): with Steam running, its desktop layout makes the
    controller a mouse and keyboard as well (the right trackpad the cursor, LT the right button,
    RT the left, X Steam's keyboard on the screen), which counted twice beside the game's own
    reading. Once a Steam Controller is open, the game tells Steam to use a game's layout instead
    (`steam://forceinputappid/480`, Spacewar's, which for an app Steam did not start makes
    nothing of the controller: no mouse, no keys, no keyboard, no virtual pad), and when it
    ends, the desktop layout's (`413080`) and then none (`0`): `0` alone left the game layout
    on, `413080` alone would stay forced over Steam's games. It stays told for the whole run, not
    only while the window is in front or the controller awake: following a link takes the
    foreground for a moment, so switching on focus sent Steam back and forth. For the same reason
    no link is followed while the game has given the screen a display mode of its own (losing the
    foreground minimises it there). Only while Steam runs (its `ActiveProcess` pid in the
    registry, alive and Steam's), so a link never starts it, and never where Steam started the
    game: the player's own layout for it is what they chose.
    The layout Steam is told to use outlasts the program that said so, over the desktop and every
    game Steam starts. So a note beside the settings (`steam-layout`) says that it has been told,
    for as long as it has: after a game that crashed or was killed, the launcher (when the game
    has ended, and when it starts) or the next game puts Steam back; a game started again by
    Restart Game takes the note over.
    Until the layout has been changed for two seconds, and for as long as it cannot be, low-level
    hooks swallow injected mouse and keyboard input while the window is in front (Steam's is all
    injected, `LLMHF_INJECTED`; a real mouse's never), but let every release through. Not longer:
    a remote desktop, a remapped key and a keyboard on the screen are injected input too. The
    contributor tried it by hand beside Steam, on the cable and through the puck (Dec 2026): no
    double input, no keyboard on X. The note, the two seconds and the launcher's part came after
    that and have been run by their tests only. The launcher reads the pads too, tells Steam
    nothing of its own accord, and leaves out a key or mouse event that comes at the moment of
    the controller's own. On Linux and macOS nothing keeps Steam's desktop layout out: start the
    game from Steam there, or close Steam.
  - *Prompts* (`PadKind::Steam`, the prompt style "Steam Controller"): SDL's Steam type, the
    Steam Controller's and the Deck's, has its own labels (A, B, X, Y; L1, R1, L2, R2, L3, R3;
    View, Menu, Steam), drawn in the prompts' own style as the others are: the letters in the
    game's grey on its pale buttons, as the pads' are monochrome.
- **Motion and touchpad** (`crates/input/src/motion.rs`, `sdl.rs`; the Controls page's "Motion
  and touchpad"): a PlayStation or Switch pad's motion sensors and touchpad do what the Wii
  Remote's did. They are read through SDL 3, loaded at run time from `SDL3.dll` beside the
  program and from nowhere else (not linked; 3.2 or later). `sb4 build` puts it there as its
  last step (`tools/sb4/src/sdl.rs`; alone, `sb4 sdl`). It downloads SDL 3.4.22's official
  Windows release once into `sdl/`, checks the zip against a pinned SHA-256, unpacks the DLL,
  and copies it beside `game/target/release` (and `debug` when that folder exists) only where
  the file there differs. A failed download leaves the build done, with a note. No copy is in
  the repository. With SDL there, SDL reads every
  gamepad XInput does not, and their motors run as XInput's do; without it, gilrs reads them as
  before, with no motion, touchpad or vibration, and the log says so once. XInput's own pads
  are left out of SDL's (those SDL marks in their GUID as read through XInput, and those it
  calls Xbox pads), so none is read twice; whether every third-party XInput pad is caught so
  is taken from SDL's source, not seen. SDL runs on a thread of its own that reads the pads
  every 4 ms: SDL watches for pads coming and going through a window only its own thread can
  look at, and the input host is asked for pads from both the game's thread and the window's.
  The game is given the mean turning since its last read and the push furthest from the pad's
  weight (so no shake between two reads is lost). Two pads of one name are told apart, the
  second called "… (2)", so the second player's is known by name. A running motor's order
  (a quarter second long) is given again every 0.1 s, and the motors stop when the game has not
  read its controller for half a second; meanwhile nothing is gathered either, so a swing or a
  shake in a menu is not the first thing read after it. A pad whose motor SDL refuses is not
  asked again. Only the loading of the library is waited for: SDL starts its drivers on its
  thread, and if it fails to start, gilrs takes over at the next read. At exit the program waits
  (at most a twentieth of a second) for the motors' stop to be given. While the gamepad points:
  - `motion_pointer`: turning the pad moves the pointer. A turn of 35 degrees crosses the
    picture at `motion_speed` 1 (0.25 to 4); up and down by the same angle on screen. The turn
    to the side is taken about the room's up (from the accelerometer, followed over a quarter
    second, from pushes within 0.3 g of the pad's weight: a swing or shake is no news of up),
    not the pad's own, so a pad held tipped up or stood on end still points across when turned
    to the side; up and down is the pad's own pitch (a pad rolled right onto its side is not
    followed across). Turns slower than 2 degrees a
    second are shrunk (the slower the more), so a held hand's tremble does not shake the
    pointer. The gyro's own error is learnt while the pad lies still (under 2.3 degrees a
    second, feeling only its weight, for 0.6 seconds), following over two seconds. Lying still
    is also reading the same turning to 0.7 degrees a second, the weight pulling the same way to
    0.01 g, for 3 seconds: then an error up to 20 degrees a second is learnt, not only one under
    2.3. (A turn about the room's up moves no weight: one that smooth for 3 seconds, as no hand
    turns, would be taken for the error.) While the pad is held, the error of its pitch and roll
    is learnt from the weight, following over ten seconds and only while it turns slower than 29
    degrees a second, with its face within 60 degrees of the room's up: what the gyro says up
    did and the weight does not show is its error. The yaw's is left to the pad lying still:
    from level to tipped well up, the pad's own up is the axis nearest the room's, of which the
    weight tells nothing (shared among all three, a pad held tipped a while learnt a yaw error
    it did not have, and drifted when brought level). A yaw error held tipped is taken for a
    roll error the tangent of the tip as large (at most 1.7 times, at 60 degrees), which goes
    again over some ten seconds held level.
    *Drift with the pad tipped (18 Dec, issue 32, a DualSense on Windows):* held level the
    pointer stayed put, tipped up it drifted right, down left. An error in the roll, larger
    than 2.3 degrees a second so never learnt, turns the pointer across as far as the pad is
    tipped (the turn to the side is about the room's up). Now learnt lying still, or in the
    hand, tipped up to 60 degrees either way. An error in the yaw larger than 2.3 degrees
    a second is still learnt only lying still. Checked by unit tests of a held pad, its weight
    and gyro agreeing, with a hand's tremble, pushes and a gyro reading 3% fast; the axes'
    agreement is SDL's own description of them. Not tried with a pad in hand.
    With the automatic pointer, a turn faster than 40 degrees a second takes the pointer from the mouse.
  - `touchpad_pointer`: a finger drawn across the touchpad drags the pointer, the whole pad
    being the whole picture; a finger put down does not move it, so lifting and putting down
    again carries on from where it was (a trackpad, not a second screen).
  - `motion_shake`: a push more than 1.4 g beyond the pad's weight (2.4 g in all) is the
    remote's shake, held 0.15 seconds.
  The second player's gamepad points by its own turning and touchpad the same way, and shakes
  by its own shake. Checked by unit tests only (the axes and signs from SDL's own description
  of them); not tried with a pad in hand.
- **Status records** (`crates/input/src/kpad.rs`): the game reads its controller only through
  the Wii Remote library's `KPADReadEx`, which is native (`game/app/src/remote.rs`). Each read
  returns the samples since the last read at the library's 200 Hz: buttons with press/release
  edges and auto-repeat (KPAD's own counter, kept in its block so `KPADSetBtnRepeat` resets
  it), the accelerometers at rest or in a
  shake burst, the pointer gliding to the target, and the Nunchuk stick and its shake.
- **Tilt** (`crates/input/src/tilt.rs`, `hle_core_pad_acceleration` in `game/app/src/remote.rs`):
  the Star Ball is rolled by tilting the remote held upright, and Fluzzard is flown by tilting
  it held flat. The stick that moves Mario (or the keys bound to it) stands in: it says how far
  the remote is tilted. The records above keep saying "at rest", so a push of the stick is never
  taken for a shake. Instead the one function the game's code asks the remote's acceleration
  through (`MR::getCorePadAcceleration`, 80029f20) is hooked. It has four callers in the whole
  game and each is known by where the call returns to: the Star Ball's tilt reader (through a
  jump from 804407c0, so the return is 80440974) and the picture in its lesson (804480d0),
  Fluzzard's flight (80430808) and his lesson (80432258). Each is given the acceleration of a
  remote held its own way and tilted as far as the stick is pushed; any other caller gets the
  game's own answer. The numbers are the game's: the Star Ball's reader (804408c0) measures two
  angles, with nothing under 5 degrees and everything at 25, about a rest position that leans
  10 degrees towards the screen; Fluzzard's pitch is the remote's nose between 49 degrees up and
  37 down, level flight being 25 up, and his bank the sine of the roll, of which a full push
  gives 0.9 (0.8 in a full dive, where the nose takes more of the one g). Stick forward rolls the ball forward and puts Fluzzard's nose down. The tilt
  follows the stick at six full pushes a second, so a key does not throw the remote over in
  one frame. Checked in the game with scripted runs (`--stage TamakoroSliderGalaxy` and
  `JungleGliderGalaxy`): the ball rolls forward and to the right with the stick, and
  Fluzzard's lesson ticks off "level" with the stick at rest, "tilt left" with it pushed left
  and the nosedive with it pushed forward. Not checked: a whole glide to the goal, the two
  other tilt galaxies, and how it feels in the hand.
  - **A gamepad that feels which way is up** (a PlayStation or Switch pad through SDL;
    `motion_tilt`, "Tilt the gamepad to steer", on by default) tilts the remote too: its lean
    (rolled right, tipped forwards: `motion::lean`) from how it was held when the ride began
    (the first read after a second without one, so after a menu or a cutscene too) is a push
    of the stick, 25 degrees (the Star Ball's full tilt) a full push, the first 2 degrees
    nothing (`tilt::stick_of_lean`); added to the stick's own push, as far as a full one.
    Which way is up follows the pad's turns at once by its gyro, and settles on its weight
    over a quarter second (a swing or a shake is no news of it), so a quick lean is not a
    quarter second late. Not tried with a pad in hand: the feel, and the 25 degrees, are the
    remote's numbers, not tuned for a pad.
  - **A headset's right hand** tilts it the same way, under the same setting: its lean is read
    from the turn of its aim pose (`lean_of` in `crates/xr/src/controls.rs`: which way is up as
    the controller sees it, with a pad's axes: x to its right, y out of its top, z back to the
    hand), so rolling it right is a push right and tipping its nose down a push forwards, from
    how it was held when the ride began. Turning it left or right, as when pointing, is no
    lean. Played in a headset its lean is taken before a gamepad's, which left lying beside
    it would lean the same way all the while. Not tried with a headset on.
- **Connection**: on the first read the game's own connect and Nunchuk callbacks are called,
  as the library would when a remote pairs. `WPADProbe`, `WPADGetInfoAsync` (full battery, the
  speaker as the game switched it), `WPADControlMotor` and the speaker functions (see the audio
  part) answer for channel 0, and for channel 1 while there is a second player; channels 2 and 3
  have no remote. The Bluetooth stack underneath never sees a remote.
- **Co-Star Mode** (`[input] co_star`, the Controls page's "Co-Star Luma"; `Host::sample_second`
  in `crates/input`, channel 1 in `game/app/src/remote.rs`): the game's own second player, who
  points at the screen and whose Co-Star Luma holds enemies still and brings Mario coins (A),
  shoots Star Bits (B) and spins (a shake). All of that is the game's; the port only gives it a
  second Wii Remote, one with no Nunchuk. `mouse`: the cursor is that remote's pointer, the left
  button A, the right button B, the middle button the shake; the first player keeps the keyboard
  and every gamepad, bindings to mouse buttons do nothing meanwhile, and the first pointer is
  the right stick's. `gamepad`: the second gamepad connected is the second player's and no
  longer the first's: either stick moves the pointer (a stick's click puts it back in the
  middle), A (Cross), the right bumper or the right trigger is A, B (Circle), the left bumper or
  the left trigger is B, X or Y (Square or Triangle) the shake. `headset`: a VR headset's hand
  controllers, for a second player who wears the headset while the first plays on the
  computer's screen with everything else: the right hand points at the screen in it, its lower
  button (A on Touch and Index, the trackpad's press on a wand) is A, its trigger B, its upper
  button or a swing of either hand the shake, as they are for a first player in the headset
  (`Host::hands` hands the reading to the second player, so the device in use is never the
  headset then, and the first remote gets nothing of it). These are fixed, not bindings.
  While the port's menu is open or the window is behind another, the second remote is there and
  does nothing (the mouse's points away from the screen, the gamepad's pointer stays put); the
  headset's goes on with another window in front, as the first player's does. The
  second player's gamepad is known by its name from then on, so it stays that player's while
  the first player's is pulled out and put back. Two gamepads of one make are told apart by
  the names they are read with, through SDL and through gilrs alike: the second connected is
  "… (2)" for as long as it stays connected.
  A gamepad that joins the one being played on is the second player's wherever it comes in
  the list (XInput's gamepads come first): the first player's is the one that was connected
  alone, or failing that the one played on last. With the mouse as the second player the
  system's cursor is hidden over the picture, whatever the pointer setting. The remote is announced to the game on channel 1 as the first is on channel 0 (the
  connect callback in KPAD's block for the channel, `0x80750a00 + 1672 * channel`, then the
  extension callback of WPAD's block, found through the table at `0x80791c10`, saying "nothing
  plugged in"), its records say "remote alone" (`Synth::core`), and when the player goes (the
  setting is switched off, or the gamepad is pulled out) the same connect callback is called
  with "no controller". Each channel has its own auto-repeat state, record builder and speaker
  link; only the first remote's speaker is heard (the PC has one queue for it, and two remotes'
  packets end to end in it would stretch and cut each other), the second's takes its commands
  and packets silently. Checked in the game with a
  scripted second player (`--point2`, `--hold2`, `--leave2`): on connecting, the game shows its
  own "Things you can do in Co-Star Mode" card, then the P1 and P2 pointers and the orange Luma;
  pointed at a coin with A held, the Luma fetched it and Mario's coin count went up; on leaving,
  the second pointer goes. Not checked: the mouse and a second gamepad in the hand (their
  mapping is covered by unit tests only), freezing an enemy, shooting Star Bits and the spin.
  With the mouse as the second player, a first player on the keyboard moves the first pointer
  with I, J, K and L (`POINTER_KEYS`), where they are not bound.
  - **The second player's buttons** in the game's text: the messages that tell that player
    what to press use the first player's pictures of A, B and the remote (the shake). Seven
    do: the pause menu's five pages on Co-Star Mode (`Layout_P2Manual`), the guide shown as
    the second player joins (`SupportPlayGuidance_Text`) and Starship Mario's Luma's word on what a
    friend can do (`Tico061`). While there is a second player they are handed to the game
    (as the rewritten messages are, see *The game's text* under *Button prompts*) with three
    other pictures in those places, and in the words for that player's kind of controller.
    The three are glyphs of the picture font that nothing of the game's uses (pictures 34, a
    blank cell; 22, the Home button; 20, a party hat): found by going through every message
    in the three languages, and every layout, model and the program for a text code that
    draws them. The prompts paint them with what plays the second player
    (`sb4_input::second_prompts`, `prompts::second_symbol`): the mouse's left, right and
    middle buttons; the second gamepad's A, B and X, in its make's pictures (or the make the
    prompt setting names); a headset's controllers as for the first player. With the `wii`
    setting both players have the game's own pictures, and with no second player the
    messages are the first player's and the three glyphs keep the game's art. Checked by unit
    tests (the glyphs painted, the messages' pictures); not yet looked at in a run.
  Not done: the second remote's speaker sounds are not played.
- **The remote counts as used at every read.** The console dims the picture five minutes after a
  remote was last used (`VIGetDimmingCount`, 805c5ad0, reaches 0), and the game then turns its
  sound down, the music to a third and effects and voices to a quarter (800799f0). On the
  console the Wii Remote library resets that clock (`VIResetRFIdle`, 805c5c80); here it sees no
  remote, so the sound went down five minutes into play and stayed down.

### A real Wii Remote

A Wii Remote paired with the computer is read in its own reports and played as on the console
(`[input] wii_remote = true`, Controls' "Play with a real Wii Remote"; off by default). Written
on 18 Dec 2026 with no remote to hand: see *What is checked* below.

- **How it is read** (`crates/input/src/wiimote/`): the remote is a Bluetooth HID device
  (Nintendo, 057E:0306, or 0330 for the later ones). `protocol.rs` is its reports as bytes and
  values, from WiiBrew's pages, checked against Dolphin's `WiimoteReport.h` and `DataReport.cpp`
  and Linux's `hid-wiimote`. `session.rs` is the conversation with one remote, with no device
  or clock in it: ask its state (0x15), show the player's light (0x11), read its accelerometer's
  own numbers (0x17 at 0x0016), start whatever is plugged in (0x55 to 0xA400F0, 0x00 to
  0xA400FB), ask what it is (0xA400FA) and for a Nunchuk its numbers (0xA40020), switch the
  camera on (0x13, 0x1A) and set it up (0xB00030, the middle sensitivity at 0xB00000 and
  0xB0001A, two dots in five bytes at 0xB00033, 0xB00030 again), then ask for report 0x37 at
  every turn (0x12): buttons, accelerometer, four dots, six bytes of the extension. 50 ms lie
  between two steps, an unanswered question is asked three times, an extension that will not
  start is started again after 2 s (three times), a remote that falls silent for 0.3 s is told
  the report again (it stops by itself when something is plugged in or
  pulled out, which it also says), its battery is asked after every minute, and one that says
  nothing for 3 s is gone. `link.rs` is the thread: it sends what the sessions ask and hands
  them what comes. Nothing new is linked or downloaded for it.
- **Windows** (`own.rs`): the remotes are found, read and sent to with the system's own calls.
  Opening, reading and sending are as Dolphin does them today (`WiimoteReal/IOWin.cpp`): a
  remote is opened once for reading and sending (shared, overlapped), and each report is sent
  with one `WriteFile` of exactly its own length, waited for up to a second. Finding them is
  this port's own: they are named, with their paths, by the system's list of input devices
  (`GetRawInputDeviceList`, which opens nothing; Dolphin goes through the HID devices that
  are present and knows remotes by their Bluetooth names). That list has not been seen to
  name a real remote, so SDL's list is asked once a minute while it names none, and is the
  one used from then on if it names one. This is the first way because SDL's
  HID functions fill every report up to the device's longest (22 bytes). Dolphin 5.0's notes
  say that a remote answers the filled-up report with an error (of Windows 7, which sent all
  of it on) and that from Windows 8 on a report can be sent at its own length; the table in
  jloehr's Wiimote-HIDAPI (2015) has the filled-up report failing with Windows' own Bluetooth
  on Windows 8.1 and 10 too, and working with Toshiba's. Nothing newer was found either way.
  The first version of this work sent through SDL only, which by that table would have found
  a remote and never read it. SDL's way is now the second: where
  a remote does not answer one way, the next try is the other, and the way that got it read
  is kept, also for when the remote has been switched off and is back. Dolphin notes that
  Windows 11 goes on listing a remote that has gone until something is sent to it, which fails
  with error 995, and that a Mayflash DolphinBar answers 31 for a place with no remote: these
  (and 1167, "not connected", added here) are taken for "not there" and tried again every 2 s
  the same way, with one try of the other way after every five, in case a system says so of a
  remote that was only sent to the wrong way. Only one reader thread runs at a time: one
  started while another is still letting go of its remotes waits for it.
- **macOS** (`darwin.rs`): the remotes are found, connected and talked to with the system's
  own Bluetooth calls (IOBluetooth), as Dolphin's macOS build does (`WiimoteReal/IOdarwin.mm`):
  devices named `Nintendo RVL-CNT-01` or `Nintendo RVL-CNT-01-TR` (not the Balance Board's
  `RVL-WBC-01`) are taken from a search (`IOBluetoothDeviceInquiry`, 2 s, every 3 s while a
  remote is wanted, every 10 s while another is connected, as a search takes the radio's time
  from it) and from the paired devices (`IOBluetoothDevice pairedDevices`; one that does not
  answer is tried after 2 s, then twice as long each time up to 30 s, and the log tells of the
  first four tries). The connection is opened with `openConnection:` (asynchronous, so a page
  that times out does not hold up a remote being read), then the two channels of a HID device
  with `openL2CAPChannelSync`, the control channel (PSM 0x11) and the interrupt channel (PSM
  0x13), each retained as Dolphin retains it. Reports go out on the interrupt channel after
  0xA2 (a HID DATA transaction, output) with `writeAsync`, the bytes kept until the system says
  it has passed them on, and come in after 0xA1 (input) through the channel delegate's
  `l2capChannelData:data:length:`. IOBluetooth calls the delegate on the run loop of the thread
  that opened the channel, so one thread of its own (`sb4-wii-bluetooth`) does all of it: it
  runs its `CFRunLoop` 4 ms at a time and, between, carries out what the reader thread asked
  (look, send, let go) through a channel; each remote's reports go to the reader thread through
  a channel of its own, which the reader thread waits on as it waits on a HID device, so
  `link.rs` polls it as it polls any other. A remote is listed for the reader thread only once
  both channels are open. A remote the system has connected as a HID device of its own (paired
  in System Settings) is not opened this way: SDL's list, asked beside it, has it. macOS ends a
  program that uses Bluetooth without `NSBluetoothAlwaysUsageDescription` in its app's
  `Info.plist`, which `sb4 app` now writes (`tools/sb4/src/bundle.rs`); this way is tried only
  when the program's own bundle has that key (FaceShip.app), or with `SB4_WII_BLUETOOTH=1` (a
  program run from a terminal is judged by the terminal's app). Its `[input] Bluetooth:` lines
  say how far each try got: a search started and what it found, a remote found and whether it
  was paired or searched for, the connection opened or the system's code (an IOReturn by name,
  or the Bluetooth controller's error number, such as 4 for a page timeout), each channel
  opened or not, the first report read, a channel closed. Nothing new is downloaded:
  IOBluetooth is the system's, and `objc2` 0.5 was in the workspace already.
- **Linux, and beside Bluetooth on macOS**, SDL 3's HID functions (`sdl.rs`, `Hid`) list,
  read and send, at each report's own length. SDL's own Wii driver is kept off (`SDL_JOYSTICK_HIDAPI_WII` = 0), and a
  remote that a system shows as a gamepad too is left out of the gamepads while remotes are
  read. A Balance Board and a Wii U Pro Controller, which answer as remotes do, are left alone.
- **The log** (`[input]` lines) says how far each try gets, for reports from people who have a
  remote: how many remotes the system lists, a device that would not open and the system's
  number for why, a report that could not be sent, a remote that did not answer and which way
  it was asked, "real Wii Remote 1 with a Nunchuk is read" with the way that worked, and its
  going. A device that never answers is told of four times and then tried in silence.
- **What the game is given**: the same records as from a keyboard (`kpad.rs`), with the
  remote's own acceleration in them, at the library's 200 a second (the remote reports about
  100; the records between two reports lie between them). The library's axes are the remote's
  own turned about: (x, y, z) = (-left, -up, towards the plug), which is what the game's own
  reader of the vector undoes (`tilt.rs`: flat reads (0, 0, 1) there, on end (0, -1, 0), and a
  tilt to the right is +x, the game's own numbers), and what the console's library does
  (`read_kpad_acc`, as a reviewer read it in a decompiled copy; the Nunchuk's the same). An
  axis says at most 3.4 g, the Nunchuk's 2.1, as there. The library's optional turning of the
  Nunchuk's acceleration by a fixed angle is not applied. So a shake is a shake, and the Star Ball
  and Fluzzard read the remote's own tilt: the stick's stand-in for it (`hle_core_pad_
  acceleration`) steps aside while the records are a real remote's. A key or gamepad button
  bound to the shake still shakes, added on top.
- **The pointer** (`Pointer::aim`): the two lights furthest apart are the bar's ends; which is
  the left one is told by the accelerometer's roll, so the remote points true held on its side
  or upside down. One light stands for two for a tenth of a second. The middle of the two,
  mirrored across, is the pointer: a turn of 6.7 degrees takes it from the picture's middle to
  its upper or lower edge at speed 1 (`wii_remote_sensitivity`, 0.5 to 2), and as far across
  the screen sideways for pictures from square to 2.4 times as wide as high (so about 12
  degrees to a side edge at 16:9; a wider picture is pointed across as one of 2.4, so that the
  camera does not lose the bar before the edge). These numbers are worked out from the
  camera's sight, not felt with a remote; the console's own library counts about 12.9 degrees
  to the picture's edge both ways, so there the pointer crosses the picture's height more
  slowly than its width, where here a turn moves it as far on the screen either way. The
  speed setting covers the difference. The bar's place (`sensor_bar`, below or above) is
  one half picture up or down. A small move is followed by a part, a large one whole, against
  a hand's tremble. Off the bar's sight the pointer is off the screen, as on the console.
- **Beside the other devices** (`Host::with_real`): keys and gamepads go on counting. The
  remote has the pointer (with the pointer setting on Automatic) from when it sees the bar
  until the mouse or the right stick moves the pointer while it sees none. Its own movement
  is used while it is in the hand: moved, pointed somewhere else or used within 5 s, or after
  whatever else was touched last. A remote left lying while a gamepad is played is not: the game gets a remote
  at rest and the stick tilts as before, and its motor stays off. When one takes over from the
  other, the step between the made-up acceleration and the real one fades over 100 samples
  (`CARRY_SAMPLES`), so a remote picked up or put down is never a swing (the game compares
  samples 20 apart for 1 g), while a real shake passes whole. The game's own pictures are the
  prompts while the remote is what is played on. Its + Control Pad, A and B work the port's
  menus, and its Home button, held a moment as both sticks are on a gamepad, opens them. If it
  goes away while it is being played on (used within those 5 s), the game is paused.
- **Second player**: `co_star = "wii_remote"` ("Wii Remote 2"): the second remote found
  is that player's, with its pointer, A, B and its own shake, and shows the second light.
- **Battery**: the game's own battery question (`WPADGetInfoAsync`) is answered with the
  remote's: a level of 0 to 4 counted from its battery byte (the steps are this port's guess,
  not the console library's), and low when the remote's own low flag is set or the level is 0.
  The Controls page shows the level.
- **What is checked**: 33 tests with no device: every report sent and read byte for byte
  (Dolphin's own first write to an extension among them), a simulated remote that answers as
  the documents say (alone, with a Nunchuk plugged in at the start or later, with something
  that is not a Nunchuk, deaf, falling silent), the pointer's geometry (both bar places, a
  rolled remote, one light, a glint between the lights), the records (interpolation, the
  hand-over without a swing, a real shake coming through) and the input host (pointer
  hand-over, a remote left lying, menus, second player), what the thread decides (which way
  next, how long to wait) and the Windows calls that send and read, tried on a file in place
  of a remote (a report arrives at exactly its own length). Five Sonnet reviewers then read it
  against WiiBrew, Dolphin, SDL's headers and a decompiled copy of the console's library
  (`KPAD.c`), each finding checked by a second: the report bytes and the axes held, and what
  they found was put right (the horizon's sign, the library's limits on an axis, an extension
  that does not answer at once, the pointer and the pause with a second player's mouse or an
  unused remote, the gamepad list when a remote cannot be opened, one start of SDL at a time).
  On this computer the Windows calls were run on its real devices, with nothing sent to any:
  nine listed with their paths, each opened as a remote is, eight that said nothing waited
  for twice and let go of with a read under way, and one that was talking read; SDL's list,
  open, read and close likewise (15 listed). The game was run with the setting on and no
  remote. The macOS Bluetooth way (written on 19 Dec 2026 on a Mac with no remote, and not
  run in the game or the app there) has 8 tests of its own, none of which asks anything of
  Bluetooth: the 0xA2 and 0xA1 framing, the names taken and not (the Balance Board, the Wii U
  Pro Controller), a remote's path told from SDL's, the system's codes in words, the waits
  after a connection that does not open, no Bluetooth outside the app unless asked, every
  IOBluetooth call checked against the method types of the framework's own classes (the
  delegate's methods against its L2CAP delegate protocol, which the runtime has, and against
  the headers' types), and the hand-off, with stand-ins for IOBluetooth's channels: the
  delegate is told of a packet as IOBluetooth tells it, the session's status question goes on
  the interrupt channel after 0xA2, the remote's answer reaches the session without its 0xA1
  and the session goes on to the player's light, a handshake on the control channel is passed
  over, and a closed channel closes both channels and the connection and tells the reader that
  the remote is not there.
- **What is not**: nothing was tried with a real remote here. Players have since done so on
  Windows: a remote and Nunchuk were played with on 1.1.3 (issues 38 and 52, 21 Dec 2026), paired
  with WiinUSoft, a program for that. So the system's calls find, read and send to one; which of the
  two lists named it is not known, nor how the pointer and the shakes compare with the console's.
  They ask for the pairing to be done here, as Dolphin does it: not written. On macOS, everything of the Bluetooth way past its unit tests: whether
  a current macOS lets a program open a remote's two channels itself (Dolphin's macOS build
  does it, and the log gives the system's code where it is refused), whether a search finds a
  remote whose lights blink, whether a paired remote that is not connected answers a page, the
  permission prompt and the app's being ended without the `Info.plist` key, and how a search
  every 10 s affects a remote being played. The
  pointer's feel and its speed's default; pointing with the remote rolled past 45 degrees
  (which of the two lights is the left one is then told by the roll, with the bar turning in
  the camera's picture the way libogc and Dolphin have it); the hand's tremble against the
  0.1 g that counts as moved; third-party remotes, whose accelerometer numbers and Nunchuk
  answers differ; the checksum of the calibration block, which is not asked for (the numbers
  are taken when they are an accelerometer's). On Linux the kernel's `hid-wiimote` driver
  owns a paired remote and sets its report mode itself: the watchdog here says the mode again
  when its own report stops, and the device (`hidraw`) must be readable by the player, which
  it is not by default. Not done: the remote's speaker (the game's
  remote sounds play through the computer as before), the Classic Controller, MotionPlus,
  pairing from the game, and switching the remote off when the game ends (hold its power
  button).

### The default layouts, and why

Every action has a main binding and an alternate, on each device (`crates/settings/src/
bindings.rs`). What changed from the first layouts, with the reason:

| Action | Keyboard and mouse | Gamepad (Xbox / PlayStation names; a Switch pad's go by position) |
|---|---|---|
| Move | W A S D; the arrow keys | Left stick |
| Jump (A) | Space; Enter | A / Cross; RB / R1 |
| Star bits, Yoshi's tongue (B) | Left click; Backspace | RT / R2; B / Circle |
| Spin (shake) | Right click; E | X / Square; Y / Triangle |
| Crouch (Z) | Left Shift; Left Ctrl | LT / L2 |
| Camera behind Mario (C) | C; middle click | LB / L1 |
| Camera left, right (D-pad) | Z, X | D-pad |
| Look around, camera back (D-pad up, down) | R, F | D-pad |
| Pause (+) | Esc | Menu / Options |
| Minus | Tab | not bound (View / Create opens the port's menu) |
| 1, 2 | 1, 2 | not bound (the left stick's click is fast-forward, held) |
| Pointer | the mouse | Right stick; its click re-centres |

- **Pause on Esc** (was Enter): where a PC player looks for it. F2, F3 and Alt+F4 are the
  port's own and no default uses them.
- **View opens the port's menu** (settings version 6; was −): − pauses as + does, so View and
  Menu were two pause buttons, and the menu took both sticks held in. View, while nothing is
  bound to it, now opens and closes the menu at once; a version 5 file's − on View, the old
  default, is taken off it, and a − put elsewhere stays.
- **The camera on Z, X, R, F** (was the arrow keys): the right hand is on the mouse, which
  points, so the camera has to be under the left one, beside WASD and C.
- **The arrow keys move, Enter is A, Backspace is B** (alternates): the game's menus and the
  walk to a level can be done from the keyboard alone, and B goes back in the game's menus as
  Backspace does in the port's.
- **E spins, Left Ctrl crouches** (alternates): the spin is the most used move after the jump
  and should not hang on a mouse button alone.
- **The gamepad after the game's own release for a gamepad**: two buttons jump and two spin,
  the triggers crouch and shoot. Y and B were the 1 and 2 buttons before, which the game does
  not use with one player: none of its 1,807 English messages shows either. They stay
  bindable, and unbound on the pad.
- **B / Circle is B**: it shoots, and it is the button the game's menus go back with. The
  trigger is the main binding, so that is what prompts show ("RT Back" in a menu, "RT" where
  star bits are taught); swapped in the Controls page, they show B instead.
- **RB / R1 is A as well**: with the right thumb on the stick that points, it is the only
  way to hold A on what the pointer is over, which Pull Stars need.
- **Pointer `auto`** (was `mouse`): a gamepad player had no pointer until they found the
  setting. See above.
- **Dead zones 20%** (were 15%): a worn stick rests further out than 15% (XInput's own advice
  is 24% and 27%), and a drifting stick walks Mario and pushes the pointer. The travel beyond
  is rescaled, so nothing is lost at the rim.
- **Trigger threshold 35%** (was 50%): star bits are shot by tapping the trigger.

The Controls page (launcher and F2 menu) lists the actions by what they do, each with the
game's picture of the Wii control it is, and four fields: the keyboard's two and the gamepad's
two, named as the connected pad names them (A or Cross). An input taken for one action leaves
the action that had it, and a message says which and whether that action has another input
left; under the table a line names any action nothing does. Each device has its own reset.
"Swap A and B", under the gamepad's columns, swaps the pad's bottom and right face buttons
wherever they are bound (`sb4_settings::swap_face_buttons`): on a Switch pad, whose A is on
the right, the A button then jumps as the Wii Remote's A does, and the prompts say A. Pressed
again, they go back.
F2, F3 and F4 are not taken as bindings (the prompt says so and waits for another key).

## Phase 6: what exists (audio)

At boot the game uploads its audio program to the DSP. Its hash (`d643001f`, by Dolphin's
"HashEctor") marks it as Nintendo's "DAC" program in the version Super Mario Galaxy 1 and 2 use
(samples in main memory, six mixing channels per voice). `crates/audio` runs it at a high level,
ported from Dolphin's `Zelda.cpp` (GPL-2.0-or-later).

- **Mail protocol** (`dac/mod.rs`): command batches acknowledged with a sync mail each; a render
  command mixes 0x50-sample frames (seven per command here) as the game releases each group of
  16 voices, acknowledges every frame, then sends "frame end" and waits for "continue". The
  mailbox raises the DSP interrupt the way Dolphin's does.
- **Voices** (`dac/renderer.rs`, `dac/decode.rs`, `dac/vpb.rs`): 64 voice blocks in main
  memory. Sources: 4-bit and 2-bit ADPCM (AFC), PCM8 and PCM16 from the game's audio area in
  MEM2, with loops, and the program's own square, saw and pattern waves. Resampling through the
  game's 4-tap filter table, optional low-pass and biquad filters, volume ramps into six mixing
  buffers per voice or the positional (Dolby) path, and the fade on an end request.
- **Mixes**: front, back and reverb buffers; four reverb blocks with delay lines in main memory
  and 8-tap filters, returned into the front mix; the output volume; the result goes to the
  game's left and right buffers, which the game interleaves for the audio interface.
- **Audio DMA** (`crates/hw/src/dsp.rs`, `bus.rs`): when a buffer starts (560 samples, 17.5 ms
  at 32 kHz) its samples go to the host and the DSP's audio interrupt lets the game queue the
  next one; the blocks-left register counts down in real time.
- **Output** (`crates/audio/src/output.rs`, `wasapi.rs`): WASAPI shared mode on its own thread,
  event driven, 32-bit float stereo at the device's own rate with a 20 ms buffer. A queue of
  about 40 ms (more where the device asks for much at once: at least what it asks for, a block
  and 10 ms; on Linux, SDL asking for 1024 frames at 44.1 kHz, about 51 ms, which ended the
  "arrived late" gaps every few seconds on the Ally X; a request larger than usual, as WASAPI's
  whole buffer after its thread was held up, is forgotten over some seconds, and no more than
  100 ms of one counts) absorbs the 17.5 ms bursts, and playback leans up to 0.5 % faster or slower to
  keep that queue level, so the console's clock and the device's never meet in a gap. Sound the
  game has made is not thrown away to keep the delay short: where the device was away (its
  thread not run for a while, the stream lost and opened again) the sound made meanwhile waits
  in the queue, up to a second of it, and is caught up with afterwards (stretches of silence
  in it are cut out first, then it is played up to an eighth faster, 12.6 % with the queue's own lean, for about ten
  seconds for each second the device was away, until the delay is normal again). Before, a backlog of more than a quarter of a second was cut down to its
  newest 40 ms at once, which took the start off a sound that began while the device was away
  (measured under "Sound lost while the device is away" below). The
  launcher's master volume and output device apply (the default device if the named one is
  missing or does not take the sound). Every two seconds it looks, on a thread of its own, whether the
  sound belongs on another device, because another was made the system's default or the named one is
  back, and moves there; the old stream goes only once the new one plays. A device that is there but
  does not take the sound (in use on its own by another program, say) is let be for 30 s
  (`REFUSED_FOR`). With no device at all when the game starts, one is looked for until there is one.
  None of this has been tried with a device in hand yet. `--headless`, scripted runs and `--mute` play
  nothing; `--dump-audio` writes a WAV.
- **The device is kept awake** (`Awake`, 16 Dec): its player missed the first half second of the
  sound as Starship Mario loads. The sound the game makes is whole there, and its player listens
  through monitors on DisplayPort and HDMI and over S/PDIF, which commonly mute on a stream of
  nothing but zeros (a load is silent) and take about half a second to come back. A silence is now
  given a hiss of a step or two of a 16-bit sample, some 90 dB below full. Not heard to help yet:
  nothing here can listen to such a device.
- **Sounds over the game's** (`oneshot.rs`): the settings menu's interface sounds are short
  mono recordings, each played once: resampled to the device's rate (4-point cubic), added to
  both sides after the game's stream has been filled, at the sound's level times the effects
  volume times the master volume (a new gain is reached over about 10 ms), twelve at most at
  once. They take no part in the stream's pacing and play whether or not the game has sound
  queued. `--dump-audio`'s file gets them too, mixed at the game's rate, at the effects volume.
- **Music and effects volume** (`volumes.rs`, `hle_sound_mix` in `game/app/src/hooks.rs`): the
  DSP only sees voices of samples, and sequenced music and effects both play instrument
  samples there, so the two are told apart one level up, in the game's sound system (JAudio2).
  It has three kinds of sound, which are also the three sections of the game's sound table:
  sound effects (`SE_`, 5,525 of them: everything the player, enemies, objects and menus do,
  voices and ambience included), sequences (`BGM_` and `MBGM_`, 203: tunes played from
  instrument samples, the jingles among them) and streams (`STM_`, 94: the recorded tracks).
  Each frame it works out every playing sound's volume in one routine (80596440: the sound's
  own parameters, its kind's, and its fade level), called from one place for each kind. The
  hook multiplies the fade level by the music volume for sequences and streams and by the
  effects volume for sound effects, so the volume acts on the sound before anything is mixed,
  reverb sends included. Four sound effects are music by the game's own names and follow the
  music volume: the tune of the title screen and file select, which the game plays as two
  system sound effects (`SE_SY_LV_TITLE_BGM` and `..._RHYTHM`), and the two star jingles
  (`SE_SY_STAR_GET_JINGLE`, `SE_SY_GRAND_STAR_GET_JINGLE`). A new volume is reached in steps
  over about 100 ms, and the DSP ramps each voice from one of its frames to the next, so
  nothing clicks; at 100 % the hook changes nothing.

Checked with `--dump-audio` on a trip from the title screen through the file select and
Starship Mario into the first galaxy: every sound's number was in the section its call came from
(effects 0, sequences 1, streams 2); at full volumes the dump is the unchanged game's sample for
sample (over the title screen, where two runs can be lined up; later the effects fall on
different samples of the music from run to run, with or without the hook); with the music at 0
the title screen is silent and the effects remain, with the effects at 0 the music is the full
run's sample for sample and the stretches with effects alone are silent; a slider moved in the
menu moves the gain by at most 4 % from one 2.5 ms DSP frame to the next, and back at 100 % the
sound is the full run's again, sample for sample. The menu's sounds arrive in the dump as the
launcher's samples times the launcher's level times the effects volume, exact to a unit of the
last place.
- **The Wii Remote's speaker** (`game/app/src/remote.rs`, `crates/audio/src/speaker.rs`): the
  game mixes the sounds it sends only to the remote (menu clicks, star bits shot and caught,
  the pointer notice, spin hits; 41 waves of 16-bit PCM at 6000 Hz in
  `AudioRes/SpkRes/SpkRes.arc`) itself. An alarm every 6.7 ms mixes 40 samples for each remote
  with a sound running, encodes them with WENC to 20 bytes of 4-bit ADPCM and sends them with
  `WPADSendStreamData` once `WPADCanSendStreamData` allows it. The virtual remote on channel 0
  takes the game's `WPADControlSpeaker` commands (off, on, mute, unmute, play), answers each
  through its callback at the game's next controller read after 30 ms (100 ms for "on"), as
  the Bluetooth link would, and reports the speaker in the info reply. The 16-bit samples are
  taken in `WENCGetEncodeData`, just before they are encoded (the ADPCM is not decoded), and
  played at the speaker volume the console's settings hold (`BT.SPKV`, 88 of 127 by default).
  The host plays them (`speaker.rs`, a second input of the same stream) centred, at half the
  level the game sends, through a 64-point windowed sinc to the device's rate (the star bit
  shot and the coin are tones at 2.7 to 2.9 kHz of 3 kHz, which cubic interpolation turns to
  60 % of their level and noise); they start once 27 ms are queued (in a run the packets were up to 14 ms apart) and
  the queue never holds more than 80 ms. The effects and the master volume apply; `--dump-audio` also keeps
  what the game sends, at 6000 Hz with silence for the pauses, in the `.speaker.wav` file.

**Sound lost while the device is away** (the report: the first half second of the sound is missing
when Starship Mario loads, from the file select and back from a world map or a level, with path
tracing and FSR, where the drawing thread stalls at exactly that load). Everything up to the audio
interface was checked and is whole whatever the drawing does: with a tap on the DSP's voices, the
music's stream voices (PCM16 at ratio 0x0FFC, one for each side) start at the stream file's first
sample, with the same first frames in a raster run, a warm path-traced one and a path-traced one
with the driver's cache cold (a pipeline compiled for 1 to 2 s). The DSP runs in frames of its own
count, not the host's clock; a buffer the game did not queue in time is silence in its place and
what it queues late plays one slot later, nothing is overwritten. The one place where finished sound
was thrown away is the output's catch-up rule (more than a quarter of a second waiting was cut to
its newest 40 ms) and the two `drop_waiting` calls where the stream was lost or moved, and in
runs with the machine busy it did go off: 218, 416 and 434 ms of sound in two of six runs, in which
the thread that stood in for the device was not run for that long (those runs also wrote a lot of
log, which may have held it up). To see what that does to a
sound, a stand-in device (a debugging tap, not kept: the real feeder on a thread woken every 10 ms,
a 20 ms buffer, what it hands over written to a WAV) was kept from running for 400 ms every 6 s
from the eighth, along the title, file select and Starship Mario route, path tracing on, 100 s, three
runs each. Before: 6.3, 6.6 and 6.3 s of the game's sound thrown away, and at all 44 stalls that
could be matched against the DSP's own dump the device came back at the content 0.39 s on (all of
what was made while it was away but the newest 40 ms was gone). After: nothing thrown away (20,000
to 27,000 frames of silence cut), and at all 41 stalls the device came back at the content where
the stall began (0.01 to 0.04 s before it), played faster for some seconds (how fast and for how long: below; the match of the device's
first 100 ms with the dump is a weak one in some stalls, correlation 0.53 to 0.89 where the old
build's was 0.92 to 1.00, so the exact offsets are good to a few hundredths of a second only,
the direction is not in doubt). Without a
stall the device's sound is the game's as before (one run: 0.99 to 1.00 of its energy in each ten seconds,
no cut). The same on the way into a level (Yoshi Star, 140 s, 19 and 21 stalls): 8.7 s thrown away and
the device back at the content 0.38 to 0.41 s on before, nothing thrown away and back at the stall's
start after. The fix is in `output.rs` (catch up by cutting silence and leaning up to an eighth faster,
never by throwing sound away below a second's worth; tests `a_sound_that_starts_while_the_device_is_away_is_heard_from_its_first_sample`,
`silence_that_piled_up_is_cut_not_played_faster` and the others beside them) and `wasapi.rs` (a
lost or moved stream keeps the game's sound waiting). Not shown: that this is what the player's
half second is. The real WASAPI path was not run (every run here is muted), and with the stand-in
thread at the audio class's priority a cold-cache run had no wake-up later than 25 ms; what starves
the real thread on the player's machine at a load (a lock held by a preempted thread, a device
reset when the display mode changes) is not known. The 17.5 ms of silence put where the game
queued late (up to ten a minute in a loaded run) are as they were. What the catch-up costs in
pitch (test `music_is_caught_up_within_a_pitch_and_a_time_that_are_known`, continuous music with
the device away from the first second): the pitch goes up to 12.6 % (the eighth and the queue's own
lean of 0.5 %, 2 semitones) after any stall of 0.3 s or more, and stays more than 2 % up for 3.3 s
after 0.3 s away, 6.0 s after 0.6 s and 8.8 s after 0.9 s: about ten seconds for each second away.
It is the price of keeping the start of the sound; a gentler lean would take as much longer. Not
run: pausing and the star get fanfare with a stalled device, and a cold-cache run with stalls (the
tap that stood in for the device was removed from the commit); the feeder's rule does not look at
what the sound is, and the hush for a pause only scales what is played.

Checked against the game's own files: in a dumped run the title music (the stream
`AudioRes/Stream/SMG2_title_strm.ast`, PCM at 32 kHz) plays in order without skips, at the
resampling ratio the game sets (0x0FFC, 0.1 % slow, as on the console), and matches the file to
25–50 dB once aligned. There are no discontinuities at frame or buffer boundaries, and a
windowed run with sound logged no playback gaps.

## Fast-forward

Holding the fast-forward input runs the game several times faster: 2, 3, 4 (the default) or 8
times (Game page: Speed, and one input on the keyboard and one on the gamepad; the key is `` ` ``
to start with, the gamepad's the left stick's click, which no action has; in a headset the left
controller's stick held down). It needs to know nothing about the game: the guest's
clock runs that many times as fast (`sb4_runtime::clock::set_speed`), so the display's fields,
the alarms, the audio DMA and the time base all do, and the game plays cutscenes, text, star
dances and loading screens through at that speed, taking its input as usual.

- **The input** is not a Wii Remote action, so it is not in the bindings tables: `[input]
  fast_forward_key` and `fast_forward_button`, written as bindings are. The Game page's prompt
  for it (the Controls page's own, `Capture::fast_forward`) takes only an input no action has,
  and an action bound to it later takes it away, so one input still does one thing (a settings
  file in which an action already has fast-forward's input reads with fast-forward unbound:
  `InputSettings::keep_fast_forward_apart`). A settings file from before the gamepad had one
  (`fast_forward_button = ""`) keeps it unbound: an unbound button cannot be told from one the
  player cleared. A stick's click as the button counts only held on its own for 0.15 s
  (`sb4_input::StickAlone`): both sticks pressed together open the settings menu, and that
  press is never also fast-forward, whichever stick goes down first. In a headset the left
  controller's stick held down is fast-forward, guarded the same way against the press of
  both (Touch, Index, Windows Mixed Reality; a Vive wand's left trackpad click; the simple
  controller has none), and the 2 button, which the game does not use, has no input there; the
  keyboard and gamepad keep working beside it while the game's window on the desktop is the
  one in use. The window
  reads it every 5 ms (`Menu::fast_forward`; the gamepads only if a button is bound); it does
  nothing while the settings menu is open or the window is in the background.
- **Pictures**: every game frame is still drawn (the next may read its framebuffer copies),
  as it comes, without frames between; one is shown about sixty times a second (`Pace::fast`).
- If the game's last frame before it stops making any (a loading screen begins, the input is
  let go) was one of those not shown, it is shown once a frame is overdue (one 15 ms turn after
  its own). Not at its own turn: the game's next frame is then a few milliseconds away, and
  showing the last one again there drew every shown frame twice and left the title's frame
  rate at 0.
- **Sound** (`crates/audio/src/compress.rs`): the game makes several seconds of sound a
  second. As much of it is played as the time that passes takes, at its own pitch: of every
  stretch, the first 40 ms, each grain faded into the next over 8 ms, so nothing piles up in
  the queue and no join clicks; going in and out of fast-forward is joined the same way. The
  remote's speaker is silent meanwhile. `--dump-audio` still gets everything the game made.
- **Measured** (title screen, 1280x720): 240 game frames a second at 4x, each drawn once, with
  60 different ones shown 16.7 ms apart, no gap in the sound's playback, and 60 again
  afterwards; the same in a level (the Star Ball, Mario running), with the sound on. At 8x through the scripted opening (making
  a file, the story's 3D scenes) 345 to 455 a second on a machine busy with other work: where
  the game cannot make 480, it runs as fast as it can and nothing queues up.
- **Development aid**: `SB4_FAST=<from>-<to>,...` holds the input between those times, in
  seconds after the window opened.

## Text speed

Game page, `play.text_speed`: `normal`, `fast` (twice), `faster` (four times) or `instant`; it
changes at once, in the launcher's settings and in the F2 menu. How it was found and what it
does (`game/app/src/text.rs`, hook `text_appear` at 80466870):

- The talk balloon's per-frame update (80377950) plays the looping sound `SE_SY_LV_TALK_MESSAGE`
  while its text has not all appeared, and then calls its text former's update (8037d830, which
  walks the layout's text boxes: 8037d4a0). For a text box that is appearing, that calls one
  routine on the text's state (80466870): it adds one to a frame counter (`state + 8`), up to
  the frame the last letter has come by (`(a constant + letters x the delay per letter) / the
  fade's speed`, past the start). Each letter's opacity is worked out from that counter as the
  letter is drawn (804667a0), and "has all of it appeared" (80466900, which brings the A
  button's picture and lets a press turn the page) reads the same counter. The routine has one
  caller.
- The hook runs the game's routine 2 or 4 times a frame, or, for instant, until the counter
  stops moving. Nothing else is changed: the game's own code moves the counter, and whatever
  reads it sees a text that appeared sooner.
- Checked in runs of the opening (the Toads' balloons, the story's lines): with `-v` the log
  says when a text begins to appear and how far its first frame took it (1 frame of it at
  normal; all 10 of an 11-letter text's at instant); two runs frame for frame alike differ only
  inside the balloons, where a Toad's first line, 11 characters long, shows 8 of them at
  normal and all 11 at instant in the same frame. In a level too (Sky Station, the Luma's
  first lines): at instant the whole two lines and the A to go on are there as the balloon
  opens, where a run at normal shows only its first few words at the same moment. Not looked
  at: every other kind of text box in the game (signboards, the
  letters, the bank Toad), which either use the same routine and follow the setting, or do not appear
  letter by letter.

## Mods

`[game] mods` lists the mods turned on, folders in `mods/` beside the settings file, the first
winning where two replace the same file; `--mod <folder>` (given again for more) turns on
those instead, for a run. A mod is laid out as the root of an SD card for Riivolution, as
GameBanana's mods for the game come: `riivolution/*.xml` and the files they name, and maybe
`riivolution/config/SB4E.xml`, the choices made in Riivolution or Dolphin. Without that file
every option takes its first choice. It is `crates/hw/src/riivolution.rs` (the XML, after
twoxy's port of Dolphin's `RiivolutionParser.cpp`) and `crates/hw/src/mods.rs` (the disc).

- **The disc's files are never changed.** The game finds a file through the disc's file table
  (FST), which the disc's loader puts in memory: the file's place on the disc and its size. A
  replacing file may be larger, so each one gets a new place past the disc's last file, and
  the table the game gets says that place and its size; the disc drive reads it from the mod's
  folder. The names and the tree stay as they are.
- **What is applied:** `<file>` and `<folder>` patches that replace whole files the disc has
  (paths compared without case, as Riivolution does; a `disc` without a leading `/` names the
  first file of that name anywhere, as Dolphin's `ApplyFilePatchToFST` does), or add ones it
  does not have (`create`, for a path from the disc's root, as Dolphin does: a new file gets an
  entry of its own in the table); `<memory>` patches, written into the game's memory before it
  starts (`write_mod_memory` in `game/app/src/main.rs`; code they change runs from memory in
  the interpreter of `crates/interp`, the game's program being native code here, not the
  disc's); and `<savegame>`, a save of the mod's own in its
  folder (a later mod with one of its own is skipped). **What is not, said in the log as
  `[mods] not applied: …`:** parts of a file (`offset`, `fileoffset`, `length`), a whole
  `main.dol` and Ocarina hooks; also a file missing from the mod, a disc path the disc lacks, a
  patch whose `root` leaves the mod (skipped) and a file past the disc's 16 GiB (skipped). A path
  that would leave the mod's folder is refused.
- **Faceship's own readers of the game's files** (texts, title bar, the headset's room,
  `--stage`) ask `sb4_disc::replaced`, so they read what the game reads.
- **The launcher's Mods screen** (`launcher/src/mods_page.rs`, Home's fifth line, `--page
  mods`): the folders in `mods/`, each switched on or off for the game's next start (the one
  turned on first wins), the mods folder opened, and GameBanana's list of the game's mods
  (`gamebanana.rs`, its public `apiv11`, game 6867; `--page gamebanana`, `gamebanana:<id>`).
  Each row has the mod's picture, who made it, its kind and version, likes, views and when it
  was updated, and Install; a click on the row opens the mod's page: its pictures (Left and
  Right choose one), what its page says, its files (each installable by itself, or saying why
  not), where else it is hosted, and its credits. Install downloads the first file that
  GameBanana's own scan calls clean (zip, 7z or rar, with an MD5, not a placeholder), from
  GameBanana's hosts only, checks its MD5, unpacks it (`mod_install.rs`: zip itself; 7z and rar
  by the system's own tar, which is libarchive's bsdtar on Windows 10 and later and macOS,
  else 7-Zip, unar or unrar, run with no window, from an empty folder, stopped past 4 GiB,
  50,000 files or 20 minutes; no names that leave the folder, no links) and installs each
  Riivolution root in it as a mod, turned on, with a `.gamebanana` note of where it came from.
  Pictures come on four threads, decoded by `image` (JPEG, PNG, WebP) at no more than 1280
  across. Rows cut by the panel's edges fade into it.
- **Loadouts**, the Mods screen's second item (`launcher/src/loadouts.rs` for what they do, with
  its tests; `loadouts_page.rs` for the view): Save as New keeps the mods turned on, in their
  order, as "Loadout N" (the first number free), renamed later, so a gamepad needs no keyboard.
  Save to is offered while the mods turned on are a changed copy of the loadout last used or
  saved since the launcher opened, and puts them in it. Use turns on exactly the loadout's mods
  that are installed, in its order, and names those that are not, which stay in the loadout.
  Rename types into the same box as GameBanana's search (`crates/look/src/ui/text_field.rs`);
  Remove asks first, with Keep It chosen. A line at the top of Installed says which loadout is in
  use, or that it was changed. A mod installed again is followed into its new folder in every
  loadout (`follow_reinstall`). How they are kept: *Launcher contract*, Loadouts.
- `[mods] N of the disc's files replaced by M mods` is said at start.

## Cutscene skip: looked for, not built

Fast-forward is what gets through cutscenes. A true skip was looked for in the game's code and
not found in a form that can be switched on safely:

- The `DemoSkip` column of the stages' `DemoObjInfo` tables is read by 8002d090 (true when it
  is above zero) into the demo executor (80136ad0, byte `+0x20`), and used in one place: when
  the demo ends (80136dac), it notes the demo as seen (`<object name><demo name>` into the
  game's flags, 800205b0). Of the 272 stage map archives' tables, 257 have the column and all
  of their rows (seven) have -1: no table demo uses it.
- What the game does skip is a demo the player has already seen, and only where the actor's own
  code asks (six callers of 80020600, the bosses' entrances): if `<object><demo>` is noted as
  seen (80020690), the director goes into a skip mode (its byte `+0x13`), the screen wipes, and
  the actor's code puts everything where the demo would have left it. There is no press that
  asks for it and nothing that ends a demo part-way; each skippable demo has code written for
  being skipped. (801474a0 also skips table demos outright, but only in one stage,
  `PeachCastleGalaxy`, under a condition of the game's own, and never three it names.)
- So ending an arbitrary cutscene early would mean jumping the demo's time sheet to its end
  without the game's own code for it: cameras, actors and the flags a cutscene sets on its way
  would be left wherever they were. That would be a guess, and it is not built.
- Where to go on from, if it is wanted later: the director (80138110 returns it), the
  executor's start (80136de0) and end (80136d10), and the six actor callers of 80020600, whose
  skip path could be offered for a first viewing too (making 800249e0 say "seen"); that part
  uses only code the game runs itself, and would cover the bosses' entrances, not the story.

## Language

North America's disc has the game in English, French and Spanish (`LocalizeData/UsEnglish`,
`UsFrench`, `UsSpanish`: the message files, the fonts and a few layouts), and picks by the
console's language setting, which it asks the system configuration for once, as it starts
(`IPL.LNG` in `shared2/sys/SYSCONF`: 1 English, 3 French, 4 Spanish). The Game page of the
settings screen has the choice (`play.language`), in the launcher and in the F2 menu, where
it says that it changes at the next start (Restart Game does that). Its default is Automatic,
the system's language where the disc has it (`Language::system`, then `Region::language`):
French for French, Spanish for Spanish and the other languages of Spain (Catalan, Galician,
Basque), German, Italian, else English, and where the version lacks it, the one it starts in (a
German system plays North America's disc in English, Europe's in German). It is read once: on
Windows the user's display language, which the launcher and the game read at their start
(`sb4_look::read_system_language`, as the settings crate has no unsafe code); on macOS the first
preferred language; on Linux `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` or `LANG`. The row lists
Automatic first and says which it comes to with the version ("Automatic (Español)"). Settings
files from before version 5 had English written in them as the only default, so they take
Automatic; the other languages stay, and from version 5 so does a chosen English. Checked in
runs (North America's disc): `LANG=es_ES.UTF-8` gives the Spanish title, `de_DE.UTF-8` the
English one. The game program sets the
one byte in the configuration file at every start (`nand::set_language`; the rest of the
file, which may be a console's own, is left as it is, and the file is written whole or not at
all), where it used to be English from the day the file was first made. Checked in runs: with
`french` and `spanish` the game reads its files from `UsFrench` and `UsSpanish` and none from
`UsEnglish`, and the title, the file select and the opening's letter are in that language; so
are a level's galaxy and mission names and its dialogue (Sky Station, reached with `--stage
IslandFleetGalaxy`: "Galaxie de la Station stellaire", "Galaxia Jardines Siderales").

The launcher's and the F2 menu's own words follow the same setting. `sb4_look::words` has them
in the three languages, all of them the port's own (none of the game's text is in the
repository): each English text with its French and Spanish, about 800 in all, and `format!`
texts as templates whose values (`{}`, `{n}`) are kept and looked up too, one deep, so a line
like the save page's "1: 12 stars, ...   2: empty" is said piece by piece. Every text the look
draws, measures or wraps is said first (`Theme::say`; a wrapped or shortened line is kept as
said, not said again), so a page needs nothing of its own. The launcher says what is chosen at
once; the F2 menu, like the game, is in the language the game started in. The operating
system's file dialogs get their titles and filters said too (`words::say_in`). The fonts are
the language's own (`LocalizeData/UsFrench` and `UsSpanish`), which have every letter the
table uses (a test checks the table against the message font's 808 letters: no ◀▶, so stick
directions are arrows, "Stick G ←"); the title font has no accents, and a title it can't write
falls back to the text font. Texts built from English pieces ("is"/"are", "change"/"changes")
were made whole sentences, and the delete question's button says "Delete Save" (a bare "Delete"
is the key's name, "Suppr" on a French keyboard). The label column of a page is as wide as its
widest label in that language (from the frame before, up to half the page), and the launcher's
every-text-in-full sweep and the F2 menu's run in French and Spanish as well as English, at
every window size and shape: nothing is cut, shrunk or overlapped. Left in English: names
(devices, monitors, headsets, upscalers, the music's tracks), commit subjects, Git's and
Windows' own messages, and the sound roles in the list of what the launcher found.

## Discord status

While the game runs, the player's Discord can show that they play Super Mario Galaxy 2, the level and mission they are in, their stars and
their lives, and for how long. It is on by default (Game page, "Discord status", in the launcher's settings and the game's F2 menu, in the
three languages; switched in the menu it takes effect at once), and the launcher itself shows nothing.

- **The connection** is `crates/presence`, with no outside crates: Discord's local IPC (the named pipe `\\.\pipe\discord-ipc-0` to `9` on
  Windows; the socket `discord-ipc-0` to `9` in `XDG_RUNTIME_DIR`, `TMPDIR`, `TMP`, `TEMP`, `/tmp` and the Flatpak and Snap folders under them
  elsewhere), the handshake (opcode 0, `{"v":1,"client_id":...}`, answered by READY), `SET_ACTIVITY` frames (opcode 1), ping and pong (3 and 4) and
  close (2). It all runs on a thread named `discord`. `Presence::set` only stores the newest activity and returns: nothing the thread meets can
  slow the game. Every read and write has a time limit (Windows: overlapped I/O, cancelled on time; Unix: socket timeouts), so a Discord that
  hangs only keeps that thread. With nothing to show (the status switched off) it does not even connect: Discord is told nothing, not that the game runs. Discord absent, started later, closed or restarted is found again every five seconds, quietly. At most one
  update in four seconds (Discord allows five in twenty), the newest wins, an unchanged activity is not sent again. As the game ends the
  activity is cleared and the connection closed (waiting at most 0.6 s); if the game is killed, the end of the connection clears it.
- **What is sent**: type 0 (playing), `details`, `state`, the start time (in seconds, as Discord's own libraries send it), the large picture's key
  `game`, and the game's process number (`pid`, which Discord's own protocol asks for). Not the activity's name: Discord shows the application's.
  Nothing else: no user name, no file path. With the status off the game does not connect at all: `crates/presence` opens nothing until there is
  something to show, and switching it off clears what was shown and sends nothing more. Every text is made to fit what Discord takes before it is
  sent (`sb4_presence::fit`: control characters and line breaks become one space, at most 128 characters with an ellipsis, nothing under two
  characters), since Discord refuses a whole activity for one text too long or too short. `details` is the galaxy's name and the mission's, as the
  game's own message files say them in the language it is played in (`GalaxyName.msbt` and `ScenarioName.msbt` of `SystemMessage.arc`, read by
  `sb4_look::status`, a name on two lines made one, furigana never part of it). A Green Star's scenario has no name of its own in the message files:
  the game calls it `GreenStar1` to `3` by its place among the galaxy's Green Stars, which `ScenarioData.bcsv` of the stage's `Scenario.arc` says
  (`PowerStarType` is `Green`), so "Cosmic Cove Galaxy - Green Star 2". Where a message holds the player's name (a control code of group 5: "Comme un
  [name] dans l'eau"), Mario's is put in; other codes are dropped. Stages the game has no name for (the opening in Peach's castle, the credits, the
  Bowser scenes between galaxies) show "Super Mario Galaxy 2". For the hub it is the hub's name, as the language's own text calls it ("Starship
  Mario", "Vaisseau Mario", "Astronave Mario", "Raumschiff Mario", "星船マリオ", "瑪利歐星艦"; read from the end of the sentence of the ship's
  button on the world map, `Layout_GalaxySelect.msbt`, and the language's table where that is not there); for the title screen and the file select
  "In the menus" (in the language's words); for a world map "Starship Mario: World 3" (the hub's name, the world's name in the game's words; the
  eighth map, `WorldMap08Galaxy`, has no name in the game: just the hub's). `state` is "242 stars, 4 lives" (singular for one, in French and
  Spanish too; "Sterne"/"Leben", "stelle"/"vite", "スター 242、残機 4" and "星星 242，殘機 4": not "ライフ" and "生命", which the game's own text
  uses for the hearts); on the title screen and the file select, which have no counts, it is left out.
- **Where the game's facts come from** (`game/app/src/presence.rs`, run between two frames of the main loop once in half a second): the scene
  controller's record (`*(*(r13 - 0x657c) + 0x24)`: stage name at `+0x40`, scenario number at `+0x80`; the title screen and the file select are the
  stage `FileSelect`), `MR::isStageMarioFaceShip` (`80056a20`) for the hub, and the two functions the HUD's counters are filled by: the total of
  Power Stars (`80024d50`, the star counter's initial value) and the lives (`80023880`, the "PlayerLeft" counter's). Checked against what the
  game's counters show on screen, with the 100 % save (242 stars, 4 lives) and the early save (one star), in the hub and a level.
- **The Discord application**: `sb4_presence::APPLICATION_ID` is 1582909150076084306, an application of the project's own (the number is public,
  no secret); were it empty, the feature would be off (the Game page would say so) and nothing would start. `SB4_DISCORD_APP_ID` gives one for a test, and `SB4_DISCORD_IPC` the only place to connect to (a socket's
  path, a pipe's name) so that a test never reaches a real Discord. What Discord shows as the title ("Playing Super Mario Galaxy 2") is the
  application's name in the developer portal, so the application must be named "Super Mario Galaxy 2"; the port sends no `name` of its own (the
  plain IPC's documentation does not list one, and a field Discord does not know is a risk for no gain).
  How one is made (another application's number goes between the quotes of `APPLICATION_ID` in `crates/presence/src/lib.rs`), and what is set there:
  1. Open discord.com/developers/applications, sign in, "New Application", name it `Super Mario Galaxy 2`, accept the terms.
  2. On "General Information", copy the "Application ID" (a number of 17 to 19 digits).
  3. "Rich Presence", "Art Assets", "Add Image(s)": upload a square picture (at least 512 by 512; 1024 by 1024 is best) and give it the key
     `game` (exactly: `LARGE_IMAGE_KEY`). It may take a few minutes to show. The picture is uploaded to Discord, never put in the repository.
  4. Optional: "Rich Presence", "Visualizer" shows what the status looks like; a game must be running for Discord to show it for real.
- **Run against the stand-in** (the hub route, the 100 % save and the early one, English, French, Spanish): title and file select, the hub, a level
  with its mission, a world map ("Starship Mario: World 2"), the clearing and the close as the game ends; with no pipe at all and with a
  stand-in that hangs the game runs as before (exclusive, 60 s, same route: 3520 frames finished with the status off, 3577 with a hanging
  Discord). Walks run since, with a trace of what the game reported every half second: hub, level, the Power Star, back in the hub (the star count
  rose with the star, before the hub's scene, and the stand-in had "2 stars" while the level was still shown); hub, level, five deaths, game over,
  hub (lives 4, 3, 2, 1, 0, and 4 again in the hub); hub, world map; a French run; the 100 % save started from a bare storage folder holding only
  `GameData.bin`. While the scenario select is open the game holds -1 as the scenario: the galaxy alone is said. Not done: a real Discord (never
  connected to one), Linux and macOS (the code builds for both, with `cargo check --target`, but was run on neither), a Green Star seen in a running
  game (asked for scenario 5 of Cosmic Cove, the game started 2; the names are checked against the disc's data only), the pause menu's exit and the
  world map's way back to the hub (`--press +`, `--hold +:6` and `--press B` did nothing in four tries), coins giving a life, the F2 menu's switch
  seen in a running game (the switch off at the start and the off-and-on in the library are tested).
- **Tests**: `cargo test -p sb4-presence` runs against a stand-in Discord (`crates/presence/src/standin.rs`: a pipe server on Windows, a socket
  elsewhere) that checks the frames: handshake, activity, newest-wins, no repeat, ping, restart, late start, no Discord, a hanging one, the
  clearing as it ends. `cargo run -p sb4-presence --example standin -- <name> [hang] [log]` is the same as a program, for running the game
  against it (`SB4_DISCORD_APP_ID=1 SB4_DISCORD_IPC=<name>`).

## Button prompts

The game shows its controls as pictures of the Wii Remote and Nunchuk. With the prompt setting
(Controls page; `[input] prompts`) they become those of what is played on: `auto` (the
default) follows the device in use and its kind, `xbox`, `playstation`, `switch`, `steam`,
`keyboard` and `vr` fix them, `wii` leaves the game's own. A Nintendo Switch pad's buttons are named and drawn
by where they sit, as every pad's are: the bottom face button, which jumps by default, is its B,
the right one its A, with X at the top and Y on the left, L, ZL, R and ZR for the shoulders, and
its plus and minus drawn as a plus and a minus. Each prompt shows the input that does the thing under the
player's bindings: a rebound jump shows the new button, an action with only its alternate
left shows that, an action with nothing bound a question mark.

- **VR hand controllers** are a device like the others: played in a headset, the prompts and
  the settings menu's hints show their inputs (before anything is touched too, whatever else
  is connected), and a gamepad or the keyboard picked up takes over as between any two
  devices. Their inputs are not bindings, each does one thing (`crates/xr/src/controls.rs`),
  so what a prompt shows is fixed by the kind of controller (`sb4_settings::VrPad::shown`; a
  test in `crates/xr` holds the two tables together): Touch (X and Y, A and B), Index (A and B
  on both hands: the left ones are shown as LA and LB), Vive wands (trackpads, no lettered
  buttons), Windows Mixed Reality, and the simple controller. The kind is the OpenXR
  interaction profile the runtime says is current, asked for every 120 readings; until it
  says, and for a runtime that names one this does not know, Touch. Shown: the right hand's A
  for A and its trigger for B, the left trigger for Z and grip for C, the left stick, the
  right stick with an arrow on the side it is pushed to for the D-pad, the right stick's press
  for 1 (RS; the left one's is fast-forward, so 2 has none), X for minus and Y for plus, B for the spin where there is one, else the
  controller itself (a swing of the hand), which is also "on the Nunchuk" for the left hand.
  An input a kind does not have shows the question mark (a wand has nothing for 1 or minus).
  With the `vr` setting and no headset the pictures are Touch's. The launcher has no headset
  input, so its own hints show VR pictures only with that setting.

- **The pictures** (`crates/look/src/prompts.rs`) are built in code from the game's own art:
  the round button is the game's `-` button with its sign taken off (the dark texels well
  inside its outline, filled in from what is beside them), the key is its Z button, the
  trigger its B button, the stick and the D-pad its own (the D-pad's left and right arms are
  the game's lit up arm, turned). Letters come from the message font. Drawn as plain outlines:
  the four PlayStation shapes, the three lines, two windows and three rays of the menu
  buttons, a mouse with one button lit in the blue the game lights a D-pad arm with, a
  trackpad's ring (lit inside when pressed), the arrow beside a stick pushed one way, and a
  gamepad, a keyboard and a hand controller for "on the Nunchuk". Xbox and PlayStation face buttons carry their pads' colours (a Switch pad's are lettered plainly), toned
  down. With the HD texture pack everything is made the same way from the pack's copies of
  the two fonts, four times the size, so the prompts are as sharp as the glyphs beside them.
- **In the game** (`crates/render/src/prompts.rs`): the texture cache hands every texture it
  uploads that is one of the prompt textures to be painted over (`sb4_gx::texture::
  Replacements`), and the HD pack's copy of it is painted as it is loaded, at each of its
  levels down to the smallest. A prompt texture the pack has no copy of is painted at the
  game's own size; if the pack lacks a sheet of either font, all the art is built at the
  game's size and enlarged where a copy is painted. The textures are known by the keys the HD pack knows them by, computed from the
  player's files at start on a thread of its own; nothing about them is in the program. When
  the device in use, a binding or the setting changes, they are made again (a few textures,
  in the frame they are next drawn). Covered this way:
  - The picture font (`PictureFont.brfnt`), three of its four sheets: A, B, C, Z, 1, 2, +, -,
    the stick, the D-pad and its lit up and down arms, the Wii Remote and the Nunchuk. This
    is every button in the game's message text, tutorials, signboards and menus: 136 uses
    in its 1,807 English messages.
  - Layout pictures of one button: the A over someone to talk to and at the end of a page of
    text (`IconAButton`, its pressed picture too), the A on the pointer and on the sight
    (`MyPointerAButton`), the B on Yoshi's target (`MyPointerBButton`).
  - The card of a hand shaking the remote where the spin is taught (`SpinGuidance`, three
    pictures): the spin's button on the card's own blue.
  - The cards of a hand tilting the remote in Fluzzard's and the Star Ball's lessons
    (`TiltGuidance`, five pictures, `BallGuidance`, eight), as the stick steers both: the
    stick where the remote is held level or upright, the stick pushed the way the hand tilts
    (a pad's stick with the arrow a headset's has, a key, a headset's stick), and A where the
    thumb is on it. Which picture is which was read from the guides' own animations.
- **The game's text** (`crates/look/src/messages.rs`, `game/app/src/messages.rs`): with
  another kind of controller than the Wii's, the messages that speak of the remote in a way
  the others do not fit are handed to the game in a form for that controller, in each language
  of each version (America's English, French and Spanish; Europe's English, French, German,
  Italian and Spanish, and its Dutch folder, which is Europe's English text; Japan's Japanese;
  Asia's traditional Chinese). The game takes every message through one routine of its message
  library (`LMS_GetText`, 804df960, hooked in `game/sb4.cfg`); when the text it returns is one
  of those messages, the text for the controller in use is put in memory the game never uses
  (`sb4_hw::boot::PORT_MEMORY`, the top 256 KiB of MEM2) and handed back instead. The message
  files are never changed. Nothing of the game's text is in the program: the messages are
  found by archive, file and label, each checked for the number of remote pictures it
  should have (one that does not is left as it is and logged), and what changes is said by
  position (the n-th picture, the clause around it, the remote's name, words found by their
  letters, the words for the Nunchuk's stick) and filled with our own words, or the stick's or
  the pointer's picture. Japanese and Chinese are cut at their own marks (full-width marks,
  a row of middle dots), have no spaces and in Japanese furigana, which a change keeps
  whole and may make over new kanji. Lines are kept no wider than the message's widest (a
  letter more in Japanese and Chinese is let be, where a full-width letter is two wide; there
  they are broken at a space, after a mark, else between letters, never inside furigana's
  kanji) and a page at four lines at most. Text
  differs by kind only (a gamepad, the keyboard and mouse, a headset), as the pictures in it
  are painted per pad and binding:
  - Fluzzard and the Star Ball (8 messages: a signboard, the lessons, a tip): the stick for the
    remote, its tilt as a push forward, back or a let-go.
  - The pointer (3, among them the notice when it is off the screen): "with the right stick", "with
    the mouse" or "with the controller", the cursor's own picture where it is named.
  - Another controller for a second player (3): the word "controller" for the remote.
  - The batteries running low (2), the remote not answering (2, which also name the
    Nunchuk's stick) and Rock Mario's notice (1): the controller, the stick, the remote's name
    taken out (in English with the "the" before the shake's picture, which the game's other
    "shake [remote]" do without; Spanish keeps "agita el", as its others do). The port's remote
    never runs low or stops answering, so of these only Rock Mario's is seen.
  What each message says is in `crates/look/src/messages/table.rs`, one row a message with a
  field a language and what is different in Europe's English, French and Spanish: every
  message of every language of every version is changed or said to be fine as it is. Europe's differ from America's word for word (and "mando", "ratón" in its
  Spanish, "télécommande Wii" in its French); German, Italian, Japanese and Chinese name the
  remote beside the shake's picture in most of the messages that teach the spin, where the
  name is taken out (and the Nunchuk's name beside its picture in the signs on the camera and
  on getting off Yoshi). 46 messages are listed (24 in America's text, the rest only in the
  other versions' or only with a name beside the shake's picture); of the 14 more in America's
  text that have the shake's picture and no name, none needs a change. The tests read the
  files of the versions they are pointed at (`extracted/` in the checkout, and the folders
  named by the environment variable `FACESHIP_TEST_GAMES`, separated as `PATH` is) and
  say so when a message is missing, not as the table has it, or not listed; without files they
  check the table and the cutting only.
  `cargo run --release -p sb4-look --example messages -- <the game's folder>` prints every
  message as it is and for each kind of controller, with those fine as they are and those left
  as they are and why, from any version's files.
  `SB4_MESSAGE_DUMP=<file>` writes every message changed and what it says for each kind (it
  holds the game's text: keep it beside the game files, never in the repository); the log
  says how many messages have text for the controller and which were left as they are.
  Looked at in windowed runs: Fluzzard's lesson with each kind of pad, the keyboard, VR and
  `wii` in English, and with an Xbox pad in French and the keyboard in Spanish; the Star
  Ball's lesson and its cards with each of them in English; the race's signboard with the
  keyboard and an Xbox pad in English, a Switch pad in French and an Xbox pad in Spanish; the
  off-screen pointer notice with the mouse; Rock Mario's notice with an Xbox pad, the
  keyboard, VR and `wii` in English, a Switch pad in French and a PlayStation pad in Spanish.
  The rest (Starship Mario's three Lumas, which a save this early does not have yet, the
  castle's Toad in the opening, the second player's page) only in the message dump.
- **In the launcher and the F2 menu**: the hints at the foot (`page::button_hints`) show A and
  B, Cross and Circle, or Enter and Esc. Those are what work the port's menus, whatever the
  bindings; with `wii` they are the game's A and B.
- **Not covered**:
  - The Wii Remote's picture stands for the spin's input, since 28 of its 45 uses are "shake
    [remote]", and "shake" stays "shake" beside the button. The other 17 are rewritten (see
    *The game's text*).
  - The notice that the Nunchuk is not connected (`CONT_01`): the port's remote always has
    one, and there is nothing to say in its place.
  - The camera notice's D-pad (`CameraInfo`, which shows the camera's state rather than a
    button to press).
  - Text shown by a test stage of the game's own, never played.
- **Every version's fonts** (`cargo run --release -p sb4-look --example prompt_sheet -- <game folder> <out>`):
  the picture fonts of America's, Europe's, Japan's and Asia's discs have the same cells (36x35), glyphs and art, the
  sheets the prompts paint come out byte for byte the same in all eleven languages, and the layout pictures
  (`IconAButton`, the guidance cards) are the same files; only Asia's message font has its baseline a pixel higher.
  Looked at in Japan's game with Xbox prompts: the title's "Ⓐと[RT]をおしてください" sits on the line and as large as
  the text, and the file select's pointer notice reads in Japanese. Not looked at in a run: Asia's and Europe's
  games, the Star Ball's lesson and the second player's page.
- **French and Spanish** are painted the same way: their picture fonts are found by the same
  keys (ten prompt textures in each language, as in English). Looked at in runs of the opening
  in each language with the Xbox pictures: the title's prompt to press A and RT, in each
  language's own words, and the A at the end of a page of Peach's letter; in Sky Station the A that
  ends the Luma's first line of dialogue, the same painted picture in all three languages (the
  game's thinner Wii A with `wii`). Fluzzard's lesson and the race's signboard were looked at
  in all three languages with the rewritten text (see *The game's text*).
- **Development aid**: `sb4-launcher --dump-prompts <game folder> <out folder> [<pack folder>]`
  writes every prompt picture on one sheet, at the game's size and at the pack's.

### Still open in phase 6

- **A real Wii Remote** works for players on Windows (see *A real Wii Remote*) and is not yet tried
  with one on Linux or macOS. Pairing one from the launcher is asked for.
- **Tilt by a real motion sensor**: a PlayStation or Switch pad's lean tilts the remote (see
  *Tilt* above), not yet tried with a pad in hand, nor the turn of a headset's right hand
  with a headset on. The lessons' text and pictures show the stick (see *Button prompts*),
  which works beside the lean.
- **Distance** from the screen is fixed; the game uses it little.
- **PlayStation pads on real hardware**: read through SDL when `SDL3.dll` is beside the
  program, else through gilrs (as the launcher reads them, too, without `SDL3.dll`), and told from Xbox pads by Sony's
  vendor id (or SDL's own word); not tried with a pad in hand. Without SDL they do not rumble
  and their motion sensors and touchpad are not read (see *Motion and touchpad*).
- **Switch controllers** are read the same way and have their own names and prompts (see
  *Button prompts*); not tried with one in hand. Through gilrs a left and a right Joy-Con are
  two gamepads; SDL joins them into one by its own default.
- **Saves**: tried on 15 Dec in a copy of a save (`C:\dev\sb4-test\savecheck`): a new file
  begun from the file select was written to the copy's save (it changed, and the save as it was
  is kept beside the settings first), a second start showed the file, and the launcher's import
  question read the new file as "0 stars" with its time, in English and in French.
- **Surround** (the Audio page's *Speakers*: `[audio] speakers = "stereo" | "surround" |
  "pro_logic_ii"`, from the next start). The game reads the console's sound setting
  (`SCGetSoundMode`, 805e29a0) as its sound system starts (804c78e8) and hands it to the sound
  driver (`JASDriver::setOutputMode`, 805926a0; the mode is kept at 807d08e4). In mode 2 the
  driver works out how far behind the listener each sound is and the sound program mixes it
  into the back buffers (0x0F40 and 0x0CA0) by that much, and voices keep the back bus their
  mix names (bus 8, 0x0F40: in stereo it is moved to bus 11). Checked in Yoshi Star with Mario
  running about: the positional voices sit from 0x2C to 0x35 of 0x7F towards the back, the
  music stream at 0x16, and the back channels reach 8,000 of 32,768. In stereo the driver puts
  every voice at 0, in front (it reads how far behind only in mode 2, 8058f584), and on the
  file select nothing is behind in either mode. The
  console is set to surround for both surround choices (`IPL.SND` = 2; `nand::set_sound` at
  every start, stereo otherwise), and what the sound program would do with the back buffers at
  the end of its frame (fold them into its two outputs as Pro Logic II; how is not known, and
  Dolphin's port leaves the same step out) is done here in one of two ways, by the choice:
  - *Pro Logic II* encodes them into the two outputs with Dolby's published matrix (`dac/
    prologic.rs`): Lt = L − j(0.8718 BL + 0.4899 BR), Rt = R + j(0.4899 BL + 0.8718 BR), the
    quarter turn from a pair of all-pass chains 90° ± 0.7° apart from 20 Hz to 15.5 kHz at
    32 kHz, held at the ends of the range. For a receiver that decodes it. In the level the two
    channels' correlation goes from 0.75 (stereo) to 0.69, the out-of-phase back in them.
  - *Surround* sends them to the device's rear speakers. The program writes only its two
    outputs to memory, which the game's code interleaves into the audio interface's buffer, so
    the back samples go another way: the sound program keeps each frame's four channels, and as
    the audio interface starts a buffer, the back samples whose front ones are the buffer's
    are found (`dac/rear.rs`: the earliest place the fronts match exactly, checked on a few
    samples first) and go with it (4,092 of 4,096 buffers in the level; the four not found are
    the first, before the program has run). The stream is then four channels, front and the
    side pair (5.1 and 7.1 as Windows sets them up) or the back pair, where the device has
    speakers behind; on a stereo device (and in `--dump-audio`'s file), each back channel is
    added into the front one on its side at 0.71, as on a device that will not start a stream
    of those four channels (it is then opened again as two, and says so). Not heard on rear speakers here (the test
    machine's device is stereo).
- **Audio gaps**: with stereo, the back buffers are mixed (into nothing: the game puts no sound
  behind) and dropped, as in Dolphin. The reverb blocks also feed each
  other through buffer ids eight samples into the reverb buffers (0x0DC8, 0x0E28, 0x0E88,
  0x0EE8); where that lands against each block's own delay-line read is not known, so those
  feeds are dropped, as in Dolphin. (The sound follows the system default when that changes
  while the game runs: see *Output*.)

## VR theater mode

With VR on (the launcher's VR page, `[vr]` in the settings) and a headset's OpenXR runtime
present, the game is played on a big screen in a room made of the game's own models; without a
headset, or where the runtime's GPU cannot drive the window, it is played on the monitor as
usual.

- **Runtime** (`crates/xr`): loaded by `crates/xr/src/loader.rs` itself, without the Khronos
  loader. The manifest in `XR_RUNTIME_JSON` alone when it is set; otherwise a list, tried in turn
  until a runtime draws with Vulkan and sees a headset: the server chosen on the VR page (`[vr]
  server`), when it runs; on Windows the runtime the system names as active, unless it is a known
  server's that is not running (trying it would start that server), then those of Virtual
  Desktop, Meta Link and SteamVR, whichever run (from the system's available runtimes), the active
  one last when it was passed over; on Linux the running WiVRn, Monado or SteamVR (ALVR through
  it), each runtime read through its own process (a Flatpak's server registers none outside its
  sandbox: its manifest is found through `/proc/<pid>/exe` and the Flatpak's `app-path`), then the
  one the XDG `openxr/1` folders name as active (see *Linux*). What was tried and what was used is
  logged. The runtime makes the Vulkan device and paces the frames.
- **The screen**: the game in its own 16:9 (native ultrawide is off in VR), 1 to 8 m wide, 0.6 to
  6 m away, flat or curved by any amount on the Curve slider (0% flat to 100% round you: the
  screen's distance over its circle's radius, `[vr] curve_bend`), whose presets (Curve (Presets):
  Flat, Slight, Curved, Strong, Around you) put it at their exact points; the preset nearest the
  slider is kept in `curve` for a build without it. Recentred in front of where the
  player looks (both grips held a second, or the launcher's Recenter). Each eye's resolution is the
  runtime's recommendation (`auto`) or a fixed size from the common per-eye sizes.
- **The room** (`crates/render/src/room.rs`): one of the seven world maps or Starship Mario, read
  from the player's copy of the game, lit with the stage's own lights, animated as the game animates
  them, and drawn as GX commands into a command stream of its own (so the HD texture pack applies).
  Every galaxy of a world map is shown open. Starship Mario is the room a new settings file starts
  with (`[vr] theme = "starship"`; a word the file has that is not a room reads as it too).
- **The seat** is where the player's head is when the view is put straight, and the screen stands
  straight ahead of it at eye height, hiding what is behind it. Each room has its own
  (`WORLD_SEATS`, `SHIP_SEAT`). A world map is a strip of galaxies about 400 m long and 60 m deep
  at the room's size: seen from its near side looking in, as the room first had it, the galaxies
  in view stood behind the screen, the rest were specks to the sides and nothing was behind the
  seat. Now each world's seat is among the galaxies and about level with them, where the most of
  them stand large to both sides of the screen, none behind it and none within three metres, and
  it faces a calm part of the sky (World 2's sun, World 3's nebula, World 4's swirl and World
  6's black hole are found by looking round). The seats were found by scoring every place and
  direction on a 4 m grid for that and picking from pictures of the best three of each world; a
  test (`every_seat_has_the_galaxies_round_the_screen_and_none_behind_it`) holds them to it. On
  Starship Mario the seat is on the ship itself, as the player asked: standing on the main deck
  (level at 2120 from the bow garden to the helm, by the ship's collision file; the eyes 1.6 m
  over it), on the path by the middle garden, facing across the ship to port. The screen stands
  against the open sky over the rail, Lubba is to its left seven metres off with the wheel beyond
  him, a Luma and the chimney to its right with the bow garden, the star list board and the tree
  behind. It was found as the worlds' seats were, over every level spot of the deck. At the helm
  facing the bow, where the seat first was, the screen hid the deck with its chimney and tree,
  Lubba stood over the seat and the wheel was at the player's back; a seat above the stern,
  looking over the whole deck as the game's camera does, the player turned down in the headset
  (they liked the worlds' seats). Starship Mario's new seat was judged on the headset-free preview.
  The room's stream starts from zeroed XF memory, so `sb4_j3d::feed::Picture::begin` loads the
  identity texture and post-transform matrices (`GX_IDENTITY`, `GX_PTIDENTITY`) that the game's
  `GXInit` would. On a world map the scenery all round is `WorldMapNNSky`: the world's suns, planets
  and galaxies as the game sets them round Starship Mario while the ship is in that world, made to
  be looked at in every direction from the middle (the Starship Mario theme uses World 1's). The map
  screen's own backdrop (`WorldMapNNModel` under the stars of `VR_GrandGalaxy`) is the same scenery
  built as a stage set for the map's camera, far off and facing one way: from a seat among the
  routes its textures are stretched into streaks, its sheets of cloud and bands of stars end in
  straight cuts behind the seat, and its largest pieces (World 6's black hole, World 4's swirl) fill
  the view. The room first drew both: everything was there twice, and two shells of deep space at
  almost one distance flickered against each other as the head moved. See-through shapes are drawn
  in the game's order (`sb4_j3d::feed::Picture`): the game never orders them by distance, each model
  draws its own in its material order whatever the view (many write depth and count on the layer
  drawn before them, and the artists name materials to set the order: `AWingMat`, `GalaxyMat`,
  `GlowMat`), and the sky is drawn whole before everything else. The room keeps that order inside a
  model and orders only whole models, far to near by their origins, since it is seen from every side
  and the game's one fixed order of models suits only its map camera. Ordered shape by shape by
  distance, as the room first had it, a model's layers swapped as the head moved: World 4's glow was
  drawn before the swirl it lies on and cut a flat disc with a hard rim out of it, the swirl's own
  rim turned hard, and a warp point's backing glow covered its swirl. Star gates are not placed, and
  that is the map as the room shows it: every world finished, each galaxy and route open, and an
  opened gate is gone from the map (its `Open.bck` ends with nothing). Placed waiting
  (`Standby.bck`), World S's first gate filled the view below the seat. Gates by the player's own
  save would need the room to read the save, and then the galaxies and routes too.
  The streaks overhead in World 1's sky (the Starship Mario theme's too, which is that sky) and round
  World 6's black hole are the skies as the game has them, a texture projected through the dome
  (texture matrix mode 8): the game's first-person view on Starship Mario shows the same when it
  looks up. World 2's pale beams are its sun's rays and World S's flat green its sky's own colour.
  A review of frames from a video of the theater named a straight horizontal cut across the top
  of a night sky on the game's screen, darker above it; it is not in the room previews, and in a
  window the opening's starry sky (the scene before the Star Festival, 1600x900, from a new file)
  darkens smoothly from the frame's soft top edge down, with no step between any two rows, so
  it was not found again and no change was made for it.
  A skinned model's normals are turned into model space for its pose before each picture and read
  from the room's memory in place of the file's (`Model::posed_normals`, as J3D skins normals on the
  CPU): the file keeps each normal in its joint's space, and a highlight mapped by the normals is
  looked up with one matrix for a whole shape, so with the file's own the hungry Lumas and Lubba
  broke into bands and patches wherever their joints are turned differently. For models that are not
  skinned, the texture matrices that follow the view or the model are made from each packet's first
  matrix, joint and all. Animations that are not motion but a list of looks of which the game shows
  one are held at that look (`Anims::held`): the dressing room's three ring colours (played, the
  ring flashed red and green 20 times a second) and a star bit's six colours (`StarPieceCC.bpk`, a
  material colour animation). A hungry Luma holds the game's star bit model on the two joints its
  model has for them, in the star bit's first two colours (which two the game picks is not in its
  files). Lubba waits as in the game, mouth shut (`Close.bva`) and eyes open (his texture pattern,
  `Meister.btp`; the model's eye material names the shut eye).
  The room's textures get every mip level down to one texel as they are uploaded, and its draws
  blend between them: the game shows most of them at one size and stores no smaller levels, and from
  a seat that turns, a sky's stars or clouds drawn smaller than their texels sparkled. Textures with
  painted mip levels are left as the game samples them; an HD copy brings its own levels down to one
  texel (pack recipe 4). A new room is read on a thread of its own, one at a time, and
  the old one stays until it is ready.
- **Controls**: the headset's controllers are a Wii Remote (right hand, pointing at the screen)
  and Nunchuk (left hand); the keyboard, mouse and gamepad keep working beside them. The right
  controller points whenever it aims at the screen, and the mouse or right stick points otherwise
  (`crates/xr/src/controls.rs` has the layout).
- **VR options in the game**: a page of the game's settings menu (see *Settings menu in the
  game*) that only a game played in a headset has; a normal game's menu never shows it. There
  F2, or both sticks pressed and held a moment (a gamepad's, or controllers with a click on
  both sticks: Touch, Index, Windows Mixed Reality; Vive wands and the simple controller,
  which have none, hold both menu buttons instead: a menu button there counts a tenth of a
  second late, so that two pressed together are neither plus for the game nor back),
  opens the menu on the headset's screen and in the window, on the VR page at the place: VR
  mode (from the next start), place, screen width (with the degrees of view it fills),
  distance, curve (the slider and its presets), position (recenter), resolution per eye and Reset This Page (the defaults,
  VR mode kept). The headset's controllers work it as the keys do (A or X selects, B, Y or a
  menu button goes back: from the page to the menu of pages, where the other pages are, then
  out; the menu button is what a Vive wand or a simple controller goes back with).
  Changes take effect at once and are written to the settings file as the menu's other
  changes are.
- **Development aids**: `cargo test -p sb4-render lists_every_rooms_pieces -- --ignored
  --nocapture` lists every room's seat and where each thing in it is, for working out a seat;
  `SB4_VR_PREVIEW=<theme>` with `--dump-frames` draws the room without a
  headset every two seconds from the seat, turned 30° further each time, as `room-NNNNNN.png`;
  `SB4_VR_PREVIEW_STEP=<degrees>[,<milliseconds>[,<first degrees>[,<pitch degrees>[,<half view
  degrees>]]]]` sets the turn between pictures, the time between them, the first turn, how far the
  eye looks up and half the view's width (50 unless given; less looks closer; small turns close
  together show what flickers as the head moves); `SB4_VR_PREVIEW_AT=<right>,<up>,<back>` puts the
  eye that many metres from the seat, to see one thing from where the game's own camera saw it;
  `SB4_ROOM_LIST=<theme> cargo test -p sb4-render lists_a_themes_shapes -- --ignored --nocapture`
  lists a theme's sky and backdrop shape by shape, with where each lies as seen from the seat;
  `SB4_VR_TRACE=<first>-<last>` traces the room's own frames in that range; `SB4_VR_MENU=1` opens
  the settings menu at the start as a headset has it (on the VR page), for frame dumps.
  `SB4_VR_EYE=<immersive|first_person>` with `--dump-frames` draws each dumped game frame once
  more as a headset's left eye would see it in that view, as `eye-NNNNNN.png` (the head as the
  room preview's; `SB4_VR_EYE_FOV=<left>,<right>,<up>,<down>` for a lens off centre,
  `SB4_VR_EYE_FADE=<0 to 1>` for part of a fade); `SB4_VR_TRACE_COVERS=1` lists each such
  frame's flat draws and which of them are taken for a fade or a wipe (`cover_draws`).
