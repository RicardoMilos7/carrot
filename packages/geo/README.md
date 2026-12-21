# geo

Validated latitude/longitude angles and geographic utilities in degrees
and meters. Constructors return `GeoError.Coordinate`, not a clamped
coordinate. Distances are available on the mean-radius sphere (haversine,
radius 6,371,008.8 m) and the WGS84 ellipsoid (`vincenty`). Vincenty's
bounded inverse does not converge for some near-antipodal pairs; it
returns `GeoError.NoConvergence` rather than silently switching models.

`bounds_around` uses the mean sphere and preserves date-line wrapping.
`geohash` accepts precision 1–12; the inverse returns a cell and its
center, not a purported exact source point.

Web Mercator is restricted to the square web-tile world (approximately
85.05113° either side of the equator). UTM uses WGS84, zones 1–60 with
Norway and Svalbard exceptions, 500 km false easting, and southern false
northing. It covers latitudes from 80°S to 84°N. The projected coordinates
are the standard truncated transverse Mercator series, suitable for
ordinary narrow-zone mapping, not a survey-grade claim around zone
extremities. Fixture round trips tolerate 2e-6 degrees in UTM and 1e-12
degrees in Web Mercator; comparison at the date line should account for
equivalent longitudes.

Verification: `carrot test packages/geo` checks the Flinders Peak–
Buninyong geodesic, a geohash control, date-line bounds, a Paris easting
and northing control, and cross-hemisphere projection round trips.
References: [Vincenty's inverse methods](https://geodesy.noaa.gov/PUBS_LIB/inverse.pdf),
[PROJ UTM parameters](https://proj.org/en/stable/operations/projections/utm.html),
[PROJ Web Mercator](https://proj.org/en/stable/operations/projections/webmerc.html).
