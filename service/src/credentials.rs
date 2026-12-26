//! DPAPI and the owner-local login and preference files.
use super::*;

pub(super) fn login_state_path() -> PathBuf {
    env::var_os("PMMAN_AUTH_STATE_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(env::temp_dir)
                .join("Pmman Network")
                .join("login.json")
        })
}

#[cfg(windows)]
pub(super) fn protect_login_password(password: &str) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};

    let input = password.as_bytes();
    let input_len =
        u32::try_from(input.len()).map_err(|_| "登录凭据长度超出 Windows 限制".to_string())?;
    let input_blob = CRYPT_INTEGER_BLOB {
        cbData: input_len,
        pbData: input.as_ptr() as *mut u8,
    };
    let mut output_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let protected = unsafe {
        CryptProtectData(
            &input_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output_blob,
        )
    };
    if protected == 0 {
        return Err(format!(
            "Windows 凭据保护失败：{}",
            io::Error::last_os_error()
        ));
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(output_blob.pbData, output_blob.cbData as usize).to_vec()
    };
    unsafe {
        windows_sys::Win32::Foundation::LocalFree(output_blob.pbData.cast());
    }
    Ok(bytes)
}

#[cfg(not(windows))]
pub(super) fn protect_login_password(_password: &str) -> Result<Vec<u8>, String> {
    Err("登录凭据持久化仅支持 Windows DPAPI".into())
}

#[cfg(windows)]
pub(super) fn unprotect_login_password(encrypted: &[u8]) -> Result<String, String> {
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

    let input_len = u32::try_from(encrypted.len()).map_err(|_| "登录凭据长度无效".to_string())?;
    let input_blob = CRYPT_INTEGER_BLOB {
        cbData: input_len,
        pbData: encrypted.as_ptr() as *mut u8,
    };
    let mut output_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let unprotected = unsafe {
        CryptUnprotectData(
            &input_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output_blob,
        )
    };
    if unprotected == 0 {
        return Err(format!(
            "Windows 登录凭据已不可用：{}",
            io::Error::last_os_error()
        ));
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(output_blob.pbData, output_blob.cbData as usize).to_vec()
    };
    unsafe {
        windows_sys::Win32::Foundation::LocalFree(output_blob.pbData.cast());
    }
    String::from_utf8(bytes).map_err(|_| "Windows 登录凭据格式无效".into())
}

#[cfg(not(windows))]
pub(super) fn unprotect_login_password(_encrypted: &[u8]) -> Result<String, String> {
    Err("登录凭据持久化仅支持 Windows DPAPI".into())
}

pub(super) fn save_login_credentials(session: &AuthSession, password: &str) -> Result<(), String> {
    let record = LoginBinding {
        control_plane: control_plane_url()?,
        user_id: session.user_id.clone(),
        username: session.username.clone(),
        password: password.to_owned(),
    };
    let text = serde_json::to_string(&record).map_err(|_| "编码登录状态失败")?;
    let value = StoredLogin {
        encrypted_login: protect_login_password(&text)?,
    };
    let bytes = serde_json::to_vec(&value).map_err(|_| "编码登录状态失败")?;
    atomic_write_file(&login_state_path(), &bytes).map_err(|e| format!("保存登录状态失败：{e}"))
}

fn decode_record(text: &str, expected_origin: &str) -> Result<LoginBinding, String> {
    let record: LoginBinding =
        serde_json::from_str(text).map_err(|_| "旧版登录状态无法验证来源，请重新登录")?;
    if record.control_plane != expected_origin
        || record.username.is_empty()
        || record.user_id.is_empty()
        || record.password.is_empty()
    {
        return Err("主控地址或账户已变更，请重新登录".into());
    }
    Ok(record)
}

pub(super) fn load_login_credentials() -> Result<Option<LoginBinding>, String> {
    let path = login_state_path();
    let data = match fs::read(path) {
        Ok(data) if data.len() <= 128 * 1024 => data,
        Ok(_) => return Err("本机登录状态过大，请重新登录".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("读取登录状态失败：{e}")),
    };
    let stored: StoredLogin =
        serde_json::from_slice(&data).map_err(|_| "旧版登录状态无法验证来源，请重新登录")?;
    let text = unprotect_login_password(&stored.encrypted_login)?;
    decode_record(&text, &control_plane_url()?).map(Some)
}

pub(super) fn clear_login_credentials() -> Result<(), String> {
    match fs::remove_file(login_state_path()) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("清除登录状态失败：{error}")),
    }
}

pub(super) fn preference_path() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join("Pmman Network")
        .join("preferences.json")
}
pub(super) fn load_p2p_preference() -> bool {
    fs::read(preference_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|v| v.get("p2pEnabled").and_then(|v| v.as_bool()))
        .unwrap_or(true)
}
pub(super) fn save_p2p_preference(enabled: bool) -> Result<(), String> {
    let path = preference_path();
    fs::create_dir_all(path.parent().unwrap()).map_err(|e| format!("保存 P2P 偏好失败：{e}"))?;
    fs::write(
        path,
        serde_json::to_vec(&serde_json::json!({"p2pEnabled":enabled})).unwrap(),
    )
    .map_err(|e| format!("保存 P2P 偏好失败：{e}"))
}

pub(super) fn atomic_write_file(path: &PathBuf, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let file_name = path
        .file_name()
        .ok_or_else(|| "更新文件路径缺少文件名".to_string())?
        .to_string_lossy();
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let temporary = parent.join(format!(".{}.tmp-{}", file_name, uuid::Uuid::new_v4()));
    let result = (|| -> Result<(), String> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);
        fs::rename(&temporary, path).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_replay_credentials_to_another_origin_or_from_legacy_files() {
        let origin = "https://master.test";
        let json=serde_json::json!({"control_plane":origin,"username":"owner","user_id":"old","password":"fixture"}).to_string();
        assert!(decode_record(&json, origin).is_ok());
        assert!(decode_record(&json, "https://other.test").is_err());
        assert!(decode_record("legacy", origin).is_err());
        assert!(serde_json::from_str::<StoredLogin>(
            r#"{"username":"old","encrypted_password":[1]}"#
        )
        .is_err());
    }
    #[cfg(windows)]
    #[test]
    fn dpapi_round_trip_encrypts_the_complete_binding_in_memory() {
        let text=serde_json::json!({"control_plane":"https://master.test","username":"owner","user_id":"id","password":"  合成口令  "}).to_string();
        let blob = protect_login_password(&text).unwrap();
        assert!(!blob.windows(5).any(|w| w == b"owner"));
        let round_trip = unprotect_login_password(&blob).unwrap();
        let data = decode_record(&round_trip, "https://master.test").unwrap();
        assert_eq!(data.user_id, "id");
        assert_eq!(data.password, "  合成口令  ");
    }
}
