/*
 * Linux-only live-library interposer. Link one selected system SDK as a
 * dependency, not as the application: Carrot resolves symbols on this
 * interposer and every intercepted operation calls the real library.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>

#define REQUIRE(condition) do { \
    if (!(condition)) { fprintf(stderr, "binding destructor audit failed: %s\n", #condition); abort(); } \
} while (0)
#define LOOKUP(ret, fn, params) \
    ret (*next) params = (ret (*) params)dlsym(RTLD_NEXT, #fn); \
    REQUIRE(next != NULL)

#if defined(AUDIT_SDL3)
#include <SDL3/SDL.h>
static unsigned windows, surfaces, quits, renderers, textures, audio;
void SDL_DestroyWindow(SDL_Window* window) {
    LOOKUP(void, SDL_DestroyWindow, (SDL_Window*));
    REQUIRE(window && (windows != 0 || (renderers == 1 && textures == 1)));
    next(window);
    windows++;
}
void SDL_DestroySurface(SDL_Surface* surface) {
    LOOKUP(void, SDL_DestroySurface, (SDL_Surface*));
    REQUIRE(surface != NULL);
    next(surface);
    surfaces++;
}
void SDL_DestroyRenderer(SDL_Renderer* renderer) {
    LOOKUP(void, SDL_DestroyRenderer, (SDL_Renderer*));
    REQUIRE(renderer && textures == 1 && windows == 0);
    next(renderer);
    renderers++;
}
void SDL_DestroyTexture(SDL_Texture* texture) {
    LOOKUP(void, SDL_DestroyTexture, (SDL_Texture*));
    REQUIRE(texture && renderers == 0 && windows == 0);
    next(texture);
    textures++;
}
void SDL_DestroyAudioStream(SDL_AudioStream* stream) {
    LOOKUP(void, SDL_DestroyAudioStream, (SDL_AudioStream*));
    REQUIRE(stream != NULL);
    next(stream);
    audio++;
}
void SDL_Quit(void) {
    LOOKUP(void, SDL_Quit, (void));
    REQUIRE(windows == quits + 1 && surfaces == 3 && audio == 2);
    next();
    quits++;
}
__attribute__((destructor)) static void audit(void) {
    REQUIRE(windows == 2 && surfaces == 3 && quits == 2 && renderers == 1 && textures == 1 && audio == 2);
    puts("PASS SDL3: exact native releases, renderer/window teardown order");
}

#elif defined(AUDIT_GLFW)
#define GLFW_INCLUDE_NONE
#include <GLFW/glfw3.h>
static unsigned windows, terminations;
void glfwDestroyWindow(GLFWwindow* window) {
    LOOKUP(void, glfwDestroyWindow, (GLFWwindow*));
    REQUIRE(window != NULL);
    next(window);
    windows++;
}
void glfwTerminate(void) {
    LOOKUP(void, glfwTerminate, (void));
    REQUIRE(windows == terminations + 2);
    next();
    terminations++;
}
__attribute__((destructor)) static void audit(void) {
    REQUIRE(windows == 3 && terminations == 2);
    fputs("PASS GLFW: exactly one native destroy per window\n", stderr);
}

#elif defined(AUDIT_RAYLIB_HEADLESS) || defined(AUDIT_RAYLIB_WINDOW) || defined(AUDIT_RAYLIB_MESA)
#include <raylib.h>
#include <stdbool.h>
#include "mesa_active_pin.h"

static void pin_ready_raylib_window(void) {
    if (getenv("CARROT_TEST_MESA_DRI") == NULL) return;
    LOOKUP(bool, IsWindowReady, (void));
    REQUIRE(next());
    pin_mesa_after_test_window();
}

#ifdef AUDIT_RAYLIB_MESA
/* The scene uses normal native drawing and cleanup without the hidden
 * fixture's fixed destructor counts. Only initialization is intercepted. */
void InitWindow(int width, int height, const char* title) {
    LOOKUP(void, InitWindow, (int, int, const char*));
    next(width, height, title);
    pin_ready_raylib_window();
}
#else
static unsigned windows, window_closes, textures, texture_closes, images, image_closes;
static unsigned inside_window_backend;
static void* live_image;
static void* loaded_image;
static unsigned live_texture;
#ifdef AUDIT_RAYLIB_HEADLESS
static void* cropped_image;
static void* live_png;
static unsigned png_exports, png_releases;

Image ImageFromImage(Image source, Rectangle region) {
    LOOKUP(Image, ImageFromImage, (Image, Rectangle));
    REQUIRE(source.data == live_image && !cropped_image);
    Image crop = next(source, region);
    REQUIRE(crop.data && crop.data != source.data);
    cropped_image = crop.data;
    images++;
    return crop;
}
unsigned char* ExportImageToMemory(Image image, const char* type, int* size) {
    LOOKUP(unsigned char*, ExportImageToMemory, (Image, const char*, int*));
    REQUIRE((image.data == live_image || image.data == cropped_image) && !live_png);
    unsigned char* bytes = next(image, type, size);
    REQUIRE(bytes && size && *size > 0);
    live_png = bytes;
    png_exports++;
    return bytes;
}
void MemFree(void* pointer) {
    LOOKUP(void, MemFree, (void*));
    if (pointer == live_png && live_png) {
        live_png = NULL;
        png_releases++;
    }
    next(pointer);
}
#endif

Image GenImageColor(int width, int height, Color color) {
    LOOKUP(Image, GenImageColor, (int, int, Color));
    Image image = next(width, height, color);
    if (!inside_window_backend) {
        REQUIRE(image.data && !live_image);
        live_image = image.data;
        images++;
    }
    return image;
}
Image LoadImage(const char* path) {
    LOOKUP(Image, LoadImage, (const char*));
    Image image = next(path);
    if (!inside_window_backend) {
        REQUIRE(image.data && !loaded_image);
        loaded_image = image.data;
        images++;
    }
    return image;
}
void UnloadImage(Image image) {
    LOOKUP(void, UnloadImage, (Image));
    if (image.data == live_image && live_image) {
        live_image = NULL;
        image_closes++;
    } else if (image.data == loaded_image && loaded_image) {
        loaded_image = NULL;
        image_closes++;
#ifdef AUDIT_RAYLIB_HEADLESS
    } else if (image.data == cropped_image && cropped_image) {
        cropped_image = NULL;
        image_closes++;
#endif
    }
    next(image);
}
void InitWindow(int width, int height, const char* title) {
    LOOKUP(void, InitWindow, (int, int, const char*));
    REQUIRE(windows == window_closes);
    inside_window_backend++;
    next(width, height, title);
    inside_window_backend--;
    pin_ready_raylib_window();
    windows++;
}
void CloseWindow(void) {
    LOOKUP(void, CloseWindow, (void));
    REQUIRE(windows == window_closes + 1 && live_texture == 0);
    inside_window_backend++;
    next();
    inside_window_backend--;
    window_closes++;
}
Texture2D LoadTextureFromImage(Image image) {
    LOOKUP(Texture2D, LoadTextureFromImage, (Image));
    Texture2D texture = next(image);
    if (!inside_window_backend) {
        REQUIRE(texture.id && !live_texture);
        live_texture = texture.id;
        textures++;
    }
    return texture;
}
void UnloadTexture(Texture2D texture) {
    LOOKUP(void, UnloadTexture, (Texture2D));
    if (texture.id == live_texture && live_texture) {
        live_texture = 0;
        texture_closes++;
    }
    next(texture);
}
__attribute__((destructor)) static void audit(void) {
#ifdef AUDIT_RAYLIB_HEADLESS
    REQUIRE(images == 3 && image_closes == 3 && windows == 0 && textures == 0);
    REQUIRE(png_exports == 2 && png_releases == 2 && !live_png && !cropped_image);
#else
    REQUIRE(images == 1 && image_closes == 1 && windows == 2 && window_closes == 2);
    REQUIRE(textures == 2 && texture_closes == 2);
#endif
    REQUIRE(live_image == NULL && loaded_image == NULL && live_texture == 0);
#ifdef AUDIT_RAYLIB_HEADLESS
    puts("PASS raylib: exactly one native release per audited image and PNG buffer");
#else
    puts("PASS raylib: exactly one native release per audited image, texture and window");
#endif
}

#endif /* AUDIT_RAYLIB_MESA */
#else
#error "select a native fixture with AUDIT_SDL3, AUDIT_GLFW, or AUDIT_RAYLIB_*"
#endif
