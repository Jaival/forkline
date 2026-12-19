/// The process that owns the foreground window; `None` while there is none
/// (for example during a switch, or on the lock screen).
#[cfg(windows)]
pub fn foreground_pid() -> Option<u32> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    let mut pid = 0u32;
    // SAFETY: both calls take plain values; `pid` is a live u32 the second
    // one writes. A null or stale window leaves it 0.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&raw mut pid)) };
    (pid != 0).then_some(pid)
}

#[cfg(not(windows))]
pub fn foreground_pid() -> Option<u32> {
    None
}
