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
  Consult the API and package README for backend-specific support.

Use the [benchmarking guide](/packages/benchmarks/) to compare an optimization with a representative input, rather than
assuming a different numeric type or data structure will make the whole program faster.
