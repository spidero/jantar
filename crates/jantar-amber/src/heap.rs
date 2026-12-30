//! Keep large, short-lived allocations from pinning memory (same as jantar-shell's heap.rs:
//! thumbnails decode full-size images on their own thread).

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
