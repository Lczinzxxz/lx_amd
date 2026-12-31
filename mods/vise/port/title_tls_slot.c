/* ViceHook.dll's own part. Mods look for the title's thread storage as every Windows port has it: a slot of the array at
 * gs:[58h] whose block holds the running script at +1478h. PengVIn keeps that block in an array of its own, so this DLL
 * owns a slot (its static TLS below) and shows the title's block in it on every title thread. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <intrin.h>

unsigned long _tls_index = 0;
/* A thread without a title block shows zeroes as far as mods read. */
#pragma section(".tls", long, read, write)
#pragma section(".tls$ZZZ", long, read, write)
__declspec(allocate(".tls")) char _tls_start = 0;
__declspec(allocate(".tls$ZZZ")) char _tls_end = 0;
const IMAGE_TLS_DIRECTORY64 _tls_used = {
    (ULONGLONG)&_tls_start, (ULONGLONG)&_tls_end, (ULONGLONG)&_tls_index, 0, 0x8000, 0};

static DWORD own = TLS_OUT_OF_INDEXES; /* this thread's block as Windows made it */

static void** slot(void) {
    void** array = (void**)__readgsqword(0x58);
    return array ? array + _tls_index : 0;
}

/* The title's block for this thread; 0: as before. Windows frees what it finds in the slot when the thread ends. */
__declspec(dllexport) void pengvin_show_title_tls(void* block) {
    void** at = slot();
    void* was;
    if (!at || own == TLS_OUT_OF_INDEXES || *at == block) return;
    was = TlsGetValue(own);
    if (!block) {
        if (was) *at = was, TlsSetValue(own, 0);
        return;
    }
    if (!was && !TlsSetValue(own, *at)) return;
    *at = block;
}

BOOL WINAPI entry(HINSTANCE self, DWORD why, void* unused) {
    (void)unused;
    if (why == DLL_PROCESS_ATTACH) {
        HMODULE stay;
        own = TlsAlloc();
        /* Unloaded, it could no longer give the threads their own blocks back. */
        GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, (LPCWSTR)self, &stay);
    } else if (why == DLL_THREAD_DETACH || why == DLL_PROCESS_DETACH) {
        pengvin_show_title_tls(0);
    }
    return TRUE;
}
