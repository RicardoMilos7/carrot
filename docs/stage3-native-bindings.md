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
| Box2D | 3.1.1 | World, shape, joint and query types, with the six exact upstream headers for version checking |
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
