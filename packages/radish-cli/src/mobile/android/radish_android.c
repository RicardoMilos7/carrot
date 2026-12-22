#include "radish_mobile.h"
#include "radish_android_present.h"

#include <android/log.h>
#include <android/native_window_jni.h>
#include <jni.h>
#include <math.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

#define RADISH_LOG_TAG "RadishMobile"
#define RADISH_ANDROID_MAX_TEXT (64u * 1024u)
#define RADISH_ANDROID_MAX_SNAPSHOT (8u * 1024u * 1024u)

typedef struct {
    RadishAndroidPresenter presenter;
    ANativeWindow *window;
    pthread_t thread;
    jlong token;
    enum RadishAndroidRenderer renderer;
    bool started;
    bool resumed;
    bool ready_logged;
} RadishAndroidSession;

/* The Carrot app entry is one session per process. The manifest uses a single
 * Activity task; keep this guard to reject overlap during Activity recreation.
 * All host calls, including text and accessibility, stay on the main looper. */
static RadishAndroidSession *owner;
static jlong next_token = 1;

static RadishAndroidSession *session(jlong token) {
    return owner && token == owner->token && pthread_equal(pthread_self(), owner->thread)
        ? owner : NULL;
}

static void detach(RadishAndroidSession *s) {
    if (!s->window) return;
    radish_android_presenter_detach(&s->presenter);
    ANativeWindow_release(s->window);
    s->window = NULL;
}

JNIEXPORT jlong JNICALL Java_org_radish_host_RadishActivity_nativeCreate(
    JNIEnv *env, jclass type, jint renderer) {
    (void)env;
    (void)type;
    if (owner || next_token == INT64_MAX || renderer < RADISH_ANDROID_AUTO || renderer > RADISH_ANDROID_SOFTWARE ||
        radish_mobile_abi_version() != RADISH_MOBILE_ABI_VERSION) return 0;
    RadishAndroidSession *s = calloc(1, sizeof(*s));
    if (!s) return 0;
    s->thread = pthread_self();
    s->token = next_token++;
    s->renderer = (enum RadishAndroidRenderer)renderer;
    owner = s;
    return s->token;
}

JNIEXPORT void JNICALL Java_org_radish_host_RadishActivity_nativeDestroy(
    JNIEnv *env, jclass type, jlong token) {
    (void)env;
    (void)type;
    RadishAndroidSession *s = session(token);
    if (!s) return;
    if (s->started) radish_mobile_stop();
    detach(s);
    owner = NULL;
    free(s);
}

JNIEXPORT jboolean JNICALL Java_org_radish_host_RadishActivity_nativeAttach(
    JNIEnv *env, jclass type, jlong token, jobject surface) {
    (void)type;
    RadishAndroidSession *s = session(token);
    if (!s || !surface) return JNI_FALSE;
    /* ANativeWindow_fromSurface returns our own reference even if it is
     * the same underlying window. Release that extra reference on reuse. */
    ANativeWindow *window = ANativeWindow_fromSurface(env, surface);
    if (!window) return JNI_FALSE;
    if (window == s->window) {
        ANativeWindow_release(window);
        return JNI_TRUE;
    }
    detach(s);
    s->window = window;
    radish_android_presenter_attach(&s->presenter, window, s->renderer);
    if (s->started) (void)radish_mobile_event(RADISH_MOBILE_INVALIDATE, 0, 0, 0, 0, NULL, 0);
    return JNI_TRUE;
}

JNIEXPORT void JNICALL Java_org_radish_host_RadishActivity_nativeDetach(
    JNIEnv *env, jclass type, jlong token) {
    (void)env;
    (void)type;
    RadishAndroidSession *s = session(token);
    if (s) detach(s);
}

JNIEXPORT jint JNICALL Java_org_radish_host_RadishActivity_nativeResize(
    JNIEnv *env, jclass type, jlong token, jint width, jint height, jdouble density,
    jint top, jint right, jint bottom, jint left, jint keyboard) {
    (void)env;
    (void)type;
    RadishAndroidSession *s = session(token);
    if (!s || !s->window || width <= 0 || height <= 0 || !isfinite(density) || density <= 0 ||
        top < 0 || right < 0 || bottom < 0 || left < 0 || keyboard < 0) return -1;

    double w = (double)width / density, h = (double)height / density;
    if (!s->started) {
        if (radish_mobile_start(w, h, density) < 0) return -1;
        s->started = true;
        (void)radish_mobile_event(RADISH_MOBILE_FOREGROUND, 0, 0, s->resumed, 0, NULL, 0);
    }
    return radish_mobile_resize(w, h, density, top / density, right / density,
                                bottom / density, left / density, keyboard / density);
}

JNIEXPORT void JNICALL Java_org_radish_host_RadishActivity_nativeForeground(
    JNIEnv *env, jclass type, jlong token, jboolean resumed) {
    (void)env;
    (void)type;
    RadishAndroidSession *s = session(token);
    if (!s || s->resumed == (resumed == JNI_TRUE)) return;
    s->resumed = resumed == JNI_TRUE;
    if (s->started) {
        (void)radish_mobile_event(RADISH_MOBILE_FOREGROUND, 0, 0, s->resumed, 0, NULL, 0);
    }
}

JNIEXPORT jint JNICALL Java_org_radish_host_RadishActivity_nativeFrame(
    JNIEnv *env, jclass type, jlong token, jdouble delta_ms) {
    (void)env;
    (void)type;
    RadishAndroidSession *s = session(token);
    if (!s || !s->started || !s->window || !s->resumed) return 0;
    RadishMobileFrame frame = {0};
    int32_t result = radish_mobile_frame(delta_ms, &frame);
    if (result == RADISH_MOBILE_CLOSED) return -3; /* Distinguish an app exit from renderer failure. */
    if (result <= 0) return result;
    /* The shared runtime owns the frame; no call into it is allowed until
     * the presenter has copied/uploaded all pixels. */
    enum RadishAndroidPresentation posted = radish_android_presenter_frame(
        &s->presenter, frame.rgba, frame.width, frame.height, frame.stride);
    if (posted == RADISH_ANDROID_PRESENT_RETRY) {
        (void)radish_mobile_event(RADISH_MOBILE_INVALIDATE, 0, 0, 0, 0, NULL, 0);
    }
    if (posted > 0 && !s->ready_logged) {
        __android_log_print(ANDROID_LOG_INFO, RADISH_LOG_TAG, "Radish mobile ready (%s)",
                            posted == RADISH_ANDROID_PRESENT_GPU ? "OpenGL ES" : "software");
        s->ready_logged = true;
    }
    return posted;
}

JNIEXPORT jint JNICALL Java_org_radish_host_RadishActivity_nativeEvent(
    JNIEnv *env, jclass type, jlong token, jint kind, jdouble x, jdouble y, jint a, jint b,
    jbyteArray text) {
    (void)type;
    RadishAndroidSession *s = session(token);
    if (!s || !s->started || !s->resumed) return 0;
    jsize len = text ? (*env)->GetArrayLength(env, text) : 0;
    if (len < 0 || (uint32_t)len > RADISH_ANDROID_MAX_TEXT) return -1;
    jbyte *bytes = len == 0 ? NULL : (*env)->GetByteArrayElements(env, text, NULL);
    if (len > 0 && !bytes) return -1;
    /* Don't use GetStringUTFChars: JNI's modified UTF-8 would corrupt
     * embedded NUL or supplementary characters from an IME. */
    int result = radish_mobile_event(kind, x, y, a, b, (const uint8_t *)bytes, (size_t)len);
    if (bytes) (*env)->ReleaseByteArrayElements(env, text, bytes, JNI_ABORT);
    return result;
}

JNIEXPORT jbyteArray JNICALL Java_org_radish_host_RadishActivity_nativeAccessibility(
    JNIEnv *env, jclass type, jlong token) {
    (void)type;
    RadishAndroidSession *s = session(token);
    if (!s || !s->started || !s->resumed) return NULL;
    RadishMobileBytes bytes = {0};
    if (radish_mobile_accessibility(&bytes) <= 0 || !bytes.data ||
        bytes.len > RADISH_ANDROID_MAX_SNAPSHOT || bytes.len == 0) return NULL;
    jbyteArray copy = (*env)->NewByteArray(env, (jsize)bytes.len);
    if (copy) (*env)->SetByteArrayRegion(env, copy, 0, (jsize)bytes.len, (const jbyte *)bytes.data);
    return copy;
}
