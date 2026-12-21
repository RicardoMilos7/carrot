#!/usr/bin/env bash
# No hardware or system service is contacted, even when the real service exists.
set -euo pipefail
export LC_ALL=C
umask 077
fixture=$(cd "$(dirname "$0")" && pwd)
tool=${1:-carrot}
# Keep the Unix socket path below sockaddr_un's path limit, even with a long TMPDIR.
private=$(mktemp -d /tmp/carrot-bluez.XXXXXXXXXX)
daemon=
service=
cleanup() {
  if [[ -n "$service" ]]; then kill "$service" 2>/dev/null || true; wait "$service" 2>/dev/null || true; fi
  if [[ -n "$daemon" ]]; then kill "$daemon" 2>/dev/null || true; wait "$daemon" 2>/dev/null || true; fi
  rm -rf -- "$private"
}
trap cleanup EXIT
cc -std=c11 -Wall -Wextra -Werror "$fixture/mock_bluez.c" -l:libsystemd.so.0 -o "$private/service"
cc -std=c11 -Wall -Wextra -Werror -fPIC -shared "$fixture/mock_open.c" -l:libsystemd.so.0 -o "$private/mock_open.so"
# A filesystem socket in the mode-0700 directory keeps the fixture private.
# EXTERNAL authentication lets dbus-daemon verify credentials and confinement
# from the Unix peer; TCP does not provide those on AppArmor-enabled hosts.
cat >"$private/bus.conf" <<CONFIG
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$private/bus.sock</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow user="$(id -u)"/>
    <allow own="org.bluez"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
  </policy>
</busconfig>
CONFIG
export TMPDIR="$private"
dbus-daemon --nofork --config-file="$private/bus.conf" --print-address >"$private/bus.log" &
daemon=$!
for _ in {1..100}; do
  [[ -s "$private/bus.log" ]] && break
  kill -0 "$daemon" 2>/dev/null || break
  sleep 0.02
done
if ! read -r CARROT_TEST_BLUEZ_BUS < "$private/bus.log" ||
    [[ "$CARROT_TEST_BLUEZ_BUS" != "unix:path=$private/bus.sock,guid="* ]]; then
  echo "Private BlueZ bus did not start on its fixture socket" >&2
  exit 1
fi
export CARROT_TEST_BLUEZ_BUS
"$private/service" >"$private/service.log" &
service=$!
for _ in {1..100}; do
  [[ -s "$private/service.log" ]] && break
  kill -0 "$service" 2>/dev/null || break
  sleep 0.02
done
if ! grep -qx ready "$private/service.log"; then
  echo "Synthetic BlueZ service did not register on the private bus" >&2
  exit 1
fi
if [[ ${CARROT_BT_MOCK_RELEASE:-0} == 1 ]]; then
  "$tool" run --release "$fixture/mock_central.ct" -- "$private/mock_open.so"
else
  "$tool" run "$fixture/mock_central.ct" -- "$private/mock_open.so"
fi
