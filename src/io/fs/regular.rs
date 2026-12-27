use crate::error::XcStringsError;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Open the canonical path without waiting for a FIFO writer, then validate
/// the descriptor used for the read. The file may grow after metadata().
pub(in crate::io) fn read_regular(path: &Path, max: u64) -> Result<Vec<u8>, XcStringsError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => XcStringsError::FileNotFound { path: path.into() },
            // A dangling alias cannot be canonicalized. Keep the missing-file
            // result without following a newly substituted link on open.
            _ if error.raw_os_error() == Some(libc::ELOOP) && !path.exists() => {
                XcStringsError::FileNotFound { path: path.into() }
            }
            _ => error.into(),
        })?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(XcStringsError::InvalidPath {
            path: path.into(),
            reason: "input must be a regular file".into(),
        });
    }
    let check_size = |size| {
        if size > max {
            Err(XcStringsError::FileTooLarge {
                size_mb: size / (1024 * 1024),
                max_mb: max / (1024 * 1024),
            })
        } else {
            Ok(())
        }
    };
    check_size(metadata.len())?;
    let mut bytes = Vec::with_capacity(metadata.len().min(128 * 1024 * 1024) as usize);
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    check_size(bytes.len() as u64)?;
    Ok(bytes)
}
