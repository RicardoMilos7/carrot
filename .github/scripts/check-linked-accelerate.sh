#!/usr/bin/env bash
# Build the trusted system SDK bridge and exercise the real linked provider.
set -euo pipefail

if [ "$#" -ne 1 ] || [ "$(uname -s)" != Darwin ]; then
    echo "usage on macOS: $0 PATH_TO_CARROT" >&2
    exit 2
fi
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
bridge="$work/libcarrot_accelerate.dylib"
xcrun --sdk macosx clang -std=c17 -Wall -Wextra -Werror -O2 -fvisibility=hidden \
    -mmacosx-version-min=13.3 -dynamiclib -install_name "$bridge" \
    packages/blas/accelerate_linked/native/accelerate_bridge.c -framework Accelerate -o "$bridge"
python3 tests/check_blas.py --carrot "$1" --provider linked-accelerate --accelerate-bridge "$bridge"
