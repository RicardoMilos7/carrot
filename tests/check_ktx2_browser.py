#!/usr/bin/env python3
"""Exercise the real optional Khronos KTX/Basis adapter without a network decoder."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from check_wasm import ROOT, executable, require
from check_wasm_browser_compiler import in_browser


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", required=True, type=Path)
    parser.add_argument("--provider", required=True, type=Path, help="directory with the pinned libktx_read JS and Wasm")
    parser.add_argument("--chromium", default=os.environ.get("CHROMIUM"), required=not os.environ.get("CHROMIUM"))
    args = parser.parse_args()
    provider = args.provider.resolve()
    browser = executable(args.chromium)
    env = dict(os.environ, CARROT_PACKAGES=str(ROOT / "packages"), CARROT_NO_VERDICT_CACHE="1")
    images = ROOT / "packages" / "images"
    check = images / "browser" / "check"
    with tempfile.TemporaryDirectory(prefix="carrot-ktx2-browser-") as directory:
        folder = Path(directory)
        guest = folder / "guest.wasm"
        subprocess.run(
            [str(args.carrot.resolve()), "build", str(check), "--locked", "--target", "wasm32-browser", "-o", str(guest)],
            cwd=ROOT, env=env, check=True,
        )
        expected = "7 byte-exact Basis mips; optional provider fallback; offline decode"
        observed = subprocess.run(
            ["node", str(check / "verify.mjs"), str(provider / "libktx_read.js"),
             str(provider / "libktx_read.wasm"), str(guest.with_suffix(".mjs"))],
            cwd=ROOT, env=env, check=True, text=True, stdout=subprocess.PIPE,
        ).stdout.strip()
        require(observed == expected, f"Node KTX2 conformance result: {observed!r}")
        print(f"Node: {observed}", flush=True)

        browse = folder / "browser"
        browse.mkdir()
        (browse / "check").mkdir()
        for source in (guest, guest.with_suffix(".mjs"), images / "browser" / "basis.mjs",
                       provider / "libktx_read.js", provider / "libktx_read.wasm"):
            shutil.copyfile(source, browse / source.name)
        shutil.copyfile(check / "verify.mjs", browse / "check" / "verify.mjs")
        for stem in ("etc1s-color", "uastc-data", "uastc-raw"):
            for extension in ("ktx2", "rgba"):
                name = f"{stem}.{extension}"
                shutil.copyfile(images / "src" / "fixtures" / "ktx2" / name, browse / name)

        (browse / "app.mjs").write_text(
            """import { verifyBasis, sampleLanes } from "./check/verify.mjs";
import { instantiate } from "./guest.mjs";

export async function verify() {
    await new Promise((resolve, reject) => {
        const script = document.createElement("script");
        script.src = "./libktx_read.js";
        script.onload = resolve;
        script.onerror = reject;
        document.head.append(script);
    });
    const read = async url => new Uint8Array(await (await fetch(url)).arrayBuffer());
    const [provider, guest, lanes] = await Promise.all([
        read("./libktx_read.wasm"), read("./guest.wasm"), sampleLanes(read),
    ]);
    const ktx = await globalThis.createKtxReadModule({wasmBinary: provider});
    return verifyBasis(ktx, instantiate, guest, lanes);
}
""", encoding="utf-8",
        )
        receipt = in_browser("chromium", browser, browse, "app.mjs", expected, folder, env)
        print(f"Chromium: {receipt}")


if __name__ == "__main__":
    main()
