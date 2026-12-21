// Exercise hidden-window recreation through upstream raylib, not Carrot.
#include <assert.h>
#include <raylib.h>

int main(void) {
    Image image = GenImageColor(16, 16, RAYWHITE);
    assert(IsImageValid(image));

    for (int window = 0; window < 2; ++window) {
        SetConfigFlags(FLAG_WINDOW_HIDDEN);
        InitWindow(160, 90, "Native raylib lifetime reference");
        assert(IsWindowReady());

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
