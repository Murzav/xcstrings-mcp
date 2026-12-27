//! Every tool that writes a catalog, raced by another process that writes
//! between the tool's read and its write.

use std::path::{Path, PathBuf};
use std::sync::Mutex as SyncMutex;
use std::time::SystemTime;

use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::FileCache;
use super::create::{handle_add_keys, handle_create_xcstrings, handle_update_comments};
use super::extract::handle_get_key;
use super::keys::{handle_delete_keys, handle_delete_translations, handle_rename_key};
use super::manage::{handle_add_locale, handle_remove_locale};
use super::strings::handle_import_strings;
use super::test_helpers::MemoryStore;
use crate::io::{FilePrecondition, FileStore};
use crate::{XcStringsError, service::parser};

const PATH: &str = "/test/Localizable.xcstrings";

/// `open` with an English and a German text, plus the keys in `extra`.
fn catalog(extra: &[&str]) -> String {
    let mut strings = json!({"open": {"localizations": {
        "en": {"stringUnit": {"state": "translated", "value": "Open"}},
        "de": {"stringUnit": {"state": "translated", "value": "Öffnen"}}
    }}});
    for key in extra {
        strings[*key] = json!({"localizations": {
            "en": {"stringUnit": {"state": "translated", "value": key}}
        }});
    }
    json!({"sourceLanguage": "en", "strings": strings, "version": "1.0"}).to_string()
}

struct RacedStore {
    inner: MemoryStore,
    /// Written by the rival right before the first guarded write.
    rival: SyncMutex<Option<String>>,
}

impl RacedStore {
    fn new(initial: Option<&str>) -> Self {
        let inner = MemoryStore::new();
        if let Some(content) = initial {
            inner.add_file(PATH, content);
        }
        Self {
            inner,
            rival: SyncMutex::new(Some(catalog(&["rival"]))),
        }
    }

    fn let_rival_write(&self) {
        if let Some(content) = self.rival.lock().unwrap().take() {
            self.inner.update_file(PATH, &content);
        }
    }

    fn strings(&self) -> Value {
        let text = self.inner.get_content(Path::new(PATH)).unwrap();
        serde_json::to_value(parser::parse(&text).unwrap().strings).unwrap()
    }

    fn keys(&self) -> Vec<String> {
        self.strings()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    }
}

impl FileStore for RacedStore {
    fn read(&self, path: &Path) -> Result<String, XcStringsError> {
        self.inner.read(path)
    }
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, XcStringsError> {
        self.inner.read_bytes(path)
    }
    fn write(&self, _: &Path, _: &str) -> Result<(), XcStringsError> {
        panic!("an unconditional write can lose the rival's change")
    }
    fn write_if_matches(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        content: &str,
    ) -> Result<(), XcStringsError> {
        self.let_rival_write();
        self.inner.write_if_matches(path, expected, content)
    }
    fn write_if_inputs_match(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        inputs: &[FilePrecondition<'_>],
        content: &str,
    ) -> Result<(), XcStringsError> {
        self.let_rival_write();
        self.inner
            .write_if_inputs_match(path, expected, inputs, content)
    }
    fn modified_time(&self, path: &Path) -> Result<SystemTime, XcStringsError> {
        self.inner.modified_time(path)
    }
    fn exists(&self, path: &Path) -> bool {
        self.inner.exists(path)
    }
    fn create_parent_dirs(&self, _: &Path) -> Result<(), XcStringsError> {
        Ok(())
    }
}

/// Call an editing handler with `$args` merged into the catalog path.
macro_rules! edit {
    ($handler:ident, $store:expr, $args:tt) => {{
        let mut args = json!($args);
        args["file_path"] = json!(PATH);
        $handler(
            &$store,
            &Mutex::new(FileCache::new()),
            &Mutex::new(()),
            serde_json::from_value(args).unwrap(),
        )
        .await
    }};
}

#[tokio::test]
async fn add_keys_keeps_the_rival_change() {
    let store = RacedStore::new(Some(&catalog(&[])));

    let result = edit!(handle_add_keys, store, {"keys": [{"key": "mine", "source_text": "Mine"}]});

    assert_eq!(result.unwrap(), json!({"added": 1, "skipped": []}));
    assert_eq!(store.keys(), ["open", "rival", "mine"]);
}

#[tokio::test]
async fn update_comments_keeps_the_rival_change() {
    let store = RacedStore::new(Some(&catalog(&[])));

    let result =
        edit!(handle_update_comments, store, {"comments": [{"key": "open", "comment": "Verb"}]});

    assert_eq!(result.unwrap(), json!({"updated": 1}));
    assert_eq!(store.keys(), ["open", "rival"]);
    assert_eq!(store.strings()["open"]["comment"], "Verb");
}

#[tokio::test]
async fn add_locale_also_covers_the_key_the_rival_added() {
    let store = RacedStore::new(Some(&catalog(&[])));

    let result = edit!(handle_add_locale, store, {"locale": "fr"});

    assert_eq!(result.unwrap(), json!({"added": 2, "locale": "fr"}));
    assert_eq!(
        store.strings()["rival"]["localizations"]["fr"],
        json!({"stringUnit": {"state": "new", "value": ""}})
    );
}

#[tokio::test]
async fn remove_locale_keeps_the_rival_change() {
    let store = RacedStore::new(Some(&catalog(&[])));

    let result = edit!(handle_remove_locale, store, {"locale": "de"});

    assert_eq!(result.unwrap(), json!({"removed": 1, "locale": "de"}));
    assert_eq!(store.keys(), ["open", "rival"]);
    assert_eq!(
        store.strings()["open"]["localizations"],
        json!({"en": {"stringUnit": {"state": "translated", "value": "Open"}}})
    );
}

#[tokio::test]
async fn delete_keys_keeps_the_rival_change() {
    let store = RacedStore::new(Some(&catalog(&[])));

    let result = edit!(handle_delete_keys, store, {"keys": ["open"]});

    assert_eq!(
        result.unwrap(),
        json!({"deleted": ["open"], "not_found": []})
    );
    assert_eq!(store.keys(), ["rival"]);
}

#[tokio::test]
async fn delete_translations_keeps_the_rival_change() {
    let store = RacedStore::new(Some(&catalog(&[])));

    let result = edit!(handle_delete_translations, store, {"keys": ["open"], "locale": "de"});

    assert_eq!(
        result.unwrap(),
        json!({"reset": ["open"], "not_found": [], "locale": "de"})
    );
    assert_eq!(store.keys(), ["open", "rival"]);
    assert!(store.strings()["open"]["localizations"].get("de").is_none());
}

#[tokio::test]
async fn rename_key_keeps_the_rival_change() {
    let store = RacedStore::new(Some(&catalog(&[])));

    let result = edit!(handle_rename_key, store, {"old_key": "open", "new_key": "action.open"});

    assert_eq!(
        result.unwrap(),
        json!({"old_key": "open", "new_key": "action.open", "source_text_changed": false})
    );
    assert_eq!(store.keys(), ["rival", "action.open"]);
}

/// The cache must hold what is on disk, not the first, discarded attempt.
#[tokio::test]
async fn reads_after_a_raced_edit_see_both_changes() {
    let store = RacedStore::new(Some(&catalog(&[])));
    let cache = Mutex::new(FileCache::new());
    let args = json!({"file_path": PATH, "keys": [{"key": "mine", "source_text": "Mine"}]});
    handle_add_keys(
        &store,
        &cache,
        &Mutex::new(()),
        serde_json::from_value(args).unwrap(),
    )
    .await
    .unwrap();

    for (key, text) in [("rival", "rival"), ("mine", "Mine")] {
        let params = serde_json::from_value(json!({"key": key})).unwrap();
        let read = handle_get_key(&store, &cache, params).await.unwrap();
        assert_eq!(read["source_text"], text);
    }
    let cached: Vec<_> = cache.lock().await.files[&PathBuf::from(PATH)]
        .content
        .catalog()
        .unwrap()
        .strings
        .keys()
        .cloned()
        .collect();
    assert_eq!(cached, ["open", "rival", "mine"]);
}

#[tokio::test]
async fn create_does_not_replace_a_catalog_created_meanwhile() {
    let store = RacedStore::new(None);
    let params = json!({"file_path": PATH, "source_language": "fr"});

    let error = handle_create_xcstrings(
        &store,
        &Mutex::new(FileCache::new()),
        serde_json::from_value(params).unwrap(),
    )
    .await
    .unwrap_err();

    assert!(
        matches!(&error, XcStringsError::FileAlreadyExists { path } if path == Path::new(PATH)),
        "{error}"
    );
    assert_eq!(store.keys(), ["open", "rival"]);
}

#[tokio::test]
async fn import_strings_refuses_to_replace_a_catalog_it_did_not_read() {
    for initial in [None, Some(catalog(&[]))] {
        let store = RacedStore::new(initial.as_deref());
        store.inner.add_file(
            "/test/en.lproj/Localizable.strings",
            "\"legacy\" = \"Legacy\";",
        );
        let params = json!({
            "file_paths": ["/test/en.lproj/Localizable.strings"],
            "source_language": "en",
            "output_path": PATH,
        });

        let error = handle_import_strings(
            &store,
            &Mutex::new(FileCache::new()),
            &Mutex::new(()),
            serde_json::from_value(params).unwrap(),
        )
        .await
        .unwrap_err();

        assert!(
            matches!(
                error,
                XcStringsError::ConditionalWriteConflict { expected_exists, actual_exists: true, .. }
                    if expected_exists == initial.is_some()
            ),
            "{error}"
        );
        assert_eq!(store.keys(), ["open", "rival"]);
    }
}
