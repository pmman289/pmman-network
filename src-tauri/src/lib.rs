//! The native shell owns the helper process and the tray. Protocol parsing,
//! per-command request mapping and snapshot ordering live in separate modules.
mod commands;
mod instance;
mod service;
mod state;
mod transport;
mod tray;
mod update_launch;
pub mod updater;

pub use instance::acquire_single_instance;
pub use service::stop_owned_service;
use state::AppState;
use std::sync::atomic::AtomicBool;
use tauri::WindowEvent;

#[cfg(not(debug_assertions))]
const _: () = assert!(
    !tauri::is_dev(),
    "A release must embed the frontend. Build with --features custom-protocol."
);

fn application_context() -> tauri::Context<tauri::Wry> {
    tauri::generate_context!()
}

// A working WebView loader alone cannot prove that an offline installation
// has a frontend. Check the same compiled context used to start the window.
fn embedded_frontend_ready(context: &tauri::Context<tauri::Wry>) -> bool {
    if tauri::is_dev() {
        return false;
    }
    let Some(index) = context.assets().get(&"index.html".into()) else {
        return false;
    };
    let Ok(html) = std::str::from_utf8(&index) else {
        return false;
    };
    let mut script = false;
    let mut stylesheet = false;
    for path in html.split('"').filter(|v| v.starts_with("/assets/")) {
        if !context
            .assets()
            .get(&path.into())
            .is_some_and(|data| !data.is_empty())
        {
            return false;
        }
        script |= path.ends_with(".js");
        stylesheet |= path.ends_with(".css");
    }
    html.contains("id=\"app\"") && script && stylesheet
}

#[test]
#[cfg(feature = "custom-protocol")]
fn production_assets_are_embedded_and_resolve_without_vite() {
    let context = application_context();
    assert!(embedded_frontend_ready(&context));
    for path in include_str!("../../dist/index.html")
        .split('"')
        .filter(|v| v.starts_with("/assets/"))
    {
        assert!(
            context.assets().get(&path.into()).is_some(),
            "missing {path}"
        );
    }
}

#[derive(Default)]
struct Lifecycle {
    quitting: AtomicBool,
}

pub fn run_update_health(path: &str, expected: &str) -> ! {
    let version = option_env!("PMMAN_CLIENT_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
    let matches = expected.is_empty() || expected == version;
    let loader =
        tauri::webview_version().is_ok() && embedded_frontend_ready(&application_context());
    let ipc =
        loader && matches && tauri::async_runtime::block_on(transport::probe_version(version));
    stop_owned_service();
    let ready = loader && ipc && matches;
    let data =
        serde_json::json!({"version":version,"ui":loader,"ipc":ipc && matches,"ready":ready});
    let written = std::fs::write(path, data.to_string()).is_ok();
    std::process::exit(if ready && written { 0 } else { 1 });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .manage(Lifecycle::default())
        .setup(|app| {
            tray::build_tray(app.handle())?;
            tray::refresh_when_hidden(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                // Even while waiting for teardown, closing the window only
                // hides it. A successful shutdown explicitly calls app.exit.
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::invitation_request,
            commands::get_status,
            commands::check_update,
            commands::upload_diagnostics,
            commands::download_update,
            commands::login,
            commands::change_password,
            commands::list_nodes,
            commands::select_node,
            commands::set_traffic_mode,
            commands::set_p2p,
            commands::list_port_forward_entries,
            commands::list_port_forward_quota,
            commands::list_port_forwards,
            commands::create_port_forward,
            commands::release_port_forward,
            commands::connect,
            commands::disconnect,
            commands::cancel_connect,
            commands::logout,
            update_launch::install_update,
        ])
        .run(application_context())
        .expect("error while running Pmman Network");
}
