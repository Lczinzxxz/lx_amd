#pragma once

#include <vise.hpp>

#include <atomic>
#include <deque>
#include <filesystem>
#include <fstream>
#include <functional>
#include <map>
#include <mutex>
#include <optional>
#include <span>
#include <string>
#include <variant>
#include <vector>

namespace vise::console {

struct Native {
    uint64_t hash;
    std::string hint;
};

class Catalog {
public:
    Catalog();
    bool load(const std::filesystem::path& profile);
    size_t size() const { return entries_.size(); }
    bool contains(std::string_view qualified) const;
    Native resolve(std::string_view name) const;
    std::vector<std::string> complete(std::string_view prefix) const;

private:
    void seed_vise_builtins();
    std::map<std::string, Native> entries_;
    std::map<std::string, std::vector<std::string>> aliases_;
};

struct Completion {
    std::vector<std::string> matches;
    size_t next = 0;
    void update(const Catalog& catalog, std::string_view text);
    void cycle(std::string& input);
};

using Invoke = std::function<vise_status_t(uint64_t, NativeCall&)>;
using Reader = std::function<bool(uint64_t, std::span<uint8_t>)>;
using Module = std::function<uint64_t(const std::string&)>;

class Engine {
public:
    explicit Engine(Invoke invoke, Reader read = {}, Module module = {}, size_t limit = 256);
    Catalog catalog; // Populated once, before publishing the engine to callbacks.
    bool open_log(const std::filesystem::path& file);
    void submit(std::string line);
    void drain(); // Single script thread only.
    std::string navigate(int direction, const std::string& current);
    void scroll(int lines);
    std::vector<std::string> visible(size_t rows = 256) const;
    // Shows one host log line as "[LEVEL] text". Any thread; not written to vise_console.log.
    void log(vise_log_level_t level, std::string_view message);
    void show_log(bool on) { show_log_ = on; }
    bool showing_log() const { return show_log_; }

private:
    using Value = std::variant<uint64_t, float, std::string, Vec3, NativeHandle>;
    static std::string display(const Value& value);
    Value expression(const std::string& token);
    NativeCall call(const std::string& name, NativeCall args, bool implicit);
    void execute(const std::string& line);
    void peek(const std::vector<std::string>& words);
    void print(const std::string& text);
    void append(std::string text);

    Invoke invoke_;
    Reader read_;
    Module module_;
    std::ofstream log_;
    std::map<std::string, Value> vars_;
    std::optional<Value> me_;
    uint64_t last_ = 0;

    mutable std::mutex mutex_;
    std::deque<std::string> queue_, history_, output_;
    std::string draft_;
    size_t index_ = 0, offset_ = 0, limit_;
    std::atomic<bool> show_log_{true};
};

} // namespace vise::console
