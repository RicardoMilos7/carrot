#!/usr/bin/env bash
# Native display oracle for the interactive gallery. Run on a Linux host with verified distribution packages.
set -euo pipefail
binary=$(realpath "${1:?path to the compiled Beet native_pictures gallery}")
here=$(cd "$(dirname "$0")" && pwd)
if [[ ${2:-} != --in-x ]]; then
    # xvfb-run creates an Xauthority cookie. Never expose this test server over TCP.
    exec xvfb-run -a -s '-screen 0 960x640x24 -nolisten tcp' bash "$here/live-pictures.sh" "$binary" --in-x
fi
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export LIBGL_ALWAYS_SOFTWARE=1
unset TMUX STY
# A terminal does not necessarily propagate its child's status. Save the Python status through an explicit receipt.
runner='if /usr/bin/python3 "$1" "$2" --live "$3" --check-display >"$4" 2>&1; then printf "ok\n" >"$5"; fi'
for mode in kitty sixel; do
    if [[ $mode == kitty ]]; then
        command=(kitty --config NONE -o linux_display_server=x11 -o enable_audio_bell=no)
    else
        command=(xterm -ti vt340 -xrm 'XTerm*allowWindowOps: true' -e)
    fi
    log=$tmp/$mode.log
    receipt=$tmp/$mode.pass
    ok=true
    # Allow the bounded six-second readiness handshake in addition to the display checks.
    timeout 50s "${command[@]}" sh -c "$runner" beet "$here/verify_pictures.py" "$binary" "$mode" "$log" "$receipt" || ok=false
    [[ ! -f $log ]] || cat "$log"
    [[ $ok == true && -f $receipt ]] || { echo "Failed real terminal: $mode" >&2; exit 1; }
done
