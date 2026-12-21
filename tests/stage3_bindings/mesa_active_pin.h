#ifndef CARROT_TEST_MESA_ACTIVE_PIN_H
#define CARROT_TEST_MESA_ACTIVE_PIN_H

#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>

/* This hook is present only in the strict Linux software-display test.
 * Callers must verify the upstream window is ready before calling it. */
static inline void pin_mesa_after_test_window(void) {
    if (getenv("CARROT_TEST_MESA_DRI") == NULL) return;
    void (*pin)(void) = (void (*)(void))dlsym(RTLD_DEFAULT, "carrot_test_pin_active_mesa");
    if (pin == NULL) {
        fputs("Missing post-initialization Mesa retention hook\n", stderr);
        _Exit(125);
    }
    pin();
}

#endif
