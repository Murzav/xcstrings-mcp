//! Per-user, disposable translation leases. Catalogs remain authoritative.
use super::atomic_write::{self, ExpectedContent, open_stable_lock, verify_lock};
use crate::{XcStringsError, service::semantic_merge::fingerprint};
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_REGISTRY: u64 = 128 * 1024 * 1024;

pub(crate) fn directory() -> Result<PathBuf, XcStringsError> {
    // SAFETY: geteuid has no preconditions or arguments.
    let uid = unsafe { libc::geteuid() };
    let dir = PathBuf::from(format!("/tmp/xcjobs-{uid}"));
    match DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let metadata = fs::symlink_metadata(&dir)?;
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o777 != 0o700 {
        return Err(XcStringsError::InvalidPath {
            path: dir,
            reason:
                "unsafe translation job directory; expected private mode 0700 owned by current user"
                    .into(),
        });
    }
    Ok(dir)
}

pub(crate) fn now() -> Result<u64, XcStringsError> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs())
}

pub(crate) fn id() -> Result<String, XcStringsError> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

pub(crate) struct Locked {
    _lock: File,
    path: PathBuf,
    pub bytes: Option<Vec<u8>>,
}

impl Locked {
    pub fn load(identity: &Path) -> Result<Self, XcStringsError> {
        let dir = directory()?;
        let name = fingerprint(identity.as_os_str().as_encoded_bytes());
        let path = dir.join(format!("{name}.jobs-v1.json"));
        let gate = dir.join(format!("{name}.jobs-v1.xcstrings-mcp.lock"));
        let lock = open_stable_lock(&gate)?;
        atomic_write::lock_exclusive(&lock)?;
        verify_lock(&gate, &lock)?;
        let bytes = match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() && m.nlink() == 1 && m.len() <= MAX_REGISTRY => {
                Some(super::fs::read_regular(&path, MAX_REGISTRY)?)
            }
            Ok(_) => {
                return Err(XcStringsError::InvalidPath {
                    path,
                    reason: "unsafe or oversized translation registry".into(),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            _lock: lock,
            path,
            bytes,
        })
    }

    pub fn save(&self, text: &str) -> Result<(), XcStringsError> {
        if text.len() as u64 > MAX_REGISTRY {
            return Err(XcStringsError::InvalidFormat(
                "translation registry exceeds 128 MiB; release unused batches or reduce limit"
                    .into(),
            ));
        }
        atomic_write::write(
            &self.path,
            text,
            ExpectedContent::Exact(self.bytes.as_deref()),
        )
    }
}

/// Recheck the glossary bytes together with the catalog and its workflow.
/// The advisory policy can live in a read-only directory, so never lock it.
pub(crate) fn write_catalog(
    store: &dyn crate::FileStore,
    snapshot: &crate::workflow_operation::CatalogSnapshot,
    guidance: &crate::guidance_operation::GuidanceSnapshot,
) -> Result<(), XcStringsError> {
    use super::FilePrecondition;
    let content = crate::service::formatter::format_xcstrings(&snapshot.catalog)?;
    store.check_writable_size(&snapshot.identity, &content)?;
    let policy = guidance
        .identity
        .as_deref()
        .filter(|_| guidance.revision.is_some())
        .map(|path| FilePrecondition {
            path,
            expected: guidance.raw_bytes.as_deref(),
        });
    let workflow = FilePrecondition {
        path: &snapshot.workflow_path,
        expected: snapshot.workflow_bytes.as_deref(),
    };
    for path in [&snapshot.identity, &snapshot.workflow_path]
        .into_iter()
        .map(PathBuf::as_path)
        .chain(policy.iter().map(|p| p.path))
    {
        if store.file_identity(path)? != path {
            return Err(XcStringsError::InvalidPath {
                path: path.into(),
                reason: "translation input identity changed".into(),
            });
        }
    }
    atomic_write::write_guarded(
        &snapshot.identity,
        &content,
        Some(&snapshot.catalog_bytes),
        &[workflow],
        policy,
    )
}
