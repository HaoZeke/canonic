//! Same-directory writes that replace the destination name atomically.
//!
//! A symlink at `path` is replaced as a directory entry. The write does not
//! follow that link, so a hostile link cannot redirect bytes onto another file.

use anyhow::{bail, Context, Result};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// Write `data` to `path` via a temp file in the same directory and `rename`.
///
/// The temp file is removed if the write or rename fails.
pub fn write_atomic(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    let data = data.as_ref();
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    fs::create_dir_all(&parent).with_context(|| format!("create {}", parent.display()))?;

    for _ in 0..8 {
        let tmp = temp_path(&parent);
        match write_new(&tmp, data) {
            Ok(()) => {
                if let Err(e) = fs::rename(&tmp, path) {
                    let _ = fs::remove_file(&tmp);
                    return Err(e).with_context(|| {
                        format!("rename {} -> {}", tmp.display(), path.display())
                    });
                }
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&tmp);
                continue;
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e).with_context(|| format!("write {}", path.display()));
            }
        }
    }
    bail!("atomic write failed for {}", path.display())
}

fn write_new(tmp: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

fn temp_path(parent: &Path) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    parent.join(format!(".canonic-write.{}.{nanos}.tmp", std::process::id()))
}

/// Reject names that `Path::join` could treat as more than one component.
pub(crate) fn reject_unsafe_file_name(file_name: &str) -> Result<()> {
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains('\0')
        || file_name.chars().any(|c| c.is_control())
    {
        bail!("refusing unsafe file name {file_name:?}");
    }
    let path = Path::new(file_name);
    if path.is_absolute() {
        bail!("refusing unsafe file name {file_name:?}");
    }
    let mut comps = path.components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(os)), None) if os.to_str() == Some(file_name) => Ok(()),
        _ => bail!("refusing unsafe file name {file_name:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn atomic_write_roundtrip_leaves_no_temp_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("out.md");
        write_atomic(&path, b"hello").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"hello");
        let temps: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(temps.is_empty(), "{temps:?}");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_replaces_symlink_without_touching_target() {
        use std::os::unix::fs::symlink;
        let dir = tempdir().unwrap();
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, b"original").unwrap();
        let link = dir.path().join("out.md");
        symlink(&outside, &link).unwrap();
        write_atomic(&link, b"new").unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"original");
        assert_eq!(fs::read(&link).unwrap(), b"new");
        assert!(!fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn rejects_absolute_and_parent_file_names() {
        assert!(reject_unsafe_file_name("ok.md").is_ok());
        assert!(reject_unsafe_file_name("../x.md").is_err());
        assert!(reject_unsafe_file_name("/etc/passwd").is_err());
        assert!(reject_unsafe_file_name("a/b.md").is_err());
        assert!(reject_unsafe_file_name("a\\b.md").is_err());
    }
}
