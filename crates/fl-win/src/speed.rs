//! CPU speed class of this process.

/// `true`: run at full speed (`HighQoS`). `false`: let Windows choose, the
/// default. On a CPU with performance and efficiency cores Windows may keep a
/// process on the slow cores, 3-4 times slower, until its window is in front;
/// that includes its whole launch. A failure is ignored: the process then
/// runs as Windows chooses.
#[cfg(windows)]
pub fn set_full_speed(on: bool) {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
    };

    // ControlMask: what we decide ourselves. StateMask 0: not throttled.
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
        StateMask: 0,
    };
    // SAFETY: the pointer is to `state`, a live struct of the size passed,
    // which the call only reads; the pseudo handle needs no closing.
    let _ = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
}

#[cfg(not(windows))]
pub fn set_full_speed(_on: bool) {}
