//! Catalog edits that never overwrite a change made by another process.
use std::path::{Path, PathBuf};

use super::utf8_text;
use crate::service::{formatter, parser};
use crate::{FileStore, XcStringsError, XcStringsFile};

/// Every lost race means that another writer succeeded, so a short bound is
/// enough unless something rewrites the catalog without pause.
const MAX_ATTEMPTS: usize = 10;

/// What a change wants to report, and whether the catalog must be written.
pub struct Change<T> {
    pub value: T,
    pub write: bool,
}

pub struct EditOutcome<T> {
    pub value: T,
    pub identity: PathBuf,
    /// The catalog now on disk, when this call wrote it.
    pub written: Option<XcStringsFile>,
}

/// Read a catalog, apply `change` and write it back only if nobody else wrote
/// the file in between; otherwise start again from the new content.
///
/// Use it only for a change that depends on nothing but the catalog it is
/// given: applied to newer content it equals the same call made a moment later.
/// A change based on earlier reads needs `CatalogSnapshot::write_catalog`.
pub fn edit_catalog<T>(
    store: &dyn FileStore,
    path: &Path,
    change: impl Fn(&mut XcStringsFile) -> Result<Change<T>, XcStringsError>,
) -> Result<EditOutcome<T>, XcStringsError> {
    let identity = store.file_identity(path)?;
    retry_on_conflict(|| {
        let bytes = store.read_bytes(&identity)?;
        let mut catalog = parser::parse(utf8_text(&bytes)?)?;
        let Change { value, write } = change(&mut catalog)?;
        if write {
            replace_catalog(store, &identity, Some(&bytes), &catalog)?;
        }
        Ok(EditOutcome {
            value,
            identity: identity.clone(),
            written: write.then_some(catalog),
        })
    })
}

/// Repeat `attempt` while it loses a race; the last conflict reaches the caller.
pub(super) fn retry_on_conflict<T>(
    mut attempt: impl FnMut() -> Result<T, XcStringsError>,
) -> Result<T, XcStringsError> {
    for _ in 1..MAX_ATTEMPTS {
        match attempt() {
            Err(XcStringsError::ConditionalWriteConflict { .. }) => {}
            result => return result,
        }
    }
    attempt()
}

/// A catalog that may not exist yet, with the bytes a later write must match.
pub struct OptionalCatalog {
    pub bytes: Option<Vec<u8>>,
    pub catalog: Option<XcStringsFile>,
}

pub fn read_optional_catalog(
    store: &dyn FileStore,
    path: &Path,
) -> Result<OptionalCatalog, XcStringsError> {
    if !store.exists(path) {
        return Ok(OptionalCatalog {
            bytes: None,
            catalog: None,
        });
    }
    let bytes = store.read_bytes(path)?;
    let catalog = parser::parse(utf8_text(&bytes)?)?;
    Ok(OptionalCatalog {
        bytes: Some(bytes),
        catalog: Some(catalog),
    })
}

/// Write a catalog only if the file still holds `expected` (`None`: no file).
pub fn replace_catalog(
    store: &dyn FileStore,
    path: &Path,
    expected: Option<&[u8]>,
    catalog: &XcStringsFile,
) -> Result<(), XcStringsError> {
    store.write_if_matches(path, expected, &formatter::format_xcstrings(catalog)?)
}
