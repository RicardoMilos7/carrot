#!/usr/bin/env python3
"""Build a real Radish app for wasm32-browser and verify it in a real browser."""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
import zipfile
from time import monotonic

from check_radish_project import check_project
from check_wasm import ROOT, describe, executable, require, run
from check_wasm_browser_compiler import TARGET, in_browser
from radish_browser.wasm_types import function_arities


FIXTURES = ROOT / "tests" / "radish_browser"
JS_PACKAGES = ("radish", "javascript")
# Tight enough to expose aggregate scalarization long before V8 rejects it.
MAX_WASM_PARAMS = 64
GPU_PASSED = "Radish browser conformance passed: WebGPU, Canvas 2D, GPU absence and live device-loss fallback"
CPU_PASSED = "Radish browser conformance passed: Canvas 2D, WebGPU unavailable (no GPU pass)"


def copy_browser_packages(folder):
    for package in JS_PACKAGES:
        source = ROOT / "packages" / package / "browser"
        require(source.is_dir(), f"missing browser modules in {source}")
        shutil.copytree(source, folder / "packages" / package / "browser")


def check_host(engine, browser, root, env):
    folder = root / "host"
    folder.mkdir()
    copy_browser_packages(folder)
    shutil.copyfile(FIXTURES / "host.mjs", folder / "host.mjs")
    print(in_browser(engine, browser, folder, "host.mjs", "Radish browser host lifecycle passed",
                     root, env), flush=True)


def check_documented_bundle(cli, engine, browser, root, env):
    """Run the standalone README workflow, then interact inside the shipped index."""
    folder = root / "clean-bundle"
    folder.mkdir()
    def radish(*args):
        result = run([cli, *args], cwd=folder, env=env)
        require(result.returncode == 0, describe(result))

    radish("new", "counter")
    counter = folder / "counter"
    # The package import must remain live all the way through bundling and
    # rendering, not merely appear in a successful `check` or lockfile.
    model = folder / "model"
    (model / "src").mkdir(parents=True)
    (model / "carrot.toml").write_text('[package]\nname="trail_model"\nversion="0.1.0"\n', encoding="utf-8")
    dep_src = model / "src/trail_model.ct"
    dep_src.write_text('fn caption(): str { "Old" }\n', encoding="utf-8")
    with (counter / "carrot.toml").open("a", encoding="utf-8") as package:
        package.write('\n[dependencies]\ntrail_model={path="../model",optional=true}\n'
                      '[features]\ntrail=["dep:trail_model"]\n')
    with (counter / "radish.toml").open("a", encoding="utf-8") as config:
        config.write('features=["trail"]\n')
    main = counter / "src/main.ct"
    before = main.read_text(encoding="utf-8")
    require('button("Count: {self.count}")' in before, "counter scaffold changed")
    main.write_text('priv use trail_model.caption\n' + before.replace('"Count: {self.count}"',
                    '"{caption()}: {self.count}"'), encoding="utf-8")
    radish("check", "--project", "counter")
    lock = counter / "carrot.lock"
    initial_lock = lock.read_bytes()
    require(b'trail_model' in initial_lock, "dependency missing from annotated project lockfile")
    radish("check", "--project", "counter", "--locked", "--target", "wasm32-browser")
    require(lock.read_bytes() == initial_lock, "locked check modified the project lock")
    dep_src.write_text('fn caption(): str { "Count" }\n', encoding="utf-8")
    # Resynchronize after changing the local dependency, then the release
    # bundle must reproduce the updated project with the lockfile frozen.
    radish("check", "--project", "counter")
    with (counter / "radish.toml").open("a", encoding="utf-8") as config:
        config.write('locked=true\n')
    radish("bundle", "--project", "counter", "--target", "wasm32-browser")
    archive = folder / "counter/target/radish/wasm32-browser/release/bundle/counter-0.1.0-wasm32-browser.zip"
    with zipfile.ZipFile(archive) as site:
        site.extractall(folder / "site")
    # Only serve the extracted bundle; the fixture's iframe loads its real index.html.
    proof = folder / "browser-check"
    proof.mkdir()
    shutil.move(folder / "site", proof / "site")
    shutil.copyfile(FIXTURES / "bundle.mjs", proof / "bundle.mjs")
    print(in_browser(engine, browser, proof, "bundle.mjs", "Standalone counter bundle incremented",
                     root, env), flush=True)


def check_native_refusal(carrot, root, env):
    source = FIXTURES / "native_service.ct"
    expected_source = ROOT / "packages" / "radish" / "src" / "platform.ct"
    artifact = root / "unexpected-native-app.wasm"
    for command in ("check", "build"):
        output = ("-o", artifact) if command == "build" else ()
        result = run([carrot, command, "--offline", "--diagnostic-format", "json", *TARGET, source, *output],
                     cwd=root, env=env)
        errors = [item for line in (result.stdout + b"\n" + result.stderr).splitlines()
                  if line.startswith(b"{")
                  and (item := json.loads(line)).get("type") == "diagnostic" and item.get("severity") == "error"]
        require(result.returncode == 1 and errors and all(entry.get("code") == "E0314" for entry in errors)
                and any((root / (entry.get("span") or {}).get("file", "")).resolve() == expected_source
                        for entry in errors)
                and not artifact.exists() and not artifact.with_suffix(".mjs").exists(),
                f"reachable native Radish service should fail before linking ({command})\n{describe(result)}")
    print("Reachable desktop service rejected on wasm32-browser (E0314)", flush=True)


def check_annotated_entry(cli, root, env):
    program = FIXTURES / "main.ct"
    args = [cli, "app", program, root / "unused", "--check"]
    native = run(args, cwd=root, env=env)
    require(native.returncode == 0, f"annotated desktop entry did not type-check\n{describe(native)}")
    print("Annotated desktop entry type-check passed", flush=True)

    source = program.read_text(encoding="utf-8")
    alias = source.replace(
        "#[radish_app(model: Model, message: Message, desktop: Desktop, browser: configure_browser)]",
        "type UIModel = Model\ntype UIMsg = Message\n"
        "#[radish_app(message: UIMsg, browser: Option.Some(configure_browser), "
        "desktop: Option.Some(Desktop), model: UIModel)]",
    )
    require(alias != source, "typed annotation test fixture changed")
    cases = (
        ("aliases and reordered fields", alias, None),
        ("wrong kind", source.replace("model: Model", "model: Message"), "E0236"),
        ("wrong interface", source.replace("message: Message, desktop", "message: i32, desktop"), "E0141"),
        ("wrong desktop provider", source.replace("desktop: Desktop", "desktop: Model"), "E0141"),
        ("wrong function signature", source.replace("browser: configure_browser", "browser: configure_desktop_wrong")
         + "\nfn configure_desktop_wrong(): i32 { 0 }\n", "E0003"),
        ("quoted function", source.replace("browser: configure_browser", 'browser: "configure_browser"'), "E0236"),
    )
    for index, (name, body, code) in enumerate(cases):
        item = root / f"decl_{index}.ct"
        item.write_text(body, encoding="utf-8")
        check = run([cli, "app", item, root / "unused", "--check"], cwd=root, env=env)
        if code is None:
            require(check.returncode == 0, f"{name} did not type-check\n{describe(check)}")
        else:
            require(check.returncode == 1 and code in describe(check),
                    f"{name} should fail with {code}\n{describe(check)}")
    print("Typed annotation aliases, constraints and function signatures verified", flush=True)


def run_profile(cli, engine, browser, mode, root, env, require_webgpu):
    folder = root / mode
    folder.mkdir()
    program = FIXTURES / "main.ct"
    profile = ("--release",) if mode == "release" else ()
    artifact = folder / "app.wasm"
    start = monotonic()
    built = run([cli, "app", program, artifact, "--target", "wasm32-browser", *profile], cwd=root, env=env)
    require(built.returncode == 0, f"annotated browser build failed\n{describe(built)}")
    elapsed = monotonic() - start
    require(artifact.with_suffix(".mjs").is_file(), f"no ES module emitted for {mode}")
    try:
        arities = function_arities(artifact.read_bytes())
    except ValueError as error:
        raise RuntimeError(f"{mode} Radish Wasm types: {error}") from error
    require(arities, f"{mode} Radish Wasm has no function types")
    largest = max(arities)
    require(largest <= MAX_WASM_PARAMS,
            f"{mode} Radish Wasm type {arities.index(largest)} has {largest} parameters "
            f"(limit {MAX_WASM_PARAMS}); by-value aggregates must not flatten into many parameters")
    print(f"{mode} Radish Wasm: {len(arities)} function types, at most {largest} parameters "
          f"(budget {MAX_WASM_PARAMS})", flush=True)
    shutil.copyfile(FIXTURES / "browser.mjs", folder / "browser.mjs")
    copy_browser_packages(folder)
    (folder / "test-config.mjs").write_text(
        f"export const requireWebGpu = {str(require_webgpu).lower()};\n"
        f"export const requireHighDpi = {str(engine == 'chromium').lower()};\n",
        encoding="utf-8",
    )
    observed = in_browser(engine, browser, folder, "browser.mjs",
                          GPU_PASSED if require_webgpu else None, root, env,
                          chromium_gpu=True, chromium_args=("--force-device-scale-factor=2",))
    require(observed in (GPU_PASSED, CPU_PASSED), f"unexpected {mode} conformance output: {observed}")
    print(f"{mode} ({elapsed:.1f} s compile): {observed}", flush=True)


def check_site(engine, browser, dist, base, root, env, require_webgpu):
    require((dist / "radish" / "examples" / "index.html").is_file(), f"no built Radish gallery in {dist}")
    segments = base.strip("/").split("/")
    require(all(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", part) for part in segments),
            "Use the site's non-root base, e.g. --site-base /carrot/")
    base = "/" + "/".join(segments) + "/"
    folder = root / "website"
    mount = folder.joinpath(*segments)
    mount.parent.mkdir(parents=True)
    try:
        # Keep the test HTML outside the output tree and serve only the built site.
        mount.symlink_to(dist, target_is_directory=True)
    except OSError:
        # Windows can require separate permissions to create directory symlinks.
        shutil.copytree(dist, mount)
    for script in ("site.mjs", "example_interactions.mjs"):
        shutil.copyfile(FIXTURES / script, folder / script)
    (folder / "site-config.mjs").write_text(
        "export const base = " + json.dumps(base) + ";\n"
        + f"export const requireWebGpu = {str(require_webgpu).lower()};\n",
        encoding="utf-8",
    )
    print(in_browser(engine, browser, folder, "site.mjs",
                     "Every live Radish website example rendered; counter interaction, restart and teardown passed",
                     root, env, chromium_gpu=require_webgpu), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", ROOT / "target/ci/carrot"))
    parser.add_argument("--profile", choices=("debug", "release"), action="append", help="default: both")
    browser = parser.add_mutually_exclusive_group()
    browser.add_argument("--chromium", help="Chrome or Chromium; default: CHROMIUM or chromium")
    browser.add_argument("--firefox", help="Path to installed Firefox; Canvas 2D still tested without WebGPU")
    browser.add_argument("--manual-browser", action="store_true", help="Open the ephemeral loopback URLs in a real browser")
    parser.add_argument("--require-webgpu", action="store_true", help="Fail if any profile does not use real WebGPU (CI)")
    parser.add_argument("--site-dir", type=Path, help="Also test all live embeds in an already-built Astro dist directory")
    parser.add_argument("--site-base", default="/carrot/", help="The non-root CARROT_SITE_BASE used to build that dist")
    subset = parser.add_mutually_exclusive_group()
    subset.add_argument("--site-only", action="store_true", help="Test the built website only; requires --site-dir")
    subset.add_argument("--host-only", action="store_true", help="Test the browser host with a mock guest, without a compiler")
    args = parser.parse_args()
    if args.site_only and not args.site_dir:
        parser.error("--site-only requires --site-dir")
    if args.manual_browser:
        engine, browser = "manual", None
    elif args.firefox:
        engine, browser = "firefox", executable(args.firefox)
    else:
        engine, browser = "chromium", executable(args.chromium or os.environ.get("CHROMIUM", "chromium"))
    carrot = None if args.site_only or args.host_only else executable(args.carrot)
    env = dict(os.environ, CARROT_JOBS=os.environ.get("CARROT_JOBS", "2"),
               CARROT_PACKAGES=os.environ.get("CARROT_PACKAGES", os.fspath(ROOT / "packages")), NO_COLOR="1")
    with tempfile.TemporaryDirectory(prefix="carrot-radish-browser-") as directory:
        root = Path(directory).resolve()
        env["CARROT_TARGET_DIR"] = os.fspath(root / "target")
        env.setdefault("CARROT_HOME", os.fspath(root / "carrot-home"))
        if not args.site_only:
            check_host(engine, browser, root, env)
        if carrot is not None:
            check_native_refusal(carrot, root, env)
            cli = root / ("radish.exe" if os.name == "nt" else "radish")
            env["CARROT"] = os.fspath(carrot)
            cli_build = run([carrot, "build", "--offline", ROOT / "packages/radish-cli", "-o", cli], cwd=root, env=env)
            require(cli_build.returncode == 0, f"Radish CLI build failed\n{describe(cli_build)}")
            check_documented_bundle(cli, engine, browser, root, env)
            check_annotated_entry(cli, root, env)
            check_project(cli, root, env)
            if sys.platform == "linux":
                for test, options in (
                    (ROOT / "packages/radish-cli/tests/check_dev_workflow.py", [cli]),
                    (ROOT / "tests/radish_project/check_utilities.py", ["--radish", cli]),
                ):
                    result = run([sys.executable, test, *options], cwd=root, env=env)
                    require(result.returncode == 0, describe(result))
                    print(result.stdout.decode("utf-8", errors="replace"), end="", flush=True)
            for mode in args.profile or ("debug", "release"):
                run_profile(cli, engine, browser, mode, root, env, args.require_webgpu)
        if args.site_dir:
            check_site(engine, browser, args.site_dir.resolve(strict=True), args.site_base, root, env, args.require_webgpu)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except RuntimeError as error:
        print(error, file=sys.stderr)
        sys.exit(1)
