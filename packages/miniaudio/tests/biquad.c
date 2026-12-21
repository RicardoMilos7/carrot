// Device-free native custom coefficients and ABI/validation controls.
#include "../bindings/bridge.h"
#include <assert.h>
#include <math.h>
#include <stddef.h>

_Static_assert(sizeof(cma_biquad_spec) == 20 && _Alignof(cma_biquad_spec) == 4, "biquad config size and alignment");
_Static_assert(offsetof(cma_biquad_spec, a2) == 16, "biquad config field offset");

static void check_identity(void) {
    const cma_effect_spec stages[] = {{CMA_FX_BIQUAD, 0, 0, 0, 0}};
    const cma_effect_route routes[] = {{0, 0, 1, 1}, {1, 0, 2, 1}};
    const cma_biquad_spec identity = {1, 0, 0, 0, 0};
    const float input[] = {-1.0f, 0.125f, -0.75f, 0.5f, -0.3125f, 0.9375f};
    float out[6] = {0};
    cma_effect_chain *graph = NULL;
    assert(cma_effect_graph_open_biquads(48000, 2, stages, 1, routes, 2, &identity, 1, &graph) == 0 && graph);
    assert(cma_effect_process(graph, input, out, 3) == 0);
    for (unsigned i = 0; i < 6; ++i) assert(out[i] == input[i]);
    cma_effect_close(graph);
}

static void check_known_response(void) {
    const cma_effect_spec stages[] = {{CMA_FX_BIQUAD, 0, 0, 0, 0}, {CMA_FX_BIQUAD, 1, 0, 0, 0}};
    const cma_effect_route routes[] = {{0, 0, 1, 1}, {1, 0, 2, 1}, {2, 0, 3, 1}};
    const cma_biquad_spec filters[] = {{1, 0, 0, 0, 0}, {0.5f, 0.25f, 0.125f, -0.5f, 0.25f}};
    const float impulse[12] = {0.5f, -0.25f};
    // Independent hand-computed recurrence: right channel is −0.5 times left.
    const float expected[] = {0.25f, 0.25f, 0.125f, 0, -0.03125f, -0.015625f};
    float out[12] = {0};
    cma_effect_chain *graph = NULL;
    assert(cma_effect_graph_open_biquads(48000, 2, stages, 2, routes, 3, filters, 2, &graph) == 0 && graph);
    assert(cma_effect_process(graph, impulse, out, 1) == 0);
    assert(cma_effect_process(graph, impulse + 2, out + 2, 2) == 0);
    assert(cma_effect_process(graph, NULL, NULL, 0) == 0);
    assert(cma_effect_process(graph, impulse + 6, out + 6, 3) == 0);
    for (unsigned f = 0; f < 6; ++f) {
        assert(out[2 * f] == expected[f]);
        assert(out[2 * f + 1] == -0.5f * expected[f]);
    }
    cma_effect_close(graph);
}

static void check_refusals(void) {
    cma_effect_spec stage = {CMA_FX_BIQUAD, 0, 0, 0, 0};
    const cma_effect_route routes[] = {{0, 0, 1, 1}, {1, 0, 2, 1}};
    const cma_biquad_spec invalid[] = {
        {1, 0, 0, -1.0f, 0}, {1, 0, 0, -0.9995f, 0}, {1, 0, 0, 0, 1},
        {1, 0, 0, 0, -1}, {1, 0, 0, INFINITY, 0},
        {NAN, 0, 0, 0, 0}, {1, 0, 8.25f, 0, 0},
    };
    cma_effect_chain *graph = NULL;
    for (unsigned i = 0; i < sizeof(invalid) / sizeof(*invalid); ++i) {
        assert(cma_effect_graph_open_biquads(48000, 1, &stage, 1, routes, 2, &invalid[i], 1, &graph) != 0 && !graph);
    }
    const cma_biquad_spec identity = {1, 0, 0, 0, 0};
    stage.amount = 1;
    assert(cma_effect_graph_open_biquads(48000, 1, &stage, 1, routes, 2, &identity, 1, &graph) != 0 && !graph);
    stage.amount = 0;
    assert(cma_effect_graph_open_biquads(48000, 1, &stage, 1, routes, 2, &identity, 0, &graph) != 0 && !graph);
    assert(cma_effect_graph_open_biquads(48000, 1, &stage, 1, routes, 2, &identity, 2, &graph) != 0 && !graph);
    assert(cma_effect_graph_open(48000, 1, &stage, 1, routes, 2, &graph) != 0 && !graph);
    assert(cma_effect_open(48000, 1, &stage, 1, &graph) != 0 && !graph);
}

int main(void) {
    check_identity();
    check_known_response();
    check_refusals();
    return 0;
}
