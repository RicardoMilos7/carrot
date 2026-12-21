/* Retain only the Mesa software driver's mappings (and its global roots) until
 * LSan scans them. Otherwise GLX may unload them when closing the last context.
 * This is display-test-only, not a raylib runtime dependency or LSan suppression.
 * Weston uses RTLD_NODELETE for the same DRI-unload false positive:
 * https://cgit.freedesktop.org/wayland/weston/commit/?id=df8af39a2a4c58e068dc207675e94bd62b191e79
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>

__attribute__((constructor))
static void pin_mesa_dri(void) {
    const char *path = getenv("CARROT_TEST_MESA_DRI");
    if (path == NULL || path[0] != '/') {
        fputs("Mesa DRI pin requires an absolute driver path\n", stderr);
        _Exit(125);
    }
    void *driver = dlopen(path, RTLD_LAZY | RTLD_LOCAL | RTLD_NODELETE);
    if (driver == NULL) {
        fprintf(stderr, "Could not pin Mesa DRI driver %s: %s\n", path, dlerror());
        _Exit(125);
    }
    dlclose(driver);  /* RTLD_NODELETE retains the mapping, not the handle. */
}
