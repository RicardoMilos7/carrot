// Test-only instrumentation over the real pinned miniaudio implementation.
// Include after miniaudio.h so the vendor's internal calls are untouched.
#include <assert.h>

typedef struct {
    const void *live[16];
    uint32_t opened;
    uint32_t closed;
} cma_test_tracker;
enum { CMA_TEST_DECODER, CMA_TEST_DEVICE, CMA_TEST_CONTEXT, CMA_TEST_KINDS };
static cma_test_tracker cma_test_trackers[CMA_TEST_KINDS];
static uint8_t cma_test_force_start_failure;

static void cma_test_opened(unsigned kind, const void *object) {
    cma_test_tracker *tracker = &cma_test_trackers[kind];
    size_t empty = 16;
    for (size_t i = 0; i < 16; ++i) {
        assert(tracker->live[i] != object);
        if (!tracker->live[i]) empty = i;
    }
    assert(empty != 16);
    tracker->live[empty] = object;
    ++tracker->opened;
}

static void cma_test_closed(unsigned kind, const void *object) {
    cma_test_tracker *tracker = &cma_test_trackers[kind];
    for (size_t i = 0; i < 16; ++i) {
        if (tracker->live[i] == object) {
            tracker->live[i] = NULL;
            ++tracker->closed;
            return;
        }
    }
    abort();
}

CMA_EXPORT uint32_t cma_test_count(unsigned kind, unsigned field) {
    assert(kind < CMA_TEST_KINDS);
    cma_test_tracker *tracker = &cma_test_trackers[kind];
    if (field == 0) return tracker->opened;
    if (field == 1) return tracker->closed;
    uint32_t live = 0;
    for (size_t i = 0; i < 16; ++i) live += tracker->live[i] != NULL;
    return live;
}

CMA_EXPORT void cma_test_fail_next_start(void) { cma_test_force_start_failure = 1; }

static ma_result cma_test_decoder_init(const void *source, size_t size, const ma_decoder_config *config, ma_decoder *decoder) {
    ma_result result = ma_decoder_init_memory(source, size, config, decoder);
    if (result == MA_SUCCESS) cma_test_opened(CMA_TEST_DECODER, decoder);
    return result;
}

static ma_result cma_test_decoder_uninit(ma_decoder *decoder) {
    cma_test_closed(CMA_TEST_DECODER, decoder);
    ma_result result = ma_decoder_uninit(decoder);
    assert(result == MA_SUCCESS);
    return result;
}

static ma_result cma_test_device_init(ma_context *context, const ma_device_config *config, ma_device *device) {
    ma_result result = ma_device_init(context, config, device);
    if (result == MA_SUCCESS) cma_test_opened(CMA_TEST_DEVICE, device);
    return result;
}

static ma_result cma_test_device_start(ma_device *device) {
    if (cma_test_force_start_failure) {
        cma_test_force_start_failure = 0;
        return MA_ERROR;
    }
    return ma_device_start(device);
}

static void cma_test_device_uninit(ma_device *device) {
    cma_test_closed(CMA_TEST_DEVICE, device);
    ma_device_uninit(device);
}

static ma_result cma_test_context_init(const ma_backend *backends, ma_uint32 count, const ma_context_config *config, ma_context *context) {
    ma_result result = ma_context_init(backends, count, config, context);
    if (result == MA_SUCCESS) cma_test_opened(CMA_TEST_CONTEXT, context);
    return result;
}

static ma_result cma_test_context_uninit(ma_context *context) {
    const cma_test_tracker *devices = &cma_test_trackers[CMA_TEST_DEVICE];
    for (size_t i = 0; i < 16; ++i) {
        const ma_device *device = devices->live[i];
        assert(!device || device->pContext != context);
    }
    cma_test_closed(CMA_TEST_CONTEXT, context);
    ma_result result = ma_context_uninit(context);
    assert(result == MA_SUCCESS);
    return result;
}

#define ma_decoder_init_memory cma_test_decoder_init
#define ma_decoder_uninit cma_test_decoder_uninit
#define ma_device_init cma_test_device_init
#define ma_device_uninit cma_test_device_uninit
#define ma_device_start cma_test_device_start
#define ma_context_init cma_test_context_init
#define ma_context_uninit cma_test_context_uninit
