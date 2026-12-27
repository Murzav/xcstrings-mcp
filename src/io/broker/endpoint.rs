use crate::XcStringsError;
use crate::io::atomic_write::{open_stable_lock, verify_lock};
use crate::io::job_state::directory;
use crate::service::semantic_merge::fingerprint;
use std::fs::{self, File, Metadata, Permissions};
use std::io::{self, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::net::{UnixListener, UnixStream};
use tokio::time::sleep;

pub(super) struct Endpoint(PathBuf);

pub(super) struct Owner<'a> {
    pub listener: UnixListener,
    endpoint: &'a Endpoint,
    identity: (u64, u64),
    _lock: File,
}

impl Drop for Owner<'_> {
    fn drop(&mut self) {
        self.endpoint.remove_if_same(self.identity);
    }
}

impl Endpoint {
    pub fn new(catalog: &Path) -> Result<Self, XcStringsError> {
        if catalog.canonicalize()?.as_os_str() != catalog.as_os_str() {
            return Err(XcStringsError::InvalidPath {
                path: catalog.into(),
                reason: "worker requires a canonical catalog path".into(),
            });
        }
        // Keep sun_path short even for long, non-ASCII project paths.
        let digest = fingerprint(catalog.as_os_str().as_encoded_bytes());
        Ok(Self(directory()?.join(format!("{digest}.sock"))))
    }

    fn metadata(&self) -> io::Result<Option<Metadata>> {
        let metadata = match fs::symlink_metadata(&self.0) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // SAFETY: geteuid has no arguments or preconditions.
        let uid = unsafe { libc::geteuid() };
        if !metadata.file_type().is_socket() || metadata.uid() != uid || metadata.nlink() != 1 {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "unsafe worker socket path",
            ));
        }
        Ok(Some(metadata))
    }

    fn remove_if_same(&self, identity: (u64, u64)) {
        if let Ok(Some(meta)) = self.metadata()
            && (meta.dev(), meta.ino()) == identity
        {
            let _ = fs::remove_file(&self.0);
        }
    }

    async fn connect(&self) -> io::Result<Option<UnixStream>> {
        if self.metadata()?.is_none() {
            return Ok(None);
        }
        match UnixStream::connect(&self.0).await {
            Ok(stream) => Ok(Some(stream)),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn connect_or_launch(&self, catalog: &Path) -> Result<UnixStream, XcStringsError> {
        // Only one client launches a child. Other clients can use its socket
        // immediately, even before the launcher releases the startup gate.
        let mut launcher = None;
        loop {
            if let Some(stream) = self.connect().await? {
                return Ok(stream);
            }
            if let Some((_, child)) = &launcher {
                if std::thread::JoinHandle::is_finished(child) {
                    return Err(io::Error::other("translation worker exited during startup").into());
                }
            } else if let Some(gate) = try_lock(&self.0.with_extension("startup"))? {
                if let Some(stream) = self.connect().await? {
                    return Ok(stream);
                }
                launcher = Some((gate, super::launch::spawn(catalog)?));
            }
            sleep(Duration::from_millis(10)).await;
        }
    }

    pub async fn bind(&self) -> Result<Owner<'_>, XcStringsError> {
        let lock = try_lock(&self.0.with_extension("owner"))?
            .ok_or_else(|| io::Error::other("catalog already has a translation worker"))?;
        if let Some(meta) = self.metadata()? {
            if self.connect().await?.is_some() {
                return Err(io::Error::other("translation socket already in use").into());
            }
            self.remove_if_same((meta.dev(), meta.ino()));
        }
        let listener = UnixListener::bind(&self.0)?;
        let meta = self
            .metadata()?
            .ok_or(ErrorKind::NotFound)
            .map_err(io::Error::from)?;
        let owner = Owner {
            listener,
            endpoint: self,
            identity: (meta.dev(), meta.ino()),
            _lock: lock,
        };
        fs::set_permissions(&self.0, Permissions::from_mode(0o600))?;
        Ok(owner)
    }
}

fn try_lock(path: &Path) -> Result<Option<File>, XcStringsError> {
    let file = open_stable_lock(path)?;
    // SAFETY: the lock file remains open for the duration of this call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        if error.kind() == ErrorKind::WouldBlock {
            return Ok(None);
        }
        return Err(error.into());
    }
    verify_lock(path, &file)?;
    Ok(Some(file))
}
