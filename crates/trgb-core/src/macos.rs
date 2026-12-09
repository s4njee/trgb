//! Minimal Mach interface shared by the macOS backends.

unsafe extern "C" {
    static mach_task_self_: u32;
}

pub(crate) fn current_task() -> u32 {
    // SAFETY: the Mach runtime supplies the current process's task port.
    unsafe { mach_task_self_ }
}
