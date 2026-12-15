# Cosmic Co-op

Cosmic Co-op is an unofficial PC version of Super Mario Galaxy 2 with online co-op. You and your friends play through the same galaxies together, each as your own character, over the internet. It runs from your own copy of the game: nothing from the game is included here.

It is in beta. Expect bugs, and please report them.

![Title screen](docs/screenshots/title.jpg)

![Three players together](docs/screenshots/coop_characters.jpg)

## What you get

- Online co-op with room codes. One player hosts and gets a six-letter code, and the others type it in to join. Nobody has to forward ports or type an IP address.
- Public sessions. A host can list their game, and anyone can join it from the Join page.
- Eleven characters: Mario, Luigi, Princess Luigi, Wario, Waluigi, Toad, Peach, Daisy, Rosalina, Yoshi and the Chimp. Each one has its own look for every power-up, and their own voice.
- Hide and Seek (early version). Tick Party > Hide and Seek on the Host page: one player seeks, the others hide, and a caught hider seeks too. The host picks the map in the Tab list (15 galaxies, unlocked or not, or Random) and who seeks next (a player they choose, or by a rule: Random, First caught or Last hider), then starts each round there. In a round nobody talks, galaxy intros skip, every Launch Star and Sling Star is already out, bosses stay asleep, the clock is the comet timer's (with its ticking), and the round ends with the game's race win or lose music.
- A shared world. Switches, Power Stars, coins, Comet Medals, enemies and bosses are the same for everyone in the stage. With the host's Stars setting on Race, only the player who grabs a star gets it, and a scoreboard on the right of the screen shows each player's stars.
- Everyone goes where they like, and the World Map shows which galaxy each friend is in.
- Bubbles instead of game overs. A player who loses their last bit of health floats in a bubble until a teammate pops it.
- Optional rules: bounce on each other's heads, or knock each other around (Bumping: Push).
- Quality-of-life options, most of them on by default: skip cutscenes you've seen, Green Stars that don't end the stage, comet medals kept as soon as you grab them, a bigger Star Bit bank, and more. In co-op the host picks the gameplay ones for everybody.
- Runs at 60 frames per second on Vulkan or Direct3D 12, in a window, borderless or full screen.
- Mods: each mod in its own folder, turned on and off in Settings > Mods. Add your own characters, voices, icons and HD textures. See [MODDING.md](MODDING.md).

![Power-up looks](docs/screenshots/powerups.jpg)

## System requirements

| | Minimum | Recommended |
|---|---|---|
| System | Windows 10 64-bit | Windows 11 64-bit |
| Processor | 4-core x86-64 CPU (around 2017 or newer) | 6 cores or more (tested: Intel Core i7-13650HX) |
| Graphics | Vulkan 1.3 or Direct3D 12 (GeForce GTX 1050 or Radeon RX 560 class) | GeForce RTX 3050, Radeon RX 6600 or better (tested: GeForce RTX 4060 Laptop) |
| Memory | 8 GB | 16 GB |
| Storage | 2 GB free | 2 GB free on an SSD |
| Network | Any broadband connection for online play | |

The recommended column is what the game has been played on: a gaming laptop with the hardware listed, plus a desktop with an AMD processor and graphics card. The minimum column is an estimate and hasn't been tested on that hardware yet. If you run it on something weaker, tell us how it went.

ARM processors (Windows on ARM, Apple Silicon) aren't supported yet. Linux and macOS builds are planned.

## Installing

1. Download the latest release and unzip it anywhere outside Program Files.
2. Run `Galaxy2Coop.exe`.
3. The first time, it asks for your copy of Super Mario Galaxy 2. It has to be the USA version (game ID SB4E01). Give it one of these:
   - an RVZ disc image. In Dolphin, right-click the game, pick Convert File and choose RVZ. An .iso or .wbfs has to be converted to RVZ first.
   - an extracted folder. In Dolphin, right-click the game, open Properties, then Filesystem, right-click the disc and pick Extract Entire Disc.

   You can also drag the file or folder onto the window. The game is copied next to the app once (about 1.3 GB) and starts.

## Playing together

To host, open Host Co-op, pick a save and press Host. Your room code shows on the page, and in game while you hold Tab. Send it to your friends.

To join, open Join Co-op, paste the code and press Join. You land in your friend's game, in the same stage.

Everyone needs the same version of Cosmic Co-op. If a friend has an older one, the game says "Version mismatch".

With the Discord app open, your Discord profile shows what you play (the galaxy, solo or co-op, how many players). Friends can press Join on your profile, or you can invite them from a chat, and they land in your room. Turn it off with "Show on Discord" in the Advanced section.

Settings for the session (players, port, LAN play by IP address, your own room server) are in the Advanced section of the co-op pages. Most people never need it.

![Host and Join](docs/screenshots/host_page.jpg)

## Running your own room server

Room codes go through a small room server. The default one is always on, so you don't need your own. If your group wants one, turn on "Run a room server on this PC" under Advanced, or put `coop_relay` on a Linux server. The Room Server folder in the release has a step-by-step guide.

## Known issues

- Nobody has played the whole game in co-op from start to finish yet, so some stages may crash. When the game crashes it saves a report in the `crash_reports` folder next to the exe. Please send it with a note on what you were doing.
- Some boss fights are only partly synced in their last phase.
- A player who joins in the middle of a stage looks like Mario for a few seconds while their character loads.

## Building from source

You need Visual Studio 2022 (or its Build Tools) with the C++ workload, CMake 3.24 or newer, and Git.

```bash
cmake -S . -B build -G "Visual Studio 17 2022" -A x64
cmake --build build --config Release
```

The game is built into `bin/`. CMake downloads SDL3, Dear ImGui, ENet, zstd and xbyak on the first configure. Technical notes on how the port works are in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## Credits

Made by the NG3A Team.

The Princess Luigi model is based on ["Princesse Luigi"](https://skfb.ly/6XCoO) by KidpaddleetcieGlin, under [CC BY 4.0](http://creativecommons.org/licenses/by/4.0/). It was rigged to Mario's skeleton and converted for the game.

The power-up switcher (solo play only, off by default in Settings > Gameplay) works the way brkirch's SMG2 Transformations Gecko code does ([posted by galaxymaster2007](https://github.com/galaxymaster2007/smg2-transformations)): only power-ups the stage has loaded, no power-up music, no timer. It is our own code written after it; that repository states no licence and none of its code or files are used.

Built with [SDL3](https://github.com/libsdl-org/SDL), [Dear ImGui](https://github.com/ocornut/imgui), [ENet](https://github.com/lsalzman/enet), [zstd](https://github.com/facebook/zstd) and [xbyak](https://github.com/herumi/xbyak).

## Legal

Cosmic Co-op is a fan project. It is not made, endorsed or supported by Nintendo. Super Mario Galaxy 2 and its characters are trademarks of Nintendo. This repository holds no game code, data or assets from the game, and you need your own legally obtained copy to play.
