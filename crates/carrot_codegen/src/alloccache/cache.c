/*
 * Bounded, exact-size native heap cache. A cached pointer is an ordinary malloc pointer: it can
 * safely outlive its allocating thread, or go straight to libc realloc/free anywhere in the program.
 * No global lock or per-block header is needed. The OS key (and the main thread's atexit callback)
 * reclaim unused slots, not blocks that have been handed back to an application.
 */
typedef __SIZE_TYPE__ Size;
typedef unsigned char U8;
extern void *malloc(Size), *calloc(Size, Size);
extern void free(void *);
extern char *getenv(const char *);
extern int atexit(void (*)(void));
extern int carrot_cache_make_key(void (*dispose)(void *));
extern int carrot_cache_associate(void *state);
extern void *carrot_cache_current(void);
extern void carrot_cache_detached(void);

#define NCLASS 36u
#define DEPTH 4u
typedef struct {
    U8 used[NCLASS];
    void *ptr[NCLASS][DEPTH];
} Cache;

/* 0 uninitialized; 1 initializing (callers fall back); 2 cached; 3 bypass. */
static _Atomic unsigned carrot_cache_status;
static int carrot_cache_scrub;

static void carrot_cache_dispose(void *state) {
    Cache *s = state;
    if (!s) return;
    carrot_cache_detached();
    for (unsigned i = 0; i < NCLASS; i++)
        while (s->used[i]) free(s->ptr[i][--s->used[i]]);
    free(s);
}

static void carrot_cache_finish_main(void) {
    __c11_atomic_store(&carrot_cache_status, 3, __ATOMIC_RELEASE);
    Cache *s = carrot_cache_current();
    if (s && carrot_cache_associate(0)) carrot_cache_dispose(s);
}

static int enabled(const char *name) {
    char *v = getenv(name);
    return v && v[0] && (v[0] != '0' || v[1]);
}

static Cache *carrot_cache_init(void) {
    unsigned config = __c11_atomic_load(&carrot_cache_status, __ATOMIC_ACQUIRE);
    if (!config) {
        unsigned want = 0;
        if (!__c11_atomic_compare_exchange_strong(&carrot_cache_status, &want, 1, __ATOMIC_ACQ_REL,
                                                  __ATOMIC_ACQUIRE)) return 0;
        int active = !enabled("CARROT_RT_NOCACHE") && !enabled("CARROT_RT_GUARD");
        carrot_cache_scrub = enabled("CARROT_RT_SCRUB");
        config = (active && carrot_cache_make_key(carrot_cache_dispose) &&
                  atexit(carrot_cache_finish_main) == 0) ? 2 : 3;
        __c11_atomic_store(&carrot_cache_status, config, __ATOMIC_RELEASE);
    }
    if (config != 2) return 0;
    Cache *s = calloc(1, sizeof *s);
    if (!s) return 0;
    if (!carrot_cache_associate(s)) {
        free(s);
        return 0;
    }
    return s;
}

/* Exact classes are important: deallocation also accepts valid non-cached malloc/realloc buffers.
 * Never round a request up and later assume a foreign block has those additional bytes. */
static inline unsigned class_for(Size n) {
    if (n && n <= 256 && !(n & 7)) return (unsigned)(n / 8) - 1;
    if (n == 512) return 32;
    if (n == 1024) return 33;
    if (n == 2048) return 34;
    if (n == 4096) return 35;
    return NCLASS;
}

void *carrot_rt_small_alloc(Size n) {
    unsigned c = class_for(n);
    Cache *s = carrot_cache_current();
    if (c < NCLASS && s && s->used[c]) return s->ptr[c][--s->used[c]];
    return malloc(n);
}

void carrot_rt_small_release(void *p, Size n) {
    unsigned c = class_for(n);
    if (p && c < NCLASS) {
        Cache *s = carrot_cache_current();
        if (!s) s = carrot_cache_init();
        if (s && s->used[c] < DEPTH) {
            if (carrot_cache_scrub) __builtin_memset(p, 0, n);
            s->ptr[c][s->used[c]++] = p;
            return;
        }
    }
    free(p);
}
