//! Safe archive extraction and directory copying for static releases
//! (SPEC-09.R11 Zip/Tar Slip protection, CONST-09/CONST-10).

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;

use crate::core::errors::{HostctlError, Result};
use crate::core::fs::ensure_dir_default;

/// Supported static release archive formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    TarGz,
    Tar,
    Zip,
}

/// Detect archive format from file name/extension.
pub fn detect_archive_kind(path: &Path) -> Result<ArchiveKind> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Ok(ArchiveKind::TarGz)
    } else if name.ends_with(".zip") {
        Ok(ArchiveKind::Zip)
    } else if name.ends_with(".tar") {
        Ok(ArchiveKind::Tar)
    } else {
        Err(HostctlError::validation(format!(
            "Unsupported archive format for '{}': expected .tar.gz, .tgz, .tar, or .zip",
            path.display()
        )))
    }
}

/// Enforce the configured maximum upload size (SPEC-09.R11).
pub fn validate_upload_size(path: &Path, max_upload_mb: u32) -> Result<()> {
    let metadata = fs::metadata(path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to inspect archive {}: {}",
            path.display(),
            e
        ))
    })?;
    let limit = (max_upload_mb as u64).saturating_mul(1024 * 1024);
    if metadata.len() > limit {
        return Err(HostctlError::validation(format!(
            "Archive '{}' is {} bytes, exceeding maxUploadMb limit ({} MB)",
            path.display(),
            metadata.len(),
            max_upload_mb
        )));
    }
    Ok(())
}

/// Validate and normalize an archive entry path.
///
/// Rejects absolute paths, drive prefixes, NUL bytes, and any `..` traversal.
pub fn validate_archive_rel_path(raw: &str) -> Result<PathBuf> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(HostctlError::path_traversal(
            "Archive entry has an empty or NUL-containing path".to_string(),
        ));
    }

    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(HostctlError::path_traversal(format!(
            "Archive entry uses absolute path: {}",
            raw
        )));
    }
    // Reject Windows drive prefixes such as C:/...
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(HostctlError::path_traversal(format!(
            "Archive entry uses drive-prefixed path: {}",
            raw
        )));
    }

    let mut out = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(HostctlError::path_traversal(format!(
                "Archive entry contains '..' traversal: {}",
                raw
            )));
        }
        out.push(part);
    }
    Ok(out)
}

/// Validate a symlink target relative to the symlink's own path so that the
/// resolved target cannot escape the release staging root.
pub fn validate_symlink_target(link_path: &Path, target: &str) -> Result<()> {
    if target.is_empty() || target.contains('\0') {
        return Err(HostctlError::path_traversal(
            "Symlink target is empty or contains NUL".to_string(),
        ));
    }
    let normalized = target.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(HostctlError::path_traversal(format!(
            "Symlink target is absolute: {}",
            target
        )));
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(HostctlError::path_traversal(format!(
            "Symlink target uses drive prefix: {}",
            target
        )));
    }

    let mut stack: Vec<String> = link_path
        .parent()
        .map(|p| {
            p.components()
                .filter_map(|c| match c {
                    std::path::Component::Normal(v) => Some(v.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if stack.pop().is_none() {
                return Err(HostctlError::path_traversal(format!(
                    "Symlink target escapes staging directory: {}",
                    target
                )));
            }
        } else {
            stack.push(part.to_string());
        }
    }
    Ok(())
}

fn ensure_no_symlink_ancestors(root: &Path, rel: &Path) -> Result<()> {
    let mut prefix = PathBuf::new();
    if let Some(parent) = rel.parent() {
        for component in parent.components() {
            if let std::path::Component::Normal(name) = component {
                prefix.push(name);
                let candidate = root.join(&prefix);
                if let Ok(meta) = fs::symlink_metadata(&candidate) {
                    if meta.file_type().is_symlink() {
                        return Err(HostctlError::path_traversal(format!(
                            "Archive entry traverses symlink '{}'",
                            prefix.display()
                        )));
                    }
                    if !meta.file_type().is_dir() {
                        return Err(HostctlError::path_traversal(format!(
                            "Archive entry parent '{}' is not a directory",
                            prefix.display()
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

fn ensure_destination_absent(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path).is_ok() {
        return Err(HostctlError::path_traversal(format!(
            "Archive contains duplicate or unsafe destination '{}'",
            path.display()
        )));
    }
    Ok(())
}

fn create_validated_symlink(root: &Path, rel: &Path, target: &str) -> Result<()> {
    validate_symlink_target(rel, target)?;
    let dest = root.join(rel);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| HostctlError::io_error(format!("Failed to create directory: {}", e)))?;
    }
    ensure_destination_absent(&dest)?;

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, &dest).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to create symlink '{}': {}",
                dest.display(),
                e
            ))
        })?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = dest;
        Err(HostctlError::validation(
            "Archive symlink entries are not supported on this platform".to_string(),
        ))
    }
}

/// Extract a tar/tar.gz/zip archive into `dest_dir` with full Slip checks.
pub fn extract_archive(archive_path: &Path, dest_dir: &Path, max_upload_mb: u32) -> Result<()> {
    validate_upload_size(archive_path, max_upload_mb)?;
    let kind = detect_archive_kind(archive_path)?;
    ensure_dir_default(dest_dir)?;

    match kind {
        ArchiveKind::TarGz => {
            let file = File::open(archive_path).map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to open archive {}: {}",
                    archive_path.display(),
                    e
                ))
            })?;
            extract_tar(GzDecoder::new(file), dest_dir)
        }
        ArchiveKind::Tar => {
            let file = File::open(archive_path).map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to open archive {}: {}",
                    archive_path.display(),
                    e
                ))
            })?;
            extract_tar(file, dest_dir)
        }
        ArchiveKind::Zip => extract_zip(archive_path, dest_dir),
    }
}

fn extract_tar<R: Read>(reader: R, dest_dir: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(reader);

    for entry in archive.entries().map_err(|e| {
        HostctlError::validation(format!("Failed to read tar archive entries: {}", e))
    })? {
        let mut entry = entry.map_err(|e| {
            HostctlError::validation(format!("Failed to read tar entry: {}", e))
        })?;
        let raw_path = entry.path().map_err(|e| {
            HostctlError::validation(format!("Invalid tar entry path: {}", e))
        })?;
        let raw_str = raw_path.to_str().ok_or_else(|| {
            HostctlError::path_traversal("Tar entry path is not valid UTF-8".to_string())
        })?;
        let rel = validate_archive_rel_path(raw_str)?;
        let entry_type = entry.header().entry_type();

        if entry_type.is_symlink() {
            if rel.as_os_str().is_empty() {
                return Err(HostctlError::path_traversal(
                    "Symlink entry has empty path".to_string(),
                ));
            }
            let link_name = entry
                .link_name()
                .map_err(|e| {
                    HostctlError::validation(format!("Invalid tar symlink target: {}", e))
                })?
                .ok_or_else(|| {
                    HostctlError::path_traversal("Symlink entry is missing target".to_string())
                })?;
            let target = link_name.to_str().ok_or_else(|| {
                HostctlError::path_traversal("Symlink target is not valid UTF-8".to_string())
            })?;
            ensure_no_symlink_ancestors(dest_dir, &rel)?;
            create_validated_symlink(dest_dir, &rel, target)?;
            continue;
        }

        if entry_type.is_dir() {
            if rel.as_os_str().is_empty() {
                continue;
            }
            ensure_no_symlink_ancestors(dest_dir, &rel)?;
            let out = dest_dir.join(&rel);
            if let Ok(meta) = fs::symlink_metadata(&out) {
                if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                    return Err(HostctlError::path_traversal(format!(
                        "Unsafe tar destination '{}'",
                        out.display()
                    )));
                }
                continue;
            }
            fs::create_dir_all(&out).map_err(|e| {
                HostctlError::io_error(format!("Failed to create directory: {}", e))
            })?;
            continue;
        }

        if entry_type.is_file() {
            if rel.as_os_str().is_empty() {
                return Err(HostctlError::path_traversal(
                    "Tar file entry has empty path".to_string(),
                ));
            }
            ensure_no_symlink_ancestors(dest_dir, &rel)?;
            let out = dest_dir.join(&rel);
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    HostctlError::io_error(format!("Failed to create directory: {}", e))
                })?;
            }
            ensure_destination_absent(&out)?;
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&out)
                .map_err(|e| {
                    HostctlError::io_error(format!(
                        "Failed to create archive file {}: {}",
                        out.display(),
                        e
                    ))
                })?;
            std::io::copy(&mut entry, &mut file)
                .map_err(|e| HostctlError::io_error(format!("Failed to extract file: {}", e)))?;
            file.flush()
                .map_err(|e| HostctlError::io_error(format!("Failed to flush file: {}", e)))?;
            continue;
        }

        return Err(HostctlError::path_traversal(format!(
            "Tar archive contains forbidden entry type {:?} at '{}' (devices/FIFOs/hardlinks rejected)",
            entry_type, raw_str
        )));
    }

    Ok(())
}

fn extract_zip(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    let file = File::open(archive_path).map_err(|e| {
        HostctlError::io_error(format!(
            "Failed to open zip archive {}: {}",
            archive_path.display(),
            e
        ))
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        HostctlError::validation(format!(
            "Failed to read zip archive '{}': {}",
            archive_path.display(),
            e
        ))
    })?;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| {
            HostctlError::validation(format!("Failed to read zip entry {}: {}", index, e))
        })?;
        let raw_name = entry.name().to_string();
        let rel = validate_archive_rel_path(&raw_name)?;

        let mode = entry.unix_mode();
        let file_type = mode.map(|m| m & 0o170000).unwrap_or(0);
        let is_symlink = file_type == 0o120000;
        let is_dir = raw_name.ends_with('/') || file_type == 0o040000 || entry.is_dir();
        let is_regular = file_type == 0o100000 || file_type == 0;

        if !is_symlink && !is_dir && !is_regular {
            return Err(HostctlError::path_traversal(format!(
                "Zip archive contains forbidden entry type {:o} at '{}'",
                file_type, raw_name
            )));
        }

        if rel.as_os_str().is_empty() {
            if is_dir {
                continue;
            }
            return Err(HostctlError::path_traversal(format!(
                "Zip entry has empty path: '{}'",
                raw_name
            )));
        }

        if is_symlink {
            let mut target = String::new();
            entry.read_to_string(&mut target).map_err(|e| {
                HostctlError::path_traversal(format!("Invalid zip symlink target: {}", e))
            })?;
            ensure_no_symlink_ancestors(dest_dir, &rel)?;
            create_validated_symlink(dest_dir, &rel, &target)?;
            continue;
        }

        ensure_no_symlink_ancestors(dest_dir, &rel)?;
        let out = dest_dir.join(&rel);

        if is_dir {
            if let Ok(meta) = fs::symlink_metadata(&out) {
                if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                    return Err(HostctlError::path_traversal(format!(
                        "Unsafe zip destination '{}'",
                        out.display()
                    )));
                }
                continue;
            }
            fs::create_dir_all(&out).map_err(|e| {
                HostctlError::io_error(format!("Failed to create directory: {}", e))
            })?;
            continue;
        }

        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                HostctlError::io_error(format!("Failed to create directory: {}", e))
            })?;
        }
        ensure_destination_absent(&out)?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&out)
            .map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to create archive file {}: {}",
                    out.display(),
                    e
                ))
            })?;
        std::io::copy(&mut entry, &mut file)
            .map_err(|e| HostctlError::io_error(format!("Failed to extract zip file: {}", e)))?;
        file.flush()
            .map_err(|e| HostctlError::io_error(format!("Failed to flush file: {}", e)))?;
    }

    Ok(())
}

/// Copy a local static build directory into the release staging directory.
pub fn copy_source_dir(src_dir: &Path, dest_dir: &Path) -> Result<()> {
    if !src_dir.is_dir() {
        return Err(HostctlError::not_found(format!(
            "Static deploy source directory not found: {}",
            src_dir.display()
        )));
    }
    ensure_dir_default(dest_dir)?;
    copy_dir_recursive(src_dir, dest_dir, Path::new(""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::io::Write as _;

    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tempfile::TempDir;

    fn append_tar_file(builder: &mut tar::Builder<Vec<u8>>, path: &str, content: &[u8]) {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        builder
            .append_data(&mut header, path, content)
            .unwrap();
    }

    /// Build a tar entry directly from a 512-byte header so tests can encode
    /// hostile paths (`../`, absolute) that the `tar` crate's safe builder
    /// API refuses to write.
    fn raw_tar_entry(path: &str, data: &[u8], typeflag: u8, link: Option<&str>) -> Vec<u8> {
        let mut header = [0u8; 512];
        let path_bytes = path.as_bytes();
        let path_len = path_bytes.len().min(100);
        header[..path_len].copy_from_slice(&path_bytes[..path_len]);
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size = format!("{:011o}\0", data.len());
        header[124..136].copy_from_slice(size.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].copy_from_slice(b"        ");
        header[156] = typeflag;
        if let Some(target) = link {
            let link_bytes = target.as_bytes();
            let link_len = link_bytes.len().min(100);
            header[157..157 + link_len].copy_from_slice(&link_bytes[..link_len]);
        }
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");

        let checksum: u32 = header.iter().map(|b| *b as u32).sum();
        let cksum = format!("{:06o}\0 ", checksum);
        header[148..156].copy_from_slice(cksum.as_bytes());

        let mut out = Vec::new();
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
        let remainder = data.len() % 512;
        if remainder != 0 {
            out.resize(out.len() + (512 - remainder), 0);
        }
        out
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn tar_gz_bytes(path: &str, entry_type: tar::EntryType, link: Option<&str>) -> Vec<u8> {
        let mut tar_bytes = raw_tar_entry(path, &[], entry_type.as_byte(), link);
        tar_bytes.extend_from_slice(&[0u8; 1024]);
        gzip(&tar_bytes)
    }

    fn normal_tar_gz_bytes() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        append_tar_file(&mut builder, "index.html", b"<html>ok</html>");
        append_tar_file(&mut builder, "assets/app.js", b"console.log('ok')");
        let tar_bytes = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar_bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn zip_with_file(path: &str, content: &[u8]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer.start_file(path, options).unwrap();
            writer.write_all(content).unwrap();
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn zip_with_symlink(link_name: &str, target: &str) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default();
            writer.add_symlink(link_name, target, options).unwrap();
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn extracts_valid_tar_gz_and_zip() {
        let temp = TempDir::new().unwrap();
        let archive = temp.path().join("bundle.tar.gz");
        fs::write(&archive, normal_tar_gz_bytes()).unwrap();
        let dest = temp.path().join("tar-out");
        extract_archive(&archive, &dest, 50).unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("index.html")).unwrap(),
            "<html>ok</html>"
        );
        assert_eq!(
            fs::read_to_string(dest.join("assets/app.js")).unwrap(),
            "console.log('ok')"
        );

        let zip_archive = temp.path().join("bundle.zip");
        fs::write(&zip_archive, zip_with_file("index.html", b"zip ok")).unwrap();
        let zip_dest = temp.path().join("zip-out");
        extract_archive(&zip_archive, &zip_dest, 50).unwrap();
        assert_eq!(
            fs::read_to_string(zip_dest.join("index.html")).unwrap(),
            "zip ok"
        );
    }

    #[test]
    fn rejects_parent_and_absolute_paths() {
        for raw in [
            "../evil.txt",
            "assets/../../evil.txt",
            "/etc/passwd",
            "\\\\server\\share\\evil",
            "C:\\Windows\\evil",
            "C:/Windows/evil",
        ] {
            let err = validate_archive_rel_path(raw).unwrap_err();
            assert_eq!(err.exit_code(), 2, "path should be rejected: {}", raw);
        }
        assert!(validate_archive_rel_path("assets/app.js").is_ok());
        assert!(validate_archive_rel_path("./index.html").is_ok());
    }

    #[test]
    fn rejects_escaping_symlink_targets() {
        for (link, target) in [
            ("link", "../outside"),
            ("nested/link", "../../outside"),
            ("nested/link", "/etc/passwd"),
            ("nested/link", "C:\\Windows\\system32"),
        ] {
            let err = validate_symlink_target(Path::new(link), target).unwrap_err();
            assert_eq!(err.exit_code(), 2, "target should be rejected: {}", target);
        }
        assert!(validate_symlink_target(Path::new("assets/link"), "../index.html").is_ok());
    }

    #[test]
    fn tar_gz_rejects_traversal_entries() {
        let temp = TempDir::new().unwrap();
        let archive = temp.path().join("evil.tar.gz");
        fs::write(
            &archive,
            tar_gz_bytes("../evil.txt", tar::EntryType::Regular, None),
        )
        .unwrap();
        let dest = temp.path().join("dest");
        let err = extract_archive(&archive, &dest, 50).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(!temp.path().join("evil.txt").exists());
    }

    #[test]
    fn tar_gz_rejects_absolute_entry() {
        let temp = TempDir::new().unwrap();
        let archive = temp.path().join("abs.tar.gz");
        fs::write(
            &archive,
            tar_gz_bytes("/etc/passwd", tar::EntryType::Regular, None),
        )
        .unwrap();
        let dest = temp.path().join("dest");
        let err = extract_archive(&archive, &dest, 50).unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }

    #[test]
    fn tar_gz_rejects_device_nodes_and_fifos() {
        for entry_type in [
            tar::EntryType::Char,
            tar::EntryType::Block,
            tar::EntryType::Fifo,
        ] {
            let temp = TempDir::new().unwrap();
            let archive = temp.path().join("special.tar.gz");
            fs::write(&archive, tar_gz_bytes("special", entry_type, None)).unwrap();
            let dest = temp.path().join("dest");
            let err = extract_archive(&archive, &dest, 50).unwrap_err();
            assert_eq!(err.exit_code(), 2, "entry type {:?} must be rejected", entry_type);
        }
    }

    #[test]
    fn tar_gz_rejects_escaping_symlink() {
        let temp = TempDir::new().unwrap();
        let archive = temp.path().join("link.tar.gz");
        fs::write(
            &archive,
            tar_gz_bytes("link", tar::EntryType::Symlink, Some("../outside")),
        )
        .unwrap();
        let dest = temp.path().join("dest");
        let err = extract_archive(&archive, &dest, 50).unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }

    #[test]
    fn tar_gz_rejects_file_through_previously_created_symlink() {
        // Use an internal symlink target so the link itself is allowed, then
        // attempt to write a file through it. Extraction must reject traversal
        // through any symlinked ancestor.
        let mut builder = tar::Builder::new(Vec::new());
        let mut internal_link = tar::Header::new_gnu();
        internal_link.set_size(0);
        internal_link.set_mode(0o777);
        builder
            .append_link(&mut internal_link, "assets", "real-assets")
            .unwrap();
        append_tar_file(&mut builder, "assets/evil.js", b"evil");
        let tar_bytes = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&tar_bytes).unwrap();
        let bytes = encoder.finish().unwrap();

        let temp = TempDir::new().unwrap();
        let archive = temp.path().join("through-link.tar.gz");
        fs::write(&archive, bytes).unwrap();
        let dest = temp.path().join("dest");
        let err = extract_archive(&archive, &dest, 50).unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }

    #[test]
    fn zip_rejects_slip_and_absolute_paths() {
        let temp = TempDir::new().unwrap();
        for (name, raw) in [
            ("slip.zip", "../evil.txt"),
            ("abs.zip", "/etc/passwd"),
            ("win.zip", "C:\\Windows\\evil"),
        ] {
            let archive = temp.path().join(name);
            fs::write(&archive, zip_with_file(raw, b"evil")).unwrap();
            let dest = temp.path().join(format!("dest-{}", name));
            let err = extract_archive(&archive, &dest, 50).unwrap_err();
            assert_eq!(err.exit_code(), 2, "zip path should be rejected: {}", raw);
            assert!(!temp.path().join("evil.txt").exists());
        }
    }

    #[test]
    fn zip_rejects_escaping_symlink() {
        let temp = TempDir::new().unwrap();
        let archive = temp.path().join("link.zip");
        fs::write(&archive, zip_with_symlink("link", "../outside")).unwrap();
        let dest = temp.path().join("dest");
        let err = extract_archive(&archive, &dest, 50).unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }

    #[test]
    fn enforces_max_upload_size() {
        let temp = TempDir::new().unwrap();
        let archive = temp.path().join("big.tar.gz");
        fs::write(&archive, vec![0u8; 1024]).unwrap();
        let err = validate_upload_size(&archive, 0).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(validate_upload_size(&archive, 1).is_ok());
    }

    #[test]
    fn unsupported_archive_extension_is_rejected() {
        let temp = TempDir::new().unwrap();
        let archive = temp.path().join("bundle.rar");
        fs::write(&archive, b"data").unwrap();
        let err = extract_archive(&archive, &temp.path().join("dest"), 50).unwrap_err();
        assert_eq!(err.exit_code(), 2);
    }
}

fn copy_dir_recursive(src_root: &Path, dest_root: &Path, rel: &Path) -> Result<()> {
    let src_dir = src_root.join(rel);
    let mut entries: Vec<_> = fs::read_dir(&src_dir)
        .map_err(|e| {
            HostctlError::io_error(format!("Failed to read directory {}: {}", src_dir.display(), e))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| HostctlError::io_error(format!("Failed to read directory entry: {}", e)))?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        let child_rel = rel.join(&name);
        let src_path = entry.path();
        let dest_path = dest_root.join(&child_rel);
        let meta = fs::symlink_metadata(&src_path).map_err(|e| {
            HostctlError::io_error(format!(
                "Failed to inspect source {}: {}",
                src_path.display(),
                e
            ))
        })?;
        let file_type = meta.file_type();

        if file_type.is_symlink() {
            let link = fs::read_link(&src_path).map_err(|e| {
                HostctlError::io_error(format!("Failed to read source symlink: {}", e))
            })?;
            let target = link.to_str().ok_or_else(|| {
                HostctlError::path_traversal("Source symlink target is not valid UTF-8".to_string())
            })?;
            validate_symlink_target(&child_rel, target)?;
            create_validated_symlink(dest_root, &child_rel, target)?;
        } else if file_type.is_dir() {
            fs::create_dir_all(&dest_path).map_err(|e| {
                HostctlError::io_error(format!("Failed to create directory: {}", e))
            })?;
            copy_dir_recursive(src_root, dest_root, &child_rel)?;
        } else if file_type.is_file() {
            if let Some(parent) = dest_path.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    HostctlError::io_error(format!("Failed to create directory: {}", e))
                })?;
            }
            fs::copy(&src_path, &dest_path).map_err(|e| {
                HostctlError::io_error(format!(
                    "Failed to copy {} to {}: {}",
                    src_path.display(),
                    dest_path.display(),
                    e
                ))
            })?;
        } else {
            return Err(HostctlError::validation(format!(
                "Source directory contains unsupported special file: {}",
                src_path.display()
            )));
        }
    }
    Ok(())
}
