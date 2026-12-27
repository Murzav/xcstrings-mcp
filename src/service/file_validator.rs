mod shape;
pub(crate) use shape::missing_paths;

use super::{assessment, validator};
use crate::model::translation::{
    CompletedTranslation, TranslationLeaf, ValidationIssue, ValidationReport,
};
use crate::model::xcstrings::{XcStringsFile, paths::LeafStep};
use std::collections::BTreeSet;

/// Validate all known leaves, retaining precise scope in every diagnostic.
pub fn validate_file(file: &XcStringsFile, locale: Option<&str>) -> Vec<ValidationReport> {
    let locales: BTreeSet<String> = locale
        .map(|locale| std::iter::once(locale.into()).collect())
        .unwrap_or_else(|| {
            file.strings
                .values()
                .filter_map(|entry| entry.localizations.as_ref())
                .flat_map(|locs| locs.keys())
                .filter(|locale| *locale != &file.source_language)
                .cloned()
                .collect()
        });
    let mut reports = Vec::with_capacity(locales.len());
    for locale in locales {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        for (key, entry) in &file.strings {
            if !entry.should_translate
                || !entry
                    .localizations
                    .as_ref()
                    .is_some_and(|locs| locs.contains_key(&locale))
            {
                continue;
            }
            let assessment = assessment::assess(key, entry, &file.source_language, &locale);
            for diagnostic in assessment.diagnostics {
                let code = serde_json::to_value(diagnostic.code)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "invalid_shape".into());
                errors.push(ValidationIssue {
                    key: key.to_owned(),
                    issue_type: code,
                    message: format!(
                        "{} (path: {})",
                        diagnostic.detail,
                        serde_json::to_string(&diagnostic.path).unwrap_or_default()
                    ),
                });
            }
            for leaf in &assessment.leaves {
                let (leaf_errors, leaf_warnings) = validate_leaf(file, key, &locale, leaf);
                errors.extend(leaf_errors);
                warnings.extend(leaf_warnings);
            }
        }
        reports.push(ValidationReport {
            locale,
            errors,
            warnings,
        });
    }
    reports
}

/// Validate one assessed destination. The caller handles shape diagnostics and
/// retains the typed path for reports that group issues by destination.
pub(crate) fn validate_leaf(
    file: &XcStringsFile,
    key: &str,
    locale: &str,
    leaf: &TranslationLeaf,
) -> (Vec<ValidationIssue>, Vec<ValidationIssue>) {
    let path = serde_json::to_string(&leaf.path).unwrap_or_default();
    let Some(value) = leaf.value.as_deref() else {
        let (code, message) = if let Some(LeafStep::Plural(category)) = leaf.path.last() {
            (
                "missing_plural_form",
                format!("missing required plural form: {category}"),
            )
        } else {
            (
                "missing_destination",
                "missing required translation destination".into(),
            )
        };
        let error = ValidationIssue {
            key: key.into(),
            issue_type: code.into(),
            message: format!("{message} (path: {path})"),
        };
        return (vec![error], Vec::new());
    };
    // Format validation expects an owned request; the caller retains the leaf.
    let request = CompletedTranslation {
        key: key.into(),
        locale: locale.into(),
        value: value.into(),
        path: Some(leaf.path.clone()),
        ..Default::default()
    };
    let mut formats = validator::validate_translation_formats(file, &request);
    if value.is_empty() {
        return (formats.format_errors, formats.warnings);
    }
    if value == leaf.source_text && locale != file.source_language {
        formats.warnings.push(ValidationIssue {
            key: key.into(),
            issue_type: "identical_to_source".into(),
            message: format!("translation is identical to source text (path: {path})"),
        });
    }
    let source_len = leaf.source_text.chars().count();
    let target_len = value.chars().count();
    if source_len > 5
        && (target_len > source_len * 3
            || target_len < ((source_len as f64 * 0.3).max(1.0) as usize))
    {
        formats.warnings.push(ValidationIssue {
            key: key.into(),
            issue_type: "suspicious_length".into(),
            message: format!(
                "translation length {target_len} chars is suspicious (source length {source_len} chars, path: {path})"
            ),
        });
    }
    (formats.format_errors, formats.warnings)
}

#[cfg(test)]
mod tests {
    use crate::model::xcstrings::TranslationState;
    use indexmap::IndexMap;
    use serde_json::json;

    use super::*;
    use crate::model::xcstrings::{Localization, StringEntry, StringUnit, XcStringsFile};

    fn make_file(entries: Vec<(&str, StringEntry)>) -> XcStringsFile {
        XcStringsFile {
            source_language: "en".to_string(),
            strings: entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
            version: "1.0".to_string(),
            ..Default::default()
        }
    }

    fn entry_with_translation(source: &str, locale: &str, translation: &str) -> StringEntry {
        let mut localizations = IndexMap::new();
        localizations.insert(
            "en".to_string(),
            Localization {
                string_unit: Some(StringUnit {
                    state: TranslationState::Translated,
                    value: source.to_string(),
                    ..Default::default()
                }),
                variations: None,
                substitutions: None,
                ..Default::default()
            },
        );
        localizations.insert(
            locale.to_string(),
            Localization {
                string_unit: Some(StringUnit {
                    state: TranslationState::Translated,
                    value: translation.to_string(),
                    ..Default::default()
                }),
                variations: None,
                substitutions: None,
                ..Default::default()
            },
        );
        StringEntry {
            extraction_state: None,
            should_translate: true,
            comment: None,
            localizations: Some(localizations),
            ..Default::default()
        }
    }

    #[test]
    fn validate_leaf_reports_an_absent_root_without_changing_the_file_locale_filter() {
        let file = make_file(vec![(
            "greeting",
            entry_with_translation("Hello", "uk", "Привіт"),
        )]);
        let assessment = assessment::assess("greeting", &file.strings["greeting"], "en", "de");

        let (errors, warnings) = validate_leaf(&file, "greeting", "de", &assessment.leaves[0]);

        assert_eq!(
            json!(errors),
            json!([{
                "key": "greeting",
                "issue_type": "missing_destination",
                "message": "missing required translation destination (path: [])"
            }])
        );
        assert_eq!(json!(warnings), json!([]));
        assert_eq!(
            json!(validate_file(&file, Some("de"))),
            json!([{
                "locale": "de", "errors": [], "warnings": []
            }])
        );
    }

    #[test]
    fn validate_file_distinguishes_missing_plural_from_explicit_blank() {
        let entry = serde_json::from_value(json!({
            "localizations": {
                "de": {"variations": {"plural": {
                    "other": {"stringUnit": {"state": "translated", "value": ""}}
                }}}
            }
        }))
        .unwrap();
        let file = make_file(vec![("%d items", entry)]);

        let reports = validate_file(&file, Some("de"));

        assert_eq!(
            json!(reports),
            json!([{
                "locale": "de",
                "errors": [{
                    "key": "%d items",
                    "issue_type": "missing_plural_form",
                    "message": r#"missing required plural form: one (path: [{"plural":"one"}])"#
                }],
                "warnings": []
            }])
        );
    }

    #[test]
    fn validate_file_checks_character_length_at_both_thresholds() {
        let file = make_file(vec![
            ("short", entry_with_translation("Ten chars!", "de", "Öl")),
            ("lower", entry_with_translation("Ten chars!", "de", "Öle")),
            (
                "upper",
                entry_with_translation("Twelve", "de", &"ä".repeat(18)),
            ),
            (
                "long",
                entry_with_translation("Twelve", "de", &"ä".repeat(19)),
            ),
        ]);

        let reports = validate_file(&file, Some("de"));

        assert_eq!(
            json!(reports),
            json!([{
                "locale": "de",
                "errors": [],
                "warnings": [
                    {
                        "key": "short",
                        "issue_type": "suspicious_length",
                        "message": "translation length 2 chars is suspicious (source length 10 chars, path: [])"
                    },
                    {
                        "key": "long",
                        "issue_type": "suspicious_length",
                        "message": "translation length 19 chars is suspicious (source length 6 chars, path: [])"
                    }
                ]
            }])
        );
    }

    #[test]
    fn test_validate_file_clean() {
        let file = make_file(vec![(
            "greeting",
            entry_with_translation("Hello", "uk", "Привіт"),
        )]);
        let reports = validate_file(&file, Some("uk"));
        assert_eq!(reports.len(), 1);
        assert!(reports[0].errors.is_empty());
        assert!(reports[0].warnings.is_empty());
    }

    #[test]
    fn test_validate_file_specifier_mismatch() {
        let file = make_file(vec![(
            "msg",
            entry_with_translation("%@ has %d items", "uk", "%@ має елементи"),
        )]);
        let reports = validate_file(&file, Some("uk"));
        assert_eq!(reports[0].errors.len(), 1);
        assert_eq!(
            reports[0].errors[0].issue_type,
            "format_specifier_count_mismatch"
        );
    }

    #[test]
    fn test_validate_file_specifier_type_mismatch() {
        let file = make_file(vec![(
            "msg",
            entry_with_translation("Hello %@", "uk", "Привіт %d"),
        )]);
        let reports = validate_file(&file, Some("uk"));
        assert_eq!(reports[0].errors.len(), 1);
        assert_eq!(
            reports[0].errors[0].issue_type,
            "format_specifier_type_mismatch"
        );
    }

    #[test]
    fn test_validate_file_identical_to_source() {
        let file = make_file(vec![(
            "ok_button",
            entry_with_translation("OK", "de", "OK"),
        )]);
        let reports = validate_file(&file, Some("de"));
        assert!(
            reports[0]
                .warnings
                .iter()
                .any(|w| w.issue_type == "identical_to_source")
        );
    }

    #[test]
    fn test_validate_file_suspicious_length() {
        let file = make_file(vec![(
            "long_key",
            entry_with_translation("This is a normal sentence", "de", "X"),
        )]);
        let reports = validate_file(&file, Some("de"));
        assert!(
            reports[0]
                .warnings
                .iter()
                .any(|w| w.issue_type == "suspicious_length")
        );
    }

    #[test]
    fn test_validate_file_specific_locale_filter() {
        let file = make_file(vec![(
            "greeting",
            entry_with_translation("Hello", "uk", "Привіт"),
        )]);
        let reports = validate_file(&file, Some("uk"));
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].locale, "uk");
    }

    #[test]
    fn test_validate_file_all_locales() {
        let mut localizations = IndexMap::new();
        localizations.insert(
            "en".to_string(),
            Localization {
                string_unit: Some(StringUnit {
                    state: TranslationState::Translated,
                    value: "Hello".to_string(),
                    ..Default::default()
                }),
                variations: None,
                substitutions: None,
                ..Default::default()
            },
        );
        localizations.insert(
            "de".to_string(),
            Localization {
                string_unit: Some(StringUnit {
                    state: TranslationState::Translated,
                    value: "Hallo".to_string(),
                    ..Default::default()
                }),
                variations: None,
                substitutions: None,
                ..Default::default()
            },
        );
        localizations.insert(
            "uk".to_string(),
            Localization {
                string_unit: Some(StringUnit {
                    state: TranslationState::Translated,
                    value: "Привіт".to_string(),
                    ..Default::default()
                }),
                variations: None,
                substitutions: None,
                ..Default::default()
            },
        );
        let entry = StringEntry {
            extraction_state: None,
            should_translate: true,
            comment: None,
            localizations: Some(localizations),
            ..Default::default()
        };
        let file = make_file(vec![("greeting", entry)]);

        let reports = validate_file(&file, None);
        assert_eq!(reports.len(), 2); // de and uk, not en (source)
        let locales: Vec<&str> = reports.iter().map(|r| r.locale.as_str()).collect();
        assert!(locales.contains(&"de"));
        assert!(locales.contains(&"uk"));
    }
}
