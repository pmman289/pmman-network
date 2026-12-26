#[cfg(windows)]
use std::sync::OnceLock;
#[cfg(windows)]
static SINGLE_INSTANCE_MUTEX: OnceLock<isize> = OnceLock::new();

/// Keep the desktop client single-instance before it starts the elevated
/// helper. A named kernel mutex works across the normal user and elevated
/// process boundary and does not depend on the installation directory.
#[cfg(windows)]
pub fn acquire_single_instance() -> bool {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let name: Vec<u16> = std::ffi::OsStr::new("Global\\PmmanNetworkClient")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if handle.is_null() {
        // Fail closed: starting a second tunnel-capable UI is riskier than
        // reporting a startup failure when the OS cannot create the guard.
        return false;
    }
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_exists {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(handle);
        }
        return false;
    }
    let _ = SINGLE_INSTANCE_MUTEX.set(handle as isize);
    true
}

#[cfg(not(windows))]
pub fn acquire_single_instance() -> bool {
    true
}
