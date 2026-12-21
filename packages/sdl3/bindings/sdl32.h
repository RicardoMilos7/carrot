// Reviewed SDL 3.2 ABI subset. See SDL3 SDL_events.h, SDL_video.h,
// SDL_render.h, SDL_surface.h, SDL_audio.h, SDL_init.h and SDL_timer.h.
#include <stdbool.h>
#include <stdint.h>
typedef struct SDL_Window SDL_Window;
typedef struct SDL_Renderer SDL_Renderer;
typedef struct SDL_Surface SDL_Surface;
typedef struct SDL_Texture SDL_Texture;
typedef struct SDL_AudioStream SDL_AudioStream;
typedef struct SDL_Rect { int x,y,w,h; } SDL_Rect;
typedef struct SDL_FRect { float x,y,w,h; } SDL_FRect;
typedef struct SDL_AudioSpec { unsigned int format; int channels, freq; } SDL_AudioSpec;
typedef struct SDL_WindowEvent {
    uint32_t kind, reserved;
    uint64_t timestamp;
    uint32_t window_id;
    int32_t data1, data2;
} SDL_WindowEvent;
typedef struct SDL_KeyboardEvent {
    uint32_t kind, reserved;
    uint64_t timestamp;
    uint32_t window_id, which, scancode, key;
    uint16_t mod, raw;
    bool down, repeat;
} SDL_KeyboardEvent;
typedef struct SDL_MouseMotionEvent {
    uint32_t kind, reserved;
    uint64_t timestamp;
    uint32_t window_id, which, state;
    float x,y,xrel,yrel;
} SDL_MouseMotionEvent;
typedef struct SDL_MouseButtonEvent {
    uint32_t kind, reserved;
    uint64_t timestamp;
    uint32_t window_id, which;
    uint8_t button;
    bool down;
    uint8_t clicks, padding;
    float x,y;
} SDL_MouseButtonEvent;
typedef struct SDL_MouseWheelEvent {
    uint32_t kind, reserved;
    uint64_t timestamp;
    uint32_t window_id, which;
    float x,y;
    uint32_t direction;
    float mouse_x,mouse_y;
} SDL_MouseWheelEvent;
typedef struct SDL_TextInputEvent {
    uint32_t kind, reserved;
    uint64_t timestamp;
    uint32_t window_id;
    const char *text;
} SDL_TextInputEvent;
typedef struct SDL_TextEditingEvent {
    uint32_t kind, reserved;
    uint64_t timestamp;
    uint32_t window_id;
    const char *text;
    int32_t start, length;
} SDL_TextEditingEvent;
typedef struct SDL_UserEvent {
    uint32_t kind, reserved;
    uint64_t timestamp;
    uint32_t window_id;
    int32_t code;
    void *data1, *data2;
} SDL_UserEvent;
typedef union SDL_Event {
    uint32_t kind;
    SDL_WindowEvent window;
    SDL_KeyboardEvent key;
    SDL_MouseMotionEvent motion;
    SDL_MouseButtonEvent button;
    SDL_MouseWheelEvent wheel;
    SDL_TextInputEvent text;
    SDL_TextEditingEvent edit;
    SDL_UserEvent user;
    uint8_t padding[128];
} SDL_Event;
int SDL_GetVersion(void);
bool SDL_Init(uint32_t flags);
void SDL_Quit(void);
const char *SDL_GetError(void);
bool SDL_ClearError(void);
uint64_t SDL_GetTicksNS(void);
SDL_Window *SDL_CreateWindow(const char *title, int w, int h, uint64_t flags);
uint32_t SDL_GetWindowID(SDL_Window *window);
bool SDL_GetWindowSize(SDL_Window *window, int *w, int *h);
void SDL_DestroyWindow(SDL_Window *window);
bool SDL_StartTextInput(SDL_Window *window);
bool SDL_StopTextInput(SDL_Window *window);
bool SDL_TextInputActive(SDL_Window *window);
bool SDL_SetTextInputArea(SDL_Window *window, const SDL_Rect *area, int cursor);
SDL_Renderer *SDL_CreateRenderer(SDL_Window *window, const char *name);
void SDL_DestroyRenderer(SDL_Renderer *renderer);
bool SDL_SetRenderDrawColor(SDL_Renderer *renderer, uint8_t r, uint8_t g, uint8_t b, uint8_t a);
bool SDL_RenderClear(SDL_Renderer *renderer);
bool SDL_RenderFillRect(SDL_Renderer *renderer, const SDL_FRect *rect);
bool SDL_RenderPresent(SDL_Renderer *renderer);
SDL_Texture *SDL_CreateTextureFromSurface(SDL_Renderer *renderer, SDL_Surface *surface);
void SDL_DestroyTexture(SDL_Texture *texture);
bool SDL_RenderTexture(SDL_Renderer *renderer, SDL_Texture *texture, const SDL_FRect *src, const SDL_FRect *dst);
bool SDL_GetTextureSize(SDL_Texture *texture, float *w, float *h);
SDL_Surface *SDL_RenderReadPixels(SDL_Renderer *renderer, const SDL_Rect *rect);
SDL_Surface *SDL_CreateSurface(int width, int height, uint32_t format);
void SDL_DestroySurface(SDL_Surface *surface);
uint32_t SDL_MapSurfaceRGBA(SDL_Surface *surface, uint8_t r, uint8_t g, uint8_t b, uint8_t a);
bool SDL_FillSurfaceRect(SDL_Surface *surface, const SDL_Rect *rect, uint32_t color);
bool SDL_ReadSurfacePixel(SDL_Surface *surface, int x, int y, uint8_t *r, uint8_t *g, uint8_t *b, uint8_t *a);
bool SDL_SaveBMP(SDL_Surface *surface, const char *file);
SDL_Surface *SDL_LoadBMP(const char *file);
bool SDL_PollEvent(SDL_Event *event);
bool SDL_PushEvent(SDL_Event *event);
uint32_t SDL_RegisterEvents(int count);
typedef void (*SDL_AudioStreamCallback)(void *, SDL_AudioStream *, int, int);
SDL_AudioStream *SDL_OpenAudioDeviceStream(uint32_t device, const SDL_AudioSpec *spec,
                                          SDL_AudioStreamCallback callback, void *userdata);
bool SDL_PauseAudioStreamDevice(SDL_AudioStream *stream);
bool SDL_ResumeAudioStreamDevice(SDL_AudioStream *stream);
SDL_AudioStream *SDL_CreateAudioStream(const SDL_AudioSpec *src, const SDL_AudioSpec *dst);
bool SDL_PutAudioStreamData(SDL_AudioStream *stream, const void *buf, int len);
int SDL_GetAudioStreamData(SDL_AudioStream *stream, void *buf, int len);
int SDL_GetAudioStreamQueued(SDL_AudioStream *stream);
bool SDL_FlushAudioStream(SDL_AudioStream *stream);
void SDL_DestroyAudioStream(SDL_AudioStream *stream);
