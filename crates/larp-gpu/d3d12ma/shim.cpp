// The layer's use of D3D12 Memory Allocator (D3D12MemAlloc.h, D3D12MemAlloc.cpp: AMD's, v3.3.0, as
// released; LICENSE.txt, NOTICES.txt), as C functions for `larp_gpu::texheap`.
//
// A texture is placed in a piece of a heap of one of three pools of the allocator's: by what the heap
// may hold (textures that are targets, and those that are not: as the lowest heap tier wants them),
// and the textures placed on 4 KiB apart from the others (below).
// The pools have a fixed heap size. That is what keeps the allocator's own budget rule out: in its
// default pools, and in a pool that sizes its heaps itself, an allocation made while the process is
// over the system's budget gets a heap of its own before the heaps there are looked at
// (`CalcAllocationParams`, `AllocateMemory`), so their free space is never taken again and every
// texture is a heap. A pool with a fixed heap size has no such path. Whether a pool may make a heap
// is the caller's word (`grow`).
//
// A small texture is placed on 4 KiB where the host allows it (`on_4k`): at the default alignment
// every texture takes a multiple of 64 KiB, and most streamed textures are smaller than that. The
// allocator asks for it only on its own `CreateResource` path, which would own the texture; here
// the caller's `AllocateMemory` is given the sizes the device answers. These textures have heaps of
// their own: tens of thousands of pieces of a few KiB, taken and given back among pieces of
// megabytes, leave free space in which no large texture fits, and a heap is then made for one with
// hundreds of megabytes free (a drive as a Series S: 12 heaps made so with 600 to 870 MB free).
//
// With `sized` (LARP_TEXHEAP_SIZED=1) the textures that are no targets are kept apart further by
// size, each class in heaps of its own size, and a piece is taken where it leaves the least free
// space (the allocator's least-memory strategy): pieces of 4 MB beside pieces of 256 KB leave holes
// only the small ones fill, and a heap stays held by one small texture still in use.
//
// The piece is the texture's private data, so it goes back to the allocator when the host destroys
// the texture, whoever held it last. It is held through a `Piece` of this file's, which counts what
// each heap of the pools holds: a heap goes back to the system only once it is empty, so the layer
// moves the textures out of the heaps that hold little (`larp_d3d12ma_sparse`,
// `larp_d3d12ma_relocate`, `crate::mips` `compact`), and those heaps empty.
//
// No exception leaves this file: its functions are called from Rust, and an exception unwound
// across that boundary ends the process. The counts of the heaps grow a map and a vector, which may
// throw `std::bad_alloc` when the process is short of memory, as it is when the card is past its
// budget; each exported function catches what is thrown, gives back what it took (the allocator's
// allocation of a piece not yet held), and answers `E_OUTOFMEMORY` (`E_FAIL` for anything else),
// or for those that answer nothing, the empty answer.
#include "D3D12MemAlloc.h"

#include <algorithm>
#include <atomic>
#include <mutex>
#include <new>
#include <unordered_map>
#include <vector>

// For the tests (`texheap`): the next this many growths of the heaps' counts throw as an
// allocation that fails would. Zero otherwise.
static std::atomic<int> fail_growths{0};

extern "C" void larp_d3d12ma_fail_growths(int count) { fail_growths = count; }

// Before each growth of the heaps' counts: throws where the tests asked it to.
static void growth() {
    int left = fail_growths.load();
    while (left > 0) {
        if (fail_growths.compare_exchange_weak(left, left - 1)) throw std::bad_alloc();
    }
}

// What `body` answers, or what it threw, as an HRESULT.
template <class Body>
static HRESULT guarded(Body&& body) noexcept {
    try {
        return body();
    } catch (const std::bad_alloc&) {
        return E_OUTOFMEMORY;
    } catch (...) {
        return E_FAIL;
    }
}

// {5C2E8E1B-93F4-4B0C-A6D1-3E7F0B2A9C44}
static const GUID PIECE = { 0x5c2e8e1b, 0x93f4, 0x4b0c, { 0xa6, 0xd1, 0x3e, 0x7f, 0x0b, 0x2a, 0x9c, 0x44 } };

struct Heaps {
    D3D12MA::Allocator* allocator;
    // [0] textures that are no targets (with `sized`: of 1 MB at most), [1] targets, [2] textures
    // placed on 4 KiB (no targets); with `sized` only: [3] no targets over 1 MB up to 4 MB, [4] no
    // targets over 4 MB.
    D3D12MA::Pool* pools[5];
    // The largest heap size (a texture over it has a heap of its own), and each pool's.
    UINT64 block;
    UINT64 sizes[5];
    bool sized;
    // The bytes of pieces taken in each heap of the pools, by heap.
    std::mutex lock;
    struct Held {
        std::atomic<UINT64> taken{0};
        int pool;
    };
    std::unordered_map<ID3D12Heap*, Held> taken;
};

// A texture's piece, as its private data: the allocator's allocation, and for a piece of a pool's
// heap its count in `Heaps::taken`, given back with the piece.
struct Piece final : IUnknown {
    std::atomic<ULONG> refs{1};
    Heaps* heaps;
    D3D12MA::Allocation* allocation;
    ID3D12Heap* heap;
    UINT64 size;
    // The pool it is of; -1: a heap of its own.
    int pool;
    // Rehash preserves pointers to map elements. A live piece keeps its
    // count positive, so this entry cannot be erased before its decrement.
    Heaps::Held* counter = nullptr;

    Piece(Heaps* h, D3D12MA::Allocation* a, int p) : heaps(h), allocation(a), heap(a->GetHeap()), size(a->GetSize()), pool(p) {
        if (pool >= 0) {
            std::lock_guard<std::mutex> g(heaps->lock);
            growth();
            Heaps::Held& held = heaps->taken[heap];
            counter = &held;
            held.taken.fetch_add(size);
            held.pool = pool;
        }
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** out) noexcept override {
        if (IsEqualIID(riid, IID_IUnknown)) {
            *out = static_cast<IUnknown*>(this);
            AddRef();
            return S_OK;
        }
        *out = nullptr;
        return E_NOINTERFACE;
    }
    ULONG STDMETHODCALLTYPE AddRef() noexcept override { return ++refs; }
    ULONG STDMETHODCALLTYPE Release() noexcept override {
        const ULONG left = --refs;
        if (left == 0) {
            if (counter && counter->taken.fetch_sub(size) == size) {
                // Only pruning needs the lock. A new piece may already
                // have reused this heap. Never touch counter again.
                guarded([&]() -> HRESULT {
#ifdef LARP_D3D12MA_TEST_PRUNE
                    LARP_D3D12MA_TEST_PRUNE();
#endif
                    std::lock_guard<std::mutex> g(heaps->lock);
                    auto it = heaps->taken.find(heap);
                    if (it != heaps->taken.end() && it->second.taken.load() == 0) heaps->taken.erase(it);
                    return S_OK;
                });
            }
            allocation->Release();
            delete this;
        }
        return left;
    }
};

// The piece holding `allocation`, of `pool`; none where it could not be made (its count in
// `Heaps::taken`, or the piece itself, wanted memory there was not), and the allocation is then
// given back, as nothing holds it. Throws nothing.
static Piece* piece_for(Heaps* heaps, D3D12MA::Allocation* allocation, int pool) noexcept {
    try {
        return new Piece(heaps, allocation, pool);
    } catch (...) {
        // A constructor that throws leaves no count behind: the map's growth is the last step.
        allocation->Release();
        return nullptr;
    }
}

// The piece `texture` holds, with a reference; none for a texture not placed here.
static Piece* piece_of(ID3D12Resource* texture) {
    IUnknown* held = nullptr;
    UINT size = sizeof(held);
    if (FAILED(texture->GetPrivateData(PIECE, &size, &held)) || size != sizeof(held) || !held) return nullptr;
    return static_cast<Piece*>(held);
}

static const UINT64 MEDIUM_MOST = 1ULL << 20;
static const UINT64 LARGE_MOST = 4ULL << 20;

// A pool's heap size; `block` for none.
static UINT64 pool_block(const Heaps* heaps, int pool) {
    return pool >= 0 && pool < 5 && heaps->sizes[pool] ? heaps->sizes[pool] : heaps->block;
}

static D3D12_HEAP_FLAGS holds(int target) {
    return target ? D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES : D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES;
}

// The allocator and its pools of heaps of `block` bytes.
static HRESULT create(ID3D12Device* device, IDXGIAdapter* adapter, UINT64 block, bool sized, Heaps** heaps) {
    D3D12MA::ALLOCATOR_DESC desc = {};
    desc.pDevice = device;
    desc.pAdapter = adapter;
    // A heap is not zeroed at its making: a piece holds what the texture before it held anyway.
    desc.Flags = D3D12MA::ALLOCATOR_FLAG_DEFAULT_POOLS_NOT_ZEROED;
    Heaps* made = new Heaps();
    made->allocator = nullptr;
    for (D3D12MA::Pool*& pool : made->pools) pool = nullptr;
    made->block = block;
    made->sized = sized;
    // With `sized`, the classes of small pieces in smaller heaps: a quarter of `block` for the 4 KiB
    // ones, half for those of 4 MB at most; `block` for the targets and the largest.
    const UINT64 quarter = block >= (16ULL << 20) ? block / 4 : block;
    const UINT64 half = block >= (16ULL << 20) ? block / 2 : block;
    const UINT64 sizes[5] = { sized ? half : block, block, sized ? quarter : block, half, block };
    const int count = sized ? 5 : 3;
    for (int i = 0; i < 5; ++i) made->sizes[i] = i < count ? sizes[i] : 0;
    HRESULT hr = D3D12MA::CreateAllocator(&desc, &made->allocator);
    for (int i = 0; SUCCEEDED(hr) && i < count; ++i) {
        D3D12MA::POOL_DESC pool = {};
        pool.HeapProperties.Type = D3D12_HEAP_TYPE_DEFAULT;
        pool.HeapFlags = holds(i == 1) | D3D12MA_RECOMMENDED_HEAP_FLAGS;
        pool.BlockSize = sizes[i];
        hr = made->allocator->CreatePool(&pool, &made->pools[i]);
    }
    if (FAILED(hr)) {
        for (D3D12MA::Pool* pool : made->pools)
            if (pool) pool->Release();
        if (made->allocator) made->allocator->Release();
        delete made;
        return hr;
    }
    *heaps = made;
    return S_OK;
}

extern "C" HRESULT larp_d3d12ma_create(ID3D12Device* device, IDXGIAdapter* adapter, UINT64 block, BOOL sized,
                                          Heaps** heaps) {
    *heaps = nullptr;
    return guarded([&] { return create(device, adapter, block, sized != 0, heaps); });
}

// The most a texture takes at the default alignment for the small alignment to be asked for it.
// The host allows 4 KiB for a texture whose most detailed level is 64 KiB at most, and such a
// texture with all its levels takes under 128 KiB; the device says whether one asked is allowed.
static const UINT64 SMALL_MOST = 128 << 10;

// What `desc` takes placed on 4 KiB, where that is allowed and is less than `whole` (what it takes
// at the default alignment): `desc` then names that alignment, as the placed texture's description
// must. Not for a target (the host allows those only the default) nor a texture of several samples.
// A host that cannot place on 4 KiB answers with the default alignment, with a size made larger so
// that it can align the texture itself (vkd3d-proton, where the driver wants more), or with no
// size: each leaves `desc` as it was.
static bool on_4k(ID3D12Device* device, D3D12_RESOURCE_DESC* desc, D3D12_RESOURCE_ALLOCATION_INFO* whole) {
    if (whole->SizeInBytes > SMALL_MOST || desc->Alignment != 0 || desc->SampleDesc.Count != 1 ||
        desc->Layout != D3D12_TEXTURE_LAYOUT_UNKNOWN || desc->Dimension == D3D12_RESOURCE_DIMENSION_BUFFER ||
        (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)))
        return false;
    desc->Alignment = D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT;
    const D3D12_RESOURCE_ALLOCATION_INFO on = device->GetResourceAllocationInfo(0, 1, desc);
    if (on.SizeInBytes != UINT64_MAX && on.Alignment == D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT &&
        on.SizeInBytes < whole->SizeInBytes) {
        *whole = on;
        return true;
    }
    desc->Alignment = 0;
    return false;
}

// A texture of `desc` in `state` placed at `piece`, which it holds from then on; the piece is given
// back where it cannot be made.
static HRESULT made_at(Heaps* heaps, ID3D12Device* device, Piece* piece, const D3D12_RESOURCE_DESC* desc,
                       D3D12_RESOURCE_STATES state, ID3D12Resource** texture) {
    (void)heaps;
    *texture = nullptr;
    HRESULT hr = device->CreatePlacedResource(piece->heap, piece->allocation->GetOffset(), desc, state, nullptr,
                                              IID_PPV_ARGS(texture));
    if (SUCCEEDED(hr)) hr = (*texture)->SetPrivateDataInterface(PIECE, piece);
    // The texture holds the piece now; where it does not, this gives the piece back.
    piece->Release();
    if (FAILED(hr) && *texture) {
        (*texture)->Release();
        *texture = nullptr;
    }
    return hr;
}

// Cache only the device's replies about one immutable description, never a
// resource or a heap offset. The host uses one allocator and device for the
// life of the process. Include both in the key and hold no COM references.
// Many mip upgrades on a streaming worker repeat a few shapes. The cache is
// direct mapped: collisions cost a query, never an incorrect placement.
static bool same_shape(const D3D12_RESOURCE_DESC& a, const D3D12_RESOURCE_DESC& b) {
    return a.Dimension == b.Dimension && a.Alignment == b.Alignment &&
           a.Width == b.Width && a.Height == b.Height && a.DepthOrArraySize == b.DepthOrArraySize &&
           a.MipLevels == b.MipLevels && a.Format == b.Format &&
           a.SampleDesc.Count == b.SampleDesc.Count && a.SampleDesc.Quality == b.SampleDesc.Quality &&
           a.Layout == b.Layout && a.Flags == b.Flags;
}
struct ShapeInfo {
    const Heaps* owner;
    ID3D12Device* device;
    D3D12_RESOURCE_DESC desc;
    D3D12_RESOURCE_ALLOCATION_INFO whole;
    D3D12_RESOURCE_ALLOCATION_INFO preferred;
    bool use_small;
};
static UINT bucket(const D3D12_RESOURCE_DESC& d) {
    UINT h = static_cast<UINT>(d.Width);
    h = h * 0x9e3779b1u + d.Height;
    h = h * 0x9e3779b1u + d.MipLevels + (static_cast<UINT>(d.DepthOrArraySize) << 16);
    h = h * 0x9e3779b1u + static_cast<UINT>(d.Format);
    return (h * 0x9e3779b1u) >> 24;
}

// A texture of `desc` in `state`, placed in a piece of `info`'s size and alignment (what the device
// answered for `desc`) of a heap, of the pool of the textures on 4 KiB with `on_small`; `how` as
// `larp_d3d12ma_texture`'s, without the 4.
static HRESULT place(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* desc,
                     const D3D12_RESOURCE_ALLOCATION_INFO* info, bool on_small, D3D12_RESOURCE_STATES state, BOOL grow,
                     ID3D12Resource** texture, UINT32* how) {
    *texture = nullptr;
    *how = 0;
    const int target = (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)) != 0;
    D3D12MA::Allocation* allocation = nullptr;
    HRESULT hr;
    int pool = -1;
    if (info->SizeInBytes > heaps->block) {
        D3D12MA::ALLOCATION_DESC own = {};
        own.HeapType = D3D12_HEAP_TYPE_DEFAULT;
        own.ExtraHeapFlags = holds(target);
        own.Flags = D3D12MA::ALLOCATION_FLAG_COMMITTED;
        hr = heaps->allocator->AllocateMemory(&own, info, &allocation);
        *how = 2;
    } else {
        pool = on_small ? 2 : target;
        if (heaps->sized && !on_small && !target)
            pool = info->SizeInBytes <= MEDIUM_MOST ? 0 : info->SizeInBytes <= LARGE_MOST ? 3 : 4;
        const D3D12MA::ALLOCATION_FLAGS strategy =
            heaps->sized ? D3D12MA::ALLOCATION_FLAG_STRATEGY_MIN_MEMORY : D3D12MA::ALLOCATION_FLAG_NONE;
        D3D12MA::ALLOCATION_DESC in = {};
        in.CustomPool = heaps->pools[pool];
        in.Flags = (D3D12MA::ALLOCATION_FLAGS)(strategy | (grow ? D3D12MA::ALLOCATION_FLAG_NONE
                                                                  : D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE));
        hr = heaps->allocator->AllocateMemory(&in, info, &allocation);
        if (FAILED(hr) && !grow) {
            in.Flags = strategy;
            hr = heaps->allocator->AllocateMemory(&in, info, &allocation);
            *how = 1;
        }
    }
    if (FAILED(hr)) return hr;
    Piece* piece = piece_for(heaps, allocation, pool);
    if (!piece) return E_OUTOFMEMORY;
    return made_at(heaps, device, piece, desc, state, texture);
}

// A texture of `asked` in `state`, placed in a piece of a heap; `bytes` is the piece's size. With
// `grow` its pool may make a heap for it; without, it is placed in the heaps there are, and only
// where none has room is a heap made all the same (`how` 1: the texture is needed). A texture
// larger than a heap gets a heap of its own (`how` 2). `how` has 4 added for a texture placed on
// 4 KiB, and `saved` is what that took less than the default alignment would have. A texture the
// device said it places on 4 KiB and then does not is placed at the default alignment.
static HRESULT texture_placed(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* asked,
                              D3D12_RESOURCE_STATES state, BOOL grow, ID3D12Resource** texture, UINT64* bytes,
                              UINT32* how, UINT64* saved) {
    D3D12_RESOURCE_DESC desc = *asked;
    static thread_local ShapeInfo cache[256] = {};
    ShapeInfo& entry = cache[bucket(desc)];
    const bool hit = entry.owner == heaps && entry.device == device && same_shape(desc, entry.desc);
    D3D12_RESOURCE_ALLOCATION_INFO whole, info;
    bool use_small;
    if (hit) {
        whole = entry.whole;
        info = entry.preferred;
        use_small = entry.use_small;
        if (use_small) desc.Alignment = D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT;
    } else {
        whole = device->GetResourceAllocationInfo(0, 1, &desc);
        if (whole.SizeInBytes == UINT64_MAX) return E_INVALIDARG;
        info = whole;
        use_small = on_4k(device, &desc, &info);
        entry = { heaps, device, *asked, whole, info, use_small };
    }
    if (use_small) {
        *bytes = info.SizeInBytes;
        if (SUCCEEDED(place(heaps, device, &desc, &info, true, state, grow, texture, how))) {
            *how += 4;
            *saved = whole.SizeInBytes - info.SizeInBytes;
            return S_OK;
        }
        desc.Alignment = 0;
    }
    *bytes = whole.SizeInBytes;
    return place(heaps, device, &desc, &whole, false, state, grow, texture, how);
}

extern "C" HRESULT larp_d3d12ma_texture(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* asked,
                                           D3D12_RESOURCE_STATES state, BOOL grow, ID3D12Resource** texture,
                                           UINT64* bytes, UINT32* how, UINT64* saved) {
    *texture = nullptr;
    *how = 0;
    *saved = 0;
    *bytes = 0;
    return guarded([&] { return texture_placed(heaps, device, asked, state, grow, texture, bytes, how, saved); });
}

// The bytes of the allocator's heaps of the card's own memory, and those of them in pieces taken (the
// allocator's own counts; no pass over its heaps).
extern "C" void larp_d3d12ma_bytes(Heaps* heaps, UINT64* all, UINT64* taken) {
    D3D12MA::Budget own = {};
    heaps->allocator->GetBudget(&own, nullptr);
    *all = own.Stats.BlockBytes;
    *taken = own.Stats.AllocationBytes;
}

// Where `texture`'s piece lies: its heap (as a number; 0 for a texture with a heap of its own or not
// placed here), the bytes taken in that heap, and the heap's size.
extern "C" void larp_d3d12ma_where(Heaps* heaps, ID3D12Resource* texture, UINT64* heap, UINT64* taken, UINT64* size) {
    *heap = 0;
    *taken = 0;
    *size = 0;
    Piece* piece = piece_of(texture);
    if (!piece) return;
    // A lock that cannot be taken answers as for a texture not placed here.
    guarded([&]() -> HRESULT {
        if (piece->pool >= 0) {
            std::lock_guard<std::mutex> g(heaps->lock);
            auto it = heaps->taken.find(piece->heap);
            *heap = reinterpret_cast<UINT64>(piece->heap);
            *taken = it == heaps->taken.end() ? 0 : it->second.taken.load();
            *size = pool_block(heaps, piece->pool);
        }
        return S_OK;
    });
    piece->Release();
}

// Sparse streamed-texture heaps that can fit in fuller heaps of their own pool, least occupied first.
// In packed mode the densest sparse block in a pool can receive smaller neighbours.
// Count destination space only once per pool. Target heaps never enter the candidate list.
extern "C" void larp_d3d12ma_sparse(Heaps* heaps, UINT64 most, UINT64* sparse, UINT64 cap, UINT64* count, UINT64* free, int packed) {
    *count = 0;
    *free = 0;
    guarded([&]() -> HRESULT {
        struct Candidate {
            UINT64 taken;
            UINT64 heap;
            int pool;
        };
        std::vector<Candidate> found;
        UINT64 elsewhere[5] = {};
        UINT64 fullestSparse[5] = {};
        {
            std::lock_guard<std::mutex> g(heaps->lock);
            for (auto it = heaps->taken.begin(); it != heaps->taken.end();) {
                const auto& [heap, held] = *it;
                const UINT64 taken = held.taken.load();
                // Retry a missed prune before reporting any sparse heaps.
                if (!taken) {
                    it = heaps->taken.erase(it);
                    continue;
                }
                ++it;
                // A target's heap is in the map too; its pieces are never moved.
                if (held.pool == 1) continue;
                const UINT64 size = pool_block(heaps, held.pool);
                if (taken * 1000 <= size * most) {
                    growth();
                    found.push_back({taken, reinterpret_cast<UINT64>(heap), held.pool});
                    if (packed) fullestSparse[held.pool] = (std::max)(fullestSparse[held.pool], taken);
                } else {
                    elsewhere[held.pool] += size - (std::min)(taken, size);
                }
            }
        }
        const auto destinationRoom = [&](const Candidate& candidate) {
            const UINT64 anchor = fullestSparse[candidate.pool];
            const UINT64 sparseRoom = candidate.taken < anchor ? pool_block(heaps, candidate.pool) - anchor : 0;
            return elsewhere[candidate.pool] + sparseRoom;
        };
        found.erase(std::remove_if(found.begin(), found.end(), [&](const Candidate& candidate) {
            return destinationRoom(candidate) < candidate.taken;
        }), found.end());
        std::sort(found.begin(), found.end(), [](const Candidate& left, const Candidate& right) {
            return left.taken != right.taken ? left.taken < right.taken : left.heap < right.heap;
        });
        // Publish only after the list is complete so a failed allocation leaves an empty answer.
        bool counted[5] = {};
        for (const auto& candidate : found) {
            if (*count == cap) break;
            sparse[(*count)++] = candidate.heap;
            if (!counted[candidate.pool]) {
                *free += destinationRoom(candidate);
                counted[candidate.pool] = true;
            }
        }
        return S_OK;
    });
}

// A texture like `old` (its description and pool) in `state`, placed in the free space of a heap
// there is that holds more than `old`'s heap holds: no heap is made for it. `old` is left as it is;
// the caller copies it into the new texture and lets it go. Fails (E_FAIL) where there is no such
// place, or `old` was not placed in a pool's heap.
static HRESULT relocate(Heaps* heaps, ID3D12Device* device, ID3D12Resource* old, D3D12_RESOURCE_STATES state,
                       ID3D12Resource** texture, UINT64* bytes, bool packed) {
    Piece* from = piece_of(old);
    if (!from) return E_FAIL;
    const int pool = from->pool;
    ID3D12Heap* const old_heap = from->heap;
    from->Release();
    if (pool < 0 || pool == 1) return E_FAIL;
#if defined(_MSC_VER) || !defined(_WIN32)
    const D3D12_RESOURCE_DESC desc = old->GetDesc();
#else
    D3D12_RESOURCE_DESC desc;
    old->GetDesc(&desc);
#endif
    const D3D12_RESOURCE_ALLOCATION_INFO info = device->GetResourceAllocationInfo(0, 1, &desc);
    if (info.SizeInBytes == UINT64_MAX || info.SizeInBytes == 0) return E_FAIL;
    D3D12MA::ALLOCATION_DESC in = {};
    in.CustomPool = heaps->pools[pool];
    in.Flags = (D3D12MA::ALLOCATION_FLAGS)(D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE |
                                           (heaps->sized ? D3D12MA::ALLOCATION_FLAG_STRATEGY_MIN_MEMORY
                                                         : D3D12MA::ALLOCATION_FLAG_NONE));
    D3D12MA::Allocation* allocation = nullptr;
    const HRESULT hr = packed
        ? in.CustomPool->AllocateInDenserBlock(info.SizeInBytes, info.Alignment, old_heap, &allocation)
        : heaps->allocator->AllocateMemory(&in, &info, &allocation);
    if (FAILED(hr)) return hr;
    // Only into a heap that holds more than the one it leaves, or the move frees nothing.
    bool denser = false;
    try {
        if (allocation->GetHeap() != old_heap) {
            std::lock_guard<std::mutex> g(heaps->lock);
            auto at = heaps->taken.find(allocation->GetHeap());
            auto was = heaps->taken.find(old_heap);
            const UINT64 there = at == heaps->taken.end() ? 0 : at->second.taken.load();
            const UINT64 here = was == heaps->taken.end() ? 0 : was->second.taken.load();
            denser = here != 0 && there > here;
        }
    } catch (...) {
        // Nothing holds the allocation yet.
        allocation->Release();
        throw;
    }
    if (!denser) {
        allocation->Release();
        return E_FAIL;
    }
    *bytes = allocation->GetSize();
    Piece* piece = piece_for(heaps, allocation, pool);
    if (!piece) {
        *bytes = 0;
        return E_OUTOFMEMORY;
    }
    return made_at(heaps, device, piece, &desc, state, texture);
}

extern "C" HRESULT larp_d3d12ma_relocate(Heaps* heaps, ID3D12Device* device, ID3D12Resource* old,
                                         D3D12_RESOURCE_STATES state, ID3D12Resource** texture, UINT64* bytes, int packed) {
    *texture = nullptr;
    *bytes = 0;
    HRESULT hr = guarded([&] { return relocate(heaps, device, old, state, texture, bytes, packed != 0); });
    if (FAILED(hr)) *bytes = 0;
    return hr;
}

// Return idle streamed blocks. The target pool is outside this policy.
extern "C" UINT64 larp_d3d12ma_release_empty(Heaps* heaps) {
    UINT64 bytes = 0;
    guarded([&]() -> HRESULT {
        for (int index : {0, 2, 3, 4}) {
            if (auto* pool = heaps->pools[index]) bytes += pool->ReleaseEmptyBlock();
        }
        return S_OK;
    });
    return bytes;
}

// Only streamed-texture heaps participate in compaction. Exclude the target pool and
// resources in dedicated allocations when deciding whether any slack can be reclaimed.
extern "C" void larp_d3d12ma_compactable_bytes(Heaps* heaps, UINT64* bytes, UINT64* taken) {
    *bytes = 0;
    *taken = 0;
    for (int index : {0, 2, 3, 4}) {
        D3D12MA::Pool* pool = heaps->pools[index];
        if (!pool) continue;
        D3D12MA::Statistics stats = {};
        pool->GetStatistics(&stats);
        *bytes += stats.BlockBytes;
        *taken += stats.AllocationBytes;
    }
}

// The pools' heaps: their count and bytes (a pass over them, for a line said now and then). What
// `larp_d3d12ma_bytes` counts beyond these bytes is in heaps of one texture.
extern "C" void larp_d3d12ma_blocks(Heaps* heaps, UINT64* count, UINT64* bytes) {
    *count = 0;
    *bytes = 0;
    for (D3D12MA::Pool* pool : heaps->pools) {
        if (!pool) continue;
        D3D12MA::Statistics s = {};
        pool->GetStatistics(&s);
        *count += s.BlockCount;
        *bytes += s.BlockBytes;
    }
}
