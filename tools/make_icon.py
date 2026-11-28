#!/usr/bin/env python3
"""Builds the optional local Windows icon for Galaxy2Coop.exe from any picture.

usage: make_icon.py <image> [--crop left,top,right,bottom] [--out local/galaxy2coop.ico]

The output folder (SMG-CosmicCoop/local/) is git-ignored: the icon stays on this machine. CMake embeds
local/galaxy2coop.ico in the executable when the file exists (re-run the CMake configure step
after creating it for the first time).
"""

import argparse
import os

from PIL import Image, ImageDraw

SIZES = [16, 24, 32, 40, 48, 64, 128, 256]


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ap = argparse.ArgumentParser()
    ap.add_argument("image")
    ap.add_argument("--crop", help="left,top,right,bottom in source pixels")
    ap.add_argument("--out", default=os.path.join(here, "..", "local", "galaxy2coop.ico"))
    args = ap.parse_args()

    im = Image.open(args.image).convert("RGB")
    if args.crop:
        im = im.crop(tuple(int(v) for v in args.crop.split(",")))
    im = im.resize((256, 256), Image.LANCZOS).convert("RGBA")

    # Rounded corners, drawn 4x and reduced for a smooth edge.
    mask = Image.new("L", (1024, 1024), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, 1023, 1023), radius=150, fill=255)
    im.putalpha(mask.resize((256, 256), Image.LANCZOS))

    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    im.save(args.out, format="ICO", sizes=[(s, s) for s in SIZES])
    print("wrote", os.path.normpath(args.out))


if __name__ == "__main__":
    main()
