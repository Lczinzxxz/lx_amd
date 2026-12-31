// The PengVIn host table for every part of the port, and whether it has a call newer than the
// oldest host VISE loads on.
#pragma once

#include <cstddef>

#include <pengvin_mod.h>

extern "C" const pengvin_host_api_t* pengvin_vise_host() noexcept;

// The host when its table reaches past `member` (an ABI 1.6 field such as `regions`), else null.
#define PENGVIN_VISE_HOST_WITH(member)                                                            \
    ([]() noexcept -> const pengvin_host_api_t* {                                                 \
        const pengvin_host_api_t* host = pengvin_vise_host();                                      \
        return host != nullptr &&                                                                  \
                       host->size >= offsetof(pengvin_host_api_t, member) +                        \
                                         sizeof(static_cast<pengvin_host_api_t*>(nullptr)->member) \
                   ? host                                                                          \
                   : nullptr;                                                                      \
    }())
