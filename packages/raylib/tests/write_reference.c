// Generates the golden PNG using only the upstream 5.5 C API.
#include <stddef.h>
#include <raylib.h>
_Static_assert(sizeof(Color) == 4, "Color ABI");
_Static_assert(sizeof(Vector2) == 8, "Vector2 ABI");
_Static_assert(sizeof(Vector3) == 12, "Vector3 ABI");
_Static_assert(sizeof(Vector4) == 16, "Vector4 ABI");
_Static_assert(sizeof(Rectangle) == 16, "Rectangle ABI");
_Static_assert(sizeof(Camera2D) == 24, "Camera2D ABI");
_Static_assert(sizeof(Camera3D) == 44, "Camera3D ABI");
_Static_assert(sizeof(Image) == 24, "Image ABI");
_Static_assert(sizeof(Texture2D) == 20, "Texture2D ABI");
_Static_assert(sizeof(Font) == 48, "Font ABI");
_Static_assert(sizeof(Mesh) == 120, "Mesh ABI");
_Static_assert(sizeof(Model) == 120, "Model ABI");
_Static_assert(sizeof(Sound) == 40, "Sound ABI");
_Static_assert(offsetof(Color, a) == 3, "Color.a ABI");
_Static_assert(offsetof(Vector2, y) == 4, "Vector2.y ABI");
_Static_assert(offsetof(Vector3, z) == 8, "Vector3.z ABI");
_Static_assert(offsetof(Vector4, w) == 12, "Vector4.w ABI");
_Static_assert(offsetof(Rectangle, height) == 12, "Rectangle.height ABI");
_Static_assert(offsetof(Camera2D, zoom) == 20, "Camera2D.zoom ABI");
_Static_assert(offsetof(Camera3D, projection) == 40, "Camera3D.projection ABI");
_Static_assert(offsetof(Image, width) == 8, "Image.width ABI");
_Static_assert(offsetof(Texture2D, format) == 16, "Texture2D.format ABI");
_Static_assert(offsetof(Font, recs) == 32, "Font.recs ABI");
_Static_assert(offsetof(Mesh, vboId) == 112, "Mesh.vboId ABI");
_Static_assert(offsetof(Model, bindPose) == 112, "Model.bindPose ABI");
_Static_assert(offsetof(Sound, frameCount) == 32, "Sound.frameCount ABI");
int main(int argc, char **argv) {
    if (argc != 2) return 2;
    Camera2D camera = {{4.0f, 6.0f}, {2.0f, -1.0f}, 0.0f, 2.0f};
    Vector2 screen = GetWorldToScreen2D((Vector2){12.0f, 4.0f}, camera);
    Vector2 world = GetScreenToWorld2D(screen, camera);
    if (screen.x != 24.0f || screen.y != 16.0f || world.x != 12.0f || world.y != 4.0f) return 1;
    Image image = GenImageColor(5, 3, (Color){14, 23, 40, 255});
    if (!IsImageValid(image)) return 1;
    ImageDrawRectangle(&image, 1, 1, 3, 1, (Color){238, 100, 53, 255});
    int result = ExportImage(image, argv[1]) ? 0 : 1;
    UnloadImage(image);
    return result;
}
