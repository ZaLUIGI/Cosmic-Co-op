#!/bin/sh
# Optional SteamOS entry point when the Steam runtime shadows host libraries.
# Locate the installed launcher relative to this script, even from Game Mode.
set -eu
root=$(CDPATH= cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$root/target/release" || exit 1
if [ ! -x ./sb4-launcher ]; then
    printf '%s\n' 'Build FaceShip in Desktop Mode before starting it in Steam.' >&2
    exit 1
fi
# Leave Steam Input, the display server, Vulkan driver and device environment intact.
unset LD_LIBRARY_PATH LD_PRELOAD
exec ./sb4-launcher "$@"
