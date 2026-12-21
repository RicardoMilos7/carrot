# geo

Validated latitude/longitude angles and geographic utilities in degrees
and meters. Constructors return `GeoError.Coordinate`, not a clamped
coordinate. `distance(a, b)` uses the WGS84 ellipsoid by default. Choose
`model: EarthModel.MeanSphere` for the haversine approximation (radius
6,371,008.8 m). The explicit `vincenty` and `haversine` functions remain
available. Vincenty's bounded inverse returns `GeoError.NoConvergence`
for some near-antipodal pairs instead of silently switching models.

`bounds_around` uses the mean sphere and preserves date-line wrapping.
Closed bounds treat +180° and −180° as the same longitude.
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
equivalent longitudes. To compare nearby points on opposite sides of a
zone boundary, call `utm_in_zone(point, zone)` for both. It limits the
wrapped longitude offset to 6° from the chosen central meridian and
requires an easting of 100–900 km so the result remains in the inverse's
input domain. Compare positions in the same hemisphere as well as zone,
since the southern grid uses false northing.

Verification: `carrot test packages/geo` checks the Flinders Peak–
Buninyong geodesic, three long-range city/airport controls (including the
[GeographicLib JFK–LHR example](https://geographiclib.sourceforge.io/html/python/examples.html)),
a geohash control, date-line bounds, a Paris easting and northing control,
and cross-hemisphere projection round trips. The three long-range reference
distances come from PROJ's WGS84 `geod_inverse` and use a 0.02 m tolerance.
References: [Vincenty's inverse methods](https://geodesy.noaa.gov/PUBS_LIB/inverse.pdf),
[PROJ UTM parameters](https://proj.org/en/stable/operations/projections/utm.html),
[PROJ Web Mercator](https://proj.org/en/stable/operations/projections/webmerc.html).
