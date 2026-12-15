# Rigging a character for Cosmic Co-op

This guide takes a model you made, a blocky Steve-style character for example, and turns it into a
playable character. It follows on from [MODDING.md](../MODDING.md), which covers where the finished
files go.

The last section, [What was tested](#what-was-tested), says which steps we ran ourselves and which we
did not.

## How a custom character moves

The game never animates your model directly. Mario is still there underneath, hidden, and plays all
his animations. Every frame the game copies the turn of each of Mario's bones onto the bone of your
model that has the same name.

So you don't make any animations. You give your model bones with Mario's names, and it runs, jumps
and spins with him.

A bone with another name doesn't follow anything. It stays stiff on its parent. That is fine for
extras like a backpack or a tail. If no bone at all has one of Mario's names, the character slides
around frozen in its rest pose, and `log.txt` says `0 of N joints follow Mario's`.

## Mario's skeleton

These are Mario's bones as the game has them, read from `Mario.bdl` inside the game's own
`ObjectData/Mario.arc`. The numbers are where each bone sits at rest, in game units: X to Mario's left,
Y up, Z to his front.

```
All_Root                 (0, 0, 0)       on the ground between the feet
  Center                 (0, 59.5, 0)
    JointRoot            (0, 58, -4)     the pelvis
      Hip                (0, 57, -4)
        LegL1            (11.5, 50, -1.7)    left thigh
          LegL2          (11.5, 30.3, -1.7)  left knee
            FootL        (11.5, 15.8, -1.7)  left ankle
        LegR1            (-11.5, 50, -1.7)
          LegR2          (-11.5, 30.3, -1.7)
            FootR        (-11.5, 15.8, -1.7)
      Spine1             (0, 59, -4)
        Spine2           (0, 72, -4)     chest
          Head           (0, 96, -4)     base of the head
            CapPosition > Cap0           Mario's cap
            EyePosition > Eye0           his eyes
            FacePosition > Face0         his face
          ShoulderL      (3, 80, -3)
            ArmL1        (17, 80, -3)    left upper arm
              ArmL2      (32.6, 80, -3)  left elbow
                HandL    (50.6, 80, -3)  left wrist
                  HandL0                 where Mario's hand model hangs
          ShoulderR      (-3, 80, -3)
            ArmR1        (-17, 80, -3)
              ArmR2      (-32.6, 80, -3)
                HandR    (-50.6, 80, -3)
                  HandR0
  PartsControl           (0, 0, 0)
```

Things to take from it:

- L is at plus X. Mario's left arm is `ArmL1`. Seen from the front, it is on the right of your screen.
- The rest pose is a T-pose: arms straight out along X, legs straight down.
- Mario is about 136 units tall with his cap, and his pelvis sits at 58.
- You need 16 of these 30 bones: `JointRoot`, `Spine1`, `Head`, and for each side `LegL1`, `LegL2`,
  `FootL`, `ArmL1`, `ArmL2`, `HandL` (and the same with R). `Spine2` is worth adding. The tool fills in
  the rest.
- The cap, eyes, face and hands are separate models on Mario. Your character doesn't use them. Its
  head, with any hat, is weighted to `Head`. Its hands are part of the arm.

## What the game needs from your model

| | |
| --- | --- |
| File | `.glb` (glTF binary, what Blender exports) or `.dae` |
| Pose | T-pose, facing front, standing on the ground |
| Front | Blender's front view (looking along +Y at a character that faces -Y). In the `.glb` that is +Z |
| Size | Any. `--height` sets how tall it stands in the game |
| Bones | Named like Mario's, see above. At most 4 bones per vertex |
| Faces | Normals pointing out. Blender's exporter turns everything into triangles for you |
| Textures | One picture per material, PNG. Sizes are rounded up to 8, 16, 32... and capped by `--tex-size` (256 unless you say more) |
| See-through | Cut-out only: a pixel is either solid or clear. No half-transparent glass |
| Materials | Only the picture is used. Every material is lit the way Mario's face is. Shine, glow and normal maps are ignored |

## The tools

| Tool | For | Tested here |
| --- | --- | --- |
| `tools/model2arc.py` (in the game's folder) | Turns a `.glb` or `.dae` into the `.arc` the game loads. Needs Python, numpy, Pillow | Yes |
| [Blender](https://www.blender.org/) | Bones, weights, exporting the `.glb` | Yes (5.3) |
| `tools/blender_rig.py` (in the game's folder) | Lets Blender weight a smooth model with no bones automatically | Used for the game's own Wario and Princess Luigi, not rerun for this guide |
| [Blockbench](https://www.blockbench.net/) | Building a blocky model. It exports glTF | No |
| [SuperBMD](https://github.com/RenolY2/SuperBMD) | The Galaxy community's own converter from `.dae` or `.fbx` to `.bmd` / `.bdl` | No |
| WiiExplorer (listed on [Luma's Workshop](https://lumasworkshop.com/wiki/Tools_and_Resources)) | Opens `.arc` files, to look inside one or rename a model | No |

`model2arc.py` does the conversion and the packing in one step, so you don't need SuperBMD or
WiiExplorer. They are named because Galaxy modders already know them. An archive built with them
should work if the model inside is named like the archive and its bones are named like Mario's, but we
have not tried one.

## Step by step: a blocky character

A Steve-style character is six boxes: head, body, two arms, two legs. Each box moves as one stiff
piece. That makes the weights easy, because every box belongs to exactly one bone.

### 1. Get the model into Blender in a T-pose

Build it in Blender, or build it in Blockbench and export glTF, then import that into Blender
(File > Import > glTF).

Check three things:

- The character faces you in front view (numpad 1).
- It stands on the grid's centre, feet at height zero.
- The arms point straight out to the sides. Minecraft models usually come with the arms down. Rotate
  each arm box up 90 degrees around the shoulder.

Use your own skin picture. Don't share a mod that contains Mojang's or Nintendo's files.

### 2. Add the bones

Add an armature (Add > Armature) and, in Edit Mode, build these bones. A bone starts at its joint and
ends where the next one starts. Names must match exactly, capitals included.

| Bone | Starts at | Parent |
| --- | --- | --- |
| `JointRoot` | top of the legs, middle of the body | none |
| `Hip` | same place | `JointRoot` |
| `LegL1` | top of the left leg | `Hip` |
| `LegL2` | middle of the left leg (the knee) | `LegL1` |
| `FootL` | just above the sole | `LegL2` |
| `Spine1` | just above the legs | `JointRoot` |
| `Spine2` | middle of the body | `Spine1` |
| `Head` | bottom of the head | `Spine2` |
| `ArmL1` | where the left arm meets the body | `Spine2` |
| `ArmL2` | middle of the left arm (the elbow) | `ArmL1` |
| `HandL` | near the end of the left arm | `ArmL2` |

Then the same for the right side with `R`. The left side is the one at plus X, on the right of your
screen in front view.

The knee, ankle, elbow and wrist bones have nothing weighted to them on a blocky character. They
still have to exist, because `--mario-rig` (step 5) refuses a skeleton without them.

### 3. Weights: one box, one bone

Parent every box to the armature (select the boxes, then the armature, Ctrl+P, **With Empty Groups**).
Then, for each box, select all its vertices in Edit Mode and assign them at weight 1 to one vertex
group:

| Box | Vertex group |
| --- | --- |
| Head, with hat and hair layer | `Head` |
| Body | `Spine2` |
| Left arm | `ArmL1` |
| Right arm | `ArmR1` |
| Left leg | `LegL1` |
| Right leg | `LegR1` |

Don't use "With Automatic Weights" for a blocky character. It blends each box between two bones and
the boxes bend and shear.

### 4. Export

File > Export > glTF 2.0, format **glTF Binary (.glb)**, with the defaults. The textures go inside the file.

### 5. Convert

Open a terminal in the game's folder (the one with `Galaxy2Coop.exe`):

```
python tools/model2arc.py steve.glb Steve game_data/files "mods/Steve/ObjectData/Steve.arc" --height 130 --mario-rig --tex-size 512
```

- `Steve` is the model's name. It must be the same as `model=` in `character.ini`, and the archive
  must be called `Steve.arc`.
- `game_data/files` is the game's own files folder. The tool reads Mario's skeleton and his material
  from your copy of the game.
- `--height 130` makes the character 130 units tall. Mario is 136 with his cap.
- `--mario-rig` rebuilds your skeleton on Mario's 30 bones. Use it whenever your model has bones.
- `--tex-size 512` allows textures up to 512 pixels. See the pixel-art note below.

The tool prints what it did. `Mario's skeleton: ...; pelvis height 48.8 (Mario 58.0)` means it worked.
`--mario-rig: no joint for Mario's LegL2` means a bone is missing or misnamed. Fix the name in
Blender, or tell the tool which of your bones it is: `--rig-map LegL2=leftKnee,ArmL1=leftArm`.

### 6. Add the character and check

Make `mods/Steve/character.ini`:

```ini
name=Steve
model=Steve
```

Start the game, check **Settings > Mods**, pick Steve from the Character list. In `log.txt` you want:

```
[mods] character Steve (Custom 1) from Steve
[chars] costume Steve made
[chars] costume on Mario's skeleton layout
[chars] costume: 30 of 30 joints follow Mario's
```

## Pixel-art textures

A 64 by 64 skin comes out blurred. The game smooths textures when it draws them, and its texture
format stores colour in blocks of 4 by 4 pixels.

Enlarge the skin 8 times to 512 by 512 with no smoothing ("Nearest Neighbor" in any paint
program) before you export, and convert with `--tex-size 512`. Each skin pixel is then an 8 by 8
square of one colour, and the edges stay sharp. We tried both: the small one is a smear, the enlarged
one shows every pixel.

The hat and jacket layer of a skin is cut-out, which works. Keep each of its pixels fully solid or
fully clear.

## Blocky-character pitfalls

- Few bones. A Minecraft-style rig usually has six: head, body, arms, legs. The converter needs sixteen. Add
  the knee, ankle, elbow and wrist bones even though nothing is weighted to them.
- Bone names. `head`, `leftArm`, `right_leg` match nothing. Rename them, or use `--rig-map`.
- No fingers and no separate hands. Mario's hands are their own models and the game leaves them off
  your character. The end of the arm box is the hand. Because the whole arm is on `ArmL1`, the arm
  doesn't bend at the elbow.
- Cap and face parts. Mario's cap, eyes and face bones carry nothing on your model. Anything on
  the head, a hat included, goes on `Head`.
- Legs apart. Mario stands with his feet apart, and your character takes that stance too. Two leg
  boxes that touch in the T-pose open into an upside-down V. Nothing is wrong with the model when you see that.
- No skeleton at all. If you export the T-posed boxes with no armature, the tool fits a skeleton
  itself and the character does move. On our test figure the legs sheared and merged into a skirt
  shape, because the tool spreads each vertex over two bones. Smooth, rounded characters do better
  with that. For boxes, do the six vertex groups by hand.
- Power-ups. A power-up recolours the character's textures instead of changing its shape. On a
  blocky skin the colours may land in odd places. We have not checked this.

## What was tested

Everything here was run on 2026-12-06 with a throwaway figure of six coloured boxes that we generated
for the purpose. No Minecraft or Nintendo model was used.

Tested, in the game:

- A `.glb` with Mario-named bones and one bone per box, converted with `--mario-rig`: loads, all 30
  joints follow, and the figure stands, walks, jumps, spins and back flips on the Starship.
- The same figure built in Blender 5.3 by script (boxes, armature, vertex groups, glTF export with
  default settings): loads and moves the same, facing the right way with left and right correct. With
  and without `--mario-rig`.
- The same boxes with no skeleton: loads and moves, with the leg problem described above.
- Bones with other names: the figure loads and stays frozen, and the log says so. `--mario-rig`
  refuses the file and names the missing bone. `--rig-map` fixes it.
- A 64 pixel texture against the same texture enlarged to 512.
- An archive renamed after it was made, a `model=` with no file, a misspelled key in
  `character.ini`, a mod unpacked one folder too deep: each is refused or reported in `log.txt` and the
  game keeps running.

Not tested:

- A real Minecraft skin, and a model exported from Blockbench. We did not run Blockbench at all.
- Clicking through Blender by hand. Our Blender test was a script that does the same steps.
- SuperBMD, WiiExplorer and archives made with them.
- Power-ups, swimming, riding Yoshi and co-op with the test figure. The game's own costume characters
  go through the same code and do these, so we expect them to work.
- `.dae` input for a blocky model.
