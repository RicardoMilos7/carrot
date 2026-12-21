#!/usr/bin/env bash
# Positive native Lua tests. Missing prerequisites are errors, never skips.
set -euo pipefail

root=$(cd "$(dirname "$0")/../../.." && pwd)
cd "$root"
carrot=${CARROT:-carrot}
compiler=${CC:-cc}
platform=$(uname -s)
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
    printf '%s\n' 'Lua real allocator: exactly one close per state and no live allocations' | cmp - "$scratch/actual"
  fi
  printf '%s\n' "Lua native $profile: scripts, named calls and protected worker callbacks passed"
done
