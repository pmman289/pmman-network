//! Both the UI and the updater check the signed release. On Windows the
//! verified files and their parent directories stay pinned through launch.
use pmman_protocol::{
    release::{staging::Stage, Manifest},
    ClientUpdate,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

pub(crate) struct Package {
    pub stage: Stage,
    pub sha256: String,
    _pins: Vec<File>,
}

fn open(path: &Path, directory: bool) -> Result<File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        };
        // Deny delete/rename while we verify and launch. The file itself
        // cannot be opened for writing either, including by an earlier handle.
        options
            .share_mode(if directory {
                FILE_SHARE_READ | FILE_SHARE_WRITE
            } else {
                FILE_SHARE_READ
            })
            .custom_flags(
                FILE_FLAG_OPEN_REPARSE_POINT
                    | if directory {
                        FILE_FLAG_BACKUP_SEMANTICS
                    } else {
                        0
                    },
            );
    }
    #[cfg(not(windows))]
    if path.is_symlink() {
        return Err("更新文件不能为符号链接".into());
    }
    let file = options
        .open(path)
        .map_err(|e| format!("无法锁定更新文件：{e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err("更新文件类型不符".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err("更新文件不能为重解析点".into());
        }
    }
    Ok(file)
}

pub(super) fn regular(path: &Path) -> Result<File, String> {
    open(path, false)
}

pub(super) fn digest(reader: &mut File) -> Result<(u64, String), String> {
    let mut digest = Sha256::new();
    let count = io::copy(reader, &mut digest).map_err(|e| e.to_string())?;
    Ok((count, format!("{:x}", digest.finalize())))
}

fn check_release(
    stage: &Stage,
    manifest: &Manifest,
    expected: &str,
    channel: &str,
    current: &str,
    sha256: &str,
) -> Result<(), String> {
    let target = semver::Version::parse(expected).map_err(|_| "目标更新版本无效")?;
    let current = semver::Version::parse(current).map_err(|_| "当前客户端版本无效")?;
    if !target.cmp_precedence(&current).is_gt()
        || manifest.version != expected
        || stage.version != expected
        || manifest.channel != channel
        || stage.channel != channel
        || !manifest.sha256.eq_ignore_ascii_case(sha256)
    {
        return Err("更新的版本、渠道或摘要与本次下载不符，或者版本没有提高".into());
    }
    Ok(())
}

impl Package {
    pub(crate) fn from_snapshot(update: &ClientUpdate) -> Result<Self, String> {
        if !update.ready || update.state != "ready" || update.progress != 100 {
            return Err("请先完成更新包下载".into());
        }
        let installer = Path::new(update.installer_path.as_deref().ok_or("缺少安装包位置")?);
        let version = update.available_version.as_deref().ok_or("缺少目标版本")?;
        let expected_hash = update.sha256.as_deref().ok_or("缺少安装包摘要")?;
        Self::verify(installer, expected_hash, Some(version), None)
    }

    pub(super) fn verify(
        installer: &Path,
        expected_hash: &str,
        expected_version: Option<&str>,
        expected_channel: Option<&str>,
    ) -> Result<Self, String> {
        let base = std::env::var_os("PROGRAMDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or("无法确定系统更新目录")?;
        let root = base.join("PMMan").join("updates");
        let stage = Stage::from_installer(&root, installer)?;
        let version = expected_version.unwrap_or(&stage.version);
        let channel = expected_channel.unwrap_or(&stage.channel);

        let mut pins = Vec::new();
        let mut directory = base.clone();
        for part in stage
            .directory
            .strip_prefix(&base)
            .map_err(|_| "更新路径无效")?
        {
            directory.push(part);
            pins.push(open(&directory, true)?);
        }
        let mut metadata = regular(&stage.directory.join("manifest.json"))?;
        if metadata.metadata().map_err(|e| e.to_string())?.len() > 256 * 1024 {
            return Err("更新清单过大".into());
        }
        let mut contents = Vec::new();
        metadata
            .read_to_end(&mut contents)
            .map_err(|e| e.to_string())?;
        let manifest: Manifest = serde_json::from_slice(&contents).map_err(|_| "更新清单无效")?;
        manifest.verify(
            include_str!("../../../config/client-update-public-key.txt"),
            channel,
        )?;
        check_release(
            &stage,
            &manifest,
            version,
            channel,
            option_env!("PMMAN_CLIENT_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")),
            expected_hash,
        )?;
        let mut package = regular(installer)?;
        if package.metadata().map_err(|e| e.to_string())?.len() != manifest.size {
            return Err("安装包大小不符".into());
        }
        let (size, sha256) = digest(&mut package)?;
        if size != manifest.size || !sha256.eq_ignore_ascii_case(expected_hash) {
            return Err("安装包完整性校验失败".into());
        }
        pins.extend([metadata, package]);
        Ok(Self {
            stage,
            sha256,
            _pins: pins,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_downgrade_metadata_only_channel_switch_and_stale_release() {
        let mut manifest = Manifest {
            product: "pmman-network-client".into(),
            channel: "stable".into(),
            platform: "windows".into(),
            arch: "x64".into(),
            version: "1.0.0".into(),
            min_supported_version: "0.0.1".into(),
            mandatory_after: None,
            installer_file: "1.0.0/update.exe".into(),
            size: 1,
            sha256: "a".repeat(64),
            signature: String::new(),
            published_at: "2026-01-01T00:00:00Z".into(),
            release_notes: vec![],
        };
        let stage = Stage::new(&std::env::temp_dir(), "1.0.0", "stable").unwrap();
        let check = |current, version, channel, hash: &str| {
            check_release(&stage, &manifest, version, channel, current, hash)
        };
        let hash = manifest.sha256.clone();
        assert!(check("1.0.0-rc.1", "1.0.0", "stable", &hash).is_ok());
        assert!(check("1.0.0", "1.0.0", "stable", &hash).is_err());
        assert!(check("1.0.1", "1.0.0", "stable", &hash).is_err());
        assert!(check("1.0.0+123", "1.0.0", "stable", &hash).is_err());
        assert!(check("0.9.0", "1.0.0", "beta", &hash).is_err());
        assert!(check("0.9.0", "1.0.1", "stable", &hash).is_err());
        assert!(check("0.9.0", "1.0.0", "stable", &"b".repeat(64)).is_err());
        manifest.channel = "beta".into();
        assert!(check_release(&stage, &manifest, "1.0.0", "beta", "0.9.0", &hash).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn pinned_file_rejects_replacement_and_writes_until_released() {
        let path = std::env::temp_dir().join(format!("pmman-pin-test-{}.dat", std::process::id()));
        drop(File::create_new(&path).unwrap());
        let guard = regular(&path).unwrap();
        assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
        assert!(fs::remove_file(&path).is_err());
        drop(guard);
        fs::remove_file(&path).unwrap();
    }
}
