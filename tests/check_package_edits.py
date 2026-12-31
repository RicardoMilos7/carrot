"Delay real local Git after Carrot takes its edit snapshot (#2345)."
import shutil
from check_package_profiles import CARROT, ENV, Path, os, package, run, subprocess, tempfile, time


def exercise(root):
    repo = root / "tide"
    package(repo, "tide", code="fn water(): i32 { 4 }\n")

    def git(*args):
        return subprocess.check_output(["git", "-c", "user.name=Test", "-c", "user.email=t@example.org",
                                        *args], cwd=repo, text=True).strip()

    git("init", "--quiet")
    git("add", ".")
    git("commit", "-qm", "tide")
    rev = git("rev-parse", "HEAD")
    url = repo.as_uri()
    game = root / "game"
    package(game, "game")
    package(root / "spare", "spare")
    manifest = game / "carrot.toml"
    pins = game / "carrot.lock"
    original = manifest.read_bytes()
    add = ["add", "tide", "--git", url, "--rev", rev]
    env = dict(ENV, GIT_ALLOW_PROTOCOL="file", CARROT_HOME=str(root / "home"))
    run(*add, env=env, cwd=game)
    assert rev in pins.read_text()
    run("remove", "tide", env=env, cwd=game)
    assert "tide" not in manifest.read_text()
    wrapper = root / "wrapper.rs"
    wrapper.write_text(r'''
use std::{env, fs, path::PathBuf, process::{Command, exit}, time::Duration};
fn main() {
    let dir = PathBuf::from(env::var_os("DELAY").unwrap());
    fs::write(dir.join("ready"), "").unwrap();
    for _ in 0..1500 {
        if dir.join("go").exists() {
            let status = Command::new(env::var_os("REAL_GIT").unwrap())
                .args(env::args_os().skip(1)).status().unwrap();
            exit(status.code().unwrap_or(1));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    exit(120);
}
''')
    subprocess.run(["rustc", wrapper, "-o", root / ("git.exe" if os.name == "nt" else "git")], check=True)
    for operation in ["add", "remove"]:
        for changed in [manifest, pins]:
            delay = root / (operation + changed.suffix)
            delay.mkdir()
            pins.unlink(missing_ok=True)
            manifest.write_bytes(original)
            args = add
            if operation == "remove":
                args = ["remove", "spare"]
                with manifest.open("a") as out:
                    out.write(f'[dependencies]\nspare = "../spare"\ntide = {{ git = "{url}", rev = "{rev}" }}\n')
            delayed = dict(env, DELAY=str(delay), REAL_GIT=shutil.which("git"),
                           PATH=str(root) + os.pathsep + env["PATH"], CARROT_HOME=str(delay / "home"))
            with subprocess.Popen([CARROT, *args], env=delayed, cwd=game,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
                try:
                    deadline = time.monotonic() + 30
                    while not (delay / "ready").exists() and proc.poll() is None and time.monotonic() < deadline:
                        time.sleep(.02)
                    with changed.open("ab") as out:
                        out.write(b"# a concurrent save\r\n")
                    snapshot = {p: p.read_bytes() if p.exists() else None for p in (manifest, pins)}
                finally:
                    (delay / "go").touch()
                stdout, stderr = proc.communicate(timeout=60)
                assert proc.returncode and b"changed during dependency resolution" in stderr, (stdout, stderr)
                for path, content in snapshot.items():
                    assert (path.read_bytes() if path.exists() else None) == content
                print(operation, changed.name, "conflict preserved")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        exercise(Path(work))
