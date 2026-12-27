//! FIFO for cooperating submitters. The existing stable catalog lock protects
//! registration only. Never hold it while waiting or during a guarded commit.
use super::atomic_write::{open_stable_lock, stable_lock_path, verify_lock};
use crate::XcStringsError;
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SUFFIX: &str = ".xcstrings-mcp.lock";
const LIMIT: Duration = Duration::from_secs(30);

/// Queue bound to one validated, canonical catalog path.
pub struct SubmissionQueue(pub(super) PathBuf);

pub(crate) struct Ticket {
    path: PathBuf,
    lock: File,
}
impl Drop for Ticket {
    fn drop(&mut self) {
        if verify_lock(&self.path, &self.lock).is_ok() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn try_lock(file: &File) -> std::io::Result<bool> {
    // SAFETY: the borrowed descriptor is open for the entire call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::WouldBlock {
        Ok(false)
    } else {
        Err(error)
    }
}

pub(super) fn acquire(file: &File, start: Instant) -> std::io::Result<()> {
    while !try_lock(file)? {
        if start.elapsed() >= LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "file lock acquisition timed out after 30s",
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

impl SubmissionQueue {
    pub(crate) fn identity(&self) -> &Path {
        &self.0
    }

    pub(crate) async fn enter(self) -> Result<Ticket, XcStringsError> {
        tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let (ticket, earlier) = self.register(start)?;
            // Waiting for every earlier descriptor tolerates a dead middle
            // writer. The pathname may already be reused by another queue.
            for lock in earlier {
                acquire(&lock, start)?;
            }
            verify_lock(&ticket.path, &ticket.lock)?;
            Ok(ticket)
        })
        .await
        .map_err(std::io::Error::other)?
    }

    fn register(&self, start: Instant) -> Result<(Ticket, Vec<File>), XcStringsError> {
        let gate_path = stable_lock_path(&self.0)?;
        let gate = open_stable_lock(&gate_path)?;
        acquire(&gate, start)?;
        verify_lock(&gate_path, &gate)?;
        let directory = self
            .0
            .parent()
            .ok_or_else(|| std::io::Error::other("missing catalog directory"))?;
        let prefix = format!(
            ".{}.submit-",
            self.0.file_name().unwrap_or_default().to_string_lossy()
        );
        let mut earlier = Vec::new();
        let mut next = 0u64;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(number) = name
                .to_str()
                .and_then(|n| n.strip_prefix(&prefix))
                .and_then(|n| n.strip_suffix(SUFFIX))
                .filter(|n| n.len() == 20 && n.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|n| n.parse::<u64>().ok())
            else {
                continue;
            };
            let path = entry.path();
            let file = match OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(&path)
            {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.len() != 0 || metadata.nlink() > 1 {
                return Err(XcStringsError::InvalidPath {
                    path,
                    reason: "unsafe submission ticket".into(),
                });
            }
            if try_lock(&file)? {
                // A killed process leaves an empty, unlocked ticket. A normal
                // exit unlinks before closing, so the name can already be gone.
                if metadata.nlink() != 0 && path.try_exists()? {
                    verify_lock(&path, &file)?;
                    fs::remove_file(path)?;
                }
            } else {
                next = next.max(
                    number
                        .checked_add(1)
                        .ok_or_else(|| std::io::Error::other("submission queue exhausted"))?,
                );
                earlier.push(file);
            }
        }
        let path = directory.join(format!("{prefix}{next:020}{SUFFIX}"));
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        acquire(&lock, start)?;
        Ok((Ticket { path, lock }, earlier))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[tokio::test]
    async fn stale_ticket_does_not_block_and_live_ticket_times_out_without_overtaking() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("Demo.xcstrings");
        let stale = dir
            .path()
            .join(".Demo.xcstrings.submit-00000000000000000042.xcstrings-mcp.lock");
        fs::write(&stale, []).unwrap();
        let owner = SubmissionQueue(path.clone()).enter().await.unwrap();
        assert!(!stale.exists());
        let (second, earlier) = SubmissionQueue(path.clone())
            .register(Instant::now())
            .unwrap();
        let (third, remaining) = SubmissionQueue(path).register(Instant::now()).unwrap();
        assert_eq!(earlier.len(), 1);
        assert_eq!(remaining.len(), 2);
        assert_eq!(
            acquire(&earlier[0], Instant::now() - LIMIT)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::TimedOut
        );
        drop(second);
        assert_eq!(
            remaining
                .iter()
                .filter(|file| try_lock(file).unwrap())
                .count(),
            1
        );
        drop(owner);
        assert_eq!(
            remaining
                .iter()
                .filter(|file| try_lock(file).unwrap())
                .count(),
            2
        );
        drop(third);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn rejects_ticket_with_unexpected_content_and_preserves_bytes() {
        let dir = tempdir().unwrap();
        let ticket = dir
            .path()
            .join(".App.xcstrings.submit-00000000000000000000.xcstrings-mcp.lock");
        fs::write(&ticket, "keep").unwrap();
        let result = SubmissionQueue(dir.path().join("App.xcstrings"))
            .enter()
            .await;
        assert!(matches!(result,Err(XcStringsError::InvalidPath{path,..}) if path==ticket));
        assert_eq!(fs::read(ticket).unwrap(), b"keep");
    }

    #[tokio::test]
    async fn rejects_symlink_ticket_without_touching_target() {
        let dir = tempdir().unwrap();
        let target = dir.path().join("target");
        fs::write(&target, "keep").unwrap();
        let ticket = dir
            .path()
            .join(".App.xcstrings.submit-00000000000000000000.xcstrings-mcp.lock");
        symlink(&target, &ticket).unwrap();
        let result = SubmissionQueue(dir.path().join("App.xcstrings"))
            .enter()
            .await;
        assert!(matches!(result,Err(XcStringsError::Io(e)) if e.raw_os_error()==Some(libc::ELOOP)));
        assert_eq!(fs::read(target).unwrap(), b"keep");
    }
}
