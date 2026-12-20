"""Type-check mapped range ownership on the actual browser target."""

from check_wasm import ROOT, assert_marked_refusal, run, success


FIXTURES = ROOT / "tests" / "gpu_web" / "lifetimes"
TARGET = ("--target", "wasm32-browser")


def check_lifetimes(carrot, cwd, env):
    env = {**env, "CARROT_PACKAGES": str(ROOT / "packages")}
    control = FIXTURES / "view_ends_before_unmap.ct"
    success(run([carrot, "check", "--offline", *TARGET, control], cwd=cwd, env=env))
    for name in ("unmap_while_mapped.ct", "drop_while_mapped.ct"):
        assert_marked_refusal(carrot, FIXTURES / name, cwd, env, target=TARGET)
    print("PASS browser mapped-view lifetime checks (2 refusals, 1 valid control)", flush=True)
