use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tracing::info;

use crate::error::XcStringsError;

use super::atomic_write::{self, ExpectedContent};
use super::{FilePrecondition, FileStore, SubmissionQueue, legacy_files};

pub struct FsFileStore {
    max_file_size: u64,
}

impl Default for FsFileStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FsFileStore {
    pub fn new() -> Self {
        let max_mb = std::env::var("XCSTRINGS_MAX_FILE_SIZE_MB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(50);

        Self::with_max_file_size(max_mb * 1024 * 1024)
    }

    /// Use a read limit in bytes instead of `XCSTRINGS_MAX_FILE_SIZE_MB`.
    pub fn with_max_file_size(max_file_size: u64) -> Self {
        Self { max_file_size }
    }

    fn validate_path(&self, path: &Path) -> Result<PathBuf, XcStringsError> {
        reject_reserved_sidecar(path)?;
        let is_catalog_symlink = path.extension().and_then(|value| value.to_str())
            == Some("xcstrings")
            && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink());

        // Reject path traversal: check for ".." components BEFORE canonicalization
        for component in path.components() {
            if matches!(component, std::path::Component::ParentDir) {
                return Err(XcStringsError::InvalidPath {
                    path: path.to_path_buf(),
                    reason: "path traversal detected (contains '..')".into(),
                });
            }
        }

        // Canonicalize (works for existing files)
        let canonical = match fs::canonicalize(path) {
            Ok(p) => p,
            Err(_) => {
                // File may not exist yet (write case) — canonicalize parent, append filename
                let parent = path.parent().ok_or_else(|| XcStringsError::InvalidPath {
                    path: path.to_path_buf(),
                    reason: "no parent directory".into(),
                })?;
                let parent = if parent.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    parent
                };
                let filename = path
                    .file_name()
                    .ok_or_else(|| XcStringsError::InvalidPath {
                        path: path.to_path_buf(),
                        reason: "no filename".into(),
                    })?;
                let canonical_parent =
                    fs::canonicalize(parent).map_err(|_| XcStringsError::InvalidPath {
                        path: path.to_path_buf(),
                        reason: "parent directory does not exist".into(),
                    })?;
                canonical_parent.join(filename)
            }
        };

        reject_reserved_sidecar(&canonical)?;
        if is_catalog_symlink
            && canonical.extension().and_then(|value| value.to_str()) != Some("xcstrings")
        {
            return Err(XcStringsError::InvalidPath {
                path: canonical,
                reason: "live .xcstrings alias must resolve to an .xcstrings catalog".into(),
            });
        }
        Ok(canonical)
    }

    fn conditional_identity(&self, path: &Path) -> Result<PathBuf, XcStringsError> {
        let canonical = self.validate_path(path)?;
        if path.extension().and_then(|value| value.to_str()) == Some("xcstrings") {
            return Ok(canonical);
        }
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = path
            .file_name()
            .ok_or_else(|| XcStringsError::InvalidPath {
                path: path.into(),
                reason: "no filename".into(),
            })?;
        let direct = self.validate_path(parent)?.join(name);
        if canonical != direct {
            return Err(XcStringsError::InvalidPath {
                path: path.into(),
                reason: "conditional metadata path must not redirect to another file".into(),
            });
        }
        // Preserve the directory entry identity for metadata outputs/guards.
        // Atomic replacement must never be redirected to a symlink's target.
        Ok(direct)
    }
}

fn reject_reserved_sidecar(path: &Path) -> Result<(), XcStringsError> {
    let reserved = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.ends_with(".xcstrings-mcp.lock") || name.ends_with(".xcstrings-mcp.tmp")
        });
    if reserved {
        Err(XcStringsError::InvalidPath {
            path: path.to_path_buf(),
            reason: "path resolves to a reserved xcstrings-mcp sidecar".into(),
        })
    } else {
        Ok(())
    }
}

impl FileStore for FsFileStore {
    fn submission_queue(&self, path: &Path) -> Result<Option<SubmissionQueue>, XcStringsError> {
        Ok(Some(SubmissionQueue(self.validate_path(path)?)))
    }
    fn file_identity(&self, path: &Path) -> Result<PathBuf, XcStringsError> {
        self.validate_path(path)
    }

    fn read(&self, path: &Path) -> Result<String, XcStringsError> {
        let canonical = self.validate_path(path)?;

        if !canonical.exists() {
            return Err(XcStringsError::FileNotFound { path: canonical });
        }

        let metadata = fs::metadata(&canonical)?;
        let size = metadata.len();
        if size > self.max_file_size {
            return Err(XcStringsError::FileTooLarge {
                size_mb: size / (1024 * 1024),
                max_mb: self.max_file_size / (1024 * 1024),
            });
        }

        let mut content = fs::read_to_string(&canonical)?;
        if content.starts_with('\u{feff}') {
            content.drain(..3);
        }
        Ok(content)
    }

    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, XcStringsError> {
        let canonical = self.validate_path(path)?;

        if !canonical.exists() {
            return Err(XcStringsError::FileNotFound { path: canonical });
        }

        let metadata = fs::metadata(&canonical)?;
        let size = metadata.len();
        if size > self.max_file_size {
            return Err(XcStringsError::FileTooLarge {
                size_mb: size / (1024 * 1024),
                max_mb: self.max_file_size / (1024 * 1024),
            });
        }

        Ok(fs::read(&canonical)?)
    }

    fn check_writable_size(&self, path: &Path, content: &str) -> Result<(), XcStringsError> {
        let size_bytes = content.len() as u64;
        if size_bytes > self.max_file_size {
            return Err(XcStringsError::WriteTooLarge {
                path: path.to_path_buf(),
                size_bytes,
                max_bytes: self.max_file_size,
            });
        }
        Ok(())
    }

    fn check_replaceable(&self, path: &Path) -> Result<(), XcStringsError> {
        atomic_write::writable_target_permissions(path).map(drop)
    }

    fn write(&self, path: &Path, content: &str) -> Result<(), XcStringsError> {
        let canonical = self.validate_path(path)?;
        self.check_writable_size(&canonical, content)?;
        atomic_write::write(&canonical, content, ExpectedContent::Any)?;

        info!("wrote {} bytes to {}", content.len(), canonical.display());
        Ok(())
    }

    fn write_if_matches(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        content: &str,
    ) -> Result<(), XcStringsError> {
        let canonical = self.conditional_identity(path)?;
        self.check_writable_size(&canonical, content)?;
        atomic_write::write(&canonical, content, ExpectedContent::Exact(expected))?;
        info!(
            "conditionally wrote {} bytes to {}",
            content.len(),
            canonical.display()
        );
        Ok(())
    }

    fn write_if_inputs_match(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        inputs: &[FilePrecondition<'_>],
        content: &str,
    ) -> Result<(), XcStringsError> {
        let canonical = self.conditional_identity(path)?;
        self.check_writable_size(&canonical, content)?;
        let identities = inputs
            .iter()
            .map(|input| self.conditional_identity(input.path))
            .collect::<Result<Vec<_>, _>>()?;
        let guards = inputs
            .iter()
            .zip(&identities)
            .map(|(input, path)| FilePrecondition {
                path,
                expected: input.expected,
            })
            .collect::<Vec<_>>();
        atomic_write::write_guarded(&canonical, content, expected, &guards)
    }

    fn lproj_files(&self, root: &Path) -> Result<Vec<PathBuf>, XcStringsError> {
        legacy_files::lproj_files(root)
    }

    fn modified_time(&self, path: &Path) -> Result<SystemTime, XcStringsError> {
        let canonical = self.validate_path(path)?;
        let metadata = fs::metadata(&canonical)?;
        Ok(metadata.modified()?)
    }

    fn exists(&self, path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok()
    }

    fn create_parent_dirs(&self, path: &Path) -> Result<(), XcStringsError> {
        fs::create_dir_all(path.parent().unwrap_or(path))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use tempfile::TempDir;

    #[test]
    fn test_read_write_roundtrip() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("test.xcstrings");
        let store = FsFileStore::new();

        let content = r#"{"sourceLanguage":"en","strings":{},"version":"1.0"}"#;
        store.write(&file_path, content).unwrap();

        let read_back = store.read(&file_path).unwrap();
        assert_eq!(read_back, content);
    }

    #[test]
    fn test_bom_stripping() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("bom.xcstrings");

        let content = "hello world";
        let with_bom = format!("\u{feff}{content}");
        std::fs::write(&file_path, with_bom.as_bytes()).unwrap();

        let store = FsFileStore::new();
        let read_back = store.read(&file_path).unwrap();
        assert_eq!(read_back, content);
    }

    #[test]
    fn test_file_too_large() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("big.xcstrings");
        std::fs::write(&file_path, "ab").unwrap();

        let store = FsFileStore {
            max_file_size: 1, // 1 byte max
        };
        let err = store.read(&file_path).unwrap_err();
        assert!(
            matches!(err, XcStringsError::FileTooLarge { .. }),
            "expected FileTooLarge, got: {err}"
        );
    }

    #[test]
    fn test_path_traversal_rejected() {
        let store = FsFileStore::new();
        // ".." components are rejected before canonicalization
        let result = store.validate_path(Path::new("/tmp/../etc/passwd"));
        assert!(result.is_err(), "path traversal should be rejected");
        let err = result.unwrap_err();
        assert!(
            matches!(err, XcStringsError::InvalidPath { .. }),
            "expected InvalidPath, got: {err}"
        );
    }

    #[test]
    fn test_file_not_found() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("nope.xcstrings");
        let store = FsFileStore::new();

        let err = store.read(&file_path).unwrap_err();
        assert!(
            matches!(err, XcStringsError::FileNotFound { .. }),
            "expected FileNotFound, got: {err}"
        );
    }

    #[test]
    fn test_validate_path_no_parent() {
        let store = FsFileStore::new();
        let result = store.validate_path(Path::new(""));
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_path_parent_not_exists() {
        let store = FsFileStore::new();
        let result = store.validate_path(Path::new("/no_such_parent_dir_xyz/file.txt"));
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(
            matches!(err, XcStringsError::InvalidPath { .. }),
            "expected InvalidPath, got: {err}"
        );
    }

    #[test]
    fn test_write_creates_file() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("new_file.xcstrings");
        let store = FsFileStore::new();

        assert!(!file_path.exists());
        store.write(&file_path, "content").unwrap();
        assert!(file_path.exists());
        assert_eq!(std::fs::read_to_string(&file_path).unwrap(), "content");
    }

    #[test]
    fn test_modified_time() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("timed.xcstrings");
        let store = FsFileStore::new();

        store.write(&file_path, "content").unwrap();
        let mtime = store.modified_time(&file_path).unwrap();
        let elapsed = SystemTime::now().duration_since(mtime).unwrap();
        assert!(elapsed.as_secs() < 5);
    }

    #[test]
    fn test_exists() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("exists.xcstrings");
        let store = FsFileStore::new();

        assert!(!store.exists(&file_path));
        store.write(&file_path, "content").unwrap();
        assert!(store.exists(&file_path));
    }

    #[test]
    fn test_default_impl() {
        let store = FsFileStore::default();
        assert!(!store.exists(Path::new("/nonexistent")));
    }

    #[test]
    fn test_write_uses_sidecar_instead_of_replaceable_target_lock() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("locked.xcstrings");
        let store = FsFileStore::new();

        // Create the file first
        store.write(&file_path, "initial").unwrap();

        // Hold an exclusive lock on the file
        let lock_file = fs::File::open(&file_path).unwrap();
        let fd = lock_file.as_raw_fd();
        // SAFETY: fd is valid, lock_file is alive
        let ret = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(ret, 0, "should acquire lock");

        // Cooperating writers lock a stable sibling, so replacing the target
        // cannot invalidate the lock inode used by other MCP processes.
        store.write(&file_path, "updated").unwrap();

        // Release lock
        // SAFETY: fd is valid, lock_file is alive
        unsafe { libc::flock(fd, libc::LOCK_UN) };
        drop(lock_file);

        let content = store.read(&file_path).unwrap();
        assert_eq!(content, "updated");
    }

    #[test]
    fn test_read_bytes_roundtrip() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("binary.dat");
        let content = b"\x00\x01\x02\xFF\xFE\xFD";
        std::fs::write(&file_path, content).unwrap();

        let store = FsFileStore::new();
        let read_back = store.read_bytes(&file_path).unwrap();
        assert_eq!(read_back, content);
    }

    #[test]
    fn test_read_bytes_file_not_found() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("nope.bin");
        let store = FsFileStore::new();

        let err = store.read_bytes(&file_path).unwrap_err();
        assert!(
            matches!(err, XcStringsError::FileNotFound { .. }),
            "expected FileNotFound, got: {err}"
        );
    }

    #[test]
    fn test_read_bytes_file_too_large() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("big.bin");
        std::fs::write(&file_path, b"ab").unwrap();

        let store = FsFileStore {
            max_file_size: 1, // 1 byte max
        };
        let err = store.read_bytes(&file_path).unwrap_err();
        assert!(
            matches!(err, XcStringsError::FileTooLarge { .. }),
            "expected FileTooLarge, got: {err}"
        );
    }

    #[test]
    fn test_atomic_write_no_orphans() {
        let dir = TempDir::new().unwrap();
        let file_path = dir.path().join("clean.xcstrings");
        let store = FsFileStore::new();

        store.write(&file_path, "content").unwrap();

        // No .tmp files should remain
        let tmp_files: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            tmp_files.is_empty(),
            "orphan tmp files found: {tmp_files:?}"
        );
    }
}
