//! Read-only memory-mapped files for the big data files (viewmodels.bin, sounds.bin).
//!
//! Reading them into memory meant one 80-100 MB allocation each while Elden Ring was loading; on a
//! busy PC that failed ("out of memory") and the guns and sounds were gone for the session. A
//! mapped file is paged in from disk as it's read and costs no committed memory. The mapping is
//! never released, so the slices are 'static.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, OPEN_EXISTING};
use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, PAGE_READONLY};

/// Maps a whole file read-only for the rest of the process.
pub fn map_file(path: impl AsRef<str>) -> Result<&'static [u8], String> {
    let path = path.as_ref();
    let len = std::fs::metadata(path).map_err(|e| format!("{path}: {e}"))?.len() as usize;
    if len == 0 {
        return Err(format!("{path}: empty file"));
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let file = CreateFileW(PCWSTR(wide.as_ptr()), GENERIC_READ.0, FILE_SHARE_READ, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None)
            .map_err(|e| format!("{path}: open: {e}"))?;
        let mapping = CreateFileMappingW(file, None, PAGE_READONLY, 0, 0, PCWSTR::null());
        let _ = CloseHandle(file);
        let mapping = mapping.map_err(|e| format!("{path}: mapping: {e}"))?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        let _ = CloseHandle(mapping);
        if view.Value.is_null() {
            return Err(format!("{path}: map view failed"));
        }
        Ok(std::slice::from_raw_parts(view.Value as *const u8, len))
    }
}

/// Runs `load` until it works, `tries` times, waiting `wait_secs` between (memory can be short
/// for a moment while the game loads).
pub fn with_retries<T>(what: &str, tries: u32, wait_secs: u64, mut load: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut last = String::new();
    for attempt in 1..=tries.max(1) {
        match load() {
            Ok(v) => {
                if attempt > 1 {
                    crate::log(&format!("{what}: loaded on try {attempt}"));
                }
                return Ok(v);
            }
            Err(e) => {
                if attempt < tries {
                    crate::log(&format!("{what}: try {attempt} failed ({e}); retrying in {wait_secs} s"));
                    std::thread::sleep(std::time::Duration::from_secs(wait_secs));
                }
                last = e;
            }
        }
    }
    Err(last)
}
