/*
 * Portable tests for the iOS host boundaries (no Apple SDK required).
 * cc -std=c11 -Wall -Wextra -Werror -I../src/mobile/ios check_ios_host_helpers.c -lm -o check && ./check
 */
#include "frame_checks.h"

#include <assert.h>

int main(void) {
    const uint8_t byte = 0;
    assert(radish_ios_frame_valid(&byte, 1170, 2532, 4680));
    assert(radish_ios_frame_valid(&byte, 8192, 1024, 32768));
    assert(!radish_ios_frame_valid(&byte, 8192, 1025, 32768));
    assert(!radish_ios_frame_valid(&byte, UINT32_MAX, UINT32_MAX, 0));
    assert(!radish_ios_frame_valid(&byte, 0, 1, 0));
    assert(!radish_ios_frame_valid(&byte, 1, 0, 4));
    assert(!radish_ios_frame_valid(&byte, 1, 1, 5));
    assert(!radish_ios_frame_valid(0, 1, 1, 4));
    assert(radish_ios_scroll_delta(3.125) == 3125);
    assert(radish_ios_scroll_delta(-3.125) == -3125);
    assert(radish_ios_scroll_delta(NAN) == 0);
    assert(radish_ios_scroll_delta(INFINITY) == 0);
    assert(radish_ios_scroll_delta(1e40) == INT32_MAX);
    assert(radish_ios_scroll_delta(-1e40) == INT32_MIN);
    return 0;
}
