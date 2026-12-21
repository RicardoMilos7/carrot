// Validation-only Vulkan fixture. No driver, layers, or headers ship with GLFW.
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdatomic.h>
#include <vulkan/vulkan.h>

#ifdef _WIN32
#define EXPORT __declspec(dllexport)
#else
#define EXPORT
#endif

_Static_assert(sizeof(VkInstance) == sizeof(void*), "VkInstance native ABI");
_Static_assert(VK_USE_64_BIT_PTR_DEFINES == 1, "VkSurfaceKHR uses a 64-bit pointer");
_Static_assert(sizeof(VkSurfaceKHR) == sizeof(void*), "VkSurfaceKHR native ABI");

static atomic_int validation_errors;

static VKAPI_ATTR VkBool32 VKAPI_CALL validate(
    VkDebugUtilsMessageSeverityFlagBitsEXT severity,
    VkDebugUtilsMessageTypeFlagsEXT type,
    const VkDebugUtilsMessengerCallbackDataEXT *data,
    void *user
) {
    (void)severity;
    (void)type;
    (void)user;
    atomic_fetch_add(&validation_errors, 1);
    fprintf(stderr, "Vulkan validation error: %s\n", data->pMessage);
    return VK_FALSE;
}

EXPORT VkInstance carrot_glfw_fixture_instance(const char *const *names, uint32_t count) {
    if (!names || count == 0 || count > 64) return VK_NULL_HANDLE;
    atomic_store(&validation_errors, 0);
    const char *extensions[66];
    for (uint32_t i = 0; i < count; ++i) extensions[i] = names[i];
    const int validation = getenv("CARROT_TEST_VULKAN_VALIDATION") != NULL;
    if (validation) extensions[count++] = VK_EXT_DEBUG_UTILS_EXTENSION_NAME;

    VkInstanceCreateFlags flags = 0;
#ifdef __APPLE__
    extensions[count++] = VK_KHR_PORTABILITY_ENUMERATION_EXTENSION_NAME;
    flags = VK_INSTANCE_CREATE_ENUMERATE_PORTABILITY_BIT_KHR;
#endif

    VkDebugUtilsMessengerCreateInfoEXT monitor = {
        .sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT,
        .messageSeverity = VK_DEBUG_UTILS_MESSAGE_SEVERITY_ERROR_BIT_EXT,
        .messageType = VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT |
                       VK_DEBUG_UTILS_MESSAGE_TYPE_VALIDATION_BIT_EXT |
                       VK_DEBUG_UTILS_MESSAGE_TYPE_PERFORMANCE_BIT_EXT,
        .pfnUserCallback = validate,
    };
    const char *layer = "VK_LAYER_KHRONOS_validation";
    VkApplicationInfo application = {
        .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
        .pApplicationName = "Carrot GLFW Vulkan conformance",
        .apiVersion = VK_API_VERSION_1_0,
    };
    VkInstanceCreateInfo create = {
        .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
        .pNext = validation ? &monitor : NULL,
        .flags = flags,
        .pApplicationInfo = &application,
        .enabledLayerCount = validation ? 1 : 0,
        .ppEnabledLayerNames = validation ? &layer : NULL,
        .enabledExtensionCount = count,
        .ppEnabledExtensionNames = extensions,
    };
    VkInstance instance = VK_NULL_HANDLE;
    VkResult status = vkCreateInstance(&create, NULL, &instance);
    if (status != VK_SUCCESS) {
        fprintf(stderr, "vkCreateInstance failed: %d\n", status);
        return VK_NULL_HANDLE;
    }
    return instance;
}

EXPORT int carrot_glfw_fixture_can_present(VkInstance instance, VkSurfaceKHR surface) {
    uint32_t count = 0;
    if (vkEnumeratePhysicalDevices(instance, &count, NULL) != VK_SUCCESS || count == 0 || count > 64) {
        return 0;
    }
    VkPhysicalDevice devices[64];
    if (vkEnumeratePhysicalDevices(instance, &count, devices) != VK_SUCCESS) return 0;
    for (uint32_t i = 0; i < count; ++i) {
        VkSurfaceCapabilitiesKHR caps;
        if (vkGetPhysicalDeviceSurfaceCapabilitiesKHR(devices[i], surface, &caps) != VK_SUCCESS) continue;
        if (caps.minImageCount == 0) continue;
        uint32_t families = 0;
        vkGetPhysicalDeviceQueueFamilyProperties(devices[i], &families, NULL);
        for (uint32_t j = 0; j < families; ++j) {
            VkBool32 supported = VK_FALSE;
            if (vkGetPhysicalDeviceSurfaceSupportKHR(devices[i], j, surface, &supported) == VK_SUCCESS && supported) {
                return 1;
            }
        }
    }
    return 0;
}

EXPORT int carrot_glfw_fixture_destroy(VkInstance instance) {
    vkDestroyInstance(instance, NULL);
    return atomic_load(&validation_errors);
}
