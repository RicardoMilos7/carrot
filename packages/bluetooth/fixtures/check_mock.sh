#!/usr/bin/env bash
# No hardware or system service is contacted, even when the real service exists.
set -euo pipefail
export LC_ALL=C
fixture=$(cd "$(dirname "$0")" && pwd)
tool=${1:-carrot}
private=$(mktemp -d "${TMPDIR:-/tmp}/carrot-bluez.XXXXXXXXXX")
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
# Restrict mock traffic to an ephemeral port on this container's loopback.
# This deliberately isolated anonymous bus is never used outside the fixture.
cat >"$private/bus.conf" <<'CONFIG'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>tcp:host=127.0.0.1,port=0,family=ipv4</listen>
  <auth>ANONYMOUS</auth>
  <allow_anonymous/>
  <policy context="default">
    <allow user="*"/>
    <allow own="*"/>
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
  sleep 0.02
done
read -r DBUS_SYSTEM_BUS_ADDRESS < "$private/bus.log"
[[ "$DBUS_SYSTEM_BUS_ADDRESS" == tcp:host=127.0.0.1,* ]]
export DBUS_SYSTEM_BUS_ADDRESS
"$private/service" >"$private/service.log" &
service=$!
for _ in {1..100}; do
  [[ -s "$private/service.log" ]] && break
  sleep 0.02
done
grep -qx ready "$private/service.log"
if [[ ${CARROT_BT_MOCK_RELEASE:-0} == 1 ]]; then
  "$tool" run --release "$fixture/mock_central.ct" -- "$private/mock_open.so"
else
  "$tool" run "$fixture/mock_central.ct" -- "$private/mock_open.so"
fi
