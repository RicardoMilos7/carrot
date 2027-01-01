#!/usr/bin/env python3
"""Pinned .NET 8, offline NuGet graph, generated Carrot calls and editor regression gate."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import queue
import threading
import time
import subprocess
import tempfile
from zipfile import ZipFile
from xml.etree import ElementTree

from foreign.lsp_probe import verify_callable

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests/foreign/nuget"
SDK = "8.0.428"


def cold_lsp(carrot, project, env, *, missing=False, reload=False):
    """Keep the actual connection alive while static offline background preparation completes."""
    proc = subprocess.Popen([str(carrot), "lsp"], cwd=project, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    frames = queue.Queue()
    def reader():
        try:
            while True:
                header = proc.stdout.readline()
                if not header: break
                fields = {}
                while header.strip():
                    key, value = header.decode("ascii").split(":", 1)
                    fields[key.lower()] = value.strip()
                    header = proc.stdout.readline()
                frames.put(json.loads(proc.stdout.read(int(fields["content-length"]))))
        except Exception as error:
            frames.put(error)
    threading.Thread(target=reader, daemon=True).start()
    def send(method, params=None, request=None):
        frame = {"jsonrpc": "2.0", "method": method, "params": params}
        if request is not None: frame["id"] = request
        data = json.dumps(frame).encode()
        proc.stdin.write(f"Content-Length: {len(data)}\r\n\r\n".encode() + data)
        proc.stdin.flush()
    source = project / "src/main.ct"
    uri = source.as_uri()
    probe = 'use bound.{Api}\nuse csharp.Session\nfn demo(session: &mut Session): Result<i32> { Api.number(session) }\nfn twice(session: &mut Session): Result<i32> { Api.number(session) }\n'
    try:
        send("initialize", {"rootUri": project.as_uri(), "capabilities": {}}, 1)
        send("initialized", {})
        send("textDocument/didOpen", {"textDocument": {"uri": uri, "languageId": "carrot", "version": 1, "text": probe}})
        end = time.monotonic() + 180
        found = False
        while time.monotonic() < end:
            response = frames.get(timeout=max(1, end - time.monotonic()))
            if isinstance(response, Exception): raise response
            if response.get("method") != "textDocument/publishDiagnostics": continue
            params = response["params"]
            diagnostics = params["diagnostics"]
            if missing and params["uri"].endswith("carrot.toml") and any("Foreign background preparation" in d["message"] for d in diagnostics):
                found = True
                break
            if not missing and params["uri"] == uri and not diagnostics and list((project / "target/carrot/foreign/v1").glob("*/index.json")):
                found = True
                break
        assert found, "background NuGet preparation didn't publish expected diagnostics"
        if reload and not missing:
            index, = (project / "target/carrot/foreign/v1").glob("*/index.json")
            previous = index.read_bytes()
            lock = project / "carrot.foreign.lock"
            previous_lock = lock.read_bytes()
            manifest = project / "carrot.toml"
            manifest.write_text(manifest.read_text().replace(" }\n", ', classes = ["Demo.Api"] }\n'))
            send("workspace/didChangeWatchedFiles", {"changes": [{"uri": manifest.as_uri(), "type": 2}]})
            end = time.monotonic() + 180
            regenerated = False
            while time.monotonic() < end:
                response = frames.get(timeout=max(1, end - time.monotonic()))
                if isinstance(response, Exception): raise response
                if response.get("method") != "textDocument/publishDiagnostics": continue
                params = response["params"]
                if params["uri"] == uri and not params["diagnostics"] and index.read_bytes() != previous and lock.read_bytes() != previous_lock:
                    regenerated = True
                    break
            assert regenerated, "manifest edit did not regenerate and reload the editor binding"
            send("textDocument/hover", {"textDocument": {"uri": uri}, "position": {"line": 2, "character": 51}}, 8)
            while True:
                response = frames.get(timeout=60)
                if response.get("id") == 8:
                    assert "Return the transitive dependency value" in response["result"]["contents"]["value"], response
                    break
            send("textDocument/references", {"textDocument": {"uri": uri}, "position": {"line": 2, "character": 51}, "context": {"includeDeclaration": True}}, 10)
            while True:
                response = frames.get(timeout=60)
                if response.get("id") == 10:
                    references = response["result"]
                    assert {item["range"]["start"]["line"] for item in references if item["uri"] == uri} == {2, 3}, references
                    assert any("/binding-" in item["uri"] for item in references), references
                    break
        send("shutdown", request=9)
        send("exit")
        proc.stdin.close()
        assert proc.wait(timeout=15) == 0
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", required=True, type=Path)
    parser.add_argument("--dotnet", required=True, type=Path)
    args = parser.parse_args()
    carrot, dotnet = args.carrot.resolve(), args.dotnet.resolve()
    env = os.environ | {"CARROT_DOTNET": str(dotnet), "CARROT_PACKAGES": str(ROOT / "packages"),
                        "DOTNET_CLI_TELEMETRY_OPTOUT": "1", "DOTNET_NOLOGO": "1"}
    sdk = dotnet.parent / "sdk" / SDK
    csc = sdk / "Roslyn/bincore/csc.dll"
    assert csc.is_file(), f"missing required SDK {SDK}: {csc}"
    props = ElementTree.parse(sdk / "Microsoft.NETCoreSdk.BundledVersions.props")
    pack_version = next(e.attrib["TargetingPackVersion"] for e in props.iter() if e.tag.endswith("KnownFrameworkReference") and e.get("Include") == "Microsoft.NETCore.App" and e.get("TargetFramework") == "net8.0")
    pack = dotnet.parent / "packs/Microsoft.NETCore.App.Ref" / pack_version / "ref/net8.0"
    assert pack.is_dir(), f"missing pinned .NET 8 reference pack {pack_version}"
    with tempfile.TemporaryDirectory(prefix="carrot-nuget-") as temporary:
        base = Path(temporary).resolve()
        feed, project, compiled = [base / name for name in ("feed", "project", "compiled")]
        for path in (feed, project, compiled, project / "src"):
            path.mkdir()
        marker = base / "msbuild-ran"
        targets = f'<Project><Target Name="Forbidden" BeforeTargets="Build"><WriteLinesToFile File="{marker}" Lines="ran" /></Target></Project>'

        def run(*cmd, expect=None, overrides=None, timeout=600):
            result = subprocess.run([str(x) for x in cmd], cwd=project, env=env | (overrides or {}), text=True, capture_output=True, timeout=timeout)
            if expect is None:
                assert result.returncode == 0, (cmd, result.stdout, result.stderr)
            else:
                assert result.returncode != 0 and expect.lower() in (result.stdout + result.stderr).lower(), (cmd, result.stdout, result.stderr)
            return result.stdout + result.stderr

        def ct(*cmd, **kwargs):
            return run(carrot, *cmd, **kwargs)

        def make_package(name, extra=(), refs=(), dependencies=""):
            dll, xml = compiled / f"{name}.dll", compiled / f"{name}.xml"
            response = compiled / f"{name}.rsp"
            options = ['-nologo', '-noconfig', '-nostdlib+', '-target:library', '-nullable:enable', '-deterministic+',
                       f'-out:"{dll}"', f'-doc:"{xml}"', *[f'-reference:"{path}"' for path in sorted(pack.glob('*.dll'))],
                       *[f'-reference:"{path}"' for path in refs], f'"{FIXTURE / (name + ".cs")}"']
            response.write_text('\n'.join(options), encoding="utf-8")
            run(dotnet, csc, f"@{response}")
            package = feed / f"{name.lower()}.1.0.0.nupkg"
            with ZipFile(package, "w") as archive:
                archive.writestr(f"{name}.nuspec", f'<package><metadata><id>{name}</id><version>1.0.0</version>{dependencies}</metadata></package>')
                archive.write(dll, f"lib/net8.0/{name}.dll")
                archive.write(xml, f"lib/net8.0/{name}.xml")
                archive.writestr(f"build/{name}.targets", targets)
                for path, data in extra:
                    archive.writestr(path, data)
            package.with_name(package.name + ".sha512").write_bytes(base64.b64encode(hashlib.sha512(package.read_bytes()).digest()))
            return dll, package

        dep, dep_pkg = make_package("Dep")
        _, root_pkg = make_package("Root", refs=[dep], dependencies='<dependencies><group targetFramework="net8.0"><dependency id="Dep" version="[1.0.0]" /></group><group targetFramework="netstandard2.0"><dependency id="Missing" version="1.0.0" /></group></dependencies>')
        manifest = project / "carrot.toml"
        manifest.write_text('[package]\nname = "nuget_fixture"\nversion = "0.1.0"\n# preserve this comment\n')
        source = project / "src/main.ct"
        source.write_text('fn main() {}\n')
        option = f"feeds={json.dumps([str(feed)])}"
        print("Compiled local fixture archives with the pinned SDK")
        # Cold direct declaration: no add/fetch/build, unsaved import is loaded by the worker.
        for name, missing in (("cold-lsp", False), ("missing-sdk-lsp", True)):
            cold = base / name
            (cold / "src").mkdir(parents=True)
            (cold / "src/main.ct").write_text('fn main() {}\n')
            (cold / "carrot.toml").write_text('[package]\nname = "cold_nuget"\n[foreign.nuget]\nbound = { package = "Root", version = "[1.0.0]", ' + option + ' }\n')
            cold_lsp(carrot, cold, env | ({"CARROT_DOTNET": str(base / "absent-dotnet")} if missing else {}), missing=missing, reload=not missing)
            if not missing:
                verify_callable(carrot, cold, env, alias="bound", call="Api.number(", name="number", types=["Session", "Result<i32>"], docs="Return the transitive dependency value", upstream=("Api.number", "Root.xml"), source_text='use bound.{Api}\nuse csharp.Session\nfn demo(session: &mut Session): Result<i32> { Api.number(session) }\n')
        print("Cold LSP preparation, editor navigation and missing SDK passed")
        add = ("add", "bound", "--foreign", "nuget", "--package", "Root", "--version", "[1.0.0]", "--foreign-option", option, "--offline")
        before = manifest.read_bytes()
        ct(*add, "--foreign-option", 'sdk="8.0.999"', expect="requires SDK")
        assert manifest.read_bytes() == before
        ct("add", "bound", "--foreign", "nuget", "--package", "Root", "--version", "1.*", "--foreign-option", option, "--offline", expect="floating")
        assert manifest.read_bytes() == before
        ct(*add, "--foreign-option", 'framework="net9.0"', expect="framework")
        assert manifest.read_bytes() == before
        unsafe = feed / "unsafe.1.0.0.nupkg"
        with ZipFile(unsafe, "w") as archive:
            archive.writestr("unsafe.nuspec", "<package><metadata><id>unsafe</id><version>1.0.0</version></metadata></package>")
            archive.writestr("../escape", "should never be extracted")
            archive.write(dep, "lib/net8.0/Dep.dll")
        ct("add", "bad", "--foreign", "nuget", "--package", "unsafe", "--version", "[1.0.0]", "--foreign-option", option, "--offline", expect="unsafe NuGet archive")
        assert manifest.read_bytes() == before and not (base / "escape").exists()
        raw_hash = root_pkg.with_name(root_pkg.name + ".sha512")
        hash_value = raw_hash.read_bytes()
        raw_hash.write_bytes(base64.b64encode(b"\0" * 64))
        ct(*add, expect="hash mismatch")
        assert manifest.read_bytes() == before
        raw_hash.write_bytes(hash_value)
        ct(*add)
        assert b"# preserve this comment" in manifest.read_bytes()
        lock = project / "carrot.foreign.lock"
        lock_bytes = lock.read_bytes()
        [group] = json.loads(lock_bytes)["groups"]
        assert group["kind"] == "nuget"
        assert [(a["package"], a["version"], a["dependencies"]) for a in group["artifacts"]] == [("dep", "1.0.0", []), ("root", "1.0.0", ["dep"])]
        for a, pkg in zip(group["artifacts"], (dep_pkg, root_pkg)):
            data = pkg.read_bytes()
            assert a["sha256"] == hashlib.sha256(data).hexdigest()
            assert a["nuget"]["sha512"] == hashlib.sha512(data).hexdigest()
            assert a["nuget"]["reference_framework"] == a["nuget"]["runtime_framework"] == "net8.0"
        [binding] = list((project / "target/carrot/foreign/v1").glob("*/*/*/binding-*.ct"))
        generated = binding.read_bytes()
        assert b"struct Api" in generated and b"struct Pair" in generated and b"enum Color" in generated
        [notes] = list(binding.parent.glob("nuget-notes.txt"))
        assert all(x in notes.read_text() for x in ("Async", "AsyncValue", "Generic", "Ref", "build/analyzer/tool assets"))
        ct("fmt", "--check", binding)
        ct("fetch", "--locked", "--offline")
        assert lock.read_bytes() == lock_bytes and binding.read_bytes() == generated
        print("Static graph, exact pins, refusals, deterministic bindings and archive safety passed")
        source.write_bytes((FIXTURE / "main.ct").read_bytes())
        ct("check", "--offline")
        assert not marker.exists()
        source_text = 'use bound.{Api}\nuse csharp.Session\nfn demo(session: &mut Session): Result<i32> { Api.number(session) }\n'
        verify_callable(carrot, project, env, alias="bound", call="Api.number(", name="number", types=["Session", "Result<i32>"], docs="Return the transitive dependency value", upstream=("Api.number", "Root.xml"), source_text=source_text)
        assert "nuget generated Carrot calls OK" in ct("run", "--offline", "-j1")
        ct("run", "--offline", "-j1", "--release")
        ct("test", "--offline", "-j2")
        ct("lint", "--no-default-features", "--deny-warnings")
        inputs = project / "resolved-inputs.txt"
        ct("build", "--offline", "-j1", "--emit-deps", inputs)
        assert ".nupkg" in inputs.read_text() and "Adapter.dll" in inputs.read_text()
        host_sources = {p: p.read_bytes() for p in binding.parent.rglob("*.cs")}
        ct("build", "--locked", "--offline", "-j1")
        assert binding.read_bytes() == generated and all(p.read_bytes() == data for p, data in host_sources.items())
        print("Generated runtime calls, parallel sessions, deadlines, lint and emit-deps passed")
        assert not marker.exists()
        assert not list((project / "target/carrot/foreign").rglob("*.targets"))
        # A pinned archive can be reused after the mirror disappears. Corruption is never repaired silently.
        for path in feed.iterdir():
            path.rename(path.with_suffix(path.suffix + ".hidden"))
        ct("fetch", "--locked", "--offline")
        assert lock.read_bytes() == lock_bytes
        [archive] = list((binding.parent / "package-data/archives").glob(group["artifacts"][1]["sha256"] + ".nupkg"))
        archive.write_bytes(b"corrupt")
        ct("fetch", "--locked", "--offline", expect="hash mismatch")
        assert lock.read_bytes() == lock_bytes
        # Removal succeeds without reading the removed package's cache.
        ct("remove", "bound", "--foreign", "nuget", "--offline")
        assert "bound =" not in manifest.read_text()
        assert not marker.exists()
    print("NuGet registry, metadata, generated bridge, LSP and integrity gates passed")


if __name__ == "__main__":
    main()
