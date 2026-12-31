#ifndef VISE_PORT_IMGUI_PORT_H
#define VISE_PORT_IMGUI_PORT_H

/*
 * PengVIn-specific Dear ImGui context exports for native Linux (.so) plugins.
 *
 * Contract:
 *   - Built against Dear ImGui 1.91.6 with default imconfig.h
 *     (ImTextureID = ImU64, ImDrawIdx = unsigned short). External plugins
 *     linking their own Dear ImGui copy MUST compile the exact same version
 *     and imconfig.h, and should verify vise_core_get_imgui_version() ==
 *     IMGUI_VERSION before calling ImGui::SetCurrentContext().
 *   - Call vise_core_get_imgui_context() on EVERY register_ui callback
 *     invocation and NEVER cache the returned pointer across frames or use it
 *     from any thread other than the overlay thread. Outside an active
 *     register_ui dispatch (or if the overlay host could not prepare a frame),
 *     vise_core_get_imgui_context() returns NULL.
 *   - External plugins linking their own Dear ImGui copy should compile with a
 *     non-aborting IM_ASSERT (or NDEBUG) so plugin-side assertions (e.g.
 *     mismatched EndChild/EndGroup) do not abort the title.
 *   - ImGui::Image() expects a PengVIn overlay canvas ID cast to ImTextureID.
 *   - vise_core_get_imgui_alloc_funcs() is provided for parity with the
 *     Windows DLL pattern (SetAllocatorFunctions before SetCurrentContext).
 */

#ifdef __cplusplus
extern "C" {
#endif

void* vise_core_get_imgui_context(void);

void vise_core_get_imgui_alloc_funcs(void** out_alloc, void** out_free, void** out_user);

const char* vise_core_get_imgui_version(void);

#ifdef __cplusplus
}
#endif

#endif /* VISE_PORT_IMGUI_PORT_H */
