#!/bin/bash
# FaceShip's Linux setup, tried the way a player starts it, and what it made looked at. Read README.md
# in this folder first. From a checkout of FaceShip:
#
#   bash tools/linux-test/check.sh <disc image or extracted game folder> [work folder]
#
# The checkout is copied (without target/ and .git) into a folder whose name has spaces, brackets and
# parentheses, as a player's can have (an apostrophe too with APOSTROPHE=1), and `sh sb4.sh setup <game>
# --yes --no-start` is run in the copy twice: the second run must be quick and change nothing. Setup
# does what it does for a player, so it installs Rust into your home folder where there is none; nothing
# is put in the system. Settings, saves, the desktop entry and the caches of the programs it starts go to
# <work folder>/xdg, so your own settings are not touched.
#
# Variables (all optional):
#   IMITATE=steamos   PATH is a folder of links to /usr/bin without any C compiler, make, pkg-config,
#                     ld, as, clang, and with the system's os-release said to be SteamOS when
#                     `unshare` may make a user namespace (the setup program then runs as that
#                     namespace's root, which changes nothing it decides on SteamOS). Not needed on a
#                     real Steam Deck, which is like that.
#   HIDE="git curl"   more programs left out of that PATH (try: HIDE="git"; HIDE="curl"; HIDE="curl wget")
#   APOSTROPHE=1      an apostrophe in the folder's name too
#   SKIP_RUN=1        do not start the launcher or the game at the end
#   GAME_SECONDS=90   how long the game is let run headless (it needs a Vulkan driver: the loader
#                     libvulkan.so.1, and a driver, or Mesa's software one `mesa-vulkan-drivers`)
#
# Reads: <work folder>/RESULT.txt (one line per check, PASS or FAIL or SKIP, the verdict last), and every
# log in <work folder>/logs/. Exit status: 0 when no check failed. Send RESULT.txt and logs/ back.

set -u
GAME=${1:?usage: bash tools/linux-test/check.sh <disc image or extracted game folder> [work folder]}
BASE=${2:-$HOME}
mkdir -p "$BASE" && BASE=$(cd "$BASE" && pwd) || { echo "cannot use $BASE" >&2; exit 2; }
CHECKOUT=$(cd "$(dirname "$0")/../.." 2>/dev/null && pwd)
[ -f "$CHECKOUT/sb4.sh" ] || { echo "this script belongs in tools/linux-test of a checkout of FaceShip (no sb4.sh two folders up)" >&2; exit 2; }
NAME="FaceShip test [linux] (run $(date +%H%M%S))"
[ -n "${APOSTROPHE:-}" ] && NAME="FaceShip test [linux] (it's $(date +%H%M%S))"
WORK="$BASE/$NAME"
SRC="$WORK/the source here"
LOGS="$WORK/logs"
RESULT="$WORK/RESULT.txt"
GAME_SECONDS=${GAME_SECONDS:-90}
FAILS=0

mkdir -p "$LOGS" "$SRC" || { echo "cannot make $WORK" >&2; exit 2; }
: > "$RESULT"
export XDG_CONFIG_HOME="$WORK/xdg/config" XDG_DATA_HOME="$WORK/xdg/data" XDG_CACHE_HOME="$WORK/xdg/cache"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME"

say() { echo "$*" | tee -a "$RESULT"; }
pass() { say "PASS  $*"; }
fail() { say "FAIL  $*"; FAILS=$((FAILS + 1)); }
skip() { say "SKIP  $*"; }
has() { command -v "$1" >/dev/null 2>&1; }

# ---------------------------------------------------------------------------------------------
# What this system is
# ---------------------------------------------------------------------------------------------
{
    echo "== date"; date
    echo "== uname"; uname -a
    echo "== os-release"; cat /etc/os-release 2>/dev/null
    echo "== user"; id
    echo "== glibc"; (ldd --version 2>&1 | head -1)
    echo "== work folder is on"; df -hT "$WORK" 2>&1 | tail -2; (grep " $(df --output=target "$WORK" 2>/dev/null | tail -1) " /proc/mounts || true)
    echo "== free memory"; (free -m 2>&1 | head -2)
    echo "== programs present (the setup must not need any of them but a downloader)"
    for p in cc gcc c++ g++ make pkg-config ld as clang git curl wget tar xz unzip python3 sudo pkexec zenity kdialog xdg-user-dir xdg-open desktop-file-install update-desktop-database cargo rustc rustup unshare bwrap readelf objdump file strings; do
        if has "$p"; then echo "  $p: $(command -v "$p")"; else echo "  $p: -"; fi
    done
    echo "== display"; echo "DISPLAY=${DISPLAY:-} WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-}"
    echo "== vulkan loader / SDL"
    (ldconfig -p 2>/dev/null | grep -E 'libvulkan\.so\.1|libSDL3\.so\.0' || echo "  neither in the loader cache")
} > "$LOGS/system.txt" 2>&1
say "system: $(. /etc/os-release 2>/dev/null; echo "${PRETTY_NAME:-unknown}"), $(uname -m), glibc $(ldd --version 2>&1 | head -1 | grep -o '[0-9]\.[0-9]*$'), user $(id -un); work folder $WORK"

# ---------------------------------------------------------------------------------------------
# The checkout and the game, as files a player has
# ---------------------------------------------------------------------------------------------
if ! (cd "$CHECKOUT" && tar --exclude=./target --exclude=./game/target --exclude=./.git --exclude=./toolchain --exclude=./sdl --exclude=./extracted* -cf - .) | tar -xf - -C "$SRC" > "$LOGS/copy-checkout.txt" 2>&1; then
    fail "the checkout could not be copied (see logs/copy-checkout.txt)"; cat "$RESULT" >&2; exit 2
fi
[ -f "$SRC/sb4.sh" ] || { fail "no sb4.sh in the copy of the checkout"; exit 2; }
if [ -d "$GAME" ]; then
    GAME_COPY="$WORK/the game [extracted]"
    cp -a "$GAME" "$GAME_COPY" > "$LOGS/copygame.txt" 2>&1 || { fail "the game folder could not be copied"; exit 2; }
    if [ -f "$GAME_COPY/sys/boot.bin" ] || [ -f "$GAME_COPY/DATA/sys/boot.bin" ]; then
        pass "the game folder is a game folder (sys/boot.bin found)"
    else
        fail "the game folder has no sys/boot.bin: $GAME_COPY"
    fi
elif [ -f "$GAME" ]; then
    GAME_COPY=$GAME
    pass "the game is a disc image: $GAME"
else
    fail "$GAME is neither a folder nor a file"; exit 2
fi

# ---------------------------------------------------------------------------------------------
# The PATH a player has: the system's, or a SteamOS imitation's
# ---------------------------------------------------------------------------------------------
run_env=(env)
HIDE_ALL="${HIDE:-}"
if [ "${IMITATE:-}" = steamos ]; then
    HIDE_ALL="$HIDE_ALL cc gcc c++ g++ cpp make pkg-config ld ld.bfd ld.gold as clang clang++ tcc x86_64-linux-gnu-gcc aarch64-linux-gnu-gcc"
fi
if [ -n "$HIDE_ALL" ]; then
    SHADOW="$WORK/shadow-bin"
    mkdir -p "$SHADOW"
    IFS=: read -ra DIRS <<< "$PATH"
    for d in "${DIRS[@]}"; do
        [ -d "$d" ] || continue
        for f in "$d"/*; do
            b=${f##*/}
            skipit=0
            for h in $HIDE_ALL; do
                case "$b" in "$h"|"$h"-[0-9]*|"$h".*) skipit=1 ;; esac
            done
            [ "$skipit" = 1 ] && continue
            [ -e "$SHADOW/$b" ] || ln -s "$f" "$SHADOW/$b" 2>/dev/null
        done
    done
    # ~/.cargo/bin must still be found by what setup installs there: sb4.sh and setup add it themselves.
    run_env=(env "PATH=$SHADOW")
    say "PATH is a shadow of the system's without: $HIDE_ALL"
fi

# What `unshare` may do, to say the system is SteamOS (read-only /usr is not imitated).
wrap=()
if [ "${IMITATE:-}" = steamos ]; then
    printf 'NAME="SteamOS"\nPRETTY_NAME="SteamOS"\nID=steamos\nID_LIKE=arch\nVARIANT_ID=steamdeck\n' > "$WORK/os-release.steamos"
    if has unshare && unshare -rm true 2>/dev/null; then
        wrap=(unshare -rm sh -c 'mount --bind "$0" /etc/os-release && exec "$@"' "$WORK/os-release.steamos")
        say "os-release is SteamOS's inside a user namespace (setup runs as its root)"
    else
        skip "no user namespace here (Ubuntu 24.04 limits them: sysctl kernel.apparmor_restrict_unprivileged_userns): the system is not said to be SteamOS; only the missing compiler is imitated"
    fi
fi

# ---------------------------------------------------------------------------------------------
# Setup, as a player starts it, twice
# ---------------------------------------------------------------------------------------------
setup_run() { # <n>
    local n=$1 started rc
    started=$(date +%s)
    ( cd "$SRC" && "${wrap[@]}" "${run_env[@]}" sh sb4.sh setup "$GAME_COPY" --yes --no-start ) > "$LOGS/setup-run$n.txt" 2>&1 < /dev/null
    rc=$?
    say "setup run $n: exit $rc after $(( $(date +%s) - started )) s"
    return $rc
}

setup_run 1
rc1=$?
[ -f "$SRC/setup-log.txt" ] && cp "$SRC/setup-log.txt" "$LOGS/setup-log-after-run1.txt"
if [ $rc1 -eq 0 ]; then pass "setup run 1 finished"; else
    fail "setup run 1 stopped (exit $rc1). Its last lines:"
    tail -n 15 "$LOGS/setup-run1.txt" | sed 's/^/        /' | tee -a "$RESULT"
fi
if grep -q 'exit status: 101' "$LOGS/setup-run1.txt" 2>/dev/null; then fail "exit status 101 appears in run 1 (the reporter's error)"; fi

# What it did, as files
{
    echo "== .cargo/config.toml"; cat "$SRC/.cargo/config.toml" 2>&1
    echo "== toolchain/"; ls -la "$SRC/toolchain" "$SRC/toolchain/bin" 2>&1
    echo "== sdl/"; ls -la "$SRC/sdl" 2>&1
    echo "== target/release (programs)"; ls -la "$SRC/target/release/" 2>&1 | grep -E 'sb4|libSDL' 
    echo "== game/target/release"; ls -la "$SRC/game/target/release/" 2>&1 | grep -E 'sb4|libSDL'
    echo "== game folders"; ls -d "$SRC"/extracted* 2>&1 | head
    echo "== desktop entry (in $XDG_DATA_HOME/applications)"; ls -la "$XDG_DATA_HOME/applications" 2>&1 | grep -i -E 'faceship|sb4'
} > "$LOGS/after-run1.txt" 2>&1

if [ -x "$SRC/toolchain/zig-0.15.2/zig" ]; then
    pass "setup brought its own C toolchain (Zig 0.15.2) into $SRC/toolchain"
elif [ "${IMITATE:-}" = steamos ] || ! has cc; then
    fail "no C compiler on this system and no toolchain/zig-0.15.2/zig after setup"
else
    skip "the system's cc was used (cc is here): the Zig path was not exercised; use IMITATE=steamos for it"
fi

L="$SRC/target/release/sb4-launcher"
G="$SRC/game/target/release/sb4-game"
for prog in "$L" "$G"; do
    if [ -x "$prog" ]; then pass "built: ${prog#$SRC/}"; else fail "not built: ${prog#$SRC/}"; fi
done

# ---------------------------------------------------------------------------------------------
# The programs: what they need, and what glibc they ask for
# ---------------------------------------------------------------------------------------------
check_elf() { # <program>
    local prog=$1 out missing glibc needed
    [ -x "$prog" ] || return 0
    has ldd || { skip "no ldd here: $(basename "$prog") not inspected"; return 0; }
    out=$(ldd "$prog" 2>&1)
    echo "$out" > "$LOGS/ldd-$(basename "$prog").txt"
    ldd -v "$prog" >> "$LOGS/ldd-$(basename "$prog").txt" 2>&1
    missing=$(echo "$out" | grep -c 'not found')
    if [ "$missing" -eq 0 ]; then pass "ldd $(basename "$prog"): every library it needs is found"; else
        fail "ldd $(basename "$prog"): $(echo "$out" | grep 'not found' | tr -s ' \t' ' ' | tr '\n' ';')"
    fi
    needed=$(echo "$out" | awk '{print $1}' | sed 's|.*/||' | sort -u | tr '\n' ' ')
    say "      $(basename "$prog") loads: $needed"
    if echo "$needed" | grep -q -E 'libgcc_s|libunwind|libstdc\+\+'; then
        skip "$(basename "$prog") needs libgcc_s, libunwind or libstdc++ (a system's C toolchain's: fine here, not on a bare Deck)"
    else
        pass "$(basename "$prog") needs no libgcc_s, libunwind or libstdc++"
    fi
    glibc=$(ldd -v "$prog" 2>/dev/null | grep -o 'GLIBC_[0-9.]*' | sort -u -V | tail -1)
    say "      highest glibc version asked for by $(basename "$prog") or its libraries: ${glibc:-unknown} (this system: $(ldd --version 2>&1 | head -1 | grep -o '[0-9]\.[0-9]*$'))"
}
check_elf "$L"
check_elf "$G"
if [ -f "$SRC/sdl/libSDL3.so.0" ] || [ -f "$(dirname "$L")/libSDL3.so.0" ]; then
    S3=$(ls "$(dirname "$L")/libSDL3.so.0" "$SRC/sdl/libSDL3.so.0" 2>/dev/null | head -1)
    out=$(ldd "$S3" 2>&1); echo "$out" > "$LOGS/ldd-libSDL3.txt"
    if echo "$out" | grep -q 'not found'; then fail "Debian's libSDL3.so.0 cannot load here: $(echo "$out" | grep 'not found' | tr -s ' \t' ' ' | tr '\n' ';')"; else pass "Debian's libSDL3.so.0 loads here (ldd finds all it needs)"; fi
fi

# ---------------------------------------------------------------------------------------------
# Second run: must be quick and break nothing
# ---------------------------------------------------------------------------------------------
setup_run 2
rc2=$?
[ $rc2 -eq 0 ] && pass "setup run 2 (again, in the same folder) finished" || fail "setup run 2 stopped (exit $rc2): $(tail -n 3 "$LOGS/setup-run2.txt" | tr '\n' '|')"
if [ -f "$SRC/setup-log.txt" ]; then cp "$SRC/setup-log.txt" "$LOGS/setup-log-after-run2.txt"; fi

# ---------------------------------------------------------------------------------------------
# The programs run
# ---------------------------------------------------------------------------------------------
if [ -z "${SKIP_RUN:-}" ] && [ -x "$L" ]; then
    # The game tells Discord nothing and plays no sound.
    export SB4_DISCORD_IPC=faceship-no-such-pipe SDL_AUDIODRIVER=dummy
    ( cd "$SRC" && timeout 30 "$L" --help ) > "$LOGS/launcher-help.txt" 2>&1
    if grep -q -- '--screenshot' "$LOGS/launcher-help.txt"; then pass "the launcher starts (--help)"; else fail "the launcher does not start: $(head -n 3 "$LOGS/launcher-help.txt" | tr '\n' '|')"; fi
    ( cd "$SRC" && timeout 90 "$L" --screenshot "$WORK/launcher-home.png" --page home --size 1280x720 --silent ) > "$LOGS/launcher-screenshot.txt" 2>&1
    rc=$?
    if [ $rc -eq 0 ] && [ -s "$WORK/launcher-home.png" ]; then pass "the launcher drew its home screen to launcher-home.png ($(wc -c < "$WORK/launcher-home.png") bytes)"
    else
        if [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then skip "the launcher's screenshot needs a display and a Vulkan driver (exit $rc, no display here): $(tail -n 2 "$LOGS/launcher-screenshot.txt" | tr '\n' '|')"
        else fail "the launcher's screenshot failed (exit $rc): $(tail -n 3 "$LOGS/launcher-screenshot.txt" | tr '\n' '|')"; fi
    fi
    DISC=
    for d in "$SRC"/extracted "$SRC"/extracted/DATA "$SRC"/extracted-*; do [ -f "$d/sys/boot.bin" ] && DISC=$d; done
    if [ -x "$G" ] && [ -n "$DISC" ]; then
        ( cd "$SRC" && timeout $((GAME_SECONDS + 30)) "$G" --headless --mute --disc "$DISC" --timeout "$GAME_SECONDS" -v ) > "$LOGS/game-headless.txt" 2>&1
        rc=$?
        if grep -q -i -E 'libvulkan|vulkan loader|no suitable|VK_ERROR_INCOMPATIBLE_DRIVER|no vulkan' "$LOGS/game-headless.txt"; then
            skip "the game needs a Vulkan driver this system lacks (exit $rc): $(grep -i -m1 -E 'libvulkan|vulkan|no suitable' "$LOGS/game-headless.txt")"
        elif [ $rc -eq 0 ] || [ $rc -eq 124 ]; then
            pass "the game ran headless for up to $GAME_SECONDS s (exit $rc; 124 is the timeout I set, 0 its own)"
        else
            fail "the game stopped (exit $rc): $(tail -n 3 "$LOGS/game-headless.txt" | tr '\n' '|')"
        fi
    else
        skip "no game program or no game files to run headless"
    fi
fi

# The launcher's own update on a copy made by the setup program (no git here, no .git): must say so in words.
if [ -x "$L" ]; then
    ( cd "$SRC" && timeout 60 "$L" --check-updates ) > "$LOGS/launcher-check-updates.txt" 2>&1
    say "launcher --check-updates (a copy with no .git, git $(has git && echo present || echo absent)) says: $(tr '\n' ' ' < "$LOGS/launcher-check-updates.txt" | cut -c1-300)"
fi

# ---------------------------------------------------------------------------------------------
say "---"
if [ $FAILS -eq 0 ]; then say "VERDICT: no check failed (read the SKIP lines: they are what this system could not show)"; else say "VERDICT: $FAILS check(s) failed; logs in $LOGS"; fi
exit $(( FAILS > 0 ))
