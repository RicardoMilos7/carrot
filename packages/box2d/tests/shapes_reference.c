#include <stdio.h>
#include <stdlib.h>

#include <box2d/box2d.h>

static void emit_ray(b2WorldId world, b2ShapeId expected, b2Vec2 from, b2Vec2 translation, uint64_t mask)
{
    b2QueryFilter filter = b2DefaultQueryFilter();
    filter.maskBits = mask;
    b2RayResult ray = b2World_CastRayClosest(world, from, translation, filter);
    if (!ray.hit || !B2_ID_EQUALS(ray.shapeId, expected))
        exit(EXIT_FAILURE);
    printf("%.9g %.9g %.9g %.9g %.9g\n", (double)ray.fraction, (double)ray.point.x,
           (double)ray.point.y, (double)ray.normal.x, (double)ray.normal.y);
}

int main(void)
{
    int baseline = b2GetByteCount();
    b2WorldDef world_def = b2DefaultWorldDef();
    world_def.gravity = (b2Vec2){ 0.0f, -10.0f };
    world_def.workerCount = 1;
    b2WorldId world = b2CreateWorld(&world_def);

    b2BodyDef body_def = b2DefaultBodyDef();
    b2BodyId floor = b2CreateBody(world, &body_def);
    b2ShapeDef shape_def = b2DefaultShapeDef();
    shape_def.enableContactEvents = true;
    shape_def.filter.categoryBits = 2;
    b2Segment floor_segment = { { -3.0f, 0.0f }, { 3.0f, 0.0f } };
    b2ShapeId floor_shape = b2CreateSegmentShape(floor, &shape_def, &floor_segment);

    body_def.position = (b2Vec2){ 8.0f, 1.0f };
    b2BodyId wedge = b2CreateBody(world, &body_def);
    /* Unordered vertices, one interior point and one duplicate. */
    b2Vec2 points[] = { { 1.0f, 2.0f }, { 0.0f, 0.25f }, { -1.0f, 0.0f },
                        { 1.0f, 0.0f }, { 1.0f, 0.0f } };
    b2Hull hull = b2ComputeHull(points, (int)(sizeof(points) / sizeof(*points)));
    if (!b2ValidateHull(&hull))
        return EXIT_FAILURE;
    b2Polygon polygon = b2MakePolygon(&hull, 0.1f);
    shape_def.filter.categoryBits = 4;
    b2ShapeId wedge_shape = b2CreatePolygonShape(wedge, &shape_def, &polygon);

    body_def.type = b2_dynamicBody;
    body_def.position = (b2Vec2){ 0.0f, 3.0f };
    b2BodyId player = b2CreateBody(world, &body_def);
    b2Capsule capsule = { { 0.0f, -0.5f }, { 0.0f, 0.5f }, 0.25f };
    shape_def.filter.categoryBits = 8;
    b2ShapeId player_shape = b2CreateCapsuleShape(player, &shape_def, &capsule);

    emit_ray(world, floor_shape, (b2Vec2){ 1.0f, 2.0f }, (b2Vec2){ 0.0f, -4.0f }, 2);
    emit_ray(world, floor_shape, (b2Vec2){ 1.0f, -2.0f }, (b2Vec2){ 0.0f, 4.0f }, 2);
    emit_ray(world, wedge_shape, (b2Vec2){ 8.0f, 4.0f }, (b2Vec2){ 0.0f, -4.0f }, 4);
    emit_ray(world, player_shape, (b2Vec2){ -2.0f, 3.0f }, (b2Vec2){ 4.0f, 0.0f }, 8);

    bool contact = false;
    for (int step = 0; step < 180; ++step) {
        b2World_Step(world, 1.0f / 60.0f, 4);
        b2ContactEvents events = b2World_GetContactEvents(world);
        for (int i = 0; i < events.beginCount; ++i) {
            b2ContactBeginTouchEvent event = events.beginEvents[i];
            if ((B2_ID_EQUALS(event.shapeIdA, floor_shape) && B2_ID_EQUALS(event.shapeIdB, player_shape)) ||
                (B2_ID_EQUALS(event.shapeIdA, player_shape) && B2_ID_EQUALS(event.shapeIdB, floor_shape)))
                contact = true;
        }
    }
    b2Vec2 end = b2Body_GetPosition(player);
    printf("%.9g %.9g\n", (double)end.x, (double)end.y);

    b2DestroyWorld(world);
    return contact && b2GetByteCount() == baseline ? EXIT_SUCCESS : EXIT_FAILURE;
}
