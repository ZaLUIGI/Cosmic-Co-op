#!/bin/bash
# Save profiles test: makes 5 profiles in a fresh saves folder (profile 1 imported from
# bin/saves/profile1's GameData.bin when there is one, the others new games), launches profile 4
# straight away (--profile), and checks that the file select was skipped (the game's own log),
# that profile 4's .bin was written (a new game's file is created and saved at once) and that no
# other profile's files changed. Screenshots in <work>/shots.
#
#   tools/save_profiles_test.sh [work folder] [seconds]
#   G2C_EXE=<path> (another build), SKIP=1 (profile 4 skips the prologue: starts on Starship Mario)
set -u
REPO="$(cd "$(dirname "$0")/.." && pwd)"
W="${1:-$REPO/build/coop_test/profiles}"
SECS="${2:-45}"
EXE="$(realpath "${G2C_EXE:-$REPO/bin/Galaxy2Coop.exe}")"
rm -rf "$W" && mkdir -p "$W/saves" "$W/shots"
W="$(cd "$W" && pwd)"
export G2C_SAVES_DIR="$(cygpath -w "$W/saves")"
printf "window_mode=windowed\npause_unfocused=off\n" > "$W/settings.ini"
OLD="$REPO/bin/saves/profile1/title/00010000/53423445/data/GameData.bin"
ids=()
if [ -f "$OLD" ]; then
    ids+=("$("$EXE" --import-gamedata "$(cygpath -w "$OLD")" | grep -E '^save-' | head -1)")
else
    ids+=("$("$EXE" --new-profile "Alpha" | grep -E '^save-')")
fi
for n in Bravo Charlie Delta Echo; do
    extra=""
    [ "$n" = Delta ] && [ -n "${SKIP:-}" ] && extra="--skip-prologue"
    ids+=("$("$EXE" --new-profile "$n" $extra | grep -E '^save-')")
done
echo "profiles: ${ids[*]}"
"$EXE" --list-profiles | grep save-
P4="${ids[3]}"
before="$(cd "$W/saves/profiles" && sha1sum * | sort)"
(cd "$W" && G2C_SETTINGS="$(cygpath -w "$W/settings.ini")" G2C_SCREENSHOTS="$(cygpath -w "$W/shots");${SHOTS:-6,10,14,18,22,26,30,36,42}" \
    G2C_LOG_FILE="$(cygpath -w "$W/game.log")" G2C_WINDOW_SIZE=900x506 G2C_IGNORE_MOUSE=1 \
    G2C_MUTE=1 timeout "$SECS" "$EXE" --profile "$P4" > "$W/out.log" 2>&1)
after="$(cd "$W/saves/profiles" && sha1sum * | sort)"
echo "== the game's log"
grep -aE "\[autofile\]|\[warp\]|\[phase\] (decide|in-game)" "$W/game.log"
grep -E "\[profiles\]" "$W/out.log"
echo "== changed files (profiles/)"
diff <(echo "$before") <(echo "$after") | grep -E '^[<>]' | awk '{print $1, $3}'
fail=0
grep -aq "\[autofile\] file 1 " "$W/game.log" || { echo "FAIL: the file select was not skipped"; fail=1; }
[ -f "$W/saves/profiles/$P4.bin" ] || { echo "FAIL: profile 4 has no .bin"; fail=1; }
for i in 0 1 2 4; do
    id="${ids[$i]}"
    for ext in bin ini; do
        f="$W/saves/profiles/$id.$ext"
        [ -f "$f" ] || continue
        b="$(echo "$before" | grep " $id.$ext\$" | awk '{print $1}')"
        a="$(echo "$after" | grep " $id.$ext\$" | awk '{print $1}')"
        [ "$a" = "$b" ] || { echo "FAIL: $id.$ext changed"; fail=1; }
    done
done
ls "$W/saves/backups/$P4" 2>/dev/null | sed 's/^/backup: /'
[ $fail = 0 ] && echo "PASS: only profile 4 ($P4) was written; the file select was skipped"
exit $fail
