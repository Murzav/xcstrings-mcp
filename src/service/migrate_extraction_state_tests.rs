//! Extraction state written for keys created by legacy migration (#33).

use std::collections::BTreeMap;

use indexmap::IndexMap;
use serde_json::{Value, json};

use super::{
    ParsedLocaleData, build_xcstrings_from_legacy, build_xcstrings_from_legacy_with_state,
};
use crate::model::xcstrings::{
    ExtractionState, MigrationExtractionState, OrderedMap, XcStringsFile,
};
use crate::service::strings_parser::StringsEntry;
use crate::service::stringsdict_parser::{PluralVariable, StringsdictEntry};
use crate::service::{formatter, parser};

const SOURCE: &str = "en";
const TARGET: &str = "de";

fn strings_entry(key: &str, value: &str) -> StringsEntry {
    StringsEntry {
        key: key.to_owned(),
        value: value.to_owned(),
        comment: None,
    }
}

fn plural_entry(key: &str, variable: &str, one: &str, other: &str) -> StringsdictEntry {
    let forms = BTreeMap::from([
        ("one".to_owned(), one.to_owned()),
        ("other".to_owned(), other.to_owned()),
    ]);
    let variables = IndexMap::from([(
        variable.to_owned(),
        PluralVariable {
            format_specifier: "lld".to_owned(),
            forms,
        },
    )]);
    StringsdictEntry {
        key: key.to_owned(),
        format_key: format!("%#@{variable}@"),
        variables,
    }
}

/// One key per creation site: a source `.strings` key, a source `.stringsdict`
/// key, and `.strings` / `.stringsdict` keys present only in a non-source locale.
fn every_creation_site() -> OrderedMap<String, ParsedLocaleData> {
    OrderedMap::from([
        (
            SOURCE.to_owned(),
            ParsedLocaleData {
                strings: vec![strings_entry("settings.title", "Settings")],
                stringsdict: vec![plural_entry(
                    "files_count",
                    "files",
                    "%lld file",
                    "%lld files",
                )],
            },
        ),
        (
            TARGET.to_owned(),
            ParsedLocaleData {
                strings: vec![
                    strings_entry("settings.title", "Einstellungen"),
                    strings_entry("legal.footer", "Impressum"),
                ],
                stringsdict: vec![plural_entry(
                    "tracks_count",
                    "tracks",
                    "%lld Track",
                    "%lld Tracks",
                )],
            },
        ),
    ])
}

fn extraction_states(file: &XcStringsFile) -> Vec<(&str, Option<ExtractionState>)> {
    file.strings
        .iter()
        .map(|(key, entry)| (key.as_str(), entry.extraction_state.clone()))
        .collect()
}

/// Entries already present in the output catalog, in three different states.
fn existing_entries() -> Value {
    json!({
        "settings.title": {
            "extractionState": "migrated",
            "localizations": {
                "en": {"stringUnit": {"state": "translated", "value": "Preferences"}}
            }
        },
        "files_count": {"comment": "Shown in the file browser footer"},
        "legal.footer": {"extractionState": "stale", "shouldTranslate": false}
    })
}

fn existing_catalog() -> XcStringsFile {
    let catalog = json!({
        "sourceLanguage": SOURCE,
        "strings": existing_entries(),
        "version": "1.0"
    });
    parser::parse(&catalog.to_string()).unwrap()
}

#[test]
fn legacy_builder_marks_every_created_key_migrated() {
    let result = build_xcstrings_from_legacy(SOURCE, &every_creation_site(), None).unwrap();

    assert_eq!(
        extraction_states(&result.file),
        vec![
            ("settings.title", Some(ExtractionState::Migrated)),
            ("files_count", Some(ExtractionState::Migrated)),
            ("legal.footer", Some(ExtractionState::Migrated)),
            ("tracks_count", Some(ExtractionState::Migrated)),
        ]
    );
}

#[test]
fn manual_state_marks_every_created_key_manual() {
    let result = build_xcstrings_from_legacy_with_state(
        SOURCE,
        &every_creation_site(),
        None,
        MigrationExtractionState::Manual,
    )
    .unwrap();

    assert_eq!(
        extraction_states(&result.file),
        vec![
            ("settings.title", Some(ExtractionState::Manual)),
            ("files_count", Some(ExtractionState::Manual)),
            ("legal.footer", Some(ExtractionState::Manual)),
            ("tracks_count", Some(ExtractionState::Manual)),
        ]
    );
}

/// Formatted catalog that v3.0.0, before `extraction_state` existed, wrote for
/// `every_creation_site()`. The default state must keep producing these bytes.
const PRE_OPTION_OUTPUT: &str = r#"{
  "sourceLanguage" : "en",
  "strings" : {
    "settings.title" : {
      "extractionState" : "migrated",
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Settings"
          }
        },
        "de" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Einstellungen"
          }
        }
      }
    },
    "files_count" : {
      "extractionState" : "migrated",
      "localizations" : {
        "en" : {
          "variations" : {
            "plural" : {
              "one" : {
                "stringUnit" : {
                  "state" : "translated",
                  "value" : "%lld file"
                }
              },
              "other" : {
                "stringUnit" : {
                  "state" : "translated",
                  "value" : "%lld files"
                }
              }
            }
          }
        }
      }
    },
    "legal.footer" : {
      "extractionState" : "migrated",
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "new",
            "value" : ""
          }
        },
        "de" : {
          "stringUnit" : {
            "state" : "translated",
            "value" : "Impressum"
          }
        }
      }
    },
    "tracks_count" : {
      "extractionState" : "migrated",
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "state" : "new",
            "value" : ""
          }
        },
        "de" : {
          "variations" : {
            "plural" : {
              "one" : {
                "stringUnit" : {
                  "state" : "translated",
                  "value" : "%lld Track"
                }
              },
              "other" : {
                "stringUnit" : {
                  "state" : "translated",
                  "value" : "%lld Tracks"
                }
              }
            }
          }
        }
      }
    }
  },
  "version" : "1.0"
}
"#;

#[test]
fn legacy_builder_output_matches_pre_option_bytes() {
    let result = build_xcstrings_from_legacy(SOURCE, &every_creation_site(), None).unwrap();

    let formatted = formatter::format_xcstrings(&result.file).unwrap();

    assert_eq!(formatted, PRE_OPTION_OUTPUT);
}

#[test]
fn default_state_output_matches_pre_option_bytes() {
    let result = build_xcstrings_from_legacy_with_state(
        SOURCE,
        &every_creation_site(),
        None,
        MigrationExtractionState::default(),
    )
    .unwrap();

    let formatted = formatter::format_xcstrings(&result.file).unwrap();

    assert_eq!(formatted, PRE_OPTION_OUTPUT);
}

#[test]
fn manual_state_in_merge_mode_applies_only_to_keys_created_by_the_run() {
    let result = build_xcstrings_from_legacy_with_state(
        SOURCE,
        &every_creation_site(),
        Some(existing_catalog()),
        MigrationExtractionState::Manual,
    )
    .unwrap();

    assert_eq!(
        extraction_states(&result.file),
        vec![
            ("settings.title", Some(ExtractionState::Migrated)),
            ("files_count", None),
            ("legal.footer", Some(ExtractionState::Stale)),
            ("tracks_count", Some(ExtractionState::Manual)),
        ]
    );
    let existing = existing_entries();
    assert_eq!(
        [
            serde_json::to_value(&result.file.strings["settings.title"]).unwrap(),
            serde_json::to_value(&result.file.strings["files_count"]).unwrap(),
            serde_json::to_value(&result.file.strings["legal.footer"]).unwrap(),
        ],
        [
            existing["settings.title"].clone(),
            existing["files_count"].clone(),
            existing["legal.footer"].clone(),
        ]
    );
    // Pins current merge-mode behaviour, which predates #33: the per-locale
    // "— adding" warning is emitted before the merge step, so it also fires
    // for 'legal.footer', which the merge then skips (tracked in #38).
    assert_eq!(
        result.warnings,
        vec![
            "key 'legal.footer' found in locale 'de' but not in source — adding",
            "key 'tracks_count' found in locale 'de' but not in source — adding",
            "3 keys already exist in output, skipped",
        ]
    );
}

#[test]
fn manual_state_is_written_with_xcode_formatting() {
    let result = build_xcstrings_from_legacy_with_state(
        SOURCE,
        &every_creation_site(),
        None,
        MigrationExtractionState::Manual,
    )
    .unwrap();

    let formatted = formatter::format_xcstrings(&result.file).unwrap();

    assert_eq!(
        formatted.matches(r#""extractionState" : "manual""#).count(),
        4
    );
    assert_eq!(formatted.matches(r#""extractionState""#).count(), 4);
}
