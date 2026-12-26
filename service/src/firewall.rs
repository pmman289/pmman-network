//! Reconcile the exact protocol and port rules for this tunnel.
use super::*;

pub(super) fn port_forward_firewall_rules(forwards: &[PortForwardView]) -> Vec<(String, u16)> {
    let targets = forwards
        .iter()
        .flat_map(|forward| {
            forward.protocols.iter().map(|protocol| {
                pmman_client_core::port_forward::ForwardTarget {
                    protocol: protocol.as_str().to_string(),
                    target_port: forward.target_port,
                    state: forward.state.clone(),
                }
            })
        })
        .collect::<Vec<_>>();
    pmman_client_core::port_forward::desired_firewall_rules(&targets)
        .into_iter()
        .map(|rule| (rule.protocol, rule.target_port))
        .collect()
}

#[cfg(windows)]
pub(super) fn sync_windows_port_forward_firewall(
    tunnel_name: &str,
    forwards: &[PortForwardView],
) -> Result<(), String> {
    let rules = port_forward_firewall_rules(forwards);
    let mut desired = String::from("$desired=@(");
    for (protocol, port) in &rules {
        desired.push_str(&format!(
            "@{{Name='Pmman Network Port Forward {protocol} {port}'; Protocol='{protocol}'; Port={port}}};"
        ));
    }
    desired.push(')');
    // The service is elevated, so use the inbox NetSecurity cmdlets instead
    // of asking users to run a firewall command manually.  Rules are scoped to
    // the Pmman WireGuard interface and to the exact target port/protocol;
    // they never open all inbound traffic on the host.
    let script = format!(
        "$ErrorActionPreference='Stop'; $group='Pmman Network Port Forward'; $interface='{tunnel_name}'; {desired}; $wanted=@($desired | ForEach-Object {{ $_.Name }}); $existing=@(Get-NetFirewallRule -Group $group -ErrorAction SilentlyContinue); $existing | Where-Object {{ $wanted -notcontains $_.DisplayName }} | Remove-NetFirewallRule -Confirm:$false; $existingNames=@($existing | ForEach-Object {{ $_.DisplayName }}); foreach ($item in $desired) {{ if ($existingNames -notcontains $item.Name) {{ New-NetFirewallRule -DisplayName $item.Name -Group $group -Direction Inbound -Action Allow -Enabled True -Profile Any -InterfaceAlias $interface -Protocol $item.Protocol -LocalPort $item.Port -EdgeTraversalPolicy Block | Out-Null }} }}"
    );
    let output = command_output_timeout(
        hidden_command("powershell.exe").args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ]),
        std::time::Duration::from_secs(5),
    )
    .map_err(|error| format!("无法启动 Windows 防火墙配置：{error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if detail.is_empty() {
            "Windows 防火墙规则配置失败".into()
        } else {
            format!("Windows 防火墙规则配置失败：{detail}")
        })
    }
}

#[cfg(not(windows))]
pub(super) fn sync_windows_port_forward_firewall(
    _tunnel_name: &str,
    _forwards: &[PortForwardView],
) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
pub(super) fn spawn_idle_firewall_cleanup(
    name: String,
    gate: Arc<Mutex<()>>,
    active: Arc<Mutex<Option<ActiveConfig>>>,
) {
    std::thread::spawn(move || {
        if !when_session_idle(&gate, &active, || {
            if let Err(error) = sync_windows_port_forward_firewall(&name, &[]) {
                diagnostics::log(
                    "firewall",
                    &format!("disconnect_cleanup_failed error={error}"),
                );
            }
        }) {
            diagnostics::log("firewall", "stale_disconnect_cleanup_skipped");
        }
    });
}

#[cfg(any(windows, test))]
pub(super) fn when_session_idle<T>(
    gate: &Mutex<()>,
    active: &Mutex<Option<T>>,
    cleanup: impl FnOnce(),
) -> bool {
    let _session = gate.lock().expect("session gate poisoned");
    if active.lock().expect("tunnel state poisoned").is_some() {
        return false;
    }
    cleanup();
    true
}

/// Port-forward requests travel through the generic IPC error channel. Keep
/// the feature-specific message for the page, but also replace the generic
/// snapshot message so the UI does not display a stale connection success
/// message when the request fails.
pub(super) fn set_port_forward_error(snapshot: &mut ClientSnapshot, error: impl Into<String>) {
    let error = error.into();
    snapshot.port_forward_message = error.clone();
    snapshot.message = error;
}

// The tunnel / master mutation has already succeeded. Local firewall sync is
// a separate, recoverable outcome, never a reason to report that operation failed.
pub(super) fn firewall_sync_response(
    snapshot: &mut ClientSnapshot,
    operation: &str,
    result: Result<(), String>,
) -> IpcResponse {
    match result {
        Ok(()) => {
            if !snapshot.port_forward_firewall_warning.is_empty() {
                diagnostics::log("firewall", &format!("sync_recovered operation={operation}"));
            }
            snapshot.port_forward_firewall_warning.clear();
        }
        Err(error) => {
            diagnostics::log(
                "firewall",
                &format!("sync_failed operation={operation} error={error}"),
            );
            snapshot.port_forward_firewall_warning = format!(
                "Windows 防火墙规则同步失败：{error}；请手动检查 pmman-client 接口上目标端口和协议的入站规则。"
            );
        }
    }
    IpcResponse {
        ok: true,
        status: snapshot.clone(),
    }
}
