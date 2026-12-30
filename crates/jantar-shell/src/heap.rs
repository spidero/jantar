//! Keep large, short-lived allocations from pinning memory.
//!
//! Decoding a 4K wallpaper allocates ~25 MB blocks on the image thread. glibc serves such
//! blocks with mmap, but after the first one is freed it raises its mmap threshold
//! (dynamically, up to 32 MB), so the next ones land in the thread's heap arena, which is
//! not returned to the system: measured 45 MB of anonymous memory kept after a few wallpaper
//! changes, against 1.6 MB with a fixed threshold. Setting the threshold explicitly also
//! turns the dynamic adjustment off.
//!
//! Copies live in jantar-settings and jantar-amber (src/heap.rs); `unsafe` is allowed only in
//! these three files, so keep them in step rather than sharing a crate for one call.

/// Fix glibc's mmap threshold at its default (128 KiB). No-op on other C libraries.
pub fn fix_mmap_threshold() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[allow(unsafe_code)]
    {
        const M_MMAP_THRESHOLD: std::ffi::c_int = -3;
        unsafe extern "C" {
            fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
        }
        // SAFETY: mallopt only changes allocator tuning; it is called once at startup,
        // before any other thread exists, with a valid parameter and value.
        if unsafe { mallopt(M_MMAP_THRESHOLD, 128 * 1024) } == 0 {
            log::warn!("mallopt(M_MMAP_THRESHOLD) failed");
        }
    }
}
