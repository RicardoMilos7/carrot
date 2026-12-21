#include <SDL3/SDL.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef _WIN32
#define EXPORT __declspec(dllexport)
#else
#define EXPORT
#endif

_Static_assert(sizeof(SDL_Event) == 128, "event union");
_Static_assert(offsetof(SDL_Event, wheel) == 0, "wheel union member");
_Static_assert(offsetof(SDL_Event, text) == 0, "text union member");
_Static_assert(offsetof(SDL_Event, edit) == 0, "composition union member");
_Static_assert(sizeof(SDL_MouseWheelEvent) == 48, "wheel size");
_Static_assert(offsetof(SDL_MouseWheelEvent, direction) == 32, "wheel direction");
_Static_assert(offsetof(SDL_MouseWheelEvent, mouse_y) == 40, "wheel pointer position");
_Static_assert(sizeof(SDL_TextInputEvent) == 32, "text size");
_Static_assert(offsetof(SDL_TextInputEvent, text) == 24, "text bytes");
_Static_assert(sizeof(SDL_TextEditingEvent) == 40, "compose size");
_Static_assert(offsetof(SDL_TextEditingEvent, start) == 32, "compose range");
_Static_assert(SDL_EVENT_TEXT_EDITING == 0x302 && SDL_EVENT_TEXT_INPUT == 0x303, "text tags");
_Static_assert(SDL_EVENT_MOUSE_WHEEL == 0x403, "wheel tag");
_Static_assert(SDL_EVENT_WINDOW_FOCUS_GAINED == 0x20e, "focus gained tag");
_Static_assert(SDL_EVENT_WINDOW_FOCUS_LOST == 0x20f, "focus lost tag");
_Static_assert(SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED == 0x207, "pixel size tag");

static char fixture_text[] = "\xc3\xa9\xe9\x9b\xaa";
static char oversized[65538];

EXPORT int carrot_sdl3_test_input_area(uint32_t window) {
    SDL_Window *native = SDL_GetWindowFromID(window);
    SDL_Rect location = {0};
    int cursor = 0;
    return native && SDL_GetTextInputArea(native, &location, &cursor)
        && location.x == 4 && location.y == 8 && location.w == 64 && location.h == 20 && cursor == 17;
}

EXPORT int carrot_sdl3_test_push_input(uint32_t window) {
    SDL_Event e = {0};
    e.text.type = SDL_EVENT_TEXT_INPUT;
    e.text.windowID = window;
    e.text.text = fixture_text; // Static storage outlives queue delivery.
    if (!SDL_PushEvent(&e)) return 0;
    e = (SDL_Event) {0};
    e.edit.type = SDL_EVENT_TEXT_EDITING;
    e.edit.windowID = window;
    e.edit.text = "\xe9\x9b\xaa\xe9\x9b\xaa";
    e.edit.start = 1;
    e.edit.length = 1;
    if (!SDL_PushEvent(&e)) return 0;
    e = (SDL_Event) {0};
    memset(oversized, 'x', sizeof(oversized) - 1);
    e.text.type = SDL_EVENT_TEXT_INPUT;
    e.text.windowID = window;
    e.text.text = oversized;
    if (!SDL_PushEvent(&e)) return 0;
    e = (SDL_Event) {0};
    e.wheel.type = SDL_EVENT_MOUSE_WHEEL;
    e.wheel.windowID = window;
    e.wheel.x = 1.25f;
    e.wheel.y = -2.0f;
    e.wheel.direction = SDL_MOUSEWHEEL_FLIPPED;
    e.wheel.mouse_x = 17.5f;
    e.wheel.mouse_y = 9.0f;
    if (!SDL_PushEvent(&e)) return 0;
    e = (SDL_Event) {0};
    e.window.type = SDL_EVENT_WINDOW_FOCUS_GAINED;
    e.window.windowID = window;
    if (!SDL_PushEvent(&e)) return 0;
    e = (SDL_Event) {0};
    e.window.type = SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED;
    e.window.windowID = window;
    e.window.data1 = 640;
    e.window.data2 = 480;
    return SDL_PushEvent(&e);
}

EXPORT void carrot_sdl3_test_clear_text(void) {
    memset(fixture_text, '_', sizeof(fixture_text) - 1);
}
