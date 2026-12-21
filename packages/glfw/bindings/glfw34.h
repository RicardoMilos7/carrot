// Reviewed GLFW 3.4 ABI subset. See upstream include/GLFW/glfw3.h.
typedef struct GLFWwindow GLFWwindow;
typedef struct GLFWmonitor GLFWmonitor;
typedef struct GLFWvidmode {
    int width, height, redBits, greenBits, blueBits, refreshRate;
} GLFWvidmode;
typedef struct GLFWgamepadstate {
    unsigned char buttons[15];
    float axes[6];
} GLFWgamepadstate;
typedef void (*GLFWerrorfun)(int, const char *);
typedef void (*GLFWglproc)(void);
void glfwGetVersion(int *major, int *minor, int *revision);
int glfwGetError(const char **description);
GLFWerrorfun glfwSetErrorCallback(GLFWerrorfun callback);
void glfwInitHint(int hint, int value);
int glfwInit(void);
void glfwTerminate(void);
void glfwDefaultWindowHints(void);
void glfwWindowHint(int hint, int value);
GLFWwindow *glfwCreateWindow(int width, int height, const char *title, GLFWmonitor *monitor, GLFWwindow *share);
void glfwDestroyWindow(GLFWwindow *window);
void glfwGetWindowSize(GLFWwindow *window, int *width, int *height);
void glfwGetFramebufferSize(GLFWwindow *window, int *width, int *height);
int glfwGetWindowAttrib(GLFWwindow *window, int attrib);
void glfwSetWindowSize(GLFWwindow *window, int width, int height);
int glfwWindowShouldClose(GLFWwindow *window);
void glfwSetWindowShouldClose(GLFWwindow *window, int value);
void glfwPollEvents(void);
int glfwGetKey(GLFWwindow *window, int key);
int glfwGetMouseButton(GLFWwindow *window, int button);
void glfwGetCursorPos(GLFWwindow *window, double *xpos, double *ypos);
int glfwGetGamepadState(int jid, GLFWgamepadstate *state);
GLFWmonitor *glfwGetPrimaryMonitor(void);
GLFWmonitor **glfwGetMonitors(int *count);
const GLFWvidmode *glfwGetVideoMode(GLFWmonitor *monitor);
void glfwMakeContextCurrent(GLFWwindow *window);
void glfwSwapBuffers(GLFWwindow *window);
void glfwSwapInterval(int interval);
GLFWglproc glfwGetProcAddress(const char *procname);
int glfwVulkanSupported(void);
const char **glfwGetRequiredInstanceExtensions(unsigned int *count);
// Supported native targets use Vulkan's 64-bit pointer handle ABI.
typedef void (*GLFWvkproc)(void);
typedef struct VkInstance_T *VkInstance;
typedef struct VkSurfaceKHR_T *VkSurfaceKHR;
typedef struct VkAllocationCallbacks VkAllocationCallbacks;
GLFWvkproc glfwGetInstanceProcAddress(VkInstance instance, const char *procname);
int glfwCreateWindowSurface(VkInstance instance, GLFWwindow *window,
                            const VkAllocationCallbacks *allocator, VkSurfaceKHR *surface);
