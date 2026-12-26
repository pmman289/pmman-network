//! Configuration loading, startup validation and durable local file writes.
use super::*;

/// Write a complete generation beside the target and publish it with rename.
/// A UUID suffix prevents two concurrent requests or a crashed process from
/// reusing the same `.tmp` file and overwriting another request's data.
pub(super) fn atomic_write(path: &PathBuf, bytes: &[u8], private: bool) -> Result<(), String> {
    use std::io::Write;
    #[cfg(not(unix))]
    let _ = private;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("state.json");
    let temporary = parent.join(format!(".{name}.tmp-{}", Uuid::new_v4()));
    let result = (|| -> Result<(), String> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        drop(file);
        fs::rename(&temporary, path).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        fs::File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|error| error.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn checked_signer(encoded: &str, public: &str) -> Result<SigningKey, &'static str> {
    let bytes = STANDARD
        .decode(encoded.trim())
        .map_err(|_| "invalid signing key encoding")?;
    let key = SigningKey::from_bytes(&bytes.try_into().map_err(|_| "invalid signing key length")?);
    if STANDARD.encode(key.verifying_key().as_bytes()) != public.trim() {
        return Err("configured signing key does not match the embedded client release public key");
    }
    Ok(key)
}

fn read_signing_key(path: &std::path::Path) -> Result<Option<String>, &'static str> {
    use std::io::Read;
    let error = "unable to read configured client release signing key";
    let metadata = fs::symlink_metadata(path).map_err(|_| error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        // Compose bind-mounts /dev/null when online signing is disabled.
        if metadata.file_type().is_char_device()
            && metadata.rdev() == fs::metadata("/dev/null").map_err(|_| error)?.rdev()
        {
            return Ok(None);
        }
    }
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > 128 {
        return Err(error);
    }
    let mut value = String::new();
    fs::File::open(path)
        .map_err(|_| error)?
        .take(129)
        .read_to_string(&mut value)
        .map_err(|_| error)?;
    if value.len() > 128 {
        return Err(error);
    }
    Ok(Some(value))
}

pub(super) fn release_signing_key() -> Result<Option<Arc<SigningKey>>, &'static str> {
    let encoded = match env::var("PMMAN_CLIENT_RELEASE_PRIVATE_KEY") {
        Ok(value) => Some(value),
        Err(env::VarError::NotUnicode(_)) => return Err("invalid signing key encoding"),
        Err(env::VarError::NotPresent) => {
            match env::var_os("PMMAN_CLIENT_RELEASE_PRIVATE_KEY_FILE") {
                Some(path) => read_signing_key(std::path::Path::new(&path))?,
                None => None,
            }
        }
    };
    encoded
        .as_deref()
        .map(|key| {
            checked_signer(
                key,
                include_str!("../../config/client-update-public-key.txt"),
            )
            .map(Arc::new)
        })
        .transpose()
}

pub(super) fn new_state_with_database(
    gateway: GatewayConfig,
    users: HashMap<String, UserAccount>,
    database: Option<Arc<db::PgStore>>,
    client_release_private_key: Option<Arc<SigningKey>>,
) -> AppState {
    let port_forward_store = match database.as_deref() {
        Some(database) => port_forward::PortForwardStore::from_database(database),
        #[cfg(test)]
        None => port_forward::PortForwardStore::memory().expect("无法初始化测试端口转发存储"),
        #[cfg(not(test))]
        None => panic!("PMMAN_DATABASE_URL must be set for PostgreSQL persistence"),
    };
    AppState {
        database,
        address_pools: Arc::new(RwLock::new(None)),
        orphan_targets: Arc::default(),
        p2p: Arc::new(RwLock::new(HashMap::new())),
        devices: Arc::new(RwLock::new(HashMap::new())),
        users: Arc::new(RwLock::new(users)),
        user_store: env::var("PMMAN_USER_STORE").ok().map(PathBuf::from),
        sessions: Arc::new(RwLock::new(HashMap::new())),
        pool: Arc::new(RwLock::new(
            AddressPool::from_environment().expect("invalid address pool"),
        )),
        internal_cidrs: Arc::new(RwLock::new(
            configured_internal_cidrs().expect("invalid PMMAN_INTERNAL_CIDRS"),
        )),
        settings_store: Some(
            env::var("PMMAN_SETTINGS_STORE")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    env::var("PMMAN_USER_STORE")
                        .or_else(|_| env::var("PMMAN_NODE_STORE"))
                        .map(PathBuf::from)
                        .map(|path| path.with_file_name("network-settings.json"))
                        .unwrap_or_else(|_| PathBuf::from("network-settings.json"))
                }),
        ),
        nodes: Arc::new(RwLock::new(HashMap::new())),
        node_access_entries: Arc::new(RwLock::new(HashMap::new())),
        node_store: env::var("PMMAN_NODE_STORE").ok().map(PathBuf::from),
        node_resource_dir: env::var("PMMAN_NODE_RESOURCE_DIR").ok().map(PathBuf::from),
        port_forward_store,
        geosite_dir: env::var("PMMAN_GEOSITE_DIR").ok().map(PathBuf::from),
        client_release_dir: env::var("PMMAN_CLIENT_RELEASE_DIR").ok().map(PathBuf::from),
        client_release_private_key,
        diagnostic_dir: env::var("PMMAN_DIAGNOSTIC_DIR")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from),
        gateway,
    }
}

pub(super) fn validate_production_storage_configuration() {
    let value = env::var("PMMAN_DATABASE_URL").unwrap_or_else(|_| {
        panic!("PMMAN_DATABASE_URL must be set; refusing to start without PostgreSQL")
    });
    if !value.starts_with("postgres") {
        panic!("PMMAN_DATABASE_URL must be a PostgreSQL connection string");
    }
    if env::var("PMMAN_TRUSTED_PROXY_IPS").is_ok_and(|raw| {
        raw.split(',')
            .map(str::trim)
            .any(|value| !value.is_empty() && value.parse::<IpAddr>().is_err())
    }) {
        panic!("PMMAN_TRUSTED_PROXY_IPS must contain only comma-separated IP addresses");
    }
    for name in [
        "PMMAN_CLIENT_RELEASE_DIR",
        "PMMAN_NODE_RESOURCE_DIR",
        "PMMAN_GEOSITE_DIR",
        "PMMAN_DIAGNOSTIC_DIR",
    ] {
        let value = env::var(name).unwrap_or_else(|_| panic!("{name} must be set"));
        let path = PathBuf::from(&value);
        if !path.is_absolute() {
            panic!("{name} must be an absolute path: {value}");
        }
        if !path.is_dir() {
            panic!("{name} directory does not exist: {}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_signer_must_match_the_pinned_public_key() {
        let mut seed = [0; 32];
        seed[..16].copy_from_slice(Uuid::new_v4().as_bytes());
        seed[16..].copy_from_slice(Uuid::new_v4().as_bytes());
        let public = STANDARD.encode(SigningKey::from_bytes(&seed).verifying_key().as_bytes());
        assert!(checked_signer(&STANDARD.encode(seed), &public).is_ok());
        seed[0] ^= 1;
        assert!(checked_signer(&STANDARD.encode(seed), &public).is_err());
        for invalid in ["", "invalid", &STANDARD.encode(&seed[..31])] {
            assert!(checked_signer(invalid, &public).is_err());
        }
    }

    #[test]
    fn disabled_signer_is_distinct_from_missing_or_invalid_configuration() {
        let base = env::temp_dir().join(format!("pmman-key-test-{}", Uuid::new_v4()));
        fs::create_dir(&base).unwrap();
        let empty = base.join("empty");
        assert!(read_signing_key(&empty).is_err());
        fs::write(&empty, []).unwrap();
        assert!(read_signing_key(&empty).is_err());
        fs::write(&empty, [0; 129]).unwrap();
        assert!(read_signing_key(&empty).is_err());
        assert!(read_signing_key(&base).is_err());
        #[cfg(unix)]
        {
            assert!(read_signing_key(std::path::Path::new("/dev/null"))
                .unwrap()
                .is_none());
            let link = base.join("symlink");
            std::os::unix::fs::symlink("/dev/null", &link).unwrap();
            assert!(read_signing_key(&link).is_err());
            fs::remove_file(link).unwrap();
        }
        fs::remove_file(empty).unwrap();
        fs::remove_dir(base).unwrap();
    }
}
