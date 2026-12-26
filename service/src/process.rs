//! Run child processes without a console and drain their output with a deadline.
use super::*;

pub(super) fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
}

pub(super) fn command_output_timeout(
    command: &mut Command,
    timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    command_output_with_input(command, timeout, None)
}

pub(super) fn command_output_with_input(
    command: &mut Command,
    timeout: std::time::Duration,
    input: Option<&[u8]>,
) -> io::Result<std::process::Output> {
    if input.is_some_and(|bytes| bytes.len() > 256) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "command input exceeds limit",
        ));
    }
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = std::time::Instant::now() + timeout;
    // Drain both pipes while waiting. A split-mode `wg show dump` can exceed
    // the OS pipe buffer; polling exit before draining deadlocks that command.
    fn capture(
        pipe: impl io::Read + Send + 'static,
    ) -> std::sync::mpsc::Receiver<io::Result<Vec<u8>>> {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut pipe = pipe;
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 8192];
            let mut oversized = false;
            let result = (|| {
                loop {
                    let count = pipe.read(&mut buffer)?;
                    if count == 0 {
                        break;
                    }
                    if bytes.len() + count <= 4 * 1024 * 1024 {
                        bytes.extend_from_slice(&buffer[..count]);
                    } else {
                        oversized = true;
                    }
                }
                if oversized {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "command output exceeds limit",
                    ))
                } else {
                    Ok(bytes)
                }
            })();
            let _ = send.send(result);
        });
        receive
    }
    let stdout = capture(child.stdout.take().expect("stdout is piped"));
    let stderr = capture(child.stderr.take().expect("stderr is piped"));
    if let Some(input) = input {
        if let Err(e) = child.stdin.take().expect("piped input").write_all(input) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => (),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("command exceeded {} ms", timeout.as_millis()),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let output = |receiver: std::sync::mpsc::Receiver<io::Result<Vec<u8>>>| {
        receiver
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "command output read timed out"))?
    };
    Ok(std::process::Output {
        status,
        stdout: output(stdout)?,
        stderr: output(stderr)?,
    })
}
