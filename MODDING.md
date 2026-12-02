# Modding Cosmic Co-op

Mods go in the `mods` folder next to `Galaxy2Coop.exe`. Give each mod its own folder:

```
mods/
  My HD Textures/
  Bowser Jr/
  Funny Voices/
```

Turn mods on or off in **Settings > Mods**. You can also change their order there: when two mods change
the same thing, the one lower in the list wins. Changes apply the next time you start the game.

Nothing from the game itself goes into a mod you share. Only share files you made or are allowed to share.

## What a mod folder can hold

A mod folder can hold any of these, in any mix:

| Put this in your mod folder | What it does |
| --- | --- |
| `textures/<name>.png` | Replaces a picture in the game (HD texture packs). See "Textures" below. |
| `icons/<character>.tga` | Replaces a character's head icon on the HUD and name tags. |
| `voices/<character>/<move>/*.wav` | Gives a character new voice clips. See "Voices" below. |
| `ObjectData/<Name>.arc` | A character model (see `tools/model2arc.py`), or any of the game's own files. |
| Any other game file | Replaces that file. Use the same folders as the game's `files` folder, for example `LayoutData/...` or `StageData/...`. A new file in one of the game's folders is added. |
| `character.ini` | Makes the mod a new playable character. See "New characters" below. |

`<character>` is the character's short name: `mario`, `luigi`, `wario`, `waluigi`, `toad`,
`princess_luigi`, `peach`, `rosalina`, `chimp`, `yoshi`, `daisy`.

The game's own character pack lives straight in `mods/` (`mods/ObjectData`, `mods/icons`,
`mods/voices`) and is always on. Mods in their own folders go on top of it.

## Textures

1. Make a folder `mods/textures_dump` and play. Every picture the game draws is saved there once, named
   `<code>_<width>x<height>.png`.
2. Edit or upscale the pictures you want. Keep the 16-letter code at the start of the name.
3. Put them in `mods/<Your mod>/textures/` (subfolders are fine). Bigger pictures are fine too (2x or 4x).
4. Delete `mods/textures_dump` when you are done, or the game keeps saving pictures.

## Voices

Put `.wav` files in `mods/<Your mod>/voices/<character>/<move>/`. When the character does that move,
one of the clips plays at random instead of the usual voice.

Moves: `jump`, `jump2`, `jump3`, `spin`, `groundpound`, `land`, `damage`, `death`, `effort`, `sleep`,
`select` (played when you pick the character), and the more exact ones `walljump`, `triplejump`,
`backflip`, `longjump`, `attack`, `groundpound_land`, `entrance`, `burn`, `shock`, `fall`, `yawn`,
`snore`, `starget`, `launch`, `surprise`, `relief`. A move with no clips uses a close one (a back flip
uses `jump3`, a burn uses `damage`...). Any WAV works: any sample rate, mono or stereo.

If two mods both have voices for the same character, the one lower in the list wins.

## Icons

`python tools/icon2tga.py <picture> "mods/<Your mod>/icons/<character>.tga"` turns a picture
(PNG, JPEG, WebP) into an icon. It cuts away a plain background for you.

## New characters

A mod folder with a `character.ini` adds a new character to the Character list (on the pause screen).
Up to 4 mod characters can be on at once.

```
mods/
  Bowser Jr/
    character.ini
    ObjectData/BowserJr.arc
    icon.tga
    voices/jump/hup.wav
    voices/spin/...
```

`character.ini`:

```ini
name=Bowser Jr      ; the name shown in the game
model=BowserJr      ; ObjectData/BowserJr.arc in this folder
base=mario          ; mario or luigi: whose moves and voice the character uses
size=1              ; how big the model is drawn (1 = as made)
height=1            ; how tall the character is next to Mario (1 = Mario), for name tags
speed=1             ; running speed (1 = Mario's)
jump=1              ; jump strength (1 = Mario's)
voice_pitch=1       ; pitch of Mario's or Luigi's voice, for moves with no clips of its own
```

Only `name` and `model` are needed. The rest can be left out.

- **The model.** Make it with `tools/model2arc.py` from a model you own (`.glb` or `.dae` with its
  textures). The `<Name>` you give the tool must match `model=` in `character.ini`:

  ```
  python tools/model2arc.py bowserjr.glb BowserJr <your game's files folder> "mods/Bowser Jr/ObjectData/BowserJr.arc" --height 100
  ```

  The model's joints follow Mario's, matched by name. A model without a skeleton, standing in a T-pose,
  gets Mario's skeleton fitted to it. Mario is about 120 units tall.
- **The icon** is `icon.tga` in the mod folder (made with `tools/icon2tga.py`).
- **The voices** go in `voices/<move>/` in the mod folder (no character name in between).

## Playing together online

Everyone should have the same mods on. When a player joins and their mods are different from yours,
the game shows a message with the mods that differ. You can still play together, but things may look
different for each of you. For example, a mod character can look like Mario, or like another mod
character, to a player who doesn't have the same mods on in the same order.

