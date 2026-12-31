#include <vise/text_messages.hpp>

#include <algorithm>
#include <array>
#include <cstring>
#include <limits>
#include <string_view>
#include <utility>

namespace vise::core {
namespace {

namespace sh = script_heap;
namespace tm = text_message_tables;
namespace sv = text_message_save;
namespace st = text_message_state;
namespace tp = text_message_phones;

constexpr uint64_t list_bytes = 0x20u;
constexpr uint64_t item_bytes = 4u;
// Element classes of 24-byte arrays told apart in one search of the heap.
constexpr std::size_t max_entry_classes = 512u;
// Objects that look like the holder of the saved slots, in one search.
constexpr std::size_t max_save_holders = 16u;

// No address the native reads or writes is zero: each one was found inside
// the script heap. GCC and Clang are told so, with a trap for zero: a
// sanitizer puts a null check in front of memcpy, and the path that check
// leaves, with the address zero, makes GCC warn about a copy to address zero
// (-Wstringop-overflow). A trap ends that path without a value, so no zero
// flows on into later addresses either. The game's build (MSVC) copies as it
// always did: a bad address faults there and the guard turns the native off.
inline void* heap_address(uint64_t address) noexcept
{
#if defined(__GNUC__)
    if (address == 0u)
        __builtin_trap();
#endif
    return reinterpret_cast<void*>(static_cast<uintptr_t>(address));
}

template <class T>
T load(uint64_t address) noexcept
{
    T value;
    std::memcpy(&value, heap_address(address), sizeof(value));
    return value;
}

template <class T>
void store(uint64_t address, T value) noexcept
{
    std::memcpy(heap_address(address), &value, sizeof(value));
}

uint64_t address_of(const void* object) noexcept
{
    return static_cast<uint64_t>(reinterpret_cast<uintptr_t>(object));
}

// The part of the script heap that one call reads: [base, end).
struct Heap {
    uint64_t base = 0u;
    uint64_t end = 0u;

    bool holds(uint64_t address, uint64_t bytes) const noexcept
    {
        return address >= base && address <= end && bytes <= end - address;
    }
};

// A thread as the engine's tables describe it: its hash, the version of the
// data, how many slots a save has and which of them are the thread's, and
// who takes part in it (none when the tables do not say for certain).
struct Thread {
    uint32_t hash = 0u;
    int32_t version = 0;
    uint32_t save_slots = 0u;
    uint32_t first_slot = 0u;
    uint32_t slot_count = 0u;
    std::array<uint32_t, tm::max_participants> participants{};
    uint32_t participant_count = 0u;
};

// The thread a message belongs to, from the engine's tables. Not `ok` when
// they do not have the message, or do not say where its thread is saved.
struct TableRead {
    const TextMessagesGame* game = nullptr;
    uint32_t message = 0u;
    Thread thread{};
    bool ok = false;
};

// The hash of the thread the tables at `root` give the message; 0 for none.
uint32_t thread_of(uint64_t root, uint32_t message)
{
    const uint32_t groups = load<uint32_t>(root + tm::groups);
    const uint64_t data = load<uint64_t>(root + tm::group_data);
    if (groups == 0u || groups > tm::max_groups || (groups & (groups - 1u)) != 0u || data == 0u)
        return 0u;
    // The game's own lookup: a slot's control byte is the low 7 bits of its
    // key, or has the top bit set when the slot is free. A message sits in its
    // home group or, when that was full, in one after it, so the search ends
    // at the first group with a free slot.
    const auto control = static_cast<uint8_t>(message & 0x7Fu);
    for (uint32_t probe = 0; probe < groups; ++probe) {
        const uint32_t index = ((message >> 7) + probe) & (groups - 1u);
        const uint64_t group = data + uint64_t{index} * tm::group_size;
        bool has_free_slot = false;
        for (std::size_t slot = 0; slot < tm::slots_per_group; ++slot) {
            const uint8_t byte = load<uint8_t>(group + slot);
            has_free_slot = has_free_slot || (byte & 0x80u) != 0u;
            if (byte != control)
                continue;
            const uint64_t record = group + tm::slots_per_group + slot * tm::slot_size;
            if (load<uint32_t>(record) != message ||
                load<uint32_t>(record + tm::slot_message) != message)
                continue;
            return load<uint32_t>(record + tm::slot_thread);
        }
        if (has_free_slot)
            return 0u;
    }
    return 0u;
}

// The thread's participants from the tables at `root`. Every slot is looked
// at (the map is small), so its own order of probing does not matter; the
// thread has to be in it once.
void read_participants(uint64_t root, Thread& thread)
{
    const uint32_t groups = load<uint32_t>(root + tm::participant_groups);
    const uint64_t data = load<uint64_t>(root + tm::participant_group_data);
    if (groups == 0u || groups > tm::max_groups || (groups & (groups - 1u)) != 0u || data == 0u)
        return;
    uint64_t found = 0u;
    uint32_t matches = 0u;
    for (uint32_t index = 0; index < groups; ++index) {
        const uint64_t group = data + uint64_t{index} * tm::participant_group_size;
        for (std::size_t slot = 0; slot < tm::slots_per_group; ++slot) {
            if ((load<uint8_t>(group + slot) & 0x80u) != 0u)
                continue;
            const uint64_t record =
                group + tm::slots_per_group + slot * tm::participant_slot_size;
            if (load<uint32_t>(record) != thread.hash)
                continue;
            found = record;
            ++matches;
        }
    }
    if (matches != 1u)
        return;
    const uint32_t count = load<uint32_t>(found + tm::participant_count);
    const uint64_t characters = load<uint64_t>(found + tm::participant_items);
    if (count == 0u || count > tm::max_participants || characters == 0u)
        return;
    for (uint32_t i = 0; i < count; ++i)
        thread.participants[i] = load<uint32_t>(characters + uint64_t{i} * 4u);
    thread.participant_count = count;
}

void tables_thunk(void* user)
{
    auto& read = *static_cast<TableRead*>(user);
    const uint64_t root = address_of(*read.game->tables);
    if (root == 0u)
        return;
    Thread thread{};
    thread.hash = thread_of(root, read.message);
    if (thread.hash == 0u)
        return;
    thread.version = load<int32_t>(root + tm::version);
    const int32_t save_slots = load<int32_t>(root + tm::save_slots);
    const uint64_t records = load<uint64_t>(root + tm::thread_data);
    const uint16_t count = load<uint16_t>(root + tm::thread_count);
    if (save_slots <= 0 || save_slots > tm::max_save_slots || records == 0u)
        return;
    // The thread's own record, and only one: it says which slots of a save
    // are the thread's.
    int32_t first = 0;
    int32_t slots = 0;
    uint32_t matches = 0u;
    for (uint16_t i = 0; i < count; ++i) {
        const uint64_t record = records + uint64_t{i} * tm::thread_entry_size;
        if (load<uint32_t>(record + tm::thread_key) != thread.hash)
            continue;
        if (load<uint32_t>(record + tm::thread_hash) != thread.hash)
            return;
        first = load<int32_t>(record + tm::thread_first_slot);
        slots = load<int32_t>(record + tm::thread_slot_count);
        ++matches;
    }
    if (matches != 1u || first < 0 || slots <= 0 || first > save_slots - slots)
        return;
    thread.save_slots = static_cast<uint32_t>(save_slots);
    thread.first_slot = static_cast<uint32_t>(first);
    thread.slot_count = static_cast<uint32_t>(slots);
    // Only starting the thread uses them: a thread with messages already is
    // on its phones.
    read_participants(root, thread);
    read.thread = thread;
    read.ok = true;
}

// One element class of the heap's arrays of dictionary-entry size, and the
// arrays that have it.
struct EntryClass {
    uint64_t element_class = 0u;
    uint64_t first_array = 0u;
    uint32_t arrays = 0u;
};

// An object that looks like what holds the saved slots: the version of the
// data, then an array of slot-sized things as long as a save.
struct SaveHolder {
    uint64_t holder_class = 0u;
    uint64_t slots = 0u;         // the array
    uint64_t element_class = 0u; // what the array holds
    uint64_t holder = 0u;        // the object itself
};

struct Scan {
    const TextMessagesGame* game = nullptr;
    Heap heap{};
    int32_t version = 0;
    uint32_t save_slots = 0u;
    std::array<EntryClass, max_entry_classes> classes{};
    std::size_t count = 0u;
    // The same for arrays of entries with u32 values.
    std::array<EntryClass, max_entry_classes> small_classes{};
    std::size_t small_count = 0u;
    std::array<SaveHolder, max_save_holders> holders{};
    std::size_t holder_count = 0u;
    bool too_many = false;
};

// Notes `at` when it looks like the holder of the saved slots. False when
// there are more of those than a search keeps.
bool note_save_holder(Scan& scan, uint64_t at, uint64_t array_type)
{
    const Heap& heap = scan.heap;
    if (load<int32_t>(at + sv::owner_version) != scan.version)
        return true;
    const uint64_t slots = load<uint64_t>(at + sv::owner_slots);
    if ((slots & 7u) != 0u || !heap.holds(slots, sh::array_elements) ||
        load<uint64_t>(slots) != array_type ||
        load<uint64_t>(slots + sh::array_element_size) != sv::slot_size)
        return true;
    const uint32_t length = load<uint32_t>(slots + sh::array_length);
    if (length != scan.save_slots || load<uint32_t>(slots + sh::array_capacity) < length ||
        !heap.holds(slots, sh::array_elements + uint64_t{length} * sv::slot_size))
        return true;
    if (scan.holder_count == scan.holders.size())
        return false;
    scan.holders[scan.holder_count++] =
        SaveHolder{load<uint64_t>(at), slots, load<uint64_t>(slots + sh::array_element_class), at};
    return true;
}

void scan_thunk(void* user)
{
    auto& scan = *static_cast<Scan*>(user);
    const Heap& heap = scan.heap;
    const uint64_t array_type = address_of(scan.game->array_type);
    // A holder of saved slots is shorter than an array's header: the scan
    // goes on as long as one fits, so one at the very end is counted too.
    for (uint64_t at = (heap.base + 7u) & ~uint64_t{7u}; heap.holds(at, sv::owner_bytes);
         at += 8u) {
        if (load<uint64_t>(at) != array_type) {
            if (!note_save_holder(scan, at, array_type)) {
                scan.too_many = true;
                return;
            }
            continue;
        }
        if (!heap.holds(at, sh::array_elements))
            continue;
        const uint64_t element_size = load<uint64_t>(at + sh::array_element_size);
        if (element_size != sh::entry_size && element_size != sh::small_entry_size)
            continue;
        const uint32_t length = load<uint32_t>(at + sh::array_length);
        const uint32_t capacity = load<uint32_t>(at + sh::array_capacity);
        if (length > capacity ||
            !heap.holds(at, sh::array_elements + uint64_t{capacity} * element_size))
            continue;
        const bool small = element_size == sh::small_entry_size;
        auto& classes = small ? scan.small_classes : scan.classes;
        std::size_t& count = small ? scan.small_count : scan.count;
        const uint64_t element_class = load<uint64_t>(at + sh::array_element_class);
        std::size_t i = 0u;
        while (i < count && classes[i].element_class != element_class)
            ++i;
        if (i == count) {
            if (count == classes.size()) {
                scan.too_many = true;
                return;
            }
            classes[count++] = EntryClass{element_class, at, 0u};
        }
        ++classes[i].arrays;
    }
}

struct ClassRead {
    uint64_t class_record = 0u;
    uint64_t type_id = 0u;
};

void class_thunk(void* user)
{
    auto& read = *static_cast<ClassRead*>(user);
    read.type_id = load<uint64_t>(read.class_record + sh::class_type_id);
}

// True when `class_record` is a class with this type id. A pointer that leads
// nowhere is simply not that class.
bool class_is(uint64_t class_record, uint64_t type_id) noexcept
{
    if (class_record == 0u || (class_record & 7u) != 0u ||
        class_record > std::numeric_limits<uint64_t>::max() - sh::class_type_id - sizeof(uint64_t))
        return false;
    ClassRead read{class_record, 0u};
    return !invoke_guarded(class_thunk, &read).faulted && read.type_id == type_id;
}

// A thread's list and its next saved slot as one look at the heap found them.
struct Found {
    uint64_t list = 0u;
    uint64_t list_class = 0u;
    uint64_t items = 0u;
    uint64_t element_class = 0u;
    uint64_t slot = 0u; // the saved slot of the list's next message
    uint32_t size = 0u;
    int32_t heap = -1; // the heap that owns the list and the saved slots
    bool has_message = false;
};

// The heap that owns `object`, which is `bytes` long: the one whose young
// part it is in, the one whose large-object space the header in front of it
// names (an object too big for a block), or the owner in the header of its
// block. -1 when that is none of the game's heaps.
int32_t owner_of(const TextMessagesGame& game, const Heap& heap, uint64_t object, uint64_t bytes)
{
    std::array<uint64_t, sh::heap_count> heaps{};
    for (std::size_t i = 0; i < heaps.size(); ++i) {
        heaps[i] = address_of(game.heaps[i]);
        if (heaps[i] == 0u)
            return -1;
    }
    const auto checked = [&](std::size_t i) {
        return load<uint32_t>(heaps[i] + sh::heap_index) == i ? static_cast<int32_t>(i) : -1;
    };
    for (std::size_t i = 0; i < heaps.size(); ++i) {
        if (object >= load<uint64_t>(heaps[i] + sh::heap_young_begin) &&
            object < load<uint64_t>(heaps[i] + sh::heap_young_end))
            return checked(i);
    }
    // Too big for a block: the 8 bytes before it say where its header starts,
    // and the header has its size and its heap's large-object space. Nothing
    // in a block looks like that by chance.
    if (object >= sh::large_back && heap.holds(object - sh::large_back, sh::large_back)) {
        const uint64_t back = load<uint64_t>(object - sh::large_back);
        if (back >= sh::large_header && back <= sh::large_header_max && (back & 7u) == 0u &&
            object >= back && heap.holds(object - back, back) &&
            load<uint64_t>(object - back + sh::large_distance) == back &&
            (load<uint64_t>(object - back + sh::large_size) & ~uint64_t{7u}) ==
                ((bytes + 7u) & ~uint64_t{7u})) {
            const uint64_t space = load<uint64_t>(object - back + sh::large_owner);
            for (std::size_t i = 0; i < heaps.size(); ++i) {
                if (space == heaps[i] + sh::large_owner_bias)
                    return checked(i);
            }
            return -1;
        }
    }
    const uint64_t block = object & ~(sh::block_size - 1u);
    if (!heap.holds(block, sh::block_owner + sizeof(uint64_t)))
        return -1;
    const uint64_t owner = load<uint64_t>(block + sh::block_owner) - sh::block_owner_bias;
    for (std::size_t i = 0; i < heaps.size(); ++i) {
        if (heaps[i] == owner)
            return checked(i);
    }
    return -1;
}

struct ListRead {
    const TextMessagesGame* game = nullptr;
    Heap heap{};
    uint64_t entries = 0u;
    uint64_t save = 0u; // the array of saved slots
    Thread thread{};
    uint32_t message = 0u;
    Found found{};
    bool ok = false;
    bool absent = false; // the dictionary has no entry for the thread
};

// Reads the thread's list out of the dictionary's entries and checks all of
// it but the two classes (see class_is), and that the thread's saved slots
// hold what the list holds, with the next one free.
void list_thunk(void* user)
{
    auto& read = *static_cast<ListRead*>(user);
    const Heap& heap = read.heap;
    const Thread& thread = read.thread;
    const uint32_t entries = load<uint32_t>(read.entries + sh::array_length);
    const auto hash_code = static_cast<int32_t>(thread.hash & 0x7FFFFFFFu);
    Found found{};
    uint32_t matches = 0u;
    for (uint32_t i = 0; i < entries; ++i) {
        const uint64_t entry = read.entries + sh::array_elements + uint64_t{i} * sh::entry_size;
        if (load<uint32_t>(entry + sh::entry_key) != thread.hash ||
            load<int32_t>(entry + sh::entry_hash_code) != hash_code)
            continue;
        found.list = load<uint64_t>(entry + sh::entry_value);
        ++matches;
    }
    read.absent = matches == 0u;
    if (matches != 1u || (found.list & 7u) != 0u || !heap.holds(found.list, list_bytes))
        return;
    found.list_class = load<uint64_t>(found.list);
    found.items = load<uint64_t>(found.list + sh::list_items);
    found.size = load<uint32_t>(found.list + sh::list_size);

    const uint64_t items = found.items;
    if ((items & 7u) != 0u || !heap.holds(items, sh::array_elements) ||
        load<uint64_t>(items) != address_of(read.game->array_type) ||
        load<uint64_t>(items + sh::array_element_size) != item_bytes)
        return;
    const uint32_t length = load<uint32_t>(items + sh::array_length);
    const uint32_t capacity = load<uint32_t>(items + sh::array_capacity);
    if (length > capacity || capacity > text_message_max_list ||
        !heap.holds(items, sh::array_elements + uint64_t{capacity} * item_bytes) ||
        found.size > length || found.size >= text_message_max_list)
        return;
    found.element_class = load<uint64_t>(items + sh::array_element_class);
    for (uint32_t i = 0; i < found.size; ++i) {
        if (load<uint32_t>(items + sh::array_elements + uint64_t{i} * item_bytes) == read.message)
            found.has_message = true;
    }
    found.heap = owner_of(*read.game, heap, found.list, list_bytes);
    if (found.heap < 0)
        return;

    // The thread's run of saved slots: the list's messages in the list's
    // order, then nothing. The first free one is the next message's. The
    // slots have to be in the list's heap, whose lock is the one held while
    // both are written.
    const uint32_t save_capacity = load<uint32_t>(read.save + sh::array_capacity);
    const uint64_t save_bytes = sh::array_elements + uint64_t{save_capacity} * sv::slot_size;
    if (found.size >= thread.slot_count ||
        owner_of(*read.game, heap, read.save, save_bytes) != found.heap)
        return;
    const uint64_t run =
        read.save + sh::array_elements + uint64_t{thread.first_slot} * sv::slot_size;
    for (uint32_t i = 0; i < thread.slot_count; ++i) {
        const uint64_t slot = run + uint64_t{i} * sv::slot_size;
        if (i >= found.size) {
            if (load<uint64_t>(slot) != 0u)
                return;
        } else if (load<uint32_t>(slot + sv::slot_message) !=
                   load<uint32_t>(items + sh::array_elements + uint64_t{i} * item_bytes)) {
            return;
        }
    }
    found.slot = run + uint64_t{found.size} * sv::slot_size;
    read.found = found;
    read.ok = true;
}

struct HeapCall {
    const TextMessagesGame* game = nullptr;
    // What enter_heap saves and leave_heap puts back; the game uses 8 bytes.
    alignas(8) std::array<int32_t, 4> scope{};
    int32_t heap = 0;
    uint32_t length = 0u;
    void* element_class = nullptr;
    void* array = nullptr;
};

void enter_thunk(void* user)
{
    auto& call = *static_cast<HeapCall*>(user);
    call.game->enter_heap(call.scope.data(), call.heap);
}

void new_array_thunk(void* user)
{
    auto& call = *static_cast<HeapCall*>(user);
    call.array = call.game->new_array(call.length, 0u, call.element_class);
}

void leave_thunk(void* user)
{
    auto& call = *static_cast<HeapCall*>(user);
    call.game->leave_heap(call.scope.data());
}

void lock_thunk(void* user)
{
    static_cast<HeapCall*>(user)->game->lock_heap();
}

void unlock_thunk(void* user)
{
    static_cast<HeapCall*>(user)->game->unlock_heap();
}

struct Write {
    const TextMessagesGame* game = nullptr;
    Heap heap{};
    Found found{};
    uint64_t array = 0u;
    uint32_t message = 0u;
    bool array_as_expected = false;
};

// A saved slot as the game keeps a message that was delivered and read.
uint64_t shown_slot(uint32_t message) noexcept
{
    std::array<unsigned char, sv::slot_size> bytes{};
    const uint32_t state = text_message_shown_state;
    std::memcpy(bytes.data() + sv::slot_message, &message, sizeof(message));
    std::memcpy(bytes.data() + sv::slot_state, &state, sizeof(state));
    uint64_t slot = 0u;
    std::memcpy(&slot, bytes.data(), sizeof(slot));
    return slot;
}

// Fills the new array, fills the message's saved slot and points the list at
// the array. Writes nothing unless the array is what was asked for: in the
// heap, an array of length size + 1 of the list's element class, and not the
// list's own.
void write_thunk(void* user)
{
    auto& write = *static_cast<Write*>(user);
    const TextMessagesGame& game = *write.game;
    const Found& found = write.found;
    const uint64_t array = write.array;
    const uint32_t length = found.size + 1u;
    if ((array & 7u) != 0u || array == found.items ||
        !write.heap.holds(array, sh::array_elements + uint64_t{length} * item_bytes) ||
        load<uint64_t>(array) != address_of(game.array_type) ||
        load<uint32_t>(array + sh::array_length) != length ||
        load<uint32_t>(array + sh::array_capacity) < length ||
        load<uint64_t>(array + sh::array_element_size) != item_bytes ||
        load<uint64_t>(array + sh::array_element_class) != found.element_class)
        return;
    uint8_t* const cards = *game.card_table;
    if (!cards)
        return;
    write.array_as_expected = true;

    std::memcpy(reinterpret_cast<void*>(static_cast<uintptr_t>(array + sh::array_elements)),
                reinterpret_cast<const void*>(
                    static_cast<uintptr_t>(found.items + sh::array_elements)),
                static_cast<std::size_t>(found.size) * item_bytes);
    store<uint32_t>(array + sh::array_elements + uint64_t{found.size} * item_bytes, write.message);

    // The saved slot before the list, in one aligned 8-byte store: the game
    // reads a list's messages with their slots, so the list is never the
    // longer of the two. A slot holds no object and needs no card.
    *reinterpret_cast<volatile uint64_t*>(static_cast<uintptr_t>(found.slot)) =
        shown_slot(write.message);

    // One aligned 8-byte store, then the game's write barrier: a young object
    // stored into the heap marks the card of the field it went into, or the
    // next young collection would not see it.
    const uint64_t slot = found.list + sh::list_items;
    *reinterpret_cast<volatile uint64_t*>(static_cast<uintptr_t>(slot)) = array;
    const uint64_t base = *game.heap_base;
    const uint64_t young = *game.young_base;
    if (array >= young && array - young <= sh::young_last && slot >= base &&
        slot - base < sh::span)
        cards[(slot - base) >> sh::card_shift] = 1u;
    store<uint32_t>(found.list + sh::list_size, length);
}

void disable(TextMessagesNative& native, const char* step, const void* target,
             const FaultReport& report) noexcept
{
    native.disabled.store(true, std::memory_order_release);
    if (native.on_fault)
        native.on_fault(step, target, report);
}

// `absent`: everything is as expected but the thread has no list.
enum class Lookup { found, none, absent, fault };

// The heap's bounds, and in it the one array of entries of the dictionary of
// lists, the one of the dictionary of states and the one of the characters'
// phones (each 0 when there is not exactly one) and the one holder of saved
// slots.
struct Located {
    Heap heap{};
    uint64_t entries = 0u;
    uint64_t state_entries = 0u;
    uint64_t character_entries = 0u;
    uint64_t holder = 0u;
    uint64_t save = 0u; // the array of saved slots
};

// Searches the heap. `none` when it is missing or any of it is not there
// exactly once; `fault` (the native is then off) when reading faulted.
Lookup locate(TextMessagesNative& native, const Thread& thread, Located& out) noexcept
{
    const TextMessagesGame& game = native.game;
    Scan scan{};
    scan.game = &game;
    scan.version = thread.version;
    scan.save_slots = thread.save_slots;
    scan.heap.base = *game.heap_base;
    if (scan.heap.base == 0u ||
        scan.heap.base > std::numeric_limits<uint64_t>::max() - sh::span)
        return Lookup::none;
    const std::size_t readable = native.readable_from(scan.heap.base, sh::span);
    scan.heap.end = scan.heap.base + std::min<uint64_t>(readable, sh::span);
    if (!scan.heap.holds(scan.heap.base, sh::array_elements))
        return Lookup::none;

    const FaultReport scanned = invoke_guarded(scan_thunk, &scan);
    if (scanned.faulted) {
        disable(native, "find", reinterpret_cast<const void*>(
                                    static_cast<uintptr_t>(scan.heap.base)), scanned);
        return Lookup::fault;
    }
    if (scan.too_many)
        return Lookup::none;
    // Exactly one array of the dictionary's entries, or the lists the phone
    // reads cannot be told from others. The same for the states.
    Located found{};
    uint32_t arrays = 0u;
    uint32_t state_arrays = 0u;
    for (std::size_t i = 0; i < scan.count; ++i) {
        if (class_is(scan.classes[i].element_class, text_message_entries_type)) {
            found.entries = scan.classes[i].first_array;
            arrays += scan.classes[i].arrays;
        } else if (class_is(scan.classes[i].element_class, text_message_state_entries_type)) {
            found.state_entries = scan.classes[i].first_array;
            state_arrays += scan.classes[i].arrays;
        }
    }
    if (arrays != 1u)
        return Lookup::none;
    if (state_arrays != 1u)
        found.state_entries = 0u;
    uint32_t character_arrays = 0u;
    for (std::size_t i = 0; i < scan.small_count; ++i) {
        if (!class_is(scan.small_classes[i].element_class,
                      text_message_character_phone_entries_type))
            continue;
        found.character_entries = scan.small_classes[i].first_array;
        character_arrays += scan.small_classes[i].arrays;
    }
    if (character_arrays != 1u)
        found.character_entries = 0u;
    // And exactly one holder of saved slots: a save that was loaded again
    // leaves its old slots behind until the collector has run, held by
    // nothing or by an old holder.
    uint32_t holders = 0u;
    for (std::size_t i = 0; i < scan.holder_count; ++i) {
        const SaveHolder& holder = scan.holders[i];
        if (!class_is(holder.holder_class, text_message_save_owner_type) ||
            !class_is(holder.element_class, text_message_save_type))
            continue;
        found.holder = holder.holder;
        found.save = holder.slots;
        ++holders;
    }
    if (holders != 1u)
        return Lookup::none;
    found.heap = scan.heap;
    out = found;
    return Lookup::found;
}

// Finds the thread's list and its next saved slot from scratch: the heap's
// bounds, the one dictionary of lists and the one holder of saved slots in
// it, the thread's entry, the list, its items and the thread's run of slots.
// `none` when any of it is missing or not as expected, `absent` when only the
// thread's entry is; `fault` (the native is then off) when reading the heap
// faulted.
Lookup find_list(TextMessagesNative& native, const Thread& thread, uint32_t message, Heap& heap,
                 Found& out) noexcept
{
    const TextMessagesGame& game = native.game;
    Located at{};
    const Lookup located = locate(native, thread, at);
    if (located != Lookup::found)
        return located;

    ListRead read{};
    read.game = &game;
    read.heap = at.heap;
    read.entries = at.entries;
    read.save = at.save;
    read.thread = thread;
    read.message = message;
    const FaultReport listed = invoke_guarded(list_thunk, &read);
    if (listed.faulted) {
        disable(native, "find", reinterpret_cast<const void*>(static_cast<uintptr_t>(at.entries)),
                listed);
        return Lookup::fault;
    }
    if (!read.ok)
        return read.absent ? Lookup::absent : Lookup::none;
    if (!class_is(read.found.list_class, text_message_list_type) ||
        !class_is(read.found.element_class, text_message_items_type))
        return Lookup::none;
    heap = at.heap;
    out = read.found;
    return Lookup::found;
}

// Makes `heap` the current heap and takes its lock for as long as `body`
// runs, the way the game's own code does around what it makes for scripts,
// and gives both back whatever happened in between.
template <class Body>
vise_status_t in_heap(TextMessagesNative& native, HeapCall& call, Body&& body) noexcept
{
    const TextMessagesGame& game = native.game;
    const FaultReport entered = invoke_guarded(enter_thunk, &call);
    if (entered.faulted) {
        disable(native, "enter_heap", reinterpret_cast<const void*>(game.enter_heap), entered);
        return VISE_ERR_INTERNAL;
    }

    // The heap's lock is held from here until everything has changed. The
    // collector waits for it, so the only collections that can move anything
    // meanwhile are those that making an array or an object runs itself.
    vise_status_t status = VISE_OK;
    const FaultReport locked = invoke_guarded(lock_thunk, &call);
    if (locked.faulted) {
        disable(native, "lock_heap", reinterpret_cast<const void*>(game.lock_heap), locked);
        status = VISE_ERR_INTERNAL;
    } else {
        status = body();
        const FaultReport unlocked = invoke_guarded(unlock_thunk, &call);
        if (unlocked.faulted) {
            disable(native, "unlock_heap", reinterpret_cast<const void*>(game.unlock_heap),
                    unlocked);
            status = VISE_ERR_INTERNAL;
        }
    }

    const FaultReport left = invoke_guarded(leave_thunk, &call);
    if (left.faulted) {
        disable(native, "leave_heap", reinterpret_cast<const void*>(game.leave_heap), left);
        status = VISE_ERR_INTERNAL;
    }
    return status;
}

// Makes the new array in the current heap and puts the list in it with the
// message at its end, and the message in its saved slot. `before` is the
// list as it was found before the heap was entered: only its length and
// classes are used.
vise_status_t grow_list(TextMessagesNative& native, HeapCall& call, const Thread& thread,
                        uint32_t message, const Found& before, bool& added) noexcept
{
    const TextMessagesGame& game = native.game;
    const FaultReport made = invoke_guarded(new_array_thunk, &call);
    if (made.faulted) {
        disable(native, "new_array", reinterpret_cast<const void*>(game.new_array), made);
        return VISE_ERR_INTERNAL;
    }
    if (!call.array)
        return VISE_OK;

    // Making the array can run a collection, and a collection can move the
    // list and the saved slots: nothing found before it is used again.
    Heap heap{};
    Found now{};
    const Lookup again = find_list(native, thread, message, heap, now);
    if (again == Lookup::fault)
        return VISE_ERR_INTERNAL;
    if (again != Lookup::found || now.has_message || now.size != before.size ||
        now.heap != before.heap || now.element_class != before.element_class)
        return VISE_OK;

    Write write{};
    write.game = &game;
    write.heap = heap;
    write.found = now;
    write.array = address_of(call.array);
    write.message = message;
    const FaultReport wrote = invoke_guarded(write_thunk, &write);
    if (wrote.faulted) {
        disable(native, "write", call.array, wrote);
        return VISE_ERR_INTERNAL;
    }
    if (!write.array_as_expected) {
        // Not a fault, but not what the game's function is known to return
        // either: the report says faulted = false.
        disable(native, "new_array", reinterpret_cast<const void*>(game.new_array), wrote);
        return VISE_ERR_INTERNAL;
    }
    added = true;
    return VISE_OK;
}

// ---- Starting a thread ----

uint64_t entry_address(uint64_t entries, uint32_t index) noexcept
{
    return entries + sh::array_elements + uint64_t{index} * sh::entry_size;
}

// A dictionary keyed by thread, as one look at the heap found it.
struct Dictionary {
    uint64_t object = 0u;
    uint64_t entries = 0u;
    uint64_t buckets = 0u;
    uint32_t length = 0u; // entries, and buckets
    int32_t count = 0;
    uint64_t first_value = 0u; // what the first thread has
    uint64_t waiting = 0u;     // the value of the first entry not counted yet
};

// A phone's list of conversations, as one look at the heap found it.
struct PhoneList {
    uint32_t phone = 0u;
    uint64_t list = 0u;
    uint64_t items = 0u;
    uint32_t size = 0u;
    uint32_t capacity = 0u; // the items array's length
};

// What starting a thread uses, as one look at the heap found it.
struct StartFound {
    Dictionary lists{};
    Dictionary states{};
    // The lists of the phones the thread goes on.
    std::array<PhoneList, tp::max_phones> phones{};
    uint32_t phone_count = 0u;
    uint64_t phones_class = 0u;        // of the dictionary of phones
    uint64_t phone_entries_class = 0u; // of its entries
    uint64_t order = 0u; // the array of the saved order
    uint32_t order_used = 0u;
    uint64_t slot = 0u; // the first saved slot of the thread's run
    // The classes of what the first thread has, and the object every head
    // points at.
    uint64_t list_class = 0u;
    uint64_t items_class = 0u;
    uint64_t state_class = 0u;
    uint64_t head_class = 0u;
    uint64_t hash_list_class = 0u;
    uint64_t hash_items_class = 0u;
    uint64_t order_class = 0u;
    uint64_t shared = 0u;
    int32_t heap = -1; // the heap that owns the dictionaries, the slots and the order
};

// Two looks at the heap agree on everything but where things are (and how
// much room a phone's list has: the start may have given it more).
bool same_start(const StartFound& a, const StartFound& b) noexcept
{
    if (a.phone_count != b.phone_count)
        return false;
    for (uint32_t i = 0; i < a.phone_count; ++i) {
        if (a.phones[i].phone != b.phones[i].phone || a.phones[i].size != b.phones[i].size)
            return false;
    }
    return a.heap == b.heap && a.lists.count == b.lists.count &&
           a.states.count == b.states.count && a.lists.length == b.lists.length &&
           a.states.length == b.states.length && a.list_class == b.list_class &&
           a.items_class == b.items_class && a.state_class == b.state_class &&
           a.head_class == b.head_class && a.hash_list_class == b.hash_list_class &&
           a.hash_items_class == b.hash_items_class && a.order_class == b.order_class &&
           a.phones_class == b.phones_class && a.phone_entries_class == b.phone_entries_class;
}

// An object of `bytes` in the heap, aligned like every object.
bool object_at(const Heap& heap, uint64_t object, uint64_t bytes)
{
    return object != 0u && (object & 7u) == 0u && heap.holds(object, bytes);
}

// An array in the heap whose elements are `element_size` bytes, all of it.
bool array_at(const Heap& heap, uint64_t array_type, uint64_t array, uint64_t element_size)
{
    if (!object_at(heap, array, sh::array_elements) || load<uint64_t>(array) != array_type ||
        load<uint64_t>(array + sh::array_element_size) != element_size)
        return false;
    const uint32_t length = load<uint32_t>(array + sh::array_length);
    const uint32_t capacity = load<uint32_t>(array + sh::array_capacity);
    return length <= capacity &&
           heap.holds(array, sh::array_elements + uint64_t{capacity} * element_size);
}

// Reads a dictionary keyed by thread and checks that it can take one more
// entry the way the game adds one (no free entries, room after the last, a
// sound chain in the key's bucket) and does not have `key`. False when
// anything is not as expected.
bool read_dictionary(uint64_t array_type, const Heap& heap, uint64_t object, uint64_t entries,
                     uint32_t key, Dictionary& out)
{
    if (load<uint64_t>(object + sh::dictionary_entries) != entries)
        return false;
    const uint32_t length = load<uint32_t>(entries + sh::array_length);
    const uint64_t buckets = load<uint64_t>(object + sh::dictionary_buckets);
    if (!array_at(heap, array_type, buckets, 4u) ||
        load<uint32_t>(buckets + sh::array_length) != length)
        return false;
    const int32_t count = load<int32_t>(object + sh::dictionary_count);
    if (count < 1 || static_cast<uint32_t>(count) >= length ||
        load<int32_t>(object + sh::dictionary_free_list) != -1 ||
        load<int32_t>(object + sh::dictionary_free_count) != 0)
        return false;
    const auto counted = static_cast<uint32_t>(count);
    for (uint32_t i = 0; i < counted; ++i) {
        if (load<uint32_t>(entry_address(entries, i) + sh::entry_key) == key)
            return false;
    }
    // The chain the new entry goes in front of: counted entries only, ending
    // in -1, without a loop. The new entry links to its head.
    const uint64_t bucket =
        buckets + sh::array_elements + uint64_t{(key & 0x7FFFFFFFu) % length} * 4u;
    int32_t link = load<int32_t>(bucket);
    for (uint32_t steps = 0; link != -1; ++steps) {
        if (link < 0 || link >= count || steps == counted)
            return false;
        link = load<int32_t>(entry_address(entries, static_cast<uint32_t>(link)) + sh::entry_next);
    }
    out = Dictionary{object,
                     entries,
                     buckets,
                     length,
                     count,
                     load<uint64_t>(entry_address(entries, 0u) + sh::entry_value),
                     load<uint64_t>(entry_address(entries, counted) + sh::entry_value)};
    return true;
}

constexpr std::size_t max_owners = 8u;

// The objects whose entries field holds one of the two entries arrays.
struct OwnerScan {
    Heap heap{};
    std::array<uint64_t, 2> targets{};
    std::array<std::array<uint64_t, max_owners>, 2> owners{};
    std::array<std::array<uint64_t, max_owners>, 2> classes{};
    std::array<std::size_t, 2> counts{};
    bool too_many = false;
};

void owner_thunk(void* user)
{
    auto& scan = *static_cast<OwnerScan*>(user);
    const Heap& heap = scan.heap;
    for (uint64_t at = ((heap.base + 7u) & ~uint64_t{7u}) + sh::dictionary_entries;
         heap.holds(at, sizeof(uint64_t)); at += 8u) {
        const uint64_t word = load<uint64_t>(at);
        for (std::size_t i = 0; i < scan.targets.size(); ++i) {
            if (word != scan.targets[i])
                continue;
            const uint64_t object = at - sh::dictionary_entries;
            if (!heap.holds(object, sh::dictionary_bytes))
                continue;
            if (scan.counts[i] == max_owners) {
                scan.too_many = true;
                return;
            }
            scan.owners[i][scan.counts[i]] = object;
            scan.classes[i][scan.counts[i]] = load<uint64_t>(object);
            ++scan.counts[i];
        }
    }
}

struct StartRead {
    const TextMessagesGame* game = nullptr;
    Located at{};
    uint64_t lists = 0u; // the dictionary objects
    uint64_t states = 0u;
    uint64_t characters = 0u; // the characters' phones
    uint64_t model = 0u;      // what holds the dictionaries of lists and of phones
    Thread thread{};
    StartFound found{};
    bool ok = false;
};

// A dictionary object in the heap with its entries (of `entry_size` bytes)
// and how many of them it counts.
bool counted_entries(uint64_t array_type, const Heap& heap, uint64_t object, uint64_t entry_size,
                     uint64_t& entries, uint32_t& count)
{
    if (!object_at(heap, object, sh::dictionary_bytes))
        return false;
    entries = load<uint64_t>(object + sh::dictionary_entries);
    if (!array_at(heap, array_type, entries, entry_size))
        return false;
    const int32_t counted = load<int32_t>(object + sh::dictionary_count);
    if (counted < 0 || static_cast<uint32_t>(counted) > load<uint32_t>(entries + sh::array_length))
        return false;
    count = static_cast<uint32_t>(counted);
    return true;
}

// The one entry in use for `key` among the first `count`; 0 when there is
// none or more than one.
uint64_t entry_of(uint64_t entries, uint32_t count, uint64_t entry_size, uint32_t key)
{
    uint64_t found = 0u;
    uint32_t matches = 0u;
    for (uint32_t i = 0; i < count; ++i) {
        const uint64_t entry = entries + sh::array_elements + uint64_t{i} * entry_size;
        if (load<int32_t>(entry + sh::entry_hash_code) < 0 ||
            load<uint32_t>(entry + sh::entry_key) != key)
            continue;
        found = entry;
        ++matches;
    }
    return matches == 1u ? found : 0u;
}

// The lists of the phones the thread goes on: the phone of each participant
// that has one. False when a phone has no list or one not as expected (two
// phones sharing a list or its array included), the thread is on one
// already, or no participant has a phone.
bool read_phones(const StartRead& read, uint64_t array_type, const Heap& heap, StartFound& found)
{
    const TextMessagesGame& game = *read.game;
    uint64_t characters = 0u;
    uint32_t character_count = 0u;
    if (!counted_entries(array_type, heap, read.characters, sh::small_entry_size, characters,
                         character_count) ||
        characters != read.at.character_entries)
        return false;
    if (!object_at(heap, read.model, tp::model_bytes) ||
        load<uint64_t>(read.model + tp::model_lists) != read.lists)
        return false;
    const uint64_t phones = load<uint64_t>(read.model + tp::model_phones);
    uint64_t phone_entries = 0u;
    uint32_t phone_count = 0u;
    if (!counted_entries(array_type, heap, phones, sh::entry_size, phone_entries, phone_count))
        return false;
    found.phones_class = load<uint64_t>(phones);
    found.phone_entries_class = load<uint64_t>(phone_entries + sh::array_element_class);

    const Thread& thread = read.thread;
    for (uint32_t p = 0; p < thread.participant_count; ++p) {
        const uint64_t character = entry_of(characters, character_count, sh::small_entry_size,
                                            thread.participants[p]);
        if (character == 0u)
            continue; // no phone of their own
        const uint32_t phone = load<uint32_t>(character + sh::small_entry_value);
        bool listed = false;
        for (uint32_t i = 0; i < found.phone_count; ++i)
            listed = listed || found.phones[i].phone == phone;
        if (listed)
            continue;
        const uint64_t entry = entry_of(phone_entries, phone_count, sh::entry_size, phone);
        if (entry == 0u || found.phone_count == found.phones.size())
            return false;
        const uint64_t list = load<uint64_t>(entry + sh::entry_value);
        if (!object_at(heap, list, st::hash_list_bytes) ||
            load<uint64_t>(list) != found.hash_list_class)
            return false;
        const uint64_t items = load<uint64_t>(list + sh::list_items);
        if (!array_at(heap, array_type, items, st::hash_bytes) ||
            load<uint64_t>(items + sh::array_element_class) != found.hash_items_class)
            return false;
        // Each list and array is written once: two phones sharing one would
        // get the thread twice and lose a conversation.
        for (uint32_t i = 0; i < found.phone_count; ++i) {
            if (found.phones[i].list == list || found.phones[i].items == items)
                return false;
        }
        const uint32_t size = load<uint32_t>(list + sh::list_size);
        const uint32_t capacity = load<uint32_t>(items + sh::array_length);
        if (size > capacity || size >= tp::max_list)
            return false;
        for (uint32_t i = 0; i < size; ++i) {
            if (load<uint32_t>(items + sh::array_elements + uint64_t{i} * st::hash_bytes) ==
                thread.hash)
                return false;
        }
        // Written with the dictionaries' heap's lock held: it has to be theirs.
        if (owner_of(game, heap, list, st::hash_list_bytes) != found.heap)
            return false;
        found.phones[found.phone_count++] = PhoneList{phone, list, items, size, capacity};
    }
    return found.phone_count != 0u;
}

// Reads and checks all a start uses but the classes (see class_is): both
// dictionaries, what the first thread has in each, the thread's run of saved
// slots (all free), the saved order (room for one more, the thread not in
// it) and the one heap that owns them.
void start_thunk(void* user)
{
    auto& read = *static_cast<StartRead*>(user);
    const TextMessagesGame& game = *read.game;
    const Heap& heap = read.at.heap;
    const Thread& thread = read.thread;
    const uint64_t array_type = address_of(game.array_type);
    if (*game.card_table == nullptr)
        return;
    StartFound found{};
    if (!read_dictionary(array_type, heap, read.lists, read.at.entries, thread.hash,
                         found.lists) ||
        !read_dictionary(array_type, heap, read.states, read.at.state_entries, thread.hash,
                         found.states))
        return;

    // The first thread's list and state give the classes.
    const uint64_t list = found.lists.first_value;
    if (!object_at(heap, list, list_bytes))
        return;
    const uint64_t items = load<uint64_t>(list + sh::list_items);
    if (!array_at(heap, array_type, items, item_bytes))
        return;
    found.list_class = load<uint64_t>(list);
    found.items_class = load<uint64_t>(items + sh::array_element_class);
    const uint64_t state = found.states.first_value;
    if (!object_at(heap, state, st::bytes))
        return;
    const uint64_t head = load<uint64_t>(state + st::head);
    const uint64_t first = load<uint64_t>(state + st::first_list);
    const uint64_t second = load<uint64_t>(state + st::second_list);
    if (!object_at(heap, head, st::head_bytes) || !object_at(heap, first, st::hash_list_bytes) ||
        !object_at(heap, second, st::hash_list_bytes))
        return;
    const uint64_t first_items = load<uint64_t>(first + st::hash_list_items);
    const uint64_t second_items = load<uint64_t>(second + st::hash_list_items);
    if (!array_at(heap, array_type, first_items, st::hash_bytes) ||
        !array_at(heap, array_type, second_items, st::hash_bytes))
        return;
    found.state_class = load<uint64_t>(state);
    found.head_class = load<uint64_t>(head);
    found.hash_list_class = load<uint64_t>(first);
    found.hash_items_class = load<uint64_t>(first_items + sh::array_element_class);
    if (load<uint64_t>(second) != found.hash_list_class ||
        load<uint64_t>(second_items + sh::array_element_class) != found.hash_items_class)
        return;
    found.shared = load<uint64_t>(head + st::head_shared);
    if (!object_at(heap, found.shared, sizeof(uint64_t)))
        return;

    // The thread's run of saved slots, all free (the search checked that the
    // save array is as long as the tables say and that the run is in it).
    const uint64_t save = read.at.save;
    const uint64_t run =
        save + sh::array_elements + uint64_t{thread.first_slot} * sv::slot_size;
    for (uint32_t i = 0; i < thread.slot_count; ++i) {
        if (load<uint64_t>(run + uint64_t{i} * sv::slot_size) != 0u)
            return;
    }
    found.slot = run;

    // The saved order: threads, then zeros, with room for one more, and the
    // thread not in it.
    const uint64_t holder = read.at.holder;
    if (!heap.holds(holder, sv::owner_order_bytes))
        return;
    const uint64_t order = load<uint64_t>(holder + sv::owner_order);
    if (!array_at(heap, array_type, order, sv::order_item))
        return;
    const uint32_t order_length = load<uint32_t>(order + sh::array_length);
    if (order_length == 0u || order_length > sv::max_order)
        return;
    const uint64_t places = order + sh::array_elements;
    uint32_t used = 0u;
    while (used < order_length && load<uint32_t>(places + uint64_t{used} * sv::order_item) != 0u) {
        if (load<uint32_t>(places + uint64_t{used} * sv::order_item) == thread.hash)
            return;
        ++used;
    }
    if (used == order_length)
        return;
    for (uint32_t i = used; i < order_length; ++i) {
        if (load<uint32_t>(places + uint64_t{i} * sv::order_item) != 0u)
            return;
    }
    found.order = order;
    found.order_used = used;
    found.order_class = load<uint64_t>(order + sh::array_element_class);

    // One heap owns all that changes: its lock is the one held.
    const uint64_t save_bytes =
        sh::array_elements +
        uint64_t{load<uint32_t>(save + sh::array_capacity)} * sv::slot_size;
    const uint64_t order_bytes =
        sh::array_elements +
        uint64_t{load<uint32_t>(order + sh::array_capacity)} * sv::order_item;
    found.heap = owner_of(game, heap, read.lists, sh::dictionary_bytes);
    if (found.heap < 0 || owner_of(game, heap, read.states, sh::dictionary_bytes) != found.heap ||
        owner_of(game, heap, save, save_bytes) != found.heap ||
        owner_of(game, heap, order, order_bytes) != found.heap)
        return;
    if (!read_phones(read, array_type, heap, found))
        return;
    read.found = found;
    read.ok = true;
}

// Finds all that starting the thread uses from scratch. `none` when any of
// it is missing, not as expected, or the thread cannot be started (it has a
// list or a state, a saved slot or a place in the order); `fault` (the
// native is then off) when reading the heap faulted.
Lookup find_start(TextMessagesNative& native, const Thread& thread, Heap& heap,
                  StartFound& out) noexcept
{
    const TextMessagesGame& game = native.game;
    Located at{};
    const Lookup located = locate(native, thread, at);
    if (located == Lookup::fault)
        return Lookup::fault;
    if (located != Lookup::found || at.state_entries == 0u || at.character_entries == 0u ||
        thread.participant_count == 0u)
        return Lookup::none;

    // The one object of each type whose field at +0x10 holds each target.
    const auto owners_of = [&](uint64_t first, uint64_t first_type, uint64_t second,
                               uint64_t second_type, uint64_t (&out)[2]) {
        OwnerScan owners{};
        owners.heap = at.heap;
        owners.targets = {first, second};
        const FaultReport scanned = invoke_guarded(owner_thunk, &owners);
        if (scanned.faulted) {
            disable(native, "find",
                    reinterpret_cast<const void*>(static_cast<uintptr_t>(at.heap.base)), scanned);
            return Lookup::fault;
        }
        if (owners.too_many)
            return Lookup::none;
        const uint64_t types[2] = {first_type, second_type};
        for (std::size_t i = 0; i < 2u; ++i) {
            uint32_t matches = 0u;
            for (std::size_t j = 0; j < owners.counts[i]; ++j) {
                if (!class_is(owners.classes[i][j], types[i]))
                    continue;
                out[i] = owners.owners[i][j];
                ++matches;
            }
            if (matches != 1u)
                return Lookup::none;
        }
        return Lookup::found;
    };
    // The dictionaries, whose entries are each array; then what holds the
    // dictionary of lists, and the dictionary of the characters' phones.
    uint64_t dictionaries[2] = {};
    const Lookup owned = owners_of(at.entries, text_message_lists_type, at.state_entries,
                                   text_message_states_type, dictionaries);
    if (owned != Lookup::found)
        return owned;
    uint64_t holders[2] = {};
    const Lookup held = owners_of(dictionaries[0], text_message_model_type, at.character_entries,
                                  text_message_character_phones_type, holders);
    if (held != Lookup::found)
        return held;

    StartRead read{};
    read.game = &game;
    read.at = at;
    read.lists = dictionaries[0];
    read.states = dictionaries[1];
    read.model = holders[0];
    read.characters = holders[1];
    read.thread = thread;
    const FaultReport looked = invoke_guarded(start_thunk, &read);
    if (looked.faulted) {
        disable(native, "find", reinterpret_cast<const void*>(static_cast<uintptr_t>(read.lists)),
                looked);
        return Lookup::fault;
    }
    const StartFound& found = read.found;
    if (!read.ok || !class_is(found.list_class, text_message_list_type) ||
        !class_is(found.items_class, text_message_items_type) ||
        !class_is(found.state_class, text_message_state_type) ||
        !class_is(found.head_class, text_message_state_head_type) ||
        !class_is(found.hash_list_class, text_message_hash_list_type) ||
        !class_is(found.hash_items_class, text_message_hash_items_type) ||
        !class_is(found.order_class, text_message_order_type) ||
        !class_is(found.phones_class, text_message_phones_type) ||
        !class_is(found.phone_entries_class, text_message_phone_entries_type))
        return Lookup::none;
    heap = at.heap;
    out = found;
    return Lookup::found;
}

// Stores `value` into the heap field `slot`, then the game's write barrier: a
// young object stored into the heap marks the card of the field it went into.
void store_reference(const TextMessagesGame& game, uint64_t slot, uint64_t value) noexcept
{
    *reinterpret_cast<volatile uint64_t*>(static_cast<uintptr_t>(slot)) = value;
    const uint64_t base = *game.heap_base;
    const uint64_t young = *game.young_base;
    uint8_t* const cards = *game.card_table;
    if (value >= young && value - young <= sh::young_last && slot >= base &&
        slot - base < sh::span)
        cards[(slot - base) >> sh::card_shift] = 1u;
}

// What a start makes, in the order it makes it: each is tied into what came
// before it (the first ones into the entries the dictionaries do not count
// yet) before the next is made. Last, a phone's list with no room for one
// more gets a longer array with the same conversations in it.
enum class Part {
    list,
    items,
    state,
    head,
    first_list,
    first_items,
    second_list,
    second_items,
    phone_items
};

struct MakeCall {
    const TextMessagesGame* game = nullptr;
    void* made_class = nullptr; // the object's class, or the array's element class
    bool array = false;
    uint32_t length = 0u; // arrays only
    uint64_t made = 0u;
};

void make_thunk(void* user)
{
    auto& call = *static_cast<MakeCall*>(user);
    if (call.array) {
        call.made = address_of(call.game->new_array(call.length, 0u, call.made_class));
        return;
    }
    void* out = nullptr;
    call.game->new_object(&out, call.made_class);
    call.made = address_of(out);
}

// An object the game just made: in the heap and of the class asked for.
bool made_object(const Heap& heap, uint64_t object, uint64_t bytes, uint64_t object_class)
{
    return object_at(heap, object, bytes) && load<uint64_t>(object) == object_class;
}

// An array the game just made: in the heap, `length` long, of the element
// class asked for.
bool made_array(uint64_t array_type, const Heap& heap, uint64_t array, uint32_t length,
                uint64_t element_size, uint64_t element_class)
{
    return array_at(heap, array_type, array, element_size) &&
           load<uint32_t>(array + sh::array_length) == length &&
           heap.holds(array, sh::array_elements + uint64_t{length} * element_size) &&
           load<uint64_t>(array + sh::array_element_class) == element_class;
}

struct Link {
    const TextMessagesGame* game = nullptr;
    Heap heap{};
    StartFound found{};
    Part part = Part::list;
    uint64_t made = 0u;
    uint32_t length = 0u; // of a phone's new array
    uint32_t phone = 0u;  // which of the found phones it is for
    uint32_t message = 0u;
    bool as_expected = false;
};

// Fills in what was just made and ties it into what came before it, which is
// found where the collector left it. Writes nothing unless both are what
// they should be.
void link_thunk(void* user)
{
    auto& link = *static_cast<Link*>(user);
    const TextMessagesGame& game = *link.game;
    if (*game.card_table == nullptr)
        return;
    const Heap& heap = link.heap;
    const StartFound& found = link.found;
    const uint64_t array_type = address_of(game.array_type);
    const uint64_t made = link.made;
    const uint64_t state = found.states.waiting;
    const bool has_state = made_object(heap, state, st::bytes, found.state_class);
    switch (link.part) {
    case Part::list:
        if (!made_object(heap, made, list_bytes, found.list_class))
            return;
        store<uint64_t>(made + sh::list_items, 0u);
        store<uint32_t>(made + sh::list_size, 0u);
        store<uint32_t>(made + sh::list_version, 0u);
        store<uint64_t>(made + sh::list_version + 4u, 0u);
        store_reference(game,
                        entry_address(found.lists.entries,
                                      static_cast<uint32_t>(found.lists.count)) +
                            sh::entry_value,
                        made);
        break;
    case Part::items: {
        const uint64_t list = found.lists.waiting;
        if (!made_object(heap, list, list_bytes, found.list_class) ||
            !made_array(array_type, heap, made, 1u, item_bytes, found.items_class))
            return;
        store<uint32_t>(made + sh::array_elements, link.message);
        store_reference(game, list + sh::list_items, made);
        store<uint32_t>(list + sh::list_size, 1u);
        break;
    }
    case Part::state:
        if (!made_object(heap, made, st::bytes, found.state_class))
            return;
        store<uint64_t>(made + st::head, 0u);
        store<uint64_t>(made + st::first_list, 0u);
        store<uint64_t>(made + st::second_list, 0u);
        store_reference(game,
                        entry_address(found.states.entries,
                                      static_cast<uint32_t>(found.states.count)) +
                            sh::entry_value,
                        made);
        break;
    case Part::head:
        if (!has_state || !made_object(heap, made, st::head_bytes, found.head_class))
            return;
        store<uint64_t>(made + 0x08u, 0u);
        store<uint64_t>(made + st::head_index, 0xFFFFFFFFull);
        store_reference(game, made + st::head_shared, found.shared);
        store<uint64_t>(made + 0x20u, 0u);
        store<uint64_t>(made + 0x28u, 0u);
        store_reference(game, state + st::head, made);
        break;
    case Part::first_list:
    case Part::second_list:
        if (!has_state || !made_object(heap, made, st::hash_list_bytes, found.hash_list_class))
            return;
        store<uint64_t>(made + st::hash_list_items, 0u);
        store<uint64_t>(made + 0x10u, 0u);
        store<uint64_t>(made + 0x18u, 0u);
        store_reference(game,
                        state + (link.part == Part::first_list ? st::first_list : st::second_list),
                        made);
        break;
    case Part::first_items:
    case Part::second_items: {
        if (!has_state)
            return;
        const uint64_t list = load<uint64_t>(
            state + (link.part == Part::first_items ? st::first_list : st::second_list));
        if (!made_object(heap, list, st::hash_list_bytes, found.hash_list_class) ||
            !made_array(array_type, heap, made, 0u, st::hash_bytes, found.hash_items_class))
            return;
        store_reference(game, list + st::hash_list_items, made);
        break;
    }
    case Part::phone_items: {
        if (link.phone >= found.phone_count)
            return;
        const PhoneList& phone = found.phones[link.phone];
        if (!made_object(heap, phone.list, st::hash_list_bytes, found.hash_list_class) ||
            load<uint64_t>(phone.list + sh::list_items) != phone.items ||
            !made_array(array_type, heap, made, link.length, st::hash_bytes,
                        found.hash_items_class) ||
            phone.size >= link.length)
            return;
        for (uint32_t i = 0; i < found.phone_count; ++i) {
            if (found.phones[i].items == made)
                return;
        }
        // The same conversations with more room: nothing the phone shows
        // changes until the thread is put in front of them.
        for (uint32_t i = 0; i < phone.size; ++i) {
            const uint64_t offset = sh::array_elements + uint64_t{i} * st::hash_bytes;
            store<uint32_t>(made + offset, load<uint32_t>(phone.items + offset));
        }
        store_reference(game, phone.list + sh::list_items, made);
        break;
    }
    }
    link.as_expected = true;
}

// Counts the next entry as the game's dictionary does when it adds a key:
// chained in front of what its bucket held.
void count_entry(const Dictionary& dictionary, uint32_t key)
{
    const auto index = static_cast<uint32_t>(dictionary.count);
    const uint64_t entry = entry_address(dictionary.entries, index);
    const uint32_t hash_code = key & 0x7FFFFFFFu;
    const uint64_t bucket =
        dictionary.buckets + sh::array_elements + uint64_t{hash_code % dictionary.length} * 4u;
    store<int32_t>(entry + sh::entry_hash_code, static_cast<int32_t>(hash_code));
    store<int32_t>(entry + sh::entry_next, load<int32_t>(bucket));
    store<uint32_t>(entry + sh::entry_key, key);
    store<uint32_t>(entry + sh::entry_key + 4u, 0u);
    store<int32_t>(bucket, dictionary.count);
    store<int32_t>(dictionary.object + sh::dictionary_count, dictionary.count + 1);
    store<uint32_t>(dictionary.object + sh::dictionary_version,
                    load<uint32_t>(dictionary.object + sh::dictionary_version) + 1u);
}

struct Publish {
    const TextMessagesGame* game = nullptr;
    Heap heap{};
    StartFound found{};
    uint32_t thread = 0u;
    uint32_t message = 0u;
    bool as_expected = false;
};

// Once all of it is there: the saved slot, both entries counted, the thread
// first in the saved order, then first on each of its phones.
void publish_thunk(void* user)
{
    auto& publish = *static_cast<Publish*>(user);
    const Heap& heap = publish.heap;
    const StartFound& found = publish.found;
    const uint64_t array_type = address_of(publish.game->array_type);
    const uint64_t list = found.lists.waiting;
    const uint64_t state = found.states.waiting;
    if (!made_object(heap, list, list_bytes, found.list_class) ||
        load<uint64_t>(list + sh::list_items) == 0u || load<uint32_t>(list + sh::list_size) != 1u ||
        !made_object(heap, state, st::bytes, found.state_class) ||
        load<uint64_t>(state + st::head) == 0u)
        return;
    for (const std::size_t field : {st::first_list, st::second_list}) {
        const uint64_t hashes = load<uint64_t>(state + field);
        if (!made_object(heap, hashes, st::hash_list_bytes, found.hash_list_class) ||
            load<uint64_t>(hashes + st::hash_list_items) == 0u)
            return;
    }
    // Each phone's list as it was found, with room for one more now.
    for (uint32_t i = 0; i < found.phone_count; ++i) {
        const PhoneList& phone = found.phones[i];
        if (!made_object(heap, phone.list, st::hash_list_bytes, found.hash_list_class) ||
            load<uint32_t>(phone.list + sh::list_size) != phone.size)
            return;
        const uint64_t items = load<uint64_t>(phone.list + sh::list_items);
        if (!array_at(heap, array_type, items, st::hash_bytes) ||
            load<uint64_t>(items + sh::array_element_class) != found.hash_items_class ||
            load<uint32_t>(items + sh::array_length) <= phone.size)
            return;
    }
    publish.as_expected = true;

    // The saved slot before the list is counted: the phone reads a list's
    // messages with their slots.
    *reinterpret_cast<volatile uint64_t*>(static_cast<uintptr_t>(found.slot)) =
        shown_slot(publish.message);
    count_entry(found.lists, publish.thread);
    count_entry(found.states, publish.thread);
    const uint64_t places = found.order + sh::array_elements;
    for (uint32_t i = found.order_used; i > 0u; --i)
        store<uint32_t>(places + uint64_t{i} * sv::order_item,
                        load<uint32_t>(places + uint64_t{i - 1u} * sv::order_item));
    store<uint32_t>(places, publish.thread);

    // Last what the Messages app lists, the most recent first: it looks the
    // thread up in both dictionaries, which have it by now.
    for (uint32_t i = 0; i < found.phone_count; ++i) {
        const PhoneList& phone = found.phones[i];
        const uint64_t threads = load<uint64_t>(phone.list + sh::list_items) + sh::array_elements;
        for (uint32_t k = phone.size; k > 0u; --k)
            store<uint32_t>(threads + uint64_t{k} * st::hash_bytes,
                            load<uint32_t>(threads + uint64_t{k - 1u} * st::hash_bytes));
        store<uint32_t>(threads, publish.thread);
        store<uint32_t>(phone.list + sh::list_size, phone.size + 1u);
        store<uint32_t>(phone.list + sh::list_version,
                        load<uint32_t>(phone.list + sh::list_version) + 1u);
    }
}

void* made_class_of(const StartFound& found, Part part) noexcept
{
    uint64_t made = 0u;
    switch (part) {
    case Part::list:
        made = found.list_class;
        break;
    case Part::items:
        made = found.items_class;
        break;
    case Part::state:
        made = found.state_class;
        break;
    case Part::head:
        made = found.head_class;
        break;
    case Part::first_list:
    case Part::second_list:
        made = found.hash_list_class;
        break;
    case Part::first_items:
    case Part::second_items:
    case Part::phone_items:
        made = found.hash_items_class;
        break;
    }
    return reinterpret_cast<void*>(static_cast<uintptr_t>(made));
}

// Makes the thread's list and state in the current heap, one object at a
// time, then counts them. `before` is what was found before the heap was
// entered; after every object all of it is found again and has to agree.
vise_status_t build_thread(TextMessagesNative& native, const Thread& thread, uint32_t message,
                           const StartFound& before, bool& added) noexcept
{
    const TextMessagesGame& game = native.game;
    struct Step {
        Part part;
        bool array;
        uint32_t length;
        uint32_t phone;
    };
    constexpr Step thread_steps[] = {
        {Part::list, false, 0u, 0u},        {Part::items, true, 1u, 0u},
        {Part::state, false, 0u, 0u},       {Part::head, false, 0u, 0u},
        {Part::first_list, false, 0u, 0u},  {Part::first_items, true, 0u, 0u},
        {Part::second_list, false, 0u, 0u}, {Part::second_items, true, 0u, 0u},
    };
    std::array<Step, std::size(thread_steps) + tp::max_phones> steps{};
    std::size_t step_count = 0u;
    for (const Step& step : thread_steps)
        steps[step_count++] = step;
    for (uint32_t i = 0; i < before.phone_count; ++i) {
        const PhoneList& phone = before.phones[i];
        if (phone.size < phone.capacity)
            continue;
        // As the game's lists grow: twice as long, or four when it had none.
        steps[step_count++] =
            Step{Part::phone_items, true, phone.capacity == 0u ? 4u : phone.capacity * 2u, i};
    }
    Heap heap{};
    StartFound now = before;
    for (std::size_t s = 0; s < step_count; ++s) {
        const Step& step = steps[s];
        const auto* const maker = step.array ? reinterpret_cast<const void*>(game.new_array)
                                             : reinterpret_cast<const void*>(game.new_object);
        const char* const maker_name = step.array ? "new_array" : "new_object";
        MakeCall call{};
        call.game = &game;
        call.made_class = made_class_of(now, step.part);
        call.array = step.array;
        call.length = step.length;
        const FaultReport made = invoke_guarded(make_thunk, &call);
        if (made.faulted) {
            disable(native, maker_name, maker, made);
            return VISE_ERR_INTERNAL;
        }
        if (call.made == 0u)
            return VISE_OK;

        // Making it can run a collection, which can move anything: all of it
        // is found again, and has to be as it was.
        StartFound again{};
        const Lookup lookup = find_start(native, thread, heap, again);
        if (lookup == Lookup::fault)
            return VISE_ERR_INTERNAL;
        if (lookup != Lookup::found || !same_start(before, again))
            return VISE_OK;

        Link link{};
        link.game = &game;
        link.heap = heap;
        link.found = again;
        link.part = step.part;
        link.made = call.made;
        link.length = step.length;
        link.phone = step.phone;
        link.message = message;
        const FaultReport linked = invoke_guarded(link_thunk, &link);
        if (linked.faulted) {
            disable(native, "write",
                    reinterpret_cast<const void*>(static_cast<uintptr_t>(call.made)), linked);
            return VISE_ERR_INTERNAL;
        }
        if (!link.as_expected) {
            // Not a fault, but not what the game's function is known to make
            // either: the report says faulted = false.
            disable(native, maker_name, maker, linked);
            return VISE_ERR_INTERNAL;
        }
        now = again;
    }

    // Nothing was made since the last look: what it found is where it is.
    Publish publish{};
    publish.game = &game;
    publish.heap = heap;
    publish.found = now;
    publish.thread = thread.hash;
    publish.message = message;
    const FaultReport published = invoke_guarded(publish_thunk, &publish);
    if (published.faulted) {
        disable(native, "write", reinterpret_cast<const void*>(static_cast<uintptr_t>(now.slot)),
                published);
        return VISE_ERR_INTERNAL;
    }
    if (!publish.as_expected) {
        disable(native, "write", reinterpret_cast<const void*>(static_cast<uintptr_t>(now.slot)),
                published);
        return VISE_ERR_INTERNAL;
    }
    added = true;
    return VISE_OK;
}

vise_status_t start_thread(TextMessagesNative& native, const Thread& thread, uint32_t message,
                           bool& added) noexcept
{
    Heap heap{};
    StartFound before{};
    switch (find_start(native, thread, heap, before)) {
    case Lookup::fault:
        return VISE_ERR_INTERNAL;
    case Lookup::found:
        break;
    default:
        return VISE_OK;
    }
    HeapCall call{};
    call.game = &native.game;
    call.heap = before.heap;
    return in_heap(native, call,
                   [&]() noexcept { return build_thread(native, thread, message, before, added); });
}

vise_status_t add_message(TextMessagesNative& native, uint32_t message, bool& added) noexcept
{
    const TextMessagesGame& game = native.game;
    added = false;
    if (message == 0u)
        return VISE_OK;

    TableRead table{};
    table.game = &game;
    table.message = message;
    const FaultReport looked_up = invoke_guarded(tables_thunk, &table);
    if (looked_up.faulted) {
        disable(native, "tables", game.tables, looked_up);
        return VISE_ERR_INTERNAL;
    }
    if (!table.ok)
        return VISE_OK;

    Heap heap{};
    Found before{};
    switch (find_list(native, table.thread, message, heap, before)) {
    case Lookup::fault:
        return VISE_ERR_INTERNAL;
    case Lookup::none:
        return VISE_OK;
    case Lookup::absent:
        return start_thread(native, table.thread, message, added);
    case Lookup::found:
        break;
    }
    if (before.has_message)
        return VISE_OK;

    // The new array has to come from the heap the list is in.
    HeapCall call{};
    call.game = &game;
    call.heap = before.heap;
    call.length = before.size + 1u;
    call.element_class = reinterpret_cast<void*>(static_cast<uintptr_t>(before.element_class));
    return in_heap(native, call, [&]() noexcept {
        return grow_list(native, call, table.thread, message, before, added);
    });
}

bool is_set_up(const TextMessagesNative* native) noexcept
{
    return native && native->thread_ready && native->readable_from && native->game.tables &&
           native->game.array_type && native->game.heap_base && native->game.young_base &&
           native->game.card_table && native->game.heaps && native->game.enter_heap &&
           native->game.leave_heap && native->game.new_array && native->game.new_object &&
           native->game.lock_heap && native->game.unlock_heap;
}

struct HookField {
    std::string_view name;
    uint32_t TextMessagesHook::*member;
};

constexpr HookField hook_fields[] = {
    {"tables", &TextMessagesHook::tables},
    {"array_type", &TextMessagesHook::array_type},
    {"heap_base", &TextMessagesHook::heap_base},
    {"young_base", &TextMessagesHook::young_base},
    {"card_table", &TextMessagesHook::card_table},
    {"heaps", &TextMessagesHook::heaps},
    {"enter_heap", &TextMessagesHook::enter_heap},
    {"leave_heap", &TextMessagesHook::leave_heap},
    {"new_array", &TextMessagesHook::new_array},
    {"lock_heap", &TextMessagesHook::lock_heap},
    {"unlock_heap", &TextMessagesHook::unlock_heap},
    {"new_object", &TextMessagesHook::new_object},
};

} // namespace

bool text_messages_from_located(const LocatorResult& located, TextMessagesHook& out)
{
    if (!located.ok)
        return false;
    TextMessagesHook hook{};
    for (const auto& field : hook_fields) {
        const auto rva = located.rva(field.name);
        if (!rva.has_value())
            return false;
        hook.*field.member = *rva;
    }
    out = std::move(hook);
    return true;
}

bool resolve_text_messages(const TextMessagesHook& hook, uint64_t image_base, uint32_t image_size,
                           TextMessagesGame& out) noexcept
{
    if (image_base == 0u || image_size == 0u ||
        image_base > std::numeric_limits<uint64_t>::max() - image_size)
        return false;
    for (const auto& field : hook_fields) {
        const uint32_t rva = hook.*field.member;
        if (rva == 0u || rva >= image_size)
            return false;
    }
    const auto at = [image_base](uint32_t rva) {
        return reinterpret_cast<void*>(static_cast<uintptr_t>(image_base + rva));
    };
    TextMessagesGame game{};
    game.tables = static_cast<void* const*>(at(hook.tables));
    game.array_type = at(hook.array_type);
    game.heap_base = static_cast<const uint64_t*>(at(hook.heap_base));
    game.young_base = static_cast<const uint64_t*>(at(hook.young_base));
    game.card_table = static_cast<uint8_t* const*>(at(hook.card_table));
    game.heaps = static_cast<void* const*>(at(hook.heaps));
    game.enter_heap = reinterpret_cast<decltype(game.enter_heap)>(at(hook.enter_heap));
    game.leave_heap = reinterpret_cast<decltype(game.leave_heap)>(at(hook.leave_heap));
    game.new_array = reinterpret_cast<decltype(game.new_array)>(at(hook.new_array));
    game.lock_heap = reinterpret_cast<decltype(game.lock_heap)>(at(hook.lock_heap));
    game.unlock_heap = reinterpret_cast<decltype(game.unlock_heap)>(at(hook.unlock_heap));
    game.new_object = reinterpret_cast<decltype(game.new_object)>(at(hook.new_object));
    out = game;
    return true;
}

vise_status_t text_message_add_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<TextMessagesNative*>(user);
    if (!is_set_up(native))
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != text_message_add_native_args)
        return VISE_ERR_INVALID_ARG;

    // A hash is 32 bits. A wider value (a call with a 64-bit argument) is not
    // cut down to the message in its low half.
    const uint64_t hash = ctx.arg_u64(0);
    if (hash > std::numeric_limits<uint32_t>::max())
        return VISE_ERR_INVALID_ARG;
    const auto message = static_cast<uint32_t>(hash);
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard<std::mutex> guard(native->mutex);
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    bool added = false;
    const vise_status_t status = add_message(*native, message, added);
    if (status == VISE_OK)
        ctx.set_return_u64(added ? 1u : 0u);
    return status;
}

} // namespace vise::core
