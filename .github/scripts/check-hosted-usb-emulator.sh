#!/usr/bin/env bash
# Only for the disposable GitHub-hosted Linux native-package job. The normal
# USB test runner remains preprovision-only on developer machines.
set -euo pipefail

skip() {
    printf 'SKIP hosted USB emulator: %s\n' "$*"
    exit 0
}

[[ $# = 1 ]] || { echo "Usage: $0 CARROT" >&2; exit 2; }
[[ ${GITHUB_ACTIONS:-} = true && ${RUNNER_ENVIRONMENT:-} = github-hosted && ${RUNNER_OS:-} = Linux ]] ||
    skip "not a disposable GitHub-hosted Linux runner"
carrot=$1
[[ -x $carrot ]] || { echo "Not executable: $carrot" >&2; exit 2; }
for tool in modprobe modinfo setfacl; do
    command -v "$tool" >/dev/null || skip "$tool is unavailable"
done
for module in dummy_hcd g_zero; do
    [[ ! -e /sys/module/$module ]] || skip "$module is already loaded; leave existing setup untouched"
    modinfo "$module" >/dev/null 2>&1 || skip "kernel does not provide $module"
done
shopt -s nullglob
controllers=(/sys/class/udc/*)
(( ${#controllers[@]} == 0 )) || skip "a USB device controller already exists"

loaded_hcd=0
loaded_zero=0
cleanup() {
    local status=$?
    trap - EXIT
    if (( loaded_zero )) && ! sudo modprobe -r g_zero; then status=1; fi
    if (( loaded_hcd )) && ! sudo modprobe -r dummy_hcd; then status=1; fi
    exit "$status"
}
trap cleanup EXIT
sudo modprobe dummy_hcd || skip "runner did not allow loading dummy_hcd"
loaded_hcd=1
controllers=(/sys/class/udc/*)
(( ${#controllers[@]} == 1 )) || { echo "Expected exactly one virtual USB controller" >&2; exit 1; }
# g_zero may bind the only UDC. Do not load it unless that UDC belongs to
# the emulated platform device created above, not a physical controller.
controller=$(realpath -e -- "${controllers[0]}")
[[ $controller =~ ^/sys/devices/platform/dummy_udc\.[0-9]+/udc/dummy_udc\.[0-9]+$ ]] ||
    { echo "Refusing an unrecognized USB device controller" >&2; exit 1; }
# dummy_hcd registers separate dummy_hcd and dummy_udc platform devices.
# Verify the gadget-side binding before g_zero can claim a controller.
controller_device=${controller%/udc/*}
[[ $(realpath -e -- "$controller_device/driver") = /sys/bus/platform/drivers/dummy_udc ]] ||
    { echo "Refusing a controller not bound to the dummy UDC driver" >&2; exit 1; }
sudo modprobe g_zero || skip "runner did not allow binding Gadget Zero"
loaded_zero=1

# Give this job user access to precisely the identified virtual device.
# Reuse the normal gate's exact sysfs checks, and verify the character-device
# identity before applying an ACL. Never change all USB device permissions.
node=$(python3 - <<'PY'
import os
from pathlib import Path
import stat
import sys
import time
sys.path.insert(0, "tests")
from usb_emulator_gate import EmulatorMissing, find_gadget

for _ in range(50):
    try:
        gadget = find_gadget()
        node = Path(f"/dev/bus/usb/{gadget.bus:03}/{gadget.address:03}")
        info = node.lstat()
    except (EmulatorMissing, FileNotFoundError):
        time.sleep(0.1)
        continue
    expected = os.makedev(189, (gadget.bus - 1) * 128 + gadget.address - 1)
    if not stat.S_ISCHR(info.st_mode) or info.st_rdev != expected or node.resolve() != node:
        raise SystemExit("Refusing an unrecognized USB device node")
    print(node)
    break
else:
    raise SystemExit("Loaded the virtual modules but no verified Gadget Zero appeared")
PY
)
sudo setfacl -m "u:$(id -u):rw" "$node"
export CARROT_TEST_USB_EMULATOR=1
python3 tests/check_usb.py --carrot "$carrot" --emulator-only --require-emulator
python3 tests/check_usb.py --carrot "$carrot" --emulator-only --require-emulator --release
