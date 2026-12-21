---
title: Math and data structures
description: Choose exact arithmetic, floating-point numerics, extra collections, random sampling, SIMD, or standard identifiers.
---

Use the built-in collections and number types first. Reach for `bignum` when a value needs to be exact or
can't fit in a fixed-size integer; use `math` for floating-point numerical work. If the operation is still
slow on large arrays, measure it before choosing a vectorized implementation with `simd`.

## Keep fractions exact

`Rational` stores a fraction without converting it to binary floating point. Formatting rounds the display,
not the fraction itself.

```carrot
use bignum.{BigUint, Rational}

fn main() {
    let combinations = BigUint.binomial(100, 50)
    let third = Rational.from_ratio_i64(1, 3).unwrap()
    println("100 choose 50 = {combinations}")
    println("{third}; displayed at eight decimal places: {third:.8}")
}
```

## Compare how two series move together

Pearson correlation measures how closely two series move in the same or
opposite direction. `math.correlation` scales each series separately, so a
large difference in the units or magnitudes doesn't cause the calculation to
overflow. Empty or finite constant series have no coefficient; nonfinite
observations otherwise produce NaN. Likewise, `math.median` and
`math.quantile` interpolate large values of opposite signs without
overflowing. Both signs of NaN sort after numeric values.

```carrot
use math

fn main() {
    let high = List.from([-1.0e200, 0.0, 1.0e200])
    let low = List.from([1.0e-200, 0.0, -1.0e-200])
    let r = math.correlation(high.as_slice(), low.as_slice()).unwrap()
    assert(math.approx_eq(r, -1.0, 0.0, 1.0e-12))
}
```

## Fit a line to very large or small observations

`math.linear_fit` scales each axis separately before computing a line.
This avoids overflowing intermediate sums of squares when the inputs are
finite and the fit can be represented. It still rejects invalid samples,
a constant x series, and coefficients that overflow. If zero lies far
outside the observed x range, the intercept can be sensitive to rounding.

```carrot
use math

fn main() {
    let xs = [-f64.MAX, 0.0, f64.MAX]
    let ys = [-f64.MAX, 0.0, f64.MAX]
    let fit = math.linear_fit(xs[0..3], ys[0..3]).unwrap()
    assert_eq(fit.slope, 1.0)
    assert_eq(fit.intercept, 0.0)
}
```

## Transform a real signal and reconstruct it

`math.real_fft` keeps only the nonredundant frequency bins of a real
signal. Pass those bins and the original sample count to
`math.inverse_real_fft`. The sample count matters even if you don't change
the bins: six and seven samples both produce four bins, but only the
six-sample signal has a Nyquist bin. DC and Nyquist are real-only;
other bins may have real and imaginary parts.

```carrot
use math

fn main() {
    let signal = [1.0, -2.0, 3.0]
    let bins = math.real_fft(signal[0..3]).unwrap()
    let restored = math.inverse_real_fft(bins.as_slice(), 3).unwrap()
    assert((restored[1] + 2.0).abs() < 1e-12)
}
```

## Convert units without losing their dimensions

`units` converts length, duration, and mass between their named SI scales.
A quantity keeps its dimension; a converted number is useful for display or
for an API that expects a particular unit.

```carrot
use units

fn main() {
    let walk = units.meters(1250.0)
    assert_eq(walk.as_kilometers(), 1.25)
    let delay = units.minutes(1.5)
    assert_eq(delay.as_seconds(), 90.0)
}
```

## Read colors from CSS

`color.parse_css` accepts named and hex colors as well as RGB, HSL, HWB,
Lab, OKLab, and Display P3 literals. The result is extended sRGB. Use
`to_rgba8()` to clip and round for display, or keep the floating-point
channels to preserve out-of-gamut colors for further conversion.

```carrot
use color

fn main() {
    let tint = color.parse_css("oklab(62.7955% 0.224863 0.125846 / 0.5)").unwrap()
    assert_eq(tint.to_rgba8(), (255, 0, 0, 128))
}
```

## Test points and edges against a polygon

An owned `geometry.Polygon` closes the last edge automatically and checks
containment, distance, and intersections. Boundary points are separate
from interior points; a point on either has zero distance to the fill.

```carrot
use geometry.{Containment, Point2, Polygon}

fn main() {
    let points = [Point2.new(0.0, 0.0), Point2.new(3.0, 0.0), Point2.new(0.0, 2.0)]
    let triangle = Polygon.new(points[0..3]).unwrap()
    assert_eq(triangle.contains(Point2.new(0.0, 1.0)), Containment.Boundary)
    assert_eq(triangle.distance(Point2.new(-1.0, 1.0)), Option.Some(1.0))
}
```

## Measure geographic distance

`geo.distance` takes validated latitude and longitude and defaults to the
WGS84 ellipsoid. If you want the quicker spherical approximation, pass
`model: geo.EarthModel.MeanSphere`. Nearly antipodal inputs can make the
ellipsoidal method return an error; it never silently switches models.

```carrot
use geo

fn main() {
    let jfk = geo.Coordinate.new(40.6, -73.8).unwrap()
    let heathrow = geo.Coordinate.new(51.6, -0.5).unwrap()
    let meters = geo.distance(jfk, heathrow).unwrap()
    assert((meters - 5551759.4).abs() < 0.02)
}
```

## Sort and group by several columns

Use `SortKey` to specify which columns break ties, the direction of each key,
and where nulls appear. Group on a combination of supported column types with
`group_by_columns`. Group order follows the first matching input row. Finite
float keys match exactly in grouping and joins, except that signed zeros match
one another. Null keys group together but never join.

```carrot
use dataframe.{Aggregate, ColumnSpec, Dtype, Measure, SortKey, from_csv}

fn main(): Result<()> {
    let schema = [
        ColumnSpec.new("region", Dtype.Text),
        ColumnSpec.new("year", Dtype.Int),
        ColumnSpec.new("units", Dtype.Int),
    ]
    let sales = from_csv("region,year,units
north,2024,2
north,2025,3
north,2025,5
", schema[0..3])?
    let keys = ["region".to_string(), "year".to_string()]
    let totals = [Measure.new("units", Aggregate.Sum, "total")]
    let grouped = sales.group_by_columns(keys[0..2], totals[0..1])?
    let order = [SortKey.new("region"), SortKey.new("year", descending: true)]
    let report = grouped.sorted_by(order[0..2])?
    assert_eq(report.to_csv()?.as_str(), "region,year,total
north,2025,8
north,2024,2
")
    Result.Ok(())
}
```

For example, grouping these measurements produces three rows: one for both
zeros and one for each of the two neighboring positive values.

```carrot
use dataframe.{Aggregate, ColumnSpec, Dtype, Key, Measure, from_csv}

fn main(): Result<()> {
    let schema = [ColumnSpec.new("measurement", Dtype.Float)]
    let table = from_csv("measurement
-0.0
0.0
1.0
1.0000000000000002
", schema[0..1])?
    let measures = [Measure.new("measurement", Aggregate.Count, "samples")]
    let grouped = table.group_by(&Key<f64>.new("measurement"), measures[0..1])?
    assert_eq(grouped.column(&Key<i64>.new("samples"))?, List.from([Option.Some(2), Option.Some(1), Option.Some(1)]))
    Result.Ok(())
}
```

## Keep empty text distinct from missing data

For a single-column dataframe, use `blank_single_nulls: true` when you control
both sides of the CSV exchange. A blank record means null; a quoted empty
field means empty text. Use JSON with CSV readers that skip blank records.

```carrot
use dataframe.{ColumnSpec, Dtype, from_csv}

fn main(): Result<()> {
    let source = "note\n\n\"\"\n"
    let schema = [ColumnSpec.new("note", Dtype.Text)]
    let table = from_csv(source, schema[0..1], blank_single_nulls: true)?
    assert_eq(table.len(), 2)
    assert_eq(table.to_csv(blank_single_nulls: true)?.as_str(), source)
    Result.Ok(())
}
```

## Query several nearby shapes or points

Use `geometry.KdTree` or `geometry.Quadtree` for points, and
`geometry.RTree` for rectangles. Pass a point and a count to `nearest_k`
to get nearby entries in distance order; smaller IDs come first when
distances tie. For rectangles, distance is zero when the point is
inside, and otherwise measures to the nearest edge or corner.

```carrot
use geometry.{KdTree, Point2}

fn main() {
    let mut places = KdTree.new()
    assert(places.insert(11, Point2.new(-1.0, 0.0)))
    assert(places.insert(3, Point2.new(1.0, 0.0)))
    assert(places.insert(19, Point2.new(0.0, 4.0)))
    let neighbors = places.nearest_k(Point2.new(0.0, 0.0), 2)
    assert_eq(neighbors[0].id, 3)
    assert_eq(neighbors[1].id, 11)
}
```

## Put nearby geographic locations on one UTM grid

`geo.utm` automatically chooses a zone. For nearby locations across a
zone boundary, call `geo.utm_in_zone` with the same zone for both rather
than subtracting eastings from different grids. Use this for points in the
same hemisphere. The selected zone must be close enough that both points
fit the package's UTM domain; faraway selections return a projection error.

```carrot
use geo.{Coordinate, utm, utm_in_zone}

fn main(): Result<()> {
    let west = Coordinate.new(50.0, -0.2)?
    let east = Coordinate.new(50.0, 0.2)?
    let zone = utm(east)?.zone
    let a = utm_in_zone(west, zone)?
    let b = utm_in_zone(east, zone)?
    assert((b.east - a.east - 28660.013).abs() < 0.02)
    Result.Ok(())
}
```

## Choose a package

- [`bignum`](/api/bignum/index.html) — use arbitrarily large integers, exact rational numbers, or decimal
  calculations with explicit rounding. The [bignum guide](/packages/bignum/) helps choose the type.
- [`math`](/api/math/index.html) — use floating-point numerical functions, statistics, vectors, or matrices.
- [`simd`](/api/simd/index.html) — process several numeric lanes at once with portable vector operations.
  See the [SIMD guide](/packages/simd/) for useful patterns and the performance tradeoffs.
- [`collections`](/api/collections/index.html) — use extra data structures when the standard library's
  list, map, or set doesn't match your workload. For the basics, see [collections in the language guide](/guide/collections/).
- [`rand`](/api/rand/index.html) — sample distributions, choose weighted items, or shuffle data.
  Seed a reproducible generator for tests; use a documented secure generator when unpredictability is required.
- [`uuid`](/api/uuid/index.html) — generate, parse, and format UUIDs and ULIDs for identifiers exchanged with
  other applications.

- [`units`](/api/units/index.html) — attach compile-time dimensions to quantities and convert compatible units.
- [`graph`](/api/graph/index.html) — traverse graphs, find shortest paths, and inspect dependency order.
- [`probabilistic`](/api/probabilistic/index.html) — trade exact counts for bounded, mergeable sketches.
- [`geo`](/api/geo/index.html) — measure geographic distances, encode geohashes, and project coordinates.

- [`geometry`](/api/geometry/index.html) — query geometry or index items spatially.
- [`color`](/api/color/index.html) — convert color spaces, parse CSS colors, and measure contrast.
- [`dataframe`](/api/dataframe/index.html) — select, filter, group, and join typed nullable columns.
- [`blas`](/api/blas/index.html) — use an installed BLAS/LAPACK backend for supported dense operations.
  Choose a provider explicitly with `Blas.open_with(Provider.OpenBlas)` or
  `Provider.Accelerate` as appropriate. Consult the API and package README
  for backend-specific support. A shape mismatch returns a recoverable
  error before any call into the native library. Use
  `vector_as_slice` to feed `math.Vector<N>` directly to a read-only BLAS
  operation, or `vector_from_math` and `vector_to_math<N>` to round-trip
  through a mutable buffer.

## Exchange fixed-size matrices with BLAS

`blas.from_fixed_math` copies a `math.Matrix<R, C>` into compact BLAS
storage in either order. `blas.to_fixed_math<R, C>` checks the logical
shape when copying back, even for an input with padding. The conversions
themselves do not need a native library.

```carrot
use blas.{Order, from_fixed_math, to_fixed_math}
use math.Matrix

fn main(): Result<()> {
    let source = Matrix<2, 2>.from_array([1.0, 2.0, 3.0, 4.0])
    let native = from_fixed_math(&source, Order.ColumnMajor)?
    let recovered = to_fixed_math<2, 2>(&native)?
    assert_eq(native.storage().to_list(), List.from([1.0, 3.0, 2.0, 4.0]))
    assert_eq(recovered.get(0, 1), 2.0)
    Result.Ok(())
}
```

## Borrow a dense matrix window

`blas.MatrixView` reads an array or List slice without copying its elements.
`MatrixViewMut` exclusively borrows a fixed-size array or List and writes to it in place. A window
can begin at a physical element offset; `submatrix` selects a checked logical
rectangle without changing the owner’s stride. These types also work without
an installed BLAS library when you only need to read or edit matrix cells.
With an LP64 provider installed, every CBLAS matrix operation has a
`_view` entry point. For example, `gemm_view` multiplies borrowed matrices
and writes into a caller-owned output window. With LAPACKE available,
the same interface is supported by in-place linear solves and Cholesky
factorization, QR, least squares, eigenvalues, and thin SVD, such as
`gesv_view`, `geqrf_view`, and `gesdd_view`. On Linux, a separate system LAPACKE can
be used alongside OpenBLAS. On macOS, OpenBLAS also uses LAPACKE from a
standard Homebrew LAPACK installation if its own library does not include
the interface. Accelerate uses its native LAPACK symbols instead of LAPACKE.
Projects that want link-time dependencies can add the `blas_linked` companion
and call its unsafe `open` with trusted LP64 libraries. On Linux, supply
CBLAS and LAPACKE. On macOS, supply OpenBLAS and LAPACKE, not Accelerate.
On Windows, link against the MSVC OpenBLAS import library and deploy its
matching DLL alongside the application. This does not affect the ordinary
dynamic `blas` dependency. To link Apple's system framework instead, use
the separate macOS-only `blas_accelerate_linked` companion and its native
SDK bridge. It uses Apple's LP64 IAMAX and LAPACK interfaces rather than the
OpenBLAS ABI. Check `backend.is_linked()` to distinguish ordinary link-time
imports from an explicitly loaded provider. Linked OpenBLAS supports thread
controls on macOS and Windows.

By default, incompatible operation shapes return `BlasError.Shape`.
Call `backend.with_shape_panics()` if mismatches should panic with the
dimensions instead. Native numerical errors still return a result.

Append `_f32` for single precision. A reusable LU factor retains its own
pivot data: inspect one swap with `pivot(i)` or copy the sequence with
`pivots()`. Use `inverse_view` when you need the inverse itself in
caller-owned storage, or `determinant_view` when you no longer need to
keep the input: it overwrites the logical cells with LU factors. A native
error can leave those cells partially factored.

```carrot
use blas.{Layout, MatrixViewMut, Order}

fn main(): Result<()> {
    let mut cells = List.from([1, 2, 99, 3, 4])
    let layout = Layout.new(2, 2, 3, Order.RowMajor)?
    let mut matrix = MatrixViewMut<i32>.from_list(layout, &mut cells)?
    let mut column = matrix.submatrix(0, 1, 2, 1)?
    assert(column.set(1, 0, 8))
    assert_eq(cells, List.from([1, 2, 99, 3, 8]))
    Result.Ok(())
}
```

Use the [benchmarking guide](/packages/benchmarks/) to compare an optimization with a representative input, rather than
assuming a different numeric type or data structure will make the whole program faster.
