pub const MAX_REPORT_BYTES: usize = 768 * 1024;
pub const MAX_LOG_BYTES: usize = 512 * 1024;

/// Remove values that must never cross the diagnostics boundary.  The core
/// returns a bounded event string; file rotation and upload are adapters.
pub fn sanitize_event(value: &str) -> String {
    let mut result = value.to_string();
    for key in [
        "Authorization",
        "Bearer",
        "password",
        "private_key",
        "token",
    ] {
        result = redact_key(&result, key);
    }
    result.chars().take(4096).collect()
}

fn redact_key(value: &str, key: &str) -> String {
    let key_lower = key.to_ascii_lowercase();
    let lower = value.to_ascii_lowercase();
    let mut result = String::with_capacity(value.len());
    let mut cursor = 0;
    while let Some(relative_start) = lower[cursor..].find(&key_lower) {
        let start = cursor + relative_start;
        let mut value_start = start + key.len();
        let bytes = value.as_bytes();
        while value_start < bytes.len()
            && matches!(
                bytes[value_start],
                b'=' | b':' | b' ' | b'\t' | b'"' | b'\''
            )
        {
            value_start += 1;
        }
        if lower[value_start..].starts_with("bearer") {
            value_start += "bearer".len();
            while value_start < bytes.len() && bytes[value_start].is_ascii_whitespace() {
                value_start += 1;
            }
        }
        let end = value[value_start..]
            .find([' ', '\t', '\n', '\r', ';', ',', '"', '\'', '}', ']'])
            .map(|offset| value_start + offset)
            .unwrap_or(value.len());
        if end <= start + key.len() {
            cursor = start + key.len();
            result.push_str(&value[cursor - key.len()..cursor]);
            continue;
        }
        result.push_str(&value[cursor..start]);
        result.push_str(&format!("{}=<redacted>", &value[start..start + key.len()]));
        cursor = end;
    }
    result.push_str(&value[cursor..]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secrets_are_redacted_and_events_are_bounded() {
        let value = sanitize_event("Authorization=Bearer abc password=secret");
        assert!(!value.contains("abc"));
        assert!(!value.contains("secret"));
        let json = sanitize_event(r#"{"token":"secret-token","private_key":"secret-key"}"#);
        assert!(!json.contains("secret-token"));
        assert!(!json.contains("secret-key"));
        assert!(sanitize_event(&"x".repeat(10_000)).len() <= 4096);
    }
}
