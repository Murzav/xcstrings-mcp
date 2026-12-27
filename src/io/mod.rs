pub mod broker;
pub(crate) mod job_state;
mod submission;
pub use submission::SubmissionQueue;
mod atomic_write;
pub mod fs;
#[cfg(test)]
mod guard_contract_tests;
mod legacy_files;

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::error::XcStringsError;

/// An exact input snapshot that must remain unchanged until a guarded write commits.
pub struct FilePrecondition<'a> {
    pub path: &'a Path,
    pub expected: Option<&'a [u8]>,
}

pub trait FileStore: Send + Sync {
    /// Opt in only for native local filesystem stores with this byte limit.
    fn job_file_limit(&self) -> Option<u64> {
        None
    }
    /// Filesystem stores can serialize native translation submissions across processes.
    /// Other stores continue to rely on atomic input checks at commit.
    fn submission_queue(&self, _path: &Path) -> Result<Option<SubmissionQueue>, XcStringsError> {
        Ok(None)
    }
    /// Stable cache identity for a path. Stores without alias awareness retain
    /// the caller's spelling; filesystem stores should canonicalize aliases.
    fn file_identity(&self, path: &Path) -> Result<PathBuf, XcStringsError> {
        Ok(path.to_path_buf())
    }
    fn read(&self, path: &Path) -> Result<String, XcStringsError>;
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, XcStringsError>;
    /// Refuse content that this store would later refuse to read. Stores without
    /// a read limit accept everything.
    fn check_writable_size(&self, path: &Path, content: &str) -> Result<(), XcStringsError> {
        let _ = (path, content);
        Ok(())
    }
    /// Refuse a target that exists and may not be modified, so that an operation
    /// on several files can stop before its first write.
    fn check_replaceable(&self, path: &Path) -> Result<(), XcStringsError> {
        let _ = path;
        Ok(())
    }
    fn write(&self, path: &Path, content: &str) -> Result<(), XcStringsError>;
    /// Atomically write only if the target still contains `expected` bytes.
    /// `None` means that no filesystem entry may exist at the target, including
    /// a dangling symlink. Implementations that cannot provide one indivisible
    /// compare-and-write operation must fail closed.
    fn write_if_matches(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        content: &str,
    ) -> Result<(), XcStringsError> {
        let _ = (expected, content);
        Err(XcStringsError::ConditionalWriteUnsupported {
            path: path.to_path_buf(),
        })
    }
    /// Compare the output and every input under one ordered lock set, then replace
    /// only the output. A sequence of independent comparisons is not sufficient.
    fn write_if_inputs_match(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        inputs: &[FilePrecondition<'_>],
        content: &str,
    ) -> Result<(), XcStringsError> {
        let _ = (expected, inputs, content);
        Err(XcStringsError::ConditionalWriteUnsupported {
            path: path.to_path_buf(),
        })
    }
    /// Files directly inside the `.lproj` directories below `root`, except
    /// `Base.lproj`. Must end on trees with symlink cycles.
    fn lproj_files(&self, root: &Path) -> Result<Vec<PathBuf>, XcStringsError> {
        Err(XcStringsError::InvalidPath {
            path: root.to_path_buf(),
            reason: "this file store cannot list directories".into(),
        })
    }
    fn modified_time(&self, path: &Path) -> Result<SystemTime, XcStringsError>;
    fn exists(&self, path: &Path) -> bool;
    fn create_parent_dirs(&self, path: &Path) -> Result<(), XcStringsError>;
}
