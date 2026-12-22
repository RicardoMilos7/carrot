#ifndef RADISH_MOBILE_H
#define RADISH_MOBILE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
    RADISH_MOBILE_ABI_VERSION = 1,
    RADISH_MOBILE_CLOSED = -1,
    RADISH_MOBILE_INVALID = -2,
    RADISH_MOBILE_IDLE = 0,
    RADISH_MOBILE_RGBA = 1,
};

enum RadishMobileEvent {
    RADISH_MOBILE_MOVE = 1,
    RADISH_MOBILE_DOWN = 2,
    RADISH_MOBILE_UP = 3,
    RADISH_MOBILE_SCROLL = 4,
    RADISH_MOBILE_KEY_DOWN = 5,
    RADISH_MOBILE_KEY_UP = 6,
    RADISH_MOBILE_TEXT = 7,
    RADISH_MOBILE_PREEDIT = 8,
    RADISH_MOBILE_BLUR = 9,
    RADISH_MOBILE_ENTER = 10,
    RADISH_MOBILE_LEAVE = 11,
    RADISH_MOBILE_DRAG = 12,
    RADISH_MOBILE_DOUBLE_CLICK = 13,
    RADISH_MOBILE_CONTEXT_MENU = 14,
    RADISH_MOBILE_ACCESS_FOCUS = 15,
    RADISH_MOBILE_ACCESS_ACTIVATE = 16,
    RADISH_MOBILE_ACCESS_NUMBER = 17,
    RADISH_MOBILE_FOREGROUND = 18,
    RADISH_MOBILE_ACCESS_TEXT = 19,
    RADISH_MOBILE_BACK = 20,
    RADISH_MOBILE_INVALIDATE = 21,
    RADISH_MOBILE_SELECT = 22,
    RADISH_MOBILE_REPLACE = 23,
    RADISH_MOBILE_ACCESS_SCROLL = 24,
    RADISH_MOBILE_CANCEL_POINTER = 25,
};

typedef struct RadishMobileFrame {
    const uint8_t *rgba;
    uint32_t width;
    uint32_t height;
    uint32_t stride;
} RadishMobileFrame;

typedef struct RadishMobileBytes {
    const uint8_t *data;
    size_t len;
} RadishMobileBytes;

/* All calls must run on one owning UI thread, never concurrently or
 * reentrantly. One app model per loaded image; stop drops it, while background
 * and surface loss retain it. Out pointers must be writable and correctly
 * aligned, and incoming UTF-8 bytes must be readable for the call. Borrowed
 * output is valid only until the next call: upload/copy it synchronously. */
uint32_t radish_mobile_abi_version(void);
int32_t radish_mobile_start(double width, double height, double scale);
void radish_mobile_stop(void);

/* Coordinates, window dimensions and insets are in logical host units.
 * keyboard_bottom is overlap measured from the window bottom; it supersedes
 * the safe bottom inset only if larger. scale converts to backing pixels. */
int32_t radish_mobile_resize(double width, double height, double scale,
                             double top, double right, double bottom, double left,
                             double keyboard_bottom);

/* 1 = opaque straight RGBA8, top-left origin; 0 = unchanged/suspended.
 * Frame delta excludes time spent suspended; negative result is an error. */
int32_t radish_mobile_frame(double delta_ms, RadishMobileFrame *out);

/* Key names follow DOM KeyboardEvent.key; a is shift/ctrl/alt/meta bits 1/2/4/8.
 * One primary pointer, with wheel deltas (a,b) in 1/1000 logical pixels.
 * TEXT commits and PREEDIT stages (empty clears without editing the model).
 * Both accept an optional current editor id in x; zero targets current focus.
 * Access actions take the positive stable node id in a; scroll directions in b
 * are 1 up, 2 down, 3 left and 4 right. Number uses x. Focus/activate, wheel,
 * Back and editor updates return 1 when handled, 0 when not handled.
 * Select/replace target the current editor id in x and byte offsets in a,b.
 * Empty replacement deletes; secure fields accept only regular IME events. */
int32_t radish_mobile_event(int32_t kind, double x, double y, int32_t a, int32_t b,
                            const uint8_t *utf8, size_t len);

/* A UTF-8 JSON object {nodes,editing,editor} with stable (not array-index)
 * node/parent ids and clipped logical bounds. editor is null when no editor is
 * focused or {id,text,start,end,textComplete,secure,multiline}; start/end are
 * UTF-8 byte offsets. Secure fields and fields longer than 65536 UTF-8 bytes
 * are never returned as edit buffers: textComplete is false, text is empty,
 * offsets are zero, and hosts should use commit/preedit/key events instead. */
int32_t radish_mobile_accessibility(RadishMobileBytes *out);

#ifdef __cplusplus
}
#endif

#endif
