#ifndef VISE_VFS_ANIM_H
#define VISE_VFS_ANIM_H

#include <vise.h>

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Size-tagged snapshot of custom animation assets registered by vise-vfs.
 * Major must match. Callers may use a smaller minor when `size` covers the
 * fields they read. */
#define VISE_VFS_ANIM_CATALOG_ABI_MAJOR 1u
#define VISE_VFS_ANIM_CATALOG_ABI_MINOR 0u

typedef struct vise_vfs_anim_catalog_v1 {
    uint32_t size;
    uint16_t abi_major;
    uint16_t abi_minor;
    uint64_t (VISE_CALL *generation)(void);
    /* Copies a UTF-8 NUL-terminated JSON array of registered custom animation
     * assets. Returns the full JSON byte length excluding the NUL. When
     * out_buf != NULL and out_cap > 0, writes min(len, out_cap - 1) bytes and
     * a NUL. A NULL out_buf or zero out_cap only reports the length. */
    size_t (VISE_CALL *copy_snapshot_json)(char* out_buf, size_t out_cap);
} vise_vfs_anim_catalog_v1;

VISE_PLUGIN_EXPORT const vise_vfs_anim_catalog_v1* VISE_CALL vise_vfs_get_anim_catalog_v1(void);

#ifdef __cplusplus
}
#endif

#endif /* VISE_VFS_ANIM_H */
