#!/usr/bin/env python3
"""Regenerate the test-only native config binding from miniaudio 0.11.23."""
import argparse
import pathlib
import re
import subprocess
import tempfile

ROOTS = (
    "ma_device_config",
    "ma_decoder_config",
    "ma_encoder_config",
    "ma_data_converter_config",
    "ma_resampler_config",
    "ma_allocation_callbacks",
)
OPAQUE = {
    "ma_device",
    "ma_device_notification",
    "ma_device_id",
    "ma_resampling_backend_vtable",
    "ma_decoding_backend_vtable",
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default="carrot")
    parser.add_argument("header", type=pathlib.Path)
    parser.add_argument("bindgen_args", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    header = args.header.resolve()
    text = header.read_text()
    for part, number in (("MAJOR", 0), ("MINOR", 11), ("REVISION", 23)):
        if not re.search(rf"^#define +MA_VERSION_{part} +{number}\b", text, re.M):
            raise SystemExit("use the pinned upstream miniaudio 0.11.23 header")

    root = pathlib.Path(__file__).parent
    with tempfile.TemporaryDirectory() as work:
        generated = pathlib.Path(work) / "all.ct"
        subprocess.run(
            [args.carrot, "bindgen", str(header), "--out", str(generated), *args.bindgen_args],
            check=True,
        )
        full = generated.read_text()

    decls = {}
    pattern = r"^(?:type (?P<alias>\w+) =[^\n]+|(?:struct|union) (?P<record>\w+):[^\n]*?(?:\{\}|\{\n[\s\S]*?\n\}))"
    for m in re.finditer(pattern, full, re.M):
        decls[m["alias"] or m["record"]] = m.group()
    selected = set()

    def include(name):
        if name in selected:
            return
        selected.add(name)
        if name in OPAQUE:
            return
        if name not in decls:
            raise SystemExit(f"unresolved generated type: {name}")
        for dependency in re.findall(r"\bma_\w+\b", decls[name]):
            include(dependency)

    for name in ROOTS:
        include(name)

    generated_doc = "// Test fixture from miniaudio 0.11.23; regenerate with regenerate_layout.py.\n"
    outputs = [generated_doc, "// lint: allow-file(dead_code, non_pascal_case, non_snake_case)\n"]
    for name in sorted(selected & OPAQUE):
        outputs.append(f"struct {name}: C {{}}\n")
    for name, declaration in decls.items():
        if name in selected and name not in OPAQUE:
            outputs.append(declaration + "\n")
    config = root / "layout_probe/src/config_abi.ct"
    config.write_text("".join(outputs))

    def fields(name):
        return re.findall(r"^    (\w+): (.+)$", decls[name], re.M)

    def visit(type_name, prefix="", offset=None):
        for index, (field, child) in enumerate(fields(type_name)):
            member = prefix + field
            current = f"config_abi.{type_name}.fields[{index}].offset"
            if offset:
                current = offset + " + " + current
            yield member, current
            if child in decls and decls[child].startswith("struct ") and child not in OPAQUE:
                yield from visit(child, member + ".", current)

    c = [
        "/* Test fixture from miniaudio 0.11.23; regenerate with regenerate_layout.py. */",
        "#include <stddef.h>",
        "#include <stdio.h>",
        "#include <miniaudio.h>",
        "#if MA_VERSION_MAJOR != 0 || MA_VERSION_MINOR != 11 || MA_VERSION_REVISION != 23",
        '#error "miniaudio 0.11.23 is required"',
        "#endif",
        "int main(void) {",
    ]
    ct = [generated_doc, "priv use config_abi", "", "fn main() {"]
    for name in ROOTS:
        c.append(f'    printf("{name} %zu %zu\\n", sizeof({name}), _Alignof({name}));')
        ct.append(f'    println("{name} {{}} {{}}", config_abi.{name}.size(), config_abi.{name}.align())')
        for member, offset in visit(name):
            c.append(f'    printf("{name}.{member} %zu\\n", offsetof({name}, {member}));')
            ct.append(f'    println("{name}.{member} {{}}", {offset})')
    c.extend(["    return 0;", "}"])
    ct.append("}")
    (root / "config_layout.c").write_text("\n".join(c) + "\n")
    (root / "layout_probe/src/main.ct").write_text("\n".join(ct) + "\n")
    subprocess.run([args.carrot, "fmt", str(root / "layout_probe")], check=True)


if __name__ == "__main__":
    main()
