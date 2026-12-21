# geometry

Two- and three-dimensional points, segments, axis-aligned rectangles and
boxes, circles and spheres, and routines for intersections, distance,
convex hull, signed polygon area and even-odd polygon containment.
Boundary contact counts as intersection. Degenerate segments are points.
`Polygon` owns its ring, caches its bounds, and provides point classification,
filled distance, and segment/ring intersections. A repeated closing vertex
is removed. Self-crossing rings use even-odd fill; signed area is algebraic,
not the area of that fill.
Integer orientation is exact over the entire i32 domain because its
cross product is evaluated in i128. Other predicates are binary64 with
zero implicit tolerance; nearly collinear inputs may require a separate
robust-predicate policy. Use finite inputs of magnitude at most 1e150
and finite nonnegative radii.

`KdTree` and `Quadtree` index points; `RTree` is a bulk-packed R-tree
of bounding rectangles. Each stores caller-owned integer IDs, rejects
duplicates, and supports remove, range and nearest. An update invalidates
the tree and the next query rebuilds it. This lets a batch of mutations
share one build; for a query after every mutation, rebuild cost can dominate.
Range results are sorted by ID. Use `nearest_k(point, count)` to return
several neighbors in one query, sorted by distance then ID. Zero count
or an invalid query point returns no results. A count larger than the
index returns every item. The single-neighbor `nearest` uses that same
tie order. Rectangle nearest means distance to its boundary or interior,
not centroid.

Verification: `carrot test packages/geometry` checks degenerate and
integer-extreme cases, hull/area and 3D intersections, then compares
all three indexes after insertion/removal against seeded brute-force scans.
