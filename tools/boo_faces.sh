#!/bin/bash
# Wario's and Waluigi's brows and moustache worn on Mario's Boo in the crown's place, as a Boo's own
# relief like Mario's and Luigi's (their white, grey-blue at the edges); the eyes are the Boo's own.
#   tools/boo_faces.sh <wario.glb> <Waluigi.dae> <Waluigi's textures folder> <disc files>
# Pieces of their own mesh: the moustache halves as whole islands, and the face round the eyes with
# only the big dark blobs of its texture left (the brows, not the pupils; Waluigi's only what is seen
# from the front, not his cap or nose). The brows are anchored on the eyes' middle and placed over the
# Boo's eyes (1.2 times their spacing), the moustache on its middle's top, under the Boo's nose.
set -e
cd "$(dirname "$0")/.."
WARIO=$1 WALUIGI=$2 WTEX=$3 FILES=$4
python tools/model2arc.py "$WARIO" WarioFace "$FILES" costumes/ObjectData/WarioFace.arc --height 30 --tex-rim --part '^$' \
    --keep-dark '^71$=0.002' --keep-dark '^73$' --ghost . \
    --part-piece '{"materials": "^71$", "box": [-0.066, 0.066, 0.131, 0.2, 0.25, 1], "anchor": [0.00075, 0.14921, 0.30007], "scale": 490.36, "at": [0.0, -32.06, 58.8]}' \
    --part-piece '{"front_normals": true, "islands": [[-0.08, -0.004, 0.1, 0.145, 0.26, 0.32], [0.004, 0.08, 0.1, 0.145, 0.26, 0.32]], "anchor": [0.0, 0.12482, 0.31851], "scale": [572.092, 572.092, 240.0], "at": [0.0, -58.8, 63.53]}'
python tools/model2arc.py "$WALUIGI" WaluigiFace "$FILES" costumes/ObjectData/WaluigiFace.arc --textures "$WTEX" --height 30 --tex-rim --tex-size 512 --part '^$' \
    --keep-dark '.=0.003' --ghost . \
    --part-piece '{"box": [-2.45, 2.45, 19, 21.6, 1, 1000], "notislands": [[-2.4, 2.4, 19.5, 23.7, -2.0, 4.0], [-0.7, 0.7, 18.4, 20.1, 2.5, 4.1], [-2.4, 2.4, 18.4, 20.7, 0.9, 2.9]], "visible": true, "anchor": [0.0, 19.99812, 2.60583], "scale": 14.379, "at": [0.0, -32.06, 58.8]}' \
    --part-piece '{"front_normals": true, "islands": [[-2.4, -0.2, 18.4, 20.7, 0.9, 2.9], [0.2, 2.4, 18.4, 20.7, 0.9, 2.9]], "anchor": [0.0, 18.98788, 2.80592], "scale": [14.0, 16.775, 5.0], "at": [0.0, -54.1, 62.5]}'
