#ifndef RADISH_ANDROID_PIXELS_H
#define RADISH_ANDROID_PIXELS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* Copy a tightly packed RGBA8 frame into the Android buffer. The runtime
 * can reduce its backing density under the frame budget, in which case
 * scale to the surface without allocating another frame. No row padding
 * is touched. Caller supplies valid readable/writable regions matching
 * the checked dimensions and strides. */
static inline bool radish_android_copy_rgba(
    uint8_t *target, uint32_t cols, uint32_t rows, uint32_t target_pitch_pixels,
    const uint8_t *rgba, uint32_t width, uint32_t height, uint32_t stride) {
    if (!target || !rgba || !cols || !rows || !width || !height ||
        width > UINT32_MAX / 4u || stride != width * 4u ||
        (size_t)stride > SIZE_MAX / height || target_pitch_pixels < cols ||
        (size_t)target_pitch_pixels > SIZE_MAX / 4u / rows) return false;
    size_t pitch = (size_t)target_pitch_pixels * 4u;
    uint32_t step = width / cols, extra = width % cols;
    for (uint32_t row = 0; row < rows; ++row) {
        uint32_t src_row = (uint32_t)((uint64_t)row * height / rows);
        const uint8_t *src = rgba + (size_t)src_row * stride;
        uint8_t *out = target + (size_t)row * pitch;
        if (cols == width) {
            memcpy(out, src, stride);
        } else {
            // Fixed ratio, without a division per output pixel.
            uint32_t x = 0;
            uint64_t error = 0;
            for (uint32_t col = 0; col < cols; ++col) {
                memcpy(out + (size_t)col * 4u, src + (size_t)x * 4u, 4);
                x += step;
                error += extra;
                if (error >= cols) {
                    ++x;
                    error -= cols;
                }
            }
        }
    }
    return true;
}
#endif
