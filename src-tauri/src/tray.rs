//! Window, tray and WebView operations use the same mutation gate.
use crate::{commands, state::AppState, stop_owned_service, transport, Lifecycle};
use pmman_protocol::{Action, ClientSnapshot, IpcRequest};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, Runtime, Wry,
};

struct TrayState {
    status: MenuItem<Wry>,
    action: MenuItem<Wry>,
    operation_in_flight: AtomicBool,
}

fn snapshot_label(snapshot: &ClientSnapshot) -> &'static str {
    if snapshot.service_unavailable {
        return "后台服务不可达";
    }
    if snapshot.cleanup_pending {
        return "清理未完成";
    }
    match snapshot.state.as_str() {
        "connected" if snapshot.tunnel_mode.as_deref() == Some("wireguard") => "已连接",
        "connecting" => "正在连接…",
        "disconnecting" => "正在断开…",
        "error" => "连接异常",
        _ => "未连接",
    }
}

pub(super) fn update_tray<R: Runtime>(app: &AppHandle<R>, snapshot: &ClientSnapshot) {
    let Some(tray) = app.try_state::<TrayState>() else {
        return;
    };
    let connected =
        snapshot.state == "connected" && snapshot.tunnel_mode.as_deref() == Some("wireguard");
    let pending = matches!(snapshot.state.as_str(), "connecting" | "disconnecting");
    let label = snapshot_label(snapshot);
    let _ = tray.status.set_text(format!("状态：{label}"));
    let _ = tray.action.set_text(if pending {
        "正在处理…"
    } else if snapshot.cleanup_pending {
        "重试清理"
    } else if connected {
        "断开连接"
    } else {
        "连接网络"
    });
    let _ = tray.action.set_enabled(can_toggle(snapshot));
}

fn can_toggle(snapshot: &ClientSnapshot) -> bool {
    !snapshot.service_unavailable
        && !matches!(snapshot.state.as_str(), "connecting" | "disconnecting")
        && (snapshot.cleanup_pending
            || (snapshot.state == "connected"
                && snapshot.tunnel_mode.as_deref() == Some("wireguard"))
            || (snapshot.authenticated
                && !snapshot.client_update.mandatory
                && !snapshot.auth_restore_pending))
}

fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn tray_toggle_connection(app: &AppHandle) {
    let previous = app.state::<AppState>().value();
    if !can_toggle(&previous) {
        show_main_window(app);
        return;
    }
    if app
        .state::<TrayState>()
        .operation_in_flight
        .swap(true, Ordering::AcqRel)
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let was_connected =
            previous.cleanup_pending || previous.tunnel_mode.as_deref() == Some("wireguard");
        let result = match commands::get_status(app.clone()).await {
            Ok(live)
                if can_toggle(&live)
                    && live.user_id == previous.user_id
                    && (live.cleanup_pending
                        || live.tunnel_mode.as_deref() == Some("wireguard"))
                        == was_connected =>
            {
                let action = if was_connected {
                    Action::Disconnect
                } else {
                    Action::Connect
                };
                commands::dispatch(&app, IpcRequest::new(action)).await
            }
            _ => Err("连接状态已变化，请查看当前状态".to_owned()),
        };
        app.state::<TrayState>()
            .operation_in_flight
            .store(false, Ordering::Release);
        if result.is_err() {
            show_main_window(&app)
        }
    });
}

pub(super) fn refresh_when_hidden(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            if app.state::<Lifecycle>().quitting.load(Ordering::Acquire) {
                continue;
            }
            let Some(window) = app.get_webview_window("main") else {
                break;
            };
            if !window.is_visible().unwrap_or(true) || window.is_minimized().unwrap_or(false) {
                let _ = commands::get_status(app.clone()).await;
            }
        }
    });
}

fn quit_application(app: &AppHandle) {
    if app
        .state::<Lifecycle>()
        .quitting
        .swap(true, Ordering::AcqRel)
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        // An in-flight mutation may be installing a tunnel. Do not terminate
        // its helper until it has finished and local teardown is confirmed.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(245);
        let mut cancelled = false;
        let outcome = loop {
            if let Ok(_guard) = state.command() {
                break prepare_exit().await;
            }
            if !cancelled
                && transport::request(IpcRequest::new(Action::Status))
                    .await
                    .is_ok_and(|r| r.status.connection_waiting_cleanup)
            {
                cancelled = commands::cancel_connect().await.is_ok();
            }
            if tokio::time::Instant::now() >= deadline {
                break Err("等待网络操作完成超时".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        };
        if let Err(error) = outcome {
            app.state::<Lifecycle>()
                .quitting
                .store(false, Ordering::Release);
            let mut snapshot = state.value();
            snapshot.message = format!("清理未完成，请重试退出：{error}");
            update_tray(&app, &state.finish(None, Ok(snapshot)));
            show_main_window(&app);
            return;
        }
        stop_owned_service();
        app.exit(0);
    });
}

pub(super) async fn prepare_exit() -> Result<(), String> {
    let result = transport::request(IpcRequest::new(Action::PrepareExit)).await?;
    if !result.ok {
        return Err(result.status.message);
    }
    if result.status.tunnel_mode.is_some() || result.status.state != "disconnected" {
        return Err("未能确认本机隧道已断开".into());
    }
    Ok(())
}

pub(super) fn build_tray(app: &AppHandle<Wry>) -> tauri::Result<()> {
    let status = MenuItem::with_id(app, "status", "状态：未连接", false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "打开主界面", true, None::<&str>)?;
    let action = MenuItem::with_id(app, "toggle", "连接网络", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "退出 Pmman Network", true, None::<&str>)?;
    action.set_enabled(false)?;
    let menu = Menu::with_items(app, &[&status, &open, &action, &separator, &quit])?;
    app.manage(TrayState {
        status,
        action,
        operation_in_flight: AtomicBool::new(false),
    });
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))?;
    TrayIconBuilder::with_id("pmman-network-client")
        .icon(icon)
        .tooltip("Pmman Network")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "toggle" => tray_toggle_connection(app),
            "quit" => quit_application(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mandatory_update_blocks_tray_connect_but_never_disconnect() {
        let mut status = ClientSnapshot {
            authenticated: true,
            state: "disconnected".into(),
            ..Default::default()
        };
        assert!(can_toggle(&status));
        status.client_update.mandatory = true;
        assert!(!can_toggle(&status));
        status.state = "connected".into();
        status.tunnel_mode = Some("wireguard".into());
        assert!(can_toggle(&status));
        status.service_unavailable = true;
        assert!(!can_toggle(&status));
    }
}
