#!/usr/bin/env bash
# PlumSpirit Windows x64 cross-build on Linux (D14-007): mingw-w64 GCC posix,
# target x86_64-pc-windows-gnu, runtime linked statically (imports only Windows
# system DLLs). Needs: rustup target add x86_64-pc-windows-gnu;
# apt install gcc-mingw-w64-x86-64-posix g++-mingw-w64-x86-64-posix.
# Output: target/x86_64-pc-windows-gnu/release/PlumSpirit.exe
set -e
cd "$(dirname "$0")/.."
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export CXX_x86_64_pc_windows_gnu=x86_64-w64-mingw32-g++
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
# The allocator (mimalloc) learns that a thread has ended through pragmas that only MSVC understands. Without this its
# memory is never given back: about 0.4 MB for every thread that ends (tested in platform.rs).
export CFLAGS_x86_64_pc_windows_gnu="-DMI_WIN_INIT_USE_FLS=1"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C target-feature=+crt-static -C link-args=-static -C link-args=-static-libgcc -C link-args=-static-libstdc++"
cargo build --locked --release --target x86_64-pc-windows-gnu -p plumspirit --bin PlumSpirit "$@"
