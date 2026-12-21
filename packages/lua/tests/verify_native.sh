#!/usr/bin/env bash
# Positive native Lua tests. Missing prerequisites are errors, never skips.
set -euo pipefail

root=$(cd "$(dirname "$0")/../../.." && pwd)
cd "$root"
carrot=${CARROT:-carrot}
compiler=${CC:-cc}
platform=$(uname -s)
sanitize=
usage() {
  echo 'Usage: bash packages/lua/tests/verify_native.sh [--sanitize address|address-leak]' >&2
  exit 2
}
if [[ ${1:-} == --sanitize ]]; then
  [[ $# == 2 ]] || usage
  sanitize=$2
  [[ $sanitize == address || $sanitize == address-leak ]] || usage
  shift 2
fi
[[ $# == 0 ]] || usage
if [[ -n $sanitize && $platform != Linux ]]; then
  echo 'The Lua sanitizer gate requires a Linux host with Clang and compiler-rt.' >&2
  exit 2
fi
case "$platform" in
  Linux) suffix=so; default_library=liblua5.4.so.0; shared=(-shared -fPIC) ;;
  Darwin) suffix=dylib; default_library=liblua.5.4.dylib; shared=(-dynamiclib -fPIC) ;;
  *) echo "Use a native Linux or macOS shell; for Windows build worker.c with the Lua SDK." >&2; exit 1 ;;
esac
if [[ -z ${LUA_CFLAGS:-} || -z ${LUA_LDFLAGS:-} || -z ${LUA_LIBRARY:-} ]]; then
  pkg-config --exists lua5.4 || { echo "Install the Lua 5.4 development SDK or set all LUA_* overrides." >&2; exit 1; }
fi
read -r -a includes <<< "${LUA_CFLAGS:-$(pkg-config --cflags lua5.4)}"
read -r -a links <<< "${LUA_LDFLAGS:-$(pkg-config --libs lua5.4)}"
library=${LUA_LIBRARY:-$(pkg-config --variable=libdir lua5.4)/$default_library}
[[ $library == /* && -f $library ]] || { echo "Set LUA_LIBRARY to the absolute path of the Lua 5.4 shared library." >&2; exit 1; }

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
bridge="$scratch/lua-worker.$suffix"
"$compiler" -std=c17 -O2 -Wall -Wextra -Werror "${shared[@]}" "${includes[@]}" \
  packages/lua/native/worker.c "${links[@]}" -o "$bridge"
if [[ $platform == Linux ]]; then
  "$compiler" -std=c17 -O2 -Wall -Wextra -Werror "${shared[@]}" "${includes[@]}" \
    packages/lua/tests/allocator.c "${links[@]}" -ldl -o "$scratch/lua-allocator.so"
fi
export CARROT_PACKAGES="$root/packages"
export CARROT_HOME="${CARROT_HOME:-$scratch/home}"

require_exact_lifecycle() {
  printf '%s\n' 'Lua real allocator: exactly one close per state and no live allocations' | cmp - "$scratch/actual"
}
for profile in debug release; do
  mode=()
  if [[ $profile == release ]]; then mode=(--release); fi
  "$carrot" test --offline "${mode[@]}" packages/lua
  "$carrot" run --offline "${mode[@]}" packages/lua/examples/smoke.ct -- "$library" > "$scratch/actual"
  printf '%s\n' '42' | cmp - "$scratch/actual"
  "$carrot" run --offline "${mode[@]}" packages/lua/examples/call.ct -- "$library" > "$scratch/actual"
  printf '%s\n' 'Lua named calls: detached values, exact integers, error and recovery' | cmp - "$scratch/actual"
  "$carrot" build --offline "${mode[@]}" packages/lua/examples/callback_worker.ct -o "$scratch/lua worker"
  "$scratch/lua worker" "$library" "$bridge" > "$scratch/actual"
  printf '%s\n' 'Lua worker: success, explicit error, panic, timeout, and recovery' | cmp - "$scratch/actual"
  if [[ $platform == Linux ]]; then
    "$carrot" run --offline "${mode[@]}" packages/lua/examples/lifecycle.ct -- "$scratch/lua-allocator.so" > "$scratch/actual"
    require_exact_lifecycle
  fi
  printf '%s\n' "Lua native $profile: scripts, named calls and protected worker callbacks passed"
done


if [[ -n $sanitize ]]; then
  sanitizer_cc=${CARROT_CC:-}
  if [[ -z $sanitizer_cc && -n ${LLVM_SYS_231_PREFIX:-} && -x "$LLVM_SYS_231_PREFIX/bin/clang" ]]; then
    sanitizer_cc="$LLVM_SYS_231_PREFIX/bin/clang"
  fi
  if [[ -z $sanitizer_cc ]]; then
    sanitizer_cc=$(command -v clang-23 || command -v clang || true)
  fi
  if [[ -z $sanitizer_cc ]]; then
    echo 'The Lua sanitizer fixture needs Clang with compiler-rt; set CARROT_CC to Clang.' >&2
    exit 1
  fi
  detect_leaks=0
  if [[ $sanitize == address-leak ]]; then detect_leaks=1; fi
  # The executable and dynamically loaded allocator use the same
  # compiler-rt. The allocator instruments every Lua VM allocation,
  # including those issued by the separately built upstream library.
  "$sanitizer_cc" -std=c17 -O1 -g -Wall -Wextra -Werror -fno-omit-frame-pointer -fsanitize=address \
    "${shared[@]}" "${includes[@]}" packages/lua/tests/allocator.c "${links[@]}" -ldl -o "$scratch/lua-allocator-sanitized.so"
  CARROT_CC="$sanitizer_cc" CARROT_TARGET_DIR="$scratch/sanitized-target" \
    "$carrot" build --offline --sanitize=address packages/lua/examples/lifecycle.ct -o "$scratch/lifecycle"
  # A blocked LeakSanitizer runtime is a failing gate, not a pass.
  ASAN_OPTIONS="detect_leaks=$detect_leaks:halt_on_error=1" LSAN_OPTIONS=exitcode=23 \
    "$scratch/lifecycle" "$scratch/lua-allocator-sanitized.so" > "$scratch/actual"
  require_exact_lifecycle
  if [[ $detect_leaks == 1 ]]; then
    echo 'Lua VM teardown passed under AddressSanitizer and LeakSanitizer'
  else
    echo 'Lua VM teardown passed under AddressSanitizer only (leak detection disabled)'
  fi
fi
