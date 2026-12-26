//! Only publish a complete pair of files in a fresh, administrator-only directory.
use super::*;
use pmman_protocol::release::staging::Stage;
use std::io::Read;
use std::path::Path;

#[cfg(windows)]
fn create_private_directory(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::CreateDirectoryW,
    };
    let mut descriptor = std::ptr::null_mut();
    let policy: Vec<u16> = "O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: both strings are nul terminated. The descriptor is valid until
    // CreateDirectoryW returns, and is released on either result.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            policy.as_ptr(),
            1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let created = CreateDirectoryW(path.as_ptr(), &attributes);
        let error = io::Error::last_os_error();
        LocalFree(descriptor.cast());
        if created == 0 {
            Err(error)
        } else {
            Ok(())
        }
    }
}

#[cfg(not(windows))]
fn create_private_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

fn pin_directory(path: &Path) -> Result<fs::File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        };
        options
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    #[cfg(not(windows))]
    if path.is_symlink() {
        return Err("更新目录不能为符号链接".into());
    }
    let pin = options.open(path).map_err(|e| e.to_string())?;
    let metadata = pin.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_dir() {
        return Err("更新目录无效".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err("更新目录不能是重解析点".into());
        }
    }
    Ok(pin)
}

struct Pending<'a> {
    stage: &'a Stage,
    pins: Vec<fs::File>,
    published: bool,
}

impl<'a> Pending<'a> {
    fn reserve(
        base: &Path,
        stage: &'a Stage,
        create: impl Fn(&Path) -> io::Result<()>,
    ) -> Result<Self, String> {
        // Existing versions may have already been installed. Do not modify
        // their ACLs. Hold each directory against renames before descending.
        let mut folder = base.to_owned();
        let mut pins = Vec::new();
        for part in stage
            .directory
            .strip_prefix(base)
            .map_err(|_| "更新目录无效")?
        {
            folder.push(part);
            if let Err(error) = create(&folder) {
                if folder == stage.directory || error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(format!("创建更新目录失败：{error}"));
                }
            }
            pins.push(pin_directory(&folder)?);
        }
        Ok(Self {
            stage,
            pins,
            published: false,
        })
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        for name in ["update.part", "manifest.json"] {
            if let Err(e) = fs::remove_file(self.stage.directory.join(name)) {
                if e.kind() != io::ErrorKind::NotFound {
                    diagnostics::log("update", "partial_file_cleanup_failed");
                }
            }
        }
        // Permit removal of just this private directory, keeping the parent
        // handles until the cleanup has finished.
        self.pins.pop();
        if fs::remove_dir(&self.stage.directory).is_err() {
            diagnostics::log("update", "partial_directory_cleanup_failed");
        }
    }
}

fn store(
    mut pending: Pending<'_>,
    manifest: &Manifest,
    mut input: impl Read,
    mut on_progress: impl FnMut(u8),
) -> Result<(), String> {
    let stage = pending.stage;
    let temporary = stage.directory.join("update.part");
    let mut file = fs::File::create_new(&temporary).map_err(|e| e.to_string())?;
    let mut received = 0u64;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 65536];
    let mut progress = 0;
    loop {
        let count = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        received += count as u64;
        if received > manifest.size {
            return Err("更新文件超过声明大小".into());
        }
        file.write_all(&buffer[..count])
            .map_err(|e| e.to_string())?;
        digest.update(&buffer[..count]);
        let next = (received * 100 / manifest.size).min(99) as u8;
        if next != progress {
            progress = next;
            on_progress(progress);
        }
    }
    if received != manifest.size
        || !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(&manifest.sha256)
    {
        return Err("更新文件大小或 SHA-256 校验失败".into());
    }
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    let mut metadata =
        fs::File::create_new(stage.directory.join("manifest.json")).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut metadata, manifest).map_err(|e| e.to_string())?;
    metadata.sync_all().map_err(|e| e.to_string())?;
    drop(metadata);
    fs::rename(&temporary, stage.installer()).map_err(|e| format!("准备更新文件失败：{e}"))?;
    pending.published = true;
    Ok(())
}

pub(super) fn download(
    url: &str,
    manifest: &Manifest,
    progress: impl FnMut(u8),
) -> Result<String, String> {
    let base = env::var_os("PROGRAMDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("无法确定系统更新目录")?;
    let root = base.join("PMMan").join("updates");
    let stage = Stage::new(&root, &manifest.version, &manifest.channel)?;
    let installer = stage
        .installer()
        .to_str()
        .ok_or("更新文件路径无效")?
        .to_owned();
    let mut response = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(std::time::Duration::from_secs(300)))
        .build()
        .new_agent()
        .get(url)
        .call()
        .map_err(|error| format!("客户端更新下载失败：{error}"))?;
    if response.status() != 200 {
        return Err(format!("更新文件下载失败：HTTP {}", response.status()));
    }
    let pending = Pending::reserve(&base, &stage, create_private_directory)?;
    store(pending, manifest, response.body_mut().as_reader(), progress)?;
    Ok(installer)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_transfer_cleans_only_its_generation_and_success_publishes_last() {
        let base = env::temp_dir().join(format!("pmman-stage-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&base).unwrap();
        let source = vec![42u8; 70_000];
        let manifest = Manifest {
            product: "pmman-network-client".into(),
            channel: "stable".into(),
            platform: "windows".into(),
            arch: "x64".into(),
            version: "1.0.0".into(),
            min_supported_version: "0.0.1".into(),
            mandatory_after: None,
            installer_file: "1.0.0/package.exe".into(),
            size: source.len() as u64,
            sha256: format!("{:x}", Sha256::digest(&source)),
            signature: String::new(),
            published_at: "2026-01-01T00:00:00Z".into(),
            release_notes: vec![],
        };
        // Unit tests run unelevated. Only exercise the stream and commit, without
        // creating administrator-only directories or touching ProgramData.
        let root = base.join("PMMan").join("updates");
        let new_stage = || Stage::new(&root, "1.0.0", "stable").unwrap();
        let good = new_stage();
        let pending = Pending::reserve(&base, &good, |p| fs::create_dir(p)).unwrap();
        assert!(Pending::reserve(&base, &good, |p| fs::create_dir(p)).is_err());
        let mut updates = Vec::new();
        store(pending, &manifest, source.as_slice(), |p| {
            assert!(!good.installer().exists());
            updates.push(p);
        })
        .unwrap();
        assert_eq!(updates.last(), Some(&99));
        assert!(good.directory.join("manifest.json").exists());
        assert!(!good.directory.join("update.part").exists());
        for corrupt in [vec![42; 50], vec![43; 70_000], vec![42; 70_001]] {
            let bad = new_stage();
            let pending = Pending::reserve(&base, &bad, |p| fs::create_dir(p)).unwrap();
            assert!(store(pending, &manifest, corrupt.as_slice(), |_| {}).is_err());
            assert!(!bad.directory.exists());
            assert_eq!(fs::read(good.installer()).unwrap(), source);
        }
        fs::remove_dir_all(base).unwrap();
    }
}
