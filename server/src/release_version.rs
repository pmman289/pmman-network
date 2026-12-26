//! Server and node artifacts share a SemVer identifier usable as a Docker tag.
pub(super) fn valid(version: &str) -> bool {
    version.len() <= 100
        && semver::Version::parse(version).is_ok_and(|parsed| parsed.build.is_empty())
}

#[cfg(test)]
mod tests {
    use super::valid;

    #[test]
    fn accepts_release_boundaries() {
        let max = u64::MAX;
        assert!(valid(&format!("{max}.{max}.{max}")));
        assert!(valid("0.0.0-rc.0.00a.1-z.-"));
        assert!(valid(&format!("1.2.3-{}", "9".repeat(94))));
    }

    #[test]
    fn rejects_digest_as_release_version() {
        assert!(!valid(&"a".repeat(64)));
    }

    #[test]
    fn rejects_noncanonical_and_unsupported_versions() {
        assert!(!valid(&format!("1.2.3-{}", "9".repeat(95))));
        for version in [
            "1.2",
            "01.2.3",
            "1.02.3",
            "1.2.03",
            "18446744073709551616.0.0",
            "0.18446744073709551616.0",
            "0.0.18446744073709551616",
            "1.2.3-rc.01",
            "1.2.3-rc..2",
            "1.2.3-rc.",
            "1.2.3-",
            "1.2.3+build",
            "1.2.3-alpha+build",
            "1.2.3\n",
            "１.２.３",
        ] {
            assert!(!valid(version), "{version:?}");
        }
    }
}
