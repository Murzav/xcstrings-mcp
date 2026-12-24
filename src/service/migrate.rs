use std::collections::HashSet;

use serde::Serialize;

use crate::error::XcStringsError;
use crate::model::xcstrings::{
    Localization, MigrationExtractionState, OrderedMap, StringEntry, StringUnit, TranslationState,
    XcStringsFile,
};
use crate::service::strings_parser::StringsEntry;
use crate::service::stringsdict_parser::StringsdictEntry;
use stringsdict::ExpansionBudget;

mod sources;
mod stringsdict;
mod tables;

pub use sources::{ParsedSources, parse_sources};
pub use tables::{FileSelection, SelectedTables, select_tables};

/// A parsed file ready for conversion, grouped by locale.
#[derive(Debug)]
pub struct ParsedLocaleData {
    pub strings: Vec<StringsEntry>,
    pub stringsdict: Vec<StringsdictEntry>,
}

#[derive(Debug, Serialize)]
pub struct MigrateResult {
    pub file: XcStringsFile,
    /// Keys this run created. Keys `existing` already held are not counted.
    pub total_keys: usize,
    pub locales_imported: Vec<LocaleImportStats>,
    /// Created keys with a plural rule in at least one locale.
    pub plural_keys: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct LocaleImportStats {
    pub locale: String,
    /// Created keys this locale has a value for.
    pub keys_count: usize,
}

/// Build XcStringsFile from pre-parsed legacy locale data.
///
/// `locale_data` is keyed by locale code (e.g., "en", "es").
/// `existing` enables merge mode — new keys are added, existing keys are skipped.
/// Created keys are marked `"extractionState": "migrated"`; see
/// [`build_xcstrings_from_legacy_with_state`] to choose another state.
pub fn build_xcstrings_from_legacy(
    source_language: &str,
    locale_data: &OrderedMap<String, ParsedLocaleData>,
    existing: Option<XcStringsFile>,
) -> Result<MigrateResult, XcStringsError> {
    build_xcstrings_from_legacy_with_state(
        source_language,
        locale_data,
        existing,
        MigrationExtractionState::Migrated,
    )
}

/// Build XcStringsFile from pre-parsed legacy locale data, writing
/// `extraction_state` on every key created by this run.
///
/// `locale_data` is keyed by locale code (e.g., "en", "es").
/// `existing` enables merge mode — new keys are added, existing keys are skipped.
/// The state applies only to keys created by this run: keys already present in
/// `existing` are left untouched, including their `extractionState`.
pub fn build_xcstrings_from_legacy_with_state(
    source_language: &str,
    locale_data: &OrderedMap<String, ParsedLocaleData>,
    existing: Option<XcStringsFile>,
    extraction_state: MigrationExtractionState,
) -> Result<MigrateResult, XcStringsError> {
    let mut warnings: Vec<String> = Vec::new();

    // Step 4: Validate source_language exists in locale_data
    if !locale_data.contains_key(source_language) {
        return Err(XcStringsError::InvalidFormat(format!(
            "source language '{}' not found in imported files (available: {}); the source text \
             must come from a file of the same table",
            source_language,
            locale_data.keys().cloned().collect::<Vec<_>>().join(", ")
        )));
    }

    if let Some(file) = &existing
        && file.source_language != source_language
    {
        return Err(XcStringsError::InvalidFormat(format!(
            "output catalog has source language '{}', not '{source_language}'",
            file.source_language
        )));
    }

    // Keys the output already holds are never written, so they must not reach the
    // counters or the warnings either: drop them before anything is built.
    let mut skipped: HashSet<&str> = HashSet::new();
    let mut created_plurals: HashSet<&str> = HashSet::new();
    let mut substituted: HashSet<&str> = HashSet::new();
    let mut budget = ExpansionBudget::new();
    let mut created: OrderedMap<&str, CreatedEntries<'_>> =
        OrderedMap::with_capacity(locale_data.len());
    for (locale, data) in locale_data {
        let is_new = |key: &str| {
            existing
                .as_ref()
                .is_none_or(|file| !file.strings.contains_key(key))
        };
        let mut entries = CreatedEntries::default();
        for entry in &data.strings {
            if is_new(&entry.key) {
                entries.strings.push(entry);
            } else {
                skipped.insert(&entry.key);
            }
        }
        for entry in &data.stringsdict {
            if is_new(&entry.key) {
                entries.stringsdict.push(entry);
                created_plurals.insert(&entry.key);
                if !stringsdict::fits_plain_variations(entry) {
                    substituted.insert(&entry.key);
                }
            } else {
                skipped.insert(&entry.key);
            }
        }
        created.insert(locale, entries);
    }

    // Step 5: Build XcStringsFile from source locale first
    let mut strings: OrderedMap<String, StringEntry> = OrderedMap::new();
    let source_data = &created[source_language];

    // Process source .strings entries
    for entry in &source_data.strings {
        let mut localizations = OrderedMap::new();
        let state = if entry.value.is_empty() {
            TranslationState::New
        } else {
            TranslationState::Translated
        };
        localizations.insert(
            source_language.to_owned(),
            Localization {
                string_unit: Some(StringUnit {
                    state,
                    value: entry.value.clone(),
                    ..Default::default()
                }),
                variations: None,
                substitutions: None,
                ..Default::default()
            },
        );

        if let Some(existing) = strings.get(&entry.key)
            && existing.localizations.is_some()
        {
            warnings.push(format!("duplicate key '{}': last value wins", entry.key));
        }

        strings.insert(
            entry.key.clone(),
            StringEntry {
                extraction_state: Some(extraction_state.into()),
                should_translate: true,
                comment: entry.comment.clone(),
                localizations: Some(localizations),
                ..Default::default()
            },
        );
    }

    // Process source .stringsdict entries (override .strings for same key)
    let plain_keys: HashSet<&str> = source_data
        .strings
        .iter()
        .map(|entry| entry.key.as_str())
        .collect();
    let mut plural_entries: HashSet<&str> = HashSet::new();
    for entry in &source_data.stringsdict {
        let mut localizations = OrderedMap::new();
        localizations.insert(
            source_language.to_owned(),
            convert_plural(
                entry,
                source_language,
                &substituted,
                &mut budget,
                &mut warnings,
            )?,
        );

        if !plural_entries.insert(&entry.key) {
            warnings.push(format!("duplicate key '{}': last value wins", entry.key));
        } else if plain_keys.contains(entry.key.as_str()) {
            warnings.push(format!(
                "key '{}': .stringsdict overrides .strings",
                entry.key
            ));
        }

        strings.insert(
            entry.key.clone(),
            StringEntry {
                extraction_state: Some(extraction_state.into()),
                should_translate: true,
                comment: None,
                localizations: Some(localizations),
                ..Default::default()
            },
        );
    }

    // Step 6: Add non-source locale translations
    let mut locales_imported = Vec::new();
    for (&locale, data) in &created {
        locales_imported.push(LocaleImportStats {
            locale: locale.to_owned(),
            keys_count: data.distinct_keys(),
        });
        if locale == source_language {
            continue;
        }
        warnings.extend(
            data.duplicate_keys()
                .map(|key| format!("duplicate key '{key}' in locale '{locale}': last value wins")),
        );

        // .strings translations
        for entry in &data.strings {
            if !strings.contains_key(&entry.key) {
                // Key in non-source but missing from source → add with warning
                warnings.push(format!(
                    "key '{}' found in locale '{}' but not in source — adding",
                    entry.key, locale
                ));
                let mut localizations = OrderedMap::new();
                localizations.insert(
                    source_language.to_owned(),
                    Localization {
                        string_unit: Some(StringUnit {
                            state: TranslationState::New,
                            value: String::new(),
                            ..Default::default()
                        }),
                        variations: None,
                        substitutions: None,
                        ..Default::default()
                    },
                );
                strings.insert(
                    entry.key.clone(),
                    StringEntry {
                        extraction_state: Some(extraction_state.into()),
                        should_translate: true,
                        comment: None,
                        localizations: Some(localizations),
                        ..Default::default()
                    },
                );
            }

            let string_entry = strings.get_mut(&entry.key).ok_or_else(|| {
                XcStringsError::InvalidFormat("internal: missing key after insert".into())
            })?;
            let localizations = string_entry
                .localizations
                .get_or_insert_with(OrderedMap::new);

            let state = if entry.value.is_empty() {
                TranslationState::New
            } else {
                TranslationState::Translated
            };
            localizations.insert(
                locale.to_owned(),
                Localization {
                    string_unit: Some(StringUnit {
                        state,
                        value: entry.value.clone(),
                        ..Default::default()
                    }),
                    variations: None,
                    substitutions: None,
                    ..Default::default()
                },
            );
        }

        // .stringsdict translations
        for entry in &data.stringsdict {
            if !strings.contains_key(&entry.key) {
                warnings.push(format!(
                    "key '{}' found in locale '{}' but not in source — adding",
                    entry.key, locale
                ));
                let mut localizations = OrderedMap::new();
                localizations.insert(
                    source_language.to_owned(),
                    Localization {
                        string_unit: Some(StringUnit {
                            state: TranslationState::New,
                            value: String::new(),
                            ..Default::default()
                        }),
                        variations: None,
                        substitutions: None,
                        ..Default::default()
                    },
                );
                strings.insert(
                    entry.key.clone(),
                    StringEntry {
                        extraction_state: Some(extraction_state.into()),
                        should_translate: true,
                        comment: None,
                        localizations: Some(localizations),
                        ..Default::default()
                    },
                );
            }

            let string_entry = strings.get_mut(&entry.key).ok_or_else(|| {
                XcStringsError::InvalidFormat("internal: missing key after insert".into())
            })?;
            let localizations = string_entry
                .localizations
                .get_or_insert_with(OrderedMap::new);
            localizations.insert(
                locale.to_owned(),
                convert_plural(entry, locale, &substituted, &mut budget, &mut warnings)?,
            );
        }
    }

    if !skipped.is_empty() {
        warnings.push(format!(
            "{} keys already exist in output, skipped",
            skipped.len()
        ));
    }

    // Step 7: Merge mode: `strings` holds only keys `existing` does not have
    let total_keys = strings.len();
    let file = match existing {
        Some(mut file) => {
            file.strings.extend(strings);
            file
        }
        None => XcStringsFile {
            source_language: source_language.to_owned(),
            strings,
            version: "1.0".to_owned(),
            ..Default::default()
        },
    };

    Ok(MigrateResult {
        file,
        total_keys,
        locales_imported,
        plural_keys: created_plurals.len(),
        warnings,
    })
}

/// One locale's entries for keys this run creates.
#[derive(Default)]
struct CreatedEntries<'a> {
    strings: Vec<&'a StringsEntry>,
    stringsdict: Vec<&'a StringsdictEntry>,
}

impl CreatedEntries<'_> {
    fn distinct_keys(&self) -> usize {
        let strings = self.strings.iter().map(|entry| entry.key.as_str());
        let plurals = self.stringsdict.iter().map(|entry| entry.key.as_str());
        strings.chain(plurals).collect::<HashSet<_>>().len()
    }

    /// Keys given twice in files of the same kind. A key in both kinds is normal:
    /// the `.stringsdict` entry is the plural form of the `.strings` one.
    fn duplicate_keys(&self) -> impl Iterator<Item = &str> {
        let mut plain = HashSet::new();
        let mut plural = HashSet::new();
        let strings = self.strings.iter().map(|entry| entry.key.as_str());
        let plurals = self.stringsdict.iter().map(|entry| entry.key.as_str());
        strings
            .filter(move |key| !plain.insert(*key))
            .chain(plurals.filter(move |key| !plural.insert(*key)))
    }
}

fn convert_plural(
    entry: &StringsdictEntry,
    locale: &str,
    substituted: &HashSet<&str>,
    budget: &mut ExpansionBudget,
    warnings: &mut Vec<String>,
) -> Result<Localization, XcStringsError> {
    let plain_variations = !substituted.contains(entry.key.as_str());
    let converted = stringsdict::convert_entry(entry, plain_variations, budget)?;
    for variable in &converted.undefined_variables {
        warnings.push(format!(
            "key '{}' in locale '{locale}' refers to '{variable}', which is not a plural rule",
            entry.key
        ));
    }
    for variable in &converted.unused_variables {
        warnings.push(format!(
            "key '{}' in locale '{locale}' never uses plural variable '{variable}', left out",
            entry.key
        ));
    }
    Ok(converted.localization)
}

#[cfg(test)]
#[path = "migrate_extraction_state_tests.rs"]
mod extraction_state_tests;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::service::stringsdict_parser::PluralVariable;
    use indexmap::IndexMap;

    #[test]
    fn source_language_not_in_locale_data_errors() {
        let locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        let result = build_xcstrings_from_legacy("en", &locale_data, None);
        assert!(result.is_err());
        let err = result.unwrap_err().to_string();
        assert!(
            err.contains("not found"),
            "should mention language not found: {err}"
        );
    }

    fn make_strings_entry(key: &str, value: &str) -> StringsEntry {
        StringsEntry {
            key: key.to_string(),
            value: value.to_string(),
            comment: None,
        }
    }

    fn make_simple_stringsdict_entry(key: &str) -> StringsdictEntry {
        let mut forms = BTreeMap::new();
        forms.insert("one".to_string(), "%lld item".to_string());
        forms.insert("other".to_string(), "%lld items".to_string());

        let mut variables = IndexMap::new();
        variables.insert(
            "count".to_string(),
            PluralVariable {
                format_specifier: "lld".to_string(),
                forms,
            },
        );

        StringsdictEntry {
            key: key.to_string(),
            format_key: "%#@count@".to_string(),
            variables,
        }
    }

    #[test]
    fn build_with_empty_strings_value_gets_new_state() {
        let mut locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        locale_data.insert(
            "en".to_string(),
            ParsedLocaleData {
                strings: vec![make_strings_entry("empty_key", "")],
                stringsdict: vec![],
            },
        );

        let result = build_xcstrings_from_legacy("en", &locale_data, None).unwrap();
        let entry = &result.file.strings["empty_key"];
        let locs = entry.localizations.as_ref().unwrap();
        let en_loc = &locs["en"];
        assert_eq!(
            en_loc.string_unit.as_ref().unwrap().state,
            TranslationState::New
        );
    }

    #[test]
    fn build_warns_on_duplicate_key() {
        let mut locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        locale_data.insert(
            "en".to_string(),
            ParsedLocaleData {
                strings: vec![
                    make_strings_entry("dup", "first"),
                    make_strings_entry("dup", "second"),
                ],
                stringsdict: vec![],
            },
        );

        let result = build_xcstrings_from_legacy("en", &locale_data, None).unwrap();
        assert!(
            result.warnings.iter().any(|w| w.contains("duplicate")),
            "should warn about duplicate key"
        );
    }

    #[test]
    fn stringsdict_overrides_strings_with_warning() {
        let mut locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        locale_data.insert(
            "en".to_string(),
            ParsedLocaleData {
                strings: vec![make_strings_entry("items_count", "plain value")],
                stringsdict: vec![make_simple_stringsdict_entry("items_count")],
            },
        );

        let result = build_xcstrings_from_legacy("en", &locale_data, None).unwrap();
        assert!(
            result.warnings.iter().any(|w| w.contains("overrides")),
            "should warn about stringsdict override"
        );
        assert_eq!(result.plural_keys, 1);
    }

    #[test]
    fn non_source_locale_adds_translations() {
        let mut locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        locale_data.insert(
            "en".to_string(),
            ParsedLocaleData {
                strings: vec![make_strings_entry("greeting", "Hello")],
                stringsdict: vec![],
            },
        );
        locale_data.insert(
            "es".to_string(),
            ParsedLocaleData {
                strings: vec![make_strings_entry("greeting", "Hola")],
                stringsdict: vec![],
            },
        );

        let result = build_xcstrings_from_legacy("en", &locale_data, None).unwrap();
        let locs = result.file.strings["greeting"]
            .localizations
            .as_ref()
            .unwrap();
        assert!(locs.contains_key("es"));
        assert_eq!(
            locs["es"].string_unit.as_ref().unwrap().state,
            TranslationState::Translated
        );
    }

    #[test]
    fn non_source_key_not_in_source_warns_and_adds() {
        let mut locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        locale_data.insert(
            "en".to_string(),
            ParsedLocaleData {
                strings: vec![make_strings_entry("greeting", "Hello")],
                stringsdict: vec![],
            },
        );
        locale_data.insert(
            "es".to_string(),
            ParsedLocaleData {
                strings: vec![
                    make_strings_entry("greeting", "Hola"),
                    make_strings_entry("extra_key", "Extra"),
                ],
                stringsdict: vec![],
            },
        );

        let result = build_xcstrings_from_legacy("en", &locale_data, None).unwrap();
        assert!(
            result
                .warnings
                .iter()
                .any(|w| w.contains("extra_key") && w.contains("not in source")),
            "should warn about key not in source"
        );
        assert!(result.file.strings.contains_key("extra_key"));
    }

    #[test]
    fn non_source_stringsdict_key_not_in_source() {
        let mut locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        locale_data.insert(
            "en".to_string(),
            ParsedLocaleData {
                strings: vec![make_strings_entry("greeting", "Hello")],
                stringsdict: vec![],
            },
        );
        locale_data.insert(
            "es".to_string(),
            ParsedLocaleData {
                strings: vec![],
                stringsdict: vec![make_simple_stringsdict_entry("plural_only_es")],
            },
        );

        let result = build_xcstrings_from_legacy("en", &locale_data, None).unwrap();
        assert!(
            result.warnings.iter().any(|w| w.contains("plural_only_es")),
            "should warn about stringsdict key not in source"
        );
        assert!(result.file.strings.contains_key("plural_only_es"));
    }

    #[test]
    fn non_source_empty_value_gets_new_state() {
        let mut locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        locale_data.insert(
            "en".to_string(),
            ParsedLocaleData {
                strings: vec![make_strings_entry("key1", "Value")],
                stringsdict: vec![],
            },
        );
        locale_data.insert(
            "fr".to_string(),
            ParsedLocaleData {
                strings: vec![make_strings_entry("key1", "")],
                stringsdict: vec![],
            },
        );

        let result = build_xcstrings_from_legacy("en", &locale_data, None).unwrap();
        let locs = result.file.strings["key1"].localizations.as_ref().unwrap();
        assert_eq!(
            locs["fr"].string_unit.as_ref().unwrap().state,
            TranslationState::New
        );
    }

    #[test]
    fn merge_mode_skips_existing_keys() {
        // First build a base file
        let mut locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        locale_data.insert(
            "en".to_string(),
            ParsedLocaleData {
                strings: vec![
                    make_strings_entry("existing", "Old"),
                    make_strings_entry("new_key", "New"),
                ],
                stringsdict: vec![],
            },
        );

        // Create an existing file with only "existing" key
        let mut existing_strings: OrderedMap<String, crate::model::xcstrings::StringEntry> =
            OrderedMap::new();
        let mut existing_locs = OrderedMap::new();
        existing_locs.insert(
            "en".to_string(),
            Localization {
                string_unit: Some(StringUnit {
                    state: TranslationState::Translated,
                    value: "Original".to_string(),
                    ..Default::default()
                }),
                variations: None,
                substitutions: None,
                ..Default::default()
            },
        );
        existing_strings.insert(
            "existing".to_string(),
            crate::model::xcstrings::StringEntry {
                extraction_state: None,
                should_translate: true,
                comment: None,
                localizations: Some(existing_locs),
                ..Default::default()
            },
        );
        let existing_file = XcStringsFile {
            source_language: "en".to_string(),
            strings: existing_strings,
            version: "1.0".to_string(),
            ..Default::default()
        };

        let result = build_xcstrings_from_legacy("en", &locale_data, Some(existing_file)).unwrap();

        // "existing" key should keep original value
        let locs = result.file.strings["existing"]
            .localizations
            .as_ref()
            .unwrap();
        assert_eq!(locs["en"].string_unit.as_ref().unwrap().value, "Original");
        // "new_key" should be added
        assert!(result.file.strings.contains_key("new_key"));
        // Should warn about skipped keys
        assert!(
            result.warnings.iter().any(|w| w.contains("skipped")),
            "should warn about skipped existing keys"
        );
    }

    #[test]
    fn locale_import_stats_counted_correctly() {
        let mut locale_data: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
        locale_data.insert(
            "en".to_string(),
            ParsedLocaleData {
                strings: vec![
                    make_strings_entry("k1", "V1"),
                    make_strings_entry("k2", "V2"),
                ],
                stringsdict: vec![],
            },
        );
        locale_data.insert(
            "de".to_string(),
            ParsedLocaleData {
                strings: vec![make_strings_entry("k1", "W1")],
                stringsdict: vec![],
            },
        );

        let result = build_xcstrings_from_legacy("en", &locale_data, None).unwrap();
        assert_eq!(result.locales_imported.len(), 2);

        let en_stats = result
            .locales_imported
            .iter()
            .find(|s| s.locale == "en")
            .unwrap();
        assert_eq!(en_stats.keys_count, 2);

        let de_stats = result
            .locales_imported
            .iter()
            .find(|s| s.locale == "de")
            .unwrap();
        assert_eq!(de_stats.keys_count, 1);
    }
}
