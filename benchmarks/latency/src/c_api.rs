//! Borrow the caller's timing slice and use its output buffer. No allocator crosses the C boundary.
use crate::Unit;
use std::ffi::c_char;

/// Write NUL-terminated JSON. Return the length without the terminator, or zero on failure.
///
/// # Safety
/// The caller must provide a readable, aligned array of `count` doubles and a separate writable
/// buffer of `capacity` bytes. Both allocations must live until this function returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn benchmark_latency_ms(
    values: *const f64,
    count: usize,
    out: *mut c_char,
    capacity: usize,
) -> usize {
    if values.is_null()
        || !values.is_aligned()
        || count > isize::MAX as usize / size_of::<f64>()
        || out.is_null()
    {
        return 0;
    }
    // SAFETY: the caller supplies the initialized array. Null, alignment and size were checked.
    let samples = unsafe { std::slice::from_raw_parts(values, count) };
    let Ok(report) = Unit::Milliseconds.summarize(samples) else {
        return 0;
    };
    let json = report.to_string();
    if json.len() >= capacity {
        return 0;
    }
    // SAFETY: the separate output array holds the full string and one terminating byte.
    unsafe {
        out.cast::<u8>()
            .copy_from_nonoverlapping(json.as_ptr(), json.len());
        out.add(json.len()).write(0);
    }
    json.len()
}
