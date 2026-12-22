#ifndef RADISH_ANDROID_PRESENT_H
#define RADISH_ANDROID_PRESENT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include <EGL/egl.h>
#include <GLES2/gl2.h>
#include <android/native_window.h>

enum RadishAndroidRenderer { RADISH_ANDROID_AUTO, RADISH_ANDROID_GPU, RADISH_ANDROID_SOFTWARE };
enum RadishAndroidPresentation {
    RADISH_ANDROID_PRESENT_RETRY = 0,
    RADISH_ANDROID_PRESENT_GPU = 1,
    RADISH_ANDROID_PRESENT_SOFTWARE = 2,
    RADISH_ANDROID_PRESENT_FAILED = -1,
};

/* The JNI session owns the ANativeWindow. The presenter borrows it only
 * between attach and detach, and all calls are on the Activity UI thread. */
typedef struct {
    ANativeWindow *window;
    EGLDisplay display;
    EGLContext context;
    EGLSurface surface;
    GLuint program;
    GLuint texture;
    uint32_t texture_width;
    uint32_t texture_height;
    GLint max_texture;
    enum RadishAndroidRenderer renderer;
    bool software;
} RadishAndroidPresenter;

void radish_android_presenter_attach(RadishAndroidPresenter *presenter, ANativeWindow *window,
                                     enum RadishAndroidRenderer renderer);
void radish_android_presenter_detach(RadishAndroidPresenter *presenter);
enum RadishAndroidPresentation radish_android_presenter_frame(
    RadishAndroidPresenter *presenter, const uint8_t *rgba, uint32_t width, uint32_t height,
    uint32_t stride);

#endif
