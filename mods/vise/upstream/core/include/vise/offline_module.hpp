#pragma once

#include <algorithm>
#include <array>
#include <atomic>
#include <cstddef>
#include <cstring>
#include <filesystem>
#include <string>
#include <system_error>
#include <vector>

#ifdef _WIN32
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#else
#  include <dlfcn.h>
#  if defined(__GLIBC__)
#    include <link.h>
#  endif
#endif

// WingVIn: told of every plugin DLL that is loaded.
#ifdef _WIN32
inline void (*on_module_loaded)(HMODULE) noexcept = nullptr;
#endif

class OfflineModule {
public:
    explicit OfflineModule(const std::filesystem::path& file,
                           bool shadow = false,
                           const std::filesystem::path& extra_dll_dir = {},
                           const std::vector<std::filesystem::path>& extra_search_dirs = {})
        : path_(file), shadow_(shadow)
    {
        if (path_.empty()) {
            error_message_ = "module path is empty";
            return;
        }
        std::filesystem::path load_path = path_;
        if (!load_path.empty() && !load_path.is_absolute()) {
            std::error_code ec;
            const auto resolved = std::filesystem::absolute(load_path, ec);
            if (!ec && !resolved.empty())
                load_path = resolved;
        }
#ifdef _WIN32
        const auto source_dir = shadow ? load_path.parent_path().parent_path()
                                       : std::filesystem::path{};
        const auto cookie = shadow ? AddDllDirectory(source_dir.c_str()) : nullptr;
        std::vector<DLL_DIRECTORY_COOKIE> search_cookies;
        const auto add_search_dir = [&search_cookies](const std::filesystem::path& dir) {
            if (dir.empty())
                return;
            std::error_code ec;
            auto abs_dir = std::filesystem::absolute(dir, ec);
            if (ec || abs_dir.empty() || !std::filesystem::is_directory(abs_dir, ec))
                return;
            if (const auto search_cookie = AddDllDirectory(abs_dir.c_str()))
                search_cookies.push_back(search_cookie);
        };
        add_search_dir(extra_dll_dir);
        for (const auto& dir : extra_search_dirs)
            add_search_dir(dir);
        DWORD prior_mode = 0;
        const BOOL restore_error_mode = SetThreadErrorMode(
            GetThreadErrorMode() | SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX, &prior_mode);
        module_ = LoadLibraryExW(load_path.c_str(), nullptr,
                                 LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR |
                                 LOAD_LIBRARY_SEARCH_SYSTEM32 |
                                 ((cookie || !search_cookies.empty()) ?
                                      LOAD_LIBRARY_SEARCH_USER_DIRS :
                                      0));
        const DWORD code = module_ ? ERROR_SUCCESS : GetLastError();
        if (module_ && on_module_loaded) // WingVIn: port/title_regions.inc
            on_module_loaded(module_);
        if (restore_error_mode)
            SetThreadErrorMode(prior_mode, nullptr);
        for (const auto search_cookie : search_cookies)
            RemoveDllDirectory(search_cookie);
        if (cookie)
            RemoveDllDirectory(cookie);
        if (!module_) {
            error_code_ = static_cast<unsigned long>(code);
            std::array<char, 512> buffer{};
            const DWORD length = FormatMessageA(
                FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
                nullptr,
                code,
                0,
                buffer.data(),
                static_cast<DWORD>(buffer.size()),
                nullptr);
            if (length > 0) {
                std::size_t size = static_cast<std::size_t>(length);
                while (size > 0 && (buffer[size - 1] == '\r' || buffer[size - 1] == '\n' ||
                                    buffer[size - 1] == ' ' || buffer[size - 1] == '\t')) {
                    --size;
                }
                error_message_.assign(buffer.data(), size);
            }
        }
#else
        // The flat-load search directory is a Windows DLL concept; Linux only
        // honors explicit package dependency roots, as it did before packages.
        (void)extra_dll_dir;
        std::vector<std::filesystem::path> search_dirs;
        const auto add_search_dir = [&search_dirs](const std::filesystem::path& dir) {
            if (dir.empty())
                return;
            std::error_code ec;
            auto abs_dir = std::filesystem::absolute(dir, ec);
            if (ec || abs_dir.empty() || !std::filesystem::is_directory(abs_dir, ec))
                return;
            if (std::find(search_dirs.begin(), search_dirs.end(), abs_dir) == search_dirs.end())
                search_dirs.push_back(std::move(abs_dir));
        };
        for (const auto& dir : extra_search_dirs)
            add_search_dir(dir);

        // The retry loop is bounded by the libraries it can actually preload,
        // not a fixed count: a plugin with many independent siblings reveals
        // one per pass and must be able to drain the whole worklist.
        std::size_t candidate_count = 0u;
        for (const auto& dir : search_dirs) {
            std::error_code ec;
            for (std::filesystem::directory_iterator it(dir, ec), end; !ec && it != end;
                 it.increment(ec)) {
                const auto& candidate = it->path();
                if (std::filesystem::is_symlink(it->symlink_status(ec)))
                    continue;
                const auto name = candidate.filename().u8string();
                if (name.find(u8".so") != std::u8string::npos)
                    ++candidate_count;
            }
        }

        const auto try_load = [&](std::string& error) -> void* {
            dlerror();
            void* handle = dlopen(load_path.c_str(), RTLD_NOW | RTLD_LOCAL);
            if (!handle) {
                if (const char* message = dlerror())
                    error = message;
            }
            return handle;
        };

        // dlopen does not re-read LD_LIBRARY_PATH after startup, so a package
        // dependency directory has to be placed in the global scope directly.
        // Only libraries named by a loader error are preloaded: first the ones
        // the plugin names, then the ones a failed preload names, so a chain
        // libA -> libB settles over a few passes.
        std::string error;
        module_ = try_load(error);
        if (!module_ && !search_dirs.empty()) {
            std::vector<std::string> errors{error};
            for (std::size_t pass = 0; !module_ && pass <= candidate_count; ++pass) {
                bool progress = false;
                for (const auto& dir : search_dirs) {
                    std::error_code ec;
                    for (std::filesystem::directory_iterator it(dir, ec), end;
                         !ec && it != end; it.increment(ec)) {
                        const auto& candidate = it->path();
                        if (std::filesystem::is_symlink(it->symlink_status(ec)))
                            continue;
                        const auto name = candidate.filename().u8string();
                        if (name.find(u8".so") == std::u8string::npos)
                            continue;
                        const std::string filename(reinterpret_cast<const char*>(name.data()),
                                                   name.size());
                        const bool named = std::any_of(
                            errors.begin(), errors.end(),
                            [&filename](const std::string& message) {
                                return message.find(filename) != std::string::npos;
                            });
                        if (!named)
                            continue;
                        if (std::find(preloaded_paths_.begin(), preloaded_paths_.end(),
                                      candidate) != preloaded_paths_.end()) {
                            continue;
                        }
                        dlerror();
                        if (void* handle = dlopen(candidate.c_str(), RTLD_NOW | RTLD_GLOBAL)) {
                            preloaded_.push_back(handle);
                            preloaded_paths_.push_back(candidate);
                            progress = true;
                        } else if (const char* message = dlerror()) {
                            // The failure names the next missing library; a later
                            // pass preloads that one, then retries this file. A new
                            // name is progress even when nothing loaded this pass.
                            if (std::find(errors.begin(), errors.end(), message) == errors.end()) {
                                errors.emplace_back(message);
                                progress = true;
                            }
                        }
                    }
                }
                if (!progress)
                    break;
                module_ = try_load(error);
                // The retry can name a second direct dependency (libB) that was
                // not in the initial error; add it for the next pass.
                if (!module_ && !error.empty() &&
                    std::find(errors.begin(), errors.end(), error) == errors.end()) {
                    errors.emplace_back(error);
                }
            }
        }
        if (!module_)
            error_message_ = error;
#endif
    }

    // WingVIn: set once the program closes. A plugin with a hook library of its own leaves its jumps in the title's code,
    // which still runs then: with the plugin's code gone the title crashed at every end.
    static inline std::atomic<bool> keep_loaded{false};

    ~OfflineModule()
    {
#ifdef _WIN32
        if (module_ && !keep_loaded.load(std::memory_order_acquire))
            FreeLibrary(module_);
#else
        if (module_)
            dlclose(module_);
        for (void* handle : preloaded_) {
            if (handle)
                dlclose(handle);
        }
#endif
        if (shadow_) {
            std::error_code ec;
            std::filesystem::remove(path_, ec);
        }
    }

    OfflineModule(const OfflineModule&) = delete;
    OfflineModule& operator=(const OfflineModule&) = delete;

    bool loaded() const noexcept
    {
        return module_ != nullptr;
    }

    void* native_handle() const noexcept { return module_; }

    explicit operator bool() const noexcept
    {
        return loaded();
    }

    const std::filesystem::path& path() const noexcept
    {
        return path_;
    }

    unsigned long load_error_code() const noexcept
    {
        return error_code_;
    }

    const std::string& load_error_message() const noexcept
    {
        return error_message_;
    }

    template <typename Function>
    Function symbol(const char* name) const noexcept
    {
        if (!module_ || !name || name[0] == '\0')
            return nullptr;
#ifdef _WIN32
        return reinterpret_cast<Function>(
            GetProcAddress(module_, name));
#else
        dlerror();
        void* raw = dlsym(module_, name);
        Function fn = nullptr;
        static_assert(sizeof(Function) == sizeof(void*));
        std::memcpy(&fn, &raw, sizeof(fn));
        return fn;
#endif
    }

    template <typename Function>
    Function own_symbol(const char* name) const noexcept
    {
#if defined(__GLIBC__) && !defined(_WIN32)
        // dlsym also searches dependencies. Their entry points belong to
        // different sessions, even when they are visible through this handle.
        if (!module_ || !name || name[0] == '\0')
            return nullptr;
        void* raw = dlsym(module_, name);
        Dl_info info{};
        void* owner = nullptr;
        link_map* module_map = nullptr;
        if (!raw || !dladdr1(raw, &info, &owner, RTLD_DL_LINKMAP) ||
            dlinfo(module_, RTLD_DI_LINKMAP, &module_map) != 0 || owner != module_map) {
            return nullptr;
        }
        Function fn = nullptr;
        static_assert(sizeof(Function) == sizeof(raw));
        std::memcpy(&fn, &raw, sizeof(fn));
        return fn;
#else
        return symbol<Function>(name);
#endif
    }

private:
    std::filesystem::path path_;
#ifdef _WIN32
    HMODULE module_ = nullptr;
#else
    void* module_ = nullptr;
    std::vector<void*> preloaded_;
    std::vector<std::filesystem::path> preloaded_paths_;
#endif
    unsigned long error_code_ = 0;
    std::string error_message_;
    bool shadow_;
};
