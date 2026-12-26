//! Account credentials, bearer sessions and administrator policy changes.
use super::*;

#[derive(Clone)]
pub(super) struct Session {
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) expires_at: DateTime<Utc>,
}

#[derive(Clone)]
pub(super) struct Principal {
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) role: String,
    pub(super) allow_ipv4_global: bool,
    pub(super) allow_ipv6_global: bool,
    pub(super) allow_ipv4_split: bool,
    pub(super) allow_ipv6_split: bool,
    pub(super) must_change_password: bool,
}

#[derive(Deserialize)]
pub(super) struct LoginRequest {
    pub(super) username: String,
    pub(super) password: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct LoginResponse {
    pub(super) token: String,
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) role: String,
    pub(super) allow_ipv4_global: bool,
    pub(super) allow_ipv6_global: bool,
    pub(super) allow_ipv4_split: bool,
    pub(super) allow_ipv6_split: bool,
    pub(super) expires_at: DateTime<Utc>,
    pub(super) must_change_password: bool,
}

#[derive(Serialize, Deserialize)]
pub(super) struct UserSummary {
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) role: String,
    pub(super) enabled: bool,
    pub(super) allow_ipv4_global: bool,
    pub(super) allow_ipv6_global: bool,
    pub(super) allow_ipv4_split: bool,
    pub(super) allow_ipv6_split: bool,
    pub(super) created_at: DateTime<Utc>,
    pub(super) address_mode: String,
    pub(super) reserved_ipv4: Option<String>,
    pub(super) reserved_ipv6: Option<String>,
    pub(super) leased_ipv4: Option<String>,
    pub(super) leased_ipv6: Option<String>,
    #[serde(default)]
    pub(super) address_policy: Option<address_pools::Policy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) port_forward_policy: Option<port_forward::PolicyRecord>,
}

pub(super) fn user_summary(user: &UserAccount) -> UserSummary {
    UserSummary {
        user_id: user.user_id.clone(),
        username: user.username.clone(),
        role: user.role.clone(),
        enabled: user.enabled,
        allow_ipv4_global: user.allow_ipv4_global,
        allow_ipv6_global: user.allow_ipv6_global,
        allow_ipv4_split: user.allow_ipv4_split,
        allow_ipv6_split: user.allow_ipv6_split,
        created_at: user.created_at,
        address_mode: user.address_mode.clone(),
        reserved_ipv4: user.reserved_ipv4.clone(),
        reserved_ipv6: user.reserved_ipv6.clone(),
        leased_ipv4: user.leased_ipv4.clone(),
        leased_ipv6: user.leased_ipv6.clone(),
        address_policy: None,
        port_forward_policy: None,
    }
}

#[derive(Deserialize)]
pub(super) struct CreateUserRequest {
    pub(super) username: String,
    pub(super) password: String,
    pub(super) role: Option<String>,
    #[serde(default)]
    pub(super) allow_ipv4_global: bool,
    #[serde(default)]
    pub(super) allow_ipv6_global: bool,
    #[serde(default)]
    pub(super) allow_ipv4_split: bool,
    #[serde(default)]
    pub(super) allow_ipv6_split: bool,
}

#[derive(Deserialize)]
pub(super) struct UserCapabilitiesRequest {
    pub(super) allow_ipv4_global: bool,
    pub(super) allow_ipv6_global: bool,
    pub(super) allow_ipv4_split: bool,
    pub(super) allow_ipv6_split: bool,
}

#[derive(Deserialize)]
pub(super) struct UserAddressLeaseRequest {
    pub(super) address_mode: String,
    #[serde(default)]
    pub(super) reserved_ipv4: Option<String>,
    #[serde(default)]
    pub(super) reserved_ipv6: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct UserStatusRequest {
    pub(super) enabled: bool,
}

#[derive(Deserialize)]
pub(super) struct PasswordRequest {
    pub(super) password: String,
}

#[derive(Deserialize)]
pub(super) struct ChangePasswordRequest {
    pub(super) current_password: String,
    pub(super) new_password: String,
}

pub(super) const PASSWORD_HASH_PREFIX: &str = "pbkdf2-sha256";
const PASSWORD_HASH_ROUNDS: u32 = 600_000;
const PASSWORD_SALT_BYTES: usize = 16;

fn derive_password(password: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut digest = [0u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(rounds).expect("positive PBKDF2 rounds"),
        salt,
        password.as_bytes(),
        &mut digest,
    );
    digest
}

pub(super) fn hash_password(password: &str) -> String {
    let salt = *Uuid::new_v4().as_bytes();
    let digest = derive_password(password, &salt, PASSWORD_HASH_ROUNDS);
    format!(
        "{PASSWORD_HASH_PREFIX}${PASSWORD_HASH_ROUNDS}${}${}",
        STANDARD.encode(salt),
        STANDARD.encode(digest)
    )
}

pub(super) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.ct_eq(right).into()
}

pub(super) fn legacy_hash_password(password: &str) -> String {
    let digest = Sha256::digest(format!("pmman-password-v1:{password}").as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn verify_password(stored: &str, password: &str) -> (bool, bool) {
    if stored.len() == 64 && stored.bytes().all(|b| b.is_ascii_hexdigit()) {
        return (
            constant_time_eq(stored.as_bytes(), legacy_hash_password(password).as_bytes()),
            true,
        );
    }
    let mut fields = stored.split('$');
    if fields.next() != Some(PASSWORD_HASH_PREFIX) {
        return (false, false);
    }
    let Some(rounds) = fields.next().and_then(|v| v.parse::<u32>().ok()) else {
        return (false, false);
    };
    let Some(salt) = fields.next().and_then(|v| STANDARD.decode(v).ok()) else {
        return (false, false);
    };
    let Some(expected) = fields.next().and_then(|v| STANDARD.decode(v).ok()) else {
        return (false, false);
    };
    if fields.next().is_some()
        || !(100_000..=2_000_000).contains(&rounds)
        || salt.len() != PASSWORD_SALT_BYTES
        || expected.len() != 32
    {
        return (false, false);
    }
    let actual = derive_password(password, &salt, rounds);
    (
        constant_time_eq(&actual, &expected),
        rounds < PASSWORD_HASH_ROUNDS,
    )
}

pub(super) fn valid_username(username: &str) -> bool {
    !username.is_empty()
        && !matches!(username, "." | "..")
        && username.len() <= 64
        && username.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.')
        })
}

pub(super) fn seed_users() -> HashMap<String, UserAccount> {
    let now = Utc::now();
    let admin_password = env::var("PMMAN_ADMIN_PASSWORD")
        .expect("PMMAN_ADMIN_PASSWORD must be set; refusing to start with a default password");
    assert!(
        (6..=256).contains(&admin_password.len()),
        "PMMAN_ADMIN_PASSWORD must contain 6 to 256 bytes"
    );
    let mut users = HashMap::new();
    users.insert(
        "admin".into(),
        UserAccount {
            user_id: "admin".into(),
            username: "admin".into(),
            password_hash: hash_password(&admin_password),
            role: "admin".into(),
            enabled: true,
            allow_ipv4_global: true,
            allow_ipv6_global: true,
            allow_ipv4_split: true,
            allow_ipv6_split: true,
            created_at: now,
            must_change_password: true,
            address_mode: default_address_mode(),
            reserved_ipv4: None,
            reserved_ipv6: None,
            leased_ipv4: None,
            leased_ipv6: None,
        },
    );
    users
}

pub(super) fn persist_users(
    state: &AppState,
    users: &HashMap<String, UserAccount>,
) -> Result<(), String> {
    if let Some(database) = &state.database {
        let payload = serde_json::to_string(users).map_err(|_| "账户记录编码失败".to_string())?;
        database.put_document("users", &payload)?;
        return Ok(());
    }
    let Some(path) = &state.user_store else {
        return Ok(());
    };
    let bytes = serde_json::to_vec_pretty(users).map_err(|_| "账户记录编码失败".to_string())?;
    atomic_write(path, &bytes, true)
        .map_err(|_| "账户记录保存失败，请检查主控存储路径和权限".into())
}

/// PBKDF2 is intentionally expensive. Limit the total CPU work across login,
/// registration, administrator resets and password changes. The permit stays
/// with the worker if the HTTP client disconnects mid-computation.
pub(super) async fn password_job<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, StatusCode> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let permit = SLOTS
        .acquire()
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    tokio::task::spawn_blocking(move || {
        let _slot = permit;
        work()
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
}

fn upgrade_password_hash(
    state: &AppState,
    user: &UserAccount,
    hash: String,
) -> Result<UserAccount, StatusCode> {
    let mut users = state.users.write().expect("user registry poisoned");
    let current = users
        .get(&user.username)
        .filter(|account| {
            account.enabled
                && account.user_id == user.user_id
                && account.password_hash == user.password_hash
        })
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let mut upgraded = current.clone();
    upgraded.password_hash = hash;
    let mut next = users.clone();
    next.insert(user.username.clone(), upgraded.clone());
    persist_users(state, &next).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    *users = next;
    Ok(upgraded)
}

fn token_from_headers(headers: &HeaderMap) -> Option<String> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = value.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer")
        && !token.is_empty()
        && token.len() <= 512
        && token.bytes().all(|b| b.is_ascii_graphic()))
    .then(|| token.to_owned())
}

fn authenticate_any(state: &AppState, headers: &HeaderMap) -> Result<Principal, StatusCode> {
    let token = token_from_headers(headers).ok_or(StatusCode::UNAUTHORIZED)?;
    let now = Utc::now();
    // Credentials and sessions use the same users -> sessions lock order as
    // login, password reset and deletion. A concurrent reset cannot publish
    // an old session as an authenticated principal after its invalidation.
    let users = state.users.read().expect("user registry poisoned");
    let sessions = state.sessions.read().expect("session registry poisoned");
    let session = sessions
        .get(&token)
        .filter(|s| s.expires_at > now)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let user = users
        .get(&session.username)
        .cloned()
        .filter(|user| user.enabled && user.user_id == session.user_id)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(Principal {
        user_id: user.user_id,
        username: user.username,
        role: user.role,
        allow_ipv4_global: user.allow_ipv4_global,
        allow_ipv6_global: user.allow_ipv6_global,
        allow_ipv4_split: user.allow_ipv4_split,
        allow_ipv6_split: user.allow_ipv6_split,
        must_change_password: user.must_change_password,
    })
}

pub(super) fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<Principal, StatusCode> {
    authenticate_any(state, headers)
}

pub(super) fn invalidate_user_sessions(state: &AppState, user_id: &str) {
    state
        .sessions
        .write()
        .expect("session registry poisoned")
        .retain(|_, session| session.user_id != user_id);
}

pub(super) fn require_admin(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Principal, StatusCode> {
    let principal = authenticate(state, headers)?;
    if principal.role == "admin" && !principal.must_change_password {
        Ok(principal)
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

pub(super) async fn login(
    State(state): State<AppState>,
    Json(input): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, StatusCode> {
    if input.username.is_empty()
        || input.username.len() > 64
        || input.password.is_empty()
        || input.password.len() > 256
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let user = state
        .users
        .read()
        .expect("user registry poisoned")
        .get(&input.username)
        .cloned();
    let stored = user.as_ref().map(|account| account.password_hash.clone());
    let (verified, upgrade) = password_job(move || {
        let Some(hash) = stored else {
            // Give unknown accounts the same expensive verification work.
            std::hint::black_box(derive_password(
                &input.password,
                &[0; PASSWORD_SALT_BYTES],
                PASSWORD_HASH_ROUNDS,
            ));
            return (false, None);
        };
        let (valid, upgrade) = verify_password(&hash, &input.password);
        (
            valid,
            (valid && upgrade).then(|| hash_password(&input.password)),
        )
    })
    .await?;
    let mut user = user
        .filter(|account| account.enabled && verified)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if let Some(hash) = upgrade {
        user = upgrade_password_hash(&state, &user, hash)?;
    }
    issue_login_session(&state, &user)
}

pub(super) fn issue_login_session(
    state: &AppState,
    verified: &UserAccount,
) -> Result<Json<LoginResponse>, StatusCode> {
    // Verification happens before this boundary. Serialize account deletion,
    // replacement, disable and password changes with the actual session insert.
    // A deleted/recreated username never authenticates as its previous identity.
    let users = state.users.read().expect("user registry poisoned");
    let user = users
        .get(&verified.username)
        .filter(|current| {
            current.enabled
                && current.user_id == verified.user_id
                && current.password_hash == verified.password_hash
        })
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let token = Uuid::new_v4().to_string();
    let expires_at = Utc::now() + Duration::hours(8);
    let mut sessions = state.sessions.write().expect("session registry poisoned");
    let now = Utc::now();
    sessions.retain(|_, session| session.expires_at > now);
    sessions.insert(
        token.clone(),
        Session {
            user_id: user.user_id.clone(),
            username: user.username.clone(),
            expires_at,
        },
    );
    Ok(Json(LoginResponse {
        token,
        user_id: user.user_id.clone(),
        username: user.username.clone(),
        role: user.role.clone(),
        allow_ipv4_global: user.allow_ipv4_global,
        allow_ipv6_global: user.allow_ipv6_global,
        allow_ipv4_split: user.allow_ipv4_split,
        allow_ipv6_split: user.allow_ipv6_split,
        expires_at,
        must_change_password: user.must_change_password,
    }))
}

pub(super) async fn logout(State(state): State<AppState>, headers: HeaderMap) -> StatusCode {
    let Some(token) = token_from_headers(&headers) else {
        return StatusCode::UNAUTHORIZED;
    };
    let removed = state
        .sessions
        .write()
        .expect("session registry poisoned")
        .remove(&token)
        .is_some();
    if removed {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::UNAUTHORIZED
    }
}

pub(super) async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<ChangePasswordRequest>,
) -> Response {
    let token = token_from_headers(&headers).ok_or(StatusCode::UNAUTHORIZED);
    let Ok(token) = token else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let principal = match authenticate_any(&state, &headers) {
        Ok(principal) => principal,
        Err(status) => return status.into_response(),
    };
    if !(6..=256).contains(&input.new_password.len()) || input.current_password.len() > 256 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(old) = state
        .users
        .read()
        .expect("user registry poisoned")
        .get(&principal.username)
        .filter(|u| u.user_id == principal.user_id && u.enabled)
        .map(|u| u.password_hash.clone())
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let expected = old.clone();
    let hash = match password_job(move || {
        verify_password(&expected, &input.current_password)
            .0
            .then(|| hash_password(&input.new_password))
    })
    .await
    {
        Ok(Some(value)) => value,
        Ok(None) => {
            return (
                StatusCode::UNAUTHORIZED,
                [("x-pmman-password-incorrect", "true")],
                Json(ErrorResponse {
                    error: "当前密码不正确".into(),
                }),
            )
                .into_response()
        }
        Err(status) => return status.into_response(),
    };
    let mut users = state.users.write().expect("user registry poisoned");
    let mut sessions = state.sessions.write().expect("session registry poisoned");
    if !sessions
        .get(&token)
        .is_some_and(|s| s.user_id == principal.user_id && s.expires_at > Utc::now())
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut next = users.clone();
    let Some(user) = next
        .get_mut(&principal.username)
        .filter(|u| u.user_id == principal.user_id && u.enabled && u.password_hash == old)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    user.password_hash = hash;
    user.must_change_password = false;
    if persist_users(&state, &next).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    *users = next;
    sessions.retain(|session_token, session| {
        session_token == &token || session.user_id != principal.user_id
    });
    StatusCode::NO_CONTENT.into_response()
}

/// New admin clients bind a username operation to the immutable account ID
/// selected in their list. Older clients can omit the precondition. Call this
/// while holding the user registry lock, before any data read or mutation.
pub(super) fn expected_user(headers: &HeaderMap, actual: &str) -> Result<(), StatusCode> {
    let mut entries = headers.get_all("x-pmman-expected-user-id").iter();
    let Some(value) = entries.next() else {
        return Ok(());
    };
    if entries.next().is_some() || value.as_bytes().is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if value.as_bytes() != actual.as_bytes() {
        return Err(StatusCode::CONFLICT);
    }
    Ok(())
}

pub(super) fn expected_user_error(status: StatusCode) -> (StatusCode, Json<ErrorResponse>) {
    release_error(status, "目标账号已变化，请刷新用户列表后重试")
}

pub(super) async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<UserSummary>>, StatusCode> {
    require_admin(&state, &headers)?;
    let accounts = state.users.read().expect("user registry poisoned");
    let registry = state.address_pools.read().expect("address pools poisoned");
    let mut policies = state
        .port_forward_store
        .policies()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let mut users: Vec<_> = accounts
        .values()
        .map(|user| {
            let mut summary = user_summary(user);
            summary.port_forward_policy = Some(policies.remove(&user.user_id).unwrap_or_default());
            summary.address_policy = registry.as_ref().map(|r| r.policy(user));
            summary
        })
        .collect();
    users.sort_by(|left, right| left.username.cmp(&right.username));
    Ok(Json(users))
}

pub(super) async fn create_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<CreateUserRequest>,
) -> Result<Json<UserSummary>, StatusCode> {
    require_admin(&state, &headers)?;
    if !valid_username(&input.username) || !(6..=256).contains(&input.password.len()) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let role = input.role.unwrap_or_else(|| "user".into());
    if role != "user" && role != "admin" {
        return Err(StatusCode::BAD_REQUEST);
    }
    let password_hash = password_job(move || hash_password(&input.password)).await?;
    require_admin(&state, &headers)?;
    let now = Utc::now();
    let account = UserAccount {
        user_id: Uuid::new_v4().to_string(),
        username: input.username.clone(),
        password_hash,
        role,
        enabled: true,
        allow_ipv4_global: input.allow_ipv4_global,
        allow_ipv6_global: input.allow_ipv6_global,
        allow_ipv4_split: input.allow_ipv4_split,
        allow_ipv6_split: input.allow_ipv6_split,
        created_at: now,
        must_change_password: true,
        address_mode: default_address_mode(),
        reserved_ipv4: None,
        reserved_ipv6: None,
        leased_ipv4: None,
        leased_ipv6: None,
    };
    let summary = user_summary(&account);
    let mut users = state.users.write().expect("user registry poisoned");
    if users.contains_key(&account.username) {
        return Err(StatusCode::CONFLICT);
    }
    let mut next = users.clone();
    next.insert(account.username.clone(), account);
    if persist_users(&state, &next).is_err() {
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    *users = next;
    Ok(Json(summary))
}

pub(super) async fn set_user_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(username): Path<String>,
    Json(input): Json<UserStatusRequest>,
) -> StatusCode {
    let actor = match require_admin(&state, &headers) {
        Ok(actor) => actor,
        Err(status) => return status,
    };
    let mut devices = state.devices.write().expect("device registry poisoned");
    let mut users = state.users.write().expect("user registry poisoned");
    let Some(existing) = users.get(&username) else {
        return StatusCode::NOT_FOUND;
    };
    if let Err(status) = expected_user(&headers, &existing.user_id) {
        return status;
    }
    let user_id = existing.user_id.clone();
    if !input.enabled
        && (actor.user_id == user_id
            || (existing.role == "admin"
                && existing.enabled
                && !users
                    .values()
                    .any(|u| u.role == "admin" && u.enabled && u.user_id != user_id)))
    {
        return StatusCode::CONFLICT;
    }
    if existing.enabled == input.enabled {
        return StatusCode::NO_CONTENT;
    }
    let mut next = users.clone();
    next.get_mut(&username)
        .expect("account disappeared")
        .enabled = input.enabled;
    let mut next_devices = devices.clone();
    let mut ids = Vec::new();
    let mut keys = Vec::new();
    if !input.enabled {
        for device in next_devices
            .values_mut()
            .filter(|d| d.user_id == user_id && d.status == "active")
        {
            device.status = "revoked".into();
            device.last_seen_at = Utc::now();
            ids.push(device.device_id);
            if device.local_gateway() {
                keys.push(device.public_key.clone());
            }
        }
    }
    let mut change = lifecycle::Revocation::new(&next_devices, ids);
    change.users = Some(&next);
    if change.commit(&state).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    *users = next;
    *devices = next_devices;
    if !input.enabled {
        invalidate_user_sessions(&state, &user_id);
    }
    drop(users);
    drop(devices);
    lifecycle::cleanup_gateway(&state, keys)
}

pub(super) async fn reset_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(username): Path<String>,
    Json(input): Json<PasswordRequest>,
) -> StatusCode {
    if let Err(status) = require_admin(&state, &headers) {
        return status;
    }
    if !(6..=256).contains(&input.password.len()) {
        return StatusCode::BAD_REQUEST;
    }
    let previous = state
        .users
        .read()
        .expect("user registry poisoned")
        .get(&username)
        .map(|u| u.user_id.clone());
    let Some(id) = previous else {
        return StatusCode::NOT_FOUND;
    };
    if let Err(status) = expected_user(&headers, &id) {
        return status;
    }
    let hash = match password_job(move || hash_password(&input.password)).await {
        Ok(hash) => hash,
        Err(status) => return status,
    };
    if let Err(status) = require_admin(&state, &headers) {
        return status;
    }
    let mut users = state.users.write().expect("user registry poisoned");
    let Some(current) = users.get(&username) else {
        return StatusCode::NOT_FOUND;
    };
    if current.user_id != id {
        return StatusCode::CONFLICT;
    }
    let user_id = current.user_id.clone();
    let mut next = users.clone();
    if let Some(user) = next.get_mut(&username) {
        user.password_hash = hash;
        user.must_change_password = true;
    }
    if persist_users(&state, &next).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR;
    }
    *users = next;
    // A password reset is a credential change: every previously issued
    // bearer token must stop working immediately, including the administrator
    // token that performed the reset.
    invalidate_user_sessions(&state, &user_id);
    StatusCode::NO_CONTENT
}

pub(super) async fn set_user_capabilities(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(username): Path<String>,
    Json(input): Json<UserCapabilitiesRequest>,
) -> StatusCode {
    if let Err(status) = require_admin(&state, &headers) {
        return status;
    }
    let mut devices = state.devices.write().expect("device registry poisoned");
    let mut users = state.users.write().expect("user registry poisoned");
    let Some(existing) = users.get(&username) else {
        return StatusCode::NOT_FOUND;
    };
    if let Err(status) = expected_user(&headers, &existing.user_id) {
        return status;
    }
    let user_id = existing.user_id.clone();
    let mut next = users.clone();
    if let Some(user) = next.get_mut(&username) {
        user.allow_ipv4_global = input.allow_ipv4_global;
        user.allow_ipv6_global = input.allow_ipv6_global;
        user.allow_ipv4_split = input.allow_ipv4_split;
        user.allow_ipv6_split = input.allow_ipv6_split;
    } else {
        return StatusCode::NOT_FOUND;
    }
    let (next_devices, revoked) = {
        let mut next = devices.clone();
        let mut revoked = Vec::new();
        for device in next.values_mut().filter(|device| {
            device.user_id == user_id
                && device.status == "active"
                && ((device.ipv4_mode == "global" && !input.allow_ipv4_global)
                    || (device.ipv4_mode == "split" && !input.allow_ipv4_split)
                    || (device.ipv6_mode == "global" && !input.allow_ipv6_global)
                    || (device.ipv6_mode == "split" && !input.allow_ipv6_split))
        }) {
            device.status = "revoked".into();
            device.last_seen_at = Utc::now();
            revoked.push((
                device.device_id,
                device.local_gateway().then(|| device.public_key.clone()),
            ));
        }
        (next, revoked)
    };
    let (ids, keys): (Vec<_>, Vec<_>) = revoked.into_iter().unzip();
    let keys = keys.into_iter().flatten().collect();
    let mut change = lifecycle::Revocation::new(&next_devices, ids);
    change.users = Some(&next);
    if change.commit(&state).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    *devices = next_devices;
    *users = next;
    drop(users);
    drop(devices);
    lifecycle::cleanup_gateway(&state, keys)
}

pub(super) fn load_user_registry(state: &AppState) -> Result<(), String> {
    let mut users: HashMap<String, UserAccount> = if let Some(database) = &state.database {
        match database.get_document("users")? {
            Some(payload) => serde_json::from_str(&payload).map_err(|_| "账户记录格式错误")?,
            None => {
                let users = state.users.read().expect("user registry poisoned").clone();
                persist_users(state, &users)?;
                users
            }
        }
    } else {
        let Some(path) = &state.user_store else {
            return Ok(());
        };
        if !path.exists() {
            let users = state.users.read().expect("user registry poisoned").clone();
            persist_users(state, &users)?;
            return Ok(());
        }
        serde_json::from_slice(&fs::read(path).map_err(|_| "无法读取账户记录")?)
            .map_err(|_| "账户记录格式错误")?
    };
    validate_accounts(&users)?;
    let mut reserved_ipv4 = HashSet::new();
    let mut reserved_ipv6 = HashSet::new();
    for user in users.values_mut() {
        user_fixed_pair(user)?;
        if user.leased_ipv4.is_some() != user.leased_ipv6.is_some() {
            return Err("账户记录中的双栈租约不完整".into());
        }
        if let Some((ipv4, ipv6)) = user_lease(user) {
            let ipv4 = ipv4
                .parse::<Ipv4Addr>()
                .map_err(|_| "账户记录中的固定 IPv4 地址无效")?;
            let ipv6 = ipv6
                .parse::<Ipv6Addr>()
                .map_err(|_| "账户记录中的固定 IPv6 地址无效")?;
            if !reserved_ipv4.insert(u32::from(ipv4)) || !reserved_ipv6.insert(u128::from(ipv6)) {
                return Err("账户记录中的地址存在重复保留".into());
            }
            if user.address_mode == "fixed" {
                user.reserved_ipv4 = Some(ipv4.to_string());
                user.reserved_ipv6 = Some(ipv6.to_string());
            } else {
                user.leased_ipv4 = Some(ipv4.to_string());
                user.leased_ipv6 = Some(ipv6.to_string());
            }
        }
    }
    *state.users.write().expect("user registry poisoned") = users;
    Ok(())
}
