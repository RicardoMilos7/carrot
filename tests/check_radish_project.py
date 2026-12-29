#!/usr/bin/env python3
"""Exercise the Radish project CLI against real tools and generated apps."""
import argparse
import json
import os
from pathlib import Path
import tempfile

from check_wasm import ROOT, describe, executable, require, run


def check_project(cli, root, env):
    project = root / "radish project with spaces"
    launched = run([cli, "new", project, "--name", "smoke"], cwd=root, env=env)
    require(launched.returncode == 0, f"radish new failed\n{describe(launched)}")
    manifest = project / "radish.toml"
    scaffold = manifest.read_text(encoding="utf-8")
    initial = (project / "src/main.ct").read_bytes()
    require(b"#[radish_app(" in initial, "new scaffold must use the typed startup annotation")

    def radish(*args, success=True):
        result = run([cli, *args], cwd=project, env=env)
        require((result.returncode == 0) == success,
                f"unexpected status from radish {args}\n{describe(result)}")
        return result

    radish("new", project, "--name", "never-replace", success=False)
    require(manifest.read_text(encoding="utf-8") == scaffold and
            (project / "src/main.ct").read_bytes() == initial, "new overwrote existing files")
    radish("config")
    radish("check")
    radish("check", "--target", "wasm32-browser")
    radish("build", "--target", "wasm32-browser")
    wasm = project / "target/radish/wasm32-browser/debug/smoke.wasm"
    require(wasm.is_file() and wasm.read_bytes()[:8] == b"\x00asm\x01\x00\x00\x00",
            "radish build did not emit valid WebAssembly")
    require(wasm.with_suffix(".mjs").is_file(), "radish build did not emit a browser loader")

    for bad, needle in (
        ("[undefined_section]\nunknown = 1\n", b"undefined_section"),
        ("[build]\nentry = \"../outside.ct\"\n", b"entry"),
        ("[window]\nwidth = -1\n", b"width"),
    ):
        manifest.write_text(bad, encoding="utf-8")
        result = radish("config", success=False)
        require(needle in result.stderr + result.stdout, f"missing config field diagnostic\n{describe(result)}")
    manifest.write_text(scaffold, encoding="utf-8")
    require((project / "src/main.ct").read_bytes() == initial, "radish changed app source while building")

    # Editors follow the diagnostic path, not the last generic rejection
    # message. Check the original file and byte range are still navigable.
    source = project / "src/main.ct"
    bad = initial.replace(b'button("Count: {self.count}")', b'unknown_caption("Count: {self.count}")')
    require(bad != initial, "scaffold caption changed")
    source.write_bytes(bad)
    observed = radish("app", source, project / "unused", "--check", "--json-errors", success=False)
    messages = [json.loads(line) for line in observed.stderr.splitlines() if line.strip()]
    errors = [d for d in messages if d.get("code") == "E0002" and "unknown_caption" in d.get("message", "")]
    require(errors, f"missing authored error: {messages}")
    point = errors[0]["span"]
    link = (project / point["file"]).resolve()
    require(link == source.resolve() and link.read_bytes()[point["byte_start"]:point["byte_end"]] == b"unknown_caption"
            and source.read_text(encoding="utf-8").splitlines()[point["line"]-1][point["column"]-1:].startswith("unknown_caption"),
            f"editor location does not select authored token: {point}")
    source.write_bytes(initial)

    guide = ROOT / "website/src/content/docs/radish/docs/cli.md"
    example = guide.read_text(encoding="utf-8").split("```toml\n", 1)[1].split("```", 1)[0]
    manifest.write_text(example, encoding="utf-8")
    radish("config")
    manifest.write_text(scaffold, encoding="utf-8")
    print("Radish project scaffold, validation, native check and browser build passed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--radish", required=True, help="Path to the built Radish CLI")
    parser.add_argument("--carrot", required=True, help="Path to the matching Carrot compiler")
    args = parser.parse_args()
    cli = executable(args.radish)
    env = dict(os.environ, CARROT=os.fspath(executable(args.carrot)),
               CARROT_PACKAGES=os.environ.get("CARROT_PACKAGES", os.fspath(ROOT / "packages")),
               CARROT_JOBS=os.environ.get("CARROT_JOBS", "2"), NO_COLOR="1")
    with tempfile.TemporaryDirectory(prefix="carrot-radish-project-") as directory:
        root = Path(directory).resolve()
        env.setdefault("CARROT_HOME", os.fspath(root / "carrot-home"))
        check_project(cli, root, env)


if __name__ == "__main__":
    main()
