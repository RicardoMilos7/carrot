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
    assert_eq(hourly.next_after(0, &TimeZone.utc())?, 3600)?
    Result.Ok(())
}
```

Search returns UTC Unix seconds strictly after the supplied instant, using the
explicit zone's civil time. Missing spring-forward times are skipped;
fall-back occurrences run at both corresponding instants. Search is bounded
to ten years and at most 4,096 requested results. A `JobSchedule` exposes its
next deadline. Call `take_due` or `spawn_due` with a caller-provided clock;
one missed batch is coalesced, and the caller is responsible for waking and
retaining or joining spawned tasks.

Run `carrot test packages/cron` for timestamp, rejection, and fake-clock fixtures.
