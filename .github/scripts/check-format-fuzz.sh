#!/usr/bin/env bash
# Run only structured, bounded, offline official-format checks.
set -euo pipefail

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
source_dir="$repo/tests/stage3_formats"
carrot=${CARROT:-"$repo/target/ci/carrot"}
seconds=${STAGE3_FUZZ_SECONDS:-45}
if [[ ! $seconds =~ ^([1-9]|[1-9][0-9]|1[01][0-9]|120)$ ]]; then
    echo "STAGE3_FUZZ_SECONDS must be between 1 and 120" >&2
    exit 2
fi
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

# Keep corpus additions, the compiler's cache and replay staging out of the checkout.
pkg="$stage/formats"
mkdir -p "$pkg"
cp -- "$source_dir/carrot.toml" "$pkg/"
cp -R -- "$source_dir/src" "$pkg/"
export CARROT_HOME="$stage/home"
export CARROT_PACKAGES="$repo/packages"
for target in text_roundtrip binary_roundtrip; do
    mkdir -p "$pkg/fuzz/corpus/$target" "$pkg/fuzz/artifacts/$target"
    cp -- "$pkg"/src/fixtures/*.seed "$pkg/fuzz/corpus/$target/"
    cp -- "$pkg"/src/fixtures/*.seed "$pkg/fuzz/artifacts/$target/"
done

# Verify dispatch for the same benign seeds before starting either bounded session.
"$carrot" test --offline --fuzz-replay "$pkg"
for target in text_roundtrip binary_roundtrip; do
    "$carrot" fuzz "$pkg" "$target" --offline --max-time "$seconds" -- -max_len=256 -timeout=3
done
