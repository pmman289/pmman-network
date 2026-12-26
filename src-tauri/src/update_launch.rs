use crate::{state::AppState, stop_owned_service, tray, Lifecycle};
use std::{process::Command, sync::atomic::Ordering};
use tauri::{AppHandle, Manager};

#[tauri::command]
pub(super) async fn install_update(app: AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let _guard = state.command()?;
    let status = crate::transport::request(pmman_protocol::IpcRequest::new(
        pmman_protocol::Action::Status,
    ))
    .await?;
    if !status.ok {
        return Err(status.status.message);
    }
    let update = state.finish(None, Ok(status.status)).client_update;
    if !update.ready || update.state != "ready" {
        return Err("请先完成更新包下载".into());
    }
    if app
        .state::<Lifecycle>()
        .quitting
        .swap(true, Ordering::AcqRel)
    {
        return Err("正在退出或安装更新".into());
    }
    let result = async {
        // Do not interrupt an active tunnel just to discover a changed or
        // missing package. The updater performs the same checks independently.
        let prepared = tauri::async_runtime::spawn_blocking(move || Prepared::new(&update))
            .await
            .map_err(|_| "更新器准备任务异常")??;
        tray::prepare_exit().await?;
        stop_owned_service();
        prepared.launch()
    }
    .await;
    if let Err(error) = result {
        app.state::<Lifecycle>()
            .quitting
            .store(false, Ordering::Release);
        return Err(error);
    }
    app.exit(0);
    terminate_after_update_spawn();
}

struct Prepared {
    package: crate::updater::Package,
    updater: std::path::PathBuf,
    install_dir: std::path::PathBuf,
    pending_copy: Option<std::fs::File>,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        // A failed disconnect or spawn leaves this UI alive. Release the
        // unused copy so retrying with the same PID is possible.
        if let Some(lock) = self.pending_copy.take() {
            drop(lock);
            if std::fs::remove_file(&self.updater).is_err() {
                eprintln!("unused_updater_cleanup_failed");
            }
        }
    }
}

impl Prepared {
    fn new(update: &pmman_protocol::ClientUpdate) -> Result<Self, String> {
        let package = crate::updater::Package::from_snapshot(update)?;
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let install_dir = executable
            .parent()
            .ok_or("无法确定客户端安装目录")?
            .to_path_buf();
        // NSIS replaces the installed image. Copy into this verified download's
        // private directory and hold a read lock until the new process starts.
        let updater = package
            .stage
            .directory
            .join(format!("pmman-network-updater-{}.exe", std::process::id()));
        let mut output =
            std::fs::File::create_new(&updater).map_err(|e| format!("无法创建更新器副本：{e}"))?;
        let result = (|| {
            let mut original = std::fs::File::open(&executable).map_err(|e| e.to_string())?;
            std::io::copy(&mut original, &mut output)
                .and_then(|_| output.sync_all())
                .map_err(|e| format!("无法准备独立更新器：{e}"))?;
            drop(output);
            crate::updater::lock_copy(&updater, &install_dir)
        })();
        match result {
            Ok(lock) => Ok(Self {
                package,
                updater,
                install_dir,
                pending_copy: Some(lock),
            }),
            Err(error) => {
                let _ = std::fs::remove_file(updater);
                Err(error)
            }
        }
    }

    fn launch(mut self) -> Result<(), String> {
        let mut command = Command::new(&self.updater);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let stage = &self.package.stage;
        let child = command
            .arg("--apply-update")
            .arg("--installer")
            .arg(stage.installer())
            .arg("--install-dir")
            .arg(&self.install_dir)
            .arg("--sha256")
            .arg(&self.package.sha256)
            .arg("--channel")
            .arg(&stage.channel)
            .arg("--expected-version")
            .arg(&stage.version)
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .spawn()
            .map_err(|error| format!("无法启动客户端更新器：{error}"))?;
        drop(child);
        drop(self.pending_copy.take());
        Ok(())
    }
}

/// End the old UI after the updater copy has been launched. `app.exit()` only
/// schedules Tauri shutdown; on Windows the event loop can remain alive long
/// enough for NSIS to observe the old image lock. ExitProcess releases the
/// image deterministically and leaves recovery to the updater process.
fn terminate_after_update_spawn() -> ! {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Threading::ExitProcess(0);
    }
    #[cfg(not(windows))]
    std::process::exit(0);
}
