//! Shared startup/import invariants. Validate identity before committing
//! a legacy migration marker or exposing the HTTP readiness endpoint.
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

fn default_mode() -> String {
    "automatic".to_owned()
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct UserAccount {
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) password_hash: String,
    pub(super) role: String,
    pub(super) enabled: bool,
    pub(super) allow_ipv4_global: bool,
    pub(super) allow_ipv6_global: bool,
    pub(super) allow_ipv4_split: bool,
    pub(super) allow_ipv6_split: bool,
    pub(super) created_at: DateTime<Utc>,
    #[serde(default)]
    pub(super) must_change_password: bool,
    #[serde(default = "default_mode")]
    pub(super) address_mode: String,
    #[serde(default)]
    pub(super) reserved_ipv4: Option<String>,
    #[serde(default)]
    pub(super) reserved_ipv6: Option<String>,
    // Automatic leases survive master restarts without persisting live keys
    // or treating a previously connected device as currently authorized.
    #[serde(default)]
    pub(super) leased_ipv4: Option<String>,
    #[serde(default)]
    pub(super) leased_ipv6: Option<String>,
}

fn usable_hash(hash: &str) -> bool {
    if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return true;
    }
    let mut fields = hash.split('$');
    fields.next() == Some("pbkdf2-sha256")
        && fields
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .is_some_and(|r| (100_000..=2_000_000).contains(&r))
        && fields
            .next()
            .is_some_and(|s| STANDARD.decode(s).is_ok_and(|salt| salt.len() == 16))
        && fields
            .next()
            .is_some_and(|s| STANDARD.decode(s).is_ok_and(|digest| digest.len() == 32))
        && fields.next().is_none()
}

pub(super) fn validate_accounts(users: &HashMap<String, UserAccount>) -> Result<(), String> {
    let mut identities = HashSet::new();
    let mut admin = false;
    for (key, user) in users {
        if user.username != *key
            || key.trim().is_empty()
            || user.user_id.trim().is_empty()
            || !identities.insert(&user.user_id)
            || !matches!(user.role.as_str(), "admin" | "user")
        {
            return Err("账户名称、身份索引或角色无效".into());
        }
        if user.enabled && user.role == "admin" && usable_hash(&user.password_hash) {
            admin = true;
        }
    }
    if !admin {
        return Err("账户记录缺少可登录管理员，拒绝接管现有数据".into());
    }
    Ok(())
}
