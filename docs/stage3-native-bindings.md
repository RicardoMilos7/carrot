# Stage 3 native binding checks

Run these checks natively with an already installed Carrot compiler, a C
compiler, Python 3, and the upstream SDKs. The script does not install or
download any dependencies. It checks the C compiler and Carrot target before
comparing the binding layouts with the native headers. Run each matrix entry
on that OS and architecture. A Linux cross-compile does not count as a
Windows or macOS run.

| Binding | Pinned headers | Layout check |
| --- | --- | --- |
| raylib | 5.5.0 | Compact values and the native image, texture, font, mesh, model, wave, and sound ABI |
| SDL3 | 3.2.10 | Every SDL event union arm, plus the mapped structs |
| Box2D | 3.1.1 | World, shape geometry, joint and query types, with the six exact upstream headers for version checking |
| GLFW | 3.4.0 | Video mode and gamepad state |

```sh
python3 tests/check_stage3_bindings.py --carrot /path/to/carrot \
  --sdk raylib=/path/to/raylib/include --sdk sdl3=/path/to/sdl3/include \
  --sdk box2d=/path/to/box2d/include --sdk glfw=/path/to/glfw/include
```

Supply one `--sdk` to check just one binding. The include roots must contain
`raylib.h`, `SDL3/SDL_version.h`, `box2d/box2d.h` or `GLFW/glfw3.h`,
respectively. Use `--expect-arch x86_64` or `--expect-arch aarch64` to catch
an unexpectedly emulated toolchain and `--release` for the release profile.
On Windows use a native Visual Studio developer shell and `--cc cl`
(or `--cc clang-cl`). In other environments select the compiler with
`--cc` and pass SDK-specific switches with repeated `--cflag`.

An ABI pass checks sizes and offsets, not physical devices, presentation,
leaks, or native desktop behavior.

The Linux ARM64 CI job and existing Windows ARM64 release lane also run
these comparisons. Both require native ARM64 Carrot output and native ARM64
C compiler macros; an emulated x86-64 build does not count.

For the Intel macOS ABI check, use a real Intel Mac, a native x86-64 Carrot
binary, and the same pinned header checkouts under `target/stage3-sdk`:

```sh
python3 tests/check_stage3_bindings.py --carrot /path/to/carrot \
  --expect-platform Darwin --expect-arch x86_64 \
  --sdk raylib=target/stage3-sdk/raylib/src --sdk sdl3=target/stage3-sdk/sdl/include \
  --sdk box2d=target/stage3-sdk/box2d/include --sdk glfw=target/stage3-sdk/glfw/include
```

This command runs only the local ABI checks. It does not activate a workflow
or install providers. The verifier rejects Linux, Apple Silicon, and Rosetta
instead of counting an x86-64 cross-check as native Intel macOS evidence.

## Run conformance with the matching libraries

Add `--library NAME=/absolute/path/to/the/shared/library` for each SDK whose
runtime you want to test. No display is used by default. Windows links the
independent C programs with the matching `.lib`: also give
`--link-lib NAME=PATH` for raylib, GLFW, and Box2D. SDL3's dummy-driver
fixture does not need a C import library. If a library has additional
dependencies, have them installed or configured in the native loader's
search path. In particular, use a matching install-name or SONAME for the
C reference programs, and keep each build of an SDK in its own directory.

```sh
python3 tests/check_stage3_bindings.py --carrot /path/to/carrot \
  --sdk box2d=/path/to/box2d/include --library box2d=/path/to/box2d/lib/libbox2d.so.3 \
  --sdk sdl3=/path/to/sdl3/include --library sdl3=/path/to/sdl3/lib/libSDL3.so.0 \
  --sdk glfw=/path/to/glfw/include --library glfw=/path/to/glfw/lib/libglfw.so.3 \
  --sdk raylib=/path/to/raylib/include --library raylib=/path/to/raylib/lib/libraylib.so
```

The runner compares raylib's native C PNGs for a full image and crop with
the committed PNGs and Carrot's in-memory output; compares Box2D's fixed-step, joint, impact and shape-ray results with C
fixtures built against the same SDK; and checks SDL3 dummy-driver pixels,
BMP, events, renderer, native errors and PCM, plus GLFW Null sizing, input
and error handling. It also compares GLFW's window and monitor output exactly
with the C fixture. Use `--require-runtime` to reject a run that specifies an
SDK but omits its shared library. It checks the library's reported version where possible.
raylib 5.5 has no such runtime query, so supply the library from that SDK.
Add `--raylib-display` to exercise hidden windows and textures on a
preconfigured display (on Linux, Xvfb with software Mesa is sufficient).
No example tests physical input, a physical GPU, or an audio device.

## Audit resources and leaks

On Linux, add `--audit-destructors` to run a small interposer backed by the same
native libraries. It checks exact release counts for raylib images,
encoded PNG buffers and (when requested) textures, SDL3 windows/surfaces/renderer/textures/audio streams, and
GLFW windows. Box2D's native byte counter verifies allocation balance after
world destruction. Counts are separate from LeakSanitizer.

Add `--sanitize leak` for LeakSanitizer or `--sanitize address` for
AddressSanitizer plus leak checking. The runner first proves that the native
sanitizer detects a deliberately leaked allocation. Sandboxes that block
LeakSanitizer fail that prerequisite, not silently pass it. For an explicit
ASan-only smoke test in such an environment, use `--sanitize address-no-leaks`;
it is not a leak check. ASan instruments Carrot code; a separately instrumented
upstream build is required to instrument C library memory accesses. The
sanitizer options currently need Linux and a matching Clang compiler-rt.

The Linux native-package CI job builds shared libraries from the same four
immutable checkouts used by the layout step and runs `--require-runtime
--audit-destructors --sanitize leak --raylib-display` in debug and release.
No provider falls back to a system library. Only the pinned library targets
are built, with third-party CMake dependency fetching disabled. GLFW's Null
backend and SDL3's dummy drivers do not open physical devices; raylib's
window and texture fixtures use Xvfb and software Mesa. This remains a
Linux-host verification, not a macOS, Windows, or physical GPU run.

With the same clean checkouts staged, CMake, Clang/compiler-rt, the X11 and GL
development headers, Xvfb, and xauth already available:

```sh
bash .github/scripts/check-stage3-binding-leaks.sh /path/to/carrot /path/to/stage3-sdk
```

The SDK root uses the directory names `raylib`, `sdl`, `box2d`, and `glfw`
from the CI layout action. The script refuses wrong revisions, dirty
checkouts, and missing providers instead of skipping fixture coverage.
