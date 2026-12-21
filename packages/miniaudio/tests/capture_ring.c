// Tests the exact C producer/consumer without opening an OS input device.
#include "../native/bridge.c"
#include <assert.h>

int main(void) {
    cma_capture capture = {0};
    capture.channels = 2;
    atomic_init(&capture.dropped, 0);
    assert(ma_pcm_rb_init(ma_format_f32, 2, 4, NULL, NULL, &capture.ring) == MA_SUCCESS);
    const float initial[] = {1, -1, 2, -2, 3, -3};
    cma_capture_write(&capture, initial, 3);
    float read[8];
    uint32_t frames = 0;
    assert(cma_capture_read(&capture, read, 2, &frames) == MA_SUCCESS);
    assert(frames == 2 && read[0] == 1 && read[1] == -1 && read[2] == 2 && read[3] == -2);

    const float wrap[] = {4, -4, 5, -5, 6, -6, 7, -7, 8, -8};
    cma_capture_write(&capture, wrap, 5);
    assert(cma_capture_dropped(&capture) == 2);
    assert(cma_capture_read(&capture, read, 4, &frames) == MA_SUCCESS);
    assert(frames == 4 && read[0] == 3 && read[1] == -3 && read[2] == 4 && read[3] == -4);
    assert(read[4] == 5 && read[5] == -5 && read[6] == 6 && read[7] == -6);
    assert(cma_capture_read(&capture, read, 4, &frames) == MA_SUCCESS);
    assert(frames == 0);
    cma_capture_write(&capture, NULL, 3);
    assert(cma_capture_dropped(&capture) == 5);
    assert(cma_capture_read(&capture, NULL, 0, &frames) == MA_SUCCESS && frames == 0);
    assert(cma_capture_read(&capture, NULL, 1, &frames) == MA_INVALID_ARGS);
    ma_pcm_rb_uninit(&capture.ring);
    return 0;
}
