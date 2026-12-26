//! Back up the compatible UI/service pair, installer metadata and operator
//! configuration. Rollback verifies each copy before replacing a target file.
use super::{
    package::{digest, regular},
    *,
};
use std::ffi::{OsStr, OsString};

const CONFIG: &str = "pmman-client.json";
const CLIENT: &str = "pmman-client.exe";
const SERVICE: &str = "pmman-network-service.exe";

struct Entry {
    name: OsString,
    fingerprint: (u64, String),
}

pub(super) struct Backup {
    pub directory: PathBuf,
    target: PathBuf,
    files: Vec<Entry>,
}

fn copy_new(from: &Path, to: &Path) -> Result<(u64, String), String> {
    let mut source = regular(from)?;
    let mut output = fs::File::create_new(to).map_err(|e| e.to_string())?;
    let copied = (|| {
        std::io::copy(&mut source, &mut output)
            .and_then(|_| output.sync_all())
            .map_err(|e| e.to_string())?;
        drop(output);
        let original = digest(&mut regular(from)?)?;
        if digest(&mut regular(to)?)? != original {
            return Err("备份文件校验失败".into());
        }
        Ok(original)
    })();
    // Only clean up a file that create_new successfully reserved. A failed
    // copy must not block recovery of the remaining components.
    if copied.is_err() && fs::remove_file(to).is_err() {
        log_event("partial_copy_cleanup_failed");
    }
    copied
}

impl Backup {
    pub fn capture(root: &Path, target: &Path) -> Result<Self, String> {
        // Never reuse an earlier backup or its copy of an optional config file.
        let directory = root.join(format!("backup-{}", std::process::id()));
        fs::create_dir(&directory).map_err(|e| format!("无法创建升级备份：{e}"))?;
        let mut names = vec![OsString::from(SERVICE)];
        if target
            .join(CONFIG)
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            names.push(OsString::from(CONFIG));
        }
        for entry in fs::read_dir(target).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            let lower = name.to_string_lossy().to_ascii_lowercase();
            if lower.contains("uninstall")
                && lower.ends_with(".exe")
                && entry.file_type().map_err(|e| e.to_string())?.is_file()
            {
                names.push(name);
            }
        }
        // Restore the executable last. Never relaunch if any component failed.
        names.push(OsString::from(CLIENT));
        let mut files = Vec::new();
        for name in names {
            let fingerprint = copy_new(&target.join(&name), &directory.join(&name))?;
            files.push(Entry { name, fingerprint });
        }
        Ok(Self {
            directory,
            target: target.to_owned(),
            files,
        })
    }

    fn restore_one(&self, entry: &Entry) -> Result<(), String> {
        let to = self.target.join(&entry.name);
        if regular(&to)
            .and_then(|mut file| digest(&mut file))
            .is_ok_and(|current| current == entry.fingerprint)
        {
            return Ok(());
        }
        let temporary = self
            .target
            .join(format!(".pmman-repair-{}.tmp", std::process::id()));
        let fingerprint = copy_new(&self.directory.join(&entry.name), &temporary)?;
        let result = if fingerprint == entry.fingerprint {
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                match fs::rename(&temporary, &to) {
                    Ok(()) => break Ok(()),
                    Err(e)
                        if matches!(e.raw_os_error(), Some(5 | 32 | 33))
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Err(e) => break Err(e.to_string()),
                }
            }
        } else {
            Err("备份内容已改变，停止替换".into())
        };
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    pub fn restore_config(&self) -> Result<(), String> {
        if let Some(entry) = self
            .files
            .iter()
            .find(|file| file.name == OsStr::new(CONFIG))
        {
            self.restore_one(entry)?;
        }
        Ok(())
    }

    pub fn restore_all(&self) -> Result<(), String> {
        let failures = self
            .files
            .iter()
            .filter_map(|entry| {
                self.restore_one(entry)
                    .err()
                    .map(|e| format!("{}: {e}", entry.name.to_string_lossy()))
            })
            .collect::<Vec<_>>();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("；"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_install_restores_exact_files_without_writing_a_modified_backup() {
        let root = std::env::temp_dir().join(format!("pmman-restore-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let target = root.join("install");
        fs::create_dir(&target).unwrap();
        for name in [CLIENT, SERVICE, CONFIG, "Uninstall.exe"] {
            fs::write(target.join(name), format!("old-{name}")).unwrap();
        }
        let backup = Backup::capture(&root, &target).unwrap();
        assert!(Backup::capture(&root, &target).is_err());
        fs::remove_file(target.join(CONFIG)).unwrap();
        fs::remove_file(target.join(SERVICE)).unwrap();
        fs::write(target.join(CLIENT), "new-client").unwrap();
        fs::write(target.join("Uninstall.exe"), "updated").unwrap();
        backup.restore_config().unwrap();
        assert_eq!(
            fs::read_to_string(target.join(CONFIG)).unwrap(),
            format!("old-{CONFIG}")
        );
        assert_eq!(
            fs::read_to_string(target.join(CLIENT)).unwrap(),
            "new-client"
        );
        backup.restore_all().unwrap();
        for name in [CLIENT, SERVICE, CONFIG, "Uninstall.exe"] {
            assert_eq!(
                fs::read_to_string(target.join(name)).unwrap(),
                format!("old-{name}")
            );
        }
        fs::write(backup.directory.join(SERVICE), "unexpected").unwrap();
        fs::write(target.join(SERVICE), "new-service").unwrap();
        assert!(backup.restore_all().is_err());
        assert_eq!(
            fs::read_to_string(target.join(SERVICE)).unwrap(),
            "new-service"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
