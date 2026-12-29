#!/usr/bin/env bash
# Builds AMD FSR 3.1's upscaler for Linux: the FidelityFX API library the game loads
# (libamd_fidelityfx_vk.so) and the Vulkan backend beside it (libffx_backend_vk_x64.so).
#
# AMD's FidelityFX SDK has no Linux build of its own. This takes a community port of it
# (github.com/ychwch/FidelityFX-SDK-Linux, under AMD's MIT licence) at a fixed commit, applies
# fsr-linux.patch (the FSR 3.1 upscaler alone, without frame generation, which needs Win32; and a
# build of the API library), and builds it with the Khronos Vulkan headers and glslang at fixed
# versions. .github/workflows/fsr-linux.yml runs it and adds the two libraries to a release, from
# where `sb4 build --fsr` fetches them on Linux, each checked against its pinned SHA-256 (see
# crates/kits/src/lib.rs).
#
#   tools/fsr-linux/build.sh <work folder> <output folder>
#
# Needs git, cmake (3.21 or later), ninja, a C++20 compiler, python3 and the Vulkan loader's
# development files. glslang is built too, unless the glslangValidator on the PATH is the
# pinned version. The libraries carry their C++ runtime (statically linked) and need only the C
# library, libm and the Vulkan loader of the system.
set -euo pipefail

FORK=https://github.com/ychwch/FidelityFX-SDK-Linux.git
FORK_COMMIT=2c90b7f4b877b97e5779aa4d09d338c1e29cb75c
HEADERS=https://github.com/KhronosGroup/Vulkan-Headers.git
HEADERS_COMMIT=6802bb4733b63ed5efd3adb308a6c885ef180ea1   # v1.4.363
GLSLANG=https://github.com/KhronosGroup/glslang.git
GLSLANG_COMMIT=e1b562a8bed273a02f30b59b66a5d499793cede5   # 16.6.0 (Vulkan SDK 1.4.363.0)
GLSLANG_VERSION=16.6.0

[ $# -eq 2 ] || { echo "usage: $0 <work folder> <output folder>" >&2; exit 2; }
HERE="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$1" "$2"
WORK="$(cd "$1" && pwd)"
OUT="$(cd "$2" && pwd)"
JOBS="$(nproc 2>/dev/null || echo 4)"

# A repository at one commit, fetched alone, and checked to be that commit.
fetch() {
    local url=$1 commit=$2 dir=$3
    if [ ! -d "$dir/.git" ]; then
        git init -q "$dir"
        git -C "$dir" remote add origin "$url"
    fi
    git -C "$dir" fetch -q --depth 1 origin "$commit"
    git -C "$dir" checkout -q --force FETCH_HEAD
    git -C "$dir" clean -qfdx
    [ "$(git -C "$dir" rev-parse HEAD)" = "$commit" ] || { echo "$url is not at $commit" >&2; exit 1; }
}

fetch "$HEADERS" "$HEADERS_COMMIT" "$WORK/vulkan-headers"

# glslang, which the SDK's shader compiler runs (with its optimizer, for -Os).
if glslangValidator --version 2>/dev/null | grep -q "Glslang Version: .*:$GLSLANG_VERSION\$"; then
    echo "glslang $GLSLANG_VERSION is on the PATH"
else
    fetch "$GLSLANG" "$GLSLANG_COMMIT" "$WORK/glslang"
    (cd "$WORK/glslang" && python3 update_glslang_sources.py)
    cmake -S "$WORK/glslang" -B "$WORK/glslang/build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
        -DENABLE_OPT=ON -DGLSLANG_TESTS=OFF -DENABLE_GLSLANG_BINARIES=ON -DSPIRV_SKIP_TESTS=ON
    cmake --build "$WORK/glslang/build" --target glslang-standalone -j "$JOBS"
    export PATH="$WORK/glslang/build/StandAlone:$PATH"
    glslangValidator --version | grep -q ":$GLSLANG_VERSION\$" || { echo "glslang $GLSLANG_VERSION was not built" >&2; exit 1; }
fi

fetch "$FORK" "$FORK_COMMIT" "$WORK/ffx"
git -C "$WORK/ffx" apply "$HERE/fsr-linux.patch"

# The C++ runtime inside the libraries, so that they do not depend on the system's libstdc++.
RUNTIME="-static-libstdc++ -static-libgcc"
# (And no build folder's path in them: source paths relative, the API library's runpath $ORIGIN.)
PATHS="-ffile-prefix-map=$WORK/="
cmake -S "$WORK/ffx/sdk" -B "$WORK/ffx/sdk/build_linux" -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DFFX_API_BACKEND=VK_X64 -DFFX_FSR3UPSCALER=ON -DFFX_SPD=OFF -DFFX_FI=OFF -DFFX_OF=OFF \
    -DFFX_AUTO_COMPILE_SHADERS=ON -DVulkan_INCLUDE_DIR="$WORK/vulkan-headers/include" \
    -DCMAKE_SHARED_LINKER_FLAGS="$RUNTIME" -DCMAKE_CXX_FLAGS="$PATHS" -DCMAKE_C_FLAGS="$PATHS"
cmake --build "$WORK/ffx/sdk/build_linux" -j "$JOBS"
cmake -S "$WORK/ffx/ffx-api/linux" -B "$WORK/ffx/ffx-api/linux/build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DVULKAN_HEADERS="$WORK/vulkan-headers/include" -DCMAKE_SHARED_LINKER_FLAGS="$RUNTIME" -DCMAKE_CXX_FLAGS="$PATHS" \
    -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON
cmake --build "$WORK/ffx/ffx-api/linux/build" -j "$JOBS"

cp "$WORK/ffx/ffx-api/linux/build/libamd_fidelityfx_vk.so" "$WORK/ffx/sdk/build_linux/src/backends/vk/libffx_backend_vk_x64.so" "$OUT/"
strip --strip-unneeded "$OUT/libamd_fidelityfx_vk.so" "$OUT/libffx_backend_vk_x64.so"
# What they need of the system: the C library, libm and Vulkan's loader, nothing else.
for lib in "$OUT"/*.so; do
    extra="$(readelf -d "$lib" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | grep -vxE 'libc\.so\.6|libm\.so\.6|libvulkan\.so\.1|libffx_backend_vk_x64\.so|ld-linux-x86-64\.so\.2' || true)"
    [ -z "$extra" ] || { echo "$lib needs $extra" >&2; exit 1; }
    runpath="$(readelf -d "$lib" | sed -n 's/.*(R\(UN\)\{0,1\}PATH).*\[\(.*\)\]/\2/p')"
    [ -z "$runpath" ] || [ "$runpath" = '$ORIGIN' ] || { echo "$lib looks in $runpath" >&2; exit 1; }
    ! grep -qaF "$WORK" "$lib" || { echo "$lib has the build folder's path in it" >&2; exit 1; }
done
(cd "$OUT" && sha256sum libamd_fidelityfx_vk.so libffx_backend_vk_x64.so | tee SHA256SUMS.txt)
