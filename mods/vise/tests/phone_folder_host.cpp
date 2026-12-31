// Runs one case of tests/phone_folder.luau in the bundled Luau VM, with scripts/vise_phone_folder.luau
// ready to load in the same globals (tests/phone_folder.rs passes both sources).

#include "luacode.h"
#include "lua.h"
#include "lualib.h"

#include <cstdlib>
#include <memory>
#include <string>

namespace {

struct Source {
    const char* text;
    std::size_t len;
};

// Leaves the chunk's function on the stack, or an error message.
bool load(lua_State* L, const char* chunk_name, const Source& source)
{
    std::size_t len = 0u;
    const std::unique_ptr<char, decltype(&std::free)> bytecode(
        luau_compile(source.text, source.len, nullptr, &len), &std::free);
    return luau_load(L, chunk_name, bytecode.get(), len, 0) == LUA_OK;
}

int run_folder_script(lua_State* L)
{
    const auto* folder = static_cast<const Source*>(lua_tolightuserdata(L, lua_upvalueindex(1)));
    if (!load(L, "=vise_phone_folder", *folder))
        lua_error(L);
    lua_call(L, 0, 0);
    return 0;
}

} // namespace

// Null when the case passes, else why it failed (valid until the thread's next case).
extern "C" const char* vise_phone_folder_test(const char* name, const char* cases, std::size_t cases_len,
                                              const char* folder, std::size_t folder_len)
{
    thread_local std::string failure;
    Source folder_source{folder, folder_len};
    const std::unique_ptr<lua_State, decltype(&lua_close)> state(luaL_newstate(), &lua_close);
    lua_State* L = state.get();
    luaL_openlibs(L);
    lua_pushlightuserdata(L, &folder_source);
    lua_pushcclosure(L, run_folder_script, "run_folder_script", 1);
    lua_setglobal(L, "run_folder_script");

    bool ok = load(L, "=phone_folder_cases", {cases, cases_len}) && lua_pcall(L, 0, 1, 0) == LUA_OK;
    if (ok) {
        lua_pushstring(L, name);
        ok = lua_pcall(L, 1, 0, 0) == LUA_OK;
    }
    if (ok)
        return nullptr;
    const char* why = lua_tostring(L, -1);
    failure = why ? why : "unknown error";
    return failure.c_str();
}
