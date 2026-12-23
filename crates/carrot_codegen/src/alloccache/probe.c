/* Native object test, not a simulator: exercise the exact LLVM helpers Carrot links into programs.
 * --wrap counts the cache's libc calls without making assumptions about libc pointer reuse. */
#include <assert.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern void *carrot_rt_small_alloc(size_t);
extern void carrot_rt_small_release(void *, size_t);
extern void *__real_malloc(size_t);
extern void *__real_calloc(size_t, size_t);
extern void __real_free(void *);

static atomic_size_t allocations, states, releases;
void *__wrap_malloc(size_t n) {
    ++allocations;
    return __real_malloc(n);
}
void *__wrap_calloc(size_t n, size_t m) {
    ++states;
    return __real_calloc(n, m);
}
void __wrap_free(void *p) {
    if (p) ++releases;
    __real_free(p);
}

static void balanced(void) {
    assert(allocations + states == releases);
}

static void *churn(void *transferred) {
    /* This block was allocated by a different thread. The remaining blocks test libc realloc
     * interoperability and the per-thread OS destructor; none may survive pthread_join. */
    unsigned char *p = transferred;
    assert(p[0] == 17);
    carrot_rt_small_release(p, 128);
    for (unsigned i = 0; i < 400; i++) {
        unsigned n = 8 * (i % 32 + 1);
        p = carrot_rt_small_alloc(n);
        assert(p);
        memset(p, i & 255, n);
        p = realloc(p, n + 97);
        assert(p && p[n - 1] == (i & 255));
        carrot_rt_small_release(p, n + 97);
    }
    void *result = carrot_rt_small_alloc(256);
    memset(result, 93, 256);
    return result;
}

int main(int argc, char **argv) {
    assert(argc == 2);
    int bypass = !strcmp(argv[1], "bypass"), scrub = !strcmp(argv[1], "scrub");
    assert(atexit(balanced) == 0);
    const size_t exact[] = {8, 16, 24, 64, 128, 248, 256, 512, 1024, 2048, 4096};
    for (size_t j = 0; j < sizeof exact / sizeof *exact; j++) {
        size_t n = exact[j];
        unsigned char *p[9];
        for (size_t k = 0; k < 9; k++) {
            p[k] = carrot_rt_small_alloc(n);
            assert(p[k] && (uintptr_t)p[k] % 16 == 0);
            memset(p[k], 0x71, n);
        }
        size_t frees = releases, before = allocations;
        for (size_t k = 0; k < 9; k++) carrot_rt_small_release(p[k], n);
        assert(releases - frees == (bypass ? 9 : 5));
        for (size_t k = 0; k < 9; k++) {
            p[k] = carrot_rt_small_alloc(n);
            if (scrub && k < 4)
                for (size_t nbyte = 0; nbyte < n; nbyte++) assert(p[k][nbyte] == 0);
        }
        assert(allocations - before == (bypass ? 9 : 5));
        for (size_t k = 0; k < 9; k++) carrot_rt_small_release(p[k], n);
    }
    const size_t passthrough[] = {1, 7, 9, 255, 257, 511, 513, 2047, 4095, 4097, 65536};
    for (size_t i = 0; i < sizeof passthrough / sizeof *passthrough; i++) {
        size_t before = releases;
        carrot_rt_small_release(carrot_rt_small_alloc(passthrough[i]), passthrough[i]);
        assert(releases == before + 1);
    }
    carrot_rt_small_release(NULL, 16);
    size_t kept = allocations + states - releases;
    pthread_t workers[12];
    for (size_t i = 0; i < 12; i++) {
        unsigned char *transfer = malloc(128);
        transfer[0] = 17;
        assert(pthread_create(&workers[i], NULL, churn, transfer) == 0);
    }
    for (size_t i = 0; i < 12; i++) {
        void *received = NULL;
        assert(pthread_join(workers[i], &received) == 0);
        assert(((unsigned char *)received)[255] == 93);
        /* A malloc-compatible live block remains valid after its originating thread has exited. */
        free(received);
    }
    assert(allocations + states - releases == kept);
    if (bypass) assert(states == 0);
    puts("bounded; cross-thread; realloc; all blocks released");
    return 0;
}
