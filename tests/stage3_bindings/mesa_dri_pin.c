/* Keep the software render stack resident until LSan scans its global roots.
 * On split Mesa installations swrast_dri.so is a DRI loader stub, not the
 * Gallium implementation. Pin the GLX vendor library as well: its dependency
 * on Gallium keeps the real software driver mapped across GLFW termination.
 * These are only test process lifetimes, not an LSan suppression.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <link.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void pin_module(const char *role, const char *path) {
    void *handle = dlopen(path, RTLD_LAZY | RTLD_LOCAL | RTLD_NODELETE);
    if (handle == NULL) {
        fprintf(stderr, "Could not pin Mesa %s %s: %s\n", role, path, dlerror());
        _Exit(125);
    }
    /* RTLD_NODELETE retains the mapping and its dependencies, not the handle. */
    dlclose(handle);
}

static int report_driver_text(struct dl_phdr_info *module, size_t size, void *unused) {
    (void)size;
    (void)unused;
    const char *name = strrchr(module->dlpi_name, '/');
    name = name == NULL ? module->dlpi_name : name + 1;
    if (strncmp(name, "libgallium-", sizeof("libgallium-") - 1) != 0 &&
        strncmp(name, "libGLX_mesa.so", sizeof("libGLX_mesa.so") - 1) != 0 &&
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

__attribute__((constructor))
static void pin_mesa_dri(void) {
    const char *path = getenv("CARROT_TEST_MESA_DRI");
    if (path == NULL || path[0] != '/') {
        fputs("Mesa DRI pin requires an absolute driver path\n", stderr);
        _Exit(125);
    }
    pin_module("DRI", path);
    pin_module("GLX vendor", "libGLX_mesa.so.0");
    dl_iterate_phdr(report_driver_text, NULL);
}
