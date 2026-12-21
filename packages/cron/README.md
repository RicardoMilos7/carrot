# Cron and scheduling

Parse five-field cron or put seconds first in a six-field expression. Lists,
inclusive ranges, steps, and case-insensitive English month and weekday names
are accepted. Sunday is 0 or 7. If both day-of-month and weekday are explicitly
restricted they are combined with OR; a raw wildcard leaves the other field
in control.

```carrot
use cron.Cron
use datetime.TimeZone

fn main(): Result<()> {
    let hourly = Cron.parse("0 * * * *")?
    assert_eq(hourly.next_after(0, &TimeZone.utc())?, 3600)
    Result.Ok(())
}
```

Search returns UTC Unix seconds strictly after the supplied instant, using the
explicit zone's civil time. Missing spring-forward times are skipped;
a repeated wall time runs at every corresponding UTC instant. Search follows
exact zone transitions, including custom TZif changes less than a minute apart,
and skips disallowed months. Each occurrence search is bounded to 3,662 days;
request at most 4,096 results. A `JobSchedule` exposes its
next deadline. Call `take_due` or `spawn_due` with a caller-provided clock;
one missed batch is coalesced, and the caller is responsible for waking and
retaining or joining spawned tasks.

Run `carrot test packages/cron` for timestamp, rejection, and fake-clock fixtures.
The generated `src/fixtures/brief-cycle.tzif` models a transition at Unix second
5,400 from UTC to UTC+1, then back at second 5,480. Its repeated 02:30 appears
first at 5,400 and again at 9,000.

## Reproduce the gap-search benchmark

Run `carrot run --release benches/cron/offset_search.ct` from the repository root.
It times 1,000 lookups for an every-second schedule in a skipped spring-forward
hour. Both versions first run at 02:00 the following day. On one Linux x86-64
host, alternating ten native runs under Carrot 0.11.0 yielded a median of
1.83 seconds with sampled offsets and 0.42 milliseconds with exact spans.
This deliberately worst-case fixture measures schedule lookup, not compilation
or ordinary cron throughput.
