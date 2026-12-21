# BLAS and LAPACKE

A native LP64 dense linear algebra package. Open an installed CBLAS library
with `Blas.open()`. It tries OpenBLAS on Linux and Windows, with a fallback
to system CBLAS on Linux; on macOS it loads Accelerate. You can also use an
explicit absolute path to a trusted LP64 library. The package does not fetch
or vendor an optimized library, and it refuses ILP64 OpenBLAS when identifiable.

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
  order; use `from_math` and `to_math` for `math.DynMatrix`. Shape errors are
  reported before touching native memory. Zero-size operations avoid passing
  empty-slice pointers to the native implementation.
- Both precisions support DOT, AXPY, SCAL, NRM2, ASUM, IAMAX, GEMV, GER,
  TRSV, GEMM, SYRK and TRSM. Use e.g. `gemm_f32` for the single-precision
  entry point. Indices returned by IAMAX are zero-based.
- With LAPACKE available, GESV solves and POTRF factors in place at both
  precisions. Singular pivots and non-positive-definite leading minors are
  distinct errors. Accelerate loads for CBLAS; the native LAPACKE calls require
  a library that exports the corresponding symbols. QR, eigen, SVD, inverse,
  determinant, separate solve/factor objects and borrowed views are not in
  this initial package.
- OpenBLAS exposes a process-wide thread setting. Consider setting one BLAS
  thread per concurrent Carrot task to avoid oversubscription. The unsafe
  setter requires that no other operation or thread-setting call is active.

Run `carrot test packages/blas` for bounds and arithmetic tests and
`carrot run packages/blas/examples/smoke.ct` for a native CBLAS-required run.
The checked-in raw ABI subset was generated with `carrot bindgen
packages/blas/bindings/blas_lp64.h --out packages/blas/src/raw.ct` and formatted
with `carrot fmt`. Direct use of `blas.raw` needs the link library configured
by the application; the safe layer resolves native symbols at runtime.
