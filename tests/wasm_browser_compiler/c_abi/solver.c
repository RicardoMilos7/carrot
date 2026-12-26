#include "bodies.h"

void solve_floor(Body *body) {
    if (body->position.y < body->radius) {
        body->position.y = body->radius;
        if (body->velocity.y < 0) body->velocity.y *= -0.5f;
    }
}

void solve_pair(Body *a, Body *b, uint32_t i, uint32_t j, Contact contact, void *context) {
    float x = b->position.x - a->position.x, y = b->position.y - a->position.y, z = b->position.z - a->position.z;
    float reach = a->radius + b->radius, squared = x * x + y * y + z * z;
    float mass = a->inverse_mass + b->inverse_mass;
    if (squared >= reach * reach || squared == 0 || mass == 0) return;
    float distance = __builtin_sqrtf(squared), push = (reach - distance) / distance / mass;
    a->position.x -= x * push * a->inverse_mass;
    a->position.y -= y * push * a->inverse_mass;
    a->position.z -= z * push * a->inverse_mass;
    b->position.x += x * push * b->inverse_mass;
    b->position.y += y * push * b->inverse_mass;
    b->position.z += z * push * b->inverse_mass;
    // The bodies stop approaching each other.
    float nx = x / distance, ny = y / distance, nz = z / distance;
    float speed = (b->velocity.x - a->velocity.x) * nx + (b->velocity.y - a->velocity.y) * ny +
                  (b->velocity.z - a->velocity.z) * nz;
    if (speed < 0) {
        float impulse = speed / mass;
        a->velocity.x += nx * impulse * a->inverse_mass;
        a->velocity.y += ny * impulse * a->inverse_mass;
        a->velocity.z += nz * impulse * a->inverse_mass;
        b->velocity.x -= nx * impulse * b->inverse_mass;
        b->velocity.y -= ny * impulse * b->inverse_mass;
        b->velocity.z -= nz * impulse * b->inverse_mass;
    }
    contact(i, j, context);
}
