//! Texts of one key are checked together, as the key will be after the write.
#[path = "support/format_catalog.rs"]
mod format_catalog;
#[path = "support/workflow_fixture.rs"]
mod workflow_fixture;

use format_catalog::*;
use serde_json::{Value, json};
use xcstrings_mcp::{
    model::{translation::CompletedTranslation, xcstrings::XcStringsFile},
    service::{file_validator, merger, validator, xliff},
};

const ROOT: &str = "%#@n@";
const ROOT_BY: &str = "%#@n@ von %2$@";

fn inside() -> Value {
    substitution(ROOT, "%arg song by %2$@", "%arg songs by %2$@")
}

fn outside() -> Value {
    substitution("%#@n@ by %2$@", "%arg song", "%arg songs")
}

fn without_german(source: Value) -> XcStringsFile {
    let mut file = catalog(source, unit("x"));
    let texts = file.strings["k"].localizations.as_mut().unwrap();
    texts.shift_remove("de");
    file
}

fn texts(
    file: &XcStringsFile,
    root: Option<&str>,
    forms: &[(&str, &str)],
) -> Vec<CompletedTranslation> {
    let root = root.map(|value| (json!([]), value));
    let forms = forms
        .iter()
        .map(|(category, value)| (json!([{"substitution": "n"}, {"plural": category}]), *value));
    let requests: Vec<_> = root
        .into_iter()
        .chain(forms)
        .map(|(path, value)| json!({"key": "k", "locale": "de", "path": path, "value": value}))
        .collect();
    serde_json::from_value(workflow_fixture::capture(file, json!(requests))).unwrap()
}

/// Codes of the refusals; an accepted request must also leave a valid key behind.
fn refused(file: &XcStringsFile, requests: &[CompletedTranslation]) -> Vec<String> {
    let refused = validator::validate_translations(file, requests);
    if refused.is_empty() {
        let mut written = file.clone();
        merger::merge_translations(&mut written, requests);
        let report = &file_validator::validate_file(&written, Some("de"))[0];
        let wrong = report
            .errors
            .iter()
            .filter(|issue| issue.issue_type != "missing_plural_form");
        assert_eq!(wrong.count(), 0, "{:?}", report.errors);
    }
    refused.into_iter().map(|issue| issue.reason).collect()
}

#[test]
fn argument_moves_between_text_and_forms_in_one_batch() {
    let german_inside = substitution(ROOT, "%arg Lied von %2$@", "%arg Lieder von %2$@");
    let german_outside = substitution(ROOT_BY, "%arg Lied", "%arg Lieder");
    let to_root = (ROOT_BY, [("one", "%arg Lied"), ("other", "%arg Lieder")]);
    let to_forms = (
        ROOT,
        [
            ("one", "%arg Lied von %2$@"),
            ("other", "%arg Lieder von %2$@"),
        ],
    );
    for (file, (root, forms)) in [
        (catalog(inside(), german_inside), to_root),
        (without_german(inside()), to_root),
        (catalog(outside(), german_outside), to_forms),
        (without_german(outside()), to_forms),
    ] {
        let mut requests = texts(&file, Some(root), &forms);
        assert_eq!(refused(&file, &requests), NONE);
        requests.reverse();
        assert_eq!(refused(&file, &requests), NONE);
    }
}

#[test]
fn text_that_leaves_an_argument_shown_nowhere_is_refused() {
    let file = catalog(inside(), substitution(ROOT_BY, "%arg Lied", "%arg Lieder"));

    let reasons = refused(&file, &texts(&file, Some(ROOT), &[]));
    assert_eq!(reasons.len(), 1);
    assert!(
        reasons[0].contains("another text of this key"),
        "{reasons:?}"
    );
    assert_eq!(
        refused(&file, &texts(&file, Some("Neu: %#@n@ von %2$@"), &[])),
        NONE
    );
}

#[test]
fn wrong_text_does_not_hold_back_the_others_of_its_key() {
    let file = catalog(outside(), substitution(ROOT_BY, "%arg Lied", "%arg Lieder"));
    let forms = [("one", "%arg Song"), ("other", "%arg Songs %3$@")];

    let requests = texts(&file, Some("Neu: %#@n@ von %2$@"), &forms);
    let report = validator::validate_translations_detailed(&file, &requests);
    assert_eq!(report.rejected.len(), 1);
    assert_eq!(report.rejected[0].path, requests[2].path);
}

#[test]
fn locale_that_differs_from_an_existing_one_only_by_case_is_refused() {
    let file = catalog(unit("Save"), unit("Sichern"));
    let mut requests = texts(&file, Some("Sichern"), &[]);
    requests[0].locale = "DE".into();

    let refused = validator::validate_translations(&file, &requests);
    assert_eq!(refused.len(), 1);
    assert!(
        refused[0].reason.contains("\"de\""),
        "{}",
        refused[0].reason
    );
}

/// The XLIFF of `exported`, imported into `file`.
fn import(file: &XcStringsFile, exported: &XcStringsFile) -> Result<XcStringsFile, Vec<String>> {
    let export = xliff::export_supported(exported, "de", "L.xcstrings", false).unwrap();
    assert_eq!(export.skipped.len(), 0);
    let document = xliff::parse_document(&export.xml).unwrap();
    let plan = xliff::plan_import(file, &document, None).unwrap();
    let reasons = plan.report.rejected.into_iter().map(|item| item.message);
    plan.candidate.ok_or_else(|| reasons.collect())
}

#[test]
fn import_moves_an_argument_between_text_and_forms() {
    let german_inside = || substitution(ROOT, "%arg Lied von %2$@", "%arg Lieder von %2$@");
    let german_outside = || substitution(ROOT_BY, "%arg Lied", "%arg Lieder");
    for (source, old, new) in [
        (inside(), german_inside(), german_outside()),
        (outside(), german_outside(), german_inside()),
    ] {
        let exported = catalog(source.clone(), new);
        for file in [catalog(source.clone(), old), without_german(source)] {
            let written = import(&file, &exported).unwrap();
            let report = &file_validator::validate_file(&written, Some("de"))[0];
            assert_eq!(report.errors.len(), 0, "{:?}", report.errors);
        }
    }
}

/// Forms that the source does not have were compared with a plain "%arg".
#[test]
fn import_accepts_new_forms_that_validation_accepts() {
    for german in [
        substitution(ROOT_BY, "Ein Lied", "%arg Lieder"),
        substitution(ROOT, "Ein Lied von %2$@", "%arg Lieder von %2$@"),
    ] {
        let exported = catalog(unit("%lld songs by %@"), german);
        let written = import(&without_german(unit("%lld songs by %@")), &exported).unwrap();
        let report = &file_validator::validate_file(&written, Some("de"))[0];
        assert_eq!(report.errors.len(), 0, "{:?}", report.errors);
    }
}

#[test]
fn import_that_shows_an_argument_nowhere_is_refused() {
    let file = catalog(inside(), substitution(ROOT_BY, "%arg Lied", "%arg Lieder"));
    let lost = catalog(inside(), substitution(ROOT, "%arg Lied", "%arg Lieder"));

    let reasons = import(&file, &lost).unwrap_err();
    assert_eq!(reasons.len(), 2, "{reasons:?}");
}

/// The file has only the text around the substitution.
#[test]
fn import_that_breaks_a_text_of_the_catalog_is_refused() {
    let file = catalog(inside(), substitution(ROOT_BY, "%arg Lied", "%arg Lieder"));
    let xml = xliff::export_supported(&file, "de", "L.xcstrings", false)
        .unwrap()
        .xml;
    let import = |value: &str| {
        let mut document = xliff::parse_document(&xml).unwrap();
        for file in &mut document.files {
            file.units.retain(|unit| unit.id == "k");
            file.units[0].target = Some(value.into());
        }
        let plan = xliff::plan_import(&file, &document, None).unwrap();
        let reasons = plan.report.rejected.into_iter().map(|item| item.message);
        reasons.collect::<Vec<_>>()
    };

    let reasons = import("%1$#@n@");
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].contains("another text of the key"),
        "{reasons:?}"
    );
    assert_eq!(import("Neu: %1$#@n@ von %2$@"), NONE);
}
