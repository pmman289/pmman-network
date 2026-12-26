//! Probe access entries and select an authorized candidate.
use super::*;

pub(super) fn node_entry_id(node: &NodeInfo) -> &str {
    if node.entry_id.is_empty() {
        &node.node_id
    } else {
        &node.entry_id
    }
}

pub(super) fn node_physical_id(node: &NodeInfo) -> &str {
    if node.physical_node_id.is_empty() {
        &node.node_id
    } else {
        &node.physical_node_id
    }
}

pub(super) fn normalized_probe_mode(value: &str) -> Option<&'static str> {
    if value.trim().eq_ignore_ascii_case("icmp") {
        Some("icmp")
    } else if value.trim().eq_ignore_ascii_case("udp") {
        Some("udp")
    } else {
        None
    }
}

pub(super) fn node_latency(node: &NodeInfo) -> Option<u64> {
    // Older masters may omit this field (serde supplies `udp`), but a value
    // that is present must be interpreted exactly as configured. In
    // particular, do not silently turn malformed `icmp` values into UDP.
    let mode = normalized_probe_mode(&node.probe_mode);
    let entry_id = node_entry_id(node);
    diagnostics::log(
        "probe",
        &format!(
            "start entry={} mode={} endpoint={}",
            entry_id,
            mode.unwrap_or("invalid"),
            node.probe_endpoint
        ),
    );
    let result = match mode {
        Some("icmp") => icmp_latency(&node.probe_endpoint),
        // A failed probe is intentionally not retried with another protocol
        // because the administrator chose the measurement semantics for this
        // entry.
        Some("udp") => udp_latency(&node.probe_endpoint),
        None => {
            diagnostics::log(
                "probe",
                &format!("invalid_mode entry={} mode={}", entry_id, node.probe_mode),
            );
            None
        }
        Some(other) => {
            diagnostics::log(
                "probe",
                &format!("invalid_mode entry={} mode={}", entry_id, other),
            );
            None
        }
    };
    diagnostics::log(
        "probe",
        &format!(
            "complete entry={} mode={} result_ms={}",
            entry_id,
            mode.unwrap_or("invalid"),
            result
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".into())
        ),
    );
    result
}

pub(super) fn apply_probe_health(nodes: &mut [NodeInfo], master_health: &[bool]) {
    let measured_any = nodes
        .iter()
        .zip(master_health)
        .any(|(node, up)| *up && node.latency_ms.is_some());
    for (node, control_plane_healthy) in nodes.iter_mut().zip(master_health.iter().copied()) {
        node.healthy = control_plane_healthy && (!measured_any || node.latency_ms.is_some());
    }
}

pub(super) fn icmp_latency(endpoint: &str) -> Option<u64> {
    use std::net::ToSocketAddrs;
    let address = endpoint.to_socket_addrs().ok()?.next()?;
    // The desktop app can be launched with a reduced user PATH. Resolve the
    // Windows system utility explicitly so the service does not report an
    // ICMP probe as failed merely because `ping.exe` was not found.
    let ping_program = std::env::var_os("SystemRoot")
        .map(|root| std::path::PathBuf::from(root).join("System32\\ping.exe"))
        .unwrap_or_else(|| "ping.exe".into());
    let mut command = hidden_command(ping_program);
    if address.ip().is_ipv6() {
        command.arg("-6");
    }
    command
        .args(["-n", "1", "-w", "700"])
        .arg(address.ip().to_string());
    let output = command_output_timeout(&mut command, std::time::Duration::from_secs(3)).ok()?;
    // Do not measure process startup time. Windows ping prints the actual
    // Echo reply RTT in the response line; it is localized as `time=24ms`
    // or `时间=24ms` and may use `<1ms` for a very short path.
    let result = parse_windows_ping_latency(&output.stdout)
        .or_else(|| parse_windows_ping_latency(&output.stderr));
    diagnostics::log(
        "probe",
        &format!(
            "icmp_process endpoint={} success={} code={:?} stdout_bytes={} stderr_bytes={} parsed_ms={}",
            endpoint,
            output.status.success(),
            output.status.code(),
            output.stdout.len(),
            output.stderr.len(),
            result
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".into())
        ),
    );
    result
}

pub(super) fn parse_windows_ping_latency(output: &[u8]) -> Option<u64> {
    // `ms` and the numeric RTT are ASCII even when the surrounding output is
    // localized as GBK/CP936. Parse that byte sequence first so decoding the
    // console language is not part of the measurement path.
    if let Some(value) = parse_ascii_ms_value(output) {
        return Some(value);
    }
    // When stdout is redirected, some Windows builds/locales emit UTF-16LE
    // instead of the console code page. Detect that form before searching for
    // the ASCII `time=` marker; otherwise a successful ping looks like a
    // probe failure because every character is separated by NUL bytes.
    let text = if output.len() >= 2
        && output.len().is_multiple_of(2)
        && (output.starts_with(&[0xff, 0xfe])
            || output
                .as_chunks::<2>()
                .0
                .iter()
                .filter(|pair| pair[1] == 0)
                .count()
                > output.len() / 4)
    {
        let offset = usize::from(output.starts_with(&[0xff, 0xfe])) * 2;
        let units: Vec<u16> = output[offset..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(output).into_owned()
    };
    parse_ascii_ms_value(text.as_bytes())
}

pub(super) fn parse_ascii_ms_value(output: &[u8]) -> Option<u64> {
    for index in 0..output.len().saturating_sub(1) {
        if output[index] != b'm' || output[index + 1] != b's' {
            continue;
        }
        let end = index;
        let mut start = end;
        while start > 0 && output[start - 1].is_ascii_digit() {
            start -= 1;
        }
        if start == end {
            continue;
        }
        if let Ok(value) = std::str::from_utf8(&output[start..end])
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or(())
        {
            return Some(value.max(1));
        }
    }
    None
}

pub(super) fn udp_latency(endpoint: &str) -> Option<u64> {
    use std::net::{ToSocketAddrs, UdpSocket};
    let mut addresses: Vec<_> = endpoint.to_socket_addrs().ok()?.collect();
    addresses.sort_by_key(|address| !address.is_ipv4());
    for address in addresses.into_iter().take(4) {
        let socket = UdpSocket::bind(if address.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })
        .ok()?;
        if socket.connect(address).is_err() {
            continue;
        }
        let mut samples = Vec::new();
        for _ in 0..3 {
            let mut packet = [0u8; UDP_PING_SIZE];
            packet[..8].copy_from_slice(UDP_PING_MAGIC);
            packet[8..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
            let started = std::time::Instant::now();
            let deadline = started + std::time::Duration::from_millis(400);
            if socket.send(&packet).is_err() {
                continue;
            }
            while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
                let _ = socket.set_read_timeout(Some(remaining));
                let mut response = [0u8; UDP_PING_SIZE + 1];
                match socket.recv(&mut response) {
                    Ok(length) if length == UDP_PING_SIZE && response[..length] == packet => {
                        samples.push(started.elapsed().as_micros() as u64);
                        break;
                    }
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        }
        if !samples.is_empty() {
            samples.sort_unstable();
            return Some(samples[samples.len() / 2].div_ceil(1000));
        }
    }
    None
}

pub(super) fn probe_candidates(mut nodes: Vec<NodeInfo>) -> Vec<NodeInfo> {
    // The master health bit is a recent control-plane heartbeat.  UDP/ICMP
    // probes add latency information, but a network that drops both probe
    // protocols must not prevent us from attempting the authoritative
    // WireGuard connection.  Keep the original control-plane health so we
    // can fail open only when every probe was filtered, without ever
    // fabricating a latency value.
    let master_health: Vec<bool> = nodes.iter().map(|node| node.healthy).collect();
    let started = std::time::Instant::now();
    for node in &mut nodes {
        node.latency_ms = None;
    }
    for batch in nodes.chunks_mut(16) {
        if started.elapsed() >= std::time::Duration::from_secs(12) {
            diagnostics::log("probe", "batch_deadline_reached");
            break;
        }
        std::thread::scope(|scope| {
            for node in batch.iter_mut().filter(|node| node.healthy) {
                scope.spawn(move || {
                    node.latency_ms = node_latency(node);
                });
            }
        });
    }
    apply_probe_health(&mut nodes, &master_health);
    nodes
}

pub(super) fn choose_node(
    nodes: &[NodeInfo],
    selected_node_id: Option<&str>,
) -> Result<NodeInfo, String> {
    if nodes.is_empty() {
        return Err("主控当前没有可用节点".into());
    }
    let selected = if let Some(node_id) = selected_node_id {
        nodes
            .iter()
            .find(|node| node_entry_id(node) == node_id && node.healthy)
            .cloned()
            .ok_or_else(|| format!("指定节点不可用：{node_id}"))?
    } else {
        nodes
            .iter()
            .filter(|node| node.healthy)
            .min_by_key(|node| {
                (
                    node.latency_ms.unwrap_or(u64::MAX),
                    node.sort_order,
                    node_entry_id(node).to_owned(),
                )
            })
            .cloned()
            .ok_or_else(|| "所有节点均不可达".to_string())?
    };
    Ok(selected)
}
