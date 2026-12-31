#pragma once
// Character looks: dress a ped in one of its own model's whole looks (outfit:<model>#look=N): Mandy's bikini and
// the rest. Port of Kerosene 0.10.0's src/looks.cpp (MIT, CREDITS-AND-LICENSES.md; pull request #26 by dschmidt10,
// call order from the Protagonist Swap Mod), checked there against game 1.0.2.1:
//   0x000BF810  ModelInfo(u64 key, u32* number, u8): the model's record
//   0x05B56080  DefaultLook(u8 key[12] out, u32 number, u32 index): look N as a MetaPed key (past the last: id 0)
//   0x007A0E80  RequestMetaPedAsset: asks for the look's files
//   0x019E4DD0  IsMetaPedAssetResident
//   0x02778940  OutfitRecord(key): +0x3D8 the stamp DirectEquipItem checks
//   0x019E4E60  DirectEquipItem(CPed*, key, mode 2 = whole look, stamp, Delegate*, Delegate*)
// Every routine's first bytes are checked and every call is guarded; a fault switches it off for the session.
#include "metaped.hpp"

#include <map>

namespace looks {
namespace detail {
using namespace metaped::detail;

constexpr uint64_t kModelRva = 0x000BF810, kLookRva = 0x05B56080, kRecordRva = 0x02778940, kDressRva = 0x019E4E60,
                   kResidentRva = 0x019E4DD0, kRequestRva = 0x007A0E80;
constexpr uint32_t kModelInfoOff = 0x20, kFiledOff = 0x21C, kStampOff = 0x3D8, kNoModel = 0x3FFFFF;
inline const uint8_t kModelSig[] = {0x56, 0x57, 0x55, 0x53, 0x48, 0x85, 0xC9, 0x74, 0x4B, 0x44, 0x8B, 0x15};
inline const uint8_t kLookSig[] = {0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0xC7, 0x41, 0x08, 0x00, 0x00, 0x03, 0xFF};
inline const uint8_t kRecordSig[] = {0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x74, 0x24, 0x28, 0x48, 0x89, 0xCA};
inline const uint8_t kDressSig[] = {0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x90, 0x00, 0x00, 0x00, 0x48, 0x8B, 0xB4, 0x24, 0xD8, 0x00, 0x00, 0x00};
inline const uint8_t kResidentSig[] = {0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0x48, 0x8D, 0x7C, 0x24, 0x20,
                                       0x48, 0x89, 0xF9, 0x48, 0x89, 0xF2, 0xE8};
inline const uint8_t kRequestSig[] = {0x56, 0x57, 0x48, 0x83, 0xEC, 0x78, 0x4C, 0x89, 0xC8, 0x4C, 0x8B, 0x8C, 0x24, 0xB8, 0x00,
                                      0x00, 0x00, 0x48, 0x89, 0xCF, 0x48, 0x8B, 0x8C, 0x24, 0xB0, 0x00, 0x00, 0x00};

inline int g_ok;        // 0 unchecked, 1 ready, -1 not this build
inline bool g_off;      // a fault this session
struct Known { uint32_t number = 0, filed = 0; std::vector<uint32_t> ids; };
inline std::map<uint64_t, Known> g_known;  // by model record

inline bool ready() {
    if (g_off || !check()) return false;
    if (!g_ok)
        g_ok = same(kModelRva, kModelSig, sizeof kModelSig) && same(kLookRva, kLookSig, sizeof kLookSig) &&
                       same(kRecordRva, kRecordSig, sizeof kRecordSig) && same(kDressRva, kDressSig, sizeof kDressSig) &&
                       same(kResidentRva, kResidentSig, sizeof kResidentSig) && same(kRequestRva, kRequestSig, sizeof kRequestSig)
                   ? 1 : -1;
    return g_ok > 0;
}

inline int guardedModel(uint64_t key, uint32_t* number, uint64_t* record) {
    __try {
        uint32_t n = kNoModel;
        const uint64_t r = reinterpret_cast<uint64_t(__fastcall*)(uint64_t, uint32_t*, uint8_t)>(g_base + kModelRva)(key, &n, 1);
        *number = n & kNoModel;
        *record = r;
        return r && *number != kNoModel ? 1 : 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_off = true;
        return -1;
    }
}
inline int guardedLook(uint32_t number, uint32_t index, uint8_t* key16) {
    __try {
        memset(key16, 0, 16);
        reinterpret_cast<uint8_t*(__fastcall*)(uint8_t*, uint32_t, uint32_t)>(g_base + kLookRva)(key16, number, index);
        return 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return -1;
    }
}
inline int guardedResident(const uint8_t* key16) {
    __try {
        return reinterpret_cast<uint8_t(__fastcall*)(const uint8_t*)>(g_base + kResidentRva)(key16) ? 1 : 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_off = true;
        return -1;
    }
}
inline int guardedRequest(const uint8_t* key16) {
    alignas(16) uint8_t out[16] = {};
    alignas(16) float pos[4] = {};
    alignas(16) Delegate none[2] = {};
    __try {
        reinterpret_cast<void*(__fastcall*)(uint8_t*, const uint8_t*, uint32_t, const float*, const Delegate*, const Delegate*)>(
            g_base + kRequestRva)(out, key16, 0, pos, &none[0], &none[1]);
        return memcmp(out, key16, 12) == 0 ? 1 : 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_off = true;
        return -1;
    }
}
// 1 taken, 0 not yet, 2 no outfit record yet, -1 fault.
inline int guardedDress(uint64_t ped, const uint8_t* key16) {
    alignas(16) Delegate none[2] = {};
    __try {
        const uint64_t record = reinterpret_cast<uint64_t(__fastcall*)(const uint8_t*)>(g_base + kRecordRva)(key16);
        if (!readable(record + kStampOff, 8)) return 2;
        const uint64_t stamp = *reinterpret_cast<const uint64_t*>(record + kStampOff);
        return reinterpret_cast<uint8_t(__fastcall*)(uint64_t, const uint8_t*, uint8_t, uint64_t, const Delegate*, const Delegate*)>(
                   g_base + kDressRva)(ped, key16, 2, stamp, &none[0], &none[1]) ? 1 : 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_off = true;
        return -1;
    }
}
inline uint64_t modelInfo(uint64_t ped) {
    uint64_t info = 0;
    if (ped && readable(ped + kModelInfoOff, 8)) memcpy(&info, reinterpret_cast<const void*>(ped + kModelInfoOff), 8);
    return info;
}

struct Target { uint64_t ped = 0, record = 0; uint32_t number = 0, filed = 0; };

template <typename E>
inline bool target(const E& p, uint64_t modelKey, Target* t) {
    *t = Target{};
    if (!ready()) return false;
    t->ped = guardedResolve(p.a, p.b);
    if (!t->ped) return false;
    const uint64_t info = modelInfo(t->ped);
    if (guardedModel(modelKey, &t->number, &t->record) != 1 || !info || t->record != info) return false;
    if (readable(t->record + kFiledOff, 4)) memcpy(&t->filed, reinterpret_cast<const void*>(t->record + kFiledOff), 4);
    return true;
}

inline bool ids(const Target& t, std::vector<uint32_t>* out) {
    auto it = g_known.find(t.record);
    if (it != g_known.end() && it->second.number == t.number && it->second.filed == t.filed) {
        *out = it->second.ids;
        return true;
    }
    out->clear();
    alignas(16) uint8_t key[16];
    for (int i = 0; t.filed && i < 128; ++i) {
        if (guardedLook(t.number, uint32_t(i), key) < 0) { out->clear(); return false; }
        uint32_t id = 0, under = 0;
        memcpy(&id, key, 4);
        memcpy(&under, key + 4, 4);
        if (!id || under != t.filed || (i > 0 && id == out->front())) break;
        out->push_back(id);
    }
    g_known[t.record] = Known{t.number, t.filed, *out};
    return true;
}
}  // namespace detail

inline bool supported() { return detail::ready(); }

// How many looks the ped's model has: -1 can't tell (other build, or a fault), 0 none.
template <typename E>
inline int count(const E& p, uint64_t modelKey) {
    detail::Target t;
    if (!detail::target(p, modelKey, &t)) return detail::ready() ? 0 : -1;
    std::vector<uint32_t> v;
    return detail::ids(t, &v) ? int(v.size()) : -1;
}

// Puts look `index` on the ped. Waits (call from a job fiber). Empty string: done; otherwise why not.
template <typename E>
inline std::string wear(const E& p, uint64_t modelKey, int index) {
    using namespace detail;
    if (!ready()) return g_off ? "desligado após uma falha" : "precisa do jogo 1.0.2.1";
    Target t;
    if (!target(p, modelKey, &t)) return "esse modelo não tem visuais próprios";
    std::vector<uint32_t> known;
    if (!ids(t, &known)) return "não deu para ler os visuais agora";
    if (known.empty()) return "esse modelo não tem visuais próprios";
    if (index < 0 || index >= int(known.size())) return "visual inexistente";
    alignas(16) uint8_t key[16];
    int reads = 0;
    while (guardedLook(t.number, uint32_t(index), key) < 0) {
        if (++reads >= 3) return "não deu para ler os visuais agora";
        WAIT(200);
    }
    uint32_t got = 0;
    memcpy(&got, key, 4);
    if (got != known[size_t(index)]) { g_known.erase(t.record); return "os visuais mudaram, tente de novo"; }

    const ULONGLONG t0 = GetTickCount64();
    ULONGLONG nextTry = t0 + 750, nextAsk = t0;
    int calls = 0, refusals = 0, last = 2;
    for (;;) {
        const ULONGLONG now = GetTickCount64();
        const int resident = guardedResident(key);
        if (resident < 0) return "o carregador do jogo falhou";
        if (resident == 0 && now >= nextAsk) {
            const int r = guardedRequest(key);
            nextAsk = now + 1000;
            if (r < 0) return "o carregador do jogo falhou";
            refusals = r ? 0 : refusals + 1;
            if (refusals >= 3) return "o jogo não carregou";
        }
        if (resident == 1 && !calls && nextTry > now) nextTry = now;
        if (now >= nextTry) {
            const uint64_t ped = guardedResolve(p.a, p.b);
            if (!ped || modelInfo(ped) != t.record) return "o personagem mudou";
            last = guardedDress(ped, key);
            ++calls;
            if (last < 0) return "a troca falhou";
            if (last == 1) return "";
            nextTry = now + 250;
        }
        if (now - t0 >= 10000) break;
        WAIT(100);
    }
    return last == 2 ? "os arquivos não carregaram" : "o jogo não aceitou";
}
}  // namespace looks
