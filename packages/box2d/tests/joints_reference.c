/* Compile against the Box2D v3.1.1 public header and the native test library. */
#include <assert.h>
#include <stdio.h>
#include <box2d/box2d.h>

static b2BodyId body(b2WorldId world, b2BodyType type, float x, float y) {
    b2BodyDef def = b2DefaultBodyDef();
    def.type = type;
    def.position = (b2Vec2){x, y};
    return b2CreateBody(world, &def);
}

static b2ShapeId circle(b2BodyId owner, uint64_t category, uint64_t mask) {
    b2ShapeDef def = b2DefaultShapeDef();
    def.filter.categoryBits = category;
    def.filter.maskBits = mask;
    b2Circle circle = {{0.0f, 0.0f}, 0.25f};
    return b2CreateCircleShape(owner, &def, &circle);
}

int main(void) {
    int baseline = b2GetByteCount();
    b2WorldDef def = b2DefaultWorldDef();
    def.gravity = (b2Vec2){0.0f, 0.0f};
    def.workerCount = 1;
    b2WorldId world = b2CreateWorld(&def);

    b2RevoluteJointDef hinge = b2DefaultRevoluteJointDef();
    hinge.bodyIdA = body(world, b2_staticBody, 0.0f, 0.0f);
    hinge.bodyIdB = body(world, b2_dynamicBody, 0.0f, 0.0f);
    b2ShapeDef shape_def = b2DefaultShapeDef();
    b2Polygon blade = b2MakeBox(0.5f, 0.125f);
    b2CreatePolygonShape(hinge.bodyIdB, &shape_def, &blade);
    hinge.enableLimit = true;
    hinge.lowerAngle = -0.75f;
    hinge.upperAngle = 0.5f;
    hinge.enableMotor = true;
    hinge.motorSpeed = -2.0f;
    hinge.maxMotorTorque = 20.0f;
    b2JointId pivot = b2CreateRevoluteJoint(world, &hinge);

    b2PrismaticJointDef slide = b2DefaultPrismaticJointDef();
    slide.bodyIdA = body(world, b2_staticBody, 0.0f, 4.0f);
    slide.bodyIdB = body(world, b2_dynamicBody, 0.0f, 4.0f);
    circle(slide.bodyIdB, UINT64_C(1), UINT64_MAX);
    slide.localAxisA = (b2Vec2){3.0f, 0.0f};
    slide.enableLimit = true;
    slide.lowerTranslation = -0.5f;
    slide.upperTranslation = 1.25f;
    slide.enableMotor = true;
    slide.motorSpeed = 2.0f;
    slide.maxMotorForce = 50.0f;
    b2JointId sled = b2CreatePrismaticJoint(world, &slide);

    b2ShapeId near = circle(body(world, b2_staticBody, 0.0f, 8.0f), UINT64_C(2), UINT64_C(1));
    b2ShapeId far = circle(body(world, b2_staticBody, 2.0f, 8.0f), UINT64_C(4), UINT64_C(8));
    for (int i = 0; i < 80; ++i) {
        b2World_Step(world, 1.0f / 60.0f, 4);
    }
    b2Vec2 origin = {-2.0f, 8.0f};
    b2Vec2 motion = {8.0f, 0.0f};
    b2RayResult ordinary = b2World_CastRayClosest(world, origin, motion, b2DefaultQueryFilter());
    b2RayResult blocked = b2World_CastRayClosest(world, origin, motion, (b2QueryFilter){1, 4});
    b2RayResult filtered = b2World_CastRayClosest(world, origin, motion, (b2QueryFilter){8, 4});
    assert(ordinary.hit && B2_ID_EQUALS(ordinary.shapeId, near));
    assert(!blocked.hit);
    assert(filtered.hit && B2_ID_EQUALS(filtered.shapeId, far));

    printf("%.8f %.8f %.8f %.8f\n", (double)b2RevoluteJoint_GetAngle(pivot),
           (double)b2PrismaticJoint_GetTranslation(sled), (double)ordinary.fraction, (double)filtered.fraction);
    b2DestroyWorld(world);
    return b2GetByteCount() != baseline;
}
