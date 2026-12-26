// A small freestanding rigid-body library, the shape of a physics engine's C wrapper: an opaque world, plain
// records, buffers the caller owns, a contact callback, and memory from the program's allocator.
#include <stddef.h>
#include <stdint.h>

typedef struct { float x, y, z; } Vec3;
typedef struct { Vec3 position, velocity; float radius, inverse_mass; } Body;
typedef struct World World;
typedef void (*Contact)(uint32_t a, uint32_t b, void *context);

World *world_new(Vec3 gravity, uint32_t capacity);
void world_free(World *world);
int32_t world_add(World *world, const Body *body);
void world_step(World *world, float dt, Contact contact, void *context);
size_t world_read(const World *world, Body *out, size_t capacity);
