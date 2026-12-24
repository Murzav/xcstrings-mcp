//! Renaming a key keeps what the sidecar knows about it, and never pretends
//! that a translation still matches a source text that the rename changed.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde_json::{Value, json};
use tempfile::TempDir;
use xcstrings_mcp::io::{FilePrecondition, FileStore, fs::FsFileStore};
use xcstrings_mcp::model::workflow::{ReviewItem, ReviewQuery, SourceFreshness, SyncMode};
use xcstrings_mcp::service::workflow::review_queue;
use xcstrings_mcp::workflow_operation::{
    CatalogSnapshot,
    rename::{RenameOutcome, rename_key},
    sidecar_path,
    sync::{SyncRequest, synchronize},
};
use xcstrings_mcp::{XcStringsError, XcStringsFile};

fn unit(value: &str) -> Value {
    json!({"stringUnit": {"state": "translated", "value": value}})
}

/// `open` has its own source text, `Save` is its own source text.
fn catalog() -> Value {
    json!({"sourceLanguage": "en", "version": "1.0", "strings": {
        "open": {"comment": "Verb", "localizations": {"en": unit("Open"), "de": unit("Öffnen")}},
        "Save": {"localizations": {"de": unit("Sichern")}},
        "close": {"localizations": {"en": unit("Close"), "de": unit("Schließen")}},
    }})
}

fn contexts() -> Value {
    json!({
        "open": {"context": {"screen": "Editor", "neighbors": ["close"]}, "note": "kept"},
        "close": {
            "context": {"neighbors": ["Save", "open"]},
            "leaves": [{"path": [], "context": {"neighbors": ["open"]}}],
        },
    })
}

struct Fixture {
    _dir: TempDir,
    path: PathBuf,
}

impl Fixture {
    /// A catalog whose sidecar, if any, holds `contexts` and tracks every key.
    fn new(contexts: Option<Value>) -> Self {
        let dir = TempDir::new().unwrap();
        let path = std::fs::canonicalize(dir.path())
            .unwrap()
            .join("Localizable.xcstrings");
        let fixture = Self { _dir: dir, path };
        fixture.write_catalog(&catalog());
        if let Some(contexts) = contexts {
            let sidecar = json!({"version": 1, "contexts": contexts, "team": "kept"});
            std::fs::write(fixture.sidecar(), sidecar.to_string()).unwrap();
            fixture.sync(SyncMode::AdoptExisting);
        }
        fixture
    }

    fn write_catalog(&self, catalog: &Value) {
        std::fs::write(&self.path, catalog.to_string()).unwrap();
    }

    fn sidecar(&self) -> PathBuf {
        sidecar_path(&self.path).unwrap()
    }

    fn sidecar_json(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.sidecar()).unwrap()).unwrap()
    }

    fn sync(&self, mode: SyncMode) {
        let expected = Some(self.snapshot().revisions());
        let request = SyncRequest {
            mode,
            dry_run: false,
            expected,
        };
        let result = synchronize(&FsFileStore::new(), &self.path, &request).unwrap();
        assert!(result.checkpoint_written);
    }

    fn snapshot(&self) -> CatalogSnapshot {
        CatalogSnapshot::load(&FsFileStore::new(), &self.path).unwrap()
    }

    fn rename(&self, old: &str, new: &str) -> RenameOutcome {
        rename_key(&FsFileStore::new(), &self.path, old, new).unwrap()
    }

    fn freshness(&self) -> Vec<(String, SourceFreshness)> {
        let snapshot = self.snapshot();
        let view = snapshot.view().unwrap();
        assert!(view.diagnostics.is_empty(), "{:?}", view.diagnostics);
        view.keys
            .iter()
            .map(|(key, status)| (key.clone(), status.freshness))
            .collect()
    }

    fn german_state(&self, key: &str) -> Value {
        let snapshot = self.snapshot();
        let view = snapshot.view().unwrap();
        state_of(&view.effective_catalog, key)
    }

    fn queue(&self) -> Vec<ReviewItem> {
        let snapshot = self.snapshot();
        review_queue(
            snapshot.identity_text().unwrap(),
            &snapshot.catalog,
            &snapshot.workflow,
            &ReviewQuery::default(),
        )
        .unwrap()
        .items
    }
}

fn state_of(catalog: &XcStringsFile, key: &str) -> Value {
    serde_json::to_value(catalog).unwrap()["strings"][key]["localizations"]["de"]["stringUnit"]
        ["state"]
        .clone()
}

fn keys(path: &Path) -> Vec<String> {
    let catalog: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    catalog["strings"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

use SourceFreshness::{Current, SourceChanged, Untracked};

#[test]
fn key_with_its_own_source_text_stays_current_and_ready() {
    let fixture = Fixture::new(Some(contexts()));

    let outcome = fixture.rename("open", "action.open");

    assert!(!outcome.source_text_changed);
    assert_eq!(keys(&fixture.path), ["Save", "close", "action.open"]);
    assert_eq!(
        fixture.freshness(),
        [
            ("Save".into(), Current),
            ("action.open".into(), Current),
            ("close".into(), Current),
        ]
    );
    assert_eq!(fixture.german_state("action.open"), "translated");
}

#[test]
fn context_moves_and_neighbors_of_other_keys_follow() {
    let fixture = Fixture::new(Some(contexts()));

    fixture.rename("open", "action.open");

    let sidecar = fixture.sidecar_json();
    assert_eq!(
        sidecar["contexts"],
        json!({
            "action.open": {
                "context": {"screen": "Editor", "neighbors": ["close"]},
                "leaves": [],
                "note": "kept",
            },
            "close": {
                "context": {"neighbors": ["Save", "action.open"]},
                "leaves": [{"path": [], "context": {"neighbors": ["action.open"]}}],
            },
        })
    );
    assert_eq!(sidecar["team"], "kept");
}

#[test]
fn stale_neighbor_with_the_new_name_becomes_neither_duplicate_nor_self_reference() {
    let mut contexts = contexts();
    contexts["open"]["context"]["neighbors"] = json!(["action.open", "close"]);
    contexts["close"]["context"]["neighbors"] = json!(["action.open", "Save", "open"]);
    let fixture = Fixture::new(Some(contexts));

    fixture.rename("open", "action.open");

    let contexts = &fixture.sidecar_json()["contexts"];
    assert_eq!(
        contexts["action.open"]["context"]["neighbors"],
        json!(["close"])
    );
    assert_eq!(
        contexts["close"]["context"]["neighbors"],
        json!(["action.open", "Save"])
    );
    assert_eq!(fixture.freshness()[1], ("action.open".into(), Current));
}

/// Xcode shows the key when there is no source text, so "Save" became "Keep".
#[test]
fn key_that_is_its_own_source_text_needs_review_and_shows_the_old_text() {
    let fixture = Fixture::new(Some(contexts()));

    let outcome = fixture.rename("Save", "Keep");

    assert!(outcome.source_text_changed);
    assert_eq!(
        fixture.freshness(),
        [
            ("Keep".into(), SourceChanged),
            ("close".into(), Current),
            ("open".into(), Current),
        ]
    );
    assert_eq!(fixture.german_state("Keep"), "needs_review");
    assert_eq!(
        state_of(&fixture.snapshot().catalog, "Keep"),
        "translated",
        "only sync_source_changes invalidates stored states"
    );

    fixture.sync(SyncMode::Review);
    let queue = fixture.queue();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].destination.key, "Keep");
    assert_eq!(queue[0].source_text, "Keep");
    assert_eq!(
        queue[0].old_source.as_ref().unwrap().0["source"],
        json!({"stringUnit": {"value": "Save"}})
    );
}

#[test]
fn pending_review_keeps_its_evidence() {
    let fixture = Fixture::new(Some(contexts()));
    let mut changed = catalog();
    changed["strings"]["open"]["localizations"]["en"] = unit("Open file");
    fixture.write_catalog(&changed);
    fixture.sync(SyncMode::Review);
    let before = fixture.queue();
    assert_eq!(before.len(), 1);

    fixture.rename("open", "action.open");

    let after = fixture.queue();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].destination.key, "action.open");
    assert_eq!(after[0].reasons, before[0].reasons);
    assert_eq!(
        after[0].old_source.as_ref().unwrap().0["source"],
        json!({"stringUnit": {"value": "Open"}})
    );
    let snapshot = fixture.snapshot();
    let plan = synchronize(
        &FsFileStore::new(),
        &fixture.path,
        &SyncRequest {
            mode: SyncMode::Review,
            dry_run: true,
            expected: None,
        },
    )
    .unwrap();
    assert!(
        !plan.report.checkpoint_needed,
        "the record still applies: {:?}",
        snapshot.workflow.pending_review
    );
}

#[test]
fn records_of_a_deleted_key_do_not_shadow_the_renamed_one() {
    let fixture = Fixture::new(Some(contexts()));
    let mut without_close = catalog();
    without_close["strings"]
        .as_object_mut()
        .unwrap()
        .shift_remove("close");
    fixture.write_catalog(&without_close);

    fixture.rename("open", "close");

    assert_eq!(
        fixture.freshness(),
        [("Save".into(), Current), ("close".into(), Current)]
    );
    assert_eq!(
        fixture.sidecar_json()["contexts"]["close"]["context"]["screen"],
        "Editor"
    );
}

#[test]
fn catalog_without_a_sidecar_does_not_get_one() {
    let fixture = Fixture::new(None);

    let outcome = fixture.rename("Save", "Keep");

    assert!(outcome.source_text_changed);
    assert_eq!(keys(&fixture.path), ["open", "close", "Keep"]);
    assert!(!fixture.sidecar().exists());
}

#[test]
fn refused_rename_changes_neither_file() {
    let fixture = Fixture::new(Some(contexts()));
    let store = FsFileStore::new();
    let sidecar = std::fs::read(fixture.sidecar()).unwrap();

    let unknown = rename_key(&store, &fixture.path, "missing", "new");
    let taken = rename_key(&store, &fixture.path, "open", "close");

    assert!(matches!(unknown, Err(XcStringsError::KeyNotFound(key)) if key == "missing"));
    assert!(matches!(taken, Err(XcStringsError::KeyAlreadyExists(key)) if key == "close"));
    assert_eq!(keys(&fixture.path), ["open", "Save", "close"]);
    assert_eq!(std::fs::read(fixture.sidecar()).unwrap(), sidecar);
}

/// Fails catalog writes, and optionally the write that restores the sidecar.
struct FailingStore {
    inner: FsFileStore,
    rival_write_first: bool,
    fail_restore: bool,
    catalog_writes: Mutex<usize>,
}

impl FailingStore {
    fn new() -> Self {
        Self {
            inner: FsFileStore::new(),
            rival_write_first: false,
            fail_restore: false,
            catalog_writes: Mutex::new(0),
        }
    }
}

impl FileStore for FailingStore {
    fn file_identity(&self, path: &Path) -> Result<PathBuf, XcStringsError> {
        self.inner.file_identity(path)
    }
    fn read(&self, path: &Path) -> Result<String, XcStringsError> {
        self.inner.read(path)
    }
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, XcStringsError> {
        self.inner.read_bytes(path)
    }
    fn write(&self, _: &Path, _: &str) -> Result<(), XcStringsError> {
        panic!("a rename must only use guarded writes")
    }
    fn write_if_matches(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        content: &str,
    ) -> Result<(), XcStringsError> {
        if self.fail_restore {
            return Err(std::io::Error::other("restore failed").into());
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
        if path.extension().is_some_and(|value| value == "xcstrings") {
            let mut writes = self.catalog_writes.lock().unwrap();
            *writes += 1;
            if !self.rival_write_first {
                return Err(std::io::Error::other("disk full").into());
            }
            if *writes == 1 {
                let mut rival = catalog();
                rival["strings"]["rival"] = json!({});
                std::fs::write(path, rival.to_string()).unwrap();
            }
        }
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

#[test]
fn failed_catalog_write_restores_the_sidecar() {
    let fixture = Fixture::new(Some(contexts()));
    let sidecar = std::fs::read(fixture.sidecar()).unwrap();

    let error = rename_key(&FailingStore::new(), &fixture.path, "open", "action.open")
        .err()
        .unwrap();

    assert_eq!(error.to_string(), "disk full");
    assert_eq!(std::fs::read(fixture.sidecar()).unwrap(), sidecar);
    assert_eq!(keys(&fixture.path), ["open", "Save", "close"]);
}

#[test]
fn rename_interrupted_between_the_files_is_finished_by_the_same_call() {
    let fixture = Fixture::new(Some(contexts()));
    let store = FailingStore {
        fail_restore: true,
        ..FailingStore::new()
    };

    let error = rename_key(&store, &fixture.path, "open", "action.open")
        .err()
        .unwrap();

    assert_eq!(
        error.to_string(),
        "invalid format: the key was not renamed: disk full; its source tracking and context already use the new name and could not be restored (restore failed). Call rename_key again with the same names to finish"
    );
    assert_eq!(keys(&fixture.path), ["open", "Save", "close"]);
    let snapshot = fixture.snapshot();
    assert_eq!(
        snapshot.view().unwrap().keys["open"].freshness,
        Untracked,
        "the half-done state must not vouch for the old key"
    );

    fixture.rename("open", "action.open");

    assert_eq!(fixture.freshness()[1], ("action.open".into(), Current));
    assert_eq!(
        fixture.sidecar_json()["contexts"]["action.open"]["context"]["screen"],
        "Editor"
    );
}

#[test]
fn catalog_changed_between_the_two_writes_keeps_both_changes() {
    let fixture = Fixture::new(Some(contexts()));
    let store = FailingStore {
        rival_write_first: true,
        ..FailingStore::new()
    };

    rename_key(&store, &fixture.path, "open", "action.open").unwrap();

    assert_eq!(*store.catalog_writes.lock().unwrap(), 2);
    assert_eq!(
        fixture.freshness(),
        [
            ("Save".into(), Current),
            ("action.open".into(), Current),
            ("close".into(), Current),
            ("rival".into(), Untracked),
        ]
    );
}
