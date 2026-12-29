"""Check actual PDF text extraction and visible glyphs with Poppler (no GUI)."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def run(*cmd, cwd):
    return subprocess.check_output(cmd, cwd=cwd)


def main():
    with tempfile.TemporaryDirectory() as tmp:
        app = Path(tmp)
        (app / "src").mkdir()
        (app / "src/main.ct").write_bytes(Path(__file__).with_name("glyphs.ct").read_bytes())
        package = json.dumps(str(ROOT / "packages/vector-pdf"))
        (app / "carrot.toml").write_text(
            '[package]\nname = "glyph_check"\nversion = "0.1.0"\n'
            f'[dependencies]\nvector_pdf = {{ path = {package} }}\n'
        )
        run(os.environ.get("CARROT_BIN", "carrot"), "run", "--", str(app / "out.pdf"), cwd=app)
        assert run("pdftotext", "-layout", "out.pdf", "-", cwd=app).decode().split() == list("ΑΒΕΟ")
        run("pdftoppm", "-gray", "-r", "72", "out.pdf", "glyph", cwd=app)
        pages = [p.read_bytes().split(b"\n", 3)[-1] for p in sorted(app.glob("glyph-*.pgm"))]
        assert len(pages) == 4 and len(set(pages)) == 4
        assert all(len(p) == 10000 and min(p) < 128 for p in pages)


if __name__ == "__main__":
    main()
