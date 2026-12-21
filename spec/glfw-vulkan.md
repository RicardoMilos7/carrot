# GLFW Vulkan presentation boundary (#1301)

The optional `glfw` official package loads GLFW 3.4 without linking or
installing a Vulkan loader. This package is independent of Radish and
does not modify its native window backend. Use GLFW's
`glfwGetRequiredInstanceExtensions` before creating the external Vulkan
instance and choose `ClientApi.None` for the target window.

- `with_vulkan_surface` checks the session's window identifier, rejects a
  duplicate active surface and reports unsupported loaders, platforms, and
  instance dispatch. It uses GLFW's Vulkan loader to resolve
  `vkDestroySurfaceKHR` before `glfwCreateWindowSurface`. Both calls use
  default allocation callbacks. Preserve Vulkan status codes for creation
  failures.
- The surface is not an owning return value. The synchronous callback
  borrows it and can still poll and operate on the session. While it runs,
  window close and a second surface for that window are rejected. Surface
  cleanup precedes releasing its window guard in both success and error
  results. Carrot panics abort, not unwind, and do not run this cleanup.
- Crossing the FFI boundary is unsafe. The caller must pass a live
  `VkInstance`, keep its loader and instance alive until the method
  returns, and ensure the callback leaves behind no users of the surface.
  This includes destroying swapchains before returning and never
  independently destroying or retaining the raw surface. Callers must
  satisfy Vulkan's external synchronization requirements.
- The declared handle ABI is the pointer representation on Carrot's
  supported 64-bit Linux, Windows and macOS native targets. The native
  smoke fixture asserts this against installed Vulkan headers. The
  Null GLFW platform is useful for window-unit checks, not presentation.

Sources: [GLFW 3.4 Vulkan guide](https://www.glfw.org/docs/3.4/vulkan_guide.html)
and [Khronos surface destruction contract](https://registry.khronos.org/vulkan/specs/latest/man/html/vkDestroySurfaceKHR.html).
