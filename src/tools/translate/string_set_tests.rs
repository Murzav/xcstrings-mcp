//! A String Set holds a list of phrases, which one submitted text cannot replace.

use std::path::Path;

use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::{SubmitTranslationsParams, submit_with_captured_versions};
use crate::model::translation::CompletedTranslation;
use crate::tools::FileCache;
use crate::tools::test_helpers::MemoryStore;

const PATH: &str = "/test/file.xcstrings";

/// `shortcuts` is a set in its source, `drifted` only in its German target.
const CATALOG: &str = r#"{
  "sourceLanguage" : "en",
  "strings" : {
    "drifted" : {
      "localizations" : {
        "de" : {
          "stringSet" : {
            "state" : "translated",
            "values" : [
              "Eins"
            ]
          }
        }
      }
    },
    "save" : {

    },
    "shortcuts" : {
      "localizations" : {
        "en" : {
          "stringSet" : {
            "state" : "translated",
            "values" : [
              "Start ${applicationName}",
              "Öffne: \"x\" \\ /\n",
              ""
            ],
            "futureMember" : 15
          }
        }
      }
    }
  },
  "version" : "1.0"
}
"#;

async fn submit(store: &MemoryStore, requests: &[(&str, &str)], atomic: bool) -> Value {
    let params = SubmitTranslationsParams {
        file_path: Some(PATH.into()),
        translations: requests
            .iter()
            .map(|(key, locale)| CompletedTranslation {
                key: (*key).into(),
                locale: (*locale).into(),
                value: "Text".into(),
                ..Default::default()
            })
            .collect(),
        dry_run: false,
        continue_on_error: !atomic,
    };
    submit_with_captured_versions(
        store,
        &Mutex::new(FileCache::new()),
        &Mutex::new(()),
        params,
    )
    .await
    .unwrap()
}

fn store() -> MemoryStore {
    let store = MemoryStore::new();
    store.add_file(PATH, CATALOG);
    store
}

#[tokio::test]
async fn text_for_a_string_set_is_refused_and_nothing_is_written() {
    for (key, locale) in [("shortcuts", "fr"), ("drifted", "de")] {
        let store = store();

        let result = submit(&store, &[(key, locale)], false).await;

        assert_eq!(result["accepted"], 0, "{key}");
        assert_eq!(
            result["rejected"],
            json!([{
                "key": key,
                "locale": locale,
                "code": "unsupported_shape",
                "reason": "key is a String Set (stringSet): String Sets are not supported yet, translate it in Xcode"
            }])
        );
        assert_eq!(store.get_content(Path::new(PATH)).unwrap(), CATALOG);
    }
}

#[tokio::test]
async fn writing_another_key_keeps_string_sets_byte_for_byte() {
    let store = store();

    let result = submit(&store, &[("shortcuts", "fr"), ("save", "fr")], false).await;

    assert_eq!(result["accepted_keys"], json!(["save"]));
    let expected = CATALOG.replace(
        "    \"save\" : {\n\n    },",
        r#"    "save" : {
      "localizations" : {
        "fr" : {
          "stringUnit" : {
            "state" : "needs_review",
            "value" : "Text"
          }
        }
      }
    },"#,
    );
    assert_ne!(expected, CATALOG);
    pretty_assertions::assert_eq!(store.get_content(Path::new(PATH)).unwrap(), expected);
}

#[tokio::test]
async fn string_set_rejects_the_whole_atomic_batch() {
    let store = store();

    let result = submit(&store, &[("save", "fr"), ("shortcuts", "fr")], true).await;

    assert_eq!(result["accepted"], 0);
    let codes: Vec<_> = result["rejected"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rejected| rejected["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["batch_rejected", "unsupported_shape"]);
    assert_eq!(store.get_content(Path::new(PATH)).unwrap(), CATALOG);
}
