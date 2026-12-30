"""Regenerate the private GPU bindings and dispatch table from Carrot's C bindings.

Run at the repo root; pass --check to verify the checked-in modules.
The unfiltered bindings can also be inspected with --raw <output.ct>.
"""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[3]
NATIVE = Path("packages/gpu/native")
SRC = Path("packages/gpu/src")
EXTENSIONS = ("GetVersion", "InstanceEnumerateAdapters", "InstanceGetLastError", "DevicePoll",
              "QueueGetTimestampPeriod", "SetLogCallback", "SetLogLevel",
              "DeviceCreateBlas", "DeviceCreateTlas", "TlasSetInstance",
              "TlasSetInstanceEx",
              "TlasClearInstance", "CommandEncoderBuildAccelerationStructures",
              "BlasAddRef", "BlasRelease", "TlasAddRef", "TlasRelease",
              "BlasPrepareCompaction", "BlasIsReadyForCompaction",
              "QueueCompactBlas",
              "DeviceCreateRayTracingPipeline",
              "RayTracingPipelineGetBindGroupLayout",
              "RayTracingPipelineSetLabel",
              "RayTracingPipelineAddRef", "RayTracingPipelineRelease",
              "CommandEncoderBeginRayTracingPass",
              "RayTracingPassEncoderSetPipeline",
              "RayTracingPassEncoderSetBindGroup",
              "RayTracingPassEncoderTraceRays",
              "RayTracingPassEncoderTraceRaysIndirect",
              "RayTracingPassEncoderSetImmediates",
              "RayTracingPassEncoderInsertDebugMarker",
              "RayTracingPassEncoderPushDebugGroup",
              "RayTracingPassEncoderPopDebugGroup",
              "RayTracingPassEncoderEnd",
              "RayTracingPassEncoderSetLabel",
              "RayTracingPassEncoderAddRef", "RayTracingPassEncoderRelease")
EXTENSION_TYPES = {
    "GetVersion": "c fn(): u32",
    "InstanceEnumerateAdapters": "c fn(wb.WGPUInstance, CPtr<wb.WGPUInstanceEnumerateAdapterOptions>, CPtr<wb.WGPUAdapter>): usize",
    "InstanceGetLastError": "c fn(): CPtr<u8>",
    "DevicePoll": "c fn(wb.WGPUDevice, wb.WGPUBool, CPtr<wb.WGPUSubmissionIndex>): wb.WGPUBool",
    "QueueGetTimestampPeriod": "c fn(wb.WGPUQueue): f32",
    "SetLogCallback": "c fn(wb.WGPULogCallback, CPtr<CVoid>): ()",
    "SetLogLevel": "c fn(wb.WGPULogLevel): ()",
    "DeviceCreateBlas": "c fn(wb.WGPUDevice, CPtr<wb.WGPUBlasDescriptor>, CPtr<wb.WGPUBlasTriangleGeometrySize>, u32, CPtr<wb.WGPUBlasAABBGeometrySize>, u32): wb.WGPUBlas",
    "DeviceCreateTlas": "c fn(wb.WGPUDevice, CPtr<wb.WGPUTlasDescriptor>): wb.WGPUTlas",
    "TlasSetInstance": "c fn(wb.WGPUTlas, u32, wb.WGPUBlas, CPtr<f32>, u32, u32): wb.WGPUStatus",
    "TlasSetInstanceEx": "c fn(wb.WGPUTlas, u32, wb.WGPUBlas, CPtr<f32>, u32, u32, u32, wb.WGPUAccelerationStructureInstanceFlags): wb.WGPUStatus",
    "TlasClearInstance": "c fn(wb.WGPUTlas, u32): ()",
    "CommandEncoderBuildAccelerationStructures": "c fn(wb.WGPUCommandEncoder, CPtr<wb.WGPUBlasBuildEntry>, usize, CPtr<wb.WGPUTlas>, usize): ()",
    "BlasAddRef": "c fn(wb.WGPUBlas): ()",
    "BlasRelease": "c fn(wb.WGPUBlas): ()",
    "TlasAddRef": "c fn(wb.WGPUTlas): ()",
    "TlasRelease": "c fn(wb.WGPUTlas): ()",
    "BlasPrepareCompaction": "c fn(wb.WGPUBlas, wb.WGPUBlasCompactionCallbackInfo): wb.WGPUFuture",
    "BlasIsReadyForCompaction": "c fn(wb.WGPUBlas): wb.WGPUBool",
    "QueueCompactBlas": "c fn(wb.WGPUQueue, wb.WGPUBlas): wb.WGPUBlas",
    "DeviceCreateRayTracingPipeline": "c fn(wb.WGPUDevice, CPtr<wb.WGPURayTracingPipelineDescriptor>): wb.WGPURayTracingPipeline",
    "RayTracingPipelineGetBindGroupLayout": "c fn(wb.WGPURayTracingPipeline, u32): wb.WGPUBindGroupLayout",
    "RayTracingPipelineSetLabel": "c fn(wb.WGPURayTracingPipeline, wb.WGPUStringView): ()",
    "RayTracingPipelineAddRef": "c fn(wb.WGPURayTracingPipeline): ()",
    "RayTracingPipelineRelease": "c fn(wb.WGPURayTracingPipeline): ()",
    "CommandEncoderBeginRayTracingPass": "c fn(wb.WGPUCommandEncoder, CPtr<wb.WGPURayTracingPassDescriptor>): wb.WGPURayTracingPassEncoder",
    "RayTracingPassEncoderSetPipeline": "c fn(wb.WGPURayTracingPassEncoder, wb.WGPURayTracingPipeline): ()",
    "RayTracingPassEncoderSetBindGroup": "c fn(wb.WGPURayTracingPassEncoder, u32, wb.WGPUBindGroup, usize, CPtr<u32>): ()",
    "RayTracingPassEncoderTraceRays": "c fn(wb.WGPURayTracingPassEncoder, u32, u32, u32): ()",
    "RayTracingPassEncoderTraceRaysIndirect": "c fn(wb.WGPURayTracingPassEncoder, wb.WGPUBuffer, u64): ()",
    "RayTracingPassEncoderSetImmediates": "c fn(wb.WGPURayTracingPassEncoder, u32, CPtr<u8>, usize): ()",
    "RayTracingPassEncoderInsertDebugMarker": "c fn(wb.WGPURayTracingPassEncoder, wb.WGPUStringView): ()",
    "RayTracingPassEncoderPushDebugGroup": "c fn(wb.WGPURayTracingPassEncoder, wb.WGPUStringView): ()",
    "RayTracingPassEncoderPopDebugGroup": "c fn(wb.WGPURayTracingPassEncoder): ()",
    "RayTracingPassEncoderEnd": "c fn(wb.WGPURayTracingPassEncoder): ()",
    "RayTracingPassEncoderSetLabel": "c fn(wb.WGPURayTracingPassEncoder, wb.WGPUStringView): ()",
    "RayTracingPassEncoderAddRef": "c fn(wb.WGPURayTracingPassEncoder): ()",
    "RayTracingPassEncoderRelease": "c fn(wb.WGPURayTracingPassEncoder): ()",
}


def bindgen(carrot, header, *args):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "bindings.ct"
        command = [carrot, "bindgen", str(NATIVE / header), *args, "--out", str(path)]
        result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
        if result.returncode:
            raise SystemExit(result.stderr)
        return path.read_text(encoding="utf-8")


def format_ct(carrot, text):
    result = subprocess.run([carrot, "fmt", "--stdin"], input=text, cwd=ROOT,
                            capture_output=True, text=True, encoding="utf-8")
    if result.returncode:
        raise SystemExit(result.stderr)
    return result.stdout


def procs_module(carrot, raw):
    names = re.findall(r'^type WGPUProc(\w+) = c fn\(', raw, re.MULTILINE)
    if not names or any(f"fn wgpu{n}(" not in raw for n in names + list(EXTENSIONS)):
        raise SystemExit("missing required webgpu.h or wgpu.h declarations")
    all_names = names + list(EXTENSIONS)
    lines = [
        "// Generated by packages/gpu/tools/bindgen.py from wgpu.h and webgpu.h. Do not edit.",
        "// lint: allow-file(dead_code, non_pascal_case, non_snake_case, non_screaming_case)",
        "priv use wgpu_bindings as wb",
        "priv use std.cstring.CString",
        "priv use std.target.{Os, os}",
        "",
        "c {",
        "    priv fn GetProcAddress(handle: CPtr<CVoid>, name: CPtr<CChar>): CPtr<CVoid>",
        "    priv fn dlsym(handle: CPtr<CVoid>, name: CPtr<CChar>): CPtr<CVoid>",
        "}",
        "",
    ]
    for name in EXTENSIONS:
        lines.append(f"type WGPUProc{name} = {EXTENSION_TYPES[name]}")
    if EXTENSIONS:
        lines.append("")
    lines += [
        "priv struct WgpuProcs: C {",
    ]
    for name in all_names:
        field_type = f"wb.WGPUProc{name}" if name in names else f"WGPUProc{name}"
        lines.append(f"    {name}: {field_type},")
    lines += [
        "}",
        "",
        "priv unsafe fn lookup_proc(lib: CPtr<CVoid>, name: str): CPtr<CVoid> {",
        "    let c_name = CString.from(name)",
        "    if os == Os.Windows {",
        "        GetProcAddress(lib, c_name.as_ptr())",
        "    } else {",
        "        dlsym(lib, c_name.as_ptr())",
        "    }",
        "}",
        "",
        "priv fn wgpu_procs_load(procs: CPtr<WgpuProcs>, lib: CPtr<CVoid>): Option<String> {",
        "    unsafe {",
        "        let p = procs",
    ]
    for name in all_names:
        lines += [
            f"        let s{name} = lookup_proc(lib, \"wgpu{name}\")",
            f"        if s{name}.is_null() {{",
            f"            return Option.Some(String.from(\"missing wgpu{name}\"))",
            "        }",
            f"        (*p).{name} = s{name} as {f'wb.WGPUProc{name}' if name in names else f'WGPUProc{name}'}",
        ]
    lines += [
        "        Option.None",
        "    }",
        "}",
        "",
    ]
    return format_ct(carrot, "\n".join(lines))


def emit(path, content, check):
    if check:
        if path.read_text(encoding="utf-8") != content:
            raise SystemExit(f"{path} differs from regenerated bindings")
    else:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8", newline="\n")


def native_layout_checks(raw):
    # libclang describes wgpu-native's native C layout, not the browser host's
    # 32-bit target. Keep the assertions intact wherever wgpu-native can run.
    header, separator, body = raw.partition("\n\n")
    guarded, count = re.subn(r"^(priv const \w+_(?:SIZE|ALIGN)_CHECK: \(\) = if )",
                            r"\g<1>WASM_TARGET || ", body, flags=re.MULTILINE)
    if not separator or not count:
        raise SystemExit("missing native ABI layout assertions in generated wgpu bindings")
    return (header + separator + "priv use std.target.{Arch, arch}\n\n"
            "// wgpu-native's C layout is only used on native targets.\n"
            "priv const WASM_TARGET: bool = arch == Arch.Wasm32\n\n" + guarded)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default="carrot")
    parser.add_argument("--raw", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    # The standard limit macros come from each host's C library. Fix their literal spelling so the generated
    # module is the same on every host, whatever wrappers the system headers use (for example UCRT's `ui64`
    # suffixes or glibc's `__UINT64_C` function-like macro).
    raw = bindgen(
        args.carrot,
        "wgpu.h",
        "--include-header",
        "webgpu.h",
        "--clang-arg",
        "-DUINT32_MAX=4294967295U",
        "--clang-arg",
        "-DUINT64_MAX=18446744073709551615ULL",
        "--clang-arg",
        "-DSIZE_MAX=18446744073709551615ULL",
    )
    if args.raw:
        emit(args.raw, raw, False)
    # `carrot bindgen` emits `: C, Copy` structs, while a C union of records
    # requires its field records to also implement `Clone`. Add the derived
    # `Clone` to every generated Copy record before formatting the module.
    module = re.sub(r'^(struct [A-Za-z0-9_]+: C), Copy( \{)$', r'\1, Copy, Clone\2',
                    raw, flags=re.MULTILINE)
    emit(ROOT / SRC / "wgpu_bindings.ct", format_ct(args.carrot, native_layout_checks(module)), args.check)
    emit(ROOT / SRC / "wgpu_procs.ct", procs_module(args.carrot, raw), args.check)


if __name__ == "__main__":
    main()
