#!/usr/bin/env python3
"""Resolve pinned Maven dependencies and smoke the Carrot-backed Ktor HTTP server."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from check import REPO, command, smoke  # noqa: E402


def classpath(project):
    lock = json.loads((project / "carrot.foreign.lock").read_text())
    cache = project / "target/carrot/foreign/v1/artifacts/maven"
    groups = sorted(lock["groups"], key=lambda group: group["alias"])
    result = {}
    for group in groups:
        for artifact in group["artifacts"]:
            name = artifact["package"]
            if not name.endswith("@jar"):
                continue
            identity = name.removesuffix("@jar").rsplit(":", 1)[0]
            checksum = artifact["sha256"]
            jar = cache / f"{checksum}.jar"
            with jar.open("rb") as file:
                if hashlib.file_digest(file, "sha256").hexdigest() != checksum:
                    raise RuntimeError(f"Maven cache differs from lock: {name}")
            # Cio alias comes first; preserve its nearest-wins pins when the two
            # independent graphs share a module (such as the Kotlin standard library).
            result.setdefault(identity, jar)
    if not result:
        raise RuntimeError("no locked JVM JARs")
    return os.pathsep.join(map(str, result.values()))


def run(args, work):
    if work.is_relative_to(HERE.parent):
        raise RuntimeError("Place --work-dir outside the example source tree.")
    marker = work / ".carrot-social-ktor"
    if not marker.is_file():
        if any(work.iterdir()):
            raise RuntimeError("Use an empty work directory; this command owns its generated files.")
        marker.touch()
    carrot = args.carrot if os.path.basename(args.carrot) == args.carrot else os.path.abspath(args.carrot)
    kotlin_home = args.kotlin_home.resolve()
    exe = ".exe" if os.name == "nt" else ""
    kotlinc = kotlin_home / "bin" / ("kotlinc.bat" if os.name == "nt" else "kotlinc")
    java = args.java_home.resolve() / "bin" / f"java{exe}"
    os.environ["JAVA_HOME"] = os.environ["CARROT_JAVA_HOME"] = str(args.java_home.resolve())
    os.environ["CARROT_KOTLIN_HOME"] = str(kotlin_home)
    project = work / "ktor"
    shutil.copytree(HERE, project, dirs_exist_ok=True, ignore=shutil.ignore_patterns("__pycache__"))
    if args.repository:
        manifest = project / "carrot.toml"
        directory = json.dumps(args.repository.resolve().as_posix())
        content = manifest.read_text()
        manifest.write_text(content.replace('jdk = "21",', f'jdk = "21", repository = {directory},'))
    command([carrot, "fetch", ".", *(["--offline", "--locked"] if args.offline else [])], project,
            "Ktor Maven resolution and static bindings")
    class_path = classpath(project)

    app = work / "carrot"
    shutil.copytree(HERE.parent / "carrot", app, dirs_exist_ok=True)
    generated = app / "src/generated"
    if generated.is_symlink():
        raise RuntimeError("Refusing to overwrite a symlink instead of the generated directory.")
    if generated.is_dir():
        shutil.rmtree(generated)
    command([carrot, "interop", "--lang", "kotlin", "--module", "api", "--source", "src/api.ct",
             "--out", "src/generated"], app, "Carrot binding generation")
    runner = work / f"carrot-exports{exe}"
    command([carrot, "build", ".", "--offline", "--bin", "exports", "-o", runner], app, "Carrot export runner build")
    jar = project / "feed.jar"
    runner_source = REPO / "packages/kotlin/jvm/src/main/kotlin/carrot/kotlin/Runner.kt"
    command([kotlinc, "-jvm-target", "21", f"-Xplugin={kotlin_home / 'lib/kotlinx-serialization-compiler-plugin.jar'}",
             "-classpath", class_path, "-d", jar, project / "Feed.kt", runner_source,
             generated / "CarrotExports.kt"], project, "Kotlin/Ktor host build")
    smoke([java, "-classpath", os.pathsep.join((str(jar), class_path)), "FeedKt", runner], project, "Ktor CIO")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    parser.add_argument("--java-home", type=Path, default=os.environ.get("CARROT_JAVA_HOME", os.environ.get("JAVA_HOME")),
                        required=not (os.environ.get("CARROT_JAVA_HOME") or os.environ.get("JAVA_HOME")))
    parser.add_argument("--kotlin-home", type=Path, default=os.environ.get("KOTLIN_HOME"),
                        required=not os.environ.get("KOTLIN_HOME"))
    parser.add_argument("--work-dir", type=Path)
    parser.add_argument("--repository", type=Path, help="use a vetted local Maven mirror instead of Central")
    parser.add_argument("--offline", action="store_true", help="reuse a prepopulated work directory")
    args = parser.parse_args()
    if args.offline and not args.work_dir:
        parser.error("--offline requires a previously populated --work-dir")
    if args.work_dir:
        args.work_dir.mkdir(parents=True, exist_ok=True)
        run(args, args.work_dir.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="carrot-social-ktor-") as directory:
            run(args, Path(directory))


if __name__ == "__main__":
    main()
