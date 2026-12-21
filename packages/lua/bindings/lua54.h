// Reviewed Lua 5.4 ABI subset. See Lua 5.4 lua.h and lauxlib.h.
#include <stddef.h>
#include <stdint.h>
typedef struct lua_State lua_State;
typedef intptr_t lua_KContext;
typedef int (*lua_CFunction)(lua_State *);
typedef int (*lua_KFunction)(lua_State *, int, lua_KContext);
lua_State *luaL_newstate(void);
void lua_close(lua_State *L);
int luaL_loadbufferx(lua_State *L, const char *buffer, size_t size, const char *name, const char *mode);
int lua_pcallk(lua_State *L, int nargs, int nresults, int msgh, lua_KContext ctx, lua_KFunction k);
int lua_gettop(lua_State *L);
void lua_settop(lua_State *L, int idx);
int lua_type(lua_State *L, int idx);
int lua_toboolean(lua_State *L, int idx);
int lua_isinteger(lua_State *L, int idx);
int64_t lua_tointegerx(lua_State *L, int idx, int *isnum);
double lua_tonumberx(lua_State *L, int idx, int *isnum);
const char *lua_tolstring(lua_State *L, int idx, size_t *len);
int lua_checkstack(lua_State *L, int n);
void lua_pushnil(lua_State *L);
int lua_next(lua_State *L, int idx);
void lua_pushcclosure(lua_State *L, lua_CFunction fn, int n);
int luaopen_base(lua_State *L);
int luaopen_debug(lua_State *L);
