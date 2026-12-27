use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::FilePrecondition;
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
    write_locked(target, content, expected, &[], replace)
}

pub(super) fn write_guarded(
    target: &Path,
    content: &str,
    expected: Option<&[u8]>,
    inputs: &[FilePrecondition<'_>],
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
    for (_, lock, path) in &locks {
        lock_exclusive(lock)?;
        verify_lock(path, lock)?;
    }
    for input in inputs {
        compare_expected(input.path, ExpectedContent::Exact(input.expected))?;
    }
    write_locked(
        target,
        content,
        ExpectedContent::Exact(expected),
        inputs,
        |temp, target| fs::rename(temp, target),
    )
}

fn write_locked(
    target: &Path,
    content: &str,
    expected: ExpectedContent<'_>,
    inputs: &[FilePrecondition<'_>],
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

fn lock_exclusive(file: &fs::File) -> Result<(), XcStringsError> {
    // SAFETY: `file` owns a valid descriptor for the full duration of this call.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().into())
    }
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
    let actual = if actual_exists {
        match fs::read(target) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        }
    } else {
        None
    };
    let matches = match expected {
        None => !actual_exists,
        Some(expected) => actual.as_deref() == Some(expected),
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
        Ok(metadata) => metadata.permissions(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // Root may open a 0444 file for writing; the mode still states the intent.
    let opened = OpenOptions::new().write(true).open(target);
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
    opened?;
    Ok(Some(permissions))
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
    replace(temp_path, target)?;
    fs::File::open(directory)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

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
