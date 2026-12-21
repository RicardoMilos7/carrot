// Exercise the exact native streaming queue and callback without a device.
#include "../native/bridge.c"
#include <assert.h>

// Compare varied read/write sizes against a shifting FIFO model that does
// not share the ring's cursor or wraparound arithmetic.
static void check_model(uint32_t capacity) {
    cma_stream stream = {0};
    stream.channels = 2;
    atomic_init(&stream.underrun, 0);
    assert(ma_pcm_rb_init(ma_format_f32, 2, capacity, NULL, NULL, &stream.ring) == MA_SUCCESS);
    float model[2 * 17];
    size_t model_frames = 0;
    uint64_t expected_underrun = 0;
    uint32_t seq = 42;

    for (unsigned round = 1; round <= 2000; ++round) {
        float samples[2 * 27];
        seq = seq * 1664525u + 1013904223u;
        uint32_t offer = (seq >> 16) % 28;
        for (size_t i = 0; i < offer * 2; ++i) samples[i] = (float)(round * 64 + i);
        uint32_t accepted = 0;
        assert(cma_stream_write(&stream, samples, offer, &accepted) == MA_SUCCESS);
        size_t free_frames = capacity - model_frames;
        assert(accepted == (offer < free_frames ? offer : free_frames));
        for (size_t i = 0; i < accepted * 2; ++i) model[model_frames * 2 + i] = samples[i];
        model_frames += accepted;
        assert(cma_stream_queued(&stream) == model_frames);

        seq = seq * 1664525u + 1013904223u;
        uint32_t demand = (seq >> 16) % 28;
        for (size_t i = 0; i < 2 * 27; ++i) samples[i] = -1;
        size_t provided = demand < model_frames ? demand : model_frames;
        cma_stream_render(&stream, samples, demand);
        for (size_t i = 0; i < provided * 2; ++i) assert(samples[i] == model[i]);
        for (size_t i = provided * 2; i < demand * 2; ++i) assert(samples[i] == 0);
        for (size_t i = demand * 2; i < 2 * 27; ++i) assert(samples[i] == -1);
        model_frames -= provided;
        for (size_t i = 0; i < model_frames * 2; ++i) model[i] = model[provided * 2 + i];
        expected_underrun += demand - provided;
        assert(cma_stream_queued(&stream) == model_frames);
        assert(cma_stream_underrun(&stream) == expected_underrun);
    }
    ma_pcm_rb_uninit(&stream.ring);
}

int main(void) {
    cma_stream stream = {0};
    stream.channels = 2;
    atomic_init(&stream.underrun, 0);
    assert(ma_pcm_rb_init(ma_format_f32, 2, 4, NULL, NULL, &stream.ring) == MA_SUCCESS);

    const float first[] = {1, -1, 2, -2, 3, -3};
    uint32_t written = 99;
    assert(cma_stream_write(&stream, NULL, 0, &written) == MA_SUCCESS && written == 0);
    assert(cma_stream_write(&stream, NULL, 1, &written) == MA_INVALID_ARGS && written == 0);
    assert(cma_stream_write(&stream, first, 3, &written) == MA_SUCCESS && written == 3);
    assert(cma_stream_queued(&stream) == 3);
    float output[12] = {0};
    ma_device fake = {0};
    fake.pUserData = &stream;
    cma_stream_callback(&fake, output, NULL, 2);
    assert(output[0] == 1 && output[1] == -1 && output[2] == 2 && output[3] == -2);
    assert(cma_stream_queued(&stream) == 1 && cma_stream_underrun(&stream) == 0);

    const float second[] = {4, -4, 5, -5, 6, -6, 7, -7, 8, -8};
    assert(cma_stream_write(&stream, second, 5, &written) == MA_SUCCESS && written == 3);
    assert(cma_stream_write(&stream, second + 6, 2, &written) == MA_SUCCESS && written == 0);
    assert(cma_stream_queued(&stream) == 4);
    for (size_t i = 0; i < 12; ++i) output[i] = 99;
    cma_stream_callback(&fake, output, NULL, 5);
    for (size_t frame = 0; frame < 4; ++frame) {
        assert(output[frame * 2] == (float)(frame + 3));
        assert(output[frame * 2 + 1] == -(float)(frame + 3));
    }
    assert(output[8] == 0 && output[9] == 0 && output[10] == 99 && output[11] == 99);
    assert(cma_stream_queued(&stream) == 0 && cma_stream_underrun(&stream) == 1);

    // Refilling after an underrun resumes with the unaccepted caller tail.
    assert(cma_stream_write(&stream, second + 6, 2, &written) == MA_SUCCESS && written == 2);
    cma_stream_callback(&fake, output, NULL, 3);
    assert(output[0] == 7 && output[1] == -7 && output[2] == 8 && output[3] == -8);
    assert(output[4] == 0 && output[5] == 0 && cma_stream_underrun(&stream) == 2);
    ma_pcm_rb_uninit(&stream.ring);
    check_model(1);
    check_model(8);
    check_model(17);
    return 0;
}
