#!/usr/bin/env python3
"""Exercise real published Rust crates through generated Carrot APIs, not handwritten facades.

Default: resolve the checked-in graph for the current host, explicitly add the
same dependency, check editor readiness, then compile and execute offline.
--fresh instead tests add into a manifest that has no foreign dependency yet.
--offline-cache copies already-fetched official crates.io data into each test.
"""
import argparse
from dataclasses import dataclass
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from lsp_probe import verify_callable


ROOT = Path(__file__).resolve().parents[2]
FIXTURES = Path(__file__).with_name("real_crates")


@dataclass(frozen=True)
class Case:
    package: str
    version: str
    sha256: str
    output: str
    call: str
    name: str
    types: tuple[str, ...]
    docs: str
    upstream: tuple[str, str]
    options: tuple[str, ...] = ()


# Exact outputs from directly compiled Rust APIs, with binary/non-ASCII and
# invalid-input assertions inside the same Carrot programs.
CASES = {
    "base64": Case(
        "base64", "0.22.1", "72b3254f16251a8381aa12e40e3c4d2f0199f8c6508fbecb9d91f575e0fbb8c6",
        "base64: Q2Fycm90AP8=", "engine.encode(", "encode", ("[u8]", "String"),
        "Encode arbitrary octets", ("GeneralPurposeOwned.encode", "src/engine/mod.rs")),
    "hex": Case(
        "hex", "0.4.3", "7f24254aa9a54b5c858eaee2f5bccdb46aaf0e486a595ed5fd8f86ba55232a70",
        "hex: 436172726f7400ff", "hex.decode(", "decode", ("[u8]", "Result<List<u8>, FromHexErrorOwned>"),
        "Decodes a hex string into raw bytes", ("decode", "src/lib.rs")),
    "url": Case(
        "url", "2.5.4", "32f8b686cadd1473f4bd0117a5d28d36b1ade384ea9b5069a1c40aefed7fda60",
        "url: example.com /a", "address.host_str(", "host_str", ("Option<String>",),
        "representation of the host", ("UrlOwned.host_str", "src/lib.rs")),
    "fastrand": Case(
        "fastrand", "2.3.0", "37909eebbb50d72f9059c3b6d82c0463f2ff062c9e95845c43a6c9c0355411be",
        "fastrand: false c65f085215a65b7e", "random.get_seed(", "get_seed", ("u64",),
        "seed that is being held", ("RngOwned.get_seed", "src/lib.rs")),
    "unicode_ident": Case(
        "unicode-ident", "1.0.24", "e6e4313cd5fcd3dad5cafa179702e2b244f760991f45397d14d4ebf38247da75",
        "unicode-ident: PASS", "unicode_ident.is_xid_start(", "is_xid_start", ("char", "bool"),
        "Unicode property", ("is_xid_start", "src/lib.rs")),
    "serde_json": Case(
        "serde_json", "1.0.145", "402a6f66d8c709116cf22f558eab210f5a50187f702eb4d7e5ef38d9a7f1c79c",
        "serde_json typed native PASS", "map.insert(", "insert", ("str", "ValueOwned", "Option<ValueOwned>"),
        "Inserts a key-value pair", ("MapStringValueOwned.insert", "src/map.rs"),
        ('instantiate=["parse_json = from_str::<Value>", "render_json = to_string::<Value>"]',)),
    "uuid": Case(
        "uuid", "1.18.1", "2f87b8aa10b915a06587d0dec516c282ff295b475d94abf425d62b57710070a2",
        "uuid typed native PASS", "v.as_fields(", "as_fields", ("u32", "u16", "[u8; 8]"),
        "Returns the four field values", ("UuidOwned.as_fields", "src/lib.rs")),
    "semver": Case(
        "semver", "1.0.27", "d767eb0aabc880b29956c35734170f26ed551a859dbd361d140cdbeca61ab1e2",
        "semver typed native PASS", "req.matches(", "matches", ("VersionOwned", "bool"),
        "satisfies the version requirement", ("VersionReqOwned.matches", "src/lib.rs")),
    "pattern": Case(
        "regex-lite", "0.1.9", "cab834c73d247e67f4fae452806d17d3c7501756d98c8808d7c9c7aa7d18f973",
        "regex-lite: 7", "re.find_then_as_str(", "find_then_as_str", ("str", "Option<String>"),
        "in a single loan scope", ("RegexOwned.find_then_as_str", "src/string.rs")),
    "bytes": Case(
        "bytes", "1.12.2", "776dfebd015e2d8732c684a2c71003674ccb49457b539b9e82151ba38e96dd7c",
        "bytes: 0:255", "buffer.put_u32(", "put_u32", ("u32",),
        "big-endian byte order", ("BytesMutOwned.put_u32", "src/buf/buf_mut.rs")),
    "chrono": Case(
        "chrono", "0.4.42", "145052bdd345b87320e369255277e3fb5152762ad123a901ef5c262dd38fe8d2",
        "chrono: 2024-3-1", "NaiveDate.from_ymd_opt(", "from_ymd_opt", ("i32", "Option<NaiveDateOwned>"),
        "The specified calendar day does not exist", ("NaiveDate.from_ymd_opt", "src/naive/date/mod.rs"),
        options=('default-features=false', 'features=["std"]')),
    "time": Case(
        "time", "0.3.44", "91e7d9e3bb61134e77bde20dd4825b97c010155709965fedf0f49bb138e52a9d",
        "time: 2024-1", "Date.from_calendar_date(", "from_calendar_date", ("MonthValue", "Result<DateOwned, ComponentRangeOwned>"),
        "Attempt to create a", ("Date.from_calendar_date", "src/date.rs")),
}


def command(carrot, project, env, *args):
    result = subprocess.run([carrot, *args], cwd=project, env=env, text=True,
                            encoding="utf-8", errors="replace", timeout=900, capture_output=True)
    if result.returncode:
        raise AssertionError(f"{project.name}: carrot {' '.join(args)} failed\n{result.stdout}\n{result.stderr}")
    return result.stdout.strip()


def verify(carrot, project, alias, cache, fresh):
    case = CASES[alias]
    project = project.resolve()
    project.mkdir(parents=True, exist_ok=True)
    if any(project.iterdir()):
        raise ValueError(f"{project} must be empty")
    env = {**os.environ, "CARROT_HOME": str(project / ".carrot-home"),
           "CARROT_PACKAGES": str(ROOT / "packages"), "CARROT_JOBS": "2"}
    env.pop("CARROT_TARGET_DIR", None)
    if cache:
        shutil.copytree(cache, project / "target/carrot/foreign/v1/crates-artifacts")
    (project / "src").mkdir()
    shutil.copyfile(FIXTURES / f"{alias}.ct", project / "src/main.ct")
    lock_path = project / "carrot.foreign.lock"
    manifest = f'[package]\nname="probe_{alias}"\nversion="0.1.0"\nedition="2027"\n[rust]\ntoolchain="1.100.0"\n'
    if not fresh:
        extra = "".join(f", {option}" for option in case.options)
        manifest += f'\n[foreign.crates]\n{alias} = {{ package = "{case.package}", version = "={case.version}"{extra} }}\n'
        shutil.copyfile(FIXTURES / f"{alias}.lock", lock_path)
    (project / "carrot.toml").write_text(manifest, encoding="utf-8")
    pinned = None if fresh else lock_path.read_bytes()
    if not fresh:
        command(carrot, project, env, "fetch", ".", "--locked", *(["--offline"] if cache else []))
        assert not list((project / "target/carrot").rglob("generated.ct")), "fetch executed Rust bindgen"
        assert lock_path.read_bytes() == pinned
    # Called explicitly by the test because these known crates have been selected
    # for native Rust execution. Editor-open and ordinary checks never grant trust.
    offline = ["--offline"] if cache or not fresh else []
    add_options = [arg for option in case.options for arg in ("--foreign-option", option)]
    command(carrot, project, env, "add", alias, "--foreign", "crates",
            "--package", case.package, "--version", "=" + case.version, *add_options, *offline)
    if fresh:
        pinned = lock_path.read_bytes()
    assert lock_path.read_bytes() == pinned, "add changed the selected graph"
    groups = json.loads(pinned)["groups"]
    for group in groups:
        [package] = [a for a in group["artifacts"] if a["package"] == f"{case.package}@{case.version}"]
        assert package["sha256"] == case.sha256, package
        if alias == "uuid":
            # Cargo's portable lock resolves weak optional forwards even though
            # this native UUID configuration never activates a Wasm binding.
            assert any(a["package"].startswith("wasm-bindgen@") for a in group["artifacts"]), group
            assert any(a["package"].startswith("js-sys@") for a in group["artifacts"]), group
    verify_callable(carrot, project, env, alias=alias, call=case.call, name=case.name,
                    types=case.types, docs=case.docs, upstream=case.upstream)
    for pattern in ("*carrot_shim.a", "*carrot_shim.lib"):
        assert not list((project / "target/carrot").rglob(pattern)), "add compiled a shim archive"
    command(carrot, project, env, "check", ".", "--locked", "--offline")
    print(f"PASS {case.package}@{case.version}: add, immediate typed editor and check", flush=True)
    assert command(carrot, project, env, "run", ".", "--release", "--locked", "--offline") == case.output
    assert lock_path.read_bytes() == pinned, "runtime rewrote the locked dependency graph"
    if alias == "uuid":
        assert not list((project / "target/carrot").rglob("libwasm_bindgen*.rlib"))
        assert not list((project / "target/carrot").rglob("libjs_sys*.rlib"))
    print(f"PASS {case.package}@{case.version}: native Rust parity ({case.output})", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, required=True)
    parser.add_argument("--case", action="append", choices=CASES, help="repeat to select specific packages")
    parser.add_argument("--offline-cache", type=Path, help="a prior project's official crates-artifacts directory")
    parser.add_argument("--fresh", action="store_true", help="resolve into a new manifest rather than replay the pinned graph")
    parser.add_argument("--work-dir", type=Path, help="retain one fresh subdirectory per selected crate")
    args = parser.parse_args()
    for alias in args.case or CASES:
        if args.work_dir:
            verify(args.carrot.resolve(), args.work_dir / alias, alias, args.offline_cache, args.fresh)
        else:
            with tempfile.TemporaryDirectory(prefix=f"carrot-crate-{alias}-") as path:
                verify(args.carrot.resolve(), Path(path), alias, args.offline_cache, args.fresh)


if __name__ == "__main__":
    main()
