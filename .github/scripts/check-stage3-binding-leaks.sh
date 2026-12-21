#!/usr/bin/env bash
# Run Carrot's exact-release and LeakSanitizer fixtures against pinned providers.
# The sibling ABI step stages these sources; this script does not fetch or install.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"

if [[ $# != 2 || $(uname -s) != Linux ]]; then
    echo "Usage (Linux): bash $0 CARROT PINNED_SDK_ROOT" >&2
    exit 2
fi

carrot=$(realpath -e -- "$1")
sdk=$(realpath -e -- "$2")
[[ -x $carrot ]] || { echo "Not executable: $carrot" >&2; exit 1; }

verify_checkout() {
    local path="$sdk/$1" revision="$2"
    if [[ $(git -C "$path" rev-parse --show-toplevel) != "$path" ||
          $(git -C "$path" rev-parse HEAD) != "$revision" ||
          -n $(git -C "$path" status --porcelain --untracked-files=all --ignored=matching) ]]; then
        echo "Expected clean $1 checkout at $revision under $sdk" >&2
        exit 1
    fi
}

# Keep these in sync with .github/actions/stage3-binding-abi/action.yml.
verify_checkout raylib c1ab645ca298a2801097931d1079b10ff7eb9df8
verify_checkout sdl 877399b2b2cf21e67554ed9046410f268ce1d1b2
verify_checkout box2d 8c661469c9507d3ad6fbd2fea3f1aa71669c2fe3
verify_checkout glfw 7b6aead9fb88b3623e3b3725ebb42670cbe4c579

sanitizer_cc=${CARROT_CC:-}
if [[ -z $sanitizer_cc && -n ${LLVM_SYS_231_PREFIX:-} && -x "$LLVM_SYS_231_PREFIX/bin/clang" ]]; then
    sanitizer_cc="$LLVM_SYS_231_PREFIX/bin/clang"
fi
if [[ -z $sanitizer_cc ]]; then
    sanitizer_cc=$(command -v clang-23 || command -v clang || true)
fi
if [[ -z $sanitizer_cc ]] || ! command -v "$sanitizer_cc" >/dev/null; then
    echo "Need Clang and compiler-rt for LeakSanitizer; set CARROT_CC to Clang." >&2
    exit 1
fi

for tool in cmake python3; do
    command -v "$tool" >/dev/null || { echo "Missing required tool: $tool" >&2; exit 1; }
done

llvm_symbolizer="${LLVM_SYS_231_PREFIX:-/usr/lib/llvm-23}/bin/llvm-symbolizer"
if [[ -x $llvm_symbolizer ]]; then
    export LSAN_SYMBOLIZER_PATH="$llvm_symbolizer"
fi

build=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/stage3-binding-providers.XXXXXX")
trap 'rm -rf -- "$build"' EXIT

provider() {
    local name="$1" target="$2"
    shift 2
    cmake -S "$sdk/$name" -B "$build/$name" -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_LIBRARY_OUTPUT_DIRECTORY="$build/$name/lib" -DBUILD_SHARED_LIBS=ON \
        -DFETCHCONTENT_FULLY_DISCONNECTED=ON "$@"
    cmake --build "$build/$name" --target "$target" --parallel 2
}

provider raylib raylib -DPLATFORM=Desktop -DUSE_EXTERNAL_GLFW=OFF \
    -DGLFW_BUILD_X11=ON -DGLFW_BUILD_WAYLAND=OFF -DBUILD_EXAMPLES=OFF
provider sdl SDL3-shared -DSDL_SHARED=ON -DSDL_STATIC=OFF \
    -DSDL_TESTS=OFF -DSDL_TEST_LIBRARY=OFF -DSDL_EXAMPLES=OFF -DSDL_INSTALL=OFF \
    -DSDL_DUMMYAUDIO=ON -DSDL_DUMMYVIDEO=ON -DSDL_WAYLAND=OFF
provider box2d box2d -DBOX2D_UNIT_TESTS=OFF -DBOX2D_SAMPLES=OFF \
    -DBOX2D_BENCHMARKS=OFF -DBOX2D_DOCS=OFF -DBOX2D_PROFILE=OFF
provider glfw glfw -DGLFW_BUILD_X11=OFF -DGLFW_BUILD_WAYLAND=OFF \
    -DGLFW_BUILD_TESTS=OFF -DGLFW_BUILD_EXAMPLES=OFF -DGLFW_BUILD_DOCS=OFF -DGLFW_INSTALL=OFF

# No system-library fallback: every provider comes from its pinned build tree.
# Box2D's upstream build puts shared libraries in bin, not lib.
common=(--carrot "$carrot" --require-runtime --audit-destructors --sanitize leak)
raylib=(--sdk "raylib=$sdk/raylib/src" --library "raylib=$build/raylib/lib/libraylib.so")
headless=(
    --sdk "sdl3=$sdk/sdl/include" --library "sdl3=$build/sdl/lib/libSDL3.so"
    --sdk "box2d=$sdk/box2d/include" --library "box2d=$build/box2d/bin/libbox2d.so"
    --sdk "glfw=$sdk/glfw/include" --library "glfw=$build/glfw/lib/libglfw.so"
)
export CARROT_CC="$sanitizer_cc" LIBGL_ALWAYS_SOFTWARE=1
unset SDL_DYNAMIC_API

# Keep the independent headless proof even if the display or Mesa fails. A
# failure in either phase or profile still fails the required CI step.
failed=0
for profile in debug release; do
    mode=()
    if [[ $profile == release ]]; then mode=(--release); fi
    echo "Stage 3 headless binding lifetimes ($profile)"
    if ! python3 tests/check_stage3_bindings.py "${common[@]}" "${headless[@]}" "${mode[@]}"; then
        echo "Headless binding lifetimes failed ($profile)." >&2
        failed=1
    fi
done

# Ubuntu's software GLX implementation dlopens this DRI module. An unloaded
# driver loses its global roots before LSan scans process-lifetime allocations.
mesa_dri="/usr/lib/$(cc -print-multiarch)/dri/swrast_dri.so"
if ! command -v xvfb-run >/dev/null || [[ ! -f $mesa_dri ]]; then
    echo "Missing software display prerequisite: need xvfb-run and $mesa_dri." >&2
    exit 1
fi

# Xvfb owns this display. The harness selects and verifies Mesa softpipe; no
# physical GPU, gamepad, audio device, or desktop session is needed.
for profile in debug release; do
    mode=()
    if [[ $profile == release ]]; then mode=(--release); fi
    echo "Raylib softpipe GL and headless image lifetimes ($profile)"
    if ! xvfb-run -a python3 tests/check_stage3_bindings.py "${common[@]}" "${raylib[@]}" \
        --raylib-display --raylib-mesa-dri "$mesa_dri" "${mode[@]}"; then
        echo "Raylib software display lifetimes failed ($profile)." >&2
        failed=1
    fi
done
exit "$failed"
