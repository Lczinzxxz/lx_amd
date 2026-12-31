#include "png_export.hpp"

#include <algorithm>
#include <array>
#include <cstring>
#include <string>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <d3d11.h>
#include <wincodec.h>
#include <windows.graphics.capture.interop.h>
#include <windows.graphics.directx.direct3d11.interop.h>
#include <wrl/client.h>

#include <vector>
#else
#ifdef _WIN32
#  include <windows.h>
#else
#  include <cerrno>
#  include <fcntl.h>
#  include <sys/stat.h>
#  include <unistd.h>
#endif

extern "C" {
bool pengvin_vise_encode_png_rgba(const std::uint8_t* rgba,
                                  std::uint32_t src_w,
                                  std::uint32_t src_h,
                                  std::uint32_t crop_x,
                                  std::uint32_t crop_y,
                                  std::uint32_t crop_w,
                                  std::uint32_t crop_h,
                                  std::uint32_t dst_w,
                                  std::uint32_t dst_h,
                                  std::uint8_t** out_png,
                                  std::size_t* out_len) noexcept;
void pengvin_vise_free_image(std::uint8_t* ptr) noexcept;
}
#endif

namespace vise::luau::png {
namespace {

// Only portable path components. In particular, no drive, UNC, ADS, dot
// segments, DOS aliases, embedded NULs or trailing Windows separators.
bool valid_name(std::string_view path)
{
    if (path.size() > 180u || !path.ends_with(".png")) return false;
    path.remove_suffix(4u);
    for (unsigned depth = 0; depth < 8u; ++depth) {
        const auto slash = path.find('/');
        const auto part = path.substr(0, slash);
        if (part.empty() || part.size() > 64u) return false;
        std::string upper;
        for (char c : part) {
            if (c >= 'a' && c <= 'z') c = static_cast<char>(c - 'a' + 'A');
            if (!(c >= 'A' && c <= 'Z') && !(c >= '0' && c <= '9') && c != '-' && c != '_') return false;
            upper.push_back(c);
        }
        if (upper == "CON" || upper == "AUX" || upper == "NUL" || upper == "PRN" ||
            (upper.size() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT")) &&
             upper[3] >= '0' && upper[3] <= '9')) return false;
        if (slash == path.npos) return true;
        path.remove_prefix(slash + 1u);
    }
    return false;
}

Result dimensions(Options& o, unsigned width, unsigned height)
{
    if (!o.w && !o.h) {
        o.w = width;
        o.h = height;
    }
    if (!o.w || !o.h || o.w > width || o.h > height || o.x > width - o.w || o.y > height - o.h)
        return {"crop outside image"};
    const unsigned w = std::min(o.w, o.max_width ? o.max_width : o.w);
    const unsigned h = std::min(o.h, o.max_height ? o.max_height : o.h);
    if (w * o.h <= h * o.w) return {nullptr, w, std::max(1u, o.h * w / o.w)};
    return {nullptr, std::max(1u, o.w * h / o.h), h};
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
using Microsoft::WRL::ComPtr;
namespace graphics = ABI::Windows::Graphics;
namespace capture = graphics::Capture;
namespace dx = graphics::DirectX;

// Keep the plugin loadable without graphics libraries in an offline host.
template<class Fn>
Fn symbol(HMODULE module, const char* name)
{
    return module ? reinterpret_cast<Fn>(reinterpret_cast<void*>(GetProcAddress(module, name))) : nullptr;
}

struct Apartment {
    HMODULE base = LoadLibraryExW(L"combase.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    decltype(&RoInitialize) init = symbol<decltype(&RoInitialize)>(base, "RoInitialize");
    decltype(&RoUninitialize) uninit = symbol<decltype(&RoUninitialize)>(base, "RoUninitialize");
    HRESULT hr = init && uninit ? init(RO_INIT_MULTITHREADED) : E_FAIL;
    ~Apartment() {
        if (SUCCEEDED(hr)) uninit();
        if (base) FreeLibrary(base);
    }

    template<class T, size_t N>
    bool factory(const wchar_t (&name)[N], ComPtr<T>& out) const
    {
        const auto make_string = symbol<decltype(&WindowsCreateStringReference)>(base, "WindowsCreateStringReference");
        const auto activate = symbol<decltype(&RoGetActivationFactory)>(base, "RoGetActivationFactory");
        HSTRING_HEADER header{};
        HSTRING str{};
        return make_string && activate && SUCCEEDED(make_string(name, N - 1, &header, &str)) &&
               SUCCEEDED(activate(str, IID_PPV_ARGS(&out)));
    }
};

struct Module {
    HMODULE value;
    explicit Module(const wchar_t* name) : value(LoadLibraryExW(name, nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {}
    ~Module() { if (value) FreeLibrary(value); }
};

struct CloseOnExit {
    ComPtr<ABI::Windows::Foundation::IClosable> object;
    explicit CloseOnExit(IUnknown* p) { p->QueryInterface(IID_PPV_ARGS(&object)); }
    ~CloseOnExit() { if (object) object->Close(); }
};

// Windows Graphics Capture isolates this HWND even if another application
// overlaps it. Never fall back to reading the desktop or another process.
Result window_pixels(const Apartment& apartment, Options& o, std::vector<BYTE>& pixels)
{
    const Result unavailable{"game window capture unavailable"};
    Module user(L"user32.dll"), d3d(L"d3d11.dll");
    const auto foreground = symbol<decltype(&GetForegroundWindow)>(user.value, "GetForegroundWindow");
    const auto owner = symbol<decltype(&GetWindowThreadProcessId)>(user.value, "GetWindowThreadProcessId");
    const auto create = symbol<decltype(&D3D11CreateDevice)>(d3d.value, "D3D11CreateDevice");
    const auto wrap = symbol<decltype(&CreateDirect3D11DeviceFromDXGIDevice)>(
        d3d.value, "CreateDirect3D11DeviceFromDXGIDevice");
    const HWND hwnd = foreground ? foreground() : nullptr;
    DWORD pid{};
    if (!hwnd || !owner || !owner(hwnd, &pid) || pid != GetCurrentProcessId()) return {"game window is not foreground"};

    ComPtr<IGraphicsCaptureItemInterop> interop;
    ComPtr<capture::IGraphicsCaptureItem> item;
    graphics::SizeInt32 size{};
    if (!create || !wrap || !apartment.factory(RuntimeClass_Windows_Graphics_Capture_GraphicsCaptureItem, interop) ||
        FAILED(interop->CreateForWindow(hwnd, IID_PPV_ARGS(&item))) || FAILED(item->get_Size(&size)) ||
        size.Width <= 0 || size.Height <= 0 || size.Width > 8192 || size.Height > 8192 ||
        size.Width * size.Height > 33554432) return unavailable;
    const auto result = dimensions(o, static_cast<unsigned>(size.Width), static_cast<unsigned>(size.Height));
    if (result.error) return result;

    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    ComPtr<IDXGIDevice> dxgi;
    ComPtr<IInspectable> inspectable;
    ComPtr<dx::Direct3D11::IDirect3DDevice> wrapped;
    ComPtr<capture::IDirect3D11CaptureFramePoolStatics2> factory;
    ComPtr<capture::IDirect3D11CaptureFramePool> pool;
    if (FAILED(create(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                      nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, &context)) ||
        FAILED(device.As(&dxgi)) || FAILED(wrap(dxgi.Get(), &inspectable)) || FAILED(inspectable.As(&wrapped)) ||
        !apartment.factory(RuntimeClass_Windows_Graphics_Capture_Direct3D11CaptureFramePool, factory) ||
        FAILED(factory->CreateFreeThreaded(wrapped.Get(), dx::DirectXPixelFormat_B8G8R8A8UIntNormalized,
                                           1, size, &pool))) return unavailable;
    CloseOnExit close_pool(pool.Get());
    ComPtr<capture::IGraphicsCaptureSession> session;
    if (FAILED(pool->CreateCaptureSession(item.Get(), &session))) return unavailable;
    CloseOnExit close_session(session.Get());
    ComPtr<capture::IGraphicsCaptureSession2> cursor;
    if (SUCCEEDED(session.As(&cursor))) cursor->put_IsCursorCaptureEnabled(false);
    if (FAILED(session->StartCapture())) return unavailable;
    ComPtr<capture::IDirect3D11CaptureFrame> frame;
    const auto start = GetTickCount64();
    while (!frame) {
        if (FAILED(pool->TryGetNextFrame(&frame))) return unavailable;
        if (GetTickCount64() - start >= 250u) return {"capture timed out"};
        if (!frame) Sleep(2);
    }
    CloseOnExit close_frame(frame.Get());
    graphics::SizeInt32 actual{};
    ComPtr<dx::Direct3D11::IDirect3DSurface> surface;
    ComPtr<Windows::Graphics::DirectX::Direct3D11::IDirect3DDxgiInterfaceAccess> access;
    ComPtr<ID3D11Texture2D> texture;
    if (foreground() != hwnd || !owner(hwnd, &pid) || pid != GetCurrentProcessId() ||
        FAILED(frame->get_ContentSize(&actual)) || actual.Width != size.Width || actual.Height != size.Height ||
        FAILED(frame->get_Surface(&surface)) || FAILED(surface.As(&access)) ||
        FAILED(access->GetInterface(IID_PPV_ARGS(&texture)))) return unavailable;

    D3D11_TEXTURE2D_DESC desc{};
    texture->GetDesc(&desc);
    if (desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || desc.Width < o.x + o.w || desc.Height < o.y + o.h)
        return unavailable;
    desc.Width = o.w;
    desc.Height = o.h;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = desc.MiscFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    ComPtr<ID3D11Texture2D> copy;
    if (FAILED(device->CreateTexture2D(&desc, nullptr, &copy))) return unavailable;
    D3D11_BOX box{o.x, o.y, 0, o.x + o.w, o.y + o.h, 1};
    context->CopySubresourceRegion(copy.Get(), 0, 0, 0, 0, texture.Get(), 0, &box);
    pixels.resize(o.w * o.h * 4u);
    D3D11_MAPPED_SUBRESOURCE mapped{};
    if (FAILED(context->Map(copy.Get(), 0, D3D11_MAP_READ, 0, &mapped))) return unavailable;
    for (unsigned y = 0; y < o.h; ++y)
        std::memcpy(pixels.data() + y * o.w * 4u, static_cast<BYTE*>(mapped.pData) + y * mapped.RowPitch, o.w * 4u);
    context->Unmap(copy.Get(), 0);
    return result;
}

struct Handle {
    HANDLE value = INVALID_HANDLE_VALUE;
    ~Handle() { if (value != INVALID_HANDLE_VALUE) CloseHandle(value); }
};

bool write_new(const std::filesystem::path& scripts, std::string_view name, IStream* stream)
{
    // Pin each directory without delete/write sharing through CREATE_NEW.
    // No existing leaf (including a hard link) can be opened for writing.
    std::array<Handle, 9> dirs{};
    auto dir = scripts.lexically_normal();
    if (!dir.has_filename()) dir = dir.parent_path();
    const auto relative = std::filesystem::path("vise_exports") / std::filesystem::path(name);
    size_t index = 0;
    auto pin = [&]() {
        auto& handle = dirs.at(index++).value;
        handle = CreateFileW(dir.c_str(), FILE_READ_ATTRIBUTES, FILE_SHARE_READ, nullptr, OPEN_EXISTING,
                             FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, nullptr);
        BY_HANDLE_FILE_INFORMATION info{};
        return handle != INVALID_HANDLE_VALUE && GetFileInformationByHandle(handle, &info) &&
               (info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)) ==
                   FILE_ATTRIBUTE_DIRECTORY;
    };
    if (!dir.is_absolute() || !pin()) return false;
    for (const auto& component : relative.parent_path()) {
        dir /= component;
        if (!CreateDirectoryW(dir.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS) return false;
        if (!pin()) return false;
    }
    const auto path = dir / relative.filename();
    STATSTG stat{};
    if (FAILED(stream->Stat(&stat, STATFLAG_NONAME)) || !stat.cbSize.QuadPart ||
        stat.cbSize.QuadPart > 160u * 1024u * 1024u ||
        FAILED(stream->Seek({}, STREAM_SEEK_SET, nullptr))) return false;
    Handle file{CreateFileW(path.c_str(), GENERIC_WRITE | DELETE, 0, nullptr, CREATE_NEW,
                            FILE_FLAG_OPEN_REPARSE_POINT, nullptr)};
    if (file.value == INVALID_HANDLE_VALUE) return false;
    std::array<BYTE, 16384> block;
    for (DWORD left = stat.cbSize.LowPart; left;) {
        const DWORD n = std::min<DWORD>(left, static_cast<DWORD>(block.size()));
        ULONG got{};
        DWORD done{};
        if (FAILED(stream->Read(block.data(), n, &got)) || got != n ||
            !WriteFile(file.value, block.data(), n, &done, nullptr) || done != n) {
            FILE_DISPOSITION_INFO remove{TRUE};
            SetFileInformationByHandle(file.value, FileDispositionInfo, &remove, sizeof(remove));
            return false;
        }
        left -= n;
    }
    return true;
}

Result encode(const std::filesystem::path& scripts, std::string_view name, const Options& o,
              std::vector<BYTE>& bgra, Result result)
{
    Module ole(L"ole32.dll");
    const auto create = symbol<decltype(&CoCreateInstance)>(ole.value, "CoCreateInstance");
    const auto memory = symbol<decltype(&CreateStreamOnHGlobal)>(ole.value, "CreateStreamOnHGlobal");
    ComPtr<IWICImagingFactory> factory;
    ComPtr<IWICBitmap> bitmap;
    ComPtr<IStream> stream;
    ComPtr<IWICBitmapEncoder> encoder;
    ComPtr<IWICBitmapFrameEncode> frame;
    if (!create || !memory || FAILED(create(CLSID_WICImagingFactory, nullptr, CLSCTX_INPROC_SERVER,
                                             IID_PPV_ARGS(&factory))) ||
        FAILED(factory->CreateBitmapFromMemory(o.w, o.h, GUID_WICPixelFormat32bppBGRA, o.w * 4u,
                                                o.w * o.h * 4u, bgra.data(), &bitmap)) ||
        FAILED(memory(nullptr, TRUE, &stream)) ||
        FAILED(factory->CreateEncoder(GUID_ContainerFormatPng, nullptr, &encoder)) ||
        FAILED(encoder->Initialize(stream.Get(), WICBitmapEncoderNoCache)) ||
        FAILED(encoder->CreateNewFrame(&frame, nullptr)) || FAILED(frame->Initialize(nullptr)))
        return {"WIC PNG encoder unavailable"};
    IWICBitmapSource* source = bitmap.Get();
    ComPtr<IWICBitmapScaler> scaler;
    if (result.width != o.w || result.height != o.h) {
        if (FAILED(factory->CreateBitmapScaler(&scaler)) ||
            FAILED(scaler->Initialize(source, result.width, result.height, WICBitmapInterpolationModeFant)))
            return {"PNG resize failed"};
        source = scaler.Get();
    }
    auto format = GUID_WICPixelFormat32bppBGRA;
    if (FAILED(frame->SetSize(result.width, result.height)) || FAILED(frame->SetPixelFormat(&format)) ||
        format != GUID_WICPixelFormat32bppBGRA || FAILED(frame->WriteSource(source, nullptr)) ||
        FAILED(frame->Commit()) || FAILED(encoder->Commit())) return {"PNG encoding failed"};
    if (!write_new(scripts, name, stream.Get())) return {"output exists or export path unavailable"};
    return result;
}
#endif
} // namespace

Result save(const std::filesystem::path& scripts, std::string_view name, Options o,
            const std::uint8_t* rgba, unsigned width, unsigned height, bool live) noexcept
{
    try {
        if (!valid_name(name)) return {"invalid relative PNG path"};
        if (!rgba && !live) return {"game window capture unavailable"};
        Result result{};
        if (rgba) {
            if (!width || !height || width > 4096u || height > 4096u) return {"invalid image size"};
            result = dimensions(o, width, height);
            if (result.error) return result;
        }
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        Apartment apartment;
        if (FAILED(apartment.hr) && apartment.hr != RPC_E_CHANGED_MODE) return {"COM unavailable"};
        std::vector<BYTE> pixels;
        if (rgba) {
            pixels.resize(o.w * o.h * 4u);
            for (unsigned y = 0; y < o.h; ++y) {
                const auto* src = rgba + ((o.y + y) * width + o.x) * 4u;
                auto* dst = pixels.data() + y * o.w * 4u;
                for (unsigned x = 0; x < o.w; ++x, src += 4, dst += 4) {
                    dst[0] = src[2];
                    dst[1] = src[1];
                    dst[2] = src[0];
                    dst[3] = src[3];
                }
            }
        } else {
            result = window_pixels(apartment, o, pixels);
            if (result.error) return result;
        }
        return encode(scripts, name, o, pixels, result);
#else
        if (!rgba)
            return {"game window capture unavailable"};
        std::uint8_t* png_bytes = nullptr;
        std::size_t png_len = 0u;
        if (!pengvin_vise_encode_png_rgba(rgba, width, height, o.x, o.y, o.w, o.h,
                                          result.width, result.height, &png_bytes, &png_len) ||
            !png_bytes || png_len == 0u) {
            if (png_bytes)
                pengvin_vise_free_image(png_bytes);
            return {"PNG encoding failed"};
        }
        struct FreePng {
            std::uint8_t* p;
            ~FreePng() { if (p) pengvin_vise_free_image(p); }
        } free_guard{png_bytes};

#ifdef _WIN32
        auto root = scripts.lexically_normal();
        if (!root.has_filename())
            root = root.parent_path();
        if (!root.is_absolute())
            return {"output exists or export path unavailable"};
        std::error_code ec;
        const auto relative = std::filesystem::path("vise_exports") / std::filesystem::path(name);
        const auto dest = root / relative;
        std::filesystem::create_directories(dest.parent_path(), ec);
        if (ec)
            return {"output exists or export path unavailable"};
        HANDLE h = ::CreateFileW(dest.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
        if (h == INVALID_HANDLE_VALUE)
            return {"output exists or export path unavailable"};
        std::size_t written = 0u;
        while (written < png_len) {
            const DWORD chunk = static_cast<DWORD>(std::min<std::size_t>(png_len - written, 0x40000000u));
            DWORD got = 0u;
            if (!::WriteFile(h, png_bytes + written, chunk, &got, nullptr) || got == 0u) {
                ::CloseHandle(h);
                ::DeleteFileW(dest.c_str());
                return {"PNG write failed"};
            }
            written += got;
        }
        ::CloseHandle(h);
        return result;
#else
        struct FdGuard {
            int fd = -1;
            ~FdGuard() { if (fd >= 0) ::close(fd); }
        };
        auto root = scripts.lexically_normal();
        if (!root.has_filename())
            root = root.parent_path();
        if (!root.is_absolute())
            return {"output exists or export path unavailable"};
        FdGuard cur{::open(root.c_str(), O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)};
        if (cur.fd < 0)
            return {"output exists or export path unavailable"};
        const auto relative = std::filesystem::path("vise_exports") / std::filesystem::path(name);
        for (const auto& part : relative.parent_path()) {
            const std::string comp = part.string();
            if (::mkdirat(cur.fd, comp.c_str(), 0755) != 0 && errno != EEXIST)
                return {"output exists or export path unavailable"};
            const int next = ::openat(cur.fd, comp.c_str(), O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
            if (next < 0)
                return {"output exists or export path unavailable"};
            ::close(cur.fd);
            cur.fd = next;
        }
        const std::string leaf = relative.filename().string();
        FdGuard file{::openat(cur.fd, leaf.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0644)};
        if (file.fd < 0)
            return {"output exists or export path unavailable"};
        std::size_t written = 0u;
        while (written < png_len) {
            const ssize_t n = ::write(file.fd, png_bytes + written, png_len - written);
            if (n <= 0) {
                if (n < 0 && errno == EINTR)
                    continue;
                ::unlinkat(cur.fd, leaf.c_str(), 0);
                return {"PNG write failed"};
            }
            written += static_cast<std::size_t>(n);
        }
        return result;
#endif
#endif
    } catch (...) {
        return {"PNG export failed"};
    }
}
} // namespace vise::luau::png
