/* Keep the already-active Mesa software driver resident until LSan scans its
 * global roots. Do not load either library at program startup: GLVND must
 * choose and initialize its vendor through the normal GLX handshake first.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <link.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int pin_loaded_module(const char *path) {
    void *handle = dlopen(path, RTLD_NOLOAD | RTLD_LAZY | RTLD_LOCAL | RTLD_NODELETE);
    if (handle == NULL) return 0;
    /* RTLD_NODELETE retains the mapping and dependencies, not this handle. */
    dlclose(handle);
    return 1;
}

static int report_driver_text(struct dl_phdr_info *module, size_t size, void *unused) {
    (void)size;
    (void)unused;
    const char *name = strrchr(module->dlpi_name, '/');
    name = name == NULL ? module->dlpi_name : name + 1;
    if (strncmp(name, "libgallium-", sizeof("libgallium-") - 1) != 0 &&
        strncmp(name, "libGLX_mesa.so", sizeof("libGLX_mesa.so") - 1) != 0 &&
        strncmp(name, "libGLX.so", sizeof("libGLX.so") - 1) != 0 &&
        strncmp(name, "libGL.so", sizeof("libGL.so") - 1) != 0 &&
        strcmp(name, "swrast_dri.so") != 0 && strcmp(name, "libdril_dri.so") != 0) {
        return 0;
    }
    /* Keep addresses of the actual driver text in the test log so a remaining
       allocator stack can be attributed even if its symbols are stripped. */
    for (ElfW(Half) i = 0; i < module->dlpi_phnum; ++i) {
        const ElfW(Phdr) *phdr = &module->dlpi_phdr[i];
        if (phdr->p_type == PT_LOAD && (phdr->p_flags & PF_X)) {
            uintptr_t first = (uintptr_t)module->dlpi_addr + phdr->p_vaddr;
            fprintf(stderr, "Retained Mesa text %s %p-%p\n", module->dlpi_name,
                    (void *)first, (void *)(first + phdr->p_memsz));
        }
    }
    return 0;
}

/* Called by the fixtures only after InitWindow succeeded. The GLX vendor
 * has the real Gallium implementation as a dependency even on distributions
 * where the DRI path names only a thin loader. */
void carrot_test_pin_active_mesa(void) {
    const char *path = getenv("CARROT_TEST_MESA_DRI");
    if (path == NULL || path[0] != '/') {
        fputs("Mesa DRI pin requires an absolute driver path\n", stderr);
        _Exit(125);
    }
    if (!pin_loaded_module("libGLX_mesa.so.0")) {
        fputs("Mesa GLX vendor was not loaded after window initialization\n", stderr);
        _Exit(125);
    }
    /* GLFW drops its GLX loader reference at termination. Keep any loaded
     * dispatch entry point alongside the vendor it already initialized, so a
     * second window does not see a vendor tied to an unloaded dispatcher. */
    (void)pin_loaded_module("libGLX.so.0");
    (void)pin_loaded_module("libGL.so.1");
    /* Some Mesa builds load Gallium through the vendor without opening the DRI
     * stub. In that case there is no stub to retain and we must not load it. */
    if (!pin_loaded_module(path)) {
        fputs("Mesa DRI path was not loaded; retained the active GLX vendor instead\n", stderr);
    }
    dl_iterate_phdr(report_driver_text, NULL);
    fputs("Mesa software driver retained after window initialization\n", stderr);
}
