// Device-independent regression test for the native software presentation copy.
#include "radish_android_pixels.h"

#include <assert.h>

#define MAX_DIM 17u
#define MAX_PITCH (MAX_DIM + 5u)

static void scale(uint32_t w, uint32_t h, uint32_t cols, uint32_t rows) {
    uint8_t source[MAX_DIM * MAX_DIM * 4u];
    uint8_t destination[MAX_PITCH * MAX_DIM * 4u];
    const uint32_t pitch = cols + 5u;
    for (unsigned i = 0; i < sizeof(source); ++i) source[i] = (uint8_t)(i * 13u + i / 256u);
    memset(destination, 0xA7, sizeof(destination));
    assert(radish_android_copy_rgba(destination, cols, rows, pitch, source, w, h, w * 4u));
    for (uint32_t y = 0; y < rows; ++y) {
        for (uint32_t x = 0; x < cols; ++x) {
            size_t actual = (size_t)(y * pitch + x) * 4u;
            size_t expected = (size_t)((y * h / rows) * w + x * w / cols) * 4u;
            assert(memcmp(destination + actual, source + expected, 4) == 0);
        }
        for (uint32_t b = cols * 4u; b < pitch * 4u; ++b) {
            assert(destination[y * pitch * 4u + b] == 0xA7);
        }
    }
    for (unsigned i = rows * pitch * 4u; i < sizeof(destination); ++i) assert(destination[i] == 0xA7);
}

int main(void) {
    uint8_t bytes[8] = {0};
    assert(!radish_android_copy_rgba(NULL, 1, 1, 1, bytes, 1, 1, 4));
    assert(!radish_android_copy_rgba(bytes, 1, 1, 1, NULL, 1, 1, 4));
    assert(!radish_android_copy_rgba(bytes, 0, 1, 1, bytes, 1, 1, 4));
    assert(!radish_android_copy_rgba(bytes, 1, 0, 1, bytes, 1, 1, 4));
    assert(!radish_android_copy_rgba(bytes, 1, 1, 0, bytes, 1, 1, 4));
    assert(!radish_android_copy_rgba(bytes, 1, 1, 1, bytes, 1, 1, 3));
    assert(!radish_android_copy_rgba(bytes, 1, 1, 1, bytes, UINT32_MAX, 1, 4));
    assert(!radish_android_copy_rgba(bytes, 1, UINT32_MAX, UINT32_MAX, bytes, 1, 1, 4));
    for (uint32_t h = 1; h <= MAX_DIM; ++h) {
        for (uint32_t w = 1; w <= MAX_DIM; ++w) {
            for (uint32_t rows = 1; rows <= MAX_DIM; ++rows) {
                for (uint32_t cols = 1; cols <= MAX_DIM; ++cols) scale(w, h, cols, rows);
            }
        }
    }
    return 0;
}
