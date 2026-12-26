//! Signed Windows client releases and atomic channel publication.
use super::*;

#[derive(Serialize, Deserialize)]
pub(super) struct ClientReleaseResponse {
    pub(super) available: bool,
    pub(super) manifest: Option<ClientReleaseManifest>,
    pub(super) download: Option<String>,
}

#[derive(Deserialize, Default)]
pub(super) struct ClientReleaseQuery {
    pub(super) platform: Option<String>,
    pub(super) arch: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AdminClientRelease {
    #[serde(flatten)]
    pub(super) manifest: ClientReleaseManifest,
    pub(super) active: bool,
}

pub(super) struct UploadedClientRelease {
    pub(super) channel: String,
    pub(super) version: String,
    pub(super) min_supported_version: String,
    pub(super) mandatory_after: Option<String>,
    pub(super) release_notes: Vec<String>,
    pub(super) package_name: Option<String>,
    pub(super) package: Option<Vec<u8>>,
}

fn validate_client_release_file_name(value: &str) -> bool {
    let path = std::path::Path::new(value);
    !value.is_empty()
        && value.len() <= 240
        && !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/'))
}

fn validate_upload_name(name: Option<&str>) -> Result<(), &'static str> {
    let name = name.ok_or("安装包文件名缺失")?;
    let lower = name.to_ascii_lowercase();
    if lower.ends_with("-setup.exe") || lower.ends_with("_setup.exe") || lower == "setup.exe" {
        return Err("请选择轻量更新包，不能发布首次安装包");
    }
    if !lower.ends_with(".exe")
        || !validate_client_release_file_name(name)
        || name.contains(['/', '\\'])
    {
        return Err("安装包必须是安全的 .exe 文件名");
    }
    Ok(())
}

fn validate_client_release_channel(value: &str) -> Result<(), String> {
    if matches!(value, "stable" | "beta") {
        Ok(())
    } else {
        Err("客户端发布渠道无效".into())
    }
}

fn validate_client_release_version(value: &str) -> Result<semver::Version, String> {
    semver::Version::parse(value).map_err(|_| "客户端发布版本无效".into())
}

fn current_client_release(
    state: &AppState,
    channel: &str,
) -> Result<Option<ClientReleaseManifest>, String> {
    validate_client_release_channel(channel)?;
    let Some(directory) = &state.client_release_dir else {
        return Ok(None);
    };
    let manifest_path = directory.join(channel).join("manifest.json");
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let release: ClientReleaseManifest = serde_json::from_slice(
        &fs::read(&manifest_path).map_err(|error| format!("无法读取客户端发布清单：{error}"))?,
    )
    .map_err(|error| format!("客户端发布清单格式错误：{error}"))?;
    release.validate(channel)?;
    #[cfg(not(test))]
    release.verify(
        include_str!("../../config/client-update-public-key.txt"),
        channel,
    )?;
    if release.product != "pmman-network-client"
        || release.channel != channel
        || release.version.is_empty()
        || release.min_supported_version.is_empty()
        || release.sha256.len() != 64
        || !release.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !validate_client_release_file_name(&release.installer_file)
    {
        return Err("客户端发布清单包含无效版本、渠道、摘要或文件名".into());
    }
    verify_release_file(state, &release)?;
    Ok(Some(release))
}

pub(super) fn release_error(
    status: StatusCode,
    error: impl Into<String>,
) -> (StatusCode, Json<ErrorResponse>) {
    (
        status,
        Json(ErrorResponse {
            error: error.into(),
        }),
    )
}

fn client_release_path(
    state: &AppState,
    channel: &str,
    manifest: &ClientReleaseManifest,
) -> Result<PathBuf, String> {
    let directory = state
        .client_release_dir
        .as_ref()
        .ok_or_else(|| "主控尚未配置客户端发布目录".to_string())?;
    if manifest.channel != channel || !validate_client_release_file_name(&manifest.installer_file) {
        return Err("客户端发布清单文件路径无效".into());
    }
    Ok(directory.join(channel).join(&manifest.installer_file))
}

fn verify_release_file(state: &AppState, manifest: &ClientReleaseManifest) -> Result<(), String> {
    manifest.validate(&manifest.channel)?;
    #[cfg(not(test))]
    manifest.verify(
        include_str!("../../config/client-update-public-key.txt"),
        &manifest.channel,
    )?;
    let path = client_release_path(state, &manifest.channel, manifest)?;
    verified_installer(&path, manifest).map(drop)
}

fn verified_installer(
    path: &std::path::Path,
    manifest: &ClientReleaseManifest,
) -> Result<fs::File, String> {
    use std::io::{Read, Seek};
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == manifest.size) {
        return Err("客户端安装包大小与发布清单不一致".into());
    }
    let mut file = fs::File::open(path).map_err(|_| "无法打开客户端安装包")?;
    let metadata = file.metadata().map_err(|_| "无法读取客户端安装包元数据")?;
    if metadata.len() != manifest.size {
        return Err("客户端安装包已变更".into());
    }
    // Cache only a verified immutable file identity. ctime changes even if
    // an editor restores the original mtime. Never trust a path alone.
    #[cfg(unix)]
    let cached = {
        use std::os::unix::fs::MetadataExt;
        type Identity = (u64, u64, i64, i64, u64, String);
        static VALID: OnceLock<Mutex<HashMap<PathBuf, Identity>>> = OnceLock::new();
        let key = (
            metadata.dev(),
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec(),
            metadata.len(),
            manifest.sha256.clone(),
        );
        let cache = VALID.get_or_init(|| Mutex::new(HashMap::new()));
        if cache.lock().map_err(|_| "发布摘要缓存不可用")?.get(path) == Some(&key) {
            return Ok(file);
        }
        (cache, key)
    };
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|_| "客户端安装包读取失败")?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    if !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&manifest.sha256) {
        return Err("客户端安装包 SHA-256 与发布清单不一致".into());
    }
    file.rewind().map_err(|_| "无法读取客户端安装包")?;
    #[cfg(unix)]
    {
        let mut cache = cached.0.lock().map_err(|_| "发布摘要缓存不可用")?;
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(path.to_owned(), cached.1);
    }
    Ok(file)
}

fn read_client_release_manifests(
    state: &AppState,
    channel: &str,
) -> Result<Vec<ClientReleaseManifest>, String> {
    validate_client_release_channel(channel)?;
    let Some(directory) = &state.client_release_dir else {
        return Ok(Vec::new());
    };
    let channel_dir = directory.join(channel);
    let mut releases = Vec::new();
    if channel_dir
        .try_exists()
        .map_err(|_| "读取客户端发布目录失败")?
    {
        for entry in fs::read_dir(&channel_dir).map_err(|_| "读取客户端发布目录失败")? {
            let entry = entry.map_err(|_| "读取发布条目失败")?;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                continue;
            }
            let path = entry.path().join("manifest.json");
            let bytes = match fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err("无法读取版本清单".into()),
            };
            let manifest: ClientReleaseManifest =
                serde_json::from_slice(&bytes).map_err(|_| "版本清单格式错误")?;
            if manifest.channel != channel || entry.file_name() != manifest.version.as_str() {
                return Err("安装包清单与目录不匹配".into());
            }
            verify_release_file(state, &manifest)?;
            releases.push(manifest);
        }
    }
    // Keep compatibility with the first publication format, which only had a
    // channel-level manifest. New writes always create the version manifest.
    if let Some(manifest) = current_client_release(state, channel)? {
        if !releases.iter().any(|item| item.version == manifest.version) {
            releases.push(manifest);
        }
    }
    releases.sort_by(|left, right| {
        semver::Version::parse(&right.version)
            .ok()
            .cmp(&semver::Version::parse(&left.version).ok())
    });
    Ok(releases)
}

fn refresh_client_release_pointer(state: &AppState, channel: &str) -> Result<(), String> {
    let Some(directory) = &state.client_release_dir else {
        return Ok(());
    };
    let pointer = directory.join(channel).join("manifest.json");
    let releases = read_client_release_manifests(state, channel)?;
    write_client_release_pointer(&pointer, releases.first())
}

fn write_client_release_pointer(
    pointer: &PathBuf,
    latest: Option<&ClientReleaseManifest>,
) -> Result<(), String> {
    if let Some(latest) = latest {
        let bytes = serde_json::to_vec_pretty(latest).map_err(|error| error.to_string())?;
        atomic_write(pointer, &bytes, false)?;
    } else if pointer.is_file() {
        fs::remove_file(pointer).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn sign_client_release(
    state: &AppState,
    mut manifest: ClientReleaseManifest,
) -> Result<ClientReleaseManifest, String> {
    let key = state
        .client_release_private_key
        .as_deref()
        .ok_or_else(|| "主控未配置客户端发布签名私钥".to_string())?;
    manifest.signature = STANDARD.encode(key.sign(&manifest.signing_bytes()?).to_bytes());
    manifest.verify(
        include_str!("../../config/client-update-public-key.txt"),
        &manifest.channel,
    )?;
    Ok(manifest)
}

pub(super) async fn parse_client_release_upload(
    mut multipart: Multipart,
) -> Result<UploadedClientRelease, (StatusCode, Json<ErrorResponse>)> {
    let mut channel = "stable".to_string();
    let mut version = None;
    let mut minimum = "0.0.1-alpha".to_string();
    let mut mandatory_after = None;
    let mut release_notes = Vec::new();
    let mut package_name = None;
    let mut package = None;
    while let Some(field) = multipart.next_field().await.map_err(|error| {
        release_error(
            StatusCode::BAD_REQUEST,
            format!("读取发布表单失败：{error}"),
        )
    })? {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "channel" => {
                channel = field
                    .text()
                    .await
                    .map_err(|error| {
                        release_error(StatusCode::BAD_REQUEST, format!("渠道字段无效：{error}"))
                    })?
                    .trim()
                    .to_string()
            }
            "version" => {
                version = Some(
                    field
                        .text()
                        .await
                        .map_err(|error| {
                            release_error(StatusCode::BAD_REQUEST, format!("版本字段无效：{error}"))
                        })?
                        .trim()
                        .to_string(),
                )
            }
            "minSupportedVersion" | "min_supported_version" => {
                minimum = field
                    .text()
                    .await
                    .map_err(|error| {
                        release_error(
                            StatusCode::BAD_REQUEST,
                            format!("最低版本字段无效：{error}"),
                        )
                    })?
                    .trim()
                    .to_string()
            }
            "mandatoryAfter" | "mandatory_after" => {
                let value = field.text().await.map_err(|error| {
                    release_error(
                        StatusCode::BAD_REQUEST,
                        format!("强制更新时间字段无效：{error}"),
                    )
                })?;
                mandatory_after = (!value.trim().is_empty()).then(|| value.trim().to_string());
            }
            "releaseNotes" | "release_notes" => {
                let value = field.text().await.map_err(|error| {
                    release_error(
                        StatusCode::BAD_REQUEST,
                        format!("更新日志字段无效：{error}"),
                    )
                })?;
                release_notes = serde_json::from_str(&value).unwrap_or_else(|_| {
                    value
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty())
                        .map(str::to_string)
                        .collect()
                });
            }
            "package" | "installer" => {
                if package.is_some() {
                    return Err(release_error(
                        StatusCode::BAD_REQUEST,
                        "一次只能上传一个安装包",
                    ));
                }
                package_name = field.file_name().map(str::to_string);
                let bytes = field.bytes().await.map_err(|error| {
                    release_error(StatusCode::BAD_REQUEST, format!("读取安装包失败：{error}"))
                })?;
                if bytes.len() > 64 * 1024 * 1024 {
                    return Err(release_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "安装包不能超过 64 MiB",
                    ));
                }
                package = Some(bytes.to_vec());
            }
            _ => {}
        }
    }
    Ok(UploadedClientRelease {
        channel,
        version: version.ok_or_else(|| release_error(StatusCode::BAD_REQUEST, "缺少版本号"))?,
        min_supported_version: minimum,
        mandatory_after,
        release_notes,
        package_name,
        package,
    })
}

fn validate_release_input(input: &UploadedClientRelease) -> Result<semver::Version, String> {
    if let Some(package) = &input.package {
        if package.is_empty() {
            return Err("上传的安装包不能为空".into());
        }
        validate_upload_name(input.package_name.as_deref())?;
    }
    if !matches!(input.channel.as_str(), "stable" | "beta") {
        return Err("发布渠道必须是 stable 或 beta".into());
    }
    let version = semver::Version::parse(&input.version)
        .map_err(|_| "版本号必须是有效的 SemVer，例如 0.3.0")?;
    let minimum = semver::Version::parse(&input.min_supported_version)
        .map_err(|_| "最低支持版本必须是有效的 SemVer")?;
    if minimum > version {
        return Err("最低支持版本不能高于发布版本".into());
    }
    if let Some(value) = &input.mandatory_after {
        DateTime::parse_from_rfc3339(value).map_err(|_| "强制更新时间必须是 RFC3339 时间")?;
    }
    if input.release_notes.len() > 50
        || input
            .release_notes
            .iter()
            .any(|note| note.len() > 500 || note.chars().any(char::is_control))
    {
        return Err("更新日志最多 50 条，每条不超过 500 字符".into());
    }
    Ok(version)
}

/// Before the first version-directory mutation, preserve a verified legacy
/// channel-only manifest so it remains eligible for sorting and rollback.
fn preserve_channel_manifest(state: &AppState, channel: &str) -> Result<(), String> {
    let Some(manifest) = current_client_release(state, channel)? else {
        return Ok(());
    };
    validate_client_release_version(&manifest.version)?;
    let root = state
        .client_release_dir
        .as_ref()
        .ok_or("客户端发布目录缺失")?;
    let path = root
        .join(channel)
        .join(&manifest.version)
        .join("manifest.json");
    if !path.try_exists().map_err(|_| "检查历史发布清单失败")? {
        let bytes = serde_json::to_vec_pretty(&manifest).map_err(|_| "编码历史发布清单失败")?;
        atomic_write(&path, &bytes, false)?;
    }
    Ok(())
}

fn write_client_release(
    state: &AppState,
    manifest: &ClientReleaseManifest,
    package: Option<&[u8]>,
) -> Result<(), String> {
    preserve_channel_manifest(state, &manifest.channel)?;
    let directory = state
        .client_release_dir
        .as_ref()
        .ok_or_else(|| "主控尚未配置客户端发布目录".to_string())?
        .join(&manifest.channel);
    let release_dir = directory.join(&manifest.version);
    fs::create_dir_all(&release_dir).map_err(|error| error.to_string())?;
    if let Some(bytes) = package {
        let path = client_release_path(state, &manifest.channel, manifest)?;
        // The package name includes its digest, so editing a release never
        // overwrites the package referenced by the currently published
        // manifest.  Unreferenced old packages are harmless and can be
        // garbage-collected independently after a successful publication.
        atomic_write(&path, bytes, false)?;
    }
    let manifest_path = release_dir.join("manifest.json");
    let pointer = directory.join("manifest.json");
    let old_manifest = snapshot_file(&manifest_path)?;
    let old_pointer = snapshot_file(&pointer)?;
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|_| "发布清单编码失败")?;
    let result = (|| {
        atomic_write(&manifest_path, &bytes, false)?;
        refresh_client_release_pointer(state, &manifest.channel)?;
        if let Some(database) = &state.database {
            let key = format!("client_release:{}:{}", manifest.channel, manifest.version);
            let payload = serde_json::to_string(manifest).map_err(|_| "发布清单编码失败")?;
            database.put_document(&key, &payload)?;
        }
        Ok(())
    })();
    if result.is_err() {
        restore_file(&pointer, old_pointer)?;
        restore_file(&manifest_path, old_manifest)?;
    }
    result
}

fn snapshot_file(path: &std::path::Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("无法读取原始发布清单".into()),
    }
}

fn restore_file(path: &PathBuf, old: Option<Vec<u8>>) -> Result<(), String> {
    match old {
        Some(bytes) => atomic_write(path, &bytes, false),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("恢复发布清单失败".into()),
        },
    }
}

pub(super) async fn list_admin_client_releases(
    State(state): State<AppState>,
    Path(channel): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<AdminClientRelease>>, (StatusCode, Json<ErrorResponse>)> {
    let _guard = client_release_mutation_lock()
        .lock()
        .map_err(|_| release_error(StatusCode::SERVICE_UNAVAILABLE, "发布锁不可用"))?;
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let active = current_client_release(&state, &channel)
        .map_err(|error| release_error(StatusCode::SERVICE_UNAVAILABLE, error))?
        .map(|release| release.version);
    let releases = read_client_release_manifests(&state, &channel)
        .map_err(|error| release_error(StatusCode::SERVICE_UNAVAILABLE, error))?;
    Ok(Json(
        releases
            .into_iter()
            .map(|manifest| AdminClientRelease {
                active: active.as_deref() == Some(&manifest.version),
                manifest,
            })
            .collect(),
    ))
}

pub(super) async fn create_admin_client_release(
    State(state): State<AppState>,
    Path(channel): Path<String>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Result<Json<AdminClientRelease>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let mut input = parse_client_release_upload(multipart).await?;
    let _guard = client_release_mutation_lock()
        .lock()
        .map_err(|_| release_error(StatusCode::SERVICE_UNAVAILABLE, "发布锁不可用"))?;
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    input.channel = channel;
    let version = validate_release_input(&input)
        .map_err(|error| release_error(StatusCode::BAD_REQUEST, error))?;
    let package = input
        .package
        .as_deref()
        .ok_or_else(|| release_error(StatusCode::BAD_REQUEST, "创建版本必须上传 .exe 安装包"))?;
    installer::validate(package, &input.version)
        .map_err(|error| release_error(StatusCode::BAD_REQUEST, error))?;
    let channel_dir = state
        .client_release_dir
        .as_ref()
        .ok_or_else(|| {
            release_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "主控尚未配置客户端发布目录",
            )
        })?
        .join(&input.channel);
    preserve_channel_manifest(&state, &input.channel).map_err(server_error)?;
    if channel_dir
        .join(version.to_string())
        .join("manifest.json")
        .is_file()
    {
        return Err(release_error(StatusCode::CONFLICT, "该版本已经存在"));
    }
    let sha256 = format!("{:x}", Sha256::digest(package));
    let manifest = ClientReleaseManifest {
        product: "pmman-network-client".into(),
        channel: input.channel.clone(),
        platform: "windows".into(),
        arch: "x64".into(),
        version: version.to_string(),
        min_supported_version: input.min_supported_version,
        mandatory_after: input.mandatory_after,
        installer_file: format!("{version}/pmman-network-{sha256}.exe"),
        size: package.len() as u64,
        sha256,
        signature: String::new(),
        published_at: Utc::now().to_rfc3339(),
        release_notes: input.release_notes,
    };
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let manifest = sign_client_release(&state, manifest)
        .map_err(|error| release_error(StatusCode::SERVICE_UNAVAILABLE, error))?;
    write_client_release(&state, &manifest, Some(package))
        .map_err(|error| release_error(StatusCode::BAD_GATEWAY, error))?;
    let active = current_client_release(&state, &manifest.channel)
        .map_err(|error| release_error(StatusCode::SERVICE_UNAVAILABLE, error))?
        .is_some_and(|release| release.version == manifest.version);
    Ok(Json(AdminClientRelease { manifest, active }))
}

/// Signature is the immutable generation identifier of a signed manifest.
/// Recheck under the same mutex as edit/delete to avoid a read/write race.
fn check_manifest_generation(
    headers: &HeaderMap,
    signature: &str,
) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    let mut values = headers.get_all(header::IF_MATCH).iter();
    let Some(condition) = values.next() else {
        return Ok(());
    };
    let expected = format!("\"{signature}\"");
    if values.next().is_some() || !(condition == "*" || condition.as_bytes() == expected.as_bytes())
    {
        return Err(release_error(
            StatusCode::PRECONDITION_FAILED,
            "版本清单已变化，请刷新后重试",
        ));
    }
    Ok(())
}

pub(super) async fn edit_admin_client_release(
    State(state): State<AppState>,
    Path((channel, version)): Path<(String, String)>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Result<Json<AdminClientRelease>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let mut input = parse_client_release_upload(multipart).await?;
    let _guard = client_release_mutation_lock()
        .lock()
        .map_err(|_| release_error(StatusCode::SERVICE_UNAVAILABLE, "发布锁不可用"))?;
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let old = read_client_release_manifests(&state, &channel)
        .map_err(|error| release_error(StatusCode::SERVICE_UNAVAILABLE, error))?
        .into_iter()
        .find(|release| release.version == version)
        .ok_or_else(|| release_error(StatusCode::NOT_FOUND, "发布版本不存在"))?;
    check_manifest_generation(&headers, &old.signature)?;
    input.channel = channel.clone();
    input.version = version.clone();
    let _ = validate_release_input(&input)
        .map_err(|error| release_error(StatusCode::BAD_REQUEST, error))?;
    let package = input.package.as_deref();
    let previous;
    let payload = if let Some(bytes) = package {
        bytes
    } else {
        let path = client_release_path(&state, &channel, &old).map_err(server_error)?;
        previous = fs::read(path)
            .map_err(|_| release_error(StatusCode::SERVICE_UNAVAILABLE, "原安装包不可读取"))?;
        &previous
    };
    installer::validate(payload, &version)
        .map_err(|error| release_error(StatusCode::BAD_REQUEST, error))?;
    let (installer_file, sha256) = if let Some(bytes) = package {
        let sha256 = format!("{:x}", Sha256::digest(bytes));
        (format!("{version}/pmman-network-{sha256}.exe"), sha256)
    } else {
        (old.installer_file, old.sha256)
    };
    let manifest = ClientReleaseManifest {
        product: old.product,
        channel: channel.clone(),
        platform: old.platform,
        arch: old.arch,
        version: version.clone(),
        min_supported_version: input.min_supported_version,
        mandatory_after: input.mandatory_after,
        installer_file,
        size: package.map(|bytes| bytes.len() as u64).unwrap_or(old.size),
        sha256,
        signature: String::new(),
        published_at: old.published_at,
        release_notes: input.release_notes,
    };
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let manifest = sign_client_release(&state, manifest)
        .map_err(|error| release_error(StatusCode::SERVICE_UNAVAILABLE, error))?;
    write_client_release(&state, &manifest, package)
        .map_err(|error| release_error(StatusCode::BAD_GATEWAY, error))?;
    Ok(Json(AdminClientRelease {
        active: current_client_release(&state, &channel)
            .map_err(|error| release_error(StatusCode::SERVICE_UNAVAILABLE, error))?
            .is_some_and(|release| release.version == version),
        manifest,
    }))
}

pub(super) async fn delete_admin_client_release(
    State(state): State<AppState>,
    Path((channel, version)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let _guard = client_release_mutation_lock()
        .lock()
        .map_err(|_| release_error(StatusCode::SERVICE_UNAVAILABLE, "客户端发布锁已损坏"))?;
    validate_client_release_channel(&channel)
        .and_then(|_| validate_client_release_version(&version).map(|_| ()))
        .map_err(|error| release_error(StatusCode::BAD_REQUEST, error))?;
    let directory = state
        .client_release_dir
        .as_ref()
        .ok_or_else(|| {
            release_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "主控尚未配置客户端发布目录",
            )
        })?
        .join(&channel);
    let target = directory.join(&version);
    if !target.is_dir() {
        return Err(release_error(StatusCode::NOT_FOUND, "发布版本不存在"));
    }
    let active = current_client_release(&state, &channel)
        .map_err(|error| release_error(StatusCode::SERVICE_UNAVAILABLE, error))?;
    let releases = read_client_release_manifests(&state, &channel)
        .map_err(|error| release_error(StatusCode::SERVICE_UNAVAILABLE, error))?;
    let target_manifest = releases
        .iter()
        .find(|item| item.version == version)
        .ok_or_else(|| release_error(StatusCode::NOT_FOUND, "发布版本不存在"))?;
    check_manifest_generation(&headers, &target_manifest.signature)?;
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let replacement = releases
        .iter()
        .filter(|release| release.version != version)
        .collect::<Vec<_>>();
    let deleting_active = active
        .as_ref()
        .is_some_and(|release| release.version == version);
    if deleting_active && replacement.is_empty() {
        return Err(release_error(
            StatusCode::CONFLICT,
            "不能删除渠道唯一的当前客户端版本，请先发布替代版本",
        ));
    }
    let pointer = directory.join("manifest.json");
    let old_pointer = snapshot_file(&pointer).map_err(server_error)?;
    let archive = directory.join(format!(".removing-{}", Uuid::new_v4()));
    if deleting_active {
        write_client_release_pointer(&pointer, replacement.first().copied())
            .map_err(server_error)?;
    }
    if fs::rename(&target, &archive).is_err() {
        restore_file(&pointer, old_pointer).map_err(server_error)?;
        return Err(server_error("无法移除发布版本".into()));
    }
    if let Some(database) = &state.database {
        let key = format!("client_release:{channel}:{version}");
        if database.delete_document(&key).is_err() {
            fs::rename(&archive, &target).map_err(|_| server_error("恢复原发布版本失败".into()))?;
            restore_file(&pointer, old_pointer).map_err(server_error)?;
            return Err(release_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "数据库不可用，已恢复发布版本",
            ));
        }
    }
    if fs::remove_dir_all(&archive).is_err() {
        eprintln!(
            "{}",
            serde_json::json!({"event":"release_archive_cleanup_failed"})
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn client_release_latest(
    State(state): State<AppState>,
    Path(channel): Path<String>,
    Query(query): Query<ClientReleaseQuery>,
) -> Result<Json<ClientReleaseResponse>, StatusCode> {
    let _guard = client_release_mutation_lock()
        .lock()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if query
        .platform
        .as_deref()
        .is_some_and(|value| value != "windows")
        || query.arch.as_deref().is_some_and(|value| value != "x64")
    {
        return Ok(Json(ClientReleaseResponse {
            available: false,
            manifest: None,
            download: None,
        }));
    }
    let release =
        current_client_release(&state, &channel).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let download = release.as_ref().map(|release| {
        format!(
            "/v1/client/releases/{}/{}/download",
            channel, release.version
        )
    });
    Ok(Json(ClientReleaseResponse {
        available: release.is_some(),
        manifest: release,
        download,
    }))
}

pub(super) async fn client_release_download(
    State(state): State<AppState>,
    Path((channel, version)): Path<(String, String)>,
) -> Result<Response, StatusCode> {
    let _guard = client_release_mutation_lock()
        .lock()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let release = current_client_release(&state, &channel)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if release.version != version {
        return Err(StatusCode::NOT_FOUND);
    }
    let directory = state
        .client_release_dir
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let file = verified_installer(
        &directory.join(&channel).join(&release.installer_file),
        &release,
    )
    .map(tokio::fs::File::from_std)
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, release.size)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ETAG, format!("\"{}\"", release.sha256))
        .header("x-pmman-client-version", release.version)
        .header("x-pmman-client-sha256", release.sha256)
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(file)))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_setup_names_before_renaming_an_uploaded_executable() {
        for name in [
            "Pmman Network_0.2.0-alpha_no-webview2_x64-setup.exe",
            "Pmman_Network_0.1.25-alpha_x64-SETUP.EXE",
            "installer_setup.exe",
            "setup.exe",
        ] {
            assert!(validate_upload_name(Some(name))
                .unwrap_err()
                .contains("轻量更新包"));
        }
        for name in [
            None,
            Some(""),
            Some("../a.exe"),
            Some("a\\b.exe"),
            Some("a.zip"),
        ] {
            assert!(validate_upload_name(name).is_err());
        }
        for name in [
            "Pmman-Network-0.1.25-alpha-x64-update.exe",
            "pmman-network-update.exe",
        ] {
            assert!(validate_upload_name(Some(name)).is_ok());
        }
    }

    #[test]
    fn published_manifest_generation_stops_stale_deletes_and_edits() {
        let mut headers = HeaderMap::new();
        assert!(check_manifest_generation(&headers, "signature").is_ok());
        headers.insert(header::IF_MATCH, "\"signature\"".parse().unwrap());
        assert!(check_manifest_generation(&headers, "signature").is_ok());
        assert_eq!(
            check_manifest_generation(&headers, "newer").unwrap_err().0,
            StatusCode::PRECONDITION_FAILED
        );
        headers.append(header::IF_MATCH, "*".parse().unwrap());
        assert_eq!(
            check_manifest_generation(&headers, "signature")
                .unwrap_err()
                .0,
            StatusCode::PRECONDITION_FAILED
        );
    }

    #[test]
    fn legacy_pointer_survives_a_lower_version_and_remains_a_rollback_candidate() {
        let mut state = crate::tests::test_state();
        let root = env::temp_dir().join(format!("pmman-release-history-{}", Uuid::new_v4()));
        let channel = root.join("stable");
        let payload = b"fixture-update";
        state.client_release_dir = Some(root.clone());
        let release = |version: &str| ClientReleaseManifest {
            product: "pmman-network-client".into(),
            channel: "stable".into(),
            platform: "windows".into(),
            arch: "x64".into(),
            version: version.into(),
            min_supported_version: "0.0.1-alpha".into(),
            mandatory_after: None,
            installer_file: format!("{version}/installer.exe"),
            size: payload.len() as u64,
            sha256: format!("{:x}", Sha256::digest(payload)),
            signature: "fixture".into(),
            published_at: Utc::now().to_rfc3339(),
            release_notes: Vec::new(),
        };
        let old = release("1.0.0");
        fs::create_dir_all(channel.join(&old.version)).unwrap();
        fs::write(channel.join(&old.installer_file), payload).unwrap();
        fs::write(
            channel.join("manifest.json"),
            serde_json::to_vec(&old).unwrap(),
        )
        .unwrap();
        write_client_release(&state, &release("0.9.0"), Some(payload)).unwrap();
        assert!(channel.join("1.0.0/manifest.json").is_file());
        assert_eq!(
            current_client_release(&state, "stable")
                .unwrap()
                .unwrap()
                .version,
            "1.0.0"
        );
        write_client_release(&state, &release("1.1.0"), Some(payload)).unwrap();
        let versions = read_client_release_manifests(&state, "stable")
            .unwrap()
            .into_iter()
            .map(|r| r.version)
            .collect::<Vec<_>>();
        assert_eq!(versions, ["1.1.0", "1.0.0", "0.9.0"]);
        fs::remove_dir_all(root).unwrap();
    }
}
