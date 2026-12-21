// Build and run against upstream GLFW 3.4, without needing OpenGL or a display.
#define GLFW_INCLUDE_NONE
#include <GLFW/glfw3.h>
#include <stddef.h>
#include <stdio.h>

/* Mirror the Carrot layout test against the actual upstream header. */
#define LAYOUT(t, s, a) _Static_assert(sizeof(t) == s && _Alignof(t) == a, #t " ABI")
#define FIELD(t, f, o) _Static_assert(offsetof(t, f) == o, #t "." #f " offset")
LAYOUT(GLFWvidmode, 24, 4);
FIELD(GLFWvidmode, width, 0);
FIELD(GLFWvidmode, height, 4);
FIELD(GLFWvidmode, redBits, 8);
FIELD(GLFWvidmode, greenBits, 12);
FIELD(GLFWvidmode, blueBits, 16);
FIELD(GLFWvidmode, refreshRate, 20);
LAYOUT(GLFWgamepadstate, 40, 4);
FIELD(GLFWgamepadstate, buttons, 0);
FIELD(GLFWgamepadstate, axes, 16);
#undef FIELD
#undef LAYOUT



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
    int monitors = 0;
    GLFWmonitor** list = glfwGetMonitors(&monitors);
    if (monitors != 1 || !list || list[0] != glfwGetPrimaryMonitor()) {
        glfwTerminate();
        return 4;
    }
    const GLFWvidmode* current = glfwGetVideoMode(list[0]);
    if (!current) {
        glfwTerminate();
        return 5;
    }
    GLFWvidmode mode = *current;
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
    printf("Monitor: %d x %d, %d Hz\n", mode.width, mode.height, mode.refreshRate);
    return 0;
}
