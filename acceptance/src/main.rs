#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
use std::ffi::OsString;

#[cfg(windows)]
fn run(args: &[OsString]) -> Option<i32> {
    use std::os::windows::{ffi::OsStringExt, process::CommandExt};
    use std::path::PathBuf;
    if !PathBuf::from(std::env::var_os("ProgramData")?)
        .join("CodexHarness")
        .is_dir()
        || !pmman_p2p_acceptance::approved(args)
    {
        return None;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut buffer = [0u16; 1024];
    // SAFETY: this buffer contains the declared number of writable UTF-16 units.
    let count = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if count == 0 || count >= buffer.len() {
        return None;
    }
    let system = PathBuf::from(OsString::from_wide(&buffer[..count]));
    std::process::Command::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"))
        .creation_flags(0x08000000)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .args(args)
        .status()
        .ok()?
        .code()
}

fn main() {
    #[cfg(windows)]
    std::process::exit(run(&std::env::args_os().skip(1).collect::<Vec<_>>()).unwrap_or(2));
    #[cfg(not(windows))]
    std::process::exit(2);
}
