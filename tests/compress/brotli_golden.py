"""Writes tests/compress/brotli_golden/, the Brotli encoder's expected output, checking each file with the reference
decoder first. Run from the repository root with a built runner:

    target/stable/carrot build tests/compress/runner -o target/cmpkat
    uv run --no-project --with brotli==1.2.0 python tests/compress/brotli_golden.py target/cmpkat

The runner's `roundtrip` mode compresses every input; this keeps its levels 0, 5, and 9, and decodes both the one-shot
and the streamed (and flushed) forms with the reference library.
"""

import pathlib
import subprocess
import sys
import tempfile

import brotli

root = pathlib.Path("tests/compress")
golden = root / "brotli_golden"
golden.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory() as out:
    subprocess.run([sys.argv[1], "roundtrip", str(root), out], check=True, stdout=subprocess.DEVNULL)
    for name in ["empty", "one", "text", "zeros", "random", "mixed", "x86"]:
        raw = (root / "inputs" / f"{name}.bin").read_bytes()
        for level in [0, 5, 9]:
            made = pathlib.Path(out) / f"{name}.brotli-{level}"
            for path in [made, made.with_name(made.name + ".stream")]:
                assert brotli.decompress(path.read_bytes()) == raw, path.name
            (golden / f"{name}.br{level}").write_bytes(made.read_bytes())
print("21 golden files, accepted by the reference decoder")
