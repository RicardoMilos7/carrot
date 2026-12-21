// Linux native conformance shim. It supplies a tracked allocator to the real
// Lua runtime and counts every State::Drop call; Lua evaluation is not stubbed.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stddef.h>
#include <stdlib.h>
#include <lua.h>
#include <lauxlib.h>

static size_t open_states;
static size_t close_calls;
static size_t blocks;
static size_t bytes;
static lua_State *active;

static void *tracked(void *user, void *original, size_t previous, size_t count) {
    (void)user;
    if (count == 0) {
        if (original) {
            if (blocks == 0 || bytes < previous) abort();
            --blocks;
            bytes -= previous;
            free(original);
        }
        return NULL;
    }
    const int resizing = original != NULL;
    void *result = realloc(original, count);
    if (!result) return NULL;
    if (resizing) {
        if (bytes < previous) abort();
        bytes -= previous;
    } else {
        ++blocks;
    }
    bytes += count;
    return result;
}

lua_State *luaL_newstate(void) {
    if (active || blocks || bytes) abort();
    active = lua_newstate(tracked, NULL);
    if (active) ++open_states;
    return active;
}

void lua_close(lua_State *state) {
    if (!state || active != state || !blocks || !bytes) abort();
    void (*close_native)(lua_State *) = (void (*)(lua_State *))dlsym(RTLD_NEXT, "lua_close");
    if (!close_native) abort();
    close_native(state);
    active = NULL;
    ++close_calls;
    if (blocks || bytes) abort();
}

size_t carrot_lua_test_initializations(void) { return open_states; }
size_t carrot_lua_test_closes(void) { return close_calls; }
size_t carrot_lua_test_live_allocations(void) { return blocks; }
