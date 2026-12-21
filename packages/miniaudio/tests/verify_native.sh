#!/usr/bin/env bash
# Positive checks against a caller-supplied, pinned miniaudio header.
set -euo pipefail

root=$(cd "$(dirname "$0")/../../.." && pwd)
cd "$root"
[[ $# == 1 && -f $1 && ${1##*/} == miniaudio.h ]] || {
    echo 'Usage: bash packages/miniaudio/tests/verify_native.sh /path/to/miniaudio.h' >&2
    exit 1
}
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
for profile in debug release; do
    mode=()
    if [[ $profile == release ]]; then mode=(--release); fi
    "$carrot" run --offline "${mode[@]}" packages/miniaudio/tests/layout_probe > "$scratch/carrot"
    diff -u "$scratch/expected" "$scratch/carrot"
    "$carrot" run --offline "${mode[@]}" packages/miniaudio/examples/lifetimes.ct -- \
        "$scratch/libminiaudio-lifetimes.$suffix" "$root/packages/miniaudio/tests/fixture.wav" \
        "$root/packages/miniaudio/tests/fixture.flac" > "$scratch/actual"
    printf '%s\n' 'miniaudio native teardown: every decoder, device and context closed exactly once' | cmp - "$scratch/actual"
    printf 'miniaudio native %s: %s config layout entries; exact Null teardown passed\n' \
        "$profile" "$(wc -l < "$scratch/expected" | tr -d '[:space:]')"
done
