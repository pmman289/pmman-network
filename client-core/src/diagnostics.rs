pub const MAX_REPORT_BYTES: usize = 768 * 1024;
pub const MAX_LOG_BYTES: usize = 512 * 1024;

/// Remove values that must never cross the diagnostics boundary.  The core
/// returns a bounded event string; file rotation and upload are adapters.
pub fn sanitize_event(value: &str) -> String {
    use std::sync::OnceLock;
    static PRIVATE: OnceLock<regex::Regex> = OnceLock::new();
    let marker=PRIVATE.get_or_init(||regex::Regex::new(
        r#"(?i)(?:bearer\s+|(?:authorization|password|passwd|private[-_ ]?key|preshared[-_ ]?key|secret|token|invitation[-_ ]?code|node[-_ ]?credential)["']?\s*[:=]\s*)"#
    ).expect("valid diagnostic markers"));
    // Never guess the end of a credential. A password can contain whitespace,
    // quotes and separators, including in malformed or truncated JSON.
    let line = value.replace(['\r', '\n'], " ");
    let safe = match marker.find(&line) {
        Some(found) => format!("{}<redacted>", &line[..found.end()]),
        None => line,
    };
    let mut end = safe.len().min(4096);
    while !safe.is_char_boundary(end) {
        end -= 1
    }
    safe[..end].to_owned()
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

#[cfg(test)]
mod boundary_tests {
    use super::sanitize_event;
    #[test]
    fn handles_spaces_escapes_and_repeated_fields_without_utf8_truncation() {
        for event in [
            r#"{"password":"first second","access_token":"third"}"#,
            r#"auth: BeArEr first Bearer second"#,
            r#"privateKey = 'first \'second"#,
            "X-PMMAN-NODE-TOKEN: first\r\nsecond",
            "invitation_code=first second",
        ] {
            let msg = sanitize_event(event);
            assert!(msg.contains("<redacted>"));
            for part in ["first", "second", "third"] {
                assert!(!msg.contains(part));
            }
        }
        let long = sanitize_event(&"中文".repeat(3000));
        assert!(long.len() <= 4096 && long.ends_with('中'));
        assert_eq!(
            sanitize_event("event=node_heartbeat ms=7"),
            "event=node_heartbeat ms=7"
        );
    }
}
