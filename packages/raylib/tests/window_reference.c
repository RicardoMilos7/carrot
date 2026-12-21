// Exercise hidden-window recreation through upstream raylib, not Carrot.
#if defined(__linux__)
#define _GNU_SOURCE
#endif
#include <assert.h>
#include <raylib.h>
#include <string.h>
#if defined(__linux__)
#include "../../../tests/stage3_bindings/mesa_active_pin.h"
#endif

static void deliberately_leak_image(void) {
    Image image = GenImageColor(17, 17, RAYWHITE);
    assert(IsImageValid(image));
    /* Test-only positive control: forget exactly 17*17*4 native pixel bytes.
       Do not create a GL context, so this control cannot pass on a GL leak. */
}

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--leak-image") == 0) {
        deliberately_leak_image();
        return 0;
    }
    if (argc != 1) return 2;

    Image image = GenImageColor(16, 16, RAYWHITE);
    assert(IsImageValid(image));

    for (int window = 0; window < 2; ++window) {
        SetConfigFlags(FLAG_WINDOW_HIDDEN);
        InitWindow(160, 90, "Native raylib lifetime reference");
        assert(IsWindowReady());
#if defined(__linux__)
        pin_mesa_after_test_window();
#endif

        Texture2D texture = LoadTextureFromImage(image);
        assert(IsTextureValid(texture));
        for (int frame = 0; frame < 3; ++frame) {
            BeginDrawing();
            ClearBackground(BLACK);
            DrawTexture(texture, 8, 8, WHITE);
            EndDrawing();
        }

        UnloadTexture(texture);
        CloseWindow();
        assert(!IsWindowReady());
    }

    UnloadImage(image);
}
