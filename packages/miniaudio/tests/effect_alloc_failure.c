// GNU linker --wrap fixture: fail each allocation during graph construction.
#include "../bindings/bridge.h"
#include <assert.h>
#include <stddef.h>

void *__real_malloc(size_t);
void *__real_calloc(size_t, size_t);
void __real_free(void *);

static size_t attempts, fail_at, live;
static void *owned[128];

static void *remember(void *ptr) {
    if (ptr) {
        assert(live < sizeof(owned) / sizeof(*owned));
        owned[live++] = ptr;
    }
    return ptr;
}

void *__wrap_malloc(size_t bytes) {
    if (++attempts == fail_at) return NULL;
    return remember(__real_malloc(bytes));
}

void *__wrap_calloc(size_t count, size_t bytes) {
    if (++attempts == fail_at) return NULL;
    return remember(__real_calloc(count, bytes));
}

void __wrap_free(void *ptr) {
    if (ptr) {
        size_t i = 0;
        while (i < live && owned[i] != ptr) ++i;
        assert(i < live);
        owned[i] = owned[--live];
    }
    __real_free(ptr);
}

int main(void) {
    const cma_effect_spec effects[] = {
        {CMA_FX_LOW_PASS, 4, 5000, 0, 0},
        {CMA_FX_PEAK, 0, 1000, 0.7, 4},
        {CMA_FX_DELAY, 11, 0, 0, 0.25}
    };
    cma_effect_chain *graph = NULL;
    assert(cma_effect_open(48000, 2, effects, 3, &graph) == 0 && graph);
    const size_t total = attempts;
    assert(total > 2);
    cma_effect_close(graph);
    assert(live == 0);

    for (size_t failure = 1; failure <= total; ++failure) {
        attempts = 0;
        fail_at = failure;
        graph = NULL;
        assert(cma_effect_open(48000, 2, effects, 3, &graph) != 0 && !graph);
        assert(attempts == failure && live == 0);
    }
    return 0;
}
