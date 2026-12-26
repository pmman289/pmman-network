//! Node binaries and managed DNS assets. Downloads require a bound identity.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NodeRelease {
    pub(super) version: String,
    pub(super) file_name: String,
    pub(super) sha256: String,
    pub(super) size: u64,
    pub(super) published_at: DateTime<Utc>,
}

fn validate_release_file_name(value: &str) -> bool {
    value.len() <= 160
        && value.starts_with("pmman-node-")
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

pub(super) fn current_node_release(state: &AppState) -> Result<Option<NodeRelease>, String> {
    let Some(directory) = &state.node_resource_dir else {
        return Ok(None);
    };
    let manifest_path = directory.join("manifest.json");
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let release: NodeRelease = serde_json::from_slice(
        &fs::read(&manifest_path).map_err(|error| format!("无法读取节点资源清单：{error}"))?,
    )
    .map_err(|error| format!("节点资源清单格式错误：{error}"))?;
    if release.version.is_empty()
        || release.version.len() > 128
        || release.version.chars().any(char::is_control)
        || release.size == 0
        || release.size > 256 * 1024 * 1024
        || release.sha256.len() != 64
        || !release.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !validate_release_file_name(&release.file_name)
    {
        return Err("节点资源清单包含无效版本或文件名".into());
    }
    let resource_path = directory.join(&release.file_name);
    let metadata =
        fs::metadata(&resource_path).map_err(|error| format!("节点资源文件不可用：{error}"))?;
    if !metadata.is_file() || metadata.len() != release.size {
        return Err("节点资源文件大小与清单不一致".into());
    }
    Ok(Some(release))
}

#[derive(Deserialize, Default)]
pub(super) struct NodeResourceQuery {
    pub(super) version: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct GeositeManifest {
    pub(super) version: String,
    pub(super) file_name: String,
    pub(super) sha256: String,
    pub(super) size: u64,
    pub(super) domestic: String,
    pub(super) foreign: String,
}

pub(super) fn current_geosite(
    state: &AppState,
) -> Result<Option<(GeositeManifest, PathBuf)>, String> {
    let Some(directory) = &state.geosite_dir else {
        return Ok(None);
    };
    let manifest_path = directory.join("manifest.json");
    if !manifest_path.is_file() {
        return Ok(None);
    }
    // A heartbeat must not hash/decode a multi-megabyte file every second.
    type Cached = (
        std::time::SystemTime,
        std::time::SystemTime,
        GeositeManifest,
        PathBuf,
    );
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| "geosite cache poisoned")?;
    let manifest_time = fs::metadata(&manifest_path)
        .and_then(|m| m.modified())
        .map_err(|error| error.to_string())?;
    if let Some((mt, ft, manifest, path)) = cache.get(directory) {
        if *mt == manifest_time
            && fs::metadata(path)
                .is_ok_and(|m| m.len() == manifest.size && m.modified().ok() == Some(*ft))
        {
            return Ok(Some((manifest.clone(), path.clone())));
        }
    }
    let manifest: GeositeManifest = serde_json::from_slice(
        &fs::read(&manifest_path).map_err(|error| format!("无法读取 geosite 清单：{error}"))?,
    )
    .map_err(|error| format!("geosite 清单格式错误：{error}"))?;
    if manifest.version.trim().is_empty()
        || manifest.file_name.is_empty()
        || matches!(manifest.file_name.as_str(), "." | "..")
        || manifest.file_name.contains(['/', '\\'])
        || manifest.sha256.len() != 64
        || !manifest.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || manifest.size == 0
        || manifest.size > pmman_protocol::geosite::MAX_FILE_SIZE as u64
        || manifest.domestic.trim().is_empty()
        || manifest.foreign.trim().is_empty()
    {
        return Err("geosite 清单包含无效字段".into());
    }
    let path = directory.join(&manifest.file_name);
    let metadata = fs::metadata(&path).map_err(|error| format!("geosite 文件不可用：{error}"))?;
    if !metadata.is_file() || metadata.len() != manifest.size {
        return Err("geosite 文件大小与清单不一致".into());
    }
    let bytes = fs::read(&path).map_err(|error| format!("无法读取 geosite 文件：{error}"))?;
    let actual = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if actual != manifest.sha256.to_ascii_lowercase() {
        return Err("geosite 文件 SHA-256 校验失败".into());
    }
    validate_geosite_categories(&bytes, &manifest.domestic, &manifest.foreign)?;
    cache.insert(
        directory.clone(),
        (
            manifest_time,
            metadata.modified().map_err(|error| error.to_string())?,
            manifest.clone(),
            path.clone(),
        ),
    );
    Ok(Some((manifest, path)))
}

fn validate_geosite_categories(bytes: &[u8], domestic: &str, foreign: &str) -> Result<(), String> {
    for value in [domestic, foreign] {
        let selectors: Vec<_> = value
            .split([',', ';', '\n'])
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .collect();
        if value.len() > 1024 || selectors.len() > 16 {
            return Err("geosite 分类最多 16 项，总长度最多 1024 字符".into());
        }
        pmman_protocol::geosite::rules(bytes, &selectors)?;
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GeositeInfo {
    #[serde(flatten)]
    pub(super) config: pmman_protocol::GeositeConfig,
    pub(super) categories: Vec<String>,
}

pub(super) async fn admin_geosite(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Option<GeositeInfo>>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let info = current_geosite(&state)
        .map_err(server_error)?
        .map(|(manifest, path)| -> Result<_, String> {
            Ok(GeositeInfo {
                config: geosite_config(&manifest),
                categories: pmman_protocol::geosite::categories(
                    &fs::read(path).map_err(|error| error.to_string())?,
                )?,
            })
        })
        .transpose()
        .map_err(server_error)?;
    Ok(Json(info))
}

pub(super) async fn save_admin_geosite(
    State(state): State<AppState>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<Option<GeositeInfo>>, (StatusCode, Json<ErrorResponse>)> {
    require_admin(&state, &headers).map_err(|status| release_error(status, "需要管理员权限"))?;
    let mut fields = HashMap::new();
    let mut package = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| release_error(StatusCode::BAD_REQUEST, error.to_string()))?
    {
        let name = field.name().unwrap_or_default().to_owned();
        if name == "file" {
            let bytes = field
                .bytes()
                .await
                .map_err(|error| release_error(StatusCode::BAD_REQUEST, error.to_string()))?;
            if bytes.len() > pmman_protocol::geosite::MAX_FILE_SIZE {
                return Err(release_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "geosite 文件最多 32 MiB",
                ));
            }
            package = Some(bytes.to_vec());
        } else if ["version", "domestic", "foreign"].contains(&name.as_str()) {
            fields.insert(
                name,
                field
                    .text()
                    .await
                    .map_err(|error| release_error(StatusCode::BAD_REQUEST, error.to_string()))?
                    .trim()
                    .to_owned(),
            );
        }
    }
    // No await while holding the mutation lock. Both file and manifest are
    // immutable/atomic generations; failed validation leaves the old pointer.
    {
        let _lock = client_release_mutation_lock()
            .lock()
            .map_err(|_| release_error(StatusCode::SERVICE_UNAVAILABLE, "资源发布锁错误"))?;
        require_admin(&state, &headers)
            .map_err(|status| release_error(status, "需要管理员权限"))?;
        let bytes = match package {
            Some(bytes) => bytes,
            None => {
                let (_, path) = current_geosite(&state)
                    .map_err(server_error)?
                    .ok_or_else(|| release_error(StatusCode::BAD_REQUEST, "请上传 geosite.dat"))?;
                fs::read(path)
                    .map_err(|_| server_error("读取现有 geosite 数据失败，请重新上传文件".into()))?
            }
        };
        let get = |key: &str| fields.get(key).cloned().unwrap_or_default();
        let version = get("version");
        if version.is_empty()
            || version.len() > 64
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            return Err(release_error(
                StatusCode::BAD_REQUEST,
                "版本号限 64 位字母、数字、点、短横线及下划线",
            ));
        }
        let domestic = get("domestic");
        let foreign = get("foreign");
        validate_geosite_categories(&bytes, &domestic, &foreign)
            .map_err(|error| release_error(StatusCode::BAD_REQUEST, error))?;
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let directory = state.geosite_dir.as_ref().ok_or_else(|| {
            release_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "主控未配置 geosite 资源目录",
            )
        })?;
        let manifest = GeositeManifest {
            version,
            file_name: format!("geosite-{hash}.dat"),
            sha256: hash,
            size: bytes.len() as u64,
            domestic,
            foreign,
        };
        atomic_write(&directory.join(&manifest.file_name), &bytes, true).map_err(server_error)?;
        atomic_write(
            &directory.join("manifest.json"),
            &serde_json::to_vec_pretty(&manifest)
                .map_err(|error| server_error(error.to_string()))?,
            true,
        )
        .map_err(server_error)?;
    }
    admin_geosite(State(state), headers).await
}

pub(super) fn geosite_config(manifest: &GeositeManifest) -> pmman_protocol::GeositeConfig {
    pmman_protocol::GeositeConfig {
        version: manifest.version.clone(),
        sha256: manifest.sha256.to_ascii_lowercase(),
        size: manifest.size,
        domestic: manifest.domestic.clone(),
        foreign: manifest.foreign.clone(),
    }
}

fn verified_resource_bytes(
    path: &std::path::Path,
    size: u64,
    digest: &str,
) -> Result<Vec<u8>, StatusCode> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == size) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let bytes = fs::read(path).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if bytes.len() as u64 != size
        || !format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(digest)
    {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    Ok(bytes)
}

pub(super) async fn node_resource(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    Query(query): Query<NodeResourceQuery>,
) -> Result<Response, StatusCode> {
    let token = node_token_from_headers(&headers).ok_or(StatusCode::UNAUTHORIZED)?;
    let node = state
        .nodes
        .read()
        .expect("node registry poisoned")
        .get(&node_id)
        .cloned()
        .ok_or(StatusCode::UNAUTHORIZED)?;
    // Pending and unpublished nodes still need the bootstrap binary.
    if !node.enabled || !valid_node_token(&node, &token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let release = current_node_release(&state)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if query
        .version
        .as_deref()
        .is_some_and(|version| version != release.version)
    {
        return Err(StatusCode::CONFLICT);
    }
    let directory = state
        .node_resource_dir
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let bytes = verified_resource_bytes(
        &directory.join(&release.file_name),
        release.size,
        &release.sha256,
    )?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, bytes.len())
        .header("x-pmman-node-version", release.version)
        .header("x-pmman-node-sha256", release.sha256)
        .header("x-pmman-node-size", release.size)
        .body(Body::from(bytes))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

pub(super) async fn geosite_resource(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    Query(query): Query<NodeResourceQuery>,
) -> Result<Response, StatusCode> {
    let token = node_token_from_headers(&headers).ok_or(StatusCode::UNAUTHORIZED)?;
    let node = state
        .nodes
        .read()
        .expect("node registry poisoned")
        .get(&node_id)
        .cloned()
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !node.enabled || !valid_node_token(&node, &token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let (manifest, path) = current_geosite(&state)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if query
        .version
        .as_deref()
        .is_some_and(|version| version != manifest.version)
    {
        return Err(StatusCode::CONFLICT);
    }
    let bytes = verified_resource_bytes(&path, manifest.size, &manifest.sha256)?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, bytes.len())
        .header("x-pmman-geosite-version", manifest.version)
        .header("x-pmman-geosite-sha256", manifest.sha256)
        .header("x-pmman-geosite-size", manifest.size)
        .body(Body::from(bytes))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

pub(super) async fn client_geosite_resource(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<NodeResourceQuery>,
) -> Result<Response, StatusCode> {
    authenticate(&state, &headers)?;
    let (manifest, path) = current_geosite(&state)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    if query
        .version
        .as_deref()
        .is_some_and(|version| version != manifest.version)
    {
        return Err(StatusCode::CONFLICT);
    }
    let bytes = verified_resource_bytes(&path, manifest.size, &manifest.sha256)?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, bytes.len())
        .header("x-pmman-geosite-version", manifest.version)
        .header("x-pmman-geosite-sha256", manifest.sha256)
        .header("x-pmman-geosite-size", manifest.size)
        .body(Body::from(bytes))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

pub(super) async fn admin_node_release(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Option<NodeRelease>>, StatusCode> {
    require_admin(&state, &headers)?;
    current_node_release(&state)
        .map(Json)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}
