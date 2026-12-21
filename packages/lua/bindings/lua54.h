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
// Reviewed typed value, private userdata and error ABI.
double lua_version(lua_State *L);
int lua_getglobal(lua_State *L, const char *name);
void lua_createtable(lua_State *L, int array, int records);
int lua_rawget(lua_State *L, int idx);
void lua_rawset(lua_State *L, int idx);
void lua_pushboolean(lua_State *L, int value);
void lua_pushinteger(lua_State *L, int64_t value);
void lua_pushnumber(lua_State *L, double value);
const char *lua_pushlstring(lua_State *L, const char *value, size_t length);
void *lua_newuserdatauv(lua_State *L, size_t size, int values);
void lua_pushlightuserdata(lua_State *L, void *value);
void *lua_touserdata(lua_State *L, int idx);
int lua_error(lua_State *L);
void luaL_traceback(lua_State *L, lua_State *thread, const char *message, int level);
