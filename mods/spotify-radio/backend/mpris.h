// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <string>
#include <cstdint>
#include <vector>
#ifndef _WIN32
struct DBusConnection;
#endif
namespace radio {
struct Track { std::string title, artist, status, id, artwork; bool control{}, next{}, previous{}, play{}, pause{}; };
class Mpris {
#ifndef _WIN32
    DBusConnection *bus_{};
#endif
public:
    Mpris();
    ~Mpris();
    Mpris(const Mpris&) = delete;
    Mpris& operator=(const Mpris&) = delete;
    std::vector<std::string> players();
    std::string owner(const std::string& player);
    uint32_t pid(const std::string& owner);
    bool changed(); // Nonblocking signal drain; throws on disconnect.
    Track read(const std::string& player);
    bool command(const std::string& player, const std::string& method);
};
}
