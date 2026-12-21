# units

Type-checked SI quantities for length, time, mass and their derived
dimensions. Three signed const parameters carry the length, time and mass
exponents; no tag is stored in each value. The representation is one
`f64` in coherent SI units. Addition, subtraction and comparisons require
identical dimensions. `product` and `quotient` add and subtract exponents
because Carrot's operator interfaces require operands of the same type.

```carrot
use units.{Speed, kilometers, minutes, quotient}
fn main() {
    let speed: Speed = quotient(kilometers(3.0), minutes(5.0))
    println(format("{}", speed))
}
```

`Length.parse`, `Time.parse`, and the other quantity parse methods accept
canonical SI spellings. `parse_length`, `parse_time` and `parse_mass` also
accept km, min and g. Numbers and suffixes are separated by a space. The
parser rejects nonfinite and out-of-range values; direct construction and
arithmetic follow IEEE binary64, including its rounding and exceptional
values. Only SI units and the documented convenience scales are shipped.

Use `as_meters` or `as_kilometers`, `as_seconds` or `as_minutes`,
and `as_kilograms` or `as_grams` to choose an output unit without losing
the dimension on the original quantity. `as_si()` keeps the coherent base
scale for any dimension.

Verification: `carrot test packages/units` runs known conversions, derived
dimensions and format/parse failures. The conformance fixture
`tests/s3_units/mixed_dimensions.ct` requires E0003 for incompatible
arithmetic and comparison.
