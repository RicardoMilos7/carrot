# Stage 3 numeric, graph and display packages

These APIs are official packages under `packages/` and resolve from ordinary
`use` declarations (PKG15–PKG18). They do not need entries in consumer
manifests. Each package limits the public claims below to the stated
representation and algorithms.

## D3N1. Measurements (#1302)

`Quantity<L,T,M>` stores one binary64 number in coherent SI units; the
signed const exponents for length, time and mass are part of the type and
not present in the value. `+`, `-`, and comparisons require identical
dimensions (E0003 for mismatches). `product` and `quotient` add and subtract
the exponent triples because OP2 does not support mixed operand/result types.
Display emits canonical SI suffixes; convenience parsers also accept km,
min and g. Matching typed readers convert back to either named scale.
Construction and parsing for each scale perform the same arithmetic.
Parsing rejects nonfinite inputs; direct arithmetic follows IEEE.
The units source fixtures exercise both directions of all three
alternate-scale conversions and canonical Display/parse for every named
dimension and a generic density.

## D3N2. Statistics and signals (#629)

The `math` descriptive API follows MA5; correlation and quantiles handle
opposite finite extremes without overflowing intermediate differences.
`CompensatedSum` uses
Neumaier compensation and `OnlineMoments` uses Welford updates. Least
squares uses independently scaled and centered axes with compensated
products. It rescales the slope before rounding and computes a normalized
intercept when the dimensional slope rounds to zero or a subnormal.
Exact-arithmetic fixtures cover finite extremes, a nearly unrepresentable
slope, and explicitly invalid input. No relative error bound is claimed
for extrapolated intercepts. A uniform histogram includes its upper edge in the last
bin. Complex FFTs use an unscaled forward transform and a 1/n-scaled
inverse. Radix 2 handles powers of two, factors 2/3/5/7 are decomposed, and
Bluestein handles other lengths. A real transform returns only the
nonredundant bins with exact-zero imaginary DC and even Nyquist components.
`inverse_real_fft` takes those bins and the original length (1 through 2^20),
requires exactly floor(n/2)+1 finite bins, ignores the finite imaginary parts
of the self-conjugate endpoints, and restores n real samples with 1/n scaling.
Its embedded NumPy fixture compares the same bins at lengths 6 and 7,
including a nonzero imaginary part in the highest bin. Convolution zero
pads rather than wrapping. The
absolute-tolerance fixtures are not a relative error guarantee near zero.

## D3N3. Geometry, graphs and indexes (#1303, #1304)

Geometry orientation of i32 coordinates is exact via i128. Other
predicates use finite binary64 coordinates and no global tolerance.
Intersection includes boundary contact. The hull excludes repeated
closing and intermediate collinear vertices. Owned polygons normalize
a repeated closing vertex and support containment, filled distance,
segment contact and ring overlap. Their fill is even-odd; signed area
remains algebraic. Segment-rectangle and 3D segment-point predicates
include degenerate endpoints. Point indexes use balanced
k-d or quadrant subdivision; the packed R-tree indexes rectangles.
All keep stable application IDs, support insert/remove and rebuild once
after a batch of mutations. Range results are sorted by ID; nearest
ties prefer the smallest ID. The three indexes also support
`nearest_k(point, count)`, returning up to count entries ordered by
distance and then ID. A bounded candidate heap prunes nodes whose
minimum distance is above the worst retained result; equal bounds
remain eligible so tie ordering does not depend on tree shape. Asking
for the whole index sorts a direct scan without rebuilding the tree.

Graphs own their payloads and store stable insertion indexes. Undirected
edges are represented once. Breadth/depth-first visits respect adjacency
order, Dijkstra and A* refuse negative weights, and Bellman-Ford reports
reachable negative cycles. A* estimates are caller-provided, finite,
nonnegative and admissible; improved nodes can reopen. Topological ordering
reports cyclic component members. Strongly connected components and
Kruskal minimum spanning forests are deterministic for the same graph.
The graph source fixtures compare Bellman-Ford to Dijkstra after applying
integer vertex potentials to seeded graphs, which guarantees that circuit
weights remain nonnegative even when individual edges are negative.

## D3N4. Approximate structures (#1306)

Bloom, HyperLogLog, and count-min sketches use fixed xxHash64 seeds
for reproducible, non-adversarial byte keys. Merges require equal shapes.
Bloom has no false negatives and estimates its positive collision rate
under ideal hashing. HyperLogLog uses max-register merges, low-range
linear counting and a statistical error estimate; count-min sums
nonnegative weights and rejects total overflow before editing counters.
Neither arbitrary bit interchange nor a serialized sketch format is
specified. Source tests pin every output word, register and counter for
reference-libxxhash UTF-8, embedded-NUL and long keys after merging.
Three seeded permutations vary the empirical Bloom occupancy, HLL error,
and count-min weighted-frequency error checks. The count-min fixture
compares seen and unseen keys with exact counts after merging and checks
the observed failure rate for two shapes; it does not establish a bound
for arbitrary inputs. Fixed payload and rollback checks are exact.

## D3N5. Geographic positions and projections (#1310)

Coordinates reject out-of-range degrees. `distance` defaults to the WGS84
Vincenty inverse, which explicitly fails to converge for some nearly antipodal
inputs. The IUGG mean sphere is an opt-in model; no silent approximation is
used. Spherical bounds can wrap across the date line and include equivalent
±180° meridian coordinates. Geohashes decode to rectangular cells.
Named airport and city distance controls compare with PROJ's WGS84 geodesics
to within 0.02 m. Web Mercator is limited
to the square tile world, and UTM uses WGS84 with Norway and Svalbard zones.
UTM is a truncated series for ordinary nearby locations, not a
survey-grade guarantee. `utm_in_zone` lets callers reuse one grid across
a nearby zone boundary (including the antimeridian). It accepts a
wrapped longitude offset of at most 6° from the selected central
meridian, and rejects projected eastings outside the inverse's
100–900 km input interval. Automatic zone selection and northern/southern
false northings are unchanged. Tests allow a 2e-6 degree round-trip
envelope on the UTM control set and 1e-12 degrees in Web Mercator.
The explicit-zone fixture also compares projected meters with PROJ
`proj_trans` at 0.02 m absolute tolerance.

## D3N6. Color and SVG charts (#1313, #1307)

Color conversions use binary64 and straight alpha. CIE XYZ and Lab are
D65; CSS Lab (D50) is a different representation. Linear-light transforms
preserve out-of-gamut channels until display-byte conversion. CSS parsing
covers named/hex, RGB/HSL/HWB, Lab/LCH, OKLab/OKLCH, and numeric
`color()` literals in sRGB, linear sRGB, XYZ D65/D50, Display P3 and
linear Display P3. D50 input is adapted with the [CSS Color 4 Bradford
transform](https://www.w3.org/TR/css-color-4/#color-conversion-code).
The returned extended sRGB is not perceptually gamut-mapped. CSS variables,
relative colors, missing components and stylesheets are not evaluated.
WCAG contrast accepts opaque colors only. Palettes use HSL hue spacing.

SVG charts render line, bar, scatter, histogram, and pie with self-contained
numeric geometry and XML-escaped text. Standalone XML has fixed render
ordering and rounded coordinates; there is no PNG conversion or remote
asset dependency. Histogram upper-edge membership follows D3N2 and
nonrepresentable bin centers are rejected. Chart viewport and data sizes
are bounded. Legend rows fit vertically and do not paginate or automatically
wrap long labels. Axes can render scientific notation for subnormal values.

## D3N7. Verification

Run the following on each supported native target to run source fixtures
and their runnable API examples:

```sh
for package in units math geometry graph probabilistic geo color charts; do
  carrot test --offline "packages/$package"
  carrot test --offline --release "packages/$package"
  carrot test --offline --doc "packages/$package"
done
target/carrot_test_driver s3_units s3_math
```

Known data live in package source tests: the math signal tests compare
radix-two, mixed and prime transforms with direct DFT, convolution and
regression controls. The prime FFT conformance fixture uses independent
Python cmath golden bins; geo covers the Flinders Peak–Buninyong and projection
controls; color covers sRGB, D65 and WCAG controls. Graph and spatial tests
cross-check seeded scenarios with their independent algorithms. For charts,
the complete XML bytes are checked by all five files in
`packages/charts/src/snapshots`. The two incompatible-unit operations in
`tests/s3_units/mixed_dimensions.ct` must produce E0003.
