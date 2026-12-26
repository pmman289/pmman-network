//! The heartbeat thread only promotes a verified file when the latest master
//! response still requests it. A single downloader can never stall lease renewal.
use super::{kernel_output, resource_agent, NodeConfig, NodeRelease, UpdateRetryState};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};

#[path = "../release_version.rs"]
mod release_version;

const MAX_RESOURCE: u64 = 256 * 1024 * 1024;

fn retry_path(config: &NodeConfig) -> PathBuf {
    Path::new(&config.version_path).with_extension("update.json")
}
fn staging_path(config: &NodeConfig) -> PathBuf {
    Path::new(&config.binary_path).with_extension("update")
}

pub(super) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|v| v.as_secs() as i64)
        .unwrap_or_default()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("cannot persist node update metadata: {e}"))
}

fn retry(config: &NodeConfig, version: &str) -> Option<UpdateRetryState> {
    fs::read(retry_path(config))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<UpdateRetryState>(&bytes).ok())
        .filter(|s| s.version == version)
}

fn failed(config: &NodeConfig, version: &str, error: &str) {
    let attempts = retry(config, version).map_or(1, |v| v.attempts.saturating_add(1));
    let delay = (5i64 << attempts.min(6)).min(300);
    let state = UpdateRetryState {
        version: version.to_owned(),
        attempts,
        next_retry_unix: unix_now().saturating_add(delay),
    };
    eprintln!("node update failed (attempt={attempts}, next_retry_s={delay}): {error}");
    match serde_json::to_vec(&state)
        .map_err(|e| e.to_string())
        .and_then(|b| write_atomic(&retry_path(config), &b))
    {
        Ok(()) => (),
        Err(e) => eprintln!("update retry state unavailable: {e}"),
    }
}

fn validate_release(r: &NodeRelease) -> Result<(), String> {
    if !release_version::valid(&r.version)
        || !(64..=MAX_RESOURCE).contains(&r.size)
        || r.sha256.len() != 64
        || !r.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid node release manifest".into());
    }
    Ok(())
}

fn verify(path: &Path, r: &NodeRelease) -> Result<(), String> {
    validate_release(r)?;
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() != r.size {
        return Err("unexpected node resource size".into());
    }
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut header = [0; 20];
    file.read_exact(&mut header).map_err(|e| e.to_string())?;
    if &header[..6] != b"\x7fELF\x02\x01" || header[18..] != [62, 0] {
        return Err("node resource must be a Linux x86_64 executable".into());
    }
    let mut hash = Sha256::new();
    hash.update(header);
    std::io::copy(&mut file.take(r.size), &mut hash).map_err(|e| e.to_string())?;
    if !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&r.sha256) {
        return Err("node resource digest mismatch".into());
    }
    Ok(())
}

fn download(config: &NodeConfig, release: &NodeRelease) -> Result<(), String> {
    let staged = staging_path(config);
    let tmp = staged.with_extension("download");
    let response = resource_agent()
        .get(format!(
            "{}/v1/nodes/{}/resource",
            config.master_url, config.node_id
        ))
        .query("version", &release.version)
        .header("X-PMMAN-NODE-TOKEN", &config.node_token)
        .call()
        .map_err(|e| format!("resource download failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("resource returned HTTP {}", response.status()));
    }
    // A previous unclean shutdown may have left a partial download.
    match fs::remove_file(&tmp) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        let mut input = response.into_body().into_reader().take(release.size + 1);
        let len = std::io::copy(&mut input, &mut file).map_err(|e| e.to_string())?;
        if len != release.size {
            return Err("node download was incomplete or oversized".into());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        verify(&tmp, release)?;
        fs::rename(&tmp, &staged).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn promote(
    config: &NodeConfig,
    release: &NodeRelease,
    restart: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let live = Path::new(&config.binary_path);
    let version = Path::new(&config.version_path);
    let previous = live.with_extension("previous");
    let saved_version = version.with_extension("previous");
    let staged = staging_path(config);
    verify(&staged, release)?;
    let old = match fs::read(version) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    if let Some(data) = &old {
        write_atomic(&saved_version, data)?;
    }
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    let backup = live.with_extension("rollback-part");
    if backup.exists() {
        fs::remove_file(&backup).map_err(|e| e.to_string())?;
    }
    fs::hard_link(live, &backup).map_err(|e| format!("cannot retain installed node: {e}"))?;
    fs::rename(&backup, &previous).map_err(|e| e.to_string())?;
    // When both names referred to the same inode rename(2) was a no-op.
    if backup.exists() {
        fs::remove_file(&backup).map_err(|e| e.to_string())?;
    }
    fs::rename(&staged, live).map_err(|e| e.to_string())?;
    let promote_result =
        write_atomic(version, format!("{}\n", release.version).as_bytes()).and_then(|_| restart());
    if let Err(error) = promote_result {
        fs::rename(&previous, live)
            .map_err(|e| format!("{error}, restoring node binary failed: {e}"))?;
        if let Some(data) = old {
            write_atomic(version, &data)?;
        } else if version.exists() {
            fs::remove_file(version).map_err(|e| e.to_string())?;
        }
        return Err(error);
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct UpdateManager {
    download: Option<(String, JoinHandle<Result<(), String>>)>,
    restart_requested: bool,
}
impl UpdateManager {
    pub(super) fn observe(&mut self, config: &NodeConfig, desired: Option<NodeRelease>) {
        if self.restart_requested {
            return;
        }
        if self
            .download
            .as_ref()
            .is_some_and(|(_, t)| !t.is_finished())
        {
            return;
        }
        if let Some((version, worker)) = self.download.take() {
            let result = worker
                .join()
                .unwrap_or_else(|_| Err("downloader stopped unexpectedly".into()));
            if let Err(e) = result {
                failed(config, &version, &e)
            }
        }
        let Some(release) = desired else { return };
        if let Err(e) = validate_release(&release) {
            eprintln!("{e}");
            return;
        }
        if config.release_version.as_ref() == Some(&release.version) {
            if retry_path(config).exists() {
                let _ = fs::remove_file(retry_path(config));
            }
            return;
        }
        if retry(config, &release.version).is_some_and(|s| s.next_retry_unix > unix_now()) {
            return;
        }
        if verify(&staging_path(config), &release).is_ok() {
            let result = promote(config, &release, || {
                let out = kernel_output(
                    Command::new("systemctl").args([
                        "--no-block",
                        "restart",
                        "--",
                        &config.service_name,
                    ]),
                    None,
                )?;
                if !out.status.success() {
                    return Err("restart request rejected".into());
                }
                Ok(())
            });
            if let Err(e) = result {
                failed(config, &release.version, &e)
            } else {
                self.restart_requested = true;
                eprintln!("node update installed, restart queued: {}", release.version);
            }
            return;
        }
        let config = config.clone();
        let version = release.version.clone();
        self.download = Some((version, thread::spawn(move || download(&config, &release))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::KernelFixture;
    #[test]
    fn refused_restart_restores_executable_and_version() {
        let fixture = KernelFixture::new();
        let config = fixture.state.config.read().unwrap();
        fs::write(&config.binary_path, b"existing").unwrap();
        fs::write(&config.version_path, b"1.0.0").unwrap();
        let mut image = vec![0; 80];
        image[..6].copy_from_slice(b"\x7fELF\x02\x01");
        image[18] = 62;
        let release = NodeRelease {
            version: "1.0.1".into(),
            _file_name: "node".into(),
            size: 80,
            sha256: crate::sha256_hex(&image),
            _published_at: String::new(),
        };
        fs::write(staging_path(&config), &image).unwrap();
        assert!(promote(&config, &release, || Err("refused".into())).is_err());
        assert_eq!(fs::read(&config.binary_path).unwrap(), b"existing");
        assert_eq!(fs::read(&config.version_path).unwrap(), b"1.0.0");
        image[79] = 1;
        fs::write(staging_path(&config), image).unwrap();
        assert!(promote(&config, &release, || panic!("must not restart")).is_err());
        assert_eq!(fs::read(&config.binary_path).unwrap(), b"existing");
    }
}
