/* Independent Box2D v3.1.1 fixture: a moving circle impacts a stationary wall. */
#include <assert.h>
#include <stdio.h>
#include <box2d/box2d.h>

int main(void) {
    int baseline = b2GetByteCount();
    b2WorldDef world_def = b2DefaultWorldDef();
    world_def.gravity = (b2Vec2){0.0f, 0.0f};
    world_def.workerCount = 1;
    b2WorldId world = b2CreateWorld(&world_def);
    b2World_SetHitEventThreshold(world, 3.0f);

    b2BodyDef wall_def = b2DefaultBodyDef();
    wall_def.position = (b2Vec2){4.0f, 0.0f};
    b2BodyId wall = b2CreateBody(world, &wall_def);
    b2BodyDef ball_def = b2DefaultBodyDef();
    ball_def.type = b2_dynamicBody;
    b2BodyId ball = b2CreateBody(world, &ball_def);
    b2ShapeDef shape_def = b2DefaultShapeDef();
    b2Polygon solid = b2MakeBox(0.5f, 2.0f);
    b2ShapeId wall_shape = b2CreatePolygonShape(wall, &shape_def, &solid);
    b2Circle circle = {{0.0f, 0.0f}, 0.25f};
    b2ShapeId ball_shape = b2CreateCircleShape(ball, &shape_def, &circle);
    b2Shape_EnableHitEvents(ball_shape, true);
    b2Body_SetLinearVelocity(ball, (b2Vec2){10.0f, 0.0f});

    bool seen = false;
    for (int step = 1; step <= 60; ++step) {
        b2World_Step(world, 1.0f / 60.0f, 4);
        b2ContactEvents events = b2World_GetContactEvents(world);
        if (events.hitCount != 0) {
            assert(events.hitCount == 1);
            b2ContactHitEvent hit = events.hitEvents[0];
            bool wall_first = B2_ID_EQUALS(hit.shapeIdA, wall_shape);
            if (wall_first) {
                assert(B2_ID_EQUALS(hit.shapeIdB, ball_shape));
            } else {
                assert(B2_ID_EQUALS(hit.shapeIdA, ball_shape) && B2_ID_EQUALS(hit.shapeIdB, wall_shape));
            }
            printf("%d %d %.8f %.8f %.8f %.8f %.8f\n", step, wall_first,
                   (double)hit.point.x, (double)hit.point.y, (double)hit.normal.x,
                   (double)hit.normal.y, (double)hit.approachSpeed);
            seen = true;
            break;
        }
    }

    assert(seen);
    b2DestroyWorld(world);
    return b2GetByteCount() != baseline;
}
