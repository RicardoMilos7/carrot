#include "bodies.h"

void *malloc(size_t);
void free(void *);
void *memcpy(void *, const void *, size_t);

void solve_floor(Body *body);
void solve_pair(Body *a, Body *b, uint32_t i, uint32_t j, Contact contact, void *context);

struct World {
    Vec3 gravity;
    uint32_t len, capacity;
    Body bodies[];
};

World *world_new(Vec3 gravity, uint32_t capacity) {
    World *world = malloc(sizeof(World) + capacity * sizeof(Body));
    if (!world) return 0;
    world->gravity = gravity;
    world->len = 0;
    world->capacity = capacity;
    return world;
}

void world_free(World *world) { free(world); }

int32_t world_add(World *world, const Body *body) {
    if (world->len == world->capacity) return -1;
    world->bodies[world->len] = *body;
    return (int32_t)world->len++;
}

void world_step(World *world, float dt, Contact contact, void *context) {
    for (uint32_t i = 0; i < world->len; i++) {
        Body *b = &world->bodies[i];
        if (b->inverse_mass == 0) continue;
        b->velocity.x += world->gravity.x * dt;
        b->velocity.y += world->gravity.y * dt;
        b->velocity.z += world->gravity.z * dt;
        b->position.x += b->velocity.x * dt;
        b->position.y += b->velocity.y * dt;
        b->position.z += b->velocity.z * dt;
        solve_floor(b);
    }
    for (uint32_t i = 0; i < world->len; i++)
        for (uint32_t j = i + 1; j < world->len; j++)
            solve_pair(&world->bodies[i], &world->bodies[j], i, j, contact, context);
}

size_t world_read(const World *world, Body *out, size_t capacity) {
    size_t len = world->len < capacity ? world->len : capacity;
    memcpy(out, world->bodies, len * sizeof(Body));
    return len;
}
