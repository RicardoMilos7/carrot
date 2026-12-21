# BLAS and LAPACKE

A native LP64 dense linear algebra package. Open an installed CBLAS library
with `Blas.open()`. It tries OpenBLAS on Linux and Windows, with a fallback
to system CBLAS on Linux; on macOS it loads Accelerate. Linux can load a
separately installed LAPACKE alongside either CBLAS provider. On macOS,
an explicitly selected OpenBLAS can use the separate Homebrew LAPACK keg
for LAPACKE if needed. On macOS with the modern Accelerate LAPACK
interface, the system framework can run GESV, reusable LU (GETRF /
GETRS), inverse and determinant, Cholesky (POTRF / POTRS), QR (GEQRF),
least squares (GELS), eigenvalue routines (SYEV / GEEV), and thin
SVD (GESDD) without another library.
Choose an installed backend with
`Blas.open_with(Provider.OpenBlas)`, `Provider.Accelerate`, or
`Provider.System`. An explicit choice never substitutes another CBLAS
library. You can also use an explicit absolute path to a trusted LP64
library, which is the intended route for a DLL outside Windows System32
or an OpenBLAS installation in a nonstandard prefix. The package does not fetch
or vendor an optimized library, and it refuses ILP64 OpenBLAS when identifiable.

Use `blas.lapack_backend()` at startup to check whether the loaded provider
exports every LAPACK routine used by this package. It reports LAPACKE or
native Accelerate, or `None` if only a subset is available. You can still
use CBLAS or individual LAPACK operations with a partial provider.

```carrot
use blas.{Blas, Layout, Matrix, Transpose}

fn product(): Result<()> {
    let blas = Blas.open()?
    let layout = Layout.compact(2, 2)?
    let a = Matrix.from_list(layout, List.from([2.0, 1.0, 0.0, 3.0]))?
    let b = Matrix.from_list(layout, List.from([1.0, 2.0, 3.0, 4.0]))?
    let mut out = Matrix.filled(layout, 0.0)?
    blas.gemm(1.0, &a, Transpose.No, &b, Transpose.No, 0.0, &mut out)?
    Result.Ok(())
}
```

- Layouts are row-major or column-major, with independently checked leading
  dimensions. GEMM, TRSM, SYRK and LAPACKE calls require a common storage
  order; use `from_math` and `to_math` for `math.DynMatrix`. To switch a
  fixed-size `math.Matrix<R, C>` to BLAS, use `from_fixed_math` with the
  desired storage order and `to_fixed_math<R, C>` to convert back.
  Shape errors are reported before touching native memory. For `math.Vector<N>`, use
  `vector_as_slice` for zero-copy input and `vector_from_math` /
  `vector_to_math<N>` for mutable output buffers. Zero-size operations avoid passing
  empty-slice pointers to the native implementation.
- Both precisions support DOT, AXPY, SCAL, NRM2, ASUM, IAMAX, GEMV, GER,
  TRSV, GEMM, SYRK and TRSM. Use e.g. `gemm_f32` for the single-precision
  entry point. Indices returned by IAMAX are zero-based and checked
  against the input length. The safe API uses Accelerate's 32-bit return
  ABI when it selects that framework; the generated raw IAMAX binding
  targets OpenBLAS/Netlib's `size_t` ABI.
- With [LAPACKE](https://www.netlib.org/lapack/lapacke.html) or the
  modern Accelerate LAPACK interface, GESV solves and POTRF factors
  in place at both precisions. GETRF returns
  an owned LU with read-only factors and checked one-based row pivots.
  `pivot(i)` reads one validated swap; `pivots()` returns an independent copy.
  Reuse it with GETRS for ordinary or transposed solves or consume it with
  GETRI for an inverse. `determinant` uses that pivot parity and U's diagonal.
  Reuse POTRF's factor with POTRS and the same triangle.
- GEQRF writes packed Householder vectors and R into the input and returns
  their coefficients. GELS solves full-rank least squares or a minimum-norm
  system, with `max(m,n)` rows allocated in the RHS. Solve routines overwrite
  that RHS: for GELS, the first `n` rows contain the solution for A X = B,
  or the first `m` rows for Aᵀ X = B.
- SYEV returns ascending symmetric eigenvalues and, on request, overwrites
  the input with eigenvectors. GEEV returns the real and imaginary parts
  of general eigenvalues without vectors. GESDD returns a thin SVD as U,
  descending singular values and Vᵀ, in the input's order.
- Singular pivots, non-positive-definite leading minors, invalid arguments,
  convergence failure and native workspace allocation failure are distinct
  errors. The raw LAPACKE C interface requires a vendor library, but
  the checked methods also support Apple's native LAPACK interface.
  Prefer column-major windows for Accelerate factorization and solves
  to avoid packing. Thin SVD writes factors in the input's order without
  packing, including for row-major windows; it still allocates its LAPACK
  work buffers.
- `MatrixView<T>` borrows a slice. `MatrixViewMut<T>` exclusively borrows a
  fixed-size array or List (including a custom allocator). Both support checked, strided submatrices without copies
  and retain the owner's stride. CBLAS matrix operations and in-place
  LAPACKE routines accept windows directly via `_view` / `_view_f32`
  methods, for example `gemm_view`, `gesv_view`, and `gesdd_view`.
  `inverse_view` and `determinant_view` (and their `_f32` forms) operate on
  a square window. A column-major window is not copied in Carrot;
  the Accelerate adapter packs row-major LU operands. Inversion replaces
  the logical cells with the inverse; determinant replaces them with LU
  factors. Native errors may leave partial factors, but padding is not part
  of either operation. The owned LU API remains useful for reuse.
- OpenBLAS exposes a process-wide thread setting. Consider setting one BLAS
  thread per concurrent Carrot task to avoid oversubscription. The unsafe
  setter requires that no other operation or thread-setting call is active.

Run `carrot test packages/blas` for bounds and arithmetic tests, including
real LAPACKE tests that explicitly skip when the provider is unavailable.
The suite checks both precisions against committed NumPy/SciPy oracles;
`carrot test packages/blas oracle` selects those fixtures.
Run `python3 tests/check_blas.py --provider openblas --feature-default`
from the repository root to require native OpenBLAS and LAPACKE in
both profiles, including strided views and thread controls. On macOS,
`--provider accelerate --feature-default` independently
tests Apple CBLAS and all of the checked LAPACK routines. Neither pinned check accepts a fallback
or skipped case. For a trusted Windows DLL outside System32,
`--provider openblas --cblas C:/absolute/path/libopenblas.dll` verifies
that exact file instead of the default lookup. See
`spec/blas.md` in the repository for tolerances and regeneration. Run
`carrot run packages/blas/examples/smoke.ct` for a CBLAS example, or
`carrot run packages/blas/examples/cholesky.ct` for a native factor-and-solve
example using the target default.
The checked-in raw ABI subset was generated with `carrot bindgen
packages/blas/bindings/blas_lp64.h --out packages/blas/src/raw.ct` and formatted
with `carrot fmt`. Direct use of `blas.raw` needs the link library configured
by the application; the safe layer resolves native symbols at runtime.

## Choose shape errors or panics

Checked operations return `BlasError.Shape` by default, with the
incompatible dimensions. For a program where these shapes are invariants,
call `backend.with_shape_panics()` after opening either kind of provider.
An incompatible operation then panics before entering BLAS or LAPACK.
Numerical errors such as a singular matrix still return `BlasError`.

## Opt in to link-time LP64

The separate `blas_linked` companion, in `packages/blas/linked`, adds
target-specific linker entries. Depend on it and call
`unsafe { blas_linked.open()? }` to get the same checked `Blas` methods
backed by symbols linked into the process. The ordinary `blas` package
still needs no native libraries at link time. Adding the companion does
not change the behavior of `Blas.open()`.

| Target | Required trusted LP64 libraries |
| --- | --- |
| Linux | `libblas` (Netlib or ABI-compatible OpenBLAS) plus `liblapacke`. |
| macOS | `libopenblas` and `liblapacke`, for example from the Homebrew `openblas` and `lapack` kegs. Add both library directories to `LIBRARY_PATH` when building. |
| Windows (MSVC) | The OpenBLAS `libopenblas.lib` import library with LAPACKE exports on `LIB`; deploy its matching `libopenblas.dll` beside the application. |

The libraries must use 32-bit BLAS integers and `size_t` CBLAS IAMAX
results. A successful link does not prove that the provided functions
match that ABI. The macOS and Windows adapter rejects a linked OpenBLAS
provider that reports ILP64. Accelerate has a distinct CBLAS IAMAX/LAPACK
ABI; use `Blas.open_with(Provider.Accelerate)` for the dynamic provider,
or the separate linked SDK adapter below.
The linked macOS and Windows OpenBLAS adapters also expose its global
thread controls. The Linux adapter can link Netlib and does not assume
OpenBLAS-only exports; use dynamic OpenBLAS on Linux when you need them.
`backend.is_linked()` distinguishes normal executable imports from an
explicitly loaded provider; it does not mean the vendor DLL or dylib was
statically embedded in the binary.

```sh
carrot run packages/blas/linked/examples/smoke
```

With the selected platform's development libraries available, the
standalone example checks CBLAS results in both precisions and a padded
LAPACKE linear solve. Run the full native oracle gate with an explicit
LP64 provider:

```sh
# Linux; on macOS, supply the two Homebrew .dylib paths.
python3 tests/check_blas.py --provider linked \
  --cblas /absolute/path/to/libblas.so.3 \
  --lapacke /absolute/path/to/liblapacke.so.3
```

On Windows use `python tests/check_blas.py --provider linked --cblas
C:/absolute/libopenblas.dll --import-lib C:/absolute/libopenblas.lib`.
The gate runs the debug and release numerical fixtures, verifies the
standalone consumer's native imports, and checks that an ordinary BLAS
consumer does not gain those imports.

## Link Apple Accelerate on macOS

Use the separate `blas_accelerate_linked` companion when the system
framework should be a normal linker dependency. It uses the SDK's LP64
headers with `ACCELERATE_NEW_LAPACK`, not the OpenBLAS/LAPACKE ABI.
Build the bridge with the Xcode command-line tools for macOS 13.3 or later:

```sh
bridge_dir="$(mktemp -d)"
bridge="$bridge_dir/libcarrot_accelerate.dylib"
xcrun --sdk macosx clang -std=c17 -Wall -Wextra -Werror -O2 -fvisibility=hidden \
  -mmacosx-version-min=13.3 -dynamiclib -install_name "$bridge" \
  packages/blas/accelerate_linked/native/accelerate_bridge.c \
  -framework Accelerate -o "$bridge"
LIBRARY_PATH="$bridge_dir${LIBRARY_PATH:+:$LIBRARY_PATH}" \
  carrot run packages/blas/accelerate_linked/examples/smoke
python3 tests/check_blas.py --provider linked-accelerate --accelerate-bridge "$bridge"
```

For application packaging, build the trusted bridge with install name
`@loader_path/libcarrot_accelerate.dylib` and ship it beside the
executable. The native test gate instead uses the bridge's own absolute
development path to validate test executables in isolated directories.
The unchanged ordinary `blas` package does not link the adapter or
the framework.
