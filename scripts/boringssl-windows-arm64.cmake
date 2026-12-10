# CMake toolchain file for BoringSSL (btls-sys, under the engine's HTTP client wreq) built natively on Windows Arm64
# with MSVC. BoringSSL's Arm64 assembly is GNU-syntax .S, which MSVC's cl.exe does not assemble, and btls-sys turns
# assembly off only when cross-compiling. Given through CMAKE_TOOLCHAIN_FILE_aarch64_pc_windows_msvc, which btls-sys and
# the cmake crate both read (scripts/package-windows.ps1 and the Arm64 CI job set it). With a toolchain file, btls-sys
# leaves the C runtime to it, so it is set here as btls-sys sets it otherwise: the DLL runtime Rust links on MSVC.
set(OPENSSL_NO_ASM ON CACHE BOOL "BoringSSL without assembly" FORCE)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreadedDLL" CACHE STRING "The C runtime Rust links on MSVC" FORCE)
