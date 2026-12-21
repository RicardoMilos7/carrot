// Exercise optional libFLAC through the exact bounded C bridge, no device.
#include "../bindings/bridge.h"
#include <assert.h>
#include <string.h>

int main(void) {
    const int16_t pcm[] = {0, 16384, -16384, 8192, -8192, 1, -1, 0};
    uint8_t expected[4096];
    size_t needed = 0;
    assert(cma_encode_flac_pcm16(pcm, 8, 1, 48000, expected, sizeof(expected), &needed) == 0);
    assert(needed > 42 && needed + 1 <= sizeof(expected));

    uint8_t actual[4096];
    memset(actual, 0xa5, sizeof(actual));
    size_t written = 1;
    // Force overflow both during header emission and during final frame emission.
    const size_t insufficient[] = {0, 4, needed - 1};
    for (size_t i = 0; i < sizeof(insufficient) / sizeof(*insufficient); ++i) {
        const size_t limit = insufficient[i];
        memset(actual, 0xa5, sizeof(actual));
        written = 1;
        const int32_t status = cma_encode_flac_pcm16(pcm, 8, 1, 48000, actual, limit, &written);
        assert(strcmp(cma_error_name(status), "MA_OUT_OF_RANGE") == 0 && written == 0);
        for (size_t j = limit; j < sizeof(actual); ++j) assert(actual[j] == 0xa5);
    }
    memset(actual, 0xa5, sizeof(actual));
    assert(cma_encode_flac_pcm16(pcm, 8, 1, 48000, actual, needed, &written) == 0);
    assert(written == needed && memcmp(actual, expected, needed) == 0);
    for (size_t j = needed; j < sizeof(actual); ++j) assert(actual[j] == 0xa5);
    return 0;
}
