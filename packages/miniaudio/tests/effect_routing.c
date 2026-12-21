// Device-free fixture for graph topology and native fan-out/fan-in.
#include "../bindings/bridge.h"
#include <assert.h>
#include <math.h>

static void check_audio(void) {
    const cma_effect_spec stages[] = {
        {CMA_FX_SPLIT, 0, 0, 0, 0}, {CMA_FX_DELAY, 3, 0, 0, 0}
    };
    const cma_effect_route routes[] = {{0, 0, 1, 1}, {1, 0, 3, 0.75f}, {1, 1, 2, 1}, {2, 0, 3, 0.25f}};
    cma_effect_chain *a = NULL, *b = NULL;
    assert(cma_effect_graph_open(48000, 2, stages, 2, routes, 4, &a) == 0 && a);
    assert(cma_effect_graph_open(48000, 2, stages, 2, routes, 4, &b) == 0 && b);
    const float input[14] = {0.5f, -0.25f};
    const float expected[14] = {0.375f, -0.1875f, 0, 0, 0, 0, 0.125f, -0.0625f};
    float all[14], chunks[14];
    assert(cma_effect_process(a, input, all, 7) == 0);
    assert(cma_effect_process(b, input, chunks, 2) == 0);
    assert(cma_effect_process(b, NULL, NULL, 0) == 0);
    assert(cma_effect_process(b, input + 4, chunks + 4, 3) == 0);
    assert(cma_effect_process(b, input + 10, chunks + 10, 2) == 0);
    for (unsigned i = 0; i < 14; ++i) {
        assert(all[i] == expected[i]);
        assert(chunks[i] == expected[i]);
    }
    cma_effect_close(a);
    cma_effect_close(b);
}

// Cross native graph cache boundaries and exercise fan-in at a node before
// sending its two output buses to the same sink.
static void check_wide_mixture(void) {
    enum { FRAMES = 1537, CHANNELS = 2 };
    const cma_effect_spec stages[] = {
        {CMA_FX_SPLIT, 0, 0, 0, 0}, {CMA_FX_DELAY, 17, 0, 0, 0}, {CMA_FX_SPLIT, 0, 0, 0, 0}
    };
    const cma_effect_route routes[] = {
        {0, 0, 1, 1}, {1, 0, 3, 0.75f}, {1, 1, 2, 1}, {2, 0, 3, 0.25f},
        {3, 0, 4, 0.5f}, {3, 1, 4, 0.25f}
    };
    const unsigned blocks[] = {1, 511, 513, 512};
    float input[FRAMES * CHANNELS], output[FRAMES * CHANNELS], whole[FRAMES * CHANNELS];
    for (unsigned i = 0; i < FRAMES * CHANNELS; ++i) {
        input[i] = (float)((int)((i * 43) % 161) - 80) / 128.0f;
    }
    cma_effect_chain *a = NULL, *b = NULL;
    assert(cma_effect_graph_open(48000, CHANNELS, stages, 3, routes, 6, &a) == 0 && a);
    assert(cma_effect_graph_open(48000, CHANNELS, stages, 3, routes, 6, &b) == 0 && b);
    assert(cma_effect_process(a, input, whole, FRAMES) == 0);
    unsigned offset = 0;
    for (unsigned i = 0; i < sizeof(blocks) / sizeof(*blocks); ++i) {
        assert(cma_effect_process(b, input + offset * CHANNELS, output + offset * CHANNELS, blocks[i]) == 0);
        offset += blocks[i];
    }
    assert(offset == FRAMES);
    for (unsigned i = 0; i < FRAMES * CHANNELS; ++i) {
        const float echo = i >= 17 * CHANNELS ? input[i - 17 * CHANNELS] * 0.25f : 0;
        const float expected = (input[i] * 0.75f + echo) * 0.75f;
        assert(whole[i] == expected && output[i] == expected);
    }
    cma_effect_close(a);
    cma_effect_close(b);
}

static void check_topology(void) {
    const cma_effect_spec nodes[2] = {{CMA_FX_SPLIT, 0, 0, 0, 0}, {CMA_FX_DELAY, 2, 0, 0, 0}};
    cma_effect_route routes[] = {{0, 0, 1, 1}, {1, 0, 3, 0.75f}, {1, 1, 2, 1}, {2, 0, 3, 0.25f}};
    cma_effect_chain *graph = NULL;
#define REFUSE() assert(cma_effect_graph_open(48000, 1, nodes, 2, routes, 4, &graph) != 0 && !graph)
    routes[2].bus = 0; REFUSE(); // duplicate splitter output.
    routes[2].bus = 2; REFUSE(); // nonexistent splitter bus.
    routes[2].bus = 1;
    routes[2].destination = 1; REFUSE(); // self-loop.
    routes[2].destination = 3; REFUSE(); // disconnected effect.
    routes[2].destination = 2;
    routes[3].destination = 1; REFUSE(); // backwards edge.
    routes[3].destination = 4; REFUSE(); // destination outside graph.
    routes[3].destination = 3;
    routes[3].gain = NAN; REFUSE();
    routes[3].gain = 1.01f; REFUSE();
    routes[3].gain = -0.01f; REFUSE();
    routes[3].gain = 0.25f;
#undef REFUSE
    assert(cma_effect_graph_open(48000, 1, nodes, 2, routes, 0, &graph) != 0 && !graph);
    assert(cma_effect_graph_open(48000, 1, nodes, 2, routes, CMA_FX_MAX_ROUTES + 1, &graph) != 0 && !graph);
    assert(cma_effect_open(48000, 1, nodes, 2, &graph) != 0 && !graph);

    const cma_effect_route direct = {0, 0, 1, 0.5f};
    assert(cma_effect_graph_open(48000, 1, NULL, 0, &direct, 1, &graph) == 0 && graph);
    const float input[] = {-0.75f, 0.25f};
    float output[2];
    assert(cma_effect_process(graph, input, output, 2) == 0);
    assert(output[0] == -0.375f && output[1] == 0.125f);
    cma_effect_close(graph);
}

int main(void) {
    check_audio();
    check_wide_mixture();
    check_topology();
    return 0;
}
