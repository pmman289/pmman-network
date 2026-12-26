//! Launch kernel utilities without an inherited stdin or unlimited reads.
use super::{Command, Duration, Instant, Output, Stdio, KERNEL_COMMAND_TIMEOUT};
use std::{
    io::{self, Read, Write},
    process::Child,
    sync::mpsc,
    thread,
};

const MAX_STDOUT: u64 = 8 * 1024 * 1024;
const MAX_STDERR: u64 = 64 * 1024;

fn capture(stream: impl Read + Send + 'static, limit: u64) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stream
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .and_then(|n| {
                if n as u64 > limit {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "command output exceeded limit",
                    ))
                } else {
                    Ok(bytes)
                }
            });
        let _ = tx.send(result);
    });
    rx
}

fn terminate(child: &mut Child) {
    if let Err(e) = child.kill() {
        if e.kind() != io::ErrorKind::InvalidInput {
            eprintln!("kernel command termination failed: {}", e.kind());
        }
    }
    if let Err(e) = child.wait() {
        eprintln!("kernel command reap failed: {}", e.kind());
    }
}

pub(super) fn kernel_output(
    cmd: &mut Command,
    deadline: Option<Instant>,
) -> Result<Output, String> {
    kernel_input(cmd, deadline, None)
}

// Only the fixed-length private key for wg pubkey is accepted on stdin. Large
// inputs must use a private file so a blocked stdin cannot mask the deadline.
pub(super) fn kernel_input(
    cmd: &mut Command,
    deadline: Option<Instant>,
    input: Option<&[u8]>,
) -> Result<Output, String> {
    let end = deadline.map_or(Instant::now() + KERNEL_COMMAND_TIMEOUT, |d| {
        d.min(Instant::now() + KERNEL_COMMAND_TIMEOUT)
    });
    if Instant::now() >= end {
        return Err("node reconciliation deadline expired".into());
    }
    if input.is_some_and(|i| i.len() > 256) {
        return Err("oversized kernel command input".into());
    }
    let mut child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdout = capture(child.stdout.take().expect("piped stdout"), MAX_STDOUT);
    let stderr = capture(child.stderr.take().expect("piped stderr"), MAX_STDERR);
    if let Some(data) = input {
        let write = child.stdin.take().expect("piped stdin").write_all(data);
        if let Err(e) = write {
            terminate(&mut child);
            return Err(format!("cannot supply command input: {}", e.kind()));
        }
    }
    let mut pause = Duration::from_micros(250);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < end => {
                thread::sleep(pause.min(end.saturating_duration_since(Instant::now())));
                pause = (pause * 2).min(Duration::from_millis(10));
            }
            result => {
                terminate(&mut child);
                return Err(match result {
                    Err(e) => e.to_string(),
                    _ => "node kernel command timed out".into(),
                });
            }
        }
    };
    let read = |rx: mpsc::Receiver<io::Result<Vec<u8>>>| {
        rx.recv_timeout(end.saturating_duration_since(Instant::now()))
            .map_err(|_| "node kernel output timed out".to_string())?
            .map_err(|e| e.to_string())
    };
    Ok(Output {
        status,
        stdout: read(stdout)?,
        stderr: read(stderr)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_output_and_input_fail_explicitly() {
        let mut cmd = Command::new("head");
        cmd.args(["-c", "9000000", "/dev/zero"]);
        assert!(kernel_output(&mut cmd, None)
            .unwrap_err()
            .contains("exceeded limit"));
        assert!(kernel_input(&mut Command::new("cat"), None, Some(&[0u8; 257])).is_err());
        assert_eq!(
            kernel_input(&mut Command::new("cat"), None, Some(b"short"))
                .unwrap()
                .stdout,
            b"short"
        );
    }
}
