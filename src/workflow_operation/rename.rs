use std::path::{Path, PathBuf};

use super::{CatalogSnapshot, edit::retry_on_conflict};
use crate::service::{keys, workflow};
use crate::{FileStore, XcStringsError, XcStringsFile};

pub struct RenameOutcome {
    pub identity: PathBuf,
    pub catalog: XcStringsFile,
    /// The key was its own source text, so the text changed with the name.
    pub source_text_changed: bool,
}

/// Rename a key in the catalog together with its records in the sidecar.
///
/// The sidecar is written first. If the catalog write then fails, the old key
/// still exists, so the same call can simply be made again; in the other order
/// it would fail with "key not found" and the records would be stranded.
pub fn rename_key(
    store: &dyn FileStore,
    path: &Path,
    old: &str,
    new: &str,
) -> Result<RenameOutcome, XcStringsError> {
    retry_on_conflict(|| {
        let mut snapshot = CatalogSnapshot::load(store, path)?;
        let source_text_changed = workflow::key_is_source_text(&snapshot.catalog, old);
        // The snapshot stays untouched because the records are compared with it.
        let mut catalog = snapshot.catalog.clone();
        keys::rename_key(&mut catalog, old, new)?;
        let records =
            workflow::rename_records(&snapshot.catalog, &catalog, &snapshot.workflow, old, new)?;
        match records {
            None => {
                snapshot.write_catalog(store, &catalog)?;
            }
            Some(document) => {
                snapshot.write_workflow(store, &document, &snapshot.catalog_bytes)?;
                let renamed = workflow::format_document(&document)?.into_bytes();
                let original = snapshot.workflow_bytes.replace(renamed);
                if let Err(error) = snapshot.write_catalog(store, &catalog) {
                    return Err(undo_sidecar(store, &snapshot, original.as_deref(), error));
                }
            }
        }
        Ok(RenameOutcome {
            identity: snapshot.identity,
            catalog,
            source_text_changed,
        })
    })
}

/// Put the previous sidecar back and return the error to report.
fn undo_sidecar(
    store: &dyn FileStore,
    snapshot: &CatalogSnapshot,
    original: Option<&[u8]>,
    error: XcStringsError,
) -> XcStringsError {
    let undone = original
        .ok_or_else(|| XcStringsError::InvalidFormat("no previous sidecar".into()))
        .and_then(|bytes| {
            let text = std::str::from_utf8(bytes)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
            store.write_if_matches(
                &snapshot.workflow_path,
                snapshot.workflow_bytes.as_deref(),
                text,
            )
        });
    match undone {
        // A conflict is retried from fresh reads, whichever name the sidecar has.
        _ if matches!(error, XcStringsError::ConditionalWriteConflict { .. }) => error,
        Ok(()) => error,
        Err(undo_error) => XcStringsError::InvalidFormat(format!(
            "the key was not renamed: {error}; its source tracking and context already use the new name and could not be restored ({undo_error}). Call rename_key again with the same names to finish"
        )),
    }
}
