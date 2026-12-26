//! Single-use updater. Only verified packages can cross the process boundary.
//! Once NSIS starts, every exit passes through the same recovery decision.
mod backup;
mod package;
use backup::Backup;
pub(crate) use package::Package;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant},
};

fn log_path() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Pmman Network")
        .join("update.log")
}

fn log_event(event: &str) {
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if fs::metadata(&path).is_ok_and(|metadata| metadata.len() >= 256 * 1024) {
        let rotated = path.with_extension("log.1");
        let _ = fs::remove_file(&rotated);
        let _ = fs::rename(&path, rotated);
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_secs())
            .unwrap_or_default();
        let _ = writeln!(file, "{timestamp} {event}");
    }
}

fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}
fn nsis_directory(path: &Path) -> String {
    let value = path.to_string_lossy();
    if let Some(unc) = value.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        value.strip_prefix(r"\\?\").unwrap_or(&value).to_string()
    }
}

pub(crate) fn lock_copy(updater: &Path, install_dir: &Path) -> Result<fs::File, String> {
    let mut copy = package::regular(updater)?;
    let mut installed = package::regular(&install_dir.join("pmman-client.exe"))?;
    if package::digest(&mut copy)? != package::digest(&mut installed)? {
        return Err("更新器与原客户端不一致，已停止安装".into());
    }
    Ok(copy)
}

#[cfg(windows)]
fn wait_for_parent_process(pid: u32) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    // Only synchronize. A reused PID must never authorize terminating another
    // process. The old UI calls ExitProcess once this copy has started.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            Ok(())
        } else {
            Err("无法确认旧客户端已退出".into())
        };
    }
    let status = unsafe { WaitForSingleObject(handle, 15_000) };
    unsafe { CloseHandle(handle) };
    if status == WAIT_OBJECT_0 {
        Ok(())
    } else {
        Err("旧客户端尚未退出，未启动安装".into())
    }
}

fn wait(child: &mut Child, seconds: u64) -> Result<Option<bool>, String> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            log_event(&format!("process_pid={} exit_status={status}", child.id()));
            return Ok(Some(status.success()));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn write_record(root: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let temp = root.join(format!(".{name}.part-{}", std::process::id()));
    let mut file = fs::File::create_new(&temp).map_err(|e| e.to_string())?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&temp, root.join(name)));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result.map_err(|e| e.to_string())
}

fn phase(root: &Path, backup: &Path, value: &str) -> Result<(), String> {
    log_event(&format!("phase={value}"));
    let contents =
        serde_json::json!({"phase":value, "backup":backup.file_name().and_then(|s| s.to_str())});
    write_record(root, "result.json", contents.to_string().as_bytes())
}

fn optional_arg(name: &str) -> Option<String> {
    std::env::args()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
}
fn arg(name: &str) -> Result<String, String> {
    optional_arg(name).ok_or_else(|| format!("missing {name}"))
}

enum Failure {
    Stopped(String),
    StillRunning(String),
}

impl From<String> for Failure {
    fn from(reason: String) -> Self {
        Self::Stopped(reason)
    }
}

fn health_matches(bytes: &[u8], expected: &str) -> bool {
    serde_json::from_slice::<serde_json::Value>(bytes).is_ok_and(|value| {
        value["version"] == expected
            && value["ui"] == true
            && value["ipc"] == true
            && value["ready"] == true
    })
}

fn check_health(root: &Path, target: &Path, version: &str) -> Result<(), Failure> {
    let health = root.join(format!("health-{}.json", std::process::id()));
    if health.try_exists().map_err(|e| e.to_string())? {
        return Err(Failure::Stopped("健康检查文件已存在".into()));
    }
    let mut probe = command(target.join("pmman-client.exe"))
        .arg("--update-health-file")
        .arg(&health)
        .arg("--expected-version")
        .arg(version)
        .spawn()
        .map_err(|e| format!("无法启动新客户端健康检查：{e}"))?;
    // Wait for process exit as well as a complete marker. This prevents a
    // partial write or a still-running probe from racing the real UI.
    match wait(&mut probe, 60) {
        Ok(Some(true)) => (),
        Ok(Some(false)) => return Err(Failure::Stopped("新客户端健康检查未通过".into())),
        Ok(None) | Err(_) => {
            // This handle belongs to the short-lived probe, never the installer.
            let _ = probe.kill();
            if !matches!(wait(&mut probe, 10), Ok(Some(_))) {
                return Err(Failure::StillRunning("健康检查进程尚未退出".into()));
            }
            return Err(Failure::Stopped("新客户端健康检查超时".into()));
        }
    }
    let file = package::regular(&health)?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, 4097), &mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 4096 || !health_matches(&bytes, version) {
        return Err(Failure::Stopped(
            "新客户端版本、WebView2 或后台服务检查失败".into(),
        ));
    }
    fs::rename(health, root.join("healthy.json")).map_err(|e| e.to_string())?;
    Ok(())
}

fn restart(target: &Path) -> Result<(), String> {
    command(target.join("pmman-client.exe"))
        .spawn()
        .map_err(|e| format!("无法重新启动客户端：{e}"))?;
    Ok(())
}

fn install(package: &Package, backup: &Backup, target: &Path) -> Result<(), Failure> {
    let stage = &package.stage;
    let mut command = command(stage.installer());
    command.arg("/S").arg("/UPDATE");
    // NSIS parses everything after /D= as a literal, unquoted destination.
    // Command::arg would quote the whole argument for paths with spaces.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.raw_arg(format!("/D={}", nsis_directory(target)));
    }
    #[cfg(not(windows))]
    command.arg(format!("/D={}", nsis_directory(target)));
    let mut installer = command
        .spawn()
        .map_err(|e| format!("无法启动安装器：{e}"))?;
    match wait(&mut installer, 180) {
        Ok(Some(true)) => (),
        Ok(Some(false)) => return Err(Failure::Stopped("安装器报告升级失败".into())),
        Ok(None) | Err(_) => {
            log_event("installer_timeout; waiting_for_safe_recovery");
            if !matches!(wait(&mut installer, 60), Ok(Some(_))) {
                return Err(Failure::StillRunning(format!(
                    "尚未确认安装器退出，未覆盖安装目录，进程号 {}",
                    installer.id()
                )));
            }
            return Err(Failure::Stopped("安装器超时，已确认安装进程退出".into()));
        }
    }
    backup.restore_config()?;
    check_health(&stage.directory, target, &stage.version)?;
    restart(target)?;
    Ok(())
}

// A failed rollback is a distinct terminal state. Neither an unverified target
// nor a still-writing installation may be started as the previous client.
fn finish(
    outcome: Result<(), Failure>,
    restore: impl FnOnce() -> Result<(), String>,
    relaunch: impl FnOnce() -> Result<(), String>,
    mut record: impl FnMut(&str),
) -> Result<(), String> {
    match outcome {
        Ok(()) => {
            record("complete");
            Ok(())
        }
        Err(Failure::StillRunning(error)) => {
            record("recovery_pending");
            Err(error)
        }
        Err(Failure::Stopped(error)) => {
            record("rolling_back");
            if let Err(reason) = restore() {
                record("rollback_failed");
                return Err(format!("{error}；无法还原旧版本：{reason}"));
            }
            record("rolled_back");
            if let Err(reason) = relaunch() {
                return Err(format!("{error}；旧版本已还原，但启动失败：{reason}"));
            }
            Err(format!("{error}；已还原并启动旧版本"))
        }
    }
}

fn apply() -> Result<(), String> {
    let target = PathBuf::from(arg("--install-dir")?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let this = std::env::current_exe().map_err(|e| e.to_string())?;
    let _lock = lock_copy(&this, &target)?;
    let pid: u32 = arg("--parent-pid")?
        .parse()
        .map_err(|_| "invalid parent PID")?;
    if pid == 0 || pid == std::process::id() {
        return Err("invalid parent PID".into());
    }
    #[cfg(windows)]
    wait_for_parent_process(pid)?;
    log_event("parent_exited");
    let prepare = || -> Result<(Package, Backup), String> {
        let package = Package::verify(
            Path::new(&arg("--installer")?),
            &arg("--sha256")?,
            optional_arg("--expected-version").as_deref(),
            optional_arg("--channel").as_deref(),
        )?;
        let root = &package.stage.directory;
        let backup = Backup::capture(root, &target)?;
        phase(root, &backup.directory, "installing")?;
        Ok((package, backup))
    };
    let (package, backup) = match prepare() {
        Ok(pair) => pair,
        Err(error) => {
            // NSIS has never started. This target was compared with the running
            // copy before the parent exited. No backup is needed to restart it.
            return match restart(&target) {
                Ok(()) => Err(format!("{error}；已启动原客户端")),
                Err(reason) => Err(format!("{error}；{reason}")),
            };
        }
    };
    let root = &package.stage.directory;
    let result = finish(
        install(&package, &backup, &target),
        || backup.restore_all(),
        || restart(&target),
        |value| {
            if phase(root, &backup.directory, value).is_err() {
                log_event("phase_write_failed");
            }
        },
    );
    if let Err(reason) = &result {
        if write_record(root, "error.txt", reason.as_bytes()).is_err() {
            log_event("error_record_failed");
        }
    }
    result
}

pub fn run() -> ! {
    log_event("updater_started");
    let result = apply();
    match &result {
        Ok(_) => log_event("update_complete"),
        Err(error) => log_event(&format!("update_failed={error}")),
    }
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nsis_receives_plain_absolute_install_paths() {
        assert_eq!(
            nsis_directory(Path::new(r"\\?\D:\programs\Pmman Network")),
            r"D:\programs\Pmman Network"
        );
        assert_eq!(
            nsis_directory(Path::new(r"\\?\UNC\server\share\Pmman Network")),
            r"\\server\share\Pmman Network"
        );
        assert_eq!(
            nsis_directory(Path::new(r"D:\programs\Pmman Network")),
            r"D:\programs\Pmman Network"
        );
    }

    #[test]
    fn all_failures_after_installer_exit_rollback_before_relaunch() {
        use std::cell::RefCell;
        for failure in [
            "installer",
            "config",
            "spawn",
            "health",
            "timeout",
            "relaunch",
        ] {
            let events = RefCell::new(Vec::new());
            let result = finish(
                Err(Failure::Stopped(failure.into())),
                || {
                    events.borrow_mut().push("restore".to_string());
                    Ok(())
                },
                || {
                    events.borrow_mut().push("restart".to_string());
                    Ok(())
                },
                |state| events.borrow_mut().push(state.to_string()),
            );
            assert!(result.unwrap_err().contains(failure));
            assert_eq!(
                events.into_inner(),
                ["rolling_back", "restore", "rolled_back", "restart"]
            );
        }
    }

    #[test]
    fn never_restart_or_restore_over_an_active_process_or_restart_a_mixed_install() {
        let mut states = Vec::new();
        let pending = finish(
            Err(Failure::StillRunning("timeout".into())),
            || panic!("installer is writing"),
            || panic!("installer is writing"),
            |state| states.push(state.to_string()),
        );
        assert!(pending.is_err());
        assert_eq!(states, ["recovery_pending"]);
        states.clear();
        let failed = finish(
            Err(Failure::Stopped("health".into())),
            || Err("disk".into()),
            || panic!("failed repair"),
            |state| states.push(state.to_string()),
        );
        assert!(failed.unwrap_err().contains("disk"));
        assert_eq!(states, ["rolling_back", "rollback_failed"]);
        states.clear();
        finish(
            Ok(()),
            || panic!("success"),
            || panic!("already running"),
            |state| states.push(state.to_string()),
        )
        .unwrap();
        assert_eq!(states, ["complete"]);
    }

    #[test]
    fn marker_requires_target_version_webview_and_sidecar() {
        let marker = br#"{"version":"1.2.3","ui":true,"ipc":true,"ready":true}"#;
        assert!(health_matches(marker, "1.2.3"));
        assert!(!health_matches(marker, "1.2.4"));
        for field in ["ui", "ipc", "ready"] {
            let mut changed: serde_json::Value = serde_json::from_slice(marker).unwrap();
            changed[field] = false.into();
            assert!(!health_matches(changed.to_string().as_bytes(), "1.2.3"));
        }
        assert!(!health_matches(&marker[..30], "1.2.3"));
    }
}
