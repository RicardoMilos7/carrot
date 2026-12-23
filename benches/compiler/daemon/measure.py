#!/usr/bin/env python3
"""Measure warm, alternating workspace checks against real Carrot compiler executables."""
import argparse
import contextlib
import csv
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


class Endpoint:
    def __init__(self, exe, mode, root, stack):
        self.exe = str(exe.resolve())
        self.mode = mode
        self.root = root
        self.env = dict(os.environ, CARROT_HOME=str(root / "home"), CARROT_INCREMENTAL="1", CARROT_JOBS="1")
        self.env.pop("CARROT_DAEMON", None)
        self.env.pop("CARROT_TARGET_DIR", None)
        self.pid = None
        self.ids = 0
        root.mkdir()
        (root / "home").mkdir()
        for name in ("a", "b"):
            (root / name).mkdir()
        if mode == "resident":
            self.pid = subprocess.Popen([self.exe, "daemon", "serve", "--stdio"], stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, text=True, env=self.env)
            stack.callback(self.close)
            self.hello = self.send({"method": "hello"})
            if self.hello.get("result", {}).get("ok") is not True:
                raise RuntimeError(f"hello failed: {self.hello}")

    def close(self):
        if self.pid:
            self.pid.stdin.close()
            try:
                self.pid.wait(timeout=30)
            except subprocess.TimeoutExpired:
                self.pid.kill()
                self.pid.wait()
            self.pid.stdout.close()

    def send(self, message):
        self.ids += 1
        self.pid.stdin.write(json.dumps({**message, "id": self.ids}) + "\n")
        self.pid.stdin.flush()
        result = json.loads(self.pid.stdout.readline())
        if result.get("id") != self.ids:
            raise RuntimeError(f"wrong response ID: {result}")
        return result

    def check(self, name, text, expect_ok=True):
        source = self.root / name / "main.ct"
        if not source.exists() or source.read_text() != text:
            source.write_text(text)
        start = time.perf_counter_ns()
        if self.pid:
            data = self.send({"method": "analyze", "protocol": self.hello["protocol"],
                              "compiler": self.hello["compiler"], "path": str(source)})
            elapsed = time.perf_counter_ns() - start
            if "result" not in data:
                raise RuntimeError(f"resident error: {data}")
            row = data["result"]
            ok = row["ok"]
            diag = row["diagnostics"]
        else:
            result = subprocess.run([self.exe, "check", str(source), "-j1"], env=self.env,
                                    capture_output=True, text=True)
            elapsed = time.perf_counter_ns() - start
            ok = result.returncode == 0
            diag = result.stderr
            row = {}
        if ok != expect_ok or (not expect_ok and "E0003" not in diag):
            raise RuntimeError(f"{self.mode}/{name}: expected ok={expect_ok}: {diag}")
        return (f"{elapsed / 1e6:.3f}", row.get("reused_workspace", ""),
                row.get("files_parsed", ""), row.get("body_checks", ""), row.get("bodies_reused", ""))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--baseline-mode", choices=["standalone", "resident"], default="standalone")
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--functions", type=int, default=128)
    args = parser.parse_args()
    if args.samples < 1 or args.functions < 2:
        parser.error("at least one measured sample and two functions are required")
    mids = [f"fn f{i}(x: i32): i32 {{ f{i-1}(x) + 1 }}" for i in range(1, args.functions)]
    mids.append(f"fn main() {{ println(\"{{f{args.functions - 1}(1)}}\") }}")

    def text(marker):
        return "\n".join([f"fn f0(x: i32): i32 {{ x + {marker} }}", *mids, ""])

    with tempfile.TemporaryDirectory(prefix="carrot-daemon-bench-") as tmp, contextlib.ExitStack() as stack:
        ends = [Endpoint(args.baseline, args.baseline_mode, Path(tmp)/"baseline", stack),
                Endpoint(args.candidate, "resident", Path(tmp)/"candidate", stack)]
        write = csv.writer(sys.stdout)
        write.writerow(["iteration", "sample", "compiler", "mode", "change", "root", "elapsed_ms",
                        "warm_graph", "files_parsed", "bodies_checked", "bodies_reused"])
        markers = {"a": 0, "b": 10}
        for n in range(args.samples + 2):
            # Each iteration checks A, B, changes one body in each, then checks A, B again.
            # Both endpoints receive identical independent files. Reverse before/after order by round.
            for change in ("unchanged", "one_body_edit"):
                if change == "one_body_edit":
                    markers = {key: value + 1 for key, value in markers.items()}
                for i in ((0, 1) if n % 2 == 0 else (1, 0)):
                    for name in ("a", "b"):
                        values = ends[i].check(name, text(markers[name]))
                        write.writerow([n, "warmup" if n < 2 else "measured", ("baseline", "candidate")[i],
                                        ends[i].mode, change, name, *values])
                sys.stdout.flush()
        # A speed result is useless if a returning root's on-disk edits are ignored.
        bad = text(1).replace("x + 1 }", 'x + "wrong" }', 1)
        for end in ends:
            end.check("a", bad, expect_ok=False)
            end.check("b", text(markers["b"]))
            end.check("a", text(1))


if __name__ == "__main__":
    main()
