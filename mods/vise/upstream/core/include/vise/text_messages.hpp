#pragma once

// VISE::_ADD_TEXT_MESSAGE: deliver one of the game's text messages to the
// phone, at the end of the thread it belongs to.
//
// The messages the phone shows are script state, kept twice on the game's
// script heap: one list of message hashes per thread, held in a dictionary,
// and the saved form of the same thing, an array of slots (a message and its
// state) in which every thread has a run of its own. The phone reads the two
// together, the n-th message of a list with the n-th slot of its thread's
// run, so a message has to be in both: with a list longer than its saved
// slots the game crashes when the phone lists the conversations.
//
// The game builds the lists from the save when it loads one, each exactly as
// long as it needs to be, so a new message needs a longer list. VISE makes
// one the way the game's own code would: with the list's heap made the
// current one and its lock held, it has the script runtime make a new array
// one longer, copies the list over, adds the message, fills the thread's
// next saved slot with it (as a message that was read) and points the list
// at the new array (with the card mark the collector needs). The old array
// is left to the collector.
//
// The message is delivered for good. The slot is part of what the game
// saves: from the game's next save on the message is in that conversation
// whenever the save is loaded, like one the game sent itself, and there is
// no native that takes it out again.
//
// A thread the player has no messages in yet has no list. The native starts
// it the way the game's own loader does when a save has the thread: it makes
// the thread's list (holding the message) and the thread's state, copied in
// shape from what the loader gives every thread (an object with a head and two
// empty lists of hashes), adds both to their dictionaries, fills the first
// saved slot of the thread's run and puts the thread first in the saved order
// of conversations. Each new object is tied into a dictionary entry the game
// does not read yet before the next one is made, so a collection that runs
// meanwhile keeps it (and moves it, if it moves it, where the native looks);
// everything is found again after every object, and the entries are counted
// only once all of it is there. Last, the thread is put first in the list of
// conversations of each phone one of its participants has (the engine's
// tables say who takes part): that list is what the Messages app shows, so
// the conversation is there at once, without loading a save. A phone's list
// with no room for one more is first given an array twice as long with the
// same conversations in it, as the game's own lists grow.
//
// What the native refuses (it then returns false, and nothing the game
// counts or shows has changed):
//   - a hash that is not a message in the game's tables;
//   - a thread the player has no messages in yet that cannot be started for
//     certain: it is in the saved order or on a phone already, a slot of its
//     run is not free, the order or either dictionary is full or not as
//     expected, no other thread has a state to copy the shape of, the tables
//     do not say who takes part, or none of them has a phone, one has a
//     phone with no list yet, or two phones share a list;
//   - a message the thread already shows;
//   - a thread whose saved slots are all taken, or do not hold exactly the
//     messages of its list;
//   - any time the lists or the saved slots cannot be told apart for certain
//     (no save loaded, or more than one dictionary of lists or more than one
//     holder of saved slots in the heap).
// A start refused after objects were made (the game made no object, or the
// heap changed meanwhile) leaves them in dictionary entries past the count,
// where the game does not look and puts its own next entry, and a phone's
// list given a longer array keeps it, with the same conversations in it.
// Every object is found again on every call, by the type ids the script
// runtime gives its classes, and checked before anything is written.
// The addresses come from the profile's hooks.text_messages (see
// vise::core::TextMessagesHook).
//
// Lua:
//   vise.native.call("VISE::_ADD_TEXT_MESSAGE", "u32->b", message)
//     message  the hash of a message in the game's text message tables.
//     true when the thread now ends with the message.
// The message's words are a text label, so VISE::_SET_TEXT_LABEL can give it
// a mod's own words first.

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>
#include <vise/profile.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>

namespace vise::core {

inline constexpr uint64_t text_message_add_native_hash = 0x5649534554584D31ull; // "VISETXM1"
inline constexpr const char* text_message_add_native_name = "VISE::_ADD_TEXT_MESSAGE";
inline constexpr uint32_t text_message_add_native_args = 1u;

// The game's script heap and the objects in it, as the game lays them out.
namespace script_heap {

// What the game's write barrier takes as the heap, from its base.
inline constexpr uint64_t span = 0x1000000ull;
// The young part, from its own base: [young, young + young_last].
inline constexpr uint64_t young_last = 0x1FFFFFull;
// One card byte covers this many bytes of heap (as a shift).
inline constexpr unsigned card_shift = 9u;
inline constexpr std::size_t heap_count = 3u;
// Old objects sit in blocks of this size; a block starts with a header.
inline constexpr uint64_t block_size = 0x4000ull;
// Block header: the heap that owns the block, plus block_owner_bias.
inline constexpr std::size_t block_owner = 0x18u;
inline constexpr uint64_t block_owner_bias = 0x100ull;
// An object too big for a block has a header of its own in front of it. The
// 8 bytes before the object say how far back the header starts; the header
// holds the object's size (the low three bits are flags), the large-object
// space of the heap that owns it (a part of the heap object) and that
// distance again.
inline constexpr uint64_t large_header = 0x28ull; // the shortest such header
inline constexpr uint64_t large_header_max = 0x100ull;
inline constexpr std::size_t large_back = 8u;
inline constexpr std::size_t large_size = 0x08u;
inline constexpr std::size_t large_owner = 0x10u;
inline constexpr std::size_t large_distance = 0x20u;
inline constexpr uint64_t large_owner_bias = 0x10D8ull;
// Heap object: where its young objects go, and its own index.
inline constexpr std::size_t heap_young_begin = 0x48u;
inline constexpr std::size_t heap_young_end = 0x50u;
inline constexpr std::size_t heap_index = 0x3988u;

// Any object starts with its class; a class holds its type id.
inline constexpr std::size_t class_type_id = 0x10u;

// Array: class (always the array type), length, capacity, element size,
// flags, element class, then the elements.
inline constexpr std::size_t array_length = 0x08u;
inline constexpr std::size_t array_capacity = 0x0Cu;
inline constexpr std::size_t array_element_size = 0x10u;
inline constexpr std::size_t array_element_class = 0x20u;
inline constexpr std::size_t array_elements = 0x28u;

// List: class, items array, size, version.
inline constexpr std::size_t list_items = 0x08u;
inline constexpr std::size_t list_size = 0x10u;    // u32
inline constexpr std::size_t list_version = 0x14u; // u32

// Dictionary: class, buckets (an array of i32, one per entry), entries,
// count, version, free list, free count. A bucket holds the index of the
// last entry added to it, -1 for none; an entry's `next` the entry added to
// the bucket before it (-1: none). The bucket of a key is its hash code
// modulo the number of buckets.
inline constexpr std::size_t dictionary_buckets = 0x08u;
inline constexpr std::size_t dictionary_entries = 0x10u;
inline constexpr std::size_t dictionary_count = 0x18u;      // i32
inline constexpr std::size_t dictionary_version = 0x1Cu;    // i32
inline constexpr std::size_t dictionary_free_list = 0x20u;  // i32, -1 for none
inline constexpr std::size_t dictionary_free_count = 0x24u; // i32
inline constexpr std::size_t dictionary_bytes = 0x28u;

// Dictionary entry: hash code (key & 0x7FFFFFFF), next, key, value.
inline constexpr std::size_t entry_size = 24u;
inline constexpr std::size_t entry_hash_code = 0u;
inline constexpr std::size_t entry_next = 4u; // i32
inline constexpr std::size_t entry_key = 8u;
inline constexpr std::size_t entry_value = 16u;
// The entry of a dictionary whose values are u32: the value right after the key.
inline constexpr std::size_t small_entry_size = 16u;
inline constexpr std::size_t small_entry_value = 12u;

} // namespace script_heap

// The classes of the phone's message lists, by type id.
inline constexpr uint64_t text_message_entries_type = 0x8E2D84BF0488A6DEull; // thread -> list entries
inline constexpr uint64_t text_message_list_type = 0x37FBC8516B7EF210ull;    // a thread's list
inline constexpr uint64_t text_message_items_type = 0x8DE04D5CD9552993ull;   // its u32 items
// A list longer than this is not one of the phone's.
inline constexpr uint32_t text_message_max_list = 4096u;
// The dictionary of lists itself.
inline constexpr uint64_t text_message_lists_type = 0x04231CA283AC8A10ull;

// The phone's state of each thread, in a second dictionary keyed by thread:
// an object with a head and two lists of hashes. The loader gives a thread
// with nothing chosen yet a head of index -1 and a shared object, and two
// lists, each with an empty array of its own.
inline constexpr uint64_t text_message_states_type = 0x2A5C6AB22D58B21Dull;        // the dictionary
inline constexpr uint64_t text_message_state_entries_type = 0xE8462D8A6E4526F6ull; // its entries
inline constexpr uint64_t text_message_state_type = 0x721436B99E8A6869ull;         // a thread's state
inline constexpr uint64_t text_message_state_head_type = 0x0156FBFEA25D7373ull;    // its head
inline constexpr uint64_t text_message_hash_list_type = 0x3BCBB4E9342CDD57ull;     // its lists
inline constexpr uint64_t text_message_hash_items_type = 0xFB9ED3D410EDB0D9ull;    // their items
namespace text_message_state {
inline constexpr std::size_t head = 0x08u;
inline constexpr std::size_t first_list = 0x10u;
inline constexpr std::size_t second_list = 0x18u;
inline constexpr std::size_t bytes = 0x20u;
inline constexpr std::size_t head_index = 0x10u;  // u32, 0xFFFFFFFF for none
inline constexpr std::size_t head_shared = 0x18u; // the same object in every head
inline constexpr std::size_t head_bytes = 0x30u;
inline constexpr std::size_t hash_list_items = 0x08u;
inline constexpr std::size_t hash_list_bytes = 0x20u;
inline constexpr std::size_t hash_bytes = 4u;
} // namespace text_message_state

// The conversations each phone lists, most recent first: what the Messages
// app shows (it then looks each one up in the dictionaries above). A
// dictionary maps a phone (by hash) to a list of thread hashes, of the same
// class as a state's lists of hashes; the object that holds it holds the
// dictionary of lists too. A thread is on the phone of each of its
// participants that has one, and a dictionary with u32 values maps the
// characters that have a phone to it.
inline constexpr uint64_t text_message_model_type = 0x95C0B0401FF5DD18ull;  // holds both
inline constexpr uint64_t text_message_phones_type = 0x0B62A8A5790AE3D5ull; // phone -> threads
inline constexpr uint64_t text_message_phone_entries_type = 0x0D8AA753B3D22566ull;
inline constexpr uint64_t text_message_character_phones_type = 0x421ADFB5D30DB480ull;
inline constexpr uint64_t text_message_character_phone_entries_type = 0xE11117B05E38B959ull;
namespace text_message_phones {
inline constexpr std::size_t model_phones = 0x08u; // the dictionary of phones
inline constexpr std::size_t model_lists = 0x10u;  // the dictionary of lists
inline constexpr std::size_t model_bytes = 0x18u;
// Phones one thread can be on; a thread with more is not started.
inline constexpr std::size_t max_phones = 4u;
// A phone's list longer than this is not one of the phone's.
inline constexpr uint32_t max_list = 4096u;
} // namespace text_message_phones

// The saved messages: an array of slots on the script heap, and the object
// that holds it next to the version of the data it was saved with.
namespace text_message_save {
inline constexpr std::size_t slot_size = 8u;
inline constexpr std::size_t slot_message = 0u; // u32, 0 while the slot is free
inline constexpr std::size_t slot_state = 4u;   // u32
inline constexpr std::size_t owner_version = 0x08u; // i32
inline constexpr std::size_t owner_slots = 0x10u;   // the array of slots
inline constexpr std::size_t owner_bytes = 0x18u;
// The saved order of the conversations: an array of thread hashes, the most
// recent first, then zeros.
inline constexpr std::size_t owner_order = 0x18u;
inline constexpr std::size_t owner_order_bytes = 0x20u;
inline constexpr std::size_t order_item = 4u;
inline constexpr uint32_t max_order = 4096u;
} // namespace text_message_save
inline constexpr uint64_t text_message_save_type = 0xE9D21738E920CF31ull;       // a saved slot
inline constexpr uint64_t text_message_save_owner_type = 0x01822F87B44ADA98ull; // what holds them
inline constexpr uint64_t text_message_order_type = 0x6692B2969DBE7167ull;      // the order's items
// The state of a message that was delivered and read.
inline constexpr uint32_t text_message_shown_state = 0x00102010u;

// The engine's text message tables: the version of the data, how many slots
// a save has, the threads and a flat hash map of messages.
namespace text_message_tables {
inline constexpr std::size_t version = 0x00u;    // i32
inline constexpr std::size_t save_slots = 0x04u; // i32, every thread's run together
inline constexpr int32_t max_save_slots = 0x100000;
// The thread records, sorted by thread hash.
inline constexpr std::size_t thread_data = 0x10u;
inline constexpr std::size_t thread_count = 0x18u; // u16
inline constexpr std::size_t thread_entry_size = 0x28u;
inline constexpr std::size_t thread_key = 0x00u;        // the thread's hash
inline constexpr std::size_t thread_hash = 0x10u;       // and again, in the record itself
inline constexpr std::size_t thread_first_slot = 0x20u; // i32, where its run of slots starts
inline constexpr std::size_t thread_slot_count = 0x24u; // i32, how many slots its run has
// The messages.
inline constexpr std::size_t groups = 0x20u;      // u32, a power of two
inline constexpr std::size_t group_data = 0x28u;  // the groups
inline constexpr uint32_t max_groups = 0x10000u;
inline constexpr std::size_t slots_per_group = 16u; // one control byte each, then the slots
inline constexpr std::size_t slot_size = 56u;       // key, padding, 48-byte record
inline constexpr std::size_t slot_message = 0x10u;  // the record's own hash
inline constexpr std::size_t slot_thread = 0x14u;   // the thread it belongs to
inline constexpr std::size_t group_size = slots_per_group + slots_per_group * slot_size;
// Who takes part in each thread (characters, by hash): a flat hash map of the
// same kind, whose slots are {u32 thread, pad, u32, u32 count, u32* characters}.
inline constexpr std::size_t participant_groups = 0x78u;     // u32, a power of two
inline constexpr std::size_t participant_group_data = 0x80u; // the groups
inline constexpr std::size_t participant_slot_size = 0x18u;
inline constexpr std::size_t participant_count = 0x0Cu; // u32
inline constexpr std::size_t participant_items = 0x10u;
inline constexpr std::size_t participant_group_size =
    slots_per_group + slots_per_group * participant_slot_size;
inline constexpr uint32_t max_participants = 8u;
} // namespace text_message_tables

// The game functions and data the native uses, at their addresses in the
// running game (or fakes, in tests).
struct TextMessagesGame {
    // Holds the engine's text message tables; null while none are loaded.
    void* const* tables = nullptr;
    // What every script array starts with (the array type).
    const void* array_type = nullptr;
    const uint64_t* heap_base = nullptr;
    const uint64_t* young_base = nullptr;
    uint8_t* const* card_table = nullptr;
    // script_heap::heap_count heap objects.
    void* const* heaps = nullptr;
    // Makes `heap` the calling thread's current heap; what was current goes
    // into `scope` (8 bytes) for leave_heap.
    void* (VISE_GAME_CALL *enter_heap)(void* scope, int32_t heap) = nullptr;
    void (VISE_GAME_CALL *leave_heap)(void* scope) = nullptr;
    // A new array in the current heap; capacity 0 means "as long as length".
    void* (VISE_GAME_CALL *new_array)(uint32_t length, uint32_t capacity, void* element_class) = nullptr;
    // A new object of `object_class` in the current heap, put in `*out` (with
    // the write barrier when `out` is in the heap).
    void (VISE_GAME_CALL *new_object)(void* out, void* object_class) = nullptr;
    // Take and give back the current heap's lock for the calling thread. The
    // collector waits for it, so nothing in that heap moves while it is held
    // (but for the collection new_array may run itself).
    void (VISE_GAME_CALL *lock_heap)() = nullptr;
    void (VISE_GAME_CALL *unlock_heap)() = nullptr;
};

// Fills `out` from a successful locate_code() run of
// hooks.text_messages.locate: each address field from the step of the same
// name. False when a field has no step.
bool text_messages_from_located(const LocatorResult& located, TextMessagesHook& out);

// Fills `out` with the hook's addresses relative to `image_base`. False when
// any of them is 0 or lies outside the image.
bool resolve_text_messages(const TextMessagesHook& hook, uint64_t image_base, uint32_t image_size,
                           TextMessagesGame& out) noexcept;

// What the native needs at run time; its `user`.
struct TextMessagesNative {
    TextMessagesGame game{};
    // True on a thread where the game's functions may be called (the game
    // script thread). Required.
    bool (*thread_ready)() noexcept = nullptr;
    // How many bytes from `address` on are readable memory of one allocation,
    // `max` at most. The script heap is searched no further. Required.
    std::size_t (*readable_from)(uint64_t address, std::size_t max) noexcept = nullptr;
    // Told about a fault in one step ("tables", "find", "enter_heap",
    // "lock_heap", "new_array", "new_object", "write", "unlock_heap",
    // "leave_heap").
    // Optional.
    void (*on_fault)(const char* step, const void* target, const FaultReport& report) noexcept =
        nullptr;
    // Set after any fault: the native then refuses every call.
    std::atomic<bool> disabled{false};
    std::mutex mutex; // one call at a time
};

vise_status_t text_message_add_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
