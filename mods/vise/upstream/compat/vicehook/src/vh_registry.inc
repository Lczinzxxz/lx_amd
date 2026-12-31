namespace {
struct Subscription { int id; HMODULE owner; std::string name; VhEventHandler handler; void* ctx; };
struct MenuItem { VhMenuItem info{}; std::string label; std::string options; };
struct MenuPage { int id; HMODULE owner; std::string title; std::vector<MenuItem> items; };
struct Registry {
    std::mutex mutex;
    int next_id = 1;
    uint32_t version = 0;
    int open = 0;
    std::vector<Subscription> subscriptions;
    std::vector<std::pair<std::string, std::string>> events;
    std::vector<MenuPage> pages;
};
Registry& registry() { static Registry state; return state; }
bool event_name(const char* name, bool wildcard)
{
    if (!name || !*name || strnlen_s(name, 129) > 128u) return false;
    if (wildcard && std::strcmp(name, "*") == 0) return true;
    for (const char* p = name; *p; ++p) {
        const char c = *p;
        if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') ||
            c == '_' || c == ':' || c == '.' || c == '-')) return false;
    }
    return true;
}
bool event_call(VhEventHandler fn, const char* name, const char* json, void* ctx) noexcept
{
#ifdef VISE_VH_PENGVIN
    return vise::compat::vh_platform::guarded_call([&]() { fn(name, json, ctx); });
#else
    __try { fn(name, json, ctx); return true; }
    __except (EXCEPTION_EXECUTE_HANDLER) { return false; }
#endif
}
bool menu_call(VhMenuCallback fn, int page, int item, int value, void* ctx) noexcept
{
#ifdef VISE_VH_PENGVIN
    return vise::compat::vh_platform::guarded_call([&]() { fn(page, item, value, ctx); });
#else
    __try { fn(page, item, value, ctx); return true; }
    __except (EXCEPTION_EXECUTE_HANDLER) { return false; }
#endif
}
void registry_tick() noexcept
{
    try {
        auto& state = registry();
        std::vector<std::pair<std::string, std::string>> events;
        { std::scoped_lock lock(state.mutex); events.swap(state.events); }
        for (const auto& event : events) {
            std::vector<int> ids;
            { std::scoped_lock lock(state.mutex);
              for (const auto& sub : state.subscriptions)
                if (sub.name == event.first || sub.name == "*") ids.push_back(sub.id); }
            for (int id : ids) {
                Subscription sub{};
                { std::scoped_lock lock(state.mutex);
                  const auto it = std::ranges::find_if(state.subscriptions, [id](const auto& e) { return e.id == id; });
                  if (it == state.subscriptions.end()) continue;
                  sub = *it; watch_calls_in_flight.fetch_add(1); }
                g_in_plugin_callback = true; g_callback_owner = sub.owner;
                const bool ok = event_call(sub.handler, event.first.c_str(), event.second.c_str(), sub.ctx);
                g_in_plugin_callback = false; g_callback_owner = nullptr;
                watch_calls_in_flight.fetch_sub(1);
                if (!ok) eventUnsubscribe(id);
            }
        }
    } catch (...) {}
}
void registry_cleanup(HMODULE owner) noexcept
{
    auto& state = registry(); std::scoped_lock lock(state.mutex);
    std::erase_if(state.subscriptions, [owner](const auto& sub) { return !owner || sub.owner == owner; });
    const size_t count = state.pages.size();
    std::erase_if(state.pages, [owner](const auto& p) { return !owner || p.owner == owner; });
    if (count != state.pages.size()) { ++state.version; state.open = 0; }
    if (!owner) state.events.clear();
}
MenuPage* page_by_id(Registry& state, int id)
{
    const auto it = std::ranges::find_if(state.pages, [id](const auto& page) { return page.id == id; });
    return it == state.pages.end() ? nullptr : &*it;
}
bool item_value(const MenuItem& item, int value)
{
    const auto& i = item.info;
    if (i.kind == VH_ITEM_TOGGLE) return value == 0 || value == 1;
    if (i.kind == VH_ITEM_CHOICE) {
        const auto count = 1 + std::count(item.options.begin(), item.options.end(), '\n');
        return value >= 0 && value < count;
    }
    if (i.kind == VH_ITEM_SLIDER)
        return value >= i.min && value <= i.max && i.step > 0 &&
               (static_cast<int64_t>(value) - i.min) % i.step == 0;
    return i.kind == VH_ITEM_ACTION || i.kind == VH_ITEM_LINK || i.kind == VH_ITEM_INFO;
}
}
VH_API int eventSubscribe(HMODULE module, const char* name, VhEventHandler fn, void* ctx)
{
    if (!event_name(name, true) || !fn) return 0;
    auto& r = registry(); std::scoped_lock lock(r.mutex);
    if (r.next_id == INT_MAX || r.subscriptions.size() >= 4096u) return 0;
    try { const int id = r.next_id++; r.subscriptions.push_back({id, module, name, fn, ctx}); return id; }
    catch (...) { return 0; }
}
VH_API BOOL eventUnsubscribe(int id)
{
    auto& r = registry(); std::scoped_lock lock(r.mutex);
    return std::erase_if(r.subscriptions, [id](const auto& sub) { return sub.id == id; }) != 0u;
}
VH_API BOOL eventEmit(const char* name, const char* json)
{
    if (!event_name(name, false) || (json && !valid_text(json, 32768, true, true))) return FALSE;
    auto& r = registry(); std::scoped_lock lock(r.mutex);
    if (r.events.size() >= 1024u) return FALSE;
    try { r.events.emplace_back(name, json ? json : "null"); return TRUE; } catch (...) { return FALSE; }
}
VH_API int menuPageAdd(HMODULE module, const char* title)
{
    if (!valid_text(title, 128)) return 0;
    auto& r = registry(); std::scoped_lock lock(r.mutex);
    if (r.next_id == INT_MAX || r.pages.size() >= 1024u) return 0;
    try { const int id = r.next_id++; r.pages.push_back({id, module, title, {}}); ++r.version; return id; }
    catch (...) { return 0; }
}
VH_API int menuItemAdd(int page, const VhMenuItem* item)
{
    if (!item || item->size < sizeof(*item) || !valid_text(item->label, 255) ||
        item->kind < VH_ITEM_ACTION || item->kind > VH_ITEM_INFO ||
        (item->options && !valid_text(item->options, 32768, true, true))) return -1;
    auto& r = registry(); std::scoped_lock lock(r.mutex);
    auto* p = page_by_id(r, page); if (!p || p->items.size() >= 4096u) return -1;
    try {
        MenuItem owned{*item, item->label, item->options ? item->options : ""};
        if (!item_value(owned, item->value) || (item->kind == VH_ITEM_LINK && !page_by_id(r, item->link))) return -1;
        owned.info.label = nullptr; owned.info.options = nullptr;
        const int index = static_cast<int>(p->items.size()); p->items.push_back(std::move(owned)); ++r.version; return index;
    } catch (...) { return -1; }
}
VH_API BOOL menuItemSet(int page, int item, int value)
{
    auto& r = registry(); std::scoped_lock lock(r.mutex); auto* p = page_by_id(r, page);
    if (!p || item < 0 || static_cast<size_t>(item) >= p->items.size() || !item_value(p->items[static_cast<size_t>(item)], value)) return FALSE;
    auto& i = p->items[static_cast<size_t>(item)];
    if (i.info.kind < VH_ITEM_TOGGLE || i.info.kind > VH_ITEM_SLIDER) return FALSE;
    if (i.info.value != value) { i.info.value = value; ++r.version; }
    return TRUE;
}
VH_API BOOL menuPageOpen(int page)
{
    auto& r = registry(); std::scoped_lock lock(r.mutex);
    if (!page_by_id(r, page)) return FALSE;
    r.open = page; return TRUE;
}
VH_API uint32_t menuRegistryVersion(void) { auto& r = registry(); std::scoped_lock lock(r.mutex); return r.version; }
VH_API int menuTakeOpen(void) { auto& r = registry(); std::scoped_lock lock(r.mutex); const int id = r.open; r.open = 0; return id; }
VH_API int menuPageList(int* ids, int cap)
{
    auto& r = registry(); std::scoped_lock lock(r.mutex);
    if (ids && cap > 0) for (size_t i = 0; i < r.pages.size() && i < static_cast<size_t>(cap); ++i) ids[i] = r.pages[i].id;
    return static_cast<int>(r.pages.size());
}
VH_API int menuPageInfo(int page, char* title, int cap)
{
    auto& r = registry(); std::scoped_lock lock(r.mutex); auto* p = page_by_id(r, page);
    if (!p) { copy_text({}, title, cap); return -1; }
    copy_text(p->title, title, cap); return static_cast<int>(p->items.size());
}
VH_API int menuItemInfo(int page, int item, VhMenuItem* out, char* label, int labelCap, char* options, int optionsCap)
{
    if (!out || out->size < sizeof(*out)) return -1;
    auto& r = registry(); std::scoped_lock lock(r.mutex); auto* p = page_by_id(r, page);
    if (!p || item < 0 || static_cast<size_t>(item) >= p->items.size()) return -1;
    const auto& i = p->items[static_cast<size_t>(item)]; *out = i.info;
    copy_text(i.label, label, labelCap); copy_text(i.options, options, optionsCap);
    out->label = label; out->options = options; out->callback = nullptr; out->ctx = nullptr;
    return 1;
}
VH_API BOOL menuItemUse(int page, int item, int value)
{
    if (!script_context()) return FALSE;
    VhMenuItem info{}; HMODULE owner = nullptr;
    { auto& r = registry(); std::scoped_lock lock(r.mutex); auto* p = page_by_id(r, page);
      if (!p || item < 0 || static_cast<size_t>(item) >= p->items.size()) return FALSE;
      auto& i = p->items[static_cast<size_t>(item)]; if (!item_value(i, value)) return FALSE;
      if (i.info.kind >= VH_ITEM_TOGGLE && i.info.kind <= VH_ITEM_SLIDER) { i.info.value = value; ++r.version; }
      if (i.info.kind == VH_ITEM_LINK) { r.open = i.info.link; return TRUE; }
      info = i.info; owner = p->owner; watch_calls_in_flight.fetch_add(1); }
    const bool saved = g_in_plugin_callback; const HMODULE saved_owner = g_callback_owner;
    g_in_plugin_callback = true; g_callback_owner = owner;
    const bool ok = !info.callback || menu_call(info.callback, page, item, info.kind == VH_ITEM_ACTION ? 0 : value, info.ctx);
    g_in_plugin_callback = saved; g_callback_owner = saved_owner; watch_calls_in_flight.fetch_sub(1);
    if (!ok) registry_cleanup(owner);
    return ok;
}
