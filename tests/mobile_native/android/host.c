/* The Android half of the check: a NativeActivity that hands its window to app.ct.
 *
 * Every callback here runs on the activity's main thread. The window belongs to
 * the activity: the surface must be gone when onNativeWindowDestroyed returns. */
#include <android/choreographer.h>
#include <android/log.h>
#include <android/native_activity.h>
#include <android/native_window.h>

#include "../smoke.h"

static ANativeWindow *window;
static int opened, resumed, ticking;
/* The device is replaced once, a while after the app comes back from the background. */
static int returns, countdown;
static int32_t width, height;

static void report(const char *line) {
    __android_log_write(ANDROID_LOG_INFO, "CarrotSmoke", line);
}

static void attach(void) {
    width = ANativeWindow_getWidth(window);
    height = ANativeWindow_getHeight(window);
    smoke_attach((uintptr_t)window, 0, (uint32_t)width, (uint32_t)height);
}

/* The window can still have its old size when the resize callback runs, so every frame looks again. */
static void fit(void) {
    int32_t w = ANativeWindow_getWidth(window), h = ANativeWindow_getHeight(window);
    if (w > 0 && h > 0 && (w != width || h != height)) {
        width = w;
        height = h;
        smoke_resize((uint32_t)w, (uint32_t)h);
    }
}

static void tick(int64_t time, void *data) {
    (void)time, (void)data;
    ticking = 0;
    if (window == NULL || !resumed) {
        return;
    }
    fit();
    smoke_frame();
    if (countdown > 0 && --countdown == 0) {
        smoke_rebuild();
        attach();
    }
    ticking = 1;
    AChoreographer_postFrameCallback64(AChoreographer_getInstance(), tick, NULL);
}

static void start(void) {
    if (!ticking && window != NULL && resumed) {
        ticking = 1;
        AChoreographer_postFrameCallback64(AChoreographer_getInstance(), tick, NULL);
    }
}

static void on_window(ANativeActivity *activity, ANativeWindow *created) {
    (void)activity;
    window = created;
    attach();
    start();
}

static void on_window_resized(ANativeActivity *activity, ANativeWindow *resized) {
    (void)activity, (void)resized;
    fit();
}

static void on_window_destroyed(ANativeActivity *activity, ANativeWindow *destroyed) {
    (void)activity, (void)destroyed;
    smoke_detach();
    window = NULL;
}

static void on_pause(ANativeActivity *activity) {
    (void)activity;
    resumed = 0;
    smoke_hold(1);
}

static void on_resume(ANativeActivity *activity) {
    (void)activity;
    resumed = 1;
    smoke_hold(0);
    if (returns++ == 1) {
        countdown = 60;
    }
    start();
}

JNIEXPORT void ANativeActivity_onCreate(ANativeActivity *activity, void *state, size_t size) {
    (void)state, (void)size;
    activity->callbacks->onNativeWindowCreated = on_window;
    activity->callbacks->onNativeWindowResized = on_window_resized;
    activity->callbacks->onNativeWindowDestroyed = on_window_destroyed;
    activity->callbacks->onPause = on_pause;
    activity->callbacks->onResume = on_resume;
    if (!opened) {
        opened = 1;
        smoke_open(report);
    }
}
