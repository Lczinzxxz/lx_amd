// VISE's signal handler and the host's: who recovers from a fault inside a host call.
#pragma once

#include <pengvin_mod.h>

// A copy of the host's table for VISE's own use. The calls in it that catch faults themselves (natives.invoke, and
// memory's reads, writes, patches and run_guarded) get theirs before VISE's handler does. One copy: a later call replaces it.
const pengvin_host_api_t* pengvin_vise_host_catching_faults(const pengvin_host_api_t* host) noexcept;
