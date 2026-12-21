// Build and run against upstream GLFW 3.4, without needing OpenGL or a display.
#define GLFW_INCLUDE_NONE
#include <GLFW/glfw3.h>
#include <stddef.h>
#include <stdio.h>

_Static_assert(sizeof(GLFWvidmode) == 24, "video mode size");
_Static_assert(offsetof(GLFWvidmode, height) == 4, "height offset");
_Static_assert(offsetof(GLFWvidmode, refreshRate) == 20, "refresh rate offset");
_Static_assert(sizeof(GLFWgamepadstate) == 40, "gamepad state size");
_Static_assert(offsetof(GLFWgamepadstate, buttons) == 0, "button offset");
_Static_assert(offsetof(GLFWgamepadstate, axes) == 16, "axis alignment");

static int error_code;
static int error_has_text;
static void capture_error(int code, const char* text) {
    error_code = code;
    error_has_text = text && *text;
}

int main(void) {
    int width = 0, height = 0;
    glfwSetErrorCallback(capture_error);
    glfwInitHint(GLFW_PLATFORM, GLFW_PLATFORM_NULL);
    if (!glfwInit()) return 1;
    glfwWindowHint(GLFW_CLIENT_API, GLFW_NO_API);
    glfwWindowHint(GLFW_VISIBLE, GLFW_FALSE);
    GLFWwindow* window = glfwCreateWindow(240, 160, "Null platform", NULL, NULL);
    if (!window) {
        glfwTerminate();
        return 2;
    }
    glfwSetWindowSize(window, 320, 200);
    glfwPollEvents();
    glfwGetWindowSize(window, &width, &height);
    error_code = 0;
    (void)glfwGetKey(window, 4096);
    int status = (width != 320 || height != 200 || error_code != GLFW_INVALID_ENUM || !error_has_text);
    glfwDestroyWindow(window);
    glfwTerminate();
    if (status) return 3;
    printf("GLFW null platform: %d x %d\n", width, height);
    return 0;
}
