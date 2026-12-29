#!/bin/sh
# Linux and macOS: builds the tools when they are not built or are out of date, then runs `sb4`
# from this checkout with what it is given. `sh sb4.sh build` builds everything from extracted/;
# see README.md.
#
# With no working C compiler (a Steam Deck has none), the tools cannot be built first, so this
# script fetches the one `sb4` itself uses (Zig, from ziglang.org, checked against the pin below)
# into toolchain/ and points cargo at it. It needs no administrator rights.
set -e
cd "$(dirname "$0")"
PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"

ZIG_VERSION=0.15.2
GLIBC=2.17
ZIG_SHA256_X86_64=02aa270f183da276e5b5920b1dac44a63f1a49e55050ebde3aecc9eb82f93239
ZIG_SHA256_AARCH64=958ed7d1e00d0ea76590d27666efbf7a932281b3d7ba0c6b01b0ff26498f667f

# FaceShip needs Rust 1.99.1 or newer: older ones have compiler bugs that were fixed in point
# releases. Where there is none, or only an older one of the system's packages (which stays as it
# is), rustup puts Rust in the home folder; one that came with rustup is updated (to the stable
# one, never nightly).
oldest=1.99.1

# A version such as 1.99.1 (or "1.100.0-nightly") as one number that compares, in plain sh:
# `sort -V` is not on every system.
version_key() {
    major=$(printf '%s' "$1" | cut -d. -f1 | sed 's/[^0-9].*//')
    minor=$(printf '%s' "$1" | cut -d. -f2 | sed 's/[^0-9].*//')
    patch=$(printf '%s' "$1" | cut -d. -f3 | sed 's/[^0-9].*//')
    echo $(( ${major:-0} * 1000000 + ${minor:-0} * 1000 + ${patch:-0} ))
}
rust_ok() {
    have=$(cargo --version 2>/dev/null | cut -d' ' -f2 | cut -d- -f1)
    [ -n "$have" ] && [ "$(version_key "$have")" -ge "$(version_key "$oldest")" ]
}

# A word of the shell as one word, whatever the folder's name holds (spaces, brackets, apostrophes).
shq() {
    printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

# fetch <address> <file>
fetch() {
    if command -v curl >/dev/null 2>&1; then curl -fL --proto '=https' --proto-redir '=https' --retry 3 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then wget --https-only --tries=3 -O "$2" "$1"
    else echo "Neither curl nor wget is here to download with: run the setup program instead." >&2; return 1; fi
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

# A new folder for temporary files that programs run from: where the system's does not let them
# (/tmp mounted noexec), one in the home folder's cache.
run_dir() {
    for base in "${TMPDIR:-/tmp}" "${XDG_CACHE_HOME:-$HOME/.cache}"; do
        mkdir -p "$base" 2>/dev/null || continue
        made=$(mktemp -d "$base/faceship.XXXXXX" 2>/dev/null) || continue
        printf '#!/bin/sh\nexit 0\n' > "$made/run"
        chmod 700 "$made/run"
        if "$made/run" 2>/dev/null; then rm -f "$made/run"; printf '%s\n' "$made"; return 0; fi
        rm -rf "$made"
    done
    mktemp -d
}

install_rust() {
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) host=x86_64-unknown-linux-gnu ;;
        Linux-aarch64) host=aarch64-unknown-linux-gnu ;;
        Darwin-arm64) host=aarch64-apple-darwin ;;
        Darwin-x86_64) host=x86_64-apple-darwin ;;
        *) echo "rustup has no installer for this system: install Rust $oldest or newer and run this again." >&2; exit 1 ;;
    esac
    echo "FaceShip is built with Rust ($oldest or newer), which rustup (from rust-lang.org) puts in your home folder: about 1 GB, with no password."
    if [ -t 0 ]; then
        printf 'Install it now? [Y/n] '
        answer=n
        read -r answer || true
        case "$answer" in [Nn]*) echo "Rust is needed: install it from https://rustup.rs and run this again." >&2; exit 1 ;; esac
    fi
    rustup_dir=$(run_dir) || { echo "A folder for Rust's installer could not be made (is $(dirname "$(mktemp -u)") writable?)." >&2; exit 1; }
    from="https://static.rust-lang.org/rustup/dist/$host/rustup-init"
    fetch "$from" "$rustup_dir/rustup-init" && fetch "$from.sha256" "$rustup_dir/sum" || { rm -rf "$rustup_dir"; echo "Rust's installer could not be downloaded." >&2; exit 1; }
    if [ "$(sha256_of "$rustup_dir/rustup-init")" != "$(cut -c1-64 "$rustup_dir/sum")" ]; then
        rm -rf "$rustup_dir"; echo "The download of Rust's installer does not match its checksum: it was not used." >&2; exit 1
    fi
    chmod 700 "$rustup_dir/rustup-init"
    if ! RUSTUP_INIT_SKIP_PATH_CHECK=yes "$rustup_dir/rustup-init" -y --profile minimal --default-toolchain stable; then
        rm -rf "$rustup_dir"
        echo "Rust's installer stopped (what it said is above). If it could not be started, the folder for temporary files may not allow programs: run this again with TMPDIR set to a folder in your home folder." >&2
        exit 1
    fi
    rm -rf "$rustup_dir"
    hash -r 2>/dev/null || true
}

if ! command -v cargo >/dev/null 2>&1; then
    install_rust
elif ! rust_ok; then
    if command -v rustup >/dev/null 2>&1; then
        echo "Rust is older than $oldest: updating it (rustup update stable)."
        rustup update stable
    else
        install_rust
    fi
fi
rust_ok || { echo "FaceShip needs Rust $oldest or newer (the stable one): run 'rustup update stable' and 'rustup default stable', then run this again." >&2; exit 1; }

# Whether the system's `cc` really compiles and links a program that uses the C library's headers.
cc_works() {
    probe=$(run_dir) || return 1
    printf '#include <stdio.h>\n#include <math.h>\nint main(int c, char **v) { printf("ok %%f\\n", sqrt((double)c)); return 0; }\n' > "$probe/p.c"
    if cc "$probe/p.c" -o "$probe/p" -lm >/dev/null 2>&1 && "$probe/p" >/dev/null 2>&1; then rc=0; else rc=1; fi
    rm -rf "$probe"
    return $rc
}

bootstrap_toolchain() {
    arch=$(uname -m)
    case "$arch" in
        x86_64) want=$ZIG_SHA256_X86_64 ;;
        aarch64) want=$ZIG_SHA256_AARCH64 ;;
        *) echo "No C compiler works here, and FaceShip has no toolchain for $arch: install one (README.md, \"Building on Linux\")." >&2; exit 1 ;;
    esac
    here=$(pwd)
    tc="$here/toolchain"
    zig="$tc/zig-$ZIG_VERSION/zig"
    mkdir -p "$tc/bin" "$tc/cache"
    # Zig runs from this folder, as the build's programs do: a drive that does not allow programs
    # (an SD card mounted noexec) is found here, not after the download.
    printf '#!/bin/sh\nexit 0\n' > "$tc/.run-test"
    chmod 700 "$tc/.run-test"
    if ! "$tc/.run-test" >/dev/null 2>&1; then
        rm -f "$tc/.run-test"
        echo "The drive that holds $tc does not allow programs to run from it (an SD card or a drive mounted \"noexec\"): put FaceShip's folder on the internal drive (your home folder)." >&2
        exit 1
    fi
    rm -f "$tc/.run-test"
    if ! "$zig" version >/dev/null 2>&1; then
        command -v xz >/dev/null 2>&1 && command -v tar >/dev/null 2>&1 || { echo "tar and xz are needed to unpack Zig, and are not here: run the setup program instead, which unpacks it by itself." >&2; exit 1; }
        file="$tc/zig-$ZIG_VERSION.tar.xz"
        if [ ! -f "$file" ] || [ "$(sha256_of "$file")" != "$want" ]; then
            echo "No working C compiler: fetching Zig $ZIG_VERSION (about 54 MB) from ziglang.org into $tc ..."
            fetch "https://ziglang.org/download/$ZIG_VERSION/zig-$arch-linux-$ZIG_VERSION.tar.xz" "$file"
            got=$(sha256_of "$file")
            if [ "$got" != "$want" ]; then rm -f "$file"; echo "The download of Zig has SHA-256 $got, not $want: it was not used." >&2; exit 1; fi
        fi
        rm -rf "$tc/zig-$ZIG_VERSION"
        mkdir -p "$tc/zig-$ZIG_VERSION"
        if ! tar -xJf "$file" -C "$tc/zig-$ZIG_VERSION" --strip-components=1; then
            rm -rf "$tc/zig-$ZIG_VERSION" "$file"
            echo "Zig could not be unpacked (is the drive full, or FAT or exFAT, which cannot hold what a build needs? Choose a folder on the internal drive)." >&2
            exit 1
        fi
        rm -f "$file"
        "$zig" version >/dev/null 2>&1 || { echo "Zig was unpacked but does not start on this system: install a C compiler with your system's packages (README.md, \"Building on Linux\")." >&2; exit 1; }
    fi
    # The tools as scripts: rustc's -lgcc_s is Zig's -lunwind, the target is Zig's to be told, and
    # the linker options Zig does not know are left out (`sb4` writes these again, with the same
    # names and more care, once it is built).
    qzig=$(shq "$zig"); qcache=$(shq "$tc/cache")
    for kind in cc c++ ar ranlib; do
        name=$kind
        [ "$kind" = "c++" ] && name=cpp
        {
            printf '#!/bin/sh\n'
            printf 'export ZIG_GLOBAL_CACHE_DIR=%s ZIG_LOCAL_CACHE_DIR=%s\n' "$qcache" "$qcache"
            case $kind in
                cc|c++)
                    printf 'n=$#; i=0\nwhile [ $i -lt $n ]; do a=$1; shift; i=$((i+1))\n'
                    printf '  case $a in\n'
                    printf '    -lgcc_s|-lgcc_eh) set -- "$@" -lunwind ;;\n'
                    printf '    -lgcc|--target=*|-Wl,--no-undefined-version|-Wl,-znostart-stop-gc|-Wl,-O1|-Wl,-plugin-opt*|-Wl,--no-rosegment|-Wl,--fix-cortex-a53-843419|-mfix-cortex-a53-843419) ;;\n'
                    printf '    -target) shift; i=$((i+1)) ;;\n'
                    printf '    -Wp,-MD*|-Wp,-MMD*|-Wp,-MT*) set -- "$@" "$a" ;;\n    -Wp,*) ;;\n'
                    printf '    -Wl,--undefined=*) set -- "$@" "-Wl,-u,${a#-Wl,--undefined=}" ;;\n'
                    printf '    -march=*|-mtune=*|-mcpu=*) v=$(printf "%%s" "${a#*=}" | sed "s/-/_/g"); set -- "$@" "${a%%%%=*}=$v" ;;\n'
                    printf '    *) set -- "$@" "$a" ;;\n  esac\ndone\n'
                    printf 'exec %s %s -target %s-linux-gnu.%s -fno-sanitize=undefined "$@"\n' "$qzig" "$kind" "$arch" "$GLIBC" ;;
                *) printf 'exec %s %s "$@"\n' "$qzig" "$kind" ;;
            esac
        } > "$tc/bin/faceship-$name"
        chmod 755 "$tc/bin/faceship-$name"
    done
    triple="$arch-unknown-linux-gnu"
    env=$(printf '%s' "$triple" | tr '-' '_')
    esc=$(printf '%s' "$tc" | sed 's/\\/\\\\/g; s/"/\\"/g')
    mkdir -p .cargo
    # The player's own settings stay, and the block goes after them (as `sb4` does), unless they
    # already set the linker of this target.
    keep=
    if [ -f .cargo/config.toml ]; then
        keep=$(sed '/^# >>> faceship toolchain/,/^# <<< faceship toolchain/d' .cargo/config.toml)
        if printf '%s\n' "$keep" | grep -q "^\[target\.$triple\]"; then
            echo ".cargo/config.toml already has settings of its own for [target.$triple]: remove them, or set that linker to a working C compiler." >&2
            exit 1
        fi
    fi
    {
        [ -n "$keep" ] && printf '%s\n\n' "$keep"
        cat <<EOT
# >>> faceship toolchain: written by FaceShip's setup; delete these lines to build with the system's compiler
[target.$triple]
linker = "$esc/bin/faceship-cc"

[env.CC_$env]
value = "$esc/bin/faceship-cc"

[env.CXX_$env]
value = "$esc/bin/faceship-cpp"

[env.AR_$env]
value = "$esc/bin/faceship-ar"

[env.RANLIB_$env]
value = "$esc/bin/faceship-ranlib"

# The TLS library builds with the C compiler, and needs no CMake.
[env.AWS_LC_SYS_CMAKE_BUILDER]
value = "0"
# <<< faceship toolchain
EOT
    } > .cargo/config.new
    mv .cargo/config.new .cargo/config.toml
}

# (Set up for this folder: the block and the scripts name its files by their whole paths, so a
# checkout that was moved is set up anew.)
here_esc=$(printf '%s' "$(pwd)/toolchain" | sed 's/\\/\\\\/g; s/"/\\"/g')
if grep -q '>>> faceship toolchain' .cargo/config.toml 2>/dev/null && [ -x "toolchain/zig-$ZIG_VERSION/zig" ] && grep -qF "$here_esc/bin/faceship-cc" .cargo/config.toml; then
    : # set up already, by this script or by `sb4`
elif [ "$(uname -s)" != Linux ]; then
    # On a Mac the compiler is Apple's: its installer opens (and `cc` itself would open it, so it
    # is not asked before the tools are known to be there), and this is run again after it.
    if ! xcode-select -p >/dev/null 2>&1 || ! cc_works; then
        xcode-select --install 2>/dev/null || true
        echo "Apple's command line tools are needed: let their installer finish, then run this again." >&2
        exit 1
    fi
elif grep -q '>>> faceship toolchain' .cargo/config.toml 2>/dev/null && ! grep -qF "$here_esc/bin/faceship-cc" .cargo/config.toml; then
    # (Set up for another folder, from before this one was moved: anew for this one, also where
    # the system has a compiler by now, as the block would still send cargo to the old folder.)
    bootstrap_toolchain
elif ! cc_works; then
    bootstrap_toolchain
fi

echo "Building the setup tools (a few minutes the first time) ..."
# (In this folder's own target/, whatever Cargo settings of your own say.)
unset CARGO_BUILD_TARGET
CARGO_TARGET_DIR="$PWD/target" cargo build --release -p sb4
exec target/release/sb4 "$@"
