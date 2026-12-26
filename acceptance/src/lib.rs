//! The broker elevates this exact artifact. Reject arbitrary PowerShell,
//! modified auxiliary inputs and stale launchers before starting the suite.
use std::{ffi::OsString, path::Path};

const MODULE: &[u8] = include_bytes!("../../scripts/windows-acceptance.psm1");
const SUPPORT: &[u8] = include_bytes!("../../scripts/p2p/acceptance.psm1");

fn scenario(name: &str) -> Option<&'static [u8]> {
    match name {
        "guest-acceptance.ps1" => Some(include_bytes!("../../scripts/p2p/guest-acceptance.ps1")),
        "guest-offline-install.ps1" => Some(include_bytes!(
            "../../scripts/p2p/guest-offline-install.ps1"
        )),
        "udp-diagnostic.ps1" => Some(include_bytes!("../../scripts/p2p/udp-diagnostic.ps1")),
        _ => None,
    }
}

fn local_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && !path.components().any(|c| c == Component::ParentDir)
}

fn matches_file(path: &Path, expected: &[u8]) -> bool {
    local_path(path)
        && std::fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() == expected.len() as u64)
        && std::fs::read(path).is_ok_and(|actual| actual == expected)
}

fn valid_options(name: &str, args: &[OsString]) -> bool {
    let mut options: &[&str] = &["-Installer", "-OutDir", "-Version", "-InstallerHash"];
    if name == "udp-diagnostic.ps1" {
        options = &["-OutDir", "-NodeEndpoint", "-DnsEndpoint"];
    }
    let mut args = args.iter();
    for &switch in options {
        if args.next().and_then(|a| a.to_str()) != Some(switch) {
            return false;
        }
        let Some(value) = args.next().and_then(|a| a.to_str()) else {
            return false;
        };
        if value.is_empty() || value.starts_with('-') || value.contains(['"', '\r', '\n']) {
            return false;
        }
        if matches!(switch, "-Installer" | "-OutDir") && !local_path(Path::new(value)) {
            return false;
        }
    }
    let remaining = args
        .map(|a| a.to_str().unwrap_or_default())
        .collect::<Vec<_>>();
    match name {
        "guest-offline-install.ps1" => {
            remaining.is_empty() || remaining == ["-RemoveExistingWebview"]
        }
        "guest-acceptance.ps1" => matches!(remaining.as_slice(),
            ["-Credentials", file, "-Role", "a" | "b" | "c", "-Group", group]
                if local_path(Path::new(file)) && group.len() == 32 && group.bytes().all(|v| v.is_ascii_hexdigit())),
        "udp-diagnostic.ps1" => matches!(
            remaining.as_slice(),
            ["-Rounds", "3"] | ["-Matrix", "-Rounds", "1", "-ReceiveTimeoutMs", "2000"]
        ),
        _ => false,
    }
}

pub fn approved(args: &[OsString]) -> bool {
    let [script, option, module, rest @ ..] = args else {
        return false;
    };
    let script = Path::new(script);
    let Some(name) = script.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(expected) = scenario(name) else {
        return false;
    };
    option == "-AcceptanceModule"
        && valid_options(name, rest)
        && matches_file(script, expected)
        && matches_file(&script.with_file_name("acceptance.psm1"), SUPPORT)
        && matches_file(Path::new(module), MODULE)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn strings(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }
    #[test]
    fn reject_arbitrary_elevated_scripts() {
        assert!(!approved(&[]));
        assert!(!approved(&strings(&[
            "-Command",
            "-AcceptanceModule",
            "bad"
        ])));
        assert!(scenario("host-acceptance.ps1").is_none());
        assert!(scenario("run-udp-trace.ps1").is_none());
    }
    #[test]
    #[cfg(windows)]
    fn bind_guest_options() {
        let mut options = strings(&[
            "-Installer",
            r"D:\installer.exe",
            "-OutDir",
            r"C:\out",
            "-Version",
            "1.0.0",
            "-InstallerHash",
            "hash",
        ]);
        assert!(valid_options("guest-offline-install.ps1", &options));
        assert!(!valid_options("guest-acceptance.ps1", &options));
        options.extend(strings(&[
            "-Credentials",
            r"D:\a.json",
            "-Role",
            "a",
            "-Group",
            "123456789abcdeff123456789abcdeff",
        ]));
        assert!(valid_options("guest-acceptance.ps1", &options));
        options.extend(strings(&["-AcceptanceModule", r"D:\alternate.psm1"]));
        assert!(!valid_options("guest-acceptance.ps1", &options));
        for invalid in ["relative", r"\\host\share", r"C:\payload\..\script.ps1"] {
            assert!(!local_path(Path::new(invalid)));
        }
    }
}
