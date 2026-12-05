//! Shared monotonic microsecond clock backed by Windows `QueryPerformanceCounter`.
//!
//! Every captured DXGI video frame, cursor pose update, and WASAPI Opus audio packet
//! is stamped with `qpc_now_us()` so the Quest 3 client maintains tight A/V lipsync.

#[cfg(windows)]
pub fn qpc_now_us() -> u64 {
    use std::sync::OnceLock;
    use windows::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };

    static QPC_FREQ: OnceLock<u64> = OnceLock::new();
    let freq = *QPC_FREQ.get_or_init(|| {
        let mut f = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        f.max(1) as u64
    });

    let mut counter = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut counter);
    }
    let ticks = counter.max(0) as u128;
    ((ticks * 1_000_000u128) / (freq as u128)) as u64
}

#[cfg(not(windows))]
pub fn qpc_now_us() -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;

    static EPOCH: OnceLock<Instant> = OnceLock::new();
    let origin = EPOCH.get_or_init(Instant::now);
    origin.elapsed().as_micros() as u64
}
