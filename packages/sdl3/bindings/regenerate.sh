#!/bin/sh
# Run from the repository root with carrot and libclang installed.
set -eu
carrot=${CARROT:-carrot}
header=packages/sdl3/bindings/sdl32.h
out=packages/sdl3/src/raw.ct
"$carrot" bindgen "$header" --out "$out" "$@"
# The C union's generated Clone shim refers to the copyable member structs.
python3 - "$out" <<'PY'
import re
import sys
from pathlib import Path
raw = Path(sys.argv[1])
raw.write_text(re.sub(
    r"^(struct SDL_(?:WindowEvent|KeyboardEvent|MouseMotionEvent|MouseButtonEvent|MouseWheelEvent|TextInputEvent|TextEditingEvent|UserEvent): C, Copy) \{",
    r"\1, Clone {", raw.read_text(), flags=re.M,
))
PY
"$carrot" fmt "$out"
