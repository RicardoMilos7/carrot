#ifndef RADISH_IOS_FRAME_CHECKS_H
#define RADISH_IOS_FRAME_CHECKS_H

#include <math.h>
#include <stdbool.h>
#include <stdint.h>

// Validate the runtime's borrowed RGBA8 buffer before calculating a byte
// count or handing it to UIKit/Metal. The host can scale a reduced-DPR frame.
static inline bool radish_ios_frame_valid(const uint8_t *rgba, uint32_t width,
                                          uint32_t height, uint32_t stride) {
    return rgba && width > 0 && height > 0 && width <= 8192 && height <= 8192
        && width * height <= 8388608 && stride == width * 4;
}

// The common bridge takes thousandths of a logical point, not device pixels.
static inline int32_t radish_ios_scroll_delta(double points) {
    if (!isfinite(points)) return 0;
    if (points >= (double)INT32_MAX / 1000.0) return INT32_MAX;
    if (points <= (double)INT32_MIN / 1000.0) return INT32_MIN;
    return (int32_t)round(points * 1000.0);
}

#endif
