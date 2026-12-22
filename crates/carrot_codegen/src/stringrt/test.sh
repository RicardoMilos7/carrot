#!/bin/sh
# Exercise every inline length/capacity pair, including allocation failure and owner relocation.
set -eu
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for width in 32 64; do
    n=$((3 * width / 8 - 1))
    sed -e "s/@I@/i$width/g" -e "s/@N@/$n/g" -e "s/@PREV@/$((n-1))/g" -e "s/@SIZE@/$((n+1))/g" short.ll.in > "$work/text$width.ll"
    "${LLVM_AS:-llvm-as}" "$work/text$width.ll" -o /dev/null
done
width=$(getconf LONG_BIT)
"${CARROT_CLANG:-clang}" -std=c11 -O2 -Wno-override-module contract.c "$work/text$width.ll" -o "$work/check"
"$work/check"
