# PlumSpirit Windows allocator patch

Exact libmimalloc-sys 0.1.49 registry source already locked by this workspace
(mimalloc C sources, MIT: LICENSE.txt). Upstream package checksum
6a45a52f43e1c16f667ccfe4dd8c85b7f7c204fd5e3bf46c5b0db9a5c3c0b8e9 (Cargo.lock).

Only source change: `c_src/mimalloc/v3/src/prim/windows/prim.c` (the v3 sources
are the ones built; v2 is unchanged and unused).

* `win_enable_large_os_pages_once` returns false without opening the process
  token: no OpenProcessToken / LookupPrivilegeValue("SeLockMemoryPrivilege") /
  AdjustTokenPrivileges.
* `NtAllocateVirtualMemoryEx` is no longer looked up in ntdll.dll.

Both only served large (2 MiB) and huge (1 GiB) OS pages, which mimalloc uses only
when `MIMALLOC_ALLOW_LARGE_OS_PAGES` / `MIMALLOC_RESERVE_HUGE_OS_PAGES` are set;
PlumSpirit never sets them, so allocation behaves exactly as before. Reason
(v1.1.2, 2026-11-17): Windows Defender reported the v1.1.2 build as "a virus or
potentially unwanted software"; privilege adjustment and dynamic lookup of ntdll
memory functions are traits malware heuristics weigh, and PlumSpirit does not
need them. Removing the vendored copy restores the upstream crate.

Not copied: the crate's top-level `.gitignore` and mimalloc's GitHub CI workflow files
(`c_src/mimalloc/v2|v3/.github/`), which play no part in the build.
