#!/bin/sh
# Needs the Carrot compiler, wasm-ld and Node. Exercises the shipped target
# overlay in isolation so it does not depend on GPU, DOM or a display.
set -eu
carrot=${1:-carrot}
repo=$(CDPATH= cd -- "$(dirname -- "$0")/../../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT HUP INT TERM
mkdir "$work/src" "$work/src-browser"
cp "$repo/packages/radish/src/helper_process.ct" "$work/src/"
cp "$repo/packages/radish/src-browser/helper_process.ct" "$work/src-browser/"
cat >"$work/carrot.toml" <<'MANIFEST'
[package]
name = "browser_helper_smoke"
version = "0.1.0"
edition = "2027"
MANIFEST
cat >"$work/src/main.ct" <<'CARROT'
use helper_process.{HelperError, run_bundle_helper}
fn main() {}
js fn unavailable(): i32 {
    let args: List<String> = List.new()
    if run_bundle_helper("/unused", "unused", args.as_slice()).err() == Option.Some(HelperError.Unsupported) {
        return 1
    }
    0
}
CARROT
cat >"$work/smoke.mjs" <<'JS'
import assert from "node:assert/strict";
import { instantiate } from "./app.mjs";
const session = await instantiate();
try {
  assert.equal(session.callExport("unavailable"), 1);
} finally {
  session.dispose();
}
JS
"$carrot" build --offline --target wasm32-browser "$work" -o "$work/app.wasm"
node "$work/smoke.mjs"
printf 'Radish browser helper refuses process authority.\n'
