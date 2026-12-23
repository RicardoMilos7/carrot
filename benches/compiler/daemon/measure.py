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


def linux_high_water(pid):
    # The kernel records the resident process lifetime peak; do not pretend unsupported platforms measured it.
    if sys.platform.startswith("linux"):
        try:
            for line in Path(f"/proc/{pid}/status").read_text().splitlines():
                if line.startswith("VmHWM:"):
                    return int(line.split()[1])
        except OSError:
            pass
    return ""


def standalone(exe, source, env):
    args = [exe, "check", str(source), "-j1"]
    if hasattr(os, "wait4") and sys.platform in ("linux", "darwin"):
        # wait4 reports THIS command, not the maximum across both benchmark endpoints.
        with tempfile.TemporaryFile(mode="w+") as diagnostic:
            with subprocess.Popen(args, env=env, stdout=subprocess.DEVNULL, stderr=diagnostic) as p:
                _, status, usage = os.wait4(p.pid, 0)
                p.returncode = os.waitstatus_to_exitcode(status)
                diagnostic.seek(0)
                peak = int(usage.ru_maxrss / (1024 if sys.platform == "darwin" else 1))
                return p.returncode == 0, diagnostic.read(), peak
    result = subprocess.run(args, env=env, capture_output=True, text=True)
    return result.returncode == 0, result.stderr, ""


class Endpoint:
    def __init__(self, exe, mode, root, stack, retain):
        self.exe = str(exe.resolve())
        self.mode = mode
        self.retain = retain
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
                              "compiler": self.hello["compiler"], "path": str(source), "retain_bodies": self.retain})
            elapsed = time.perf_counter_ns() - start
            if "result" not in data:
                raise RuntimeError(f"resident error: {data}")
            row = data["result"]
            ok = row["ok"]
            diag = row["diagnostics"]
            peak = linux_high_water(self.pid.pid)
            if row.get("resident_bodies", 0) > self.retain:
                raise RuntimeError(f"workspace cache exceeded its budget: {row}")
        else:
            ok, diag, peak = standalone(self.exe, source, self.env)
            elapsed = time.perf_counter_ns() - start
            row = {}
        if ok != expect_ok or (not expect_ok and "E0003" not in diag):
            raise RuntimeError(f"{self.mode}/{name}: expected ok={expect_ok}: {diag}")
        return (f"{elapsed / 1e6:.3f}", row.get("reused_workspace", ""),
                row.get("files_parsed", ""), row.get("body_checks", ""), row.get("bodies_reused", ""),
                row.get("resident_workspaces", ""), row.get("resident_bodies", ""), peak)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--baseline-mode", choices=["standalone", "resident"], default="standalone")
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--functions", type=int, default=128)
    parser.add_argument("--retain-bodies", type=int, default=40000)
    args = parser.parse_args()
    if args.samples < 1 or args.functions < 2 or not (0 <= args.retain_bodies <= 40000):
        parser.error("need >=1 samples, >=2 functions, and a body cap in [0,40000]")
    mids = [f"fn f{i}(x: i32): i32 {{ f{i-1}(x) + 1 }}" for i in range(1, args.functions)]
    mids.append(f"fn main() {{ println(\"{{f{args.functions - 1}(1)}}\") }}")

    def text(marker):
        return "\n".join([f"fn f0(x: i32): i32 {{ x + {marker} }}", *mids, ""])

    with tempfile.TemporaryDirectory(prefix="carrot-daemon-bench-") as tmp, contextlib.ExitStack() as stack:
        ends = [Endpoint(args.baseline, args.baseline_mode, Path(tmp)/"baseline", stack, args.retain_bodies),
                Endpoint(args.candidate, "resident", Path(tmp)/"candidate", stack, args.retain_bodies)]
        write = csv.writer(sys.stdout)
        write.writerow(["iteration", "sample", "compiler", "mode", "change", "root", "elapsed_ms",
                        "warm_graph", "files_parsed", "bodies_checked", "bodies_reused", "resident_workspaces",
                        "resident_bodies", "process_peak_rss_kib"])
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
