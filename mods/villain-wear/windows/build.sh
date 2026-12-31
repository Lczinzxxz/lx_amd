#!/bin/sh
# Cross-builds the Windows DLL from Linux (no Wine, nothing is run): target/x86_64-pc-windows-msvc/release/cac_menu.dll,
# shipped as villain-wear.dll. Needs rust 1.98.1 with target x86_64-pc-windows-msvc, lld-link, and an MSVC sysroot
# (xwin splat) in MSVC_SYSROOT. Extra cargo arguments pass through (e.g. --features testkit).
set -e
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_TARGET=x86_64-pc-windows-msvc
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=lld-link
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-Clink-arg=/winsysroot:${MSVC_SYSROOT:?set MSVC_SYSROOT to an MSVC sysroot}"
cargo +1.98.1 build --release --offline "$@"
DLL=${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-msvc/release/cac_menu.dll
python3 check.py "$DLL"
echo "$DLL"
