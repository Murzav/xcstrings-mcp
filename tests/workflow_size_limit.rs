//! A write must never leave a file that the same server refuses to read.
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;
use xcstrings_mcp::io::fs::FsFileStore;
use xcstrings_mcp::model::workflow::SyncMode;
use xcstrings_mcp::workflow_operation::sync::{SyncRequest, SyncResult, synchronize};
use xcstrings_mcp::workflow_operation::{CatalogSnapshot, sidecar_path};
use xcstrings_mcp::{FileStore, XcStringsError};

const CATALOG: &str = r#"{"sourceLanguage":"en","version":"1.0","strings":{"save":{"localizations":{
    "en":{"stringUnit":{"state":"translated","value":"Save"}},
    "de":{"stringUnit":{"state":"translated","value":"Sichern"}},
    "fr":{"stringUnit":{"state":"translated","value":"Enregistrer"}}}}}}"#;

fn project() -> (TempDir, PathBuf, PathBuf) {
    let dir = TempDir::new().unwrap();
    let catalog = fs::canonicalize(dir.path())
        .unwrap()
        .join("Localizable.xcstrings");
    fs::write(&catalog, CATALOG).unwrap();
    let sidecar = sidecar_path(&catalog).unwrap();
    (dir, catalog, sidecar)
}

fn apply(store: &dyn FileStore, path: &Path) -> Result<SyncResult, XcStringsError> {
    let expected = CatalogSnapshot::load(store, path)?.revisions();
    let request = SyncRequest {
        mode: SyncMode::Review,
        dry_run: false,
        expected: Some(expected),
    };
    synchronize(store, path, &request)
}

fn preview(store: &dyn FileStore, path: &Path) -> Result<SyncResult, XcStringsError> {
    let request = SyncRequest {
        mode: SyncMode::Review,
        dry_run: true,
        expected: None,
    };
    synchronize(store, path, &request)
}

/// Sizes that a sync of [`CATALOG`] writes: catalog, then sidecar.
fn written_sizes() -> (u64, u64) {
    let (_dir, catalog, sidecar) = project();
    apply(&FsFileStore::new(), &catalog).unwrap();
    let size = |path| fs::metadata(path).unwrap().len();
    (size(&catalog), size(&sidecar))
}

#[test]
fn sync_refuses_an_unreadable_sidecar_before_touching_the_catalog() {
    let (catalog_size, sidecar_size) = written_sizes();
    assert!(catalog_size < sidecar_size);
    let (_dir, catalog, sidecar) = project();
    let store = FsFileStore::with_max_file_size(sidecar_size - 1);

    let error = apply(&store, &catalog).unwrap_err();

    assert_eq!(
        error.to_string(),
        format!(
            "nothing was written: {} would be {sidecar_size} bytes, over the {} byte limit for \
             reading it back; raise XCSTRINGS_MAX_FILE_SIZE_MB to allow it",
            sidecar.display(),
            sidecar_size - 1
        )
    );
    assert_eq!(fs::read_to_string(&catalog).unwrap(), CATALOG);
    assert!(!sidecar.exists());
}

#[test]
fn sync_refuses_an_unreadable_catalog() {
    let (catalog_size, _) = written_sizes();
    let (_dir, catalog, sidecar) = project();
    let store = FsFileStore::with_max_file_size(catalog_size - 1);

    let error = apply(&store, &catalog).unwrap_err();

    assert!(
        matches!(&error, XcStringsError::WriteTooLarge { path, size_bytes, max_bytes }
            if *path == catalog && *size_bytes == catalog_size && *max_bytes == catalog_size - 1),
        "{error}"
    );
    assert_eq!(fs::read_to_string(&catalog).unwrap(), CATALOG);
    assert!(!sidecar.exists());
}

#[test]
fn sidecar_of_exactly_the_limit_is_written_and_read_back() {
    let (_, sidecar_size) = written_sizes();
    let (_dir, catalog, sidecar) = project();
    let store = FsFileStore::with_max_file_size(sidecar_size);

    let result = apply(&store, &catalog).unwrap();

    assert!(result.catalog_written && result.checkpoint_written);
    assert_eq!(fs::metadata(&sidecar).unwrap().len(), sidecar_size);
    assert_eq!(
        CatalogSnapshot::load(&store, &catalog)
            .unwrap()
            .workflow
            .pending_review
            .len(),
        2
    );
}

#[test]
fn single_file_writers_refuse_unreadable_results() {
    let (_dir, catalog, sidecar) = project();
    let store = FsFileStore::with_max_file_size(CATALOG.len() as u64);
    let snapshot = CatalogSnapshot::load(&store, &catalog).unwrap();
    let mut grown = snapshot.catalog.clone();
    grown.version = "x".repeat(CATALOG.len());
    let mut document = snapshot.workflow.clone();
    document
        .extra
        .insert("note".into(), "x".repeat(CATALOG.len()).into());

    let catalog_error = snapshot.write_catalog(&store, &grown).unwrap_err();
    let sidecar_error = snapshot
        .write_workflow(&store, &document, &snapshot.catalog_bytes)
        .unwrap_err();

    assert!(
        matches!(&catalog_error, XcStringsError::WriteTooLarge { path, .. } if *path == catalog),
        "{catalog_error}"
    );
    assert!(
        matches!(&sidecar_error, XcStringsError::WriteTooLarge { path, .. } if *path == sidecar),
        "{sidecar_error}"
    );
    assert_eq!(fs::read_to_string(&catalog).unwrap(), CATALOG);
    assert!(!sidecar.exists());
}

#[test]
fn preview_refuses_exactly_what_apply_would_refuse() {
    let (catalog_size, sidecar_size) = written_sizes();
    for limit in [catalog_size - 1, sidecar_size - 1] {
        let (_dir, catalog, sidecar) = project();
        let store = FsFileStore::with_max_file_size(limit);

        let previewed = preview(&store, &catalog).unwrap_err();
        let applied = apply(&store, &catalog).unwrap_err();

        assert!(
            matches!(&previewed, XcStringsError::WriteTooLarge { max_bytes, .. } if *max_bytes == limit),
            "{previewed}"
        );
        assert_eq!(previewed.to_string(), applied.to_string());
        assert_eq!(fs::read_to_string(&catalog).unwrap(), CATALOG);
        assert!(!sidecar.exists());
    }
}

#[test]
fn preview_at_exactly_the_limit_passes_without_writing() {
    let (_, sidecar_size) = written_sizes();
    let (_dir, catalog, sidecar) = project();
    let store = FsFileStore::with_max_file_size(sidecar_size);

    let result = preview(&store, &catalog).unwrap();

    assert!(result.dry_run && result.report.checkpoint_needed);
    assert!(!result.catalog_written && !result.checkpoint_written);
    assert_eq!(fs::read_to_string(&catalog).unwrap(), CATALOG);
    assert!(!sidecar.exists());
}

#[test]
fn preview_of_an_unsupported_catalog_still_reports_its_diagnostics() {
    let (_dir, catalog, _) = project();
    let set = r#"{"sourceLanguage":"en","version":"1.0","strings":{"set":{"localizations":{
        "en":{"stringSet":{"state":"translated","values":["A"]}}}}}}"#;
    fs::write(&catalog, set).unwrap();

    let result = preview(&FsFileStore::new(), &catalog).unwrap();

    assert_eq!(result.report.diagnostics.len(), 1);
    assert_eq!(
        result.report.diagnostics[0].message,
        "localization has no known translation leaves"
    );
}
