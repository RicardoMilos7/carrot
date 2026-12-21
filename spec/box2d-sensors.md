# Box2D collision filtering and sensors (#1299)

Box and circle methods take optional `ShapeOptions` after the material.
The defaults retain ordinary solid shapes, category 1, all category bits
allowed, and no collision group override. A nonzero group shared by two
shapes overrides category masks: positive collides, negative rejects.

A sensor detects overlap without producing collision response or adding
mass. Sensors opt in to notifications. A visitor must also opt in with
`sensor_events: true`, and both shapes' filters must match. A world
returns enter and exit events in native order within each group from the
latest step. An event contains a live, world-scoped sensor and visitor ID.
Removal invalidates IDs immediately and drops any resulting native event
whose endpoint cannot be mapped to a live ID. The lookup uses native
index, world, and generation; no event aliases a reused slot.

`World.set_position` teleports the body, preserving rotation and velocity
and updating native broadphase bounds. It does not simulate the skipped
path. Use `set_velocity` and fixed-step simulation for ordinary motion.

The Linux example verifies real enter/exit events, filtering, visitor
opt-in, absence of solid collision response, and reused shapes against
Box2D 3.1.1. The native C ABI reference asserts sensor event layout
alongside the deterministic falling-box fixture.
