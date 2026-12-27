#!/usr/bin/env python3
"""Prepare offline, digest-checked fixtures from an existing FastDir clone (Python 3.12+).
Never write to that checkout or fetch anything; the destination must not already exist.
"""
import argparse
from pathlib import Path
import re
import subprocess
import tarfile

PIN = "b7c71d77f3acc35480121b45b365b76c76e27bc3"


def extract(source, dest):
    with subprocess.Popen(["git", "-C", str(source), "archive", "--format=tar", PIN],
                          stdout=subprocess.PIPE) as proc:
        with tarfile.open(fileobj=proc.stdout, mode="r|") as archive:
            archive.extractall(dest, filter="data")
        if proc.wait():
            raise SystemExit(f"git archive failed. Does the checkout contain {PIN}?")


def section(source, start, end):
    return source[source.index(start):source.index(end, source.index(start))]


def float_shader(path):
    # This pinned revision already ships the f64 shader. Recreate the reported f32
    # experiment only inside our disposable source copy; layout/tree logic stays f64.
    text = path.read_text()
    norm = section(text, "fn normalize(", "\n}") + "\n}"
    norm = norm.replace("fn normalize(", "priv fn normalize_f32(").replace("f64", "f32")
    original = section(text, "priv fn shade_leaf_into(", "\n}") + "\n}"
    body = original.replace("let ia = AMBIENT", "let ia = AMBIENT as f32")
    body = body.replace("let contrast = BRIGHTNESS / PALETTE_BRIGHTNESS", "let contrast = (BRIGHTNESS / PALETTE_BRIGHTNESS) as f32")
    body = body.replace(" as f64", " as f32")
    body = re.sub(r"(let (?:s[0-3]|l[xyz]) = (?:leaf|light)\.\w+)\n", r"\1 as f32\n", body)
    body = re.sub(r"(let mut [rgb] = )leaf\.([rgb]) \* pixel", r"\1(leaf.\2 as f32) * pixel", body)
    body = body.replace("normalize(&mut r, &mut g, &mut b)", "normalize_f32(&mut r, &mut g, &mut b)")
    path.write_text(text.replace(original, norm + "\n\n" + body))


def package(out, name, dependency, checkout, code):
    dest = out / name
    (dest / "src").mkdir(parents=True)
    # A relative path remains usable if the generated fixture directory moves.
    target = f"../{checkout.name}/packages/{dependency}"
    (dest / "carrot.toml").write_text(
        f'[package]\nname = "actual_{name}"\nversion = "0.1.0"\nedition = "2027"\n'
        f'[dependencies]\n{dependency} = {{path = "{target}"}}\n'
    )
    (dest / "src/main.ct").write_text(code)



def shader_probe(with_render_cpu):
    body = (Path(__file__).parent / "fastdir-shade.ct.in").read_text()
    if not with_render_cpu:
        return body
    # Keep ordinary cross-platform app and shader sources unchanged. The additional
    # probe uses the official Linux bindings only in the opt-in benchmark package.
    clock = """use linux.threads.{CLOCK_PROCESS_CPUTIME_ID, clock_gettime, timespec}

priv fn process_nanos(): u64 {
    let mut stamp = timespec { tv_sec: 0, tv_nsec: 0 }
    let rc = unsafe { clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &mut stamp as CPtr<timespec>) }
    assert(rc == 0)
    stamp.tv_sec as u64 * 1000000000 + stamp.tv_nsec as u64
}
"""
    # If a template is refactored, do not silently time another scope or emit
    # ordinary wall times under CPU labels. Require each boundary exactly once.
    for anchor, added, before in (
        ("        let start = Instant.now()", "        let cpu_start = process_nanos()", False),
        ("        let elapsed = start.elapsed().as_nanos()",
         "        let cpu_elapsed = process_nanos() - cpu_start", True),
        ('        println("fastdir_shade {pass} {elapsed} {digest}")',
         '        println("fastdir_shade_process_cpu {pass} {cpu_elapsed} {digest}")', False),
    ):
        if body.count(anchor) != 1:
            raise ValueError(f"missing or ambiguous CPU probe boundary: {anchor}")
        body = body.replace(anchor, (added + "\n" + anchor) if before else (anchor + "\n" + added))
    return clock + body


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--linux-render-cpu", action="store_true", help="add process CPU nanoseconds over render() on all workers, native Linux only")
    args = parser.parse_args()
    if args.out.resolve().is_relative_to(args.checkout.resolve()):
        parser.error("choose a new destination outside the supplied checkout")
    args.out.mkdir(parents=True, exist_ok=False)
    original, small = args.out / "upstream", args.out / "upstream-f32"
    for dest in (original, small):
        dest.mkdir()
        extract(args.checkout, dest)
    float_shader(small / "packages/fastdir_treemap/src/treemap.ct")
    # Reuse the actual upstream fixture generators, not a reconstruction of its app or scanner.
    scanner = (original / "packages/fastdir_core/benches/scanner.ct").read_text()
    rng = section(scanner, "priv struct Rng", "/// Directory layout")
    fill = section(scanner, "priv fn fill(", "/// An in-memory tree of")
    package(args.out, "tree", "fastdir_core", original,
            "use std.time.Instant\nuse fastdir_core.model.{DirBuilder,Arena,Subtree}\n" + rng + fill + (Path(__file__).parent / "fastdir-tree.ct.in").read_text())
    bench = (original / "packages/fastdir_treemap/benches/treemap.ct").read_text()
    helpers = section(bench, "priv const SEED", "priv fn nested_dir(") + section(bench, "priv fn options()", 'bench "squarify 1000"')
    for name, chk in (("shade", small), ("shade64", original)):
        package(args.out, name, "fastdir_treemap", chk,
                "use std.time.Instant\nuse std.path\nuse fastdir_treemap.{Arena,DirBuilder,RenderOptions,Subtree,Tree,render}\n" + helpers + shader_probe(args.linux_render_cpu))


if __name__ == "__main__":
    main()
