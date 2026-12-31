#include "plugin_binary.hpp"

#include <array>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <limits>
#include <optional>
#include <set>
#include <string>
#include <utility>
#include <vector>

#ifdef _WIN32
#  define WIN32_LEAN_AND_MEAN
#  define NOMINMAX
#  include <windows.h>
#elif defined(__linux__)
#  include <elf.h>
#endif

namespace vise::offline::detail {
namespace {

constexpr char entry_name[] = "vise_plugin_init";
constexpr char shvi_entry_name[] = "shvi_plugin_load";

class BinaryFile {
public:
    explicit BinaryFile(const std::filesystem::path& path)
#ifndef _WIN32
        : file_(path, std::ios::binary)
#endif
    {
#ifdef _WIN32
        file_ = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr,
                            OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
        LARGE_INTEGER size{};
        if (file_ == INVALID_HANDLE_VALUE || !GetFileSizeEx(file_, &size))
            return;
        size_ = static_cast<uint64_t>(size.QuadPart);
#else
        if (!file_)
            return;
        file_.seekg(0, std::ios::end);
        const auto size = file_.tellg();
        if (size < 0)
            return;
        size_ = static_cast<uint64_t>(size);
#endif
        open_ = true;
    }

    ~BinaryFile()
    {
#ifdef _WIN32
        if (file_ != INVALID_HANDLE_VALUE)
            CloseHandle(file_);
#endif
    }

    BinaryFile(const BinaryFile&) = delete;
    BinaryFile& operator=(const BinaryFile&) = delete;

    bool open() const noexcept { return open_; }
    uint64_t size() const noexcept { return size_; }

    template<typename T>
    bool read(uint64_t offset, T& value)
    {
        if (offset > size_ || sizeof(T) > size_ - offset)
            return false;
#ifdef _WIN32
        LARGE_INTEGER location{};
        location.QuadPart = static_cast<LONGLONG>(offset);
        constexpr auto bytes = static_cast<DWORD>(sizeof(T));
        DWORD read_count = 0;
        return SetFilePointerEx(file_, location, nullptr, FILE_BEGIN) &&
               ReadFile(file_, &value, bytes, &read_count, nullptr) && read_count == bytes;
#else
        file_.clear();
        file_.seekg(static_cast<std::streamoff>(offset));
        return static_cast<bool>(file_.read(reinterpret_cast<char*>(&value), sizeof(T)));
#endif
    }

private:
#ifdef _WIN32
    HANDLE file_ = INVALID_HANDLE_VALUE;
#else
    std::ifstream file_;
#endif
    uint64_t size_ = 0;
    bool open_ = false;
};

#ifdef _WIN32
class PeFile {
public:
    explicit PeFile(BinaryFile& file) : file_(file)
    {
        IMAGE_DOS_HEADER dos{};
        if (!file_.read(0, dos) || dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew <= 0 ||
            !file_.read(static_cast<uint64_t>(dos.e_lfanew), pe_) ||
            pe_.Signature != IMAGE_NT_SIGNATURE ||
            pe_.FileHeader.Machine != IMAGE_FILE_MACHINE_AMD64 ||
            pe_.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC ||
            pe_.FileHeader.SizeOfOptionalHeader < sizeof(pe_.OptionalHeader) ||
            pe_.FileHeader.NumberOfSections > 96u) {
            return;
        }

        sections_.resize(pe_.FileHeader.NumberOfSections);
        auto offset = static_cast<uint64_t>(dos.e_lfanew) +
                      offsetof(IMAGE_NT_HEADERS64, OptionalHeader) +
                      pe_.FileHeader.SizeOfOptionalHeader;
        for (auto& section : sections_) {
            if (!file_.read(offset, section))
                return;
            offset += sizeof(section);
        }
        valid_ = true;
    }

    bool valid() const noexcept { return valid_; }
    bool is_dll() const noexcept
    {
        return valid_ && (pe_.FileHeader.Characteristics & IMAGE_FILE_DLL) != 0;
    }

    int find_export(const char* target, std::size_t length) const
    {
        const auto exports = directory(IMAGE_DIRECTORY_ENTRY_EXPORT);
        if (!exports.VirtualAddress)
            return 0;
        IMAGE_EXPORT_DIRECTORY table{};
        if (exports.Size < sizeof(table) || !read_rva(exports.VirtualAddress, table))
            return -1;

        uint64_t first = 0;
        uint64_t end = table.NumberOfNames;
        while (first < end) {
            const auto mid = first + (end - first) / 2;
            DWORD name_rva = 0;
            if (!read_rva(table.AddressOfNames + mid * sizeof(name_rva), name_rva) ||
                name_rva == 0) {
                return -1;
            }
            // Compare only the target's length (including its NUL terminator).
            int order = 0;
            for (std::size_t i = 0; i < length && order == 0; ++i) {
                unsigned char ch = 0;
                if (!read_rva(name_rva + i, ch))
                    return -1;
                order = ch - static_cast<unsigned char>(target[i]);
            }
            if (order == 0)
                return 1;
            if (order < 0)
                first = mid + 1;
            else
                end = mid;
        }
        return 0;
    }

    // Upstream assigns different ordinals from the VISE import library.
    // Check named imports too, including delay loads which can fail after startup.
    std::string check_vicehook_imports(DWORD lookup, HMODULE provider) const
    {
        constexpr auto invalid = "invalid ViceHook import table";
        if (!lookup || !provider)
            return invalid;
        for (uint64_t i = 0; i < 4096; ++i) {
            uint64_t thunk = 0;
            if (!read_rva(lookup + i * sizeof(thunk), thunk))
                return invalid;
            if (!thunk)
                return {};
            if (IMAGE_SNAP_BY_ORDINAL64(thunk))
                return "cannot safely delegate ViceHook import by ordinal " +
                       std::to_string(IMAGE_ORDINAL64(thunk));
            if (thunk > UINT32_MAX)
                return invalid;
            std::array<char, 256> name{};
            for (std::size_t j = 0; j < name.size(); ++j) {
                if (!read_rva(thunk + sizeof(WORD) + j, name[j]))
                    return invalid;
                if (!name[j])
                    break;
            }
            if (!name.front() || name.back())
                return invalid;
            if (!GetProcAddress(provider, name.data()))
                return std::string("upstream ViceHook.dll lacks required export '") + name.data() + "'";
        }
        return invalid;
    }

    std::vector<std::pair<std::string, DWORD>> imports() const
    {
        struct DelayImport {
            DWORD attributes;
            DWORD name;
            DWORD module_handle;
            DWORD iat;
            DWORD int_table;
            DWORD bound_iat;
            DWORD unload_iat;
            DWORD timestamp;
        };

        std::vector<std::pair<std::string, DWORD>> names;
        const auto collect = [&]<typename Descriptor>(DWORD index, auto name_rva, auto lookup) {
            const auto table = directory(index);
            constexpr uint64_t max_descriptors = 4096;
            for (uint64_t i = 0; table.VirtualAddress && i < max_descriptors &&
                                 (i + 1) * sizeof(Descriptor) <= table.Size; ++i) {
                Descriptor entry{};
                if (!read_rva(table.VirtualAddress + i * sizeof(entry), entry))
                    break;
                const auto rva = name_rva(entry);
                if (!rva)
                    break;
                std::string name;
                for (uint64_t j = 0; j < 260; ++j) {
                    char ch = 0;
                    if (!read_rva(rva + j, ch))
                        break;
                    if (ch == '\0') {
                        if (!name.empty())
                            names.emplace_back(std::move(name), lookup(entry));
                        break;
                    }
                    name.push_back(ch >= 'A' && ch <= 'Z' ? static_cast<char>(ch - 'A' + 'a') : ch);
                }
            }
        };
        collect.template operator()<IMAGE_IMPORT_DESCRIPTOR>(
            IMAGE_DIRECTORY_ENTRY_IMPORT, [](const auto& entry) { return entry.Name; },
            [](const auto& entry) {
                return entry.OriginalFirstThunk ? entry.OriginalFirstThunk : entry.FirstThunk;
            });
        collect.template operator()<DelayImport>(
            IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT,
            [](const auto& entry) { return (entry.attributes & 1u) ? entry.name : 0u; },
            [](const auto& entry) { return entry.int_table; });
        return names;
    }

private:
    IMAGE_DATA_DIRECTORY directory(DWORD index) const noexcept
    {
        return index < pe_.OptionalHeader.NumberOfRvaAndSizes
            ? pe_.OptionalHeader.DataDirectory[index] : IMAGE_DATA_DIRECTORY{};
    }

    template<typename T>
    bool read_rva(uint64_t rva, T& value) const
    {
        if (rva < pe_.OptionalHeader.SizeOfHeaders) {
            return sizeof(value) <= pe_.OptionalHeader.SizeOfHeaders - rva &&
                   file_.read(rva, value);
        }
        for (const auto& section : sections_) {
            if (rva < section.VirtualAddress)
                continue;
            const auto delta = rva - section.VirtualAddress;
            if (delta < section.SizeOfRawData && sizeof(value) <= section.SizeOfRawData - delta)
                return file_.read(section.PointerToRawData + delta, value);
        }
        return false;
    }

    BinaryFile& file_;
    IMAGE_NT_HEADERS64 pe_{};
    std::vector<IMAGE_SECTION_HEADER> sections_;
    bool valid_ = false;
};

PluginBinary inspect(BinaryFile& file)
{
    const PeFile pe(file);
    if (!pe.valid())
        return PluginBinary::invalid;
    const int has_vise = pe.find_export(entry_name, sizeof(entry_name));
    if (has_vise < 0)
        return PluginBinary::invalid;
    if (has_vise > 0)
        return PluginBinary::sdk;

    const int has_shvi = pe.find_export(shvi_entry_name, sizeof(shvi_entry_name));
    if (has_shvi < 0)
        return PluginBinary::invalid;
    return has_shvi > 0 ? PluginBinary::shvi : PluginBinary::plain;
}

#elif defined(__linux__)
PluginBinary inspect(BinaryFile& file)
{
    Elf64_Ehdr elf{};
    if (!file.read(0, elf) || std::memcmp(elf.e_ident, ELFMAG, SELFMAG) != 0 ||
        elf.e_ident[EI_CLASS] != ELFCLASS64 || elf.e_ident[EI_DATA] != ELFDATA2LSB ||
        elf.e_machine == EM_NONE ||
#if defined(__x86_64__)
        elf.e_machine != EM_X86_64 ||
#elif defined(__aarch64__)
        elf.e_machine != EM_AARCH64 ||
#endif
        elf.e_type != ET_DYN || elf.e_phentsize != sizeof(Elf64_Phdr) ||
        elf.e_phoff > file.size() || elf.e_phnum > (file.size() - elf.e_phoff) / sizeof(Elf64_Phdr)) {
        return PluginBinary::invalid;
    }

    // Use the loader's dynamic tables so stripped files without section headers work.
    std::vector<Elf64_Phdr> segments(elf.e_phnum);
    Elf64_Phdr dynamic{};
    bool has_dynamic = false;
    for (std::size_t i = 0; i < segments.size(); ++i) {
        if (!file.read(elf.e_phoff + i * sizeof(Elf64_Phdr), segments[i]))
            return PluginBinary::invalid;
        if (segments[i].p_type == PT_DYNAMIC) {
            dynamic = segments[i];
            has_dynamic = true;
        }
    }
    const auto to_offset = [&](uint64_t addr) -> std::optional<uint64_t> {
        for (const auto& segment : segments) {
            if (segment.p_type != PT_LOAD || addr < segment.p_vaddr || segment.p_offset > file.size())
                continue;
            const auto delta = addr - segment.p_vaddr;
            if (delta < segment.p_filesz && delta < file.size() - segment.p_offset)
                return segment.p_offset + delta;
        }
        return std::nullopt;
    };

    if (!has_dynamic || dynamic.p_offset > file.size() ||
        dynamic.p_filesz > file.size() - dynamic.p_offset) {
        return PluginBinary::invalid;
    }
    uint64_t symtab = 0, strtab = 0, strsize = 0, syment = 0, sysv_hash = 0, gnu_hash = 0;
    bool has_syment = false;
    for (uint64_t pos = 0; pos < dynamic.p_filesz / sizeof(Elf64_Dyn); ++pos) {
        Elf64_Dyn entry{};
        if (!file.read(dynamic.p_offset + pos * sizeof(entry), entry))
            return PluginBinary::invalid;
        if (entry.d_tag == DT_NULL)
            break;
        switch (entry.d_tag) {
        case DT_SYMTAB: symtab = entry.d_un.d_ptr; break;
        case DT_STRTAB: strtab = entry.d_un.d_ptr; break;
        case DT_STRSZ: strsize = entry.d_un.d_val; break;
        case DT_SYMENT: syment = entry.d_un.d_val; has_syment = true; break;
        case DT_HASH: sysv_hash = entry.d_un.d_ptr; break;
        case DT_GNU_HASH: gnu_hash = entry.d_un.d_ptr; break;
        default: break;
        }
    }
    const auto symbols = to_offset(symtab);
    const auto strings = to_offset(strtab);
    if (symtab == 0 || strtab == 0 || !symbols || !strings ||
        strsize > file.size() - *strings ||
        (has_syment && syment != sizeof(Elf64_Sym))) {
        return PluginBinary::invalid;
    }
    const uint64_t max_symbols = (file.size() - *symbols) / sizeof(Elf64_Sym);

    const auto matches_name = [&](uint32_t index, const char* target, std::size_t target_size) {
        Elf64_Sym symbol{};
        char name[32]{};
        if (target_size > sizeof(name) || uint64_t{index} >= max_symbols ||
            !file.read(*symbols + uint64_t{index} * sizeof(symbol), symbol) ||
            symbol.st_shndx == SHN_UNDEF || symbol.st_name >= strsize ||
            target_size > strsize - symbol.st_name) {
            return false;
        }
        const auto binding = ELF64_ST_BIND(symbol.st_info);
        const auto visibility = ELF64_ST_VISIBILITY(symbol.st_other);
        if ((binding != STB_GLOBAL && binding != STB_WEAK) ||
            (visibility != STV_DEFAULT && visibility != STV_PROTECTED)) {
            return false;
        }
        for (std::size_t i = 0; i < target_size; ++i) {
            if (!file.read(*strings + symbol.st_name + i, name[i]))
                return false;
        }
        return std::memcmp(name, target, target_size) == 0;
    };

    if (gnu_hash != 0) {
        const auto base = to_offset(gnu_hash);
        std::array<uint32_t, 4> header{};
        if (!base || !file.read(*base, header) || header[0] == 0 || header[2] == 0)
            return PluginBinary::invalid;
        const auto [bucket_count, first_symbol, bloom_count, bloom_shift] = header;
        static_cast<void>(bloom_shift);
        const uint64_t remaining_after_header = file.size() - *base - sizeof(header);
        const uint64_t bloom_bytes = uint64_t{bloom_count} * sizeof(Elf64_Addr);
        const uint64_t bucket_bytes = uint64_t{bucket_count} * sizeof(uint32_t);
        if (bloom_bytes > remaining_after_header ||
            bucket_bytes > remaining_after_header - bloom_bytes) {
            return PluginBinary::invalid;
        }
        const auto buckets = *base + sizeof(header) + bloom_bytes;
        const auto chains = buckets + bucket_bytes;
        const auto lookup_gnu = [&](const char* target, std::size_t target_size) -> int {
            uint32_t hash = 5381;
            for (std::size_t i = 0; i + 1 < target_size; ++i)
                hash = hash * 33u + static_cast<unsigned char>(target[i]);
            uint32_t index = 0;
            if (!file.read(buckets + uint64_t{hash % bucket_count} * sizeof(index), index))
                return -1;
            if (index == 0)
                return 0;
            if (index < first_symbol || uint64_t{index} >= max_symbols)
                return -1;
            for (; uint64_t{index} < max_symbols; ++index) {
                uint32_t value = 0;
                if (!file.read(chains + uint64_t{index - first_symbol} * sizeof(value), value))
                    return -1;
                if ((value | 1u) == (hash | 1u) && matches_name(index, target, target_size))
                    return 1;
                if ((value & 1u) != 0)
                    return 0;
                if (index == std::numeric_limits<uint32_t>::max())
                    break;
            }
            return -1;
        };
        const int has_vise = lookup_gnu(entry_name, sizeof(entry_name));
        if (has_vise < 0)
            return PluginBinary::invalid;
        if (has_vise > 0)
            return PluginBinary::sdk;
        const int has_shvi = lookup_gnu(shvi_entry_name, sizeof(shvi_entry_name));
        if (has_shvi < 0)
            return PluginBinary::invalid;
        if (has_shvi > 0)
            return PluginBinary::shvi;
        return PluginBinary::plain;
    }

    const auto base = to_offset(sysv_hash);
    std::array<uint32_t, 2> header{};
    if (sysv_hash == 0 || !base || !file.read(*base, header) ||
        header[0] == 0 || header[1] == 0 ||
        header[1] > max_symbols ||
        (uint64_t{header[0]} + uint64_t{header[1]}) * sizeof(uint32_t) >
            file.size() - *base - sizeof(header)) {
        return PluginBinary::invalid;
    }
    bool found_shvi = false;
    for (uint32_t i = 1; i < header[1]; ++i) {
        if (matches_name(i, entry_name, sizeof(entry_name)))
            return PluginBinary::sdk;
        if (!found_shvi && matches_name(i, shvi_entry_name, sizeof(shvi_entry_name)))
            found_shvi = true;
    }
    return found_shvi ? PluginBinary::shvi : PluginBinary::plain;
}
#else
PluginBinary inspect(BinaryFile&)
{
    return PluginBinary::invalid;
}
#endif

} // namespace

PluginBinary inspect_plugin_binary(const std::filesystem::path& path)
{
    BinaryFile file(path);
    return file.open() ? inspect(file) : PluginBinary::unreadable;
}

#ifdef _WIN32
ViceHookBinary inspect_vicehook_binary(const std::filesystem::path& path)
{
    BinaryFile file(path);
    if (!file.open())
        return ViceHookBinary::other;
    const PeFile pe(file);
    if (!pe.is_dll())
        return ViceHookBinary::other;
    constexpr char bind[] = "vise_compat_vicehook_init";
    const int has_bind = pe.find_export(bind, sizeof(bind));
    if (has_bind == 1)
        return ViceHookBinary::vise_bridge;
    if (has_bind == 0 &&
        pe.find_export("scriptRegister", sizeof("scriptRegister")) == 1 &&
        pe.find_export("nativeCall", sizeof("nativeCall")) == 1) {
        return ViceHookBinary::external;
    }
    return ViceHookBinary::other;
}

bool exports_start_early(const std::filesystem::path& plugin)
{
    BinaryFile file(plugin);
    if (!file.open())
        return false;
    const PeFile pe(file);
    constexpr char name[] = "vise_plugin_start_early";
    return pe.is_dll() && pe.find_export(name, sizeof(name)) == 1;
}

bool directly_imports_vicehook(const std::filesystem::path& plugin)
{
    BinaryFile file(plugin);
    if (!file.open())
        return false;
    const PeFile pe(file);
    if (!pe.is_dll())
        return false;
    for (const auto& entry : pe.imports()) {
        if (entry.first == "vicehook.dll")
            return true;
    }
    return false;
}

bool imports_vicehook(const std::filesystem::path& plugin,
                      const std::filesystem::path& source, std::string* upstream_error)
{
    const auto provider = upstream_error ? GetModuleHandleW(L"ViceHook.dll") : nullptr;
    bool found = false;
    // Match OfflineModule's local search: the load directory and the source
    // directory/its parent for a shadow copy. System and API-set DLLs are OS-owned.
    const std::array dirs{plugin.parent_path(), source.parent_path(),
                          source.parent_path().parent_path()};
    std::set<std::filesystem::path> visited{plugin};
    std::vector pending{plugin};
    while (!pending.empty()) {
        auto path = std::move(pending.back());
        pending.pop_back();
        BinaryFile file(path);
        if (!file.open())
            continue;
        const PeFile pe(file);
        if (!pe.valid())
            continue;
        for (const auto& [name, lookup] : pe.imports()) {
            if (name == "vicehook.dll") {
                found = true;
                if (!upstream_error)
                    return true;
                *upstream_error = pe.check_vicehook_imports(lookup, provider);
                if (!upstream_error->empty())
                    return true;
                continue;
            }
            if (name.find_first_not_of("abcdefghijklmnopqrstuvwxyz0123456789.+_- ") != std::string::npos ||
                !name.ends_with(".dll")) {
                continue;
            }
            for (const auto& dir : dirs) {
                auto dependency = dir / name;
                std::error_code ec;
                if (std::filesystem::is_regular_file(dependency, ec)) {
                    if (visited.insert(dependency).second)
                        pending.push_back(std::move(dependency));
                    break;
                }
            }
        }
    }
    return found;
}
#endif

} // namespace vise::offline::detail
