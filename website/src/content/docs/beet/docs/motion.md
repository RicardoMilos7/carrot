---
title: Animations and spinners
description: Deterministic easing animations, spring physics, color transitions, spinners, throbbers, and reduced-motion support.
---

All motion primitives in Beet are pure functions of caller-supplied `Duration` deltas—nothing reads a wall clock behind
your back, so tests with a fake clock are exact and idle apps schedule zero redraws.

## `Animation`, `ColorTransition`, and `Spring`

- `Animation` interpolates numbers along `Easing` curves (`Linear`, `EaseIn`, `EaseOut`, `EaseInOut`, `Back`, `Bounce`).
  `advance(delta)` returns `true` only while active, and long dropped frames clamp cleanly to the target.
- `ColorTransition` smoothly blends RGB `Color` values over time.
- `Spring` runs a sub-stepped spring-damper simulation (`stiffness`, `damping`) that settles naturally when retargeted.

```carrot
use std.time.Duration
use beet.{Animation, Color, ColorTransition, Easing, MotionPreference, Spring}

test "animations, color fades, springs, and reduced motion" {
    let mut slide = Animation.new(0.0, 20.0, Duration.from_millis(100)).easing(Easing.Linear)
    assert(slide.advance(Duration.from_millis(50)))?
    assert(slide.value() == 10.0)?
    assert(slide.advance(Duration.from_millis(50)))?
    assert(!slide.advance(Duration.from_millis(16)))?

    let mut fade = ColorTransition.new(Color.Rgb(0, 0, 0), Color.Rgb(100, 200, 50), Duration.from_millis(100))
        .easing(Easing.Linear)
    let _ = fade.advance(Duration.from_millis(50))
    assert_eq(fade.color(), Color.Rgb(50, 100, 25))?

    let snap = Animation.new(0.0, 100.0, Duration.from_secs(1)).with_preference(MotionPreference.Reduced)
    assert(!snap.is_active())?
    assert(snap.value() == 100.0)?

    let mut spring = Spring.new(0.0, 10.0)
    spring.finish()
    assert(!spring.is_active())?
}
```

## Spinners, throbbers, and reduced motion

`MotionPreference.detect()` respects `REDUCED_MOTION` and `NO_MOTION`. Pass `.reduced_motion(true)` to `Spinner` or
`Throbber` to display a calm static symbol instead of continuous animation frames.
