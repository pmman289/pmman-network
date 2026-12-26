//! Local update layout shared by the sidecar and the one-shot updater.
//! Each verified download gets its own directory. Never pair an executable
//! from an earlier download with a new manifest, even for the same version.
use std::path::{Path, PathBuf};
use uuid::Uuid;

const INVALID: &str = "更新文件位置与版本或渠道不符";

#[derive(Debug, PartialEq, Eq)]
pub struct Stage {
    pub directory: PathBuf,
    pub version: String,
    pub channel: String,
}

fn valid_version(version: &str) -> bool {
    version.len() <= 120 && semver::Version::parse(version).is_ok()
}

impl Stage {
    pub fn new(root: &Path, version: &str, channel: &str) -> Result<Self, &'static str> {
        if !root.is_absolute() || !valid_version(version) || !matches!(channel, "stable" | "beta") {
            return Err(INVALID);
        }
        Ok(Self {
            directory: root
                .join(version)
                .join(format!("{channel}-{}", Uuid::new_v4())),
            version: version.into(),
            channel: channel.into(),
        })
    }

    pub fn installer(&self) -> PathBuf {
        self.directory.join("ready.exe")
    }

    /// The legacy, non-channel-qualified location is valid for stable only.
    /// A beta manifest in that directory cannot authorize a channel switch.
    pub fn from_installer(root: &Path, installer: &Path) -> Result<Self, &'static str> {
        if !root.is_absolute() {
            return Err(INVALID);
        }
        let relative = installer.strip_prefix(root).map_err(|_| INVALID)?;
        let mut parts = relative.iter();
        let version = parts.next().and_then(|s| s.to_str()).ok_or(INVALID)?;
        if !valid_version(version) {
            return Err(INVALID);
        }
        let second = parts.next().and_then(|s| s.to_str()).ok_or(INVALID)?;
        let channel = if second == "ready.exe" {
            "stable"
        } else {
            let (channel, id) = second.split_once('-').ok_or(INVALID)?;
            let generation = Uuid::parse_str(id).map_err(|_| INVALID)?;
            if !matches!(channel, "stable" | "beta")
                || generation.get_version_num() != 4
                || generation.to_string() != id
                || parts.next().and_then(|s| s.to_str()) != Some("ready.exe")
            {
                return Err(INVALID);
            }
            channel
        };
        if parts.next().is_some() {
            return Err(INVALID);
        }
        let result = Self {
            directory: installer.parent().ok_or(INVALID)?.to_owned(),
            version: version.into(),
            channel: channel.into(),
        };
        if result.installer() != installer {
            return Err(INVALID);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generations_are_disjoint_and_bind_the_channel_and_version() {
        let root = std::env::temp_dir().join("updates");
        for channel in ["stable", "beta"] {
            let a = Stage::new(&root, "1.2.3-rc.1", channel).unwrap();
            let b = Stage::new(&root, "1.2.3-rc.1", channel).unwrap();
            assert_ne!(a, b);
            assert_eq!(Stage::from_installer(&root, &a.installer()).unwrap(), a);
        }
        let legacy = Stage::from_installer(&root, &root.join("1.2.3/ready.exe")).unwrap();
        assert_eq!(legacy.channel, "stable");
        assert_eq!(legacy.version, "1.2.3");
    }

    #[test]
    fn rejects_unexpected_names_directories_and_versions() {
        let root = std::env::temp_dir().join("updates");
        for relative in [
            "../1.2.3/ready.exe",
            "1.2.3/../ready.exe",
            "1.2.3/beta/ready.exe",
            "1.2.3/beta-00000000-0000-0000-0000-000000000000/ready.exe",
            "1.2.3/ready.exe/ready.exe",
            "1.2.3/package.exe",
            "1.2.3/ready.exe:stream",
            "invalid/ready.exe",
        ] {
            assert!(
                Stage::from_installer(&root, &root.join(relative)).is_err(),
                "{relative}"
            );
        }
        assert!(Stage::new(&root, "1.2.3", "unknown").is_err());
        assert!(Stage::new(&root, "../1.2.3", "stable").is_err());
        assert!(
            Stage::from_installer(&root, &root.with_file_name("1.2.3").join("ready.exe")).is_err()
        );
    }
}
