#pragma once
#include <vise.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum vise_vfs_startup_result {
    VISE_VFS_NO_RUNTIME, VISE_VFS_NO_OVERRIDES, VISE_VFS_ACTIVE, VISE_VFS_UNAVAILABLE
} vise_vfs_startup_result;

/* Optional host notification, resolved by export name. The host must own the
 * filesystem initialization barrier, after device construction and before
 * startup readers are released. No thread may be executing the resolver
 * during installation. A sampled vtable address does not establish this.
 * Call after plugin initialization and before shutdown, outside loader lock.
 * Hosts without this event retain the existing initialization and tick paths.
 */
typedef vise_vfs_startup_result (VISE_CALL *vise_vfs_filesystem_ready_fn)(void);

/* Probe the optional export on the already-loaded plugin. The returned table
 * lives in that module; discard it before unloading. Discovery is side-effect
 * free. This capability describes the consumer, not host event availability. */
#define VISE_VFS_STARTUP_QUERY_V1 "vise_vfs_query_startup_v1"
typedef struct vise_vfs_startup_api_v1 {
    uint32_t size;
    uint32_t version;
    vise_vfs_filesystem_ready_fn filesystem_ready;
} vise_vfs_startup_api_v1;
typedef const vise_vfs_startup_api_v1* (VISE_CALL *vise_vfs_startup_query_fn)(void);

static inline vise_vfs_filesystem_ready_fn
vise_vfs_discover_startup_v1(vise_vfs_startup_query_fn query) {
    const vise_vfs_startup_api_v1* api = query ? query() : NULL;
    return api && api->version == 1 && api->size >= sizeof(*api)
        ? api->filesystem_ready : NULL;
}

#ifdef __cplusplus
}
#endif

