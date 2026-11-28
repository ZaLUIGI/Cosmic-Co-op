# Galaxy2Coop roadmap

Target: one native launcher that needs only the player's own Super Mario Galaxy 2 (`SB4E01`): no Dolphin, and no game code or assets shipped. Current status and how to build are in the [README](README.md).

## Target architecture
- **CPU:** the retail `main.dol` runs under an x86-64 JIT (ARM64 later) with an interpreter fallback, translated on the player's machine. `tools/dol2cpp.py` stays a developer-only test oracle.
- **Memory:** 32-bit guest address space with MEM1 and MEM2 arenas.
- **Graphics:** GX handled at FIFO level, on SDL3 GPU (D3D12 now; Vulkan and Metal later), with an ubershader TEV.
- **Everything else:** hardware and IOS emulation, with native hooks by symbol name from the decomp's symbol map. The same hooks are the mod and co-op API, using the decomp's knowledge of `Game/`, `JSystem` and `nw4r`.
- **Legal line:** ships runtime, renderer, mods and the symbol map. Game code, assets, translations and caches stay on the player's machine.

Legend: `[x]` done, `[~]` partly done or in progress, `[ ]` not started.

## Milestone 1: Core runtime and extractor
- [~] `Galaxy2Coop.exe` first-boot extractor. Imports a Dolphin-extracted disc folder or an RVZ image (no decryption involved), and checks `main.dol`'s SHA-1.
  - RVZ needs Zstandard or no compression, and a full disc dump: an RVZ made from an NKit image has no readable partition.
  - ISO and WBFS are encrypted and need the Wii common key, which the project rule forbids handling, so they aren't supported. Convert them to RVZ in Dolphin.
- [x] 32-bit MEM1/MEM2 arena.
- [x] `dol2cpp.py` static lifter (selftest and smoke test pass).
- [x] OS and DVD boot: the retail OS and DVD code run over emulated IOS and `/dev/di`, through `main` and on to gameplay.

## Milestone 2: Graphics and optimization
- [~] Full-speed gameplay: benchmark, FIFO/MMIO cleanup, per-draw GX, JIT block linking, GX worker thread and frame limiter are done; native JIT coverage continues.
- [x] Native 16:9, 16:10 (Steam Deck), 21:9, 32:9 and any window shape (Settings > Aspect ratio). It goes through the game's own screen width (`MR::getScreenWidth`), which sets the camera, the 2D layouts and the pointer, plus its built-in 16:9 copies in ScreenUtil and the actor culling volume.
- [x] Internal resolution: Native up to 4x, or matching the window (adapts down when the game can't hold 60).
- [x] Vulkan renderer (Settings > Graphics API), with Direct3D 12 as fallback.
- [x] Edge-anchored HUD: the game anchors its HUD to the screen width itself, so the Star Bit counter and health meter sit in the corners, unstretched, at every shape.
- [~] 60/120/144/240 Hz visual interpolation: `calc()` stays at a deterministic 60 Hz, and only drawing is interpolated (camera and actor transforms). In progress at GX level.
- [x] Zero-stutter shaders: ubershader TEV while specialised TEV shaders compile in the background (cached on disk), and the ubershader pipelines cached across runs.
- [x] Indirect texturing (the Star Ball's glass, Star Bit highlights, warped skies).
- [x] LOD and shadow uncapper: Settings > Gameplay > Detail distance (High: 3x as far, Maximum: full models and shadows at every distance), through `LodCtrl` and `ShadowController`.
- [x] HD texture packs and custom models: PNG texture packs in `./mods/textures/` at any size, a texture dump in `./mods/textures_dump/` for their names, and `.arc` models in `./mods/ObjectData/` in place of the disc's. DDS isn't read.

## Milestone 3: Modern controls and save manager
- [~] SDL3 gamepad, mouse and keyboard mapped to Wii Remote and Nunchuk.
- [x] Rebindable keyboard keys and gamepad buttons (Settings > Controls, stored in settings.ini).
- [x] Input auto-switching with matching on-screen prompts: Settings > Gameplay > Button icons, Auto follows the last device used (Wii, Xbox, PlayStation, Switch, keyboard).
- [ ] Dedicated Spin button (`X`/`Square`/`RB`/right-click/`LShift`) with a cooldown indicator; no shake needed.
- [~] Star Pointer: mouse, right stick, and gyro aiming with `R3` recenter are done (gyro sensitivity and deadzone in settings.ini). Still to do: 1:1 raw input and Pull-Star/Grapple/enemy auto-aim.
- [x] Left-Stick/`WASD` override for Rolling Ball (`Tamakoro`) and Fluzzard (`tilt_stick_override=1`), and an option to skip their remote-tilt tutorials (`skip_ride_tutorials=1`).
- [x] Native save manager: `./saves/profile<N>` (`save_profile=N`), the last 5 backups of each profile's `GameData.bin` in `./saves/backups/`, and Dolphin `GameData.bin` import from `./saves/`. Profile 1 starts from the earlier `%APPDATA%` saves.

## Milestone 4: Single-player QoL
- [x] Cutscene skip: A or Start skips galaxy intros and boss intros, even the first time; holding Start fast-forwards other cutscenes and talks. Hold `B` for fast dialogue.
- [x] Character swap from the pause menu (the Character button, or 1 for Mario/Luigi): the stage starts again with the new character.
- [~] `./mods/` asset override loader: the disc-file override layer exists (`runtime/hle/disc_patch.*`) and needs a folder loader on top.
- [x] Optional "Odyssey mode": keep exploring after a Power Star (not a Grand Star); it is saved at once. Comet Medals count at once too (Medals count at once).
- [~] Comet modes: Settings > Gameplay > Comet mode plays any mission as Daredevil and/or Speedy (with a chosen time). Purple Coin, Cosmic Clone and Fast Foe need objects from their own missions; not done.
- [x] Star Bit bank up to 65,535 (Star Bit bank limit); optional Green Star radar chime.

## Milestone 5: Online co-op and cross-platform packaging
- [x] Phase 1, see each other: ENet sessions of 2–16 players by address (Host Co-op / Join Co-op on the main menu, `--host` / `--join` / `--name`), 4 channels, each player's state 60 times a second, puppets with the player's own model and pose (every character, costumes and Yoshi included), interpolated, with name tags. Checked with two copies on one PC.
- [x] Players who join mid-stage: shown by a spare Mario (posed from their skeleton) until the next stage.
- [x] A costume character picked mid-stage (or a player who joins as one): their own model made mid-stage by the others' games and shown at once (room in the stage's lists as it loads, the model made between frames and connected as the game connects what it places; 8 a stage, when memory allows).
- [x] Puppet draw cost: puppets drew what they don't show (spares far below the stage, models their player doesn't show now, hidden expressions and hand poses, puppets behind the camera) every frame through the CPU transform. Now hidden with the game's `MR::hideModel`, and hidden joints collapsed where they are: in Star Creek, 8,300 CPU-transformed draws a frame with one Mario teammate and 15,000 with a Peach one, now 480 (as alone); with Peach, GX parse 880 to 300 ms a second and the render thread 990 to 500.
- [x] Puppet faces drawn as Mario's (his materials, each player's expression); round shadows under puppets.
- [x] The character's HUD head icon in the name tags.
- [x] Toad's and Yoshi's colours sent, for the puppets and the tag icons.
- [x] Mario's animation (its BCK name, hashed) and frame in each state.
- [x] The other players' sounds from their puppets: voice (at their character's pitch), steps, jumps, spins, held sounds.
- [x] Mario's hands on puppets (their own models, in his poses); Cosmic Mario's puppet in his colours; every character checked (tools/coop_model_checkup.sh).
- [x] Yoshi's puppet: his eyes (his Blink.bva) and his hands (YoshiHandL / YoshiHandR, models of their own, in his colour).
- [x] Olive Yoshi (13 colours), every colour checked on puppets (tools/coop_yoshi_colours.sh); mouse left click B in play, A in menus.
- [x] Phase 1 checkpoint: see and hear each other (puppets, faces, hands, shadows, tags, colours, sounds), mid-stage joins, two-copy test tools (coop_loopback_test.sh, coop_model_checkup.sh, coop_yoshi_colours.sh).
- [x] Phase 2, shared world, step 1: the host's galaxy and scenario followed by everyone (Shared Campaign / Free Roam), a session save for guests, stage switches and Flip-Swap panels, Power Star appearance and collection (Shared clear / Race), a player list on `Tab` with warp-to-player (fast-forward moves off Tab).
- [x] Phase 2, step 2: deterministic actor ids from the placement data; coins, Comet Medals, 1-Ups, chips and common enemies defeated for everyone; late joiners get the stage's state (switches and defeated actors).
- [x] Phase 2, step 3: shared counters (coins and their healing, purple coins to 100, Silver Stars and star chips, for late joiners too) and enemy respawns.
- [~] Phase 2, step 4: bosses, the host's: its state (nerve, health, position) sent to the others on every change and 15 times a second, a guest's hits sent to the host, which applies them (Peewee Piranha first; data/coop_sync_bosses.txt). Done for Peewee Piranha; each other boss needs its line (states, parts, scenes).
- [x] Phase 2, step 5: player interaction (lobby: Off / Co-op / PvP): bounce off a teammate's head; PvP, a teammate's spin or ground pound nearby knocks you back. Puppets' dust and spin effects (not on yet: the game's emitter faulted when hosted by the local Mario; a puppet needs its own effect keeper).
- [x] Phase 2, step 6: spectate a teammate from the Tab list.
- [~] Phase 2, step 7: every boss in data/coop_sync_bosses.txt; teammates' dust and spin sparkles drawn by the port itself (3D billboards, not the game's effect system). Particles done; 15 bosses listed from the game's data (Bowser not yet), most not tried in play.
- [~] Phase 2, step 8: every boss hurt the way the game hurts it: a guest's hits decided by their own game (their fireball, rock, Spiny, coconut, position) and the outcome applied by the host (nerves, counters, parts); nested states, sub-actors and part actors in the table; Bowser's three fights, King Kaliente added. Tested with the guest's hits to the end: Sorbetti, Bowser (Lava Lair, Gravity Gauntlet), the Boomsday Machine, Prince Pikante, Digga-Leg, King Lakitu, Rollodillo, Bouldergeist, Bugaboom, Gobblegut, Glamdozer, Whomp King, Megahammer, King Kaliente, Dino Piranha; partly: Squizzard (phase 1 not completed), Bowser's Galaxy Generator (to the last battle), Major Burrows (states picked by index; into phase 2), Fiery Dino Piranha (to its third battle, both copies in step). To do: Whomp King's, Squizzard's and Major Burrows' second phases, Fiery Dino Piranha's and Bowser's last battles, end states that differ at the end of Gobblegut's and Peewee Piranha's runs, a real two-PC play test.
- [x] Phase 2, step 9: the bubble (as in Super Mario 3D World): a player who would die while a teammate is up loses a life and floats in a bubble a teammate's touch pops; too far, it's taken to the nearest teammate; with no one up, everyone starts the stage again. Every death is caught: the last health point and `forceKill` where they start (a hit at full health counted as a death before; found by two-copy tests with real damage), and the rest (black hole, sand, poison, freezing, a crush's delayed game over) at the game-over nerve itself; in the regression, 6 deaths (5 game overs, a fall), 6 pops, lives 4 to 1 on both copies.
- [x] Phase 2, step 10: enemies move where the host's do: moving enemies and launchers' shots (Bullet Bills, Banzai Bills, Torpedoes, Bob-omb launchers) send position, rotation and nerve, unreliable, 20 a second (shots 30), only while they move; the player nearest the host who sees one drives it, the others show it a few frames behind, smoothed, with their own AI held (but after their own hit). A guest's launcher fires when the host's does. 5 KB/s with 13 Paragoombas flying, at 120 ms / 3% loss too (protocol 16).
- [x] Phase 2, step 11: teammates' voices in their own voice: a Mario teammate sounds like Mario to a Luigi player and back (the other wave set's samples read from the disc's .aw files and decoded on the PC, no Wii memory), voice-pack characters with their clips, fading with distance.
- [x] Phase 3: playing over the internet: room codes (a small relay/matchmaker, tools/coop_relay: 6-character codes, UDP hole punching on the game's own ENet socket, and a relay for players who can't connect directly), Copy Code / paste in the lobby; IP:Port still works.
- [ ] Phase 3: bosses, host-owned (HP and phases), one boss at a time.
- [x] The puppets' effects (dust, sparkles): drawn by the port itself (phase 2, step 7).
- [x] Room codes, no port forwarding (phase 3: tools/coop_relay, hole punching, relay fallback). Steam invites not done.
- [~] Per-player character choice and nametags (done in phase 1); hat and overalls colours to do.
- [ ] Sync modes: Co-Op Campaign (shared switches, boss HP/Nerves, Stars), Speedrun/Race (per-player instancing, live split timer; Fluzzard races between the players, the game's `RaceManager` having one player slot), Lua-scriptable minigames (Hide-and-Seek, Tag/Shine Thief, Green Star Blitz).
- [x] Player interaction: Off, Co-op (head bounce), PvP (spin and ground-pound knockback) (phase 2, step 5).
- [x] Spectate another player (Tab list, phase 2 step 6).
- [ ] Builds: Windows, Linux (Steam Deck AppImage), macOS (ARM64 JIT and Metal).

## Needed, but not in any milestone above
- [x] **Audio:** native replacement for JAudio2's DSP program (AFC/PCM voices, mixing) to SDL3 audio.
- [x] **Audio effects:** reverb sends (the DSP's four FX lines), per-voice FIR/IIR filters and oscillator voices (Settings > Gameplay > Audio effects).
