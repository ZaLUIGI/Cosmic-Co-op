# Cosmic Co-op

Play Super Mario Galaxy 2 online with your friends. Cosmic Co-op is an unofficial version of the
game for Windows, Linux, Mac and Android, made from your own copy of the disc.

It is in beta. Expect bugs, and please report them.

![Five players fight King Kaliente in Boss Blitz, each with a different power-up](docs/pictures/boss-blitz.jpg)

| Shiverburn | Bowser's Galaxy Generator | Chompworks |
| --- | --- | --- |
| ![Five players on a rock in the lava](docs/pictures/shiverburn.jpg) | ![Five players in Bowser's fortress](docs/pictures/bowsers-galaxy-generator.jpg) | ![Five players in the Chomp factory](docs/pictures/chompworks.jpg) |

## New in 0.9.8

The game now runs on [FaceShip](https://github.com/tangerineturtle1/Faceship), a native
recompilation of Super Mario Galaxy 2. That is what brings Linux, Mac and Android, along with
FaceShip's graphics options, VR and mod support. The online play and the characters moved over
from 0.9.7.

Players on 0.9.7 and 0.9.8 can't join each other. Everyone in a room needs the same version.

## What you get

- Online co-op for up to 16 players. The host gets a room code and the others type it in, or you
  list your game so anyone can join. Nobody has to forward ports.
- Eleven characters: Mario, Luigi, Princess Luigi, Yoshi, Toad, Peach, Daisy, Rosalina, Wario,
  Waluigi and the Chimp. Each one has a look for every power-up.
- Yoshi plays on his own, with his own moves. Tap B for his tongue, or hold it to switch between
  his tongue and Star Bits.
- Stars, coins, switches, enemies and bosses are shared by everyone in the stage. In Race, only
  the player who grabs a star gets it.
- Hide and Seek, in 15 galaxies.
- If you lose your last bit of health, you float in a bubble until a teammate pops it.
- PC and Android players can share a room.

## Install

You need your own copy of the game: the North American, European, Japanese or Taiwanese version.
Korean discs don't work yet. An RVZ image or an extracted folder works as it is. ISO and WBFS
images are encrypted, so convert them to RVZ in Dolphin first.

Get the file for your system from the [Releases page](https://github.com/ZaLUIGI/Cosmic-Co-op/releases/latest):

| System | File | State |
| --- | --- | --- |
| Windows 10 or 11 | `Cosmic-Co-op-Setup-v0.9.8-windows-x64.exe` | Most tested |
| Linux, x86-64 | `Cosmic-Co-op-Setup-v0.9.8-linux-x86_64` | Experimental |
| Mac, Apple Silicon | `Cosmic-Co-op-Setup-v0.9.8-macos-arm64.zip` | Experimental, slow on some Macs |
| Android 13 or newer | `Cosmic-Co-op-v0.9.8-android.apk` | Experimental. You need a computer to make the game file, again for each new version |

1. Run the setup and give it your copy of the game.
2. It builds the game on your computer. Allow 5 to 10 minutes on a fast PC, longer on others or
   if it has to download build tools first.
3. Start Cosmic Co-op, then choose Host or Join.

The setup isn't signed. If Windows warns you, choose More info, then Run anyway. On a Mac, open
System Settings, then Privacy & Security, and press Open Anyway.

**Android:** install the game on a computer first, start the setup again and press Make the phone file.
Install the app on your phone, copy the file over and import it in the app. That file holds your
copy of the game, so don't share it.

## Coming from 0.9.7

The game's updater brings you the new setup. It finds your game files and copies your saves into
the new version. Your old folder and saves stay as they are.

## Known issues

- The Linux version hasn't been tried on a real Linux PC by us yet. Tell us how it goes.
- On one M1 Mac the game ran at about 20 FPS. We are looking into it.
- Nobody has played the whole game in co-op from start to finish yet.

## Thank you

Thank you to [tangerineturtle1](https://github.com/tangerineturtle1/Faceship) and everyone who
worked on **FaceShip**. The engine, the renderer, the launcher and the settings menu are their
work. We add the online play and the characters. If you like this, give FaceShip a star.

## Credits

Made by the NG3A Team.

- **FaceShip** 1.1.5, by tangerineturtle1 and its contributors, with our changes, under the same
  GPL-3.0 licence.
- **The Super Mario Galaxy decompilation projects**,
  [Garigari](https://github.com/SMGCommunity/Garigari) (Galaxy 2) and
  [Petari](https://github.com/SMGCommunity/Petari) (Galaxy), by the SMGCommunity contributors:
  what is known of the game's functions and classes comes from their work.
- **Princess Luigi's model** is based on ["Princesse Luigi"](https://skfb.ly/6XCoO) by
  KidpaddleetcieGlin, under [CC BY 4.0](http://creativecommons.org/licenses/by/4.0/). It was
  rigged to Mario's skeleton and converted for the game.
- **The power-up switcher** follows brkirch's SMG2 Transformations Gecko code
  ([posted by galaxymaster2007](https://github.com/galaxymaster2007/smg2-transformations)).
- **ProggyClean**, by Tristan Grimmer: the small font on the title screen (MIT licence).

How to build it yourself, and what each system needs, is in [docs](docs). Those pages are mostly
FaceShip's own.

## Legal

Cosmic Co-op is a fan project. It is not made, endorsed or supported by Nintendo. Super Mario
Galaxy 2 and its characters are trademarks of Nintendo. The game itself is not included: you need
your own legally obtained copy.
