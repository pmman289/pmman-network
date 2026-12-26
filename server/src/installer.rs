//! Validate the product and container before the release signer is invoked.
//! The Tauri NSIS bootstrapper may be a PE32 stub for an x64 payload.
//! These checks establish package consistency, not publisher authenticity.
use pelite::{image::IMAGE_DIRECTORY_ENTRY_SECURITY, PeFile};

const INVALID: &str = "安装包不是完整的 Windows NSIS 可执行文件";
const MISMATCH: &str = "安装包的产品名称或版本与发布清单不符";
const NSIS_MAGIC: &[u8; 16] = b"\xef\xbe\xad\xdeNullsoftInst";

fn field(bytes: &[u8], offset: usize) -> Result<u32, &'static str> {
    let word = bytes.get(offset..offset + 4).ok_or(INVALID)?;
    Ok(u32::from_le_bytes(word.try_into().map_err(|_| INVALID)?))
}

fn validate_payload(bytes: &[u8], offset: usize, end: usize) -> Result<(), &'static str> {
    // NSIS firstheader starts at the first 512-byte boundary after the
    // executable sections. Its archive length includes the header and CRC.
    let archive = bytes.get(offset..end).ok_or(INVALID)?;
    if offset < 512
        || !offset.is_multiple_of(512)
        || archive.len() < 32
        || archive.get(4..20) != Some(NSIS_MAGIC)
        || field(archive, 0)? & 1 != 0
        || field(archive, 20)? == 0
    {
        return Err(INVALID);
    }
    let size = field(archive, 24)? as usize;
    if size < 32
        || size > archive.len()
        || archive.len() - size > 7
        || archive[size..].iter().any(|&v| v != 0)
    {
        return Err(INVALID);
    }
    // NSIS excludes the first sector and its final four-byte checksum.
    let checksum = field(archive, size - 4)?;
    if crc32fast::hash(&bytes[512..offset + size - 4]) != checksum {
        return Err("安装包内容损坏，NSIS 校验失败");
    }
    Ok(())
}

pub(super) fn validate(bytes: &[u8], version: &str) -> Result<(), &'static str> {
    if bytes.len() < 512 || bytes.len() > 64 * 1024 * 1024 {
        return Err(INVALID);
    }
    let image = PeFile::from_bytes(bytes).map_err(|_| INVALID)?;
    let header = image.file_header();
    if !matches!(header.Machine, 0x014c | 0x8664) || header.Characteristics & 0x2002 != 0x0002 {
        return Err(INVALID);
    }
    let resources = image.resources().map_err(|_| INVALID)?;
    let info = resources.version_info().map_err(|_| MISMATCH)?;
    let fixed = info.fixed().ok_or(MISMATCH)?;
    let expected = semver::Version::parse(version).map_err(|_| MISMATCH)?;
    for actual in [fixed.dwProductVersion, fixed.dwFileVersion] {
        if (
            u64::from(actual.Major),
            u64::from(actual.Minor),
            u64::from(actual.Patch),
        ) != (expected.major, expected.minor, expected.patch)
        {
            return Err(MISMATCH);
        }
    }
    if info.translation().is_empty()
        || !info.translation().iter().all(|&language| {
            info.value(language, "ProductName").as_deref() == Some("Pmman Network")
                && info.value(language, "ProductVersion").as_deref() == Some(version)
                && info.value(language, "FileVersion").as_deref() == Some(version)
        })
    {
        return Err(MISMATCH);
    }
    let offset = image
        .section_headers()
        .iter()
        .map(|section| section.PointerToRawData as usize + section.SizeOfRawData as usize)
        .max()
        .ok_or(INVALID)?;
    // An Authenticode certificate table can follow the padded NSIS overlay.
    // Do not interpret certificate presence as proof of a trusted signature.
    let mut end = bytes.len();
    if let Some(directory) = image
        .data_directory()
        .get(IMAGE_DIRECTORY_ENTRY_SECURITY)
        .filter(|d| d.Size != 0)
    {
        let start = directory.VirtualAddress as usize;
        if start + directory.Size as usize != bytes.len()
            || !start.is_multiple_of(8)
            || image.security().is_err()
        {
            return Err(INVALID);
        }
        end = start;
    }
    validate_payload(bytes, offset, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_non_pe_truncation_invalid_crc_and_trailing_payloads() {
        let mut fixture = vec![0; 512 + 64];
        fixture[516..532].copy_from_slice(NSIS_MAGIC);
        fixture[532..536].copy_from_slice(&100u32.to_le_bytes());
        fixture[536..540].copy_from_slice(&64u32.to_le_bytes());
        let crc = crc32fast::hash(&fixture[512..572]);
        fixture[572..].copy_from_slice(&crc.to_le_bytes());
        assert!(validate_payload(&fixture, 512, fixture.len()).is_ok());
        assert!(validate(&fixture, "1.0.0").is_err());
        assert!(validate_payload(&fixture, 512, fixture.len() - 1).is_err());
        fixture[550] ^= 1;
        assert!(validate_payload(&fixture, 512, fixture.len()).is_err());
        fixture[550] ^= 1;
        fixture.push(1);
        assert!(validate_payload(&fixture, 512, fixture.len()).is_err());
        for n in [0, 2, 511, 512, 1024, 4096] {
            let mut bytes = vec![0; n];
            if n >= 2 {
                bytes[..2].copy_from_slice(b"MZ");
            }
            assert!(validate(&bytes, "1.0.0").is_err());
        }
    }

    #[test]
    #[ignore = "set PMMAN_INSTALLER_TEST_DIR to a directory of local NSIS release artifacts (read only)"]
    fn real_nsis_metadata_matches_the_release_and_detects_corruption() {
        let dir = std::env::var("PMMAN_INSTALLER_TEST_DIR").expect("set PMMAN_INSTALLER_TEST_DIR");
        let mut checked = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            let Some(version) = name
                .to_str()
                .and_then(|s| s.strip_prefix("Pmman-Network-"))
                .and_then(|s| s.strip_suffix("-x64-update.exe"))
            else {
                continue;
            };
            if !entry.file_type().unwrap().is_file() {
                continue;
            }
            let mut bytes = std::fs::read(entry.path()).unwrap();
            validate(&bytes, version)
                .unwrap_or_else(|reason| panic!("version {version}: {reason}"));
            assert!(validate(&bytes, "9999.0.0").is_err());
            let index = bytes.len() / 2;
            bytes[index] ^= 0x01;
            assert!(validate(&bytes, version).is_err());
            checked += 1;
        }
        assert!(checked > 0);
        println!("validated_local_nsis_packages={checked}");
    }
}
