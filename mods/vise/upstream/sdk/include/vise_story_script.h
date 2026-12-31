#ifndef VISE_STORY_SCRIPT_H
#define VISE_STORY_SCRIPT_H

#include <vise.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Optional vise_core_get_story_script_api_v1 pull export, independent of the host ABI. */
#define VISE_STORY_SCRIPT_API_VERSION 1u
#define VISE_STORY_MAX_ENTRIES 4096u
#define VISE_STORY_MAX_TYPES 256u

typedef struct vise_story_entry_v1 {
    uint32_t hash, pc, arg_count;
} vise_story_entry_v1;

typedef struct vise_story_type_v1 {
    uint64_t type_hash;
    uint32_t program_hash, local_index, kind, flags;
    uint16_t payload_size;
    uint8_t has_ctor, is_value;
} vise_story_type_v1;

typedef enum vise_story_result {
    VISE_STORY_IDLE, VISE_STORY_QUEUED, VISE_STORY_STARTED, VISE_STORY_BUSY,
    VISE_STORY_NOT_LOADED, VISE_STORY_NO_ENTRY, VISE_STORY_NEED_DESCRIPTOR,
    VISE_STORY_SIZE_MISMATCH, VISE_STORY_INVALID_TYPE, VISE_STORY_POINTER_SLOT,
    VISE_STORY_UNAVAILABLE, VISE_STORY_GC_CHANGED, VISE_STORY_START_FAILED,
    VISE_STORY_SETUP_FAILED, VISE_STORY_TIMEOUT, VISE_STORY_EXPIRED
} vise_story_result;

/* Zero initialize. Defaults to the first entry, set GUID and unpause.
 * Select at most one type. A hash searches the program then its direct imports.
 * Index zero is valid. Payloads contain only plain fields, never VM handles. */
typedef struct vise_story_launch_v1 {
    uint64_t type_hash;
    uint32_t script_hash, entry_hash, stage_hash, type_index;
    uint8_t use_index, skip_guid, skip_unpause, use_entry;
} vise_story_launch_v1;

typedef struct vise_story_script_api_v1 {
    uint32_t size, version;
    void* ctx;
    /* Returns 1 for a loaded program. Writes up to capacity entries and the total count. */
    int (VISE_CALL *inspect)(void*, uint32_t script, vise_story_entry_v1*, uint32_t capacity,
                             uint32_t* count);
    /* Pass hash zero for local index lookup. */
    int (VISE_CALL *inspect_type)(void*, uint32_t script, uint64_t hash, uint32_t index,
                                  vise_story_type_v1*);
    uint32_t (VISE_CALL *list_types)(void*, uint32_t script, vise_story_type_v1*, uint32_t capacity);
    /* One outstanding launch. QUEUED copies bytes and returns a request ID.
     * Poll status with that ID. A nonzero thread ID means start took effect,
     * even if GC changed or a subsequent setup call failed. Never retry blindly. */
    vise_story_result (VISE_CALL *launch)(void*, const vise_story_launch_v1*, const void* bytes,
                                          uint32_t length, uint32_t* request_id);
    vise_story_result (VISE_CALL *status)(void*, uint32_t request_id, uint32_t* thread_id);
} vise_story_script_api_v1;

typedef int (VISE_CALL *vise_get_story_script_api_v1)(void*, uint32_t);

#ifdef __cplusplus
}
#endif
#endif
