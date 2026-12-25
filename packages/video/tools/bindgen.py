"""Regenerate the `video` package's FFmpeg bindings from the C headers of both supported major versions.

  python3 packages/video/tools/bindgen.py --ffmpeg8 DIR --ffmpeg9 DIR --carrot PATH --clang PATH [--check]

DIR is an FFmpeg installation with `include/` (packages/video/tools/ffmpeg.py fetches one). Writes `src/raw.ct`, the
whole C API with the layouts of the newer version, and fails if the versions disagree on a field that the safe API
uses. `--check` compares instead of writing.
"""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[3]
PACKAGE = ROOT / "packages/video"
HEADER = PACKAGE / "native/ffmpeg.h"
LIBRARIES = ["avutil", "swresample", "swscale", "avcodec", "avformat", "avfilter", "avdevice"]

# The fields that the safe API reads and writes.
FIELDS = {
    "AVFrame": "data linesize extended_data width height nb_samples format pict_type sample_aspect_ratio pts pkt_dts "
    "time_base repeat_pict sample_rate flags color_range color_primaries color_trc colorspace chroma_location "
    "best_effort_timestamp metadata hw_frames_ctx ch_layout duration nb_side_data side_data crop_top crop_bottom "
    "crop_left crop_right",
    "AVPacket": "pts dts data size stream_index flags side_data side_data_elems duration pos time_base",
    "AVCodecParameters": "codec_type codec_id codec_tag extradata extradata_size format bit_rate bits_per_raw_sample "
    "profile level width height sample_aspect_ratio framerate field_order color_range color_primaries color_trc "
    "color_space chroma_location ch_layout sample_rate frame_size coded_side_data nb_coded_side_data",
    "AVStream": "index id codecpar time_base start_time duration nb_frames disposition discard sample_aspect_ratio "
    "metadata avg_frame_rate r_frame_rate attached_pic",
    "AVFormatContext": "iformat oformat pb nb_streams streams nb_chapters chapters nb_programs programs url start_time "
    "duration bit_rate flags probesize max_analyze_duration metadata interrupt_callback",
    "AVChapter": "id time_base start end metadata",
    "AVProgram": "id stream_index nb_stream_indexes metadata",
    "AVCodecContext": "codec_type codec codec_id priv_data opaque bit_rate flags flags2 extradata extradata_size "
    "time_base pkt_timebase framerate delay width height sample_aspect_ratio pix_fmt sw_pix_fmt color_primaries "
    "color_trc colorspace color_range chroma_sample_location gop_size max_b_frames get_format thread_count thread_type "
    "sample_rate sample_fmt ch_layout frame_size hw_frames_ctx hw_device_ctx global_quality subtitle_header "
    "subtitle_header_size strict_std_compliance profile level",
    "AVCodec": "name long_name type id capabilities",
    "AVCodecDescriptor": "id type name long_name props",
    "AVInputFormat": "name long_name flags extensions mime_type",
    "AVOutputFormat": "name long_name mime_type extensions audio_codec video_codec subtitle_codec flags",
    "AVFilter": "name description flags",
    "AVFilterInOut": "name filter_ctx pad_idx next",
    "AVBSFContext": "filter priv_data par_in par_out time_base_in time_base_out",
    "AVBitStreamFilter": "name",
    "AVIOContext": "buffer error seekable",
    "AVSubtitle": "format start_display_time end_display_time num_rects rects pts",
    "AVSubtitleRect": "x y w h nb_colors data linesize flags type text ass",
    "AVHWFramesContext": "format sw_format width height initial_pool_size",
    "AVCodecHWConfig": "pix_fmt methods device_type",
    "AVPixFmtDescriptor": "name nb_components log2_chroma_w log2_chroma_h flags",
    "AVDeviceInfo": "device_name device_description media_types nb_media_types",
    "AVDeviceInfoList": "devices nb_devices default_device",
    "AVDictionaryEntry": "key value",
    "AVChannelLayout": "order nb_channels u",
    "AVBufferRef": "data size",
    "AVBufferSrcParameters": "format time_base width height sample_aspect_ratio frame_rate hw_frames_ctx sample_rate "
    "ch_layout color_space color_range",
    "AVOption": "name help type min max flags unit",
    "AVFrameSideData": "type data size",
    "AVPacketSideData": "data size type",
}
# Structures the safe API allocates itself.
SIZES = ["AVSubtitle", "AVChannelLayout"]


def run(command, **options):
    result = subprocess.run([str(c) for c in command], cwd=ROOT, capture_output=True, text=True, encoding="utf-8",
                            **options)
    if result.returncode:
        raise SystemExit(result.stderr)
    return result.stdout


def bindings(args, include):
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "raw.ct"
        command = [args.carrot, "bindgen", HEADER, "--out", out, "-I", include, "--wrappers", Path(tmp) / "wrap.c"]
        for library in LIBRARIES:
            command += ["--include-header", f"lib{library}/"]
        run(command)
        return out.read_text(encoding="utf-8")


def functions(raw):
    """name -> (parameters, result), without the inline ones, which no library exports."""
    found = {}
    for m in re.finditer(r"^    fn (\w+)\((.*)\)(?:: (.*))?$", raw, re.MULTILINE):
        if not m[1].endswith("__extern"):
            found[m[1]] = (m[2], m[3] or "()")
    return found


def split_parameters(text):
    parts, depth, start = [], 0, 0
    for i, c in enumerate(text):
        depth += c in "(<["
        depth -= c in ")>]"
        if c == "," and depth == 0:
            parts.append(text[start:i].strip())
            start = i + 1
    if text[start:].strip():
        parts.append(text[start:].strip())
    return parts


def exports(directory):
    """Which library declares each function, by the header that has it."""
    where = {}
    for library in LIBRARIES:
        for header in (directory / f"include/lib{library}").glob("*.h"):
            # Comments mention the functions of other libraries.
            code = re.sub(r"/\*.*?\*/|//[^\n]*", "", header.read_text(encoding="utf-8"), flags=re.S)
            for name in re.findall(r"\b(\w+)\s*\(", code):
                where.setdefault(name, library)
    return where


def hidden_constants(include):
    """Constants whose C macros are casts or function-like, which bindgen leaves out."""
    out = ["const AV_NOPTS_VALUE: i64 = i64.MIN"]
    errors = (include / "libavutil/error.h").read_text(encoding="utf-8")
    for name, a, b, c, d in re.findall(r"#define (AVERROR_\w+)\s+FFERRTAG\(\s*('.'|\w+),\s*('.'|\w+),\s*('.'|\w+),\s*('.'|\w+)\)",
                                       errors):
        code = [int(t, 16) if t.startswith("0x") else ord(t[1]) for t in (a, b, c, d)]
        out.append(f"const {name}: i32 = {-(code[0] | code[1] << 8 | code[2] << 16 | code[3] << 24)}")
    return out


def raw_module(args, old, new):
    raw = bindings(args, new / "include")
    older = bindings(args, old / "include")
    ours, theirs = functions(raw), functions(older)
    for name in ours.keys() & theirs.keys():
        types = [[re.sub(r"^\w+: ", "", p) for p in split_parameters(f[0])] for f in (ours[name], theirs[name])]
        if types[0] != types[1] and name != "av_parser_init":  # An int became the enum it always held.
            raise SystemExit(f"{name} differs between the versions: {ours[name]} {theirs[name]}")
    body = "\n".join(line for line in raw[:raw.index("\nc {")].splitlines() if not line.startswith("//"))
    # A union clones its members, so the structures that are copied must also be `Clone`.
    body = body.replace(": C, Copy {", ": C, Copy, Clone {")
    # `tm` is the C library's, and only Windows has it without the last two fields. FFmpeg does not write them.
    body = re.sub(r"^priv const TM_\w+_CHECK: .*?\n(?=\S)", "", body, flags=re.MULTILINE | re.DOTALL)
    body = re.sub(r"(struct tm: .*?tm_isdst: i32),?", r"\1,\n    tm_gmtoff: i64,\n    tm_zone: CPtr<CChar>,", body,
                  flags=re.DOTALL)
    # The one `unsigned long` of the API is 4 bytes on Windows and 8 elsewhere, which moves all that is after it.
    body, found = re.subn(r"(struct AVIOContext: [^}]*?)    checksum: u32\n[^}]*\}", r"\1}", body)
    body, checks = re.subn(r"^priv const AVIOCONTEXT_\w+_CHECK: .*?\n(?=\S)", "", body, flags=re.MULTILINE | re.DOTALL)
    if (found, checks) != (1, 2):
        raise SystemExit(f"AVIOContext is not what it was: {found}, {checks}")
    where = exports(new)
    lines = [
        "//! FFmpeg's C API as it is: every type, constant, and exported function of its seven libraries, with C's",
        "//! names. The functions come from the library found at run time (`video.version`), and calling one that it",
        "//! does not have panics. The seven variadic functions (`av_log` and others that format text) and C's inline",
        "//! functions are left out. `AVIOContext`, which only FFmpeg allocates, ends here before its `checksum`, as the",
        "//! place of the fields after it depends on the system.",
        "//!",
        "//! The structures have the layouts of FFmpeg 9. Those of FFmpeg 8 differ in these, so check `video.version`",
        "//! before reading their later fields:",
        "//!",
    ]
    lines += differences(older, raw)
    lines += [
        "",
        "// Generated by packages/video/tools/bindgen.py; do not edit.",
        "// lint: allow-file(dead_code, non_pascal_case, non_snake_case, non_screaming_case, unused_mut)",
        "priv use library.proc", "",
    ]
    lines += hidden_constants(new / "include") + [body, ""]
    for i, (name, (parameters, result)) in enumerate(ours.items()):
        parts = split_parameters(parameters)
        if "..." in parts:
            continue
        # A C parameter may have a name that is a word of Carrot; bindgen has already renamed those.
        names = [p.split(":")[0].strip() for p in parts]
        types = [p.split(":", 1)[1].strip() for p in parts]
        library = LIBRARIES.index(where[name])
        lines += [
            f"unsafe fn {name}({parameters}){'' if result == '()' else ': ' + result} {{",
            f"    let call = proc({i}, {library}, \"{name}\") as c fn({', '.join(types)}): {result}",
            f"    call({', '.join(names)})",
            "}",
        ]
    lines += [f"priv const FUNCTIONS: usize = {len(ours)}"]
    return run([args.carrot, "fmt", "--stdin"], input="\n".join(lines) + "\n")


def offsets(args, directory):
    source = ['#include "ffmpeg.h"', "#include <stddef.h>", "const unsigned long long table[] = {"]
    for struct, fields in FIELDS.items():
        source += [f"offsetof({struct}, {field})," for field in fields.split()]
    source += [f"sizeof({struct})," for struct in SIZES] + ["};"]
    text = run([args.clang, "-x", "c", "-", "-S", "-emit-llvm", "-o", "-", "-w", "-I", HEADER.parent,
                "-I", directory / "include"], input="\n".join(source))
    row = re.search(r"@table = .*?\[(i64 .*?)\]", text)[1]
    return [int(v) for v in re.findall(r"i64 (\d+)", row)]


def check_fields(args, old, new):
    """The safe API reads structures of either version through the one layout, so its fields must not move."""
    names = [f"{struct}.{field}" for struct, fields in FIELDS.items() for field in fields.split()]
    names += [f"sizeof({struct})" for struct in SIZES]
    moved = [name for name, a, b in zip(names, offsets(args, old), offsets(args, new), strict=True) if a != b]
    if moved:
        raise SystemExit(f"the versions disagree on where these are, so the safe API cannot use them: {moved}")


def structures(raw):
    """name -> the list of (field, type), for each structure."""
    return {m[1]: re.findall(r"^    (\w+): (.*),?$", m[2], re.MULTILINE)
            for m in re.finditer(r"^struct (\w+): C, Copy \{\n(.*?)^\}", raw, re.MULTILINE | re.DOTALL)}


def differences(old, new):
    """The structures whose layout differs, with the first field that does."""
    ours, theirs = structures(new), structures(old)
    lines = []
    for name in sorted(ours.keys() & theirs.keys()):
        if ours[name] != theirs[name]:
            same = 0
            while same < min(len(ours[name]), len(theirs[name])) and ours[name][same] == theirs[name][same]:
                same += 1
            field = ours[name][same][0] if same < len(ours[name]) else "its end"
            lines.append(f"//! - `{name}`, from {'`' + field + '`' if field != 'its end' else field}")
    return lines


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--ffmpeg8", type=Path, required=True)
    parser.add_argument("--ffmpeg9", type=Path, required=True)
    parser.add_argument("--carrot", type=Path, required=True)
    parser.add_argument("--clang", default="clang")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    old, new = args.ffmpeg8.resolve(), args.ffmpeg9.resolve()
    args.carrot = args.carrot.resolve()
    check_fields(args, old, new)
    text = raw_module(args, old, new)
    path = PACKAGE / "src/raw.ct"
    if not args.check:
        path.write_text(text, encoding="utf-8", newline="\n")
    elif path.read_text(encoding="utf-8") != text:
        raise SystemExit(f"{path} is out of date; run {__file__}")


if __name__ == "__main__":
    main()
