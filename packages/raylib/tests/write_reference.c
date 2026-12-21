// Generates the golden PNG using only the upstream 5.5 C API.
#include <stddef.h>
#include <stdint.h>
#include <raylib.h>

/* Mirror the Carrot layout test against the actual upstream header. */
#define LAYOUT(t, s, a) _Static_assert(sizeof(t) == s && _Alignof(t) == a, #t " ABI")
#define FIELD(t, f, o) _Static_assert(offsetof(t, f) == o, #t "." #f " offset")
LAYOUT(Color, 4, 1);
FIELD(Color, r, 0);
FIELD(Color, g, 1);
FIELD(Color, b, 2);
FIELD(Color, a, 3);
LAYOUT(Vector2, 8, 4);
FIELD(Vector2, x, 0);
FIELD(Vector2, y, 4);
LAYOUT(Vector3, 12, 4);
FIELD(Vector3, x, 0);
FIELD(Vector3, y, 4);
FIELD(Vector3, z, 8);
LAYOUT(Vector4, 16, 4);
FIELD(Vector4, x, 0);
FIELD(Vector4, y, 4);
FIELD(Vector4, z, 8);
FIELD(Vector4, w, 12);
LAYOUT(Rectangle, 16, 4);
FIELD(Rectangle, x, 0);
FIELD(Rectangle, y, 4);
FIELD(Rectangle, width, 8);
FIELD(Rectangle, height, 12);
LAYOUT(Camera2D, 24, 4);
FIELD(Camera2D, offset, 0);
FIELD(Camera2D, target, 8);
FIELD(Camera2D, rotation, 16);
FIELD(Camera2D, zoom, 20);
LAYOUT(Camera3D, 44, 4);
FIELD(Camera3D, position, 0);
FIELD(Camera3D, target, 12);
FIELD(Camera3D, up, 24);
FIELD(Camera3D, fovy, 36);
FIELD(Camera3D, projection, 40);
LAYOUT(Image, 24, 8);
FIELD(Image, data, 0);
FIELD(Image, width, 8);
FIELD(Image, height, 12);
FIELD(Image, mipmaps, 16);
FIELD(Image, format, 20);
LAYOUT(Texture2D, 20, 4);
FIELD(Texture2D, id, 0);
FIELD(Texture2D, width, 4);
FIELD(Texture2D, height, 8);
FIELD(Texture2D, mipmaps, 12);
FIELD(Texture2D, format, 16);
LAYOUT(Font, 48, 8);
FIELD(Font, baseSize, 0);
FIELD(Font, glyphCount, 4);
FIELD(Font, glyphPadding, 8);
FIELD(Font, texture, 12);
FIELD(Font, recs, 32);
FIELD(Font, glyphs, 40);
LAYOUT(Mesh, 120, 8);
FIELD(Mesh, vertexCount, 0);
FIELD(Mesh, triangleCount, 4);
FIELD(Mesh, vertices, 8);
FIELD(Mesh, texcoords, 16);
FIELD(Mesh, texcoords2, 24);
FIELD(Mesh, normals, 32);
FIELD(Mesh, tangents, 40);
FIELD(Mesh, colors, 48);
FIELD(Mesh, indices, 56);
FIELD(Mesh, animVertices, 64);
FIELD(Mesh, animNormals, 72);
FIELD(Mesh, boneIds, 80);
FIELD(Mesh, boneWeights, 88);
FIELD(Mesh, boneMatrices, 96);
FIELD(Mesh, boneCount, 104);
FIELD(Mesh, vaoId, 108);
FIELD(Mesh, vboId, 112);
LAYOUT(Model, 120, 8);
FIELD(Model, transform, 0);
FIELD(Model, meshCount, 64);
FIELD(Model, materialCount, 68);
FIELD(Model, meshes, 72);
FIELD(Model, materials, 80);
FIELD(Model, meshMaterial, 88);
FIELD(Model, boneCount, 96);
FIELD(Model, bones, 104);
FIELD(Model, bindPose, 112);
LAYOUT(Wave, 24, 8);
FIELD(Wave, frameCount, 0);
FIELD(Wave, sampleRate, 4);
FIELD(Wave, sampleSize, 8);
FIELD(Wave, channels, 12);
FIELD(Wave, data, 16);
LAYOUT(Sound, 40, 8);
FIELD(Sound, stream, 0);
FIELD(Sound, frameCount, 32);
#undef FIELD
#undef LAYOUT

int main(int argc, char **argv) {
    if (argc != 2 && argc != 3) return 2;
    /* Match the independent typed round trip, including nonopaque alpha. */
    const uint32_t packed = UINT32_C(0x7e016583);
    Color color = GetColor(packed);
    if (color.r != 126 || color.g != 1 || color.b != 101 || color.a != 131 ||
        (uint32_t)ColorToInt(color) != packed) return 1;
    Camera2D camera = {{4.0f, 6.0f}, {2.0f, -1.0f}, 0.0f, 2.0f};
    Vector2 screen = GetWorldToScreen2D((Vector2){12.0f, 4.0f}, camera);
    Vector2 world = GetScreenToWorld2D(screen, camera);
    if (screen.x != 24.0f || screen.y != 16.0f || world.x != 12.0f || world.y != 4.0f) return 1;
    Image image = GenImageColor(5, 3, (Color){14, 23, 40, 255});
    if (!IsImageValid(image)) return 1;
    ImageDrawRectangle(&image, 1, 1, 3, 1, (Color){238, 100, 53, 255});
    int result = ExportImage(image, argv[1]) ? 0 : 1;
    if (result == 0 && argc == 3) {
        Image crop = ImageFromImage(image, (Rectangle){2.0f, 1.0f, 3.0f, 2.0f});
        result = IsImageValid(crop) && crop.width == 3 && crop.height == 2 &&
                         ExportImage(crop, argv[2]) ? 0 : 1;
        if (crop.data) UnloadImage(crop);
    }
    UnloadImage(image);
    return result;
}
