#!/usr/bin/env python3
"""Generate the opt-in raw miniaudio 0.11.23 module for the caller's native ABI."""

import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import tempfile

HEADER_SHA256 = "7e4f3f13c8fe66df2080ac3dd12a89193e3c2463cb7f067c798abd7331cd8ee6"
HEADER_LIMIT = 8 * 1024 * 1024
NODE_KINDS = ("splitter", "biquad", "lpf", "hpf", "bpf", "notch", "peak", "loshelf", "hishelf", "delay")
FAMILIES = (
    "ma_context_", "ma_device_", "ma_decoder_", "ma_encoder_",
    "ma_data_converter_", "ma_node_", *(f"ma_{name}_node_" for name in NODE_KINDS),
)
# Hide implementation-defined backing storage. Consumers supply pointers
# backed by real C objects using the same build configuration.
OPAQUE = {
    "ma_context", "ma_device", "ma_device_notification",
    "ma_decoder", "ma_encoder", "ma_data_converter", "ma_node_graph",
    "ma_resampling_backend_vtable", "ma_decoding_backend_vtable", "ma_log",
    *(f"ma_{name}_node" for name in NODE_KINDS),
}
# Required families are tested through their public ABI, not just parsed.
REQUIRED = {
    "ma_context_init", "ma_device_init", "ma_device_start", "ma_context_uninit",
    "ma_device_uninit", "ma_decoder_init_memory", "ma_decoder_read_pcm_frames",
    "ma_decoder_uninit", "ma_encoder_init", "ma_encoder_write_pcm_frames",
    "ma_encoder_uninit", "ma_data_converter_init", "ma_data_converter_uninit",
    "ma_data_converter_process_pcm_frames", "ma_node_graph_init",
    "ma_node_graph_get_endpoint", "ma_node_attach_output_bus",
    "ma_node_graph_read_pcm_frames", "ma_node_graph_uninit",
    *(f"ma_{kind}_node_{verb}" for kind in NODE_KINDS for verb in ("config_init", "init", "uninit")),
}
TYPES = re.compile(
    r"^(?:type (?P<alias>\w+) =[^\n]+|"
    r"(?:struct|union) (?P<record>\w+):[^\n]*?(?:\{\s*\}|\{\n[\s\S]*?\n\}))",
    re.M,
)
CHECK = re.compile(r"^priv const (\w+)_(?:SIZE|ALIGN)_CHECK:.*$", re.M)
IDENT = re.compile(r"\b\w+\b")


def declarations(full: str) -> str:
    types = {m["alias"] or m["record"]: m.group() for m in TYPES.finditer(full)}
    names = set()
    functions = []
    for m in re.finditer(r"^    fn (ma_\w+)\(.*$", full, re.M):
        name = m[1]
        if (
            name in {"ma_version", "ma_version_string", "ma_result_description"}
            or name.startswith(FAMILIES)
        ) and not name.startswith("ma_device_job_thread_"):
            names.add(name)
            functions.append(m.group())
    if missing := REQUIRED - names:
        raise ValueError(f"missing reviewed upstream declarations: {', '.join(sorted(missing))}")

    selected = set()

    def include(text):
        for name in IDENT.findall(text):
            if name in types and name not in selected:
                selected.add(name)
                if name not in OPAQUE:
                    include(types[name])

    for function in functions:
        include(function)
    # Check every concrete record's original bindgen layout assertions.
    concrete = {name.upper() for name in selected - OPAQUE if types[name].startswith(("struct ", "union "))}
    checks = [m.group() for m in CHECK.finditer(full) if m[1] in concrete]
    constants = [
        m.group()
        for m in re.finditer(r"^const (\w+):.*$", full, re.M)
        if m[1].startswith(("ma_backend_", "ma_format_", "ma_device_type_", "ma_encoding_format_", "MA_VERSION_"))
        or m[1] in {"MA_SUCCESS", "MA_AT_END", "MA_INVALID_ARGS"}
    ]
    outputs = [
        "// Generated raw miniaudio 0.11.23 declarations for this native toolchain.",
        "// lint: allow-file(dead_code, non_pascal_case, non_snake_case, non_screaming_case)",
        "// Unsafe FFI only. Backing storage and all lifetimes belong to the caller.",
        *constants,
        *(
            f"struct {name}: C {{}}" if name in OPAQUE else declaration
            for name, declaration in types.items()
            if name in selected
        ),
        *checks,
        "c {",
        *functions,
        "}",
    ]
    return "\n".join(outputs) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default="carrot")
    parser.add_argument("header", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("clang_args", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.out.suffix != ".ct":
        parser.error("output must be a .ct file")
    if args.out.exists() or args.out.is_symlink():
        parser.error("output already exists; choose a fresh module path")

    with args.header.open("rb") as stream:
        source = stream.read(HEADER_LIMIT + 1)
    if len(source) > HEADER_LIMIT or hashlib.sha256(source).hexdigest() != HEADER_SHA256:
        parser.error("expected the exact miniaudio 0.11.23 upstream header")

    # Bindgen currently cannot lower a typedef of void. For its parse
    # only, give the reviewed pointer-only handle aliases an opaque tag.
    # This never changes the header compiled by the C compiler.
    for name in (b"ma_node", b"ma_data_source", b"ma_resampling_backend", b"ma_vfs"):
        alias = rb"^typedef[ \t]+void[ \t]+" + name + b";"
        replacement = b"typedef struct " + name + b" " + name + b";"
        source, count = re.subn(alias, replacement, source, flags=re.M)
        if count != 1:
            parser.error(f"unexpected pointer alias: {name.decode()}")
    clang_args = args.clang_args
    if clang_args and clang_args[0] == "--":
        clang_args = clang_args[1:]

    with tempfile.TemporaryDirectory(prefix="miniaudio-bindgen-") as work:
        work = Path(work)
        header = work / "miniaudio.h"
        header.write_bytes(source)
        full = work / "full.ct"
        subprocess.run(
            [args.carrot, "bindgen", str(header), "--out", str(full), *clang_args],
            check=True,
        )
        output = work / "upstream.ct"
        output.write_text(declarations(full.read_text(encoding="utf-8")), encoding="utf-8")
        subprocess.run([args.carrot, "fmt", str(output)], check=True)
        with args.out.open("xb") as target:
            target.write(output.read_bytes())


if __name__ == "__main__":
    main()
