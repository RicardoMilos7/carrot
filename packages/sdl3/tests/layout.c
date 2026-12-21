#include <stddef.h>
#include <SDL3/SDL.h>

_Static_assert(sizeof(SDL_Event) == 128, "SDL_Event size");
_Static_assert(_Alignof(SDL_Event) == 8, "SDL_Event alignment");
_Static_assert(offsetof(SDL_Event, type) == 0, "tag offset");
_Static_assert(offsetof(SDL_Event, key) == 0, "key union member");
_Static_assert(offsetof(SDL_Event, motion) == 0, "motion union member");
_Static_assert(offsetof(SDL_Event, button) == 0, "button union member");
_Static_assert(offsetof(SDL_Event, user) == 0, "user union member");
_Static_assert(offsetof(SDL_Event, window) == 0, "window union member");
_Static_assert(sizeof(SDL_KeyboardEvent) == 40, "keyboard event layout");
_Static_assert(offsetof(SDL_KeyboardEvent, scancode) == 24, "scancode offset");
_Static_assert(offsetof(SDL_KeyboardEvent, down) == 36, "down offset");
_Static_assert(sizeof(SDL_MouseMotionEvent) == 48, "motion event layout");
_Static_assert(offsetof(SDL_MouseMotionEvent, x) == 28, "x offset");
_Static_assert(sizeof(SDL_MouseButtonEvent) == 40, "button event layout");
_Static_assert(offsetof(SDL_MouseButtonEvent, x) == 28, "x offset");
_Static_assert(sizeof(SDL_WindowEvent) == 32, "window event layout");
_Static_assert(sizeof(SDL_UserEvent) == 40, "user event layout");
_Static_assert(offsetof(SDL_UserEvent, code) == 20, "code offset");
_Static_assert(sizeof(SDL_AudioSpec) == 12, "audio stream layout");
_Static_assert(SDL_EVENT_WINDOW_RESIZED == 0x206, "resize tag");
_Static_assert(SDL_EVENT_WINDOW_CLOSE_REQUESTED == 0x210, "close tag");
_Static_assert(SDL_PIXELFORMAT_RGBA8888 == 0x16462004, "pixel format");
_Static_assert(SDL_AUDIO_S16LE == 0x8010, "audio format");
