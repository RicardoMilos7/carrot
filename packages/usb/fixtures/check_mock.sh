#!/usr/bin/env bash
# Exercises the system ABI without requiring libusb, privileges, or USB devices.
set -euo pipefail

carrot=${1:-carrot}
fixtures=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/carrot-usb.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT

case $(uname -s) in
  Linux) flags=(-fPIC -shared); library="$tmp/mock_libusb.so" ;;
  Darwin) flags=(-dynamiclib); library="$tmp/mock_libusb.dylib" ;;
  *) printf '%s\n' 'SKIP: the native mock needs Linux or macOS'; exit 0 ;;
esac
export CARROT_PACKAGES=${CARROT_PACKAGES:-$(cd "$fixtures/../.." && pwd -P)}
"${CC:-cc}" -std=c11 -Wall -Wextra -Werror "${flags[@]}" "$fixtures/mock_libusb.c" -o "$library"
"$carrot" run --offline "$fixtures/mock_transport.ct" -- "$library"
"$carrot" run --offline --release "$fixtures/mock_transport.ct" -- "$library"
"$carrot" run --offline "$fixtures/mock_hotplug.ct" -- "$library"
"$carrot" run --offline --release "$fixtures/mock_hotplug.ct" -- "$library"

# Use the checking allocator to cover Carrot-side allocations through the
# same cancellation and handle-drop paths the mock tracks on the C side.
# The stock test runner strips custom environment variables. Build its
# dispatcher and pass the one fixture path explicitly in our private directory.
"$carrot" build --offline --tests -j1 "$fixtures/mock_iso.ct" -o "$tmp/iso-debug"
"$carrot" build --offline --release --tests -j1 "$fixtures/mock_iso.ct" -o "$tmp/iso-release"
(
  cd "$tmp"
  CARROT_USB_MOCK_LIBRARY="$library" ./iso-debug 0
  CARROT_USB_MOCK_LIBRARY="$library" ./iso-release 0
)
"$carrot" run --offline "$fixtures/mock_drivers.ct" -- "$library"
