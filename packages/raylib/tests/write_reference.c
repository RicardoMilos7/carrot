// Generates the golden PNG using only the upstream 5.5 C API.
#include <stddef.h>
#include <raylib.h>
_Static_assert(sizeof(Color) == 4, "Color ABI");
_Static_assert(sizeof(Vector2) == 8, "Vector2 ABI");
_Static_assert(sizeof(Vector3) == 12, "Vector3 ABI");
_Static_assert(sizeof(Image) == 24, "Image ABI");
_Static_assert(offsetof(Image, width) == 8, "Image.width ABI");
_Static_assert(sizeof(Texture2D) == 20, "Texture2D ABI");
int main(int argc, char **argv) {
    if (argc != 2) return 2;
    Image image = GenImageColor(5, 3, (Color){14, 23, 40, 255});
    if (!IsImageValid(image)) return 1;
    ImageDrawRectangle(&image, 1, 1, 3, 1, (Color){238, 100, 53, 255});
    int result = ExportImage(image, argv[1]) ? 0 : 1;
    UnloadImage(image);
    return result;
}
