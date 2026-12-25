use std::collections::BTreeSet;

use crate::error::XcStringsError;
use crate::model::translation::LocaleInfo;
use crate::model::xcstrings::XcStringsFile;
#[cfg(test)]
use crate::model::xcstrings::{Localization, StringUnit, TranslationState};
use crate::service::assessment;

/// Whether `locale` is the source language or occurs in any entry.
pub fn contains_locale(file: &XcStringsFile, locale: &str) -> bool {
    locale == file.source_language
        || file.strings.values().any(|entry| {
            entry
                .localizations
                .as_ref()
                .is_some_and(|locales| locales.contains_key(locale))
        })
}

/// The spelling the catalog has for `locale`, if it differs from it only by case.
pub(crate) fn other_spelling<'a>(file: &'a XcStringsFile, locale: &str) -> Option<&'a str> {
    if contains_locale(file, locale) {
        return None;
    }
    let texts = file
        .strings
        .values()
        .filter_map(|entry| entry.localizations.as_ref());
    texts
        .flat_map(|texts| texts.keys())
        .chain([&file.source_language])
        .find(|spelling| spelling.eq_ignore_ascii_case(locale))
        .map(String::as_str)
}

/// List all locales found across all entries with translation statistics.
pub fn list_locales(file: &XcStringsFile) -> Vec<LocaleInfo> {
    let mut all_locales = BTreeSet::new();
    for entry in file.strings.values() {
        if let Some(locs) = &entry.localizations {
            for locale in locs.keys() {
                all_locales.insert(locale.clone());
            }
        }
    }

    let total = file.strings.values().filter(|e| e.should_translate).count();

    all_locales
        .into_iter()
        .map(|locale| {
            let translated = file
                .strings
                .values()
                .filter(|e| e.should_translate)
                .filter(|e| assessment::assess("", e, &file.source_language, &locale).complete())
                .count();
            let percentage = if total == 0 {
                0.0
            } else {
                (translated as f64 / total as f64) * 100.0
            };
            LocaleInfo {
                locale,
                translated,
                total,
                percentage,
            }
        })
        .collect()
}

/// Add a new locale to all translatable entries.
/// Returns the number of keys initialized.
pub fn add_locale(file: &mut XcStringsFile, locale: &str) -> Result<usize, XcStringsError> {
    if locale.is_empty() {
        return Err(XcStringsError::InvalidFormat("locale is empty".into()));
    }
    // The source language may be in no entry, but blank texts for it would
    // replace the keys that serve as source text.
    if contains_locale(file, locale) {
        return Err(XcStringsError::LocaleAlreadyExists(locale.into()));
    }
    // Language tags ignore case: `pt-br` beside `pt-BR` would be the same language twice.
    let existing = file
        .strings
        .values()
        .filter_map(|entry| entry.localizations.as_ref())
        .flat_map(|locales| locales.keys())
        .chain([&file.source_language])
        .find(|existing| existing.eq_ignore_ascii_case(locale));
    if let Some(existing) = existing {
        return Err(XcStringsError::LocaleAlreadyExists(existing.clone()));
    }

    // Prepare every shape before mutating, so unsupported entries cannot leave a partial locale.
    let prepared: Vec<_> = file
        .strings
        .iter()
        .filter(|(_, entry)| entry.should_translate)
        .map(|(key, entry)| {
            let source = entry
                .localizations
                .as_ref()
                .and_then(|locs| locs.get(&file.source_language));
            assessment::initialize_locale(source, locale).map(|node| (key.clone(), node))
        })
        .collect::<Result<_, _>>()?;
    let count = prepared.len();
    for (key, node) in prepared {
        if let Some(entry) = file.strings.get_mut(&key) {
            entry
                .localizations
                .get_or_insert_with(Default::default)
                .insert(locale.into(), node);
        }
    }

    Ok(count)
}

/// Remove a locale from all entries in the file.
/// Returns the number of entries the locale was removed from.
pub fn remove_locale(
    file: &mut XcStringsFile,
    locale: &str,
    source_language: &str,
) -> Result<usize, XcStringsError> {
    if locale == source_language {
        return Err(XcStringsError::CannotRemoveSourceLocale(locale.into()));
    }

    // Verify locale exists in at least one entry
    let exists = file.strings.values().any(|entry| {
        entry
            .localizations
            .as_ref()
            .is_some_and(|locs| locs.contains_key(locale))
    });

    if !exists {
        return Err(XcStringsError::LocaleNotFound(locale.into()));
    }

    let mut count = 0;
    for entry in file.strings.values_mut() {
        if let Some(locs) = &mut entry.localizations
            && locs.shift_remove(locale).is_some()
        {
            count += 1;
        }
    }

    Ok(count)
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;

    use super::*;
    use crate::model::xcstrings::StringEntry;

    fn make_file(strings: IndexMap<String, StringEntry>) -> XcStringsFile {
        XcStringsFile {
            source_language: "en".to_string(),
            strings,
            version: "1.0".to_string(),
            ..Default::default()
        }
    }

    fn make_entry(locales: &[(&str, TranslationState)]) -> StringEntry {
        let mut localizations = IndexMap::new();
        for (locale, state) in locales {
            localizations.insert(
                locale.to_string(),
                Localization {
                    string_unit: Some(StringUnit {
                        state: state.clone(),
                        value: format!("value_{locale}"),
                        ..Default::default()
                    }),
                    variations: None,
                    substitutions: None,
                    ..Default::default()
                },
            );
        }
        StringEntry {
            extraction_state: None,
            should_translate: true,
            comment: None,
            localizations: if localizations.is_empty() {
                None
            } else {
                Some(localizations)
            },
            ..Default::default()
        }
    }

    fn make_nontranslatable_entry() -> StringEntry {
        StringEntry {
            extraction_state: None,
            should_translate: false,
            comment: None,
            localizations: None,
            ..Default::default()
        }
    }

    #[test]
    fn list_locales_correct_counts() {
        let mut strings = IndexMap::new();
        strings.insert(
            "key1".to_string(),
            make_entry(&[
                ("en", TranslationState::Translated),
                ("de", TranslationState::Translated),
            ]),
        );
        strings.insert(
            "key2".to_string(),
            make_entry(&[("en", TranslationState::Translated)]),
        );
        let file = make_file(strings);
        let locales = list_locales(&file);

        let de = locales.iter().find(|l| l.locale == "de").unwrap();
        assert_eq!(de.translated, 1);
        assert_eq!(de.total, 2);
        assert!((de.percentage - 50.0).abs() < f64::EPSILON);
    }

    #[test]
    fn list_locales_empty_file() {
        let file = make_file(IndexMap::new());
        let locales = list_locales(&file);
        assert!(locales.is_empty());
    }

    #[test]
    fn add_locale_creates_entries() {
        let mut strings = IndexMap::new();
        strings.insert(
            "key1".to_string(),
            make_entry(&[("en", TranslationState::Translated)]),
        );
        strings.insert(
            "key2".to_string(),
            make_entry(&[("en", TranslationState::Translated)]),
        );
        let mut file = make_file(strings);

        let count = add_locale(&mut file, "fr").unwrap();
        assert_eq!(count, 2);

        for entry in file.strings.values() {
            let locs = entry.localizations.as_ref().unwrap();
            let fr = locs.get("fr").unwrap();
            let su = fr.string_unit.as_ref().unwrap();
            assert_eq!(su.state, TranslationState::New);
            assert!(su.value.is_empty());
        }
    }

    #[test]
    fn add_locale_excludes_nontranslatable() {
        let mut strings = IndexMap::new();
        strings.insert(
            "key1".to_string(),
            make_entry(&[("en", TranslationState::Translated)]),
        );
        strings.insert("key2".to_string(), make_nontranslatable_entry());
        let mut file = make_file(strings);

        let count = add_locale(&mut file, "fr").unwrap();
        assert_eq!(count, 1);

        let nontrans = &file.strings["key2"];
        assert!(
            nontrans.localizations.is_none()
                || !nontrans.localizations.as_ref().unwrap().contains_key("fr")
        );
    }

    #[test]
    fn add_locale_duplicate_returns_error() {
        let mut strings = IndexMap::new();
        strings.insert(
            "key1".to_string(),
            make_entry(&[("de", TranslationState::New)]),
        );
        let mut file = make_file(strings);

        let result = add_locale(&mut file, "de");
        assert!(matches!(
            result.unwrap_err(),
            XcStringsError::LocaleAlreadyExists(_)
        ));
    }

    #[test]
    fn add_locale_empty_string_returns_error() {
        let mut file = make_file(IndexMap::new());
        let result = add_locale(&mut file, "");
        assert!(matches!(
            result.unwrap_err(),
            XcStringsError::InvalidFormat(_)
        ));
    }

    #[test]
    fn remove_locale_success() {
        let mut strings = IndexMap::new();
        strings.insert(
            "key1".to_string(),
            make_entry(&[
                ("en", TranslationState::Translated),
                ("de", TranslationState::Translated),
            ]),
        );
        strings.insert(
            "key2".to_string(),
            make_entry(&[
                ("en", TranslationState::Translated),
                ("de", TranslationState::New),
            ]),
        );
        let mut file = make_file(strings);

        let count = remove_locale(&mut file, "de", "en").unwrap();
        assert_eq!(count, 2);

        for entry in file.strings.values() {
            let locs = entry.localizations.as_ref().unwrap();
            assert!(!locs.contains_key("de"));
        }
    }

    #[test]
    fn remove_locale_rejects_source() {
        let mut strings = IndexMap::new();
        strings.insert(
            "key1".to_string(),
            make_entry(&[("en", TranslationState::Translated)]),
        );
        let mut file = make_file(strings);

        let result = remove_locale(&mut file, "en", "en");
        assert!(matches!(
            result.unwrap_err(),
            XcStringsError::CannotRemoveSourceLocale(_)
        ));
    }

    #[test]
    fn remove_locale_not_found() {
        let mut strings = IndexMap::new();
        strings.insert(
            "key1".to_string(),
            make_entry(&[("en", TranslationState::Translated)]),
        );
        let mut file = make_file(strings);

        let result = remove_locale(&mut file, "ja", "en");
        assert!(matches!(
            result.unwrap_err(),
            XcStringsError::LocaleNotFound(_)
        ));
    }

    #[test]
    fn remove_locale_includes_nontranslatable() {
        let mut strings = IndexMap::new();
        // Nontranslatable entry that still has locale data
        let mut nt_entry = make_nontranslatable_entry();
        let mut locs = IndexMap::new();
        locs.insert(
            "de".to_string(),
            Localization {
                string_unit: Some(StringUnit {
                    state: TranslationState::Translated,
                    value: "val".to_string(),
                    ..Default::default()
                }),
                variations: None,
                substitutions: None,
                ..Default::default()
            },
        );
        nt_entry.localizations = Some(locs);
        strings.insert("nt_key".to_string(), nt_entry);

        strings.insert(
            "key1".to_string(),
            make_entry(&[
                ("en", TranslationState::Translated),
                ("de", TranslationState::Translated),
            ]),
        );
        let mut file = make_file(strings);

        // remove_locale removes from ALL entries, including nontranslatable
        let count = remove_locale(&mut file, "de", "en").unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn remove_locale_preserves_order() {
        let mut strings = IndexMap::new();
        strings.insert(
            "key1".to_string(),
            make_entry(&[
                ("en", TranslationState::Translated),
                ("de", TranslationState::Translated),
                ("fr", TranslationState::Translated),
            ]),
        );
        let mut file = make_file(strings);

        remove_locale(&mut file, "de", "en").unwrap();

        let locs = file.strings["key1"].localizations.as_ref().unwrap();
        let keys: Vec<&String> = locs.keys().collect();
        assert_eq!(keys, vec!["en", "fr"]);
    }

    /// Without explicit source texts the language is in no entry, yet it exists.
    #[test]
    fn add_locale_refuses_the_source_language_without_localizations() {
        let mut file = make_file(IndexMap::from([("open".to_string(), make_entry(&[]))]));

        let error = add_locale(&mut file, "en").unwrap_err();

        assert!(matches!(error, XcStringsError::LocaleAlreadyExists(locale) if locale == "en"));
        assert!(file.strings["open"].localizations.is_none());
    }
}
