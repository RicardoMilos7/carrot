// The C half of abi.ct: every way a value crosses the wasm32 C ABI.
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>

typedef struct { float x; } One;
typedef struct { double v[1]; } Nested;
typedef struct { int32_t a; } Whole;
typedef struct { float x, y, z; } Vec3;
typedef struct { uint8_t tag; int64_t n; } Mixed;

One one_twice(One v) { v.x *= 2; return v; }
Nested nested_half(Nested v) { v.v[0] /= 2; return v; }
Whole whole_next(Whole v) { v.a += 1; return v; }
Vec3 vec_add(Vec3 a, Vec3 b) { Vec3 r = {a.x + b.x, a.y + b.y, a.z + b.z}; return r; }
Mixed mixed_step(Mixed v, int64_t by) { v.tag += 1; v.n += by; return v; }

// The caller widens small integers, and these read all 32 bits.
int64_t widen(int8_t a, uint8_t b, int16_t c, uint16_t d) { return (int64_t)a * 1000000000 + b * 1000000 + c + d; }
int8_t negative(int32_t v) { return (int8_t)v; }
uint64_t big(uint64_t a, double b, float c) { return a + (uint64_t)(b * c); }

void vec_scale(Vec3 *v, float by) { v->x *= by; v->y *= by; v->z *= by; }
int32_t sum(const int32_t *values, size_t len) {
    int32_t total = 0;
    for (size_t i = 0; i < len; i++) total += values[i];
    return total;
}
void reverse(uint8_t *bytes, size_t len) {
    for (size_t i = 0; i < len / 2; i++) {
        uint8_t b = bytes[i];
        bytes[i] = bytes[len - 1 - i];
        bytes[len - 1 - i] = b;
    }
}

int32_t add_all(int32_t count, ...) {
    va_list list;
    va_start(list, count);
    int32_t total = 0;
    for (int32_t i = 0; i < count; i++) total += va_arg(list, int32_t);
    va_end(list);
    return total;
}

// A callback by pointer, and a Carrot function called by name.
Vec3 map_vec(Vec3 v, float (*f)(float, void *), void *context) {
    Vec3 r = {f(v.x, context), f(v.y, context), f(v.z, context)};
    return r;
}
extern int32_t carrot_side(Vec3 v, int8_t small);
int32_t call_back(int8_t small) { Vec3 v = {1, 2, 3}; return carrot_side(v, small); }

// Initialized, zeroed, and constant data, and a function-pointer table.
static int32_t counter = 40;
static int32_t zeroed[64];
int32_t next(void) { zeroed[counter % 64]++; return ++counter + zeroed[0]; }
static int32_t inc(int32_t v) { return v + 1; }
static int32_t dec(int32_t v) { return v - 1; }
int32_t (*const table[2])(int32_t) = {inc, dec};
int32_t dispatch(int32_t which, int32_t v) { return table[which & 1](v); }
const char *greeting(void) { return "from C"; }
