// Device-free native miniaudio nodes, independent of the Carrot wrapper.
#include "../bindings/bridge.h"
#include <assert.h>
#include <math.h>
#include <stddef.h>

enum { FRAMES = 777, CHANNELS = 2 };

static void assert_close(float a, float b) {
    assert(isfinite(a) && isfinite(b) && fabsf(a - b) <= 1e-5f);
}

static void check_chain(void) {
    // All supported native node types, connected in list order.
    const cma_effect_spec effects[] = {
        {CMA_FX_LOW_PASS, 4, 5000, 0, 0}, {CMA_FX_HIGH_PASS, 2, 150, 0, 0}, {CMA_FX_BAND_PASS, 2, 1200, 0, 0},
        {CMA_FX_NOTCH, 0, 2021, 0.9, 0}, {CMA_FX_PEAK, 0, 1000, 0.7, 4},
        {CMA_FX_LOW_SHELF, 0, 400, 0.8, -3}, {CMA_FX_HIGH_SHELF, 0, 4100, 0.8, 6}, {CMA_FX_DELAY, 11, 0, 0, 0.25}
    };
    float input[FRAMES * CHANNELS], all[FRAMES * CHANNELS], chunks[FRAMES * CHANNELS];
    for (unsigned i = 0; i < FRAMES * CHANNELS; ++i) {
        input[i] = (float)((int)((i * 43) % 161) - 80) / 80.0f;
    }
    cma_effect_chain *a = NULL, *b = NULL;
    assert(cma_effect_open(48000, CHANNELS, effects, 8, &a) == 0 && a);
    assert(cma_effect_open(48000, CHANNELS, effects, 8, &b) == 0 && b);
    assert(cma_effect_process(a, input, all, FRAMES) == 0);
    assert(cma_effect_process(b, input, chunks, 2) == 0);
    assert(cma_effect_process(b, NULL, NULL, 0) == 0);
    assert(cma_effect_process(b, input + 4, chunks + 4, 512) == 0);
    assert(cma_effect_process(b, input + 1028, chunks + 1028, FRAMES - 514) == 0);
    double difference = 0;
    for (unsigned i = 0; i < FRAMES * CHANNELS; ++i) {
        assert_close(all[i], chunks[i]);
        difference += fabsf(all[i] - input[i]);
    }
    assert(difference > 10); // Neither output is a pass-through stub.
    cma_effect_close(a);
    cma_effect_close(b);
}

static void check_delay(void) {
    const cma_effect_spec delay = {CMA_FX_DELAY, 3, 0, 0, 0.5};
    const float impulse[] = {0.5f, 0};
    const float silence[12] = {0};
    float out[12];
    cma_effect_chain *graph = NULL;
    assert(cma_effect_open(48000, 2, &delay, 1, &graph) == 0);
    assert(cma_effect_process(graph, impulse, out, 1) == 0);
    assert_close(out[0], 0.5f);
    assert_close(out[1], 0.0f);
    assert(cma_effect_process(graph, silence, out, 6) == 0);
    for (unsigned i = 0; i < 6; ++i) {
        assert_close(out[i * 2], i == 2 ? 0.25f : i == 5 ? 0.125f : 0.0f);
        assert_close(out[i * 2 + 1], 0.0f);
    }
    cma_effect_close(graph);
}

int main(void) {
    check_chain();
    check_delay();
    cma_effect_chain *graph = NULL;
    const cma_effect_spec bad[] = {{CMA_FX_LOW_PASS, 2, 24000, 0, 0}, {CMA_FX_BAND_PASS, 3, 1200, 0, 0}, {CMA_FX_DELAY, 1, 0, 0, 1.0}};
    for (unsigned i = 0; i < 3; ++i) {
        assert(cma_effect_open(48000, 1, bad + i, 1, &graph) != 0 && !graph);
    }
    assert(cma_effect_open(48000, 1, NULL, 0, &graph) == 0);
    const float input[] = {-0.75f, 0.25f};
    float out[2] = {0};
    assert(cma_effect_process(graph, input, out, 2) == 0 && out[0] == input[0] && out[1] == input[1]);
    cma_effect_close(graph);
    return 0;
}
