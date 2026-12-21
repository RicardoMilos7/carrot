// Check the exact projected device callback, then exercise the same API on Null.
#define CMA_TEST_LIFETIMES
#include "../native/bridge.c"
#include <stdio.h>

static uint32_t bits_of(const float *sample) {
    uint32_t bits;
    memcpy(&bits, sample, sizeof(bits));
    return bits;
}

static uint32_t fixture_bits(uint32_t frame, uint32_t channel) {
    if (frame == 0) return 0;
    if (frame == 1) return UINT32_C(0x80000000);
    // Distinct exact positive/negative normal values for every frame and
    // channel. The test only compares their representations, not floats.
    const uint32_t sign = channel % 2 == 0 ? 0 : UINT32_C(0x80000000);
    return sign | (UINT32_C(0x3e100000) + frame * 256u + channel);
}

static void check_callback(cma_stream_output mode, uint32_t channels, uint32_t selected, int invert) {
    cma_stream stream = {0};
    stream.channels = channels;
    stream.output_channels = mode.channels;
    stream.routing = mode.routing;
    atomic_init(&stream.underrun, 0);
    assert(mode.channels == 1);
    assert(ma_pcm_rb_init(ma_format_f32, channels, 4, NULL, NULL, &stream.ring) == MA_SUCCESS);
    ma_device fake = {0};
    fake.pUserData = &stream;

    float input[8 * 8];
    for (uint32_t frame = 0; frame < 8; ++frame) {
        for (uint32_t channel = 0; channel < channels; ++channel) {
            const uint32_t bits = fixture_bits(frame, channel);
            memcpy(&input[frame * channels + channel], &bits, sizeof(bits));
        }
    }
    const uint32_t sign = invert ? UINT32_C(0x80000000) : 0;
    float output[] = {42, 42, 42, 42, 42, 42, 42};
    uint32_t written = 0;
    assert(cma_stream_write(&stream, input, 3, &written) == MA_SUCCESS && written == 3);
    mode.callback(&fake, output, NULL, 2);
    assert(bits_of(&output[0]) == (fixture_bits(0, selected) ^ sign));
    assert(bits_of(&output[1]) == (fixture_bits(1, selected) ^ sign));
    assert(output[2] == 42 && cma_stream_queued(&stream) == 1 && cma_stream_underrun(&stream) == 0);

    // Force a physical wrap on both ring cursors. A full ring accepts no
    // input, and a short ring fills the mono tail with positive zero.
    assert(cma_stream_write(&stream, input + 3 * channels, 5, &written) == MA_SUCCESS && written == 3);
    assert(cma_stream_write(&stream, input + 6 * channels, 2, &written) == MA_SUCCESS && written == 0);
    assert(cma_stream_queued(&stream) == 4);
    mode.callback(&fake, output, NULL, 5);
    for (uint32_t i = 0; i < 4; ++i) assert(bits_of(&output[i]) == (fixture_bits(i + 2, selected) ^ sign));
    assert(bits_of(&output[4]) == 0 && output[5] == 42 && output[6] == 42);
    assert(cma_stream_queued(&stream) == 0 && cma_stream_underrun(&stream) == 1);
    assert(cma_stream_write(&stream, input + 6 * channels, 2, &written) == MA_SUCCESS && written == 2);
    mode.callback(&fake, output, NULL, 3);
    assert(bits_of(&output[0]) == (fixture_bits(6, selected) ^ sign));
    assert(bits_of(&output[1]) == (fixture_bits(7, selected) ^ sign));
    assert(bits_of(&output[2]) == 0 && cma_stream_underrun(&stream) == 2);
    ma_pcm_rb_uninit(&stream.ring);
}

static void check_word_decoding(void) {
    for (uint32_t invert = 0; invert < 2; ++invert) {
        for (uint32_t selected = 0; selected < 8; ++selected) {
            for (uint32_t channels = 0; channels < 16; ++channels) {
                const uint32_t wire = channels + selected * 16 + invert * 128;
                cma_stream_output mode;
                uint32_t actual_channels;
                const int accepted = cma_stream_unpack_projection(wire, &actual_channels, &mode);
                assert(accepted == (channels >= 1 && channels <= 8 && selected < channels));
                if (accepted) {
                    assert(actual_channels == channels);
                    check_callback(mode, channels, selected, invert != 0);
                }
            }
        }
    }
    for (unsigned bit = 8; bit < 32; ++bit) {
        cma_stream bad = {0};
        cma_stream *out = &bad;
        assert(cma_stream_start_projected(4, 2 + (UINT32_C(1) << bit), 48000, 1, NULL, 0, &out) == MA_INVALID_ARGS);
        assert(out == NULL);
    }
}

static void check_invalid_start(void) {
    cma_stream fake = {0};
    const float stereo[] = {0.25f, -0.5f};
    const struct { uint32_t capacity, wire, rate; uint8_t backend; const float *pcm; uint32_t frames; } invalid[] = {
        {0, 2, 48000, 1, NULL, 0},
        {CMA_LIMIT / 2 + 1, 2, 48000, 1, NULL, 0},
        {4, 0, 48000, 1, NULL, 0},
        {4, 9, 48000, 1, NULL, 0},
        {4, 0x22, 48000, 1, NULL, 0},
        {4, 2, 7999, 1, NULL, 0},
        {4, 2, 192001, 1, NULL, 0},
        {4, 2, 48000, 2, NULL, 0},
        {4, 2, 48000, 1, NULL, 1},
        {4, 2, 48000, 1, stereo, 5},
    };
    for (size_t i = 0; i < sizeof(invalid) / sizeof(*invalid); ++i) {
        cma_stream *out = &fake;
        assert(cma_stream_start_projected(invalid[i].capacity, invalid[i].wire, invalid[i].rate, invalid[i].backend,
                                          invalid[i].pcm, invalid[i].frames, &out) == MA_INVALID_ARGS);
        assert(out == NULL);
    }
    assert(cma_stream_start_projected(4, 2, 48000, 1, NULL, 0, NULL) == MA_INVALID_ARGS);
    const uint64_t bad_routes[] = {UINT64_C(0x01), UINT64_C(0x19), UINT64_C(0x2322), UINT64_C(0x10000008122)};
    for (size_t i = 0; i < sizeof(bad_routes) / sizeof(*bad_routes); ++i) {
        cma_stream *out = &fake;
        assert(cma_stream_start_routed(4, bad_routes[i], 48000, 1, NULL, 0, &out) == MA_INVALID_ARGS);
        assert(out == NULL);
    }
    assert(cma_test_count(CMA_TEST_CONTEXT, 0) == 0 && cma_test_count(CMA_TEST_DEVICE, 0) == 0);
}

static void check_native_null(void) {
    cma_stream *stream = NULL;
    const float stereo[] = {0.5f, -0.25f, 0.125f, -0.0625f};
    cma_test_fail_next_start();
    assert(cma_stream_start_projected(32, 0x92, 48000, 1, stereo, 2, &stream) == MA_ERROR && stream == NULL);
    assert(cma_test_count(CMA_TEST_CONTEXT, 0) == 1 && cma_test_count(CMA_TEST_CONTEXT, 1) == 1);
    assert(cma_test_count(CMA_TEST_DEVICE, 0) == 1 && cma_test_count(CMA_TEST_DEVICE, 1) == 1);
    assert(cma_stream_start_projected(32, 0x92, 48000, 1, stereo, 2, &stream) == MA_SUCCESS && stream);
    assert(stream->context.backend == ma_backend_null);
    assert(stream->device.playback.channels == 1 && stream->channels == 2);
    assert(stream->routing == 9);
    assert(stream->device.onData == cma_stream_projected_callback);
    assert(cma_test_count(CMA_TEST_CONTEXT, 2) == 1 && cma_test_count(CMA_TEST_DEVICE, 2) == 1);
    uint32_t written = 0;
    assert(cma_stream_write(stream, stereo, 2, &written) == MA_SUCCESS && written == 2);
    for (unsigned attempt = 0; attempt < 500 && (cma_stream_queued(stream) != 0 || !cma_stream_underrun(stream)); ++attempt) {
        ma_sleep(10);
    }
    assert(cma_stream_queued(stream) == 0 && cma_stream_underrun(stream) > 0);
    cma_stream_close(stream);
    assert(cma_test_count(CMA_TEST_CONTEXT, 0) == 2 && cma_test_count(CMA_TEST_CONTEXT, 1) == 2);
    assert(cma_test_count(CMA_TEST_DEVICE, 0) == 2 && cma_test_count(CMA_TEST_DEVICE, 1) == 2);
    assert(cma_test_count(CMA_TEST_CONTEXT, 2) == 0 && cma_test_count(CMA_TEST_DEVICE, 2) == 0);
}

static void check_route_output(const float *out, uint32_t inputs, uint32_t outputs, uint32_t frame) {
    for (uint32_t channel = 0; channel < outputs; ++channel) {
        const uint32_t selected = (channel * 3u + inputs - 1u) % inputs;
        const uint32_t invert = (channel % 2u) << 31;
        assert(bits_of(&out[channel]) == (fixture_bits(frame, selected) ^ invert));
    }
}

static void check_route(uint32_t inputs, uint32_t outputs) {
    uint64_t route = inputs + outputs * 16;
    for (uint32_t channel = 0; channel < outputs; ++channel) {
        const uint32_t nibble = ((channel * 3u + inputs - 1u) % inputs) | ((channel % 2u) << 3);
        route |= (uint64_t)nibble << (8 + 4 * channel);
    }
    cma_stream_output mode;
    uint32_t actual_inputs;
    assert(cma_stream_unpack_route(route, &actual_inputs, &mode));
    assert(actual_inputs == inputs && mode.channels == outputs);
    for (unsigned bit = 8 + outputs * 4; bit < 64; ++bit) {
        assert(!cma_stream_unpack_route(route | (UINT64_C(1) << bit), &actual_inputs, &mode));
    }
    if (inputs < 8) {
        assert(!cma_stream_unpack_route((route & ~(UINT64_C(15) << 8)) | ((uint64_t)inputs << 8), &actual_inputs, &mode));
    }

    cma_stream ring = {0};
    ring.channels = inputs;
    ring.output_channels = outputs;
    ring.routing = mode.routing;
    atomic_init(&ring.underrun, 0);
    assert(ma_pcm_rb_init(ma_format_f32, inputs, 4, NULL, NULL, &ring.ring) == MA_SUCCESS);
    float pcm[6 * 8];
    for (uint32_t frame = 0; frame < 6; ++frame) {
        for (uint32_t channel = 0; channel < inputs; ++channel) {
            const uint32_t bits = fixture_bits(frame, channel);
            memcpy(&pcm[frame * inputs + channel], &bits, sizeof(bits));
        }
    }
    float actual[5 * 8 + 1];
    for (size_t i = 0; i < sizeof(actual) / sizeof(*actual); ++i) actual[i] = 123;
    uint32_t written = 0;
    ma_device fake = {0};
    fake.pUserData = &ring;
    assert(cma_stream_write(&ring, pcm, 3, &written) == MA_SUCCESS && written == 3);
    mode.callback(&fake, actual, NULL, 2);
    check_route_output(actual, inputs, outputs, 0);
    check_route_output(actual + outputs, inputs, outputs, 1);
    assert(actual[2 * outputs] == 123 && cma_stream_queued(&ring) == 1);
    assert(cma_stream_write(&ring, pcm + 3 * inputs, 3, &written) == MA_SUCCESS && written == 3);
    mode.callback(&fake, actual, NULL, 5);
    for (uint32_t frame = 0; frame < 4; ++frame) check_route_output(actual + frame * outputs, inputs, outputs, frame + 2);
    for (uint32_t channel = 0; channel < outputs; ++channel) assert(bits_of(&actual[4 * outputs + channel]) == 0);
    assert(actual[5 * outputs] == 123 && cma_stream_queued(&ring) == 0 && cma_stream_underrun(&ring) == 1);
    ma_pcm_rb_uninit(&ring.ring);
}

static void check_routed_playback(void) {
    for (uint32_t inputs = 1; inputs <= 8; ++inputs) {
        for (uint32_t outputs = 1; outputs <= 8; ++outputs) check_route(inputs, outputs);
        const uint64_t identity = UINT64_C(0x76543210) & (UINT32_MAX >> ((8u - inputs) * 4u));
        cma_stream_output mode;
        uint32_t channels;
        assert(cma_stream_unpack_route(inputs * 17 + (identity << 8), &channels, &mode));
        assert(channels == inputs && mode.channels == inputs && mode.callback == cma_stream_callback);
    }
    cma_stream *stream = NULL;
    const float pcm[] = {0.5f, -0.5f, 0.125f};
    assert(cma_stream_start_routed(16, 0xA123, 48000, 1, pcm, 1, &stream) == MA_SUCCESS && stream);
    assert(stream->device.playback.channels == 2 && stream->channels == 3 && stream->routing == 0xA1);
    assert(stream->device.onData == cma_stream_projected_callback);
    for (unsigned attempt = 0; attempt < 500 && (cma_stream_queued(stream) != 0 || !cma_stream_underrun(stream)); ++attempt) {
        ma_sleep(10);
    }
    assert(cma_stream_queued(stream) == 0 && cma_stream_underrun(stream) > 0);
    cma_stream_close(stream);
    assert(cma_test_count(CMA_TEST_CONTEXT, 0) == 3 && cma_test_count(CMA_TEST_CONTEXT, 1) == 3);
    assert(cma_test_count(CMA_TEST_DEVICE, 0) == 3 && cma_test_count(CMA_TEST_DEVICE, 1) == 3);
}

int main(void) {
    check_word_decoding();
    check_invalid_start();
    check_native_null();
    check_routed_playback();
    puts("miniaudio projected mono: 256 config bytes, exact wrapped PCM, and native Null lifecycle");
    puts("miniaudio routed playback: 64 frame geometries, stereo signs, wrap and Null lifecycle");
    return 0;
}
