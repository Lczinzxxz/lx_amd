// See companion_entries.S. The function of vise_core.dll that leads to `target`; null when all are taken.
extern char companion_entries[];
extern void* volatile companion_targets[256];

__declspec(dllexport) void* vise_companion_entry(void* target)
{
    for (int i = 0; i < 256; ++i) {
        void* const was = __sync_val_compare_and_swap(&companion_targets[i], (void*)0, target);
        if (was == (void*)0 || was == target)
            return companion_entries + 16 * i;
    }
    return (void*)0;
}
