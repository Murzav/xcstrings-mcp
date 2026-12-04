//! `import_strings` extraction_state option (#33).

use std::path::Path;

use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::{ImportStringsParams, handle_import_strings};
use crate::io::FileStore;
use crate::model::xcstrings::MigrationExtractionState;
use crate::tools::FileCache;
use crate::tools::test_helpers::MemoryStore;

const OUTPUT: &str = "/app/Localizable.xcstrings";
const EN_STRINGS: &str = "/app/en.lproj/Localizable.strings";
const EN_STRINGSDICT: &str = "/app/en.lproj/Localizable.stringsdict";
const FR_STRINGS: &str = "/app/fr.lproj/Localizable.strings";

fn legacy_project() -> MemoryStore {
    let store = MemoryStore::new();
    store.add_file(
        EN_STRINGS,
        "\"onboarding.title\" = \"Welcome\";\n\"onboarding.skip\" = \"Skip for now\";\n",
    );
    store.add_file(
        EN_STRINGSDICT,
        include_str!("../../tests/fixtures/en.lproj/Localizable.stringsdict"),
    );
    store.add_file(
        FR_STRINGS,
        "\"onboarding.title\" = \"Bienvenue\";\n\"onboarding.later\" = \"Plus tard\";\n",
    );
    store
}

fn params(arguments: Value) -> ImportStringsParams {
    serde_json::from_value(arguments).unwrap()
}

async fn import(store: &MemoryStore, arguments: Value) -> Value {
    let cache = Mutex::new(FileCache::new());
    let write_lock = Mutex::new(());
    handle_import_strings(store, &cache, &write_lock, params(arguments))
        .await
        .unwrap()
}

fn written_states(store: &MemoryStore) -> Vec<(String, Value)> {
    let content = store.get_content(Path::new(OUTPUT)).unwrap();
    let catalog: Value = serde_json::from_str(&content).unwrap();
    catalog["strings"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, entry)| (key.clone(), entry["extractionState"].clone()))
        .collect()
}

#[test]
fn params_without_extraction_state_default_to_migrated() {
    let parsed = params(json!({
        "directory": "/app",
        "source_language": "en",
        "output_path": OUTPUT
    }));

    assert_eq!(parsed.extraction_state, MigrationExtractionState::Migrated);
}

#[test]
fn params_accept_manual_extraction_state() {
    let parsed = params(json!({
        "directory": "/app",
        "source_language": "en",
        "output_path": OUTPUT,
        "extraction_state": "manual"
    }));

    assert_eq!(parsed.extraction_state, MigrationExtractionState::Manual);
}

#[test]
fn params_reject_unknown_extraction_state() {
    let error = serde_json::from_value::<ImportStringsParams>(json!({
        "directory": "/app",
        "source_language": "en",
        "output_path": OUTPUT,
        "extraction_state": "bogus"
    }))
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "unknown variant `bogus`, expected `migrated` or `manual`"
    );
}

#[tokio::test]
async fn manual_import_writes_manual_for_every_created_key_and_echoes_it() {
    let store = legacy_project();

    let result = import(
        &store,
        json!({
            "file_paths": [EN_STRINGS, EN_STRINGSDICT, FR_STRINGS],
            "source_language": "en",
            "output_path": OUTPUT,
            "extraction_state": "manual"
        }),
    )
    .await;

    assert_eq!(
        result,
        json!({
            "output_path": OUTPUT,
            "source_language": "en",
            "total_keys": 6,
            "locales_imported": [
                {"locale": "en", "keys_count": 5},
                {"locale": "fr", "keys_count": 2}
            ],
            "plural_keys": 3,
            "warnings": ["key 'onboarding.later' found in locale 'fr' but not in source — adding"],
            "dry_run": false,
            "extraction_state": "manual"
        })
    );
    assert_eq!(
        written_states(&store),
        vec![
            ("onboarding.title".to_owned(), json!("manual")),
            ("onboarding.skip".to_owned(), json!("manual")),
            ("items_count".to_owned(), json!("manual")),
            ("photos_in_albums".to_owned(), json!("manual")),
            ("messages_remaining".to_owned(), json!("manual")),
            ("onboarding.later".to_owned(), json!("manual")),
        ]
    );
}

#[tokio::test]
async fn default_import_writes_migrated_and_echoes_it() {
    let store = legacy_project();

    let result = import(
        &store,
        json!({
            "file_paths": [EN_STRINGS],
            "source_language": "en",
            "output_path": OUTPUT
        }),
    )
    .await;

    assert_eq!(result["extraction_state"], "migrated");
    assert_eq!(
        written_states(&store),
        vec![
            ("onboarding.title".to_owned(), json!("migrated")),
            ("onboarding.skip".to_owned(), json!("migrated")),
        ]
    );
}

#[tokio::test]
async fn dry_run_echoes_manual_extraction_state_without_writing() {
    let store = legacy_project();

    let result = import(
        &store,
        json!({
            "file_paths": [EN_STRINGS],
            "source_language": "en",
            "output_path": OUTPUT,
            "dry_run": true,
            "extraction_state": "manual"
        }),
    )
    .await;

    assert_eq!(
        result,
        json!({
            "output_path": OUTPUT,
            "source_language": "en",
            "total_keys": 2,
            "locales_imported": [{"locale": "en", "keys_count": 2}],
            "plural_keys": 0,
            "warnings": [],
            "dry_run": true,
            "extraction_state": "manual"
        })
    );
    assert!(!store.exists(Path::new(OUTPUT)));
}

#[tokio::test]
async fn manual_merge_keeps_existing_key_state_and_value() {
    let store = legacy_project();
    store.add_file(
        OUTPUT,
        &json!({
            "sourceLanguage": "en",
            "strings": {
                "onboarding.title": {
                    "extractionState": "migrated",
                    "localizations": {
                        "en": {"stringUnit": {"state": "translated", "value": "Hello there"}}
                    }
                }
            },
            "version": "1.0"
        })
        .to_string(),
    );

    let result = import(
        &store,
        json!({
            "file_paths": [EN_STRINGS],
            "source_language": "en",
            "output_path": OUTPUT,
            "extraction_state": "manual"
        }),
    )
    .await;

    let content = store.get_content(Path::new(OUTPUT)).unwrap();
    let catalog: Value = serde_json::from_str(&content).unwrap();
    assert_eq!(
        result["warnings"],
        json!(["1 keys already exist in output, skipped"])
    );
    assert_eq!(result["extraction_state"], "manual");
    assert_eq!(
        written_states(&store),
        vec![
            ("onboarding.title".to_owned(), json!("migrated")),
            ("onboarding.skip".to_owned(), json!("manual")),
        ]
    );
    assert_eq!(
        catalog["strings"]["onboarding.title"]["localizations"]["en"]["stringUnit"]["value"],
        "Hello there"
    );
}
