#!/bin/bash
# Online co-op loopback test: two copies of the game on this PC. A hosts as Wario ("HostWario") on a
# save profile (save_profiles.hpp; imported from bin/saves/profile1 the first time, or PROFILE_A=<id>,
# HOST_NEW=1 for a new game) and goes to the Starship; B joins 127.0.0.1 as Waluigi ("ClientWaluigi")
# with an empty saves folder: it gets the host's save in memory and starts in the host's stage. No
# file select on either (CLASSIC=1: both on their own NAND copy, scripted through the file select as
# before). At the end the script checks that B's saves folder is still empty.
# A runs, jumps and spins (a virtual gamepad); each takes screenshots of the other's puppet and
# name tag, and logs where it sees the other player (G2C_COOP_LOG) and its frame rate.
#
#   tools/coop_loopback_test.sh [work folder] [seconds]
#   CHAR_A=mario CHAR_B=luigi tools/coop_loopback_test.sh ...   (other characters; names follow)
#   NAME_A=Mario NAME_B=Luigi (the in-game names; default Host<char> / Client<char>)
#   WIN_SIZE=1280x720 (each window; default 900x506), off the screen (ONSCREEN=1: on it)
#   WARP=IslandFleetGalaxy:1 (the host's stage, not the Starship); WARP_B: B's own (by default B follows the host)
#   WORLD_TEST_A/B="stargot:1@80" (G2C_WORLD_TEST; "hurt[:fire|electric|freeze]@t": an enemy's hit), WARP_TO_A/B="0@70" (G2C_WARP_TO), G2C_SHOW_PLAYERS=1 (the Tab list)
#   STILL=1 (nobody moves), MOVES_B_EXTRA=",45:lx=1,45.9:lx=0" (more input for B; MOVES_A_EXTRA for A), SHOTS_ALL=t1,t2,...
#   (the same moments on both copies: B's times are shifted by JOIN_DELAY)
#   DISCORD_REAL=1 (the copies show on this PC's real Discord; by default only G2C_DISCORD_PIPE stand-ins do)
#   QOL_A=yoshi_color=blue QOL_B=toad_color=purple (more settings for A / B, as G2C_QOL takes them)
#   G2C_EXE=<path> (another build of Galaxy2Coop.exe: one in a second folder while bin/ is in use)
#   ROOM=1 (host with a room code through tools/coop_relay, B joins with it), FORCE_RELAY=1 (B only through the relay)
#   PUBLIC=1 (with ROOM=1: A hosts a public session; B joins the first one the relay lists, --join-public, not by its code)
#   ROOM_SERVER_IN_A=1 (with ROOM=1: A runs the room server itself, --room-server, instead of tools/coop_relay)
#   RELAY_PORT=27017 (with ROOM=1: the relay on another port than 27016), HOST_PORT=27215 (the host on another port than 27015)
#   RELAY_LIST=127.0.0.1:27099,127.0.0.1:27017 (with ROOM=1: the games get this room-server list, tried in order; default the one relay),
#   RELAY_LATE_PORT=27017 (a second relay, started once the host has its code: so a joiner whose list starts elsewhere falls through to it)
#   KEYS_A="a66:return,a68:w" / KEYS_B (G2C_INPUT_SCRIPT with a main-menu-independent clock: "a<s>:<key>" s seconds after start, "^w" a release),
#   ENV_A="G2C_CHAT_TEST=71:hello" / ENV_B (text typed into the chat box at that second, as text input events)
#   STARS=race (the host's Stars setting Race; default shared)
#   FREE_ROAM=1 (the host's mode Free Roam: B starts on its own, follows no one; default Shared Campaign)
#   PARTY="hideseek:TropicalResortGalaxy:1;hide=8;seek=40;seeker=0" (G2C_PARTY on A: a Hide and Seek party that starts its first
#   round by itself, `start=<s>` (default 15 s) once B is here; seeker=<id> picks the first seeker; WARP_TO_A="1@70" puts a seeker A
#   on hider B; WORLD_TEST_B="hs:claim:0@70" has B claim a catch with player 0; "return:0@70" the Tab list's Return to the round's start
#   (return:n: checkpoint n; "onto:RestartObj@t" touches a flag); the [party] lines are in the summary)
#   CHAR_C=peach (a third copy, C, joins like B, 2 s after it or JOIN_DELAY_C=<s>; QOL_C,WORLD_TEST_C, WARP_TO_C, MOVES_C=",t:axis=v,...",
#   ENV_C="G2C_PICK=2900:rosalina G2C_AUTO_YES=1": more environment for C only)
#   JOIN_DELAY=60 tools/coop_loopback_test.sh ...   (B joins once A is in the Starship: A shows B
#                                                  with a spare puppet; B runs and jumps, A takes
#                                                  the screenshots)
#
# Needs bin/Galaxy2Coop.exe, an imported game, save profile 1 (bin/saves/profile1) with a game
# file in slot 1, and mods/ObjectData/Wario.arc and Waluigi.arc. Results: <work>/a and <work>/b
# (shots*/, game*.log, out*.log). Windows (Git Bash).
set -u
REPO="$(cd "$(dirname "$0")/.." && pwd)"
W="${1:-$REPO/build/coop_test}"
mkdir -p "$W" && W="$(cd "$W" && pwd)"
SECONDS_TO_RUN="${2:-100}"
EXE="$(realpath "${G2C_EXE:-$REPO/bin/Galaxy2Coop.exe}")"
RUN="$(date +%H%M%S)"
CLASSIC="${CLASSIC:-}"
CHAR_A="${CHAR_A:-wario}" CHAR_B="${CHAR_B:-waluigi}"
NAME_A="${NAME_A:-Host${CHAR_A^}}" NAME_B="${NAME_B:-Client${CHAR_B^}}"
CHAR_C="${CHAR_C:-}" NAME_C="Third${CHAR_C^}"
WHO="a b"
[ -n "$CHAR_C" ] && WHO="a b c"
for who in $WHO; do
    mkdir -p "$W/$who"
    [ -f "$W/$who/settings.ini" ] || echo "window_mode=windowed" > "$W/$who/settings.ini"
    # test copies stay off the real Discord status (the owner's): G2C_DISCORD_PIPE stand-ins in its ENV_, or DISCORD_REAL=1, keep it on
    envw="ENV_${who^^}"; envw="${!envw:-}"
    sed -i '/^discord_status=/d;/^pause_unfocused=/d' "$W/$who/settings.ini"
    echo "pause_unfocused=off" >> "$W/$who/settings.ini"  # (they run in the background, which would pause them)
    case "$envw" in *G2C_DISCORD_PIPE*) ;; *) [ -n "${DISCORD_REAL:-}" ] || echo "discord_status=0" >> "$W/$who/settings.ini" ;; esac
    if [ -n "$CLASSIC" ] && [ ! -d "$W/$who/nand" ]; then
        mkdir -p "$W/$who/nand"
        cp -r "$REPO/bin/saves/profile1/." "$W/$who/nand/"
    fi
    mkdir -p "$W/$who/saves"
    mkdir -p "$W/$who/shots$RUN"
    # the title menu remembers the last choice (remember_menu): the script's Enter is Play Solo
    sed -i 's/^last_menu_item=.*/last_menu_item=0/' "$W/$who/settings.ini"
    # the host's mode: Shared Campaign (B follows A's stage), or Free Roam with FREE_ROAM=1
    sed -i '/^coop_mode=/d' "$W/$who/settings.ini"
    echo "coop_mode=$([ -n "${FREE_ROAM:-}" ] && echo free_roam || echo shared_campaign)" >> "$W/$who/settings.ini"
    # the host's Stars setting: shared (default) or STARS=race (the Race scoreboard)
    sed -i '/^coop_stars=/d' "$W/$who/settings.ini"
    echo "coop_stars=${STARS:-shared}" >> "$W/$who/settings.ini"
done
export SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS=1
export G2C_NO_UPNP=1  # tests never touch the real router
[ -z "${SOUND:-}" ] && export G2C_MUTE=1  # copies are silent (SOUND=1 to hear them)
# A's save profile; B's saves folder starts empty (its listing is compared at the end)
PROFILE_A="${PROFILE_A:-}"
if [ -z "$CLASSIC" ] && [ -z "$PROFILE_A" ]; then
    OLD="$REPO/bin/saves/profile1/title/00010000/53423445/data/GameData.bin"
    if [ -n "${HOST_NEW:-}" ] || [ ! -f "$OLD" ]; then
        PROFILE_A="$(G2C_SAVES_DIR="$(cygpath -w "$W/a/saves")" "$EXE" --new-profile "Host save" | grep -E '^save-')"
    else
        PROFILE_A="$(G2C_SAVES_DIR="$(cygpath -w "$W/a/saves")" "$EXE" --list-profiles | grep -E '^save-' | head -1 | cut -f1)"
        [ -n "$PROFILE_A" ] || PROFILE_A="$(G2C_SAVES_DIR="$(cygpath -w "$W/a/saves")" "$EXE" --import-gamedata "$(cygpath -w "$OLD")" | grep -E '^save-' | head -1)"
    fi
    echo "host profile: $PROFILE_A"
fi
B_SAVES_BEFORE="$(cd "$W/b/saves" && find . -type f -exec sha1sum {} + | sort)"
SHOTS="60,66,72,78,86,95"
KEYS="1:return,1.2:^return"  # (classic) Play Solo on the main menu
# The file select, with the right stick as the pointer: file 1, then Start (its hit box begins at
# x = 0.585, so the pointer goes well inside), pressed until the screen answers.
PICK="0:attach,5:rx=-1,5.23:rx=0,5.6:south=1,5.8:south=0,8:rx=1,8:ry=1,8.45:ry=0,8.65:rx=0"
for t in $(seq 9 2 29); do PICK="$PICK,$t:south=1,$t.2:south=0"; done
# save profiles and joining need neither: the game starts in the save by itself
[ -z "$CLASSIC" ] && KEYS="" PICK="0:attach"
# A on the ship: jumps, spins and short side steps (walking forward reaches the helm: World Map)
MOVES="40:south=1,40.3:south=0,42:west=1,42.2:west=0,44:lx=1,45:lx=0,46:south=1,46.4:south=0,48:west=1,48.2:west=0,50:lx=-1,51:lx=0,52:ly=1,52.6:ly=0,54:south=1,54.3:south=0,56:west=1,56.2:west=0,58:lx=1,58.8:lx=0,60:south=1,60.3:south=0"
launch() {  # who, character, window x, vpad, args...
    local who=$1 ch=$2 x=$3 vpad=$4
    shift 4
    local extra warp
    local wtest wto
    if [ "$who" = a ]; then extra="${QOL_A:-}" warp="${WARP_A:-${WARP:-Starship}}" wtest="${WORLD_TEST_A:-}" wto="${WARP_TO_A:-}"
    elif [ "$who" = c ]; then extra="${QOL_C:-}" warp="" wtest="${WORLD_TEST_C:-}" wto="${WARP_TO_C:-}"
    else extra="${QOL_B:-}" warp="${WARP_B:-}" wtest="${WORLD_TEST_B:-}" wto="${WARP_TO_B:-}"; fi
    [ -n "$CLASSIC" ] && [ "$who" = b ] && warp="${WARP_B:-${WARP:-Starship}}"
    [ "$who" = a ] && [ -n "${KEYS_A:-}" ] && KEYS="$KEYS_A"
    [ "$who" = b ] && [ -n "${KEYS_B:-}" ] && KEYS="$KEYS_B"
    local saves=(G2C_SAVES_DIR="$(cygpath -w "$W/$who/saves")")
    [ -n "$CLASSIC" ] && saves=(G2C_NAND="$(cygpath -w "$W/$who/nand")")
    local envx=()
    # the windows open far off every screen (a second monitor can sit left of the main one; ONSCREEN=1: on it)
    [ -z "${ONSCREEN:-}" ] && x=$((x - 8000))
    [ "$who" = c ] && read -ra envx <<< "${ENV_C:-}"
    [ "$who" = a ] && read -ra envx <<< "${ENV_A:-}"
    [ "$who" = b ] && read -ra envx <<< "${ENV_B:-}"
    (cd "$W/$who" && env "${saves[@]}" "${envx[@]}" G2C_SETTINGS="$(cygpath -w "$W/$who/settings.ini")" \
        G2C_QOL="character=$ch${extra:+,$extra}" G2C_WARP="$warp" G2C_WORLD_TEST="$wtest" G2C_WARP_TO="$wto" G2C_INPUT_SCRIPT="$KEYS" G2C_VPAD="$vpad" \
        G2C_SCREENSHOTS="$(cygpath -w "$W/$who/shots$RUN");$SHOTS" G2C_LOG_FILE="$(cygpath -w "$W/$who/game$RUN.log")" \
        G2C_WINDOW_SIZE=${WIN_SIZE:-900x506} G2C_WINDOW_POS=$x,60 G2C_IGNORE_MOUSE=1 G2C_COOP_LOG=1 G2C_GUI_STATS=1 G2C_NO_CRASH_BOX=${G2C_NO_CRASH_BOX:-1} \
        "$EXE" "$@" > "$W/$who/out$RUN.log" 2>&1 &)
}
[ -n "${PARTY:-}" ] && ENV_A="${ENV_A:-} G2C_PARTY=$PARTY"
JOIN_DELAY="${JOIN_DELAY:-2}"
if [ "$JOIN_DELAY" -gt 10 ]; then
    # mid-stage: B moves; A's screenshots while B does (B's 40..60 s, on A's clock)
    SHOTS_A="$(for s in 42 46 50 54 58 62; do printf '%s,' $((JOIN_DELAY + s)); done)"
    SHOTS_A="${SHOTS_A%,}" SHOTS_B="$SHOTS" MOVES_B=",$MOVES"
else
    SHOTS_A="$SHOTS" SHOTS_B="$SHOTS" MOVES_B=""
fi
# STILL=1: nobody moves (idle animations); SHOTS_ALL=t1,t2,...: both copies' screenshot times
MOVES_A=",$MOVES"
if [ -n "${STILL:-}" ]; then MOVES_A="" MOVES_B=""; fi
# MOVES_B_EXTRA=",t:axis=v,...": more for B (with STILL: B steps aside, A idles)
MOVES_B="${MOVES_B}${MOVES_B_EXTRA:-}"
MOVES_A="${MOVES_A}${MOVES_A_EXTRA:-}"
# SHOTS_ALL: the same moments on both (B's clock starts JOIN_DELAY seconds later)
if [ -n "${SHOTS_ALL:-}" ]; then
    SHOTS_A="$SHOTS_ALL"
    SHOTS_B="$(echo "$SHOTS_ALL" | tr ',' '\n' | awk -v d="$JOIN_DELAY" '{printf "%s%.3f", (NR > 1 ? "," : ""), $1 - d}')"
fi
# ROOM=1: through a room code (tools/coop_relay, started here on 127.0.0.1:$RELAY_PORT, 27016 by
# default): A hosts with a code, B joins with that code (FORCE_RELAY=1: B never connects directly,
# only through the relay; on one PC both players come from 127.0.0.1, so it goes through the relay
# anyway, as behind a tunnel)
RELAY_PORT="${RELAY_PORT:-27016}"
RELAY_LIST="${RELAY_LIST:-127.0.0.1:$RELAY_PORT}"   # what the games get (--relay): may be a comma list
# HOST_PORT=27215: the host on another port than 27015 (a game hosted on this PC keeps its own)
HOST_PORT="${HOST_PORT:-27015}"
HOST_ARGS=(--host "$HOST_PORT") JOIN_ARGS=(--join "127.0.0.1:$HOST_PORT")
[ -n "$PROFILE_A" ] && HOST_ARGS+=(--profile "$PROFILE_A")
RELAY_EXE="$REPO/tools/coop_relay/build/Release/coop_relay.exe"
if [ -n "${ROOM:-}" ]; then
    if [ -z "${ROOM_SERVER_IN_A:-}" ]; then
        "$RELAY_EXE" --port "$RELAY_PORT" > "$W/relay$RUN.log" 2>&1 &
        RELAY_PID=$!
        sleep 0.5
    fi
    HOST_ARGS=(--host "$HOST_PORT" --room --relay "$RELAY_LIST")
    [ -n "$PROFILE_A" ] && HOST_ARGS+=(--profile "$PROFILE_A")
    [ "${PUBLIC:-}" = 1 ] && HOST_ARGS+=(--public)
    [ -n "${ROOM_SERVER_IN_A:-}" ] && HOST_ARGS+=(--room-server "$RELAY_PORT")
fi
SHOTS="$SHOTS_A" launch a "$CHAR_A" 10 "$PICK$MOVES_A" "${HOST_ARGS[@]}" --name "$NAME_A"
sleep "$JOIN_DELAY"
if [ -n "${ROOM:-}" ]; then
    # the code A got (its log), up to 20 seconds
    CODE=""
    for i in $(seq 1 40); do
        CODE="$(grep -ohE "room code [A-Z0-9]{6}" "$W/a/out$RUN.log" "$W/a/game$RUN.log" 2>/dev/null | head -1 | awk '{print $3}')"
        [ -n "$CODE" ] && break
        sleep 0.5
    done
    echo "room code: ${CODE:-none}"
    [ -n "${RELAY_LATE_PORT:-}" ] && { "$RELAY_EXE" --port "$RELAY_LATE_PORT" > "$W/relay_late$RUN.log" 2>&1 & RELAY_LATE_PID=$!; sleep 0.5; }
    JOIN_ARGS=(--room "${CODE:-NOCODE}" --relay "$RELAY_LIST")
    [ "${PUBLIC:-}" = 1 ] && JOIN_ARGS=(--join-public --relay "$RELAY_LIST")
    [ -n "${FORCE_RELAY:-}" ] && JOIN_ARGS+=(--force-relay)
fi
# NO_JOIN_B=1: B starts at the main menu without joining (it joins some other way: a Discord join, testing)
[ -n "${NO_JOIN_B:-}" ] && JOIN_ARGS=()
# the joining player never sees a file select (it starts in the host's save by itself)
SHOTS="$SHOTS_B" KEYS="" launch b "$CHAR_B" 930 "0:attach$MOVES_B" "${JOIN_ARGS[@]}" --name "$NAME_B"
if [ -n "$CHAR_C" ]; then
    sleep "${JOIN_DELAY_C:-2}"  # (JOIN_DELAY_C=<s>: C joins that much after B, mid-round say)
    SHOTS_C="$(echo "$SHOTS_B" | tr ',' '\n' | awk '{printf "%s%.3f", (NR > 1 ? "," : ""), $1 - 2}')"
    SHOTS="$SHOTS_C" KEYS="" launch c "$CHAR_C" 470 "0:attach${MOVES_C:-}" "${JOIN_ARGS[@]}" --name "$NAME_C"
fi
sleep "$SECONDS_TO_RUN"
# stop the two copies this script started (not one the player has open)
powershell -NoProfile -Command "Get-CimInstance Win32_Process -Filter \"Name LIKE 'Galaxy2Coop%.exe'\" | Where-Object { \$_.CommandLine -match '$NAME_A|$NAME_B${CHAR_C:+|$NAME_C}' } | ForEach-Object { Stop-Process -Id \$_.ProcessId -Force }"
[ -n "${RELAY_PID:-}" ] && kill "$RELAY_PID" 2>/dev/null
[ -n "${RELAY_LATE_PID:-}" ] && kill "$RELAY_LATE_PID" 2>/dev/null
sleep 2
for who in $WHO; do
    echo "== $who"
    grep -hE "\[coop\] (making|puppet|spare|sending|sent|the host's save|joining the public|room code|room server|room [A-Z0-9]{6}:|no longer|Hosting|Joined|.* shown by)|\[party\]|\[autofile\]|\[profiles\] the game boots|\[cover\]" "$W/$who/game$RUN.log" "$W/$who/out$RUN.log"
    grep -hE "\[coop\]   (player|tag)" "$W/$who/game$RUN.log" | tail -2
    grep -E "^\[gui\] [0-9.]+ VI" "$W/$who/out$RUN.log" | tail -1
    ls "$W/$who/shots$RUN"
done
# B joined with an empty saves folder: it must still be empty (the host's save stayed in memory)
B_SAVES_AFTER="$(cd "$W/b/saves" && find . -type f -exec sha1sum {} + | sort)"
if [ -z "$CLASSIC" ]; then
    if [ "$B_SAVES_BEFORE" = "$B_SAVES_AFTER" ]; then echo "B's saves folder: unchanged ($(echo -n "$B_SAVES_AFTER" | grep -c . ) files)"
    else echo "B's saves folder CHANGED:"; diff <(echo "$B_SAVES_BEFORE") <(echo "$B_SAVES_AFTER"); fi
fi
