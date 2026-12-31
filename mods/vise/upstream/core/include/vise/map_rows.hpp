#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <optional>
#include <string>
#include <utility>
#include <vector>

namespace vise::core {

// Pause-map filter rows and nested groups (build 1.0.2.1). Pure state machine,
// heap operations over an abstract Strip/Heap adapter, and row-picture fitting.

inline constexpr uint32_t kMapRowEventQueue = 0x7EE5DFB9u;
inline constexpr uint32_t kMapRowEventList = 0x2992CAE8u;
inline constexpr uint32_t kMapRowEventMarkers = 0x612EC968u;
inline constexpr uint32_t kMapRowEventRight = 0x79B7A4BCu;
inline constexpr uint32_t kMapRowEventLeft = 0x37418674u;
inline constexpr uint32_t kMapRowEventBack = 0x48DA7A6Du;
inline constexpr uint32_t kMapRowItemFocused = 0x984750E7u;
inline constexpr uint32_t kMapRowItemSelected = 0xB841988Cu;

inline constexpr uint32_t kMapRowSourceName = 0x2E7CBED6u;
inline constexpr uint32_t kMapRowSourceType = 0x057EC478u;
inline constexpr uint32_t kMapRowListType = 0x847B8FC4u;
inline constexpr uint32_t kMapRowWrapperType = 0x3300F2B0u;
inline constexpr uint32_t kMapRowItemType = 0xF8111D1Cu;

inline constexpr uint32_t kMapStripType = 0x06B581ACu;
inline constexpr uint32_t kMapStripItemsType = 0x4EAF4AFEu;
inline constexpr uint32_t kMapStripBoundType = 0x937D990Fu;
inline constexpr uint32_t kMapEntryType = 0x3529322Bu;
inline constexpr uint32_t kMapEntryTemplate = 0x797E3F4Bu;
inline constexpr uint32_t kMapGroupType = 0xF22A9866u;
inline constexpr uint32_t kMapGroupTemplate = 0x994B3E98u;
inline constexpr uint32_t kMapSubHeadingType = 0x30E31F2Du;
inline constexpr uint32_t kMapSubHeadingTemplate = 0xA9317F68u;

inline constexpr uint32_t kMapVmArrayType = 0xE4BF15E8u;
inline constexpr uint64_t kMapVmArrayRefTag = 0x100000008ull;
inline constexpr uint64_t kMapVmFields = 8u;
inline constexpr uint64_t kMapVmArrayLength = 8u;
inline constexpr uint64_t kMapVmArrayRefTagOffset = 0x10u;
inline constexpr uint64_t kMapVmArrayClass = 0x20u;
inline constexpr uint64_t kMapVmArrayElements = 0x28u;
inline constexpr uint64_t kMapVmListStorage = 8u;
inline constexpr uint64_t kMapVmListCount = 0x10u;
inline constexpr uint64_t kMapVmListChanges = 0x14u;

inline constexpr uint64_t kMapSourceHeading = kMapVmFields + 0x10u;
inline constexpr uint64_t kMapSourceRows = kMapVmFields + 0x18u;
inline constexpr uint64_t kMapSourceStrip = kMapVmFields + 0x20u;
inline constexpr uint64_t kMapSourceFilled = kMapVmFields + 0x30u;
inline constexpr uint64_t kMapFilterRowId = kMapVmFields + 0x4u;
inline constexpr uint64_t kMapFilterRowPicture = kMapVmFields + 0x8u;
inline constexpr uint64_t kMapFilterRowLabel = kMapVmFields + 0x10u;
inline constexpr uint64_t kMapFilterRowBytes = 0x1Du;

inline constexpr uint64_t kMapStripItems = kMapVmFields;
inline constexpr uint64_t kMapStripSource = kMapVmFields + 8u;
inline constexpr uint64_t kMapItemsRowCount = kMapVmFields + 0x10Cu;
inline constexpr uint64_t kMapItemsRows = kMapVmFields + 0x110u;
inline constexpr uint64_t kMapItemsFocus = kMapVmFields + 0x12Cu;
inline constexpr uint64_t kMapItemsDelegate = kMapVmFields + 0x140u;
inline constexpr uint64_t kMapItemRowBytes = 0x30u;
inline constexpr uint64_t kMapItemRowPath = 0x18u;
inline constexpr uint64_t kMapItemRowTemplate = 0x20u;

inline constexpr uint64_t kMapEntryKey = kMapVmFields;
inline constexpr uint64_t kMapEntryWord = kMapVmFields + 0x4u;
inline constexpr uint64_t kMapEntryText = kMapVmFields + 0x8u;
inline constexpr uint64_t kMapEntryBlip = kMapVmFields + 0x18u;
inline constexpr uint64_t kMapEntryBlipAgain = kMapVmFields + 0x1Cu;
inline constexpr uint64_t kMapEntryBytes = 0x22u;
inline constexpr uint64_t kMapGroupBytes = 0x2Cu;
inline constexpr uint64_t kMapSubHeadingBytes = 0x1Cu;

inline constexpr uint32_t kMapRowPictureSide = 128u;
inline constexpr uint32_t kMapRowPictureInset = 26u;
inline constexpr uint32_t kMapRowMaxTopLevel = 7u;

enum class MapRowHeard : uint8_t {
    Title,
    Ours,
    Marker,
    Group,
};

enum class MapRowShowsKind : uint8_t {
    Category,
    Group,
};

struct MapRowShows {
    MapRowShowsKind kind = MapRowShowsKind::Category;
    std::size_t group = 0u;

    bool operator==(const MapRowShows& other) const noexcept = default;
};

enum class MapRowDueKind : uint8_t {
    Add,
    Focus,
    Keep,
    Restore,
};

struct MapRowDue {
    MapRowDueKind kind = MapRowDueKind::Add;
    std::size_t category = 0u;
    std::optional<std::size_t> open;
    uint32_t entry = 0u;
    MapRowShows shows{};
    bool moved = false;
    std::optional<uint32_t> restore_index;

    bool operator==(const MapRowDue& other) const noexcept = default;
};

class MapRowListState {
public:
    MapRowHeard hear(const std::array<uint32_t, 6>& event) noexcept;
    void delivered() noexcept;
    bool refilled() noexcept;
    std::optional<MapRowDue> due() noexcept;
    bool has_due() const noexcept;
    void restored(uint32_t index) noexcept;
    void not_opened(std::size_t group) noexcept;
    void showing(uint32_t markers, uint32_t groups) noexcept;
    void added(std::optional<std::pair<uint32_t, uint32_t>> listed) noexcept;
    void opened() noexcept;

private:
    enum class Column : uint8_t {
        Rows,
        List,
        Group,
    };

    std::optional<std::size_t> group_at(uint32_t entry) const noexcept;
    void back_to_first() noexcept;
    MapRowDue keep(std::size_t category) const noexcept;

    bool focused_ = false;
    bool fills_ = false;
    bool preview_pending_ = false;
    bool add_ = false;
    std::optional<std::pair<uint32_t, uint32_t>> listed_;
    std::optional<std::size_t> ours_;
    uint32_t entry_ = 0u;
    bool moved_ = false;
    Column column_ = Column::Rows;
    std::size_t open_group_ = 0u;
    uint32_t marker_count_ = 0u;
    uint32_t group_count_ = 0u;
    std::optional<MapRowDue> due_;
    std::optional<uint32_t> restore_;
    uint32_t delivering_depth_ = 0u;
};

struct MapFilterRowSpec {
    uint32_t label = 0u;
    uint64_t picture = 0u;
};

enum class MapStripRowKind : uint8_t {
    Marker,
    Group,
    Heading,
};

struct MapStripRow {
    MapStripRowKind kind = MapStripRowKind::Marker;
    uint32_t value = 0u; // blip handle for Marker, text hash for Group/Heading

    bool operator==(const MapStripRow& other) const noexcept = default;
};

struct MapStripClasses {
    uint64_t entry = 0u;
    uint64_t group = 0u;
    uint64_t heading = 0u;

    uint64_t get(MapStripRowKind kind) const noexcept;
    void learn(uint32_t hash, uint64_t klass, uint64_t payload) noexcept;
};

struct MapStripHeld {
    uint32_t count = 0u;
    uint32_t focus = 0u;
    uint32_t heading = 0u;
};

struct MapStripShown {
    uint32_t category = 0u;
    std::vector<MapStripRow> rows;
    uint32_t heading = 0u;
    MapStripHeld title{};
    bool title_installed = false;
    bool heading_pending = false;
};

struct MapStripRequest {
    MapStripClasses classes{};
    uint32_t category = 0u;
    uint32_t heading = 0u;
    const MapStripRow* rows = nullptr;
    std::size_t row_count = 0u;
    uint32_t focus = 0u;
    bool focus_moved = false;
};

enum class MapStripBack : uint8_t {
    Nothing,
    Filled,
    FilledHeadingRestored,
    PutBack,
};

class MapRowHeap {
public:
    virtual ~MapRowHeap() = default;
    virtual bool read_u64(uint64_t address, uint64_t& out) const noexcept = 0;
    virtual bool read_u32(uint64_t address, uint32_t& out) const noexcept = 0;
    virtual bool object_info(uint64_t object, uint32_t& out_kind, uint64_t& out_class,
                             uint64_t& out_total_bytes) const noexcept = 0;
    virtual bool make_object(uint64_t klass, uint64_t& out_object) noexcept = 0;
    virtual bool make_array(uint64_t element_class, uint32_t length, uint64_t& out_array) noexcept = 0;
    virtual bool copy_fields(uint64_t from, uint64_t to, uint64_t total_bytes) noexcept = 0;
    virtual bool write_ref(uint64_t place, uint64_t value) noexcept = 0;
    virtual bool write_u32(uint64_t place, uint32_t value) noexcept = 0;
    virtual bool set_element(uint64_t array, uint32_t index, uint64_t value) noexcept = 0;
    virtual bool notify_field(uint64_t field) noexcept = 0;
    virtual bool notify_appended(uint64_t field) noexcept = 0;
    virtual bool rebuild_items(uint64_t items, uint32_t count, uint32_t focus) noexcept = 0;
    virtual bool bind_row(uint64_t items, uint32_t index, uint32_t relative,
                          uint32_t template_hash) noexcept = 0;
    virtual uint64_t resolve_handle(uint32_t handle) const noexcept = 0;
};

struct MapFilterAddResult {
    bool ok = false;
    uint32_t titles = 0u;
    uint32_t added = 0u;
    std::string error;
};

MapFilterAddResult map_filter_rows_add(
    MapRowHeap& heap,
    MapRowHeap& rollback,
    const std::function<uint64_t()>& rows_field,
    const std::vector<MapFilterRowSpec>& ours);

bool map_filter_row_key(
    const MapRowHeap& heap,
    uint64_t source,
    uint32_t index,
    uint32_t& out_key,
    std::string* out_error = nullptr);

struct MapStripShowResult {
    bool ok = false;
    bool changed = false;
    std::string error;
};

MapStripShowResult map_marker_strip_show(
    MapRowHeap& heap,
    MapRowHeap& rollback,
    const std::function<uint64_t()>& source_fn,
    std::optional<MapStripShown>& shown,
    const MapStripRequest& request);

struct MapStripGiveBackResult {
    bool ok = false;
    MapStripBack back = MapStripBack::Nothing;
    std::string error;
};

MapStripGiveBackResult map_marker_strip_give_back(
    MapRowHeap& heap,
    uint64_t source,
    std::optional<MapStripShown>& shown);

struct MapStripLayResult {
    bool ok = false;
    bool laid = false;
    std::string error;
};

MapStripLayResult map_marker_strip_lay(
    MapRowHeap& heap,
    uint64_t source,
    uint64_t delegate_obj,
    uint32_t start,
    uint32_t end);

bool map_marker_strip_filled_by(
    const MapRowHeap& heap,
    uint64_t source,
    uint64_t delegate_obj);

// Harvests stock ENTRY/GROUP/SUB_HEADING class pointers from any elements
// currently sitting in the strip's bound list or saved title array.
void map_marker_strip_harvest_classes(
    const MapRowHeap& heap,
    uint64_t source,
    MapStripClasses& classes);

// Fits RGBA8888 pixels into a 128x128 row picture with a 26px transparent inset.
// When glyph is true, RGB channels are set to 255 while keeping the fitted alpha
// so the title tints the glyph like stock filter icons.
bool map_row_fit_picture(
    const uint8_t* rgba,
    uint32_t width,
    uint32_t height,
    bool glyph,
    std::vector<uint8_t>& out_rgba);

// Preserves the title's alpha while forcing RGB white for full-colour row pictures.
uint32_t map_row_filter_colour(
    bool is_image_element,
    uint64_t texture_key,
    const uint64_t* kept_keys,
    std::size_t kept_count,
    uint32_t title_colour) noexcept;

} // namespace vise::core
