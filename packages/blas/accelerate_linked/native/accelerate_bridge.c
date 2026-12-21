/* Explicitly linked Apple Accelerate LP64, never resolved via dlsym. */
#if !defined(__APPLE__) || defined(ACCELERATE_LAPACK_ILP64)
#error "the linked Accelerate adapter requires Apple's LP64 macOS SDK"
#endif
#include <TargetConditionals.h>
#if !TARGET_OS_OSX
#error "the linked Accelerate adapter supports macOS only"
#endif
#define ACCELERATE_NEW_LAPACK 1
#include <Accelerate/Accelerate.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef int32_t (*carrot_samax_fn)(int32_t, const float *, int32_t);
typedef int32_t (*carrot_damax_fn)(int32_t, const double *, int32_t);
_Static_assert(sizeof(__LAPACK_int) == sizeof(int32_t) && (__LAPACK_int)-1 < 0, "Accelerate LAPACK must use LP64 integers");
_Static_assert(_Generic(&cblas_isamax, carrot_samax_fn: 1, default: 0), "invalid Accelerate ISAMAX ABI");
_Static_assert(_Generic(&cblas_idamax, carrot_damax_fn: 1, default: 0), "invalid Accelerate IDAMAX ABI");

struct entry {
    const char *name;
    size_t length;
    void *address;
};

/* The POSIX function pointer conversion matches Carrot's existing dylib
 * boundary. The receiver only casts each address to its original C ABI. */
#define CBLAS(fn) { #fn, sizeof(#fn) - 1, (void *)(fn) }
/* The SDK declares the C identifier with a platform-defined linker alias.
 * The key is the checked Carrot adapter's name, not a local declaration of
 * the alias and not a string passed to a runtime symbol resolver. */
#define LAPACK(fn) { #fn "$NEWLAPACK", sizeof(#fn "$NEWLAPACK") - 1, (void *)(fn ## _) }

static const struct entry entries[] = {
    CBLAS(cblas_dasum),
    CBLAS(cblas_daxpy),
    CBLAS(cblas_ddot),
    CBLAS(cblas_dgemm),
    CBLAS(cblas_dgemv),
    CBLAS(cblas_dger),
    CBLAS(cblas_dnrm2),
    CBLAS(cblas_dscal),
    CBLAS(cblas_dsyrk),
    CBLAS(cblas_dtrsm),
    CBLAS(cblas_dtrsv),
    CBLAS(cblas_idamax),
    CBLAS(cblas_isamax),
    CBLAS(cblas_sasum),
    CBLAS(cblas_saxpy),
    CBLAS(cblas_sdot),
    CBLAS(cblas_sgemm),
    CBLAS(cblas_sgemv),
    CBLAS(cblas_sger),
    CBLAS(cblas_snrm2),
    CBLAS(cblas_sscal),
    CBLAS(cblas_ssyrk),
    CBLAS(cblas_strsm),
    CBLAS(cblas_strsv),
    LAPACK(dgeev),
    LAPACK(dgels),
    LAPACK(dgeqrf),
    LAPACK(dgesdd),
    LAPACK(dgesv),
    LAPACK(dgetrf),
    LAPACK(dgetri),
    LAPACK(dgetrs),
    LAPACK(dpotrf),
    LAPACK(dpotrs),
    LAPACK(dsyev),
    LAPACK(sgeev),
    LAPACK(sgels),
    LAPACK(sgeqrf),
    LAPACK(sgesdd),
    LAPACK(sgesv),
    LAPACK(sgetrf),
    LAPACK(sgetri),
    LAPACK(sgetrs),
    LAPACK(spotrf),
    LAPACK(spotrs),
    LAPACK(ssyev),
};
#undef CBLAS
#undef LAPACK

__attribute__((visibility("default")))
uint32_t carrot_accelerate_bridge_abi(void)
{
    return UINT32_C(1);
}

__attribute__((visibility("default")))
void *carrot_accelerate_bridge_symbol(const uint8_t *name, size_t length)
{
    if (!name || length == 0 || length > 32) {
        return NULL;
    }
    size_t low = 0;
    size_t high = sizeof(entries) / sizeof(entries[0]);
    while (low < high) {
        const size_t middle = low + (high - low) / 2;
        const struct entry *entry = &entries[middle];
        const size_t common = length < entry->length ? length : entry->length;
        const int compare = memcmp(name, entry->name, common);
        if (compare < 0 || (compare == 0 && length < entry->length)) {
            high = middle;
        } else if (compare > 0 || length > entry->length) {
            low = middle + 1;
        } else {
            return entry->address;
        }
    }
    return NULL;
}
