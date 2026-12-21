#include <stddef.h>
#include <stdio.h>
#include <box2d/box2d.h>
_Static_assert(sizeof(b2Vec2) == 8, "vector");
_Static_assert(offsetof(b2Vec2, y) == 4, "vector y");
_Static_assert(sizeof(b2BodyId) == 8, "body id");
_Static_assert(sizeof(b2ShapeId) == 8, "shape id");
_Static_assert(offsetof(b2ShapeId, generation) == 6, "shape generation");
_Static_assert(sizeof(b2JointId) == 8, "joint id");
_Static_assert(sizeof(b2WorldId) == 4, "world id");
_Static_assert(sizeof(b2WorldDef) == 96, "world definition");
_Static_assert(offsetof(b2WorldDef, enqueueTask) == 56, "enqueueTask offset");
_Static_assert(sizeof(b2BodyDef) == 80, "body definition");
_Static_assert(sizeof(b2ShapeDef) == 80, "shape definition");
_Static_assert(offsetof(b2ShapeDef, filter) == 40, "shape collision filter");
_Static_assert(sizeof(b2DistanceJointDef) == 96, "distance joint definition");
_Static_assert(offsetof(b2DistanceJointDef, length) == 32, "joint length");
_Static_assert(sizeof(b2RayResult) == 40, "ray result");
_Static_assert(offsetof(b2RayResult, hit) == 36, "ray hits");
_Static_assert(sizeof(b2ContactEvents) == 40, "contact events");
_Static_assert(offsetof(b2ContactEvents, beginCount) == 24, "contact begin count");
_Static_assert(sizeof(b2SensorEvents) == 24, "sensor events");
_Static_assert(offsetof(b2SensorEvents, beginCount) == 16, "sensor begin count");
_Static_assert(sizeof(b2SensorBeginTouchEvent) == 16, "sensor begin event");
int main(void) {
    int baseline = b2GetByteCount();
    b2WorldDef world_def = b2DefaultWorldDef();
    world_def.gravity = (b2Vec2){0.0f, -10.0f};
    world_def.workerCount = 1;
    b2WorldId world = b2CreateWorld(&world_def);
    b2BodyDef ground_def = b2DefaultBodyDef();
    ground_def.position = (b2Vec2){0.0f, -0.5f};
    b2BodyId ground = b2CreateBody(world, &ground_def);
    b2ShapeDef shape_def = b2DefaultShapeDef();
    shape_def.density = 1.0f;
    shape_def.material.friction = 0.6f;
    shape_def.enableContactEvents = true;
    b2Polygon base = b2MakeBox(5.0f, 0.5f);
    b2CreatePolygonShape(ground, &shape_def, &base);
    b2BodyDef falling_def = b2DefaultBodyDef();
    falling_def.position = (b2Vec2){0.0f, 4.0f};
    falling_def.type = b2_dynamicBody;
    b2BodyId falling = b2CreateBody(world, &falling_def);
    b2Polygon square = b2MakeBox(0.5f, 0.5f);
    b2CreatePolygonShape(falling, &shape_def, &square);
    int saw_contact = 0;
    for (int i = 0; i < 180; ++i) {
        b2World_Step(world, 1.0f / 60.0f, 4);
        saw_contact |= b2World_GetContactEvents(world).beginCount > 0;
    }
    b2Vec2 final = b2Body_GetPosition(falling);
    printf("%.8f %.8f %d\n", (double)final.x, (double)final.y, saw_contact);
    b2DestroyWorld(world);
    return b2GetByteCount() != baseline;
}
