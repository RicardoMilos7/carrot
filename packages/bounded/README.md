# bounded

Range-checked integer newtypes for API boundaries, parameterized by const-generic inclusive bounds.

Each bounded type stores a single integer with no tag and no ABI overhead beyond its underlying scalar (`BoundedI32<MIN, MAX>.size == i32.size`). Construction validates the bounds once at the boundary:

- **Compile-time known values:** `checked_const(v)` in a `const` item (compile-time error `E0222` when out of range) or `exact<V>()` anywhere (compile-time error `E0226` when out of range).
- **Dynamic runtime values:** `try_new(v)` returns `Result<Self, RangeError>` carrying `{ value, min, max }`, and `clamp(v)` clamps to `[MIN, MAX]`.

```carrot
use bounded.{Percentage, RangeError}

fn set_volume(level: Percentage): i32 {
    level.get()
}

const DEFAULT_VOLUME: Percentage = Percentage.checked_const(75)

fn main() {
    println("default: {set_volume(DEFAULT_VOLUME)}%")
    match Percentage.try_new(120) {
        Result.Ok(p) => println("accepted: {p}"),
        Result.Err(err) => println("rejected: {err}"),
    }
}
```

## Types

- `BoundedI32<const MIN: i32, const MAX: i32>`
- `BoundedU32<const MIN: u32, const MAX: u32>`
- `BoundedI64<const MIN: i64, const MAX: i64>`
- `BoundedUsize<const MIN: usize, const MAX: usize>`
- `Percentage` (`BoundedI32<0, 100>`)
- `ChannelIndex<const N: usize>` (zero-based index in `0..N`)
- `RangeError` (`{ value: i128, min: i128, max: i128 }`)

See `spec/bounded-ints.md` for the design decision and non-goals.

Verification: `carrot test packages/bounded` runs the unit tests and doc examples; `tests/s3_bounded/` exercises boundary passing, runtime rejection, and compile-time rejection of out-of-range constants.
