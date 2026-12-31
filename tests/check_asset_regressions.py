"Verify isolated Basis failure and native/interpreter parity for game data."
from check_package_profiles import ENV, ROOT, Path, os, run, tempfile


def check(work):
    for fixture in ("m06_conventions/option_as_mut.ct", "m09_stdlib/default_collections.ct"):
        source = (ROOT / "tests" / fixture).read_text(encoding="utf-8")
        probe = work / Path(fixture).name
        probe.write_text(source + '\ntest "interpreted" { main() }\n', encoding="utf-8")
        run("test", probe, "--interpret")
        run("check", probe, "--target", "wasm32-browser")

    suffix = ".exe" if os.name == "nt" else ""
    run("build", ROOT / "packages/images/examples/ktx_worker.ct", "-o", work / ("worker" + suffix))
    worker = work / ("reject" + suffix)
    fixture = ROOT / "packages/images/src/fixtures/ktx2/uastc-raw.ktx2"
    data = bytearray(fixture.read_bytes())
    # Keep metadata intact and replace the block payload with invalid blocks.
    data[int.from_bytes(data[80:88], "little"):] = bytes(len(data) - int.from_bytes(data[80:88], "little"))
    (work / "invalid.ktx2").write_bytes(data)
    fake = work / "reject.ct"
    fake.write_text('''use std.io
fn main() {
    if env.args().len() == 2 { return }
    let mut input = io.stdin()
    let mut request = List<u8>.new()
    while input.read(&mut request, 4096).unwrap() > 0 {}
    panic("simulated provider termination")
}
''')
    run("build", fake, "-o", worker)
    probe = work / "importer.ct"
    probe.write_text('''use images
fn main() {
    assert(images.basis_available())
    let source: [u8] = embed("invalid.ktx2")
    assert(images.ktx2_info(source).is_ok())
    let mut accepted = 42
    match images.decode_ktx2(source) {
        Result.Ok(_) => accepted = 0,
        Result.Err(images.ImageError.InvalidData(_)) => {}
        _ => panic("expected structured decoder failure"),
    }
    assert_eq(accepted, 42)
}
''')
    run("run", probe, env=dict(ENV, CARROT_KTX_WORKER=str(worker)))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        check(Path(work))
