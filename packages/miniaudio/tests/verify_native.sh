#!/usr/bin/env bash
# Positive checks against a caller-supplied, pinned miniaudio header.
set -euo pipefail

root=$(cd "$(dirname "$0")/../../.." && pwd)
cd "$root"
usage() {
    echo 'Usage: bash packages/miniaudio/tests/verify_native.sh [--upstream] [--sanitize address|address-leak] /path/to/miniaudio.h' >&2
    exit 2
}

sanitize=
upstream=0
if [[ ${1:-} == --upstream ]]; then
    upstream=1
    shift
fi
if [[ ${1:-} == --sanitize ]]; then
    [[ $# -ge 2 ]] || usage
    sanitize=$2
    [[ $sanitize == address || $sanitize == address-leak ]] || usage
    shift 2
fi
[[ $# == 1 && -f $1 && ${1##*/} == miniaudio.h ]] || usage
if [[ -n $sanitize && $(uname -s) != Linux ]]; then
    echo 'AddressSanitizer/LeakSanitizer for the Carrot teardown fixture requires Linux.' >&2
    exit 2
fi
header_dir=$(cd "$(dirname "$1")" && pwd)
carrot=${CARROT:-carrot}
compiler=${CC:-cc}
case "$(uname -s)" in
    Linux) suffix=so; shared=(-shared -fPIC -pthread); platform=(-ldl -lm) ;;
    Darwin)
        suffix=dylib
        shared=(-dynamiclib -fPIC -pthread)
        platform=(-framework CoreFoundation -framework CoreAudio -framework AudioToolbox)
        ;;
    *)
        echo 'Use a native Linux or macOS shell; on Windows compile config_layout.c with your C17 toolchain.' >&2
        exit 1
        ;;
esac
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARROT_HOME="${CARROT_HOME:-$scratch/home}"
export CARROT_PACKAGES="$root/packages"
export CARROT_JOBS="${CARROT_JOBS:-1}"

"$compiler" -std=c17 -O2 -Wall -Wextra -Werror -I"$header_dir" \
    packages/miniaudio/tests/config_layout.c -o "$scratch/layout-c"
"$scratch/layout-c" > "$scratch/expected"
"$compiler" -std=gnu11 -O2 -Wall -Wextra -Werror "${shared[@]}" -DCMA_TEST_LIFETIMES -I"$header_dir" \
    packages/miniaudio/native/bridge.c "${platform[@]}" -o "$scratch/libminiaudio-lifetimes.$suffix"
"$compiler" -std=gnu11 -O2 -Wall -Wextra -Werror -pthread -I"$header_dir" \
    packages/miniaudio/tests/capture_ring.c "${platform[@]}" -o "$scratch/capture-ring"
"$scratch/capture-ring"
"$compiler" -std=gnu11 -O2 -Wall -Wextra -Werror -pthread -I"$header_dir" \
    packages/miniaudio/tests/stream_ring.c "${platform[@]}" -o "$scratch/stream-ring"
"$scratch/stream-ring"
"$compiler" -std=gnu11 -O2 -Wall -Wextra -Werror -pthread -I"$header_dir" \
    packages/miniaudio/tests/projected_stream.c "${platform[@]}" -o "$scratch/projected-stream"
"$scratch/projected-stream"
fixture_paths=("$root/packages/miniaudio/tests/fixture.wav" "$root/packages/miniaudio/tests/fixture.flac")
if [[ $upstream == 1 ]]; then
    raw_app="$scratch/raw-app"
    mkdir -p "$raw_app/src"
    printf '%s\n' '[package]' 'name = "miniaudio_raw_probe"' 'version = "0.1.0"' 'edition = "2027"' \
        > "$raw_app/carrot.toml"
    cp packages/miniaudio/bindings/fixtures/upstream_probe.ct "$raw_app/src/main.ct"
    cp packages/miniaudio/tests/fixture.flac "$raw_app/src/fixture.flac"
    include=()
    if [[ $(uname -s) == Linux ]]; then
        resource=$("$compiler" -print-file-name=include)
        if [[ -d $resource ]]; then include=(-I "$resource"); fi
    fi
    python3 packages/miniaudio/bindings/generate_upstream.py --carrot "$carrot" \
        "$header_dir/miniaudio.h" "$raw_app/src/upstream.ct" -- "${include[@]}" \
        -D MA_NO_MP3 -D MA_NO_ENGINE -D MA_NO_RESOURCE_MANAGER
    "$compiler" -std=c17 -O2 -Wall -Wextra -Werror -I"$header_dir" \
        -DMA_NO_MP3 -DMA_NO_ENGINE -DMA_NO_RESOURCE_MANAGER \
        -c packages/miniaudio/bindings/fixtures/upstream_storage.c -o "$scratch/upstream-storage.o"
fi
require_exact_teardown() {
    printf '%s\n' 'miniaudio native teardown: every decoder, device and context closed exactly once' | cmp - "$scratch/actual"
}

run_teardown() {
    local bridge=$1
    shift
    "$carrot" run --offline "$@" packages/miniaudio/examples/lifetimes.ct -- \
        "$bridge" "${fixture_paths[@]}" > "$scratch/actual"
    require_exact_teardown
}

for profile in debug release; do
    mode=()
    if [[ $profile == release ]]; then mode=(--release); fi
    "$carrot" run --offline "${mode[@]}" packages/miniaudio/tests/layout_probe > "$scratch/carrot"
    diff -u "$scratch/expected" "$scratch/carrot"
    run_teardown "$scratch/libminiaudio-lifetimes.$suffix" "${mode[@]}"
    "$carrot" run --offline "${mode[@]}" packages/miniaudio/examples/decode_blocks.ct -- \
        "$scratch/libminiaudio-lifetimes.$suffix" "${fixture_paths[@]}"
    "$carrot" run --offline "${mode[@]}" packages/miniaudio/examples/stream_null.ct -- \
        "$scratch/libminiaudio-lifetimes.$suffix"
    "$carrot" run --offline "${mode[@]}" packages/miniaudio/examples/stream_projected.ct -- \
        "$scratch/libminiaudio-lifetimes.$suffix" > "$scratch/actual"
    printf '%s\n' 'miniaudio Null projected playback: verified literal, refill, underrun and teardown' |
        cmp - "$scratch/actual"
    "$carrot" run --offline "${mode[@]}" packages/miniaudio/examples/stream_routed.ct -- \
        "$scratch/libminiaudio-lifetimes.$suffix" > "$scratch/actual"
    printf '%s\n' 'miniaudio Null routed playback: verified multichannel routing, refill, underrun and teardown' |
        cmp - "$scratch/actual"
    if [[ $upstream == 1 ]]; then
        "$carrot" run --offline "${mode[@]}" \
            --link-lib "$scratch/upstream-storage.o" \
            --link-lib "$scratch/libminiaudio-lifetimes.$suffix" "$raw_app" > "$scratch/actual"
        printf '%s\n' 'miniaudio upstream: native Null, WAV/FLAC, conversion and effect nodes' | cmp - "$scratch/actual"
        printf '%s\n' "miniaudio native $profile: generated upstream declarations passed direct ABI calls"
    fi
    printf 'miniaudio native %s: %s config layout entries; exact Null teardown passed\n' \
        "$profile" "$(wc -l < "$scratch/expected" | tr -d '[:space:]')"
done

if [[ -n $sanitize ]]; then
    # Compile the shared bridge and the Carrot executable with one Clang
    # compiler-rt. The executable supplies the runtime to the loaded bridge.
    sanitizer_cc=${CARROT_CC:-}
    if [[ -z $sanitizer_cc && -n ${LLVM_SYS_231_PREFIX:-} && -x "$LLVM_SYS_231_PREFIX/bin/clang" ]]; then
        sanitizer_cc="$LLVM_SYS_231_PREFIX/bin/clang"
    fi
    if [[ -z $sanitizer_cc ]]; then
        sanitizer_cc=$(command -v clang-23 || command -v clang || true)
    fi
    if [[ -z $sanitizer_cc ]]; then
        echo 'The miniaudio sanitizer fixture needs Clang with compiler-rt; set CARROT_CC to Clang.' >&2
        exit 1
    fi
    detect_leaks=0
    if [[ $sanitize == address-leak ]]; then detect_leaks=1; fi
    sanitizer_flags=(-std=gnu11 -O1 -g -Wall -Wextra -Werror -fno-omit-frame-pointer -fsanitize=address -I"$header_dir")
    "$sanitizer_cc" "${sanitizer_flags[@]}" "${shared[@]}" -DCMA_TEST_LIFETIMES \
        packages/miniaudio/native/bridge.c "${platform[@]}" -o "$scratch/libminiaudio-sanitized.$suffix"
    "$sanitizer_cc" "${sanitizer_flags[@]}" -pthread \
        packages/miniaudio/tests/projected_stream.c "${platform[@]}" -o "$scratch/pcm-routes-sanitized"
    # Build into a distinct target/output directory: a prior ordinary
    # run must not supply the executable to an instrumented bridge.
    CARROT_CC="$sanitizer_cc" CARROT_TARGET_DIR="$scratch/sanitized-target" \
        "$carrot" build --offline --sanitize=address packages/miniaudio/examples/lifetimes.ct \
        -o "$scratch/lifetimes-sanitized"
    # In leak mode a blocked runtime or a leak must fail this check, not
    # silently fall back to address-only instrumentation.
    run_sanitized() {
        ASAN_OPTIONS="detect_leaks=$detect_leaks:halt_on_error=1:allocator_may_return_null=1" \
            LSAN_OPTIONS=exitcode=23 "$@"
    }
    run_sanitized "$scratch/lifetimes-sanitized" \
        "$scratch/libminiaudio-sanitized.$suffix" "${fixture_paths[@]}" > "$scratch/actual"
    require_exact_teardown
    run_sanitized "$scratch/pcm-routes-sanitized" > "$scratch/actual"
    printf '%s\n' \
        'miniaudio projected mono: 256 config bytes, exact wrapped PCM, and native Null lifecycle' \
        'miniaudio routed playback: 64 frame geometries, stereo signs, wrap and Null lifecycle' | cmp - "$scratch/actual"
    if [[ $detect_leaks == 1 ]]; then
        echo 'miniaudio Null teardown and exact PCM routing passed under AddressSanitizer and LeakSanitizer'
    else
        echo 'miniaudio Null teardown and exact PCM routing passed under AddressSanitizer only (leak detection disabled)'
    fi
fi
