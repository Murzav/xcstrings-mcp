use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{FilePrecondition, fs::read_regular, submission::acquire};
use crate::error::XcStringsError;

#[derive(Clone, Copy)]
pub(super) enum ExpectedContent<'a> {
    Any,
    Exact(Option<&'a [u8]>),
}

pub(super) fn write(
    target: &Path,
    content: &str,
    expected: ExpectedContent<'_>,
) -> Result<(), XcStringsError> {
    write_with_replace(target, content, expected, |temp, target| {
        fs::rename(temp, target)
    })
}

fn write_with_replace(
    target: &Path,
    content: &str,
    expected: ExpectedContent<'_>,
    replace: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), XcStringsError> {
    let lock_path = stable_lock_path(target)?;
    let lock_file = open_stable_lock(&lock_path)?;
    lock_exclusive(&lock_file)?;
    verify_lock(&lock_path, &lock_file)?;
    write_locked(target, content, expected, std::iter::empty(), replace)
}

pub(super) fn write_guarded(
    target: &Path,
    content: &str,
    expected: Option<&[u8]>,
    inputs: &[FilePrecondition<'_>],
    advisory: Option<FilePrecondition<'_>>,
) -> Result<(), XcStringsError> {
    let mut paths = Vec::with_capacity(inputs.len() + 1);
    paths.push(target);
    paths.extend(inputs.iter().map(|input| input.path));
    paths.sort_unstable();
    if paths.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(XcStringsError::InvalidPath {
            path: target.to_path_buf(),
            reason: "guarded write inputs must have distinct canonical identities".into(),
        });
    }
    // Open first: case/normalization aliases can name one inode even when an
    // absent target has distinct canonical-parent plus filename spellings.
    let mut locks = Vec::with_capacity(paths.len());
    for path in paths {
        let lock_path = stable_lock_path(path)?;
        let lock = open_stable_lock(&lock_path)?;
        let metadata = lock.metadata()?;
        locks.push(((metadata.dev(), metadata.ino()), lock, lock_path));
    }
    locks.sort_unstable_by_key(|(identity, ..)| *identity);
    if locks.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(XcStringsError::InvalidPath {
            path: target.to_path_buf(),
            reason: "guarded write inputs share a physical lock identity".into(),
        });
    }
    // Physical identity gives every cooperating process the same ordering.
    // Keep every descriptor alive until replacement completes.
    let start = Instant::now();
    for (_, lock, path) in &locks {
        acquire(lock, start)?;
        verify_lock(path, lock)?;
    }
    // A read-only glossary may live in a directory where we cannot create
    // sidecars. Check its snapshot at both preflight and commit.
    let checks = || inputs.iter().chain(advisory.as_ref());
    for input in checks() {
        compare_expected(input.path, ExpectedContent::Exact(input.expected))?;
    }
    write_locked(
        target,
        content,
        ExpectedContent::Exact(expected),
        checks(),
        |temp, target| fs::rename(temp, target),
    )
}

fn write_locked<'a>(
    target: &Path,
    content: &str,
    expected: ExpectedContent<'_>,
    inputs: impl Iterator<Item = &'a FilePrecondition<'a>>,
    replace: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), XcStringsError> {
    let directory = target.parent().ok_or_else(|| XcStringsError::InvalidPath {
        path: target.to_path_buf(),
        reason: "no parent directory".into(),
    })?;

    let temp_path = stable_temp_path(target)?;
    cleanup_orphan(&temp_path)?;
    compare_expected(target, expected)?;
    let permissions = writable_target_permissions(target)?;
    // An editor may ignore advisory locks during the temp file write.
    // Recheck after fsync, as close as possible to the atomic rename.
    let result = write_and_replace(
        &temp_path,
        target,
        directory,
        content,
        permissions,
        |temp, target| {
            for input in inputs {
                compare_expected(input.path, ExpectedContent::Exact(input.expected))?;
            }
            compare_expected(target, expected)?;
            replace(temp, target)?;
            Ok(())
        },
    );
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

pub(super) fn open_stable_lock(lock_path: &Path) -> Result<fs::File, XcStringsError> {
    match fs::symlink_metadata(lock_path) {
        Ok(metadata) => validate_lock_metadata(lock_path, &metadata)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock_path)
        .map_err(|error| {
            if error.raw_os_error() == Some(libc::ELOOP) {
                invalid_lock(lock_path)
            } else {
                error.into()
            }
        })?;
    verify_lock(lock_path, &file)?;
    Ok(file)
}

pub(super) fn verify_lock(lock_path: &Path, file: &fs::File) -> Result<(), XcStringsError> {
    let opened = file.metadata()?;
    let linked = fs::symlink_metadata(lock_path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            invalid_lock(lock_path)
        } else {
            error.into()
        }
    })?;
    validate_lock_metadata(lock_path, &opened)?;
    validate_lock_metadata(lock_path, &linked)?;
    if opened.dev() != linked.dev() || opened.ino() != linked.ino() {
        return Err(invalid_lock(lock_path));
    }
    Ok(())
}

fn validate_lock_metadata(lock_path: &Path, metadata: &fs::Metadata) -> Result<(), XcStringsError> {
    if metadata.file_type().is_file() && metadata.nlink() == 1 {
        Ok(())
    } else {
        Err(invalid_lock(lock_path))
    }
}

fn invalid_lock(lock_path: &Path) -> XcStringsError {
    XcStringsError::InvalidPath {
        path: lock_path.to_path_buf(),
        reason: "stable lock must be a uniquely linked regular sidecar".into(),
    }
}

fn stable_temp_path(target: &Path) -> Result<PathBuf, XcStringsError> {
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| XcStringsError::InvalidPath {
            path: target.to_path_buf(),
            reason: "filename is not valid UTF-8".into(),
        })?;
    Ok(target.with_file_name(format!(".{file_name}.xcstrings-mcp.tmp")))
}

fn cleanup_orphan(temp_path: &Path) -> Result<(), XcStringsError> {
    match fs::symlink_metadata(temp_path) {
        Ok(metadata) if metadata.file_type().is_file() => {
            fs::remove_file(temp_path)?;
            Ok(())
        }
        Ok(_) => Err(XcStringsError::InvalidPath {
            path: temp_path.to_path_buf(),
            reason: "target-owned temp path is not a regular file".into(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn stable_lock_path(target: &Path) -> Result<PathBuf, XcStringsError> {
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| XcStringsError::InvalidPath {
            path: target.to_path_buf(),
            reason: "filename is not valid UTF-8".into(),
        })?;
    Ok(target.with_file_name(format!("{file_name}.xcstrings-mcp.lock")))
}

pub(super) fn lock_exclusive(file: &fs::File) -> Result<(), XcStringsError> {
    acquire(file, Instant::now())?;
    Ok(())
}

fn compare_expected(target: &Path, expected: ExpectedContent<'_>) -> Result<(), XcStringsError> {
    let ExpectedContent::Exact(expected) = expected else {
        return Ok(());
    };
    let actual_exists = match fs::symlink_metadata(target) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink()
                && target.extension().and_then(|value| value.to_str()) != Some("xcstrings")
                && expected.is_some()
            {
                return Err(XcStringsError::InvalidPath {
                    path: target.into(),
                    reason: "conditional metadata path must not redirect to another file".into(),
                });
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    let matches = match expected {
        None => !actual_exists,
        Some(bytes) if actual_exists => match read_regular(target, bytes.len() as u64) {
            Ok(actual) => actual == bytes,
            Err(XcStringsError::FileNotFound { .. } | XcStringsError::FileTooLarge { .. }) => false,
            Err(error) => return Err(error),
        },
        Some(_) => false,
    };
    if matches {
        return Ok(());
    }
    Err(XcStringsError::ConditionalWriteConflict {
        path: target.to_path_buf(),
        expected_exists: expected.is_some(),
        actual_exists,
    })
}

/// Permissions the replacement must keep, or `None` when the target is new.
///
/// A rename needs write access to the directory only, so without this check it
/// would replace a file the user is not allowed to modify.
pub(super) fn writable_target_permissions(
    target: &Path,
) -> Result<Option<fs::Permissions>, XcStringsError> {
    let permissions = match fs::metadata(target) {
        Ok(metadata) if metadata.is_file() => metadata.permissions(),
        Ok(_) => return Err(invalid_target(target)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // Root may open a 0444 file for writing; the mode still states the intent.
    let opened = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(target);
    let denied = matches!(
        &opened,
        Err(error) if matches!(
            error.kind(),
            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
        )
    );
    if permissions.readonly() || denied {
        return Err(XcStringsError::ReadOnlyFile {
            path: target.to_path_buf(),
        });
    }
    let metadata = opened?.metadata()?;
    if !metadata.is_file() {
        return Err(invalid_target(target));
    }
    Ok(Some(metadata.permissions()))
}

fn invalid_target(target: &Path) -> XcStringsError {
    XcStringsError::InvalidPath {
        path: target.into(),
        reason: "replacement target must be a regular file".into(),
    }
}

fn write_and_replace(
    temp_path: &Path,
    target: &Path,
    directory: &Path,
    content: &str,
    permissions: Option<fs::Permissions>,
    replace: impl FnOnce(&Path, &Path) -> Result<(), XcStringsError>,
) -> Result<(), XcStringsError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    if permissions.is_some() {
        // Never expose a private catalog through a briefly readable temp file.
        options.mode(0o600);
    }
    let mut file = options.open(temp_path)?;
    if let Some(permissions) = permissions {
        file.set_permissions(permissions)?;
    }
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    let parent = fs::File::open(directory)?;
    replace(temp_path, target)?;
    parent.sync_all().map_err(|error| {
        std::io::Error::new(error.kind(), format!(
            "replacement completed but directory sync failed, durability unknown; verify file and operation status before retrying: {error}"
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn missing_sync_directory_fails_before_replacing_the_target() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("App.xcstrings");
        fs::write(&target, b"before").unwrap();
        let result = write_and_replace(
            &dir.path().join("draft.tmp"),
            &target,
            &dir.path().join("missing"),
            "after",
            None,
            |from, to| Ok(fs::rename(from, to)?),
        );
        assert!(
            matches!(result, Err(XcStringsError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound)
        );
        assert_eq!(fs::read(target).unwrap(), b"before");
    }

    #[test]
    fn changed_advisory_aborts_without_creating_a_glossary_lock() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("App.xcstrings");
        let path = dir.path().join("glossary.json");
        fs::write(&target, b"old").unwrap();
        fs::write(&path, b"changed").unwrap();
        let advisory = FilePrecondition {
            path: &path,
            expected: Some(b"prior"),
        };

        let error = write_guarded(&target, "new", Some(b"old"), &[], Some(advisory)).unwrap_err();

        assert!(matches!(error, XcStringsError::ConditionalWriteConflict {
            path: conflict, expected_exists: true, actual_exists: true
        } if conflict == path));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read(&path).unwrap(), b"changed");
        assert!(!stable_lock_path(&path).unwrap().exists());
    }

    #[test]
    fn matching_advisory_does_not_require_a_glossary_lock() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("App.xcstrings");
        let path = dir.path().join("glossary.json");
        fs::write(&path, b"policy").unwrap();
        let advisory = FilePrecondition {
            path: &path,
            expected: Some(b"policy"),
        };

        write_guarded(&target, "new", None, &[], Some(advisory)).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(fs::read(&path).unwrap(), b"policy");
        assert!(!stable_lock_path(&path).unwrap().exists());
    }

    #[test]
    fn absent_advisory_needs_no_parent_directory() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("App.xcstrings");
        let path = dir.path().join("missing/glossary.json");
        let advisory = FilePrecondition {
            path: &path,
            expected: None,
        };

        write_guarded(&target, "new", None, &[], Some(advisory)).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert!(!dir.path().join("missing").exists());
    }

    #[test]
    fn injected_replace_failure_after_temp_creation_cleans_temp_and_preserves_target() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("output.xcstrings");
        fs::write(&target, b"original").unwrap();
        let error = write_with_replace(
            &target,
            "complete replacement",
            ExpectedContent::Exact(Some(b"original")),
            |_temp, _target| Err(std::io::Error::other("injected replace failure")),
        )
        .unwrap_err();

        assert!(error.to_string().contains("injected replace failure"));
        assert_eq!(fs::read(&target).unwrap(), b"original");
        let entries = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            entries
                .iter()
                .any(|name| name.ends_with(".xcstrings-mcp.lock"))
        );
        assert!(!entries.iter().any(|name| name.ends_with(".tmp")));
    }
}
