// Optional protected callback bridge, built against the same system Lua 5.4
// library passed to the Carrot State. Lua catches its own errors in C; it
// never jumps over a live Carrot callback frame.
#include <stddef.h>
#include <stdint.h>
#include <lua.h>
#include <lauxlib.h>

#if LUA_VERSION_NUM != 504
#error "Carrot's Lua worker bridge requires Lua 5.4"
#endif
_Static_assert(sizeof(lua_Integer) == 8, "default Lua integer ABI required");
_Static_assert(sizeof(lua_Number) == 8, "default Lua number ABI required");

#ifdef _WIN32
#define EXPORT __declspec(dllexport)
#else
#define EXPORT __attribute__((visibility("default")))
#endif

enum { CL_LIMIT = 65536 };
typedef int (*cl_worker)(void*, const uint8_t*, size_t, uint8_t*, size_t, size_t*);
typedef struct { cl_worker run; void *context; } cl_binding;
typedef struct { cl_binding binding; const char *name; } cl_request;

EXPORT uint32_t carrot_lua_worker_abi(void) { return 1; }
EXPORT uintptr_t carrot_lua_worker_runtime(void) { return (uintptr_t)lua_gettop; }

static int cl_dispatch(lua_State *lua) {
    const cl_binding *binding = lua_touserdata(lua, lua_upvalueindex(1));
    if (lua_gettop(lua) != 1 || lua_type(lua, 1) != LUA_TSTRING) {
        return luaL_error(lua, "Carrot worker expects exactly one byte string");
    }
    size_t input_size = 0;
    const uint8_t *input = (const uint8_t *)lua_tolstring(lua, 1, &input_size);
    if (input_size > CL_LIMIT) return luaL_error(lua, "Carrot worker input exceeds 65536 bytes");

    // Allocate and anchor output before calling Carrot. Only C calls
    // potentially-raising Lua functions; the callback returns normally.
    uint8_t *output = lua_newuserdatauv(lua, CL_LIMIT, 0);
    size_t output_size = 0;
    int status = binding->run(binding->context, input, input_size, output, CL_LIMIT, &output_size);
    if (output_size > CL_LIMIT) return luaL_error(lua, "invalid Carrot worker reply");
    lua_pushlstring(lua, (const char *)output, output_size);
    if (status != 0) return lua_error(lua);
    return 1;
}

static int cl_install(lua_State *lua) {
    const cl_request *request = lua_touserdata(lua, 1);
    lua_pushglobaltable(lua);
    lua_pushstring(lua, request->name);
    cl_binding *binding = lua_newuserdatauv(lua, sizeof(*binding), 0);
    *binding = request->binding;
    lua_pushcclosure(lua, cl_dispatch, 1);
    // Do not invoke user metatables. On failure no Lua code can retain
    // the closure, so the caller may drop the unregistered context.
    lua_rawset(lua, -3);
    return 0;
}

EXPORT int carrot_lua_worker_bind(lua_State *lua, const char *name, cl_worker worker, void *context) {
    if (!lua || !name || !worker || !context) return LUA_ERRRUN;
    if (!lua_checkstack(lua, 2)) return LUA_ERRMEM;
    cl_request request = {{worker, context}, name};
    lua_pushcfunction(lua, cl_install);
    lua_pushlightuserdata(lua, &request);
    return lua_pcall(lua, 1, 0, 1);
}
