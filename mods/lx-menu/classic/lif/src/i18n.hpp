#pragma once
// Menu language. The sources are written in Portuguese; what is shown goes through T(): English (the default) from
// data/i18n.inc, or the Portuguese (a shorter version where one exists). fmt() translates its format string too.
// Text built by joining pieces ("Agora você é " + name) is matched by its known start or end.
#include <algorithm>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

namespace i18n {

struct Entry { const char* pt; const char* en; const char* ptShort; };
#include "data/i18n.inc"

inline int g_lang = 0;  // 0 English, 1 Português

struct Table {
    std::unordered_map<std::string_view, const Entry*> exact;
    std::vector<const Entry*> starts, ends;  // pieces that are joined to other text, longest first
};

inline const Table& table() {
    static const Table t = [] {
        Table t;
        for (const Entry& e : kEntries) {
            t.exact.emplace(e.pt, &e);
            const std::string_view s = e.pt;
            if (s.size() > 1 && (s.back() == ' ' || s.back() == '(')) t.starts.push_back(&e);
            else if (s.size() > 1 && s.front() == ' ') t.ends.push_back(&e);
        }
        auto longer = [](const Entry* a, const Entry* b) { return strlen(a->pt) > strlen(b->pt); };
        std::sort(t.starts.begin(), t.starts.end(), longer);
        std::sort(t.ends.begin(), t.ends.end(), longer);
        return t;
    }();
    return t;
}

inline const char* pick(const Entry* e) { return g_lang == 0 ? e->en : e->ptShort ? e->ptShort : e->pt; }

// A format string (fmt): the translation, or itself.
inline const char* format(const char* f) {
    if (!f) return f;
    auto it = table().exact.find(f);
    return it == table().exact.end() ? f : pick(it->second);
}

inline std::string tr(const std::string& s, int depth = 0) {
    if (s.empty()) return s;
    const Table& t = table();
    auto it = t.exact.find(s);
    if (it != t.exact.end()) return pick(it->second);
    if (depth > 2) return s;
    for (const Entry* e : t.starts) {
        const size_t n = strlen(e->pt);
        if (s.size() > n && s.compare(0, n, e->pt) == 0) return pick(e) + tr(s.substr(n), depth + 1);
    }
    for (const Entry* e : t.ends) {
        const size_t n = strlen(e->pt);
        if (s.size() > n && s.compare(s.size() - n, n, e->pt) == 0) return tr(s.substr(0, s.size() - n), depth + 1) + pick(e);
    }
    return s;
}

}  // namespace i18n

inline std::string T(const std::string& s) {
    if (i18n::g_lang == 0 && s.size() > 1 && s[0] == '$') {  // $10.000 -> $10,000
        std::string o = s;
        for (char& c : o) if (c == '.') c = ',';
        return o;
    }
    return i18n::g_lang == 1 && !i18n::table().exact.count(s) ? s : i18n::tr(s);
}
