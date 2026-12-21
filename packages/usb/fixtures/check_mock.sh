#!/usr/bin/env bash
# Exercises the system ABI without requiring libusb, privileges, or USB devices.
set -euo pipefail

carrot=${1:-carrot}
fixtures=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/carrot-usb.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT

case $(uname -s) in
  Linux) flags=(-fPIC -shared); suffix=.so ;;
  Darwin) flags=(-dynamiclib); suffix=.dylib ;;
  *) printf '%s\n' 'SKIP: the native mock needs Linux or macOS'; exit 0 ;;
esac
library="$tmp/mock_libusb$suffix"
missing_free="$tmp/no_config_free$suffix"
export CARROT_PACKAGES=${CARROT_PACKAGES:-$(cd "$fixtures/../.." && pwd -P)}
"${CC:-cc}" -std=c11 -Wall -Wextra -Werror "${flags[@]}" "$fixtures/mock_libusb.c" -o "$library"
"${CC:-cc}" -std=c11 -Wall -Wextra -Werror -DCARROT_USB_MOCK_NO_CONFIG_FREE "${flags[@]}" "$fixtures/mock_libusb.c" -o "$missing_free"
"$carrot" run --offline "$fixtures/mock_transport.ct" -- "$library"
"$carrot" run --offline --release "$fixtures/mock_transport.ct" -- "$library"
"$carrot" run --offline "$fixtures/mock_config.ct" -- "$library"
"$carrot" run --offline --release "$fixtures/mock_config.ct" -- "$library"
"$carrot" run --offline "$fixtures/mock_config.ct" -- "$missing_free" missing-free
"$carrot" run --offline --release "$fixtures/mock_config.ct" -- "$missing_free" missing-free
"$carrot" run --offline "$fixtures/mock_hotplug.ct" -- "$library"
"$carrot" run --offline --release "$fixtures/mock_hotplug.ct" -- "$library"

# Use the checking allocator to cover Carrot-side allocations through the
# same cancellation and handle-drop paths the mock tracks on the C side.
# The stock test runner strips custom environment variables. Build its
# dispatcher and pass the one fixture path explicitly in our private directory.
"$carrot" build --offline --tests -j1 "$fixtures/mock_iso.ct" -o "$tmp/iso-debug"
"$carrot" build --offline --release --tests -j1 "$fixtures/mock_iso.ct" -o "$tmp/iso-release"
"$carrot" build --offline --tests -j1 "$fixtures/mock_async.ct" -o "$tmp/async-debug"
"$carrot" build --offline --release --tests -j1 "$fixtures/mock_async.ct" -o "$tmp/async-release"
(
  cd "$tmp"
  CARROT_USB_MOCK_LIBRARY="$library" ./iso-debug 0
  CARROT_USB_MOCK_LIBRARY="$library" ./iso-release 0
  CARROT_USB_MOCK_LIBRARY="$library" ./async-debug 0
  CARROT_USB_MOCK_LIBRARY="$library" ./async-release 0
)
"$carrot" run --offline "$fixtures/mock_drivers.ct" -- "$library"

# A static test SDK exercises [link] and generated function addresses even on
# hosts without a libusb development package. A mock-only symbol in the test
# refuses to link if the system SDK is chosen instead.
mkdir -p "$tmp/sdk" "$tmp/linked/src"
"${CC:-cc}" -std=c11 -Wall -Wextra -Werror -c "$fixtures/mock_libusb.c" -o "$tmp/sdk/mock_libusb.o"
"${AR:-ar}" rcs "$tmp/sdk/libusb-1.0.a" "$tmp/sdk/mock_libusb.o"
cp "$fixtures/mock_linked.ct" "$tmp/linked/src/main.ct"
python3 - "$fixtures/.." "$tmp/linked/carrot.toml" <<'PY_MANIFEST'
import json
from pathlib import Path
import sys

usb = json.dumps(str(Path(sys.argv[1]).resolve()), ensure_ascii=False)
Path(sys.argv[2]).write_text(f'''[package]
name = "usb_linked_check"
version = "0.1.0"
edition = "2027"

[dependencies]
usb = {{ path = {usb}, features = ["linked"] }}
''', encoding="utf-8")
PY_MANIFEST
LIBRARY_PATH="$tmp/sdk${LIBRARY_PATH:+:$LIBRARY_PATH}" "$carrot" run --offline "$tmp/linked"
LIBRARY_PATH="$tmp/sdk${LIBRARY_PATH:+:$LIBRARY_PATH}" "$carrot" run --offline --release "$tmp/linked"
