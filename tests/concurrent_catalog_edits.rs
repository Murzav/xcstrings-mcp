//! Two writers on one catalog, interleaved between the read and the write of
//! the first one: no change may be lost, and a refusal must say what to do.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use tempfile::TempDir;
use xcstrings_mcp::io::{FilePrecondition, FileStore, fs::FsFileStore};
use xcstrings_mcp::service::creator::{AddKeyRequest, add_keys};
use xcstrings_mcp::service::parser;
use xcstrings_mcp::workflow_operation::edit::{
    Change, edit_catalog, read_optional_catalog, replace_catalog,
};
use xcstrings_mcp::{XcStringsError, XcStringsFile};

const CATALOG: &str = r#"{"sourceLanguage":"en","strings":{"open":{}},"version":"1.0"}"#;

/// Runs a rival writer right before each of the first `rivals` guarded writes.
struct RivalStore {
    inner: FsFileStore,
    rivals: usize,
    attempts: Mutex<usize>,
}

impl RivalStore {
    fn new(rivals: usize) -> Self {
        Self {
            inner: FsFileStore::new(),
            rivals,
            attempts: Mutex::new(0),
        }
    }

    fn attempts(&self) -> usize {
        *self.attempts.lock().unwrap()
    }
}

impl FileStore for RivalStore {
    fn file_identity(&self, path: &Path) -> Result<PathBuf, XcStringsError> {
        self.inner.file_identity(path)
    }
    fn read(&self, path: &Path) -> Result<String, XcStringsError> {
        self.inner.read(path)
    }
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, XcStringsError> {
        self.inner.read_bytes(path)
    }
    fn write(&self, _path: &Path, _content: &str) -> Result<(), XcStringsError> {
        panic!("an unconditional write can lose the rival's change")
    }
    fn write_if_matches(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        content: &str,
    ) -> Result<(), XcStringsError> {
        let attempt = {
            let mut attempts = self.attempts.lock().unwrap();
            *attempts += 1;
            *attempts
        };
        if attempt <= self.rivals {
            add_key(&self.inner, path, &format!("rival_{attempt}")).unwrap();
        }
        self.inner.write_if_matches(path, expected, content)
    }
    fn write_if_inputs_match(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        inputs: &[FilePrecondition<'_>],
        content: &str,
    ) -> Result<(), XcStringsError> {
        self.inner
            .write_if_inputs_match(path, expected, inputs, content)
    }
    fn modified_time(&self, path: &Path) -> Result<SystemTime, XcStringsError> {
        self.inner.modified_time(path)
    }
    fn exists(&self, path: &Path) -> bool {
        self.inner.exists(path)
    }
    fn create_parent_dirs(&self, path: &Path) -> Result<(), XcStringsError> {
        self.inner.create_parent_dirs(path)
    }
}

fn add_key(store: &dyn FileStore, path: &Path, key: &str) -> Result<usize, XcStringsError> {
    let request = AddKeyRequest {
        key: key.into(),
        source_text: format!("Text of {key}"),
        comment: None,
    };
    edit_catalog(store, path, |catalog| {
        Ok(Change {
            value: add_keys(catalog, std::slice::from_ref(&request)).added,
            write: true,
        })
    })
    .map(|outcome| outcome.value)
}

fn catalog_in(dir: &TempDir) -> PathBuf {
    let path = dir.path().join("Localizable.xcstrings");
    std::fs::write(&path, CATALOG).unwrap();
    path
}

fn keys(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap();
    parser::parse(&text)
        .unwrap()
        .strings
        .keys()
        .cloned()
        .collect()
}

#[test]
fn edit_keeps_the_change_of_a_writer_that_got_in_between() {
    let dir = TempDir::new().unwrap();
    let path = catalog_in(&dir);
    let store = RivalStore::new(1);

    let added = add_key(&store, &path, "mine").unwrap();

    assert_eq!(added, 1);
    assert_eq!(keys(&path), ["open", "rival_1", "mine"]);
    assert_eq!(store.attempts(), 2);
}

#[test]
fn edit_reports_what_happened_on_the_catalog_it_finally_wrote() {
    let dir = TempDir::new().unwrap();
    let path = catalog_in(&dir);

    let added = add_key(&RivalStore::new(1), &path, "rival_1").unwrap();

    assert_eq!(added, 0, "the rival had already added this key");
    assert_eq!(keys(&path), ["open", "rival_1"]);
}

#[test]
fn edit_that_wins_on_the_last_attempt_succeeds() {
    let dir = TempDir::new().unwrap();
    let path = catalog_in(&dir);
    let store = RivalStore::new(9);

    assert_eq!(add_key(&store, &path, "mine").unwrap(), 1);

    assert_eq!(store.attempts(), 10);
    assert_eq!(keys(&path).len(), 11);
}

#[test]
fn edit_gives_up_with_a_conflict_and_keeps_every_rival_change() {
    let dir = TempDir::new().unwrap();
    let path = catalog_in(&dir);
    let store = RivalStore::new(usize::MAX);

    let error = add_key(&store, &path, "mine").unwrap_err();

    assert!(matches!(
        &error,
        XcStringsError::ConditionalWriteConflict {
            expected_exists: true,
            actual_exists: true,
            ..
        }
    ));
    let identity = std::fs::canonicalize(&path).unwrap();
    assert_eq!(
        error.to_string(),
        format!(
            "conditional write conflict: {} changed after it was read and was not overwritten; read it again and retry (expected_exists=true, actual_exists=true)",
            identity.display()
        )
    );
    assert_eq!(store.attempts(), 10);
    assert_eq!(keys(&path).len(), 11);
    assert!(!keys(&path).contains(&"mine".to_string()));
}

#[test]
fn failed_change_is_not_retried_and_writes_nothing() {
    let dir = TempDir::new().unwrap();
    let path = catalog_in(&dir);
    let calls = RefCell::new(0);

    let result = edit_catalog(
        &FsFileStore::new(),
        &path,
        |catalog| -> Result<Change<()>, XcStringsError> {
            *calls.borrow_mut() += 1;
            catalog.strings.clear();
            Err(XcStringsError::KeyNotFound("gone".into()))
        },
    );

    assert!(matches!(result, Err(XcStringsError::KeyNotFound(key)) if key == "gone"));
    assert_eq!(*calls.borrow(), 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), CATALOG);
}

#[test]
fn change_without_a_write_leaves_the_file_bytes_alone() {
    let dir = TempDir::new().unwrap();
    let path = catalog_in(&dir);

    let outcome = edit_catalog(&FsFileStore::new(), &path, |catalog: &mut XcStringsFile| {
        catalog.strings.clear();
        Ok(Change {
            value: "previewed",
            write: false,
        })
    })
    .unwrap();

    assert_eq!(outcome.value, "previewed");
    assert!(outcome.written.is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), CATALOG);
}

/// A migration merges into a catalog it read earlier, so it must not retry blindly.
#[test]
fn import_target_changed_or_created_meanwhile_is_not_overwritten() {
    let dir = TempDir::new().unwrap();
    let store = FsFileStore::new();
    let existing = catalog_in(&dir);
    let created = dir.path().join("New.xcstrings");
    let before_existing = read_optional_catalog(&store, &existing).unwrap();
    let before_created = read_optional_catalog(&store, &created).unwrap();
    assert_eq!(before_existing.bytes.as_deref(), Some(CATALOG.as_bytes()));
    assert!(before_created.bytes.is_none() && before_created.catalog.is_none());
    let merged = before_existing.catalog.unwrap();

    add_key(&store, &existing, "rival").unwrap();
    std::fs::write(&created, CATALOG).unwrap();

    for (path, bytes, existed) in [
        (&existing, before_existing.bytes, true),
        (&created, before_created.bytes, false),
    ] {
        let error = replace_catalog(&store, path, bytes.as_deref(), &merged).unwrap_err();
        assert!(matches!(
            error,
            XcStringsError::ConditionalWriteConflict { expected_exists, actual_exists: true, .. }
                if expected_exists == existed
        ));
    }
    assert_eq!(keys(&existing), ["open", "rival"]);
    assert_eq!(std::fs::read_to_string(&created).unwrap(), CATALOG);
}

/// Independent stores share nothing but the file, like separate processes.
#[test]
fn every_edit_that_reports_success_is_in_the_file() {
    let dir = TempDir::new().unwrap();
    let path = catalog_in(&dir);

    let mut reported: Vec<String> = std::thread::scope(|scope| {
        let writers: Vec<_> = (0..4)
            .map(|writer| {
                let path = &path;
                scope.spawn(move || {
                    (0..10)
                        .map(|index| format!("writer_{writer}_{index}"))
                        .filter(|key| add_key(&FsFileStore::new(), path, key).is_ok())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        writers
            .into_iter()
            .flat_map(|writer| writer.join().unwrap())
            .collect()
    });

    reported.push("open".into());
    reported.sort();
    let mut stored = keys(&path);
    stored.sort();
    assert_eq!(stored, reported);
}
