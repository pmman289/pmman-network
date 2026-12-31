//! A service name alone is not ownership. WireGuard registers exactly
//! "wireguard.exe /tunnelservice <config>" (wireguard-windows manager/install.go).
//! Accept only this app's private config tree, or its legacy temp file.
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    System::Services::{QueryServiceConfigW, QUERY_SERVICE_CONFIGW, SC_HANDLE},
    UI::Shell::CommandLineToArgvW,
};

const FOREIGN: &str = "同名服务不属于当前客户端，已停止操作，请检查 WireGuard 隧道名称";

// GetTempPathW includes a trailing separator; Path::parent() omits it.
// Compare the roots lexically even if TunnelFile has already been dropped.
fn is_temp_root(dir: &Path, temp: &Path) -> bool {
    dir.as_os_str()
        .eq_ignore_ascii_case(temp.components().as_path().as_os_str())
}

fn is_private_dir(dir: &Path, temp: &Path) -> bool {
    dir.parent().is_some_and(|v| is_temp_root(v, temp))
        && dir
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("pmman-wg-"))
            .is_some_and(|s| {
                uuid::Uuid::parse_str(s)
                    .is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == s)
            })
}

fn owned_config(
    args: &[OsString],
    tunnel: &str,
    exe: &Path,
    temp: &Path,
) -> Result<PathBuf, String> {
    let [binary, mode, file] = args else {
        return Err(FOREIGN.into());
    };
    let config = Path::new(file);
    if !binary.eq_ignore_ascii_case(exe.as_os_str())
        || mode != "/tunnelservice"
        || !config.is_absolute()
        || !temp.is_absolute()
        || config
            .file_name()
            .is_none_or(|v| !v.eq_ignore_ascii_case(format!("{tunnel}.conf")))
    {
        return Err(FOREIGN.into());
    }
    let dir = config.parent().ok_or(FOREIGN)?;
    let legacy = is_temp_root(dir, temp) && tunnel.starts_with("pmman-");
    if !legacy && !is_private_dir(dir, temp) {
        return Err(FOREIGN.into());
    }
    Ok(config.to_owned())
}

pub(super) fn inspect(service: SC_HANDLE, tunnel: &str) -> Result<PathBuf, String> {
    // QueryServiceConfigW documents an 8 KiB upper bound. usize storage
    // provides pointer alignment for the struct and strings in this buffer.
    let mut data = [0usize; 8192 / std::mem::size_of::<usize>()];
    let config = data.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    let mut needed = 0;
    // SAFETY: the caller holds an open SCM handle and all returned fields are
    // consumed before the buffer and the CommandLineToArgvW allocation are freed.
    let args = unsafe {
        if QueryServiceConfigW(service, config, 8192, &mut needed) == 0 {
            return Err(format!(
                "无法核对隧道服务来源：{}",
                std::io::Error::last_os_error()
            ));
        }
        let line = (*config).lpBinaryPathName;
        if line.is_null() || *line == 0 {
            return Err(FOREIGN.into());
        }
        let mut count = 0;
        let parts = CommandLineToArgvW(line, &mut count);
        if parts.is_null() {
            return Err(FOREIGN.into());
        }
        let mut args = Vec::new();
        if count == 3 {
            for &value in std::slice::from_raw_parts(parts, 3) {
                let mut len = 0;
                while *value.add(len) != 0 {
                    len += 1;
                }
                args.push(OsString::from_wide(std::slice::from_raw_parts(value, len)));
            }
        }
        LocalFree(parts.cast());
        args
    };
    owned_config(
        &args,
        tunnel,
        &crate::TunnelManager::wireguard_exe(),
        &std::env::temp_dir(),
    )
}

/// Only called for the exact registered config after the SCM object is gone.
/// Never enumerate the user's temp directory, follow links or remove its root.
pub(super) fn retire(path: &Path) -> std::io::Result<()> {
    retire_in(path, &std::env::temp_dir())
}

fn retire_in(path: &Path, temp: &Path) -> std::io::Result<()> {
    use std::{fs, io, os::windows::fs::MetadataExt};
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let Some(dir) = path.parent() else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    let private = is_private_dir(dir, temp);
    if !private && !is_temp_root(dir, temp) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    for item in [dir, path] {
        match fs::symlink_metadata(item) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
            Ok(data) if data.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err(io::Error::from(io::ErrorKind::InvalidInput))
            }
            Ok(_) => (),
        }
    }
    fs::remove_file(path)?;
    if private {
        fs::remove_dir(dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_temp(temp: &Path, config: &Path) -> Result<PathBuf, String> {
        let exe = Path::new(r"C:\Program Files\WireGuard\wireguard.exe");
        owned_config(
            &[exe.into(), "/tunnelservice".into(), config.into()],
            "pmman-client",
            exe,
            temp,
        )
    }

    #[test]
    fn private_config_round_trips_through_windows_temp_dir() {
        let temp = std::env::temp_dir();
        let path = temp
            .join(format!("pmman-wg-{}", uuid::Uuid::new_v4()))
            .join("pmman-client.conf");
        assert!(check_temp(&temp, &path).is_ok());
    }

    #[test]
    fn trailing_temp_separator_preserves_both_layouts_but_not_siblings() {
        let temp = Path::new(r"C:\Users\Fixture Name\AppData\Local\Temp\");
        let base = Path::new(r"c:\USERS\Fixture Name\AppData\Local\TEMP");
        let leaf = format!(r"pmman-wg-{}\pmman-client.conf", uuid::Uuid::new_v4());
        assert!(check_temp(temp, &base.join(&leaf)).is_ok());
        assert!(check_temp(temp, &base.join("pmman-client.conf")).is_ok());
        assert!(check_temp(temp, &base.with_file_name("Temp2").join(&leaf)).is_err());
        assert!(check_temp(temp, &base.join(r"..\Other").join(&leaf)).is_err());
    }

    #[test]
    fn retire_removes_only_the_private_directory_and_preserves_the_temp_root() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("pmman-test-{}", uuid::Uuid::new_v4()));
        let temp = root.join("");
        let private = root.join(format!("pmman-wg-{}", uuid::Uuid::new_v4()));
        let config = private.join("pmman-client.conf");
        let legacy = root.join("pmman-client.conf");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&private).unwrap();
        fs::write(&config, b"fixture").unwrap();
        assert!(retire_in(&config, &root.join("other")).is_err());
        assert!(config.is_file());
        retire_in(&config, &temp).unwrap();
        assert!(!private.exists());
        retire_in(&config, &temp).unwrap();
        fs::write(&legacy, b"fixture").unwrap();
        retire_in(&legacy, &temp).unwrap();
        assert!(!legacy.exists());
        assert!(root.is_dir());
        fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn only_the_registered_client_config_identifies_an_owned_tunnel() {
        let temp = Path::new(r"C:\Users\Fixture\AppData\Local\Temp");
        let exe = Path::new(r"C:\Program Files\WireGuard\wireguard.exe");
        let name = "pmman-client";
        let private = temp
            .join(format!("pmman-wg-{}", uuid::Uuid::new_v4()))
            .join("pmman-client.conf");
        let inspect = |path: &Path| {
            owned_config(
                &[exe.into(), "/tunnelservice".into(), path.into()],
                name,
                exe,
                temp,
            )
        };
        assert_eq!(inspect(&private).unwrap(), private);
        assert!(inspect(&temp.join("pmman-client.conf")).is_ok());
        assert!(inspect(Path::new(r"C:\Users\Other\pmman-client.conf")).is_err());
        assert!(inspect(&temp.join(r"unrelated\pmman-client.conf")).is_err());
        assert!(inspect(&temp.join(r"pmman-wg-fixture\pmman-client.conf")).is_err());
        assert!(inspect(&private.with_file_name("different.conf")).is_err());
        assert!(owned_config(
            &[
                "other.exe".into(),
                "/tunnelservice".into(),
                private.clone().into()
            ],
            name,
            exe,
            temp
        )
        .is_err());
        assert!(owned_config(
            &[exe.into(), "/managerservice".into(), private.into()],
            name,
            exe,
            temp
        )
        .is_err());
    }
}
