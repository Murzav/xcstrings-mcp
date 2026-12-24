//! Language tags ignore case, catalog keys do not. Every command must find the
//! locale under the spelling that the catalog already has.
use serde_json::{Value, json};
use xcstrings_mcp::XcStringsError;
use xcstrings_mcp::model::xcstrings::XcStringsFile;
use xcstrings_mcp::service::{locale, parser, xliff};

fn catalog(locales: &[&str]) -> XcStringsFile {
    let unit = |value: &str| json!({"stringUnit": {"state": "translated", "value": value}});
    let mut localizations = json!({"en": unit("Existing")});
    for locale in locales {
        localizations[*locale] = unit("Existente");
    }
    let file: Value = json!({
        "sourceLanguage": "en",
        "strings": {"k": {"localizations": localizations}},
        "version": "1.0"
    });
    parser::parse(&file.to_string()).unwrap()
}

/// Without its target the unit looks untranslated, and import, which does find
/// `pt-BR`, would replace the text that nobody was shown.
#[test]
fn export_shows_the_translation_stored_under_another_spelling() {
    let file = catalog(&["pt-BR"]);

    let export = xliff::export_supported(&file, "pt-br", "L.xcstrings", false).unwrap();

    assert_eq!(export.unit_count, 1);
    assert!(
        export.xml.contains(r#"target-language="pt-BR""#),
        "{}",
        export.xml
    );
    assert!(export.xml.contains("Existente</target>"), "{}", export.xml);
    let missing = xliff::export_supported(&file, "pt-br", "L.xcstrings", true).unwrap();
    assert_eq!(missing.unit_count, 0);
}

#[test]
fn export_refuses_a_locale_that_matches_two_spellings() {
    let file = catalog(&["pt-BR", "pt-Br"]);

    let error = xliff::export_supported(&file, "pt-br", "L.xcstrings", false).unwrap_err();

    assert!(error.to_string().contains("differ only by case"), "{error}");
    let exact = xliff::export_supported(&file, "pt-Br", "L.xcstrings", false).unwrap();
    assert!(exact.xml.contains(r#"target-language="pt-Br""#));
}

#[test]
fn locale_that_differs_only_by_case_cannot_be_added() {
    let mut file = catalog(&["pt-BR"]);

    for (requested, existing) in [("pt-br", "pt-BR"), ("EN", "en")] {
        let error = locale::add_locale(&mut file, requested).unwrap_err();
        assert!(
            matches!(&error, XcStringsError::LocaleAlreadyExists(found) if found == existing),
            "{error}"
        );
    }
    assert_eq!(locale::add_locale(&mut file, "pt").unwrap(), 1);
}
