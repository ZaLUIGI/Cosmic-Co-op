# FaceShip Launcher

The launcher for **FaceShip**, the PC recompilation of Super Mario Galaxy 2 (its North American, European, Japanese and Asian versions: `SB4E01`, `SB4P01`, `SB4J01`, `SB4W01`). It picks the game files, edits
every setting the runtime reads, rebinds controls, plays the game's music, and starts the game.
It writes `%APPDATA%\sb4-recomp\settings.toml`, on macOS
`~/Library/Application Support/sb4-recomp/settings.toml` (the schema is the `sb4-settings` crate
in `crates/settings`).

On macOS it is usually started as `FaceShip.app`, which `sb4 build` makes with the game beside
it. Run from the app, the game's saves are in `~/Library/Application Support/sb4-recomp/nand`
(not in the app), and the Game Files screen uses that folder. An app inside the checkout finds
the checkout, and an update makes the app again (an update whose app cannot be made fails, and
the old version is put back). An app moved elsewhere uses the game folder the settings name,
extracts a disc into `~/Library/Application Support/sb4-recomp/game-files`, and says that updates
need a checkout.

## Screens and navigation

The window has no Windows title bar: the game's picture of the player's ship, the launcher's
name and minimize / maximize / close buttons (the game's own marks) sit straight over the sky
at the top, with no band or line dividing them
from the rest. Drag along the top to move the window; double-click there to maximize; drag any
edge or corner to resize. On Windows 11 the window has rounded corners and a thin edge in
the blue of the sky. On macOS the window keeps the system's own close, minimize and zoom
buttons at the top left, over the sky, in place of the game's marks, and resizes as any Mac
window does.

Below it, the game's logo sits top left. A large menu in white lettering runs down the left:
the game's white select button, with its cyan glow round it, sits under the item the pointer
is on, or was last on: it stays there when the pointer leaves the menu, and the keys go on from
it. A screen that opens has it on the item chosen there last. On Settings
the open page's name stays gold while the button is on another item, and pointing at an item
does not turn the page: the keys or a click do. Game Files, Settings and Music open in a panel
to the right. Key hints along the bottom are the game's own button pictures. Home has no
panel: a small glass plate at the bottom right says whether the game can start and what is
playing.

Everything reacts to the pointer at once, with no easing. A short tick plays when the pointer
reaches another menu item or list line; other controls light up silently. Each sound waits a
moment before it can play again, and the tick keeps quiet right after a louder sound, so quick
movements never pile sounds up.

| Screen | Menu | Panel |
|---|---|---|
| Home | Play, Game Files, Settings, Music, Mods, Check for Updates, Quit | None: a glass plate at the bottom right with Installed or what is missing, and the music playing |
| Game Files | Game Folder, Disc Image, Common Key, Extract Disc, Reload Look, Import Save, Save Options, Change Version (where the game folder is of another version than the game was built for), Back. In the Android app: Import Game Bundle, Extract Disc Image, Reload Look, Import Save, Save Options, Graphics Driver, Licenses, Back | The three paths with Browse and Clear, what was read from the game, and "Save data": where the save is, when it was last written, its three files and its backups (on the two save items it comes first) |
| Settings | Display, Graphics, Audio, Controls, VR, Back | That page's settings, ending in "Reset This Page". Display has "FPS counter" (under Frame rate): Off, On (a frame-rate counter in the game's own lettering) or Dev (a panel with frame times, 1% lows, a graph, CPU, GPU and memory use); F3 in the game switches |
| Music | Shuffle, Music on/off, Back | The soundtrack in album order, each title the game has a recording of |
| Mods | Installed, Loadouts, GameBanana, Open Mods Folder, Back | Installed: each folder in `mods/` beside the settings file with an On/Off switch (`[game] mods`, read by the game at its next start), under a line saying which loadout is in use. Loadouts: the mods turned on saved by name (`launcher.loadouts`): Save as New names one by itself ("Loadout 1"), Save to puts a change into the loadout it was made to, and each has Use (exactly its mods, in its order; one not installed any more is left out and said), Rename and Remove (asked first). A mod installed again is followed into its new folder. GameBanana: the game's mods there, each with its picture, author, kind, likes, views and date, and Install; a click on a mod opens its page (pictures, description, files, credits). Install downloads the mod's file (zip, 7z or rar; only one GameBanana's scan calls clean, from its hosts, with its MD5), unpacks it and installs it, turned on |
| Updates | Check Now, Update Now, Check at Start, Install by Itself, Follow, HD Texture Pack, HD Pack, NVIDIA DLSS, Back | The version installed, the state of updating, the three settings, and what an update builds |

Keyboard and gamepad work everywhere: Up/Down (or the D-pad, or the right stick) move, Enter / Space
/ A (Cross) selects, Escape / Backspace / B (Circle) goes back. The hints at the foot show
the buttons of the device touched last (A and B, Cross and Circle, or Enter and Esc), or the
ones the Controls page's "Show buttons of" names; "Wii" shows the game's own A and B. On
Settings, Select steps into the page;
in a page, Left/Right change the focused row, Select flips switches and opens lists. On Home,
Back moves to Quit, and Back again quits.

Settings save themselves 0.6 s after the last change, and as the launcher closes; "Saved" and the game's check mark fade
in at the right of the page's title band.

The renderer is wgpu with **Vulkan only** (no Direct3D, OpenGL or fallback), as is the game.
On macOS, where wgpu has no Vulkan, it is Metal.
If no Vulkan driver is present the launcher says so, in a message box of the system's when it was
not started from a terminal, and exits.

## The same settings inside the game

F2 in the game (or a gamepad's View, or both sticks held a moment) opens this same Settings screen over the game:
the menu of pages, the open page in its window and the key hints are drawn by the same code
(`crates/look/src/settings.rs`), from the same game files, so it looks and works as it does
here. A normal game has Display, Graphics, Audio and Controls; the VR page is there only while
the game is played in a headset. In place of Back its menu begins with Resume, which closes it,
and ends in Quit Game, which asks first and then ends the game, back to the launcher.

It sounds the same too: the tick, select and back sounds are these same sounds of the game,
at the same levels, played over the game's own sound at the effects volume. Only the Audio
page's "Test effects" row with its "Play a Sound" button is left out there, where the game's
own sound is the test.

What the running game can change takes effect at once: the frame-rate cap, vsync, frame
interpolation, the FPS counter, the render resolution, anisotropic and texture filtering, HUD
placement, the master, music and effects volume, the output device, and every control setting
and binding. The monitor, the window size and the screen mode (size and refresh rate) follow a
moment after the last change. Window mode, aspect ratio, anti-aliasing, the upscaler and HD
textures apply the next time the game starts, and say so under the option in the game.
"Launcher music" is the launcher's own and is only saved there.

In the game the music volume acts on what the game itself plays as music (its sequenced and
streamed tracks and its jingles, and the title screen's tune) and the effects volume on every
other sound, voices, ambience and the Wii Remote's own sounds included; each is multiplied by the master volume, as here.

The game writes each change to the settings file at once, only the values changed. The
launcher looks at the file once a second and takes in every page the game changed (unless
that page has an unsaved change of its own here), so its next save does not put the old
values back.

## Everything on screen and everything you hear comes from the game

The launcher has **no artwork, fonts, shapes, sound effects or music of its own**, and no
stand-ins for them. All of it is read from the player's extracted game folder each time the
launcher starts, decoded in memory, and never copied or cached.

| What you see or hear | Where it comes from in the game files |
|---|---|
| All text | The game's message font (`LocalizeData/<language>/LayoutData/Font.arc`), mostly in one colour; the key hints along the bottom in a white gradient and the open Settings page's name in a gold one, each with an outline |
| Arrows and music notes | The message font's own characters |
| Key hints | The game's button picture font (`PictureFont.brfnt` in the same archive). For an Xbox pad, a PlayStation pad, the keyboard or VR hand controllers they are built in code on that font's own buttons, lettered with the message font (`crates/look/src/prompts.rs`): the one thing drawn rather than read, by decision, and still not stored anywhere |
| Title logo | The title layout (`LayoutData/TitleLogo.arc`): each picture placed where the layout file puts it |
| Ship beside "FaceShip Launcher", window and taskbar icon | The game's picture of the player's ship from its credits (`ObjectData/StaffRollDecorateFaceShip.arc`); without it the icon is the squarest solid picture of the title logo, and the title strip shows the name alone |
| Main backdrop | The world map skies of Worlds 1 to 6 and World S (`LayoutData/ResultMapBG.arc`), enlarged smoothly with a slow pan of its own (it does not follow the pointer); every 10 s another one, picked at random, fades in |
| Star field and glow over the skies | The title-screen sky model (`ObjectData/BeyondTitleSky.arc`) |
| Panels, dialogs, open drop-down lists, the stick rings | The system window (`LayoutData/SysInfoWindow.arc`, `MySysInfoWindow.tpl`): its white ring round a teal inside, over the same shape as a shadow. A panel has a white sheet across the middle, as the game's "Select an icon" window does; a dialog is the window all teal; an open drop-down list is a white sheet in a teal ring |
| Boxes that hold text (paths, lists, steppers, bindings, choices), list highlights, slider tracks, the scroll handle | The galaxy name plate (`LayoutData/GalaxyNamePlate.arc`, `MyFileNamePlate.tpl`), with its outline piece as the shadow and, on a lit box, as a teal edge |
| Buttons (Browse, Play a Sound and the like), the big menu's chosen item | The select button piece the game's pause menu and system windows use: white with a blue rim over a shadow, with the game's cyan shine while pointed at; the main action's fades to a deeper blue. Under the big menu's chosen item it sits in a glow of the same cyan |
| Short messages over the window | The talk balloon (`LayoutData/TalkBalloonStretch.arc`), white with dark text |
| Rules under headings, between choices, scroll tracks | The dotted line from the galaxy information window (`MyDotLine.tpl`) repeated |
| Scroll arrows | The Star Bit bank's up/down arrow (`LayoutData/StarPieceBank.arc`) |
| The mark on a list's chosen line, stepper arrows | The Mii-select arrow |
| Ticks and crosses | The game's own check and cross marks |
| Slider knobs, track markers | The power star |
| Minimize / maximize / close | The game's minus, square and cross marks |
| Flat fills, dimming | The solid filler texture the game stretches for its own fades |
| Pointer | The game's pointing hand, open or gripping, each with its own shadow |
| Tick / select / back / play sounds | The game's own menu sound effects, played from its sound bank, the tick at a sixth of full volume and select and back at a third |
| Music | Any of the game's streams (see below), with its own loop point |

The only things the launcher supplies are the words, the layout, and the colours the game's
pieces are tinted with. A complete game folder has every piece named here. If one is missing,
the launcher makes do with what it has: another of the game's pieces or fonts, plain letters
in the game's font, a flat colour, the system's own pointer or icon, or nothing.

Because of this the launcher cannot draw anything without the game. If it has no usable game
folder when it starts, it asks for one with the operating system's own message and folder
dialogs, and opens its window only once the game's font and button piece have been read.

Screenshots show game art, so none are kept in the repository.

## Music

The Music screen lists the soundtrack album's titles in the album's order, each paired with
the game's recording of it (`AudioRes/Stream/*.ast`); the pairings follow the game's own stage
table and the recordings' lengths. Titles are words the launcher supplies, like its other
text; what plays is always the game's recording. Titles the game has no recording for (music
it plays from notes, such as jingles and some bosses) are left out, so the list is numbered
without gaps. The chosen track is remembered (`launcher.music_track`); Shuffle
(`music_shuffle`) picks another when one ends.

## Updates

The Updates screen keeps the launcher and the game up to date from the project's GitHub page.
In a git checkout the launcher never talks to GitHub itself: it asks the **git program**, which
on the player's PC is signed in through its own credential manager (Git Credential Manager)
where it has to be, and what git can reach the launcher can reach. The launcher holds no
password or token and never opens a sign-in of its own; git is told never to ask
(`GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=never`), so a PC where git cannot reach the page gets
a plain message instead of a prompt. Nothing about the player is sent: only "which versions
exist".

An update cannot be a download, because the game's program holds code translated from the
player's own disc. So an update gets the new **source** into the folder the launcher runs from
and **builds it on this PC** with the project's own command, from the player's own game files.
Which folder that is, and how it is updated (`git::own_folder`): a git checkout of the project
(`game/`, `tools/sb4` and `.git` above the launcher's program), through git, as below; a copy
the setup program made (the same folders with setup's `.setup-files` and no `.git`), with a
newer setup program, see "A copy the setup program made"; one RecompLauncher installed
(`RECOMPLAUNCHER` set, or its `faceship-built.txt` beside the folder), by RecompLauncher; a
launcher in none of these says so and does not offer updating.

Releases are annotated git tags `vMAJOR.MINOR.PATCH` on `main`, the tag's message being the
release's notes (shown in the window as rows). The newest is the highest number, not the last
tag (`v1.10.0` is above `v1.9.0`). With no tag at all the screen says that no release has been
published yet; that is not an error.

| Setting (`[updates]`) | Default | Meaning |
|---|---|---|
| `check_at_start` | on | Look for a new version when the launcher starts |
| `install_by_itself` | on | Install what is found without being asked, and start the launcher again afterwards when nothing is going on |
| `follow` | `releases` | `releases`, or `nightly` for the newest commit of `main` (files that say `every_change`, its first name, mean the same) |

**Checking** (on a thread; `git ls-remote`, then a fetch of the new release's history and notes
that changes no file) never blocks the window. Failures are told in plain words: no network,
git not signed in to GitHub, git not installed, GitHub too slow (45 s), this copy not in a
checkout.

**Installing** goes step by step on a thread, stopping safely at the first failure:

1. It **refuses**, changing nothing, when tracked files were changed by hand, when HEAD is on a
   branch other than `main` (a detached HEAD is accepted only exactly at a release), or when
   there are commits that GitHub does not have. Nothing is
   discarded, forced, reset hard or cleaned.
2. It moves forward only (`merge --ff-only`) to the release, or to `origin/main`.
3. It builds: `cargo build --release --locked -p sb4`, then `sb4 build <the extracted game
   folder of the settings>`, told what the player chose on the Updates screen (HD Texture Pack,
   NVIDIA DLSS: kept in `hd/choices.txt` of the checkout, where `sb4 build` reads it too; what is
   not chosen is an HD pack only where one is made or begun, NVIDIA's kit only where it is
   fetched or there is an NVIDIA card, and the AMD and Intel kits), at a lower priority so
   that the PC stays usable, every line of output going to `update.log` beside the settings
   file. The window shows the step (`==> [n/N]` headings of `sb4 build`), the latest line
   (`[hd-pack]` progress, Cargo's `Compiling`), a bar and the time taken. Cargo is found on the
   `PATH` or in `%USERPROFILE%\.cargo\bin`.
4. A running program's file can be renamed but not written over on Windows, so before cargo
   links, the running launcher's program (and the copy Cargo keeps in `deps`), the game's and
   `sb4`'s, when they run, are renamed aside (`.old`), each leaving a copy of itself in its place
   (so a build that is broken off never leaves the launcher without a program), and put back if
   the build fails; leftovers are deleted at the next start. A game started while the update
   builds is moved aside the same way. The game that runs keeps running, and Play keeps starting the
   old game program until the new one replaces it.
5. If the build fails, `git reset --keep` returns to the commit from before (it refuses rather
   than lose a change), the old programs come back, and the window says that the old version is
   still there and works, with where the log is.
6. When done, "Restart the Launcher" starts the new program with the same arguments and ends
   the old one. With "Install by Itself" on, that happens by itself after "Restarting in 5 s"
   (with a way to stop it), only if the game is not running, no disc image is
   being extracted and no mod installed, and nothing is open (a list, a prompt, a message, a file
   dialog, a held mouse button). Without the extracted game folder in
   the settings nothing is installed by itself: the window says to choose it first.

Only one update runs at a time, also across two launchers: `update.lock` beside the settings is
made with "create new" and kept fresh by a thread of the running update (a lock not refreshed for 45 s, or
of a process that is gone, is a dead launcher's and is taken over). Closing the launcher during an update asks first (Keep
Updating by default; left and right choose Close Anyway on keys and gamepad), and closing for
real removes the lock; the build
is ended with it (a Windows job object; on macOS, the build's process groups), and `update-state.toml`, in the
checkout's own `target` folder (the settings may be shared by several copies), records what it was going from and to, so that the next start shows "Continue Update" and "Go Back" (`git reset --keep` and the
old programs back).

On Home the glass plate shows one line while an update is there, being installed or ready.

### A copy the setup program made

Such a copy has the source and no git history (`updates/copy.rs`). The project's page is public,
so its launcher asks GitHub itself, over HTTPS, with no git and no signing in: one question,
which release is the newest (`api.github.com/repos/<repository>/releases/latest`), nothing about
the player in it. A release newer than the launcher's own version is offered with its notes (the
release page's text, its Markdown marks taken out). Only releases are followed, whatever
*Follow* says: a setup program is made for a release.

Installing is what a player does by hand, done for them, in the same steps and on the same
screen as in a checkout:

1. The release's setup program for this system (`FaceShip-Setup-<tag>-windows-x64.exe`,
   `-linux-x86_64.AppImage`, or `-macos-arm64.zip`; on Linux, a release from before 1.1.3 has
   the plain `-linux-x86_64`, taken where there is no AppImage) is downloaded into
   `target/update` of the copy. It is taken only from that release's own downloads on GitHub
   (the address is checked before and after GitHub's redirect, HTTPS only), and kept only if its SHA-256 is the one the release's
   `SHA256SUMS.txt` gives, and GitHub's own digest of the file where it gives one. Anything else
   is refused with nothing changed.
2. The programs in use are moved aside, as in a checkout.
3. The setup program is run on the copy with its questions answered (an AppImage is first
   unpacked into `target/update` with its own `--appimage-extract`, so that it needs no FUSE,
   and the unpacked folder is removed afterwards): `setup --yes --no-start
   --no-shortcuts --no-steam --no-desktop --out <the copy>`, with the choices of the optional
   parts (`--hd`, `--no-dlss`, ...). It writes the new source over the old (removing what is
   gone), finds the game's files in the copy, and builds as `sb4 build` does; what it prints is
   the update's progress, and goes to `update.log`. Shortcuts, the Steam entry and the desktop's
   menu entry are left as they are.
4. On failure the old programs come back. The setup program writes the new source before it
   builds, so that stays, and the next update builds it. On success the download is removed and
   the launcher starts again as in a checkout.

A launcher closed in the middle offers "Continue Update" and "Go Back" at its next start; Go
Back puts the old programs back (there is no older source to go back to). No game folder has to
be chosen in the settings.

Two rules keep an update that installs by itself from being a nuisance. The setup program is
started with `SB4_NO_ADMIN` set, and then installs nothing that the system's administrator has
to allow (a password for Linux's packages, Windows' question for Microsoft's build tools,
Apple's installer): it renews Rust and its own downloads, and for the rest goes on or stops
with its own message, which says what to run by hand. And an update that went through is noted
(`target/update-installed.txt` in the copy: which version installed which release): a launcher
that is still the same version afterwards is offered that release again and does not install it
by itself again, or it would at every start.

`SB4_UPDATE_AS=<n.n.n>` makes the launcher take its copy for that version, to try an update
without an older copy at hand; `--check-updates` and `--install-update` do the same work from a
terminal.

### The HD texture pack

The Graphics page's *HD textures* row and the Updates screen's *HD Pack* line (beside the
*HD Texture Pack* on and off, which says only whether an update makes it) install, rebuild
and uninstall the pack (`src/hdpack.rs`, with the decisions in `crates/hd/src/manage.rs`).
The rows say what is there (not installed; installed with its textures and size, and an
older recipe's pack told apart; not finished, with the textures made of all, from the file
`hd/pack.progress` the builder keeps) and, before anything starts, what making it takes: the
time, the room on the drive, and the models it downloads with their size. A build, a rebuild
and an uninstall each ask first, in the launcher's own box; the box says what it takes.

- **Building** runs the pack builder (`tools/hd-pack`) on a thread, with the Cargo that
  updates build with (`updates::git::cargo_places`, so a Cargo that setup downloaded is found
  the same way), at a lower priority, first building the builder (the first time takes a
  while) and then running it on the extracted game folder of the settings. It works from a
  checkout and from a copy the setup program made (it has the source and no history); a
  copy with no source can hold a pack and take it away but not make one. The bar shows the
  textures done of all and the time left, as the builder works them out
  (`[hd-pack] done/of textures` lines), and the launcher goes on being used meanwhile. *Stop*
  ends the builder and everything it started (a Windows job object, a process group
  elsewhere); so does closing the launcher; *Continue* goes on where it stopped. A pack made
  before is kept in use until the new one is whole (`--again`: the new one is made in
  `hd/pack.next`, and put in place when whole, as the builder always did for another recipe).
  When the game runs, the question offers to wait until it has ended (the build and the game
  use the same graphics card); one started later is warned of in the row and by Play. A build
  that fails says why in plain words (no room, no network, no Cargo, no game files, another
  build at work, no C++ tools or compiler, no usable graphics card) and keeps its log in
  `hd-pack.log` beside the settings. `SB4_HD_LIMIT=<n>` makes only the first `n` textures,
  for trying things out.
- **Adding a version's textures.** One pack serves every version of the game. When the pack
  is of the recipe made now and the game files chosen are of a version it lacks textures of
  (the builder's `missing` count, kept while the files and the pack stay as they are; the pack's
  manifest `versions` when the builder is not built), the row says "The pack lacks 165
  textures of the version for Europe", what adding them takes (about 5 min, a fraction of a
  GB), and its button is *Add Textures*, which builds in place without `--again` and keeps
  what is there. When a build is done, a game that is running is told to be started again to
  show it. A swap of the pack's folders cut off by a power cut is finished at the next look.
  A build is given a pipe on its input and ends when the launcher does, however abruptly.
- **Uninstalling** removes `hd/pack`, `hd/pack.next` and what a removal left, and, if asked
  (a second question, only when the models are there), the models the builder downloaded.
  It touches nothing outside `hd/` of the checkout and takes a link away as a link, never
  following it, so a player's own texture pack folder and texture dumps are never touched.
  It writes `hd = no` in `hd/choices.txt` first, so updates do not bring the pack back, and
  the pack stops counting as one at once (its manifest goes first), so the launcher and a
  running game go on with the game's own textures even if a file is held open; what could
  not be deleted is counted, and goes with the next removal or build. It is refused while a
  build holds the pack's lock.

`--page graphics|updates --hd-state <name>` shows the rows in any state, for screenshots.

`sb4-launcher --check-updates` and `sb4-launcher --install-update` do the same without a window,
printing each step (`--settings <file>` names the settings). `--page updates --updates-state
<name>` shows the screen in a state that is hard to reach, for screenshots. `--version-state <name>`
(mismatch, asking, running, running-quick, done, failed) shows the game's program as built for
another version than the files are, and the question or the change under way or failed.

## The game's versions

One build of the game is of one version: its program holds the code made from that version's own
files, and refuses the files of another. The launcher takes the files of any of the four versions (a
disc image or an extracted folder; Korea's is recognised and said not to be supported yet), says which
version they are ("Game found: SB4P01, Europe"), and shows the Game page's language row with that
version's languages (Japan's and Asia's have one: the row says so and is not a choice; a language chosen
for another version is not written over, and is there again when its version is). When the program is
built for another version than the files are, Home's plate says so ("Game built for North America: Play
changes it"), the Game Files screen and the Updates screen have a Change Version line, and Play does not
start the game: it asks. A program kept for the version from an earlier build of the same sources is put
in place at once (a second, without a question, never while the game runs: Windows cannot write over its
program, and the launcher does not move a running game aside); else the launcher asks, and runs
`sb4 build <game folder> --game-only` the way an update's build runs (the same lock, `update.log`, steps
and question when closing, after `cargo build -p sb4` for the build tool; some minutes the first time for
each version). A build that fails leaves the old program, and says which version it is of; one that ends
with a program of another version than asked for is a failure too. It is refused while an update, the HD
pack or the game runs, and in a copy without the project's folders or Cargo it says what to do. On a Mac
it always goes through `sb4 build --game-only`, which makes the app again.

## Saves

The game keeps its save in the console's internal storage as the port has it: `game/nand` in a
checkout, else `nand` beside the game program, each version's in the folder of its own title
(`53423445` North America, `53423450` Europe, `5342344a` Japan, `53423457` Asia; the Game Files
screen works on the one of the version of the game files chosen), file
`title/00010000/53423445/data/GameData.bin` (12,448 bytes, as on a Wii or in Dolphin) with
`banner.bin` beside it, which the game will not take a save without (a save put there by hand
without one gets a plain one when the game starts, and the real one at its next save). The Game Files screen shows
that save in its "Save data" part: where it is, when it was last written, and for each of the
three files "empty" or the stars and the date of its last save, as the game's own file select
shows them. All of it is in `src/saves.rs`, which says how the file is laid out and checked. A save of
any version works in the others (the file is the same), so Import Save offers, beside Dolphin's, the
save of each other version found in the launcher's own storage ("Bring my save from the North American
game"), and says of any save it reads which game it is from and that it works here too. Each version's
backups are kept apart: North America's in `saves`, as they always were, the others' in `saves/SB4P01`,
`saves/SB4J01` and `saves/SB4W01` (the game puts the backups it makes there too).

- **Import Save** lists Dolphin's save (found in the folder Dolphin's registry entry or its
  `Config/Dolphin.ini` (`NANDRootPath`) name, in the system's Documents folder wherever it has been
  moved to (OneDrive does), in `%APPDATA%\Dolphin Emulator` or in the usual folders on Linux and macOS,
  with its date and stars) and offers a file or a folder to choose. A file is checked before
  anything is replaced: size, header, check number and the layout of its blocks, and from the
  folder it was found in, which region's game it is from. What may be chosen: the `GameData.bin`
  of Dolphin's storage or of a Wii's, a copy of it under any name, or a folder with it somewhere
  below: Dolphin's user folder, its `Wii` folder, a portable Dolphin's own folder (with `User`
  inside), the folder of the title, `data`. Another thing is said to be what it is and left alone
  (a `banner.bin`, a `SYSCONF`, a zip, a save that is cut short, empty, damaged or another game's),
  and a file that another program has open (Dolphin does while it plays) says so. A Wii's own
  `data.bin` (from `private/wii/title/SB4E` on its SD card, or exported by Dolphin) is locked with
  the console's keys, which the project does not carry: it is recognised (by the `Bk` header after
  its first 0xF0C0 bytes), also in the card's folders, and opened with a key file of yours (Save
  Options, Save Key File: 32 bytes, or 64 hex digits, the key and then its starting value; the
  launcher tries the file again once you choose one). Without one the message says to import it
  into Dolphin first (Tools, Import Wii Save) and choose the `GameData.bin` Dolphin keeps. A save is
  also looked for in the folders below the one you pick, nearest first. A save that passes is
  shown beside the one now in place and "Replace your save?" is asked, starting on "Keep mine"; a
  save of another version (from the folder it is in) says which it is from, and that it works in this version too;
  only a Korean one (5342344B), a version that is not supported yet, says it may not be taken. The save that was there is always copied to a
  dated backup first, a file marked read-only included. If there was no save, the folders the
  game expects are made, with the `banner.bin` found beside the imported save, or made from the
  game's own files (its title lines from the system messages, the banner picture and the icon of
  the save).
- **Save Options** has Back Up Save (a copy by hand in `saves` beside the settings file),
  Restore a Backup (newest first, with date, kind and stars; the present save is backed up
  first), Export Save (a copy where you choose; named `GameData.bin` it takes the picture file along, so
  that the two can be put in a Dolphin's storage together), Open Save Folder and Delete Save (asks, says
  what is lost, and keeps a backup all the same). The launcher keeps its own backups, made
  before it changes the save, to the last 10; backups made by hand are never removed. The game
  adds its own to the same folder ("before playing": the save as it was before a play
  session's first save, the last 10), and they are listed and restored with the rest.
- Nothing is changed while the game runs, whether the launcher started it or not: it says why
  and to close the game first. A file is written whole or not at all (beside the old one, flushed,
  read back, renamed over it), so a failure leaves the old save.

## Building and running

```
cargo build -p sb4-launcher --release
target/release/sb4-launcher
```

If the checkout sits in a very deep folder, the Windows linker can fail with `LNK1104` because
intermediate file paths pass 260 characters. Point cargo's intermediate files somewhere short:

```
set CARGO_BUILD_BUILD_DIR=C:\b\sb4
```

On a first run from a development checkout the launcher starts with `<checkout>/extracted` as
the game folder when it holds a valid game. A copy made by the setup program with more than one version's game files
(`extracted/` and `extracted-<game ID>/`) is told the folder of the version just set up, through
the settings.

Play saves the settings and starts `sb4-game --settings <path to settings.toml>`, or brings the
game to the front when it already runs, also one that an earlier launcher started. The game
program is looked for beside the launcher, then in a development checkout at
`game/target/<profile>/`. If it is not there, the launcher says so and still saves.

## Command line

```
--settings <file>              use this settings file instead of the default one
--silent                       do not open an audio device
--list-assets <folder> [text]  list what the launcher finds in an extracted game folder; with
                               [text], also list pictures, sound effects and waves matching it,
                               and the windows and pictures of matching layout archives
--dump-prompts <folder> <out> [<pack folder>]
                               write every button prompt picture on one sheet, at the game's
                               size and, with a built HD texture pack, at the pack's
--dump-assets <folder> <text> <out>
                               write matching pictures (PNG) and sounds (WAV) to <out>
--write-icon <folder> <out.ico>
                               write the game's picture of the player's ship as an icon file
--screenshot <file.png>        save a picture of the window, then quit
--page <name>                  open on home, files, music, updates, settings, or a settings page:
                               display, graphics, audio, controls
--updates-state <name>         show the Updates screen in one state (uptodate, norelease,
                               available, changes, checking, updating, done, failed, offline,
                               signin, interrupted, notcheckout)
--version-state <name>         show the program as built for another version than the files
                               (mismatch, asking, running, running-quick, done, failed)
--check-updates  --install-update
                               look for a new version, or look and install it, without a window
--play  --open-list <name>  --size <w>x<h>  --pointer <x>,<y>  --pointer-held
                               set up the window for a scripted screenshot
--frame-log <file.csv>  --tour <seconds>  --start hd-build|check
                               development aids for timing the frames: write each frame's time
                               (and which parts of its work took long) to a file, walk through
                               the screens unattended, start the HD pack's build or an update
                               check as if asked; off unless given
--nand <folder>  --dolphin <folder>  --save-list import|options|restore
--import-save <file>  --own-game-only
                               show the save screens in a screenshot: keep the save in another
                               storage folder, look for Dolphin's save only in this user folder,
                               open a list, import as if picked, and skip the look for game
                               programs started elsewhere
```

A scripted run (`--screenshot`) never opens dialogs: without a usable game folder it prints
what is missing and exits.

The program file's own icon (in Explorer and on the taskbar before the window opens) is made
from the player's game files too, so it is not in the repository: run
`sb4-launcher --write-icon <game folder> launcher/icon.ico`, and the next build puts it into
the program (`build.rs`, through `icon_resource.rs`). The game's program has the game's own
icon, its save file's (Mario and a Luma): `sb4-launcher --write-game-icon <game folder>
game/app/icon.ico`, then build the game (`game/app/build.rs`); its window shows it on the
taskbar. `sb4 build` writes both icons and builds each program with its own. Without those
files the programs have no icon of their own; the launcher's window still shows the ship. Both
icon files are git-ignored, and a file that already holds the same icon is left untouched, so
writing it again does not make Cargo build the program again.

## Choosing different game assets

The automatic choices can be replaced in `launcher-theme.toml`, next to `settings.toml`, using
the references `--list-assets` prints:

```toml
body_font = "LocalizeData/UsEnglish/LayoutData/Font.arc:MessageFont26.brfnt"
logo = "LayoutData/TitleLogo.arc:timg/MyTitleLogo.tpl#0"       # one picture instead of the layout
backdrop = ["ObjectData/GalaxySky.arc:GalaxySky.bdl#0"]        # tiled layers, back to front
music = "AudioRes/Stream/SMG2_mario_ship01_strm.ast"           # played instead of the chosen track

[sounds]
hover = "SE_SY_CURSOR_1"       # a sound effect, by the game's own name for it
select = "SE_SY_DECIDE_1"
back = "SE_SY_CANCEL_1"
play = "SE_SY_TITLE_BUTTON_A"
open = "SE_SY_PAUSE_ON"        # the settings menu popping up over the game (the game only)
```

## Code map

| Path | What it does |
|---|---|
| `crates/formats/` (outside the launcher, re-exported as `formats`) | Readers for the game's formats, shared with the game and its overlay; Yaz0, RARC and U8 come from `crates/assets`: Yaz0, RARC and U8 archives, GX textures, TPL, BTI and model textures, BRFNT fonts, BRLYT layouts, BCSV tables, MSBT text, AST music streams, wave tables and ADPCM, the sound bank and its sound-effect sequences |
| `src/gamefiles.rs` | Finds and checks the disc image, key file and extracted folder |
| `src/assets.rs` | Chooses the look, world skies, sounds and music from the game files; listing and dumping |
| `src/jukebox.rs` | The soundtrack list: album titles paired with the game's music streams |
| `src/ui/theme.rs` | Draws text, frames, fills, pictures, skies, logo and pointer from the game's pieces |
| `src/ui/widgets.rs` | The menu and the controls, assembled from those |
| `src/ui/mod.rs` | Colours, sounds and keyboard / gamepad navigation shared by every screen |
| `crates/look/src/settings.rs` (shared with the game) | The Settings screen: its menu of pages, the Display, Graphics, Audio and Controls pages, the binding prompt, the screens' layout |
| `crates/look/src/prompts.rs` (shared with the game) | The button prompts of Xbox pads, PlayStation pads, the keyboard and mouse and VR hand controllers, built from the game's button art and font |
| `crates/look/src/page.rs` (shared with the game) | Settings rows, drop-down lists, short messages, key hints, the VR page |
| `crates/look/src/monitors.rs` (shared with the game) | Real monitor modes, for the Display page |
| `src/pages.rs` | Home, Game Files and Music, and the launcher's side of Settings |
| `src/hdpack.rs` | The HD texture pack's rows, questions and buttons: installing, rebuilding, stopping, going on, uninstalling |
| `src/loadouts.rs`, `src/loadouts_page.rs` | Loadouts: saving, renaming, removing and using the mods turned on by name (with their tests), and the Mods screen's Loadouts view |
| `crates/look/src/ui/text_field.rs` (shared with the game) | A box typed into: GameBanana's search, a loadout's name |
| `src/updates/change.rs` | Changing the game's program to another version's (see "The game's versions") |
| `src/updates/` | Updating from GitHub: `logic.rs` (versions, what is new, the build's progress, programs moved aside), `git.rs` (asking GitHub through git, the refusals), `update.rs` (installing, the way back, the lock, the saved state), `screen.rs` (the Updates screen and its questions), `mod.rs` (the state and its threads) |
| `src/saves.rs` | The game's save: its layout and checks, finding, importing, backing up, restoring, exporting and deleting it, and the lists and questions of the Game Files screen |
| `src/state.rs` | What the screens edit: settings, focus, sky rotation, auto-save |
| `src/app.rs` | Start-up, the borderless window and its title strip, music jobs, overlays |
| `src/audio.rs` | Output mixing: crossfaded looping music and one-shot sound effects |
| `src/capture.rs` | Key, mouse and gamepad capture and menu moves |
| `src/click_tests.rs` | Drives the interface with synthetic clicks and keys and checks the settings |

Tests need game-shaped data, so they build a small folder of flat-colour test patterns in the
game's formats (`formats/encode.rs`, compiled for tests only). None of it is in the launcher.

Sound effects are played the way the game builds them: a few notes of a sampled instrument,
with the notes, instrument, samples and release time read from the sound bank. Only the
commands those short sequences use are understood; a sound that uses anything else is refused
rather than guessed at (`--list-assets <folder> SE_SY_` shows which are playable).
