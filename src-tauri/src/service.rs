//! Process ownership for the private sidecar. Never discover or kill helpers
//! by name; the pipe transport checks this child's PID before writing.
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::Mutex,
};

static OWNED: Mutex<Option<Child>> = Mutex::new(None);

fn sidecar_path() -> Result<PathBuf, String> {
    if let Some(value) = std::env::var_os("PMMAN_SERVICE_PATH") {
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return Err("后台服务路径必须是绝对路径".into());
        }
        return Ok(path);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe.with_file_name(if cfg!(windows) {
        "pmman-network-service.exe"
    } else {
        "pmman-network-service"
    }))
}

pub(super) fn ensure_running() -> Result<u32, String> {
    start(false)
}

pub(super) fn start_update_probe() -> Result<u32, String> {
    start(true)
}

fn start(probe: bool) -> Result<u32, String> {
    let mut owned = OWNED.lock().map_err(|_| "后台进程状态异常")?;
    if let Some(child) = owned.as_mut() {
        if child
            .try_wait()
            .map_err(|e| format!("无法确认后台服务状态：{e}"))?
            .is_none()
        {
            if probe {
                return Err("健康检查需要独立后台进程".into());
            }
            return Ok(child.id());
        }
        *owned = None;
    }
    let mut command = Command::new(sidecar_path()?);
    if probe {
        command.arg("--update-probe");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
        command.env("PMMAN_UI_PARENT_PID", std::process::id().to_string());
    }
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动后台服务：{e}"))?;
    let id = child.id();
    *owned = Some(child);
    Ok(id)
}

pub fn stop_owned_service() {
    let mut owned = OWNED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut process) = owned.take() {
        if let Err(error) = process.kill() {
            if error.kind() != std::io::ErrorKind::InvalidInput {
                eprintln!("helper_shutdown_failed kind={:?}", error.kind());
            }
        }
        if let Err(error) = process.wait() {
            eprintln!("helper_reap_failed kind={:?}", error.kind());
        }
    }
}
