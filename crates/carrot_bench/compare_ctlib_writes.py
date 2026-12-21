#!/usr/bin/env python3
"""Compare the CTLIB cache write phase on existing checked library files (Linux)."""

import argparse
import filecmp
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile


HARNESS = r"""
#![allow(dead_code)]
mod old;
mod new;
use std::{fs, io::{BufWriter, Write}, path::Path, time::Instant};

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    let input = Path::new(&args[2]);
    let output = Path::new(&args[3]);
    match args[1].to_str().unwrap() {
        "old" => {
            let mut file = old::LibraryFile::open(input).unwrap();
            let checked = file.section(old::CHECKED).unwrap();
            let inputs = file.section(old::INPUTS).unwrap();
            let mut data = file.package().unwrap().to_data();
            let start = Instant::now();
            data.extra = vec![(old::INPUTS, inputs), (old::CHECKED, checked.to_vec())];
            let bytes = old::write(&data);
            fs::write(output, &bytes).unwrap();
            std::hint::black_box(checked);
            println!("{}", start.elapsed().as_secs_f64() * 1000.0);
        }
        "new" => {
            let mut file = new::LibraryFile::open(input).unwrap();
            let checked = file.section(new::CHECKED).unwrap();
            let inputs = file.section(new::INPUTS).unwrap();
            let mut data = file.package().unwrap().to_data();
            let start = Instant::now();
            data.extra = vec![(new::INPUTS, inputs)];
            let mut file = BufWriter::new(fs::File::create(output).unwrap());
            new::write_to(&data, &mut file, &[(new::CHECKED, &checked)]).unwrap();
            file.flush().unwrap();
            println!("{}", start.elapsed().as_secs_f64() * 1000.0);
        }
        _ => panic!("expected old or new"),
    }
}
"""


def run(executable, mode, source, output):
    with tempfile.TemporaryFile() as log:
        with subprocess.Popen([executable, mode, source, output], stdout=log) as process:
            _, status, usage = os.wait4(process.pid, 0)
            process.returncode = os.waitstatus_to_exitcode(status)
            if process.returncode:
                raise RuntimeError(f"{mode} on {source}: exit status {process.returncode}")
        log.seek(0)
        return float(log.read()), usage.ru_maxrss / 1024


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", required=True, help="Git revision with the original CTLIB format writer")
    parser.add_argument("--rounds", default=9, type=int, help="Measured pairs per input after one warm-up pair")
    parser.add_argument("--rustc", default="rustc")
    parser.add_argument("--temp-dir", type=Path, help="Filesystem where the trial cache files are written")
    parser.add_argument("libraries", nargs="+", type=Path, help="Existing CTLIB files with INPT and CHCK sections")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    if sys.platform != "linux":
        parser.error("this benchmark reports Linux wait4 peak RSS units")
    repo = Path(__file__).resolve().parents[2]
    source = "crates/carrot_ctlib/src/format.rs"
    with tempfile.TemporaryDirectory(prefix="carrot-ctlib-bench-", dir=args.temp_dir) as directory:
        work = Path(directory)
        old = subprocess.check_output(["git", "show", f"{args.baseline}:{source}"], cwd=repo)
        (work / "old.rs").write_bytes(old)
        (work / "new.rs").write_bytes((repo / source).read_bytes())
        harness = work / "main.rs"
        harness.write_text(HARNESS, encoding="utf-8")
        executable = work / "compare"
        subprocess.run([args.rustc, "--edition", "2024", "-O", harness, "-o", executable], check=True)

        for library in args.libraries:
            results = {"old": [], "new": []}
            outputs = {mode: work / f"{mode}.ctlib" for mode in results}
            for iteration in range(args.rounds + 1):
                for mode in (("old", "new") if iteration % 2 == 0 else ("new", "old")):
                    measured = run(executable, mode, library, outputs[mode])
                    if iteration:
                        results[mode].append(measured)
                if iteration == 0 and not filecmp.cmp(outputs["old"], outputs["new"], shallow=False):
                    raise RuntimeError(f"serialized bytes changed: {library}")
                for output in outputs.values():
                    output.unlink()
            report = {"fixture": str(library), "bytes": library.stat().st_size, "rounds": args.rounds}
            for mode, samples in results.items():
                report[mode] = {
                    "median_write_ms": statistics.median(sample[0] for sample in samples),
                    "median_peak_rss_mib": statistics.median(sample[1] for sample in samples),
                }
            print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
