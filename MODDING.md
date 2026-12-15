# Modding Cosmic Co-op

A mod is a folder. You put it in the `mods` folder next to `Galaxy2Coop.exe`, start the game, and the
game uses what is inside. This guide shows where each file goes and what to call it.

- [Your first mod in 5 minutes](#your-first-mod-in-5-minutes)
- [Where everything goes](#where-everything-goes)
- [To change X, name the file Y](#to-change-x-name-the-file-y)
- [A new character](#a-new-character)
- [Voices](#voices)
- [Icons](#icons)
- [Textures](#textures)
- [Check that the game picked up your mod](#check-that-the-game-picked-up-your-mod)
- [When something goes wrong](#when-something-goes-wrong)
- [Playing together online](#playing-together-online)
- Making a model from scratch (a blocky character, for example): [docs/MODDING_RIGGING.md](docs/MODDING_RIGGING.md)

Only share files you made or are allowed to share. Nothing from the game itself belongs in a mod you
hand out.

## Your first mod in 5 minutes

This one gives Mario a new voice for his jump. You need one `.wav` file of any sound.

1. Open the folder that holds `Galaxy2Coop.exe`. Open `mods` inside it.
2. Make a folder there for your mod. The name is yours to choose: `My First Mod`.
3. Inside it make the folders `voices`, then `mario`, then `jump`.
4. Put your sound in the last one. Any file name works as long as it ends in `.wav`.

   ```
   Galaxy2Coop.exe
   mods/
     My First Mod/
       voices/
         mario/
           jump/
             boing.wav
   ```

5. Start the game. Open **Settings > Mods** and check that `My First Mod` is listed and On.
6. Play as Mario and jump.

If you hear your sound, the mod works. Every other kind of mod is the same idea with other folder names.
Mods are read when the game starts, so restart it after you change one.

You will hear your sound on spins and other moves too, and Mario goes quiet when he is hurt. A
character with any clips of its own stops using Mario's voice, and moves without clips borrow from
`jump` or stay silent ([Voices](#voices) has the details). Turn the mod off or delete its folder and
Mario's voice is back.

## Where everything goes

```
Galaxy2Coop.exe
log.txt                      <- written on every run, see "Check that the game picked up your mod"
game_data/files/             <- the game's own files. Look here for names, don't change anything
mods/
  ObjectData/  icons/  voices/     <- the character pack that comes with the game. Leave it alone
  My Mod/                          <- one folder per mod, any name
    character.ini                  <- only for a new character
    icon.tga                       <- only for a new character: its icon
    ObjectData/
      Steve.arc                    <- models
    icons/
      wario.tga                    <- icons of the built-in characters
    voices/
      wario/
        jump/
          anything.wav             <- voice clips of the built-in characters
      jump/
        anything.wav               <- voice clips of the mod's own new character (no name in between)
    textures/
      0123456789abcdef_64x64.png   <- HD textures
    LayoutData/  StageData/  ...   <- any other file of the game, in the game's own folders
```

Three rules cover most mistakes:

- The game looks straight inside your mod's folder. `mods/My Mod/ObjectData/Steve.arc` works.
  `mods/My Mod/My Mod/ObjectData/Steve.arc` and `mods/My Mod/files/ObjectData/Steve.arc` do nothing.
  This often happens when a zip is unpacked into a folder of the same name.
- Folder names are fixed, mod names are free. `ObjectData`, `icons`, `voices`, `textures` and
  `character.ini` must be spelled exactly like that. The mod's own folder can have any name except
  one of those, or the name of a folder in `game_data/files`.
- One mod, one folder. Don't drop your files straight into `mods/ObjectData` or `mods/icons`.
  That is the game's own pack, and an update can overwrite it.

In **Settings > Mods** you turn each mod on or off and move it up or down. When two mods change the
same thing, the one lower in the list wins.

## To change X, name the file Y

`<mod>` is your mod's folder, `mods/My Mod`.

| To change | Name the file | Put it in |
| --- | --- | --- |
| A character's voice | anything ending in `.wav` | `<mod>/voices/<character>/<move>/` |
| A character's icon (HUD, name tags) | `<character>.tga` | `<mod>/icons/` |
| A picture in the game (HD textures) | `<code>_<width>x<height>.png` from a texture dump | `<mod>/textures/` |
| Wario's model | `Wario.arc` | `<mod>/ObjectData/` |
| Waluigi's model | `Waluigi.arc` | `<mod>/ObjectData/` |
| Peach's model, and her Fire Flower outfit | `PlayerPeach.arc`, `PlayerPeachFire.arc` | `<mod>/ObjectData/` |
| Rosalina's model, and her Fire Flower outfit | `PlayerRosetta.arc`, `PlayerRosettaFire.arc` | `<mod>/ObjectData/` |
| Daisy's model | `PlayerDaisy.arc` | `<mod>/ObjectData/` |
| Princess Luigi's model | `PlayerPrincessLuigi.arc` | `<mod>/ObjectData/` |
| Add a new character | `character.ini`, `icon.tga`, `ObjectData/<Name>.arc`, `voices/<move>/*.wav` | `<mod>/` (see [A new character](#a-new-character)) |
| Any other file of the game | the same name the game uses | the same folder the game uses, inside `<mod>/` |

`<character>` is the character's short name, always in lower case:

| Character | Short name | | Character | Short name |
| --- | --- | --- | --- | --- |
| Mario | `mario` | | Peach | `peach` |
| Luigi | `luigi` | | Rosalina | `rosalina` |
| Wario | `wario` | | Chimp | `chimp` |
| Waluigi | `waluigi` | | Yoshi | `yoshi` |
| Toad | `toad` | | Daisy | `daisy` |
| Princess Luigi | `princess_luigi` | | | |

A model archive must hold a model with the archive's own name. `Wario.arc` holds `Wario.bdl` or
`Wario.bmd`, `Steve.arc` holds `Steve.bmd`. Renaming the `.arc` afterwards does not rename the model
inside, and the game then refuses the file. `tools/model2arc.py` names both for you: run it again with
the new name instead of renaming.

Mario, Luigi, Toad, the Chimp and Yoshi use the game's own models (`Mario.arc`, `Luigi.arc`,
`Kinopio.arc`, `ScoreAttackMan.arc`, `Yoshi.arc` in `game_data/files/ObjectData`). You can replace those
like any other game file, but the replacement has to be a full model of that character the way the
game expects it, and `model2arc.py` doesn't make one. To play as someone new, add a character
instead. It is much less work and leaves Mario alone.

A mod made for the Wii game as a set of replaced files works the same way: keep
the folders the game uses (`ObjectData/`, `StageData/`, `LayoutData/`, `AudioRes/`...) and put them
straight in your mod's folder. A file the game already has is replaced. A new file in one of the
game's folders is added.

## A new character

A mod folder with a `character.ini` adds a character to the Character list (pause screen, or
**Settings > Gameplay**). Up to 4 mod characters can be on at once.

Here is a whole character mod. The folder and the model are both called Steve to keep it simple:

```
mods/
  Steve/
    character.ini
    icon.tga
    ObjectData/
      Steve.arc          <- holds Steve.bmd
    voices/
      jump/
        hup1.wav
        hup2.wav
      damage/
        ouch.wav
      select/
        hello.wav
```

`character.ini` is a plain text file (make it in Notepad):

```ini
name=Steve
model=Steve
base=mario
```

- `name` is what the game shows. At most 23 letters.
- `model` is the archive's name without `.arc`. With `model=Steve` the game loads
  `ObjectData/Steve.arc` from this mod's folder, and that archive must hold `Steve.bmd` (or `.bdl`).
- `base` is `mario` or `luigi`: whose moves and voice the character starts from.

Only `name` and `model` are needed. These are optional, and 1 always means "the same as Mario":

```ini
; how big the model is drawn (0.1 to 5)
size=1
; how tall the character is next to Mario, for name tags (0.3 to 3)
height=1
; running speed (0.5 to 2)
speed=1
; jump strength (0.5 to 2)
jump=1
; turning speed (0.5 to 2)
turn=1
; pitch of Mario's or Luigi's voice, for moves you gave no clips (0.5 to 2)
voice_pitch=1
```

A line that starts with `;` or `#` is a comment. So is the rest of a line after a space and a `;` or
`#`, which means a name can't contain ` #` or ` ;`: `name=Steve #2` shows as `Steve`.

The model comes from `tools/model2arc.py`, which turns a `.glb` or `.dae` model into an archive:

```
python tools/model2arc.py steve.glb Steve game_data/files "mods/Steve/ObjectData/Steve.arc" --height 130
```

The four things after the script's name are: your model, the name (the same as `model=`), the game's
`files` folder (it is `game_data/files` next to the exe), and where to write the archive. `--height` is
how tall the character stands. Mario is about 136 units tall with his cap (the tool's own help says
about 120; 136 is measured from his model). The script needs Python
with numpy and Pillow (`pip install numpy pillow`).

The character moves by following Mario's skeleton. How to prepare a model for that, with a blocky
character as the example, is in [docs/MODDING_RIGGING.md](docs/MODDING_RIGGING.md).

The icon is `icon.tga` in the mod's folder. See [Icons](#icons).

The voices go in `voices/<move>/` in the mod's folder. There is no character name in between,
because the mod is the character. See [Voices](#voices) for the moves.

## Voices

Put `.wav` files in `<mod>/voices/<character>/<move>/` (or `<mod>/voices/<move>/` for the mod's own new
character). When the character does that move, one of the clips plays at random instead of the usual
voice. Any WAV works: any sample rate, mono or stereo. MP3 and OGG are not read.

The move folders:

| Folder | Plays when |
| --- | --- |
| `jump`, `jump2`, `jump3` | first jump, second jump, high dive |
| `triplejump`, `backflip`, `longjump`, `walljump` | those jumps |
| `spin` | spin |
| `attack` | punch, kick, stomp, throw |
| `groundpound`, `groundpound_land` | ground pound, and landing from it |
| `land` | landings that have a voice |
| `damage`, `burn`, `shock` | getting hurt, by fire, by electricity |
| `death`, `fall` | the last hit, falling out of the stage |
| `effort` | ledge grabs, lifting, pushing, crouching |
| `sleep`, `yawn`, `snore` | standing idle for a long time |
| `select` | picking the character from the list |
| `entrance` | landing at the start of a stage |
| `starget` | getting a Power Star |
| `launch` | Launch Stars, Sling Stars, pipes |
| `surprise`, `relief` | panic, getting back up |

You don't need them all. A move with no clips uses a close one: a back flip uses `jump3`, a burn uses
`damage`, and so on. Start with `jump`, `spin`, `damage`, `death` and `select`.

Two things to know:

- Once a character has any clips of its own, it never speaks in Mario's voice again. A move with no
  clips and no close one is silent.
- If two mods have a voice folder for the same character, the lower mod's whole folder is used. The
  two are not mixed.

## Icons

An icon is a square TGA picture. `tools/icon2tga.py` makes one from a PNG, JPEG or WebP and cuts away
a plain background:

```
python tools/icon2tga.py steve.png "mods/Steve/icon.tga"
python tools/icon2tga.py wario.png "mods/My Mod/icons/wario.tga"
```

The first is the icon of a mod's own new character. The second replaces a built-in character's icon.
Add `--keep-bg` when your picture is already see-through around the character.

If you make the TGA yourself: uncompressed (no RLE), 24 or 32 bits, at most 1024 by 1024. The game
skips any other kind without a message.

## Textures

1. Make an empty folder `mods/textures_dump` and play. Every picture the game draws is saved there once,
   named `<code>_<width>x<height>.png`.
2. Edit or upscale the ones you want. Keep the 16-letter code at the start of the name.
3. Put them in `<mod>/textures/` (subfolders are fine). Bigger pictures are fine too (2x or 4x). They
   must stay PNG.
4. Delete `mods/textures_dump` when you are done, or the game keeps saving pictures.

## Check that the game picked up your mod

### In the game

Open **Settings > Mods**. Your mod's folder must be in the list and On. Select it: if
it adds a character the game can't use, the line at the bottom says which file is wrong. A new
character then shows in the Character list on the pause screen.

### In the log

Every run writes `log.txt` next to `Galaxy2Coop.exe`. Open it in Notepad and search for
your mod's name. These are the lines to look for:

| Line in `log.txt` | Meaning |
| --- | --- |
| `[mods] Steve: on` | The game found the mod's folder and it is on. |
| `[mods] character Steve (Custom 1) from Steve` | `character.ini` and the model are fine. The character is offered. |
| `[mods] Steve: not offered as a character: ...` | Something is wrong. The rest of the line says what. |
| `[mods] Steve: nothing in this folder is used (...)` | The folders inside are in the wrong place or misnamed. |
| `[boot] disc file added: ObjectData/Steve.arc` | The game didn't have this file, and yours was added. |
| `[boot] disc override: ObjectData/Wario.arc` | The game reads this file from your mods. Printed for every file of yours, new or replacing. |
| `[chars] costume Steve made` | The game built the model. Printed when you play as that character. |
| `[chars] costume: 30 of 30 joints follow Mario's` | How many of the model's bones move with Mario. |
| `[chars] voice clips: 412` | The number of voice clips found, all mods together. |
| `[icons] custom1: own icon from ...icon.tga` | The icon file the game used for that character. |
| `[textures] 25 texture pack picture(s)` | The number of HD textures found. |

No `[mods]` line with your mod's name means the game never saw the folder: it isn't directly inside
`mods`, or it has one of the reserved names.

## When something goes wrong

### The mod isn't in Settings > Mods

The folder isn't directly inside `mods` next to the exe you are running, or it is called `icons`,
`voices`, `textures`, `ObjectData` or another name the game keeps for itself.

### The mod is listed and On, but nothing changes

- You didn't restart the game after adding it.
- The files are one folder too deep (`mods/My Mod/My Mod/...`). The log says
  `nothing in this folder is used`.
- A folder is misspelled: `voice` instead of `voices`, `icon` instead of `icons`, a move folder
  the game doesn't know (`jumping` instead of `jump`), a character's long name instead of the short
  one (`Princess Luigi` instead of `princess_luigi`).
- Another mod lower in the list changes the same thing and wins.

### My character isn't in the Character list

Select the mod in Settings > Mods and read the bottom line, or search `log.txt` for
`not offered as a character`. The usual causes:
- `character.ini` is really `character.ini.txt`. Windows hides the ending: turn on "File name
  extensions" in Explorer's View menu.
- `model=Steve` but the file is not at `<mod>/ObjectData/Steve.arc`.
- The archive was renamed after it was made, so the model inside has another name. Make it again with
  `model2arc.py` and the right name.
- Four mod characters are already on.

### The game stops when the character loads

On versions up to 0.9.6 this happens when the model inside the archive isn't named like the archive.
Newer versions refuse the file and tell you. If it still happens with matching names, send `log.txt`
and the newest file from `crash_reports`.

### The character is invisible

- The log says `ObjectData/Steve.arc not found` or `can't be used; Mario's own look`: you then see Mario.
- The model is tiny or huge. Make it again with a sensible `--height` (130 for Mario's size) and keep
  `size=1`.
- The model has its faces pointing inwards. In Blender, recalculate the normals to the outside
  before you export.

### The character stands stiff and slides around like a statue

None of its bones have Mario's names. The log says `0 of N joints follow Mario's`. See the rigging guide.

### The character faces backwards, or its arms are bent wrong

The model wasn't in the pose the game expects when it was exported. See the rigging guide.

### Textures look blurry or the wrong colours

For small pixel-art textures see "Pixel-art textures" in the rigging guide. For HD texture packs, the
file name must still start with the 16-letter code from the dump.

### My icon doesn't show

It isn't an uncompressed 24 or 32 bit TGA. Make it with `tools/icon2tga.py`.

## Playing together online

Everyone should have the same mods on, in the same order. When a player joins and their mods are
different from yours, the game shows a message with the mods that differ. You can still play together,
but things may look different for each of you. A mod character can look like Mario, or like another
mod character, to a player who doesn't have the same mods on in the same order.
