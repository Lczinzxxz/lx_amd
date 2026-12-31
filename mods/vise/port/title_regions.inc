// What a plugin is told of the title's memory (Windows). The title reserves one block and sees one; under it lie views of
// memory shared with the card, 2 MB each, and Windows' VirtualQuery names every view as an allocation of its own. A
// plugin that walks an allocation (Leonida Outfitters: the script heap) would stop at the first view.
#ifdef _WIN32
SIZE_T WINAPI title_virtual_query(LPCVOID at, PMEMORY_BASIC_INFORMATION out, SIZE_T len) noexcept
{
    const SIZE_T got = ::VirtualQuery(at, out, len);
    if (got < sizeof(*out) || out->State == MEM_FREE || (out->State == MEM_COMMIT && out->Type != MEM_MAPPED))
        return got;
    const pengvin_host_api_t* const host = PENGVIN_VISE_HOST_WITH(regions);
    pengvin_memory_region_t info{};
    info.size = sizeof(info);
    if (!host || !host->regions.query ||
        !host->regions.query(host->regions.ctx, reinterpret_cast<uintptr_t>(at), &info) ||
        info.owner != PENGVIN_REGION_OWNER_TITLE)
        return got;
    out->BaseAddress = reinterpret_cast<PVOID>(info.base);
    out->AllocationBase = reinterpret_cast<PVOID>(info.allocation_base);
    out->AllocationProtect = info.allocation_protect;
    out->RegionSize = info.region_size;
    out->State = info.state;
    out->Protect = info.protect;
    out->Type = info.kind;
    return got;
}

void show_title_regions(HMODULE module) noexcept
{
    auto* const base = reinterpret_cast<uint8_t*>(module);
    if (!base)
        return;
    const auto* const nt =
        reinterpret_cast<const IMAGE_NT_HEADERS*>(base + reinterpret_cast<const IMAGE_DOS_HEADER*>(base)->e_lfanew);
    const DWORD size = nt->OptionalHeader.SizeOfImage;
    const DWORD at = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT].VirtualAddress;
    if (at == 0u || at >= size)
        return;
    for (auto* d = reinterpret_cast<const IMAGE_IMPORT_DESCRIPTOR*>(base + at); d->Name != 0u; ++d) {
        if (d->OriginalFirstThunk == 0u || d->OriginalFirstThunk >= size || d->FirstThunk >= size)
            continue;
        auto* name = reinterpret_cast<const IMAGE_THUNK_DATA*>(base + d->OriginalFirstThunk);
        auto* slot = reinterpret_cast<IMAGE_THUNK_DATA*>(base + d->FirstThunk);
        for (; name->u1.AddressOfData != 0u; ++name, ++slot) {
            if (IMAGE_SNAP_BY_ORDINAL(name->u1.Ordinal) || name->u1.AddressOfData >= size)
                continue;
            const auto* const by_name = reinterpret_cast<const IMAGE_IMPORT_BY_NAME*>(base + name->u1.AddressOfData);
            DWORD was = 0;
            if (std::strcmp(by_name->Name, "VirtualQuery") != 0 ||
                !::VirtualProtect(&slot->u1.Function, sizeof(slot->u1.Function), PAGE_READWRITE, &was))
                continue;
            slot->u1.Function = reinterpret_cast<ULONGLONG>(&title_virtual_query);
            (void)::VirtualProtect(&slot->u1.Function, sizeof(slot->u1.Function), was, &was);
        }
    }
}
#endif
