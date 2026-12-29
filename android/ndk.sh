# Read by the build scripts (`. ndk.sh`), not run. Finds Android's NDK, the one ANDROID_NDK_HOME
# names or the newest in the SDK (ANDROID_HOME, or where Android Studio puts it), and sets NDK,
# NDK_BIN (its programs for this system) and ANDROID_NDK_HOME (for cargo-ndk); and GENERATOR, what
# CMake writes its build for: Ninja where it is installed (the SDK's CMake brings it), else make.
if [ -z "${ANDROID_NDK_HOME:-}" ]; then
  case "$(uname -s)" in
    Darwin) SDK_DEFAULT="$HOME/Library/Android/sdk" ;;
    MINGW* | MSYS* | CYGWIN*) SDK_DEFAULT="$(cygpath "${LOCALAPPDATA:-$HOME/AppData/Local}")/Android/Sdk" ;;
    *) SDK_DEFAULT="$HOME/Android/Sdk" ;;
  esac
  SDK=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$SDK_DEFAULT}}
  ANDROID_NDK_HOME=$(ls -d "$SDK"/ndk/* 2>/dev/null | sort -V | tail -1)
  if [ -z "$ANDROID_NDK_HOME" ]; then
    echo "Android's NDK was not found in $SDK/ndk: install it in Android Studio's SDK Manager, or set ANDROID_NDK_HOME to its folder" >&2
    exit 1
  fi
fi
export ANDROID_NDK_HOME
NDK=$ANDROID_NDK_HOME
NDK_BIN=$(ls -d "$NDK"/toolchains/llvm/prebuilt/*/bin 2>/dev/null | head -1)
if [ -z "$NDK_BIN" ]; then
  echo "$NDK holds no Android NDK" >&2
  exit 1
fi
if command -v ninja >/dev/null 2>&1; then GENERATOR=Ninja; else GENERATOR="Unix Makefiles"; fi
