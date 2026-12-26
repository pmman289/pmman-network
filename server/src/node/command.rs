//! Launch kernel utilities without an inherited stdin or unlimited reads.
use super::{Command, Duration, Instant, Output, Stdio, KERNEL_COMMAND_TIMEOUT};
use std::{
    io::{self, Read, Write},
    os::unix::{io::OwnedFd, net::UnixStream, process::CommandExt},
    process::Child,
    thread,
};

const MAX_STDOUT: usize = 8 * 1024 * 1024;
const MAX_STDERR: usize = 64 * 1024;

// The parent drains both descriptors without blocking. A utility's descendants
// can inherit output descriptors, but cannot keep a reader thread alive.
struct Capture {
    stream: UnixStream,
    bytes: Vec<u8>,
    limit: usize,
    closed: bool,
}

impl Capture {
    fn open(limit: usize) -> io::Result<(Self, Stdio)> {
        let (stream, writer) = UnixStream::pair()?;
        stream.set_nonblocking(true)?;
        Ok((
            Self {
                stream,
                bytes: Vec::new(),
                limit,
                closed: false,
            },
            OwnedFd::from(writer).into(),
        ))
    }

    fn drain(&mut self) -> Result<(), String> {
        let mut buffer = [0; 16 * 1024];
        while !self.closed {
            match self.stream.read(&mut buffer) {
                Ok(0) => self.closed = true,
                Ok(n) if self.bytes.len() + n > self.limit => {
                    return Err("command output exceeded limit".into())
                }
                Ok(n) => self.bytes.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("cannot read kernel command output: {e}")),
            }
        }
        Ok(())
    }
}

fn terminate(child: &mut Child) {
    // SAFETY: process_group(0) makes this child its own group leader. We
    // never reap it before both streams close, so its PID cannot be reused
    // while signalling the group. Never signal our own process group.
    let group = child.id() as libc::pid_t;
    if group <= 1 || unsafe { libc::killpg(group, libc::SIGKILL) } != 0 {
        if let Err(e) = child.kill() {
            if e.kind() != io::ErrorKind::InvalidInput {
                eprintln!("kernel command termination failed: {}", e.kind());
            }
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
    let (mut stdout, out) = Capture::open(MAX_STDOUT).map_err(|e| e.to_string())?;
    let (mut stderr, err) = Capture::open(MAX_STDERR).map_err(|e| e.to_string())?;
    let spawned = cmd
        .env_remove("PMMAN_NODE_TOKEN")
        .process_group(0)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(out)
        .stderr(err)
        .spawn();
    // Command is reusable and otherwise retains both writing ends.
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = spawned.map_err(|e| e.to_string())?;
    if let Some(data) = input {
        let write = child.stdin.take().expect("piped stdin").write_all(data);
        if let Err(e) = write {
            terminate(&mut child);
            return Err(format!("cannot supply command input: {}", e.kind()));
        }
    }
    let mut pause = Duration::from_micros(250);
    loop {
        if let Err(error) = stdout.drain().and_then(|_| stderr.drain()) {
            terminate(&mut child);
            return Err(error);
        }
        if stdout.closed && stderr.closed {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return Ok(Output {
                        status,
                        stdout: stdout.bytes,
                        stderr: stderr.bytes,
                    })
                }
                Ok(None) => {}
                Err(e) => {
                    terminate(&mut child);
                    return Err(e.to_string());
                }
            }
        }
        if Instant::now() >= end {
            terminate(&mut child);
            return Err("node kernel command timed out".into());
        }
        thread::sleep(pause.min(end.saturating_duration_since(Instant::now())));
        pause = (pause * 2).min(Duration::from_millis(10));
    }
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
        let mut helper = Command::new("sh");
        helper
            .env("PMMAN_NODE_TOKEN", "synthetic")
            .args(["-c", "test -z \"$PMMAN_NODE_TOKEN\""]);
        assert!(kernel_output(&mut helper, None).unwrap().status.success());
    }

    #[test]
    fn timeout_terminates_descendants_even_after_the_parent_exits() {
        let fixture = crate::tests::KernelFixture::new();
        // A shell wrapper can exit successfully while a subprocess still
        // holds a pipe and intends to change the network after our deadline.
        let mut cmd = Command::new("sh");
        cmd.current_dir(&fixture.path).args([
            "-c",
            "(sleep 0.5; touch late-write) & echo $! > pid; exit 0",
        ]);
        let deadline = Instant::now() + Duration::from_millis(200);
        assert_eq!(
            kernel_output(&mut cmd, Some(deadline)).unwrap_err(),
            "node kernel command timed out"
        );
        assert!(fixture.path.join("pid").is_file());
        thread::sleep(Duration::from_millis(550));
        assert!(!fixture.path.join("late-write").exists());
    }
}
