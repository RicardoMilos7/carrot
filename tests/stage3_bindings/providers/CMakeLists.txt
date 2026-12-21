cmake_minimum_required(VERSION 3.22)
project(carrot_stage3_headless_providers LANGUAGES C CXX)

# Cocoa sources are compiled in more than one child project. Initialize
# Objective-C at the root so all targets have its generator rules.
if(APPLE)
    enable_language(OBJC)
endif()

# Compile only the pinned runtime libraries, without fetching dependencies or
# building upstream examples, tests, or any display-dependent fixtures.
set(BUILD_SHARED_LIBS ON CACHE BOOL "" FORCE)
set(FETCHCONTENT_FULLY_DISCONNECTED ON CACHE BOOL "" FORCE)
set(SDL_SHARED ON CACHE BOOL "" FORCE)
set(SDL_STATIC OFF CACHE BOOL "" FORCE)
set(SDL_FRAMEWORK OFF CACHE BOOL "" FORCE)
set(SDL_INSTALL OFF CACHE BOOL "" FORCE)
set(SDL_DUMMYAUDIO ON CACHE BOOL "" FORCE)
set(SDL_DUMMYVIDEO ON CACHE BOOL "" FORCE)
set(SDL_TESTS OFF CACHE BOOL "" FORCE)
set(SDL_TEST_LIBRARY OFF CACHE BOOL "" FORCE)
set(SDL_EXAMPLES OFF CACHE BOOL "" FORCE)
set(GLFW_BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
set(GLFW_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(GLFW_BUILD_DOCS OFF CACHE BOOL "" FORCE)
set(GLFW_INSTALL OFF CACHE BOOL "" FORCE)
if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    set(SDL_X11 OFF CACHE BOOL "" FORCE)
    set(SDL_WAYLAND OFF CACHE BOOL "" FORCE)
    set(SDL_UNIX_CONSOLE_BUILD ON CACHE BOOL "" FORCE)
    set(GLFW_BUILD_X11 OFF CACHE BOOL "" FORCE)
    set(GLFW_BUILD_WAYLAND OFF CACHE BOOL "" FORCE)
endif()

add_subdirectory("${STAGE3_SDK_ROOT}/sdl" sdl EXCLUDE_FROM_ALL)
add_subdirectory("${STAGE3_SDK_ROOT}/box2d" box2d EXCLUDE_FROM_ALL)
add_subdirectory("${STAGE3_SDK_ROOT}/glfw" glfw EXCLUDE_FROM_ALL)

# Build a top-level project, not the SDKs' subdirectory projects by bare name.
# The Visual Studio generator can otherwise hand MSBuild a .vcxproj path
# relative to the build root, where none of those SDK projects exists.
add_custom_target(carrot_stage3_providers)
add_dependencies(carrot_stage3_providers SDL3-shared box2d glfw)

# Use CMake's paths rather than searching by filename or falling back to
# system providers. On Windows the link file is a separate import library.
file(GENERATE OUTPUT "${CMAKE_BINARY_DIR}/providers-$<CONFIG>.txt"
    CONTENT "$<TARGET_FILE:SDL3-shared>\n$<TARGET_LINKER_FILE:SDL3-shared>\n$<TARGET_FILE:box2d>\n$<TARGET_LINKER_FILE:box2d>\n$<TARGET_FILE:glfw>\n$<TARGET_LINKER_FILE:glfw>\n")
