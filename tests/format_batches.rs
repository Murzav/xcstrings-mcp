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

/// Which of the requests are refused, whatever their order.
fn refused_paths(file: &XcStringsFile, requests: &[CompletedTranslation]) -> Vec<String> {
    let paths = |requests: &[CompletedTranslation]| {
        let refused = validator::validate_translations(file, requests).into_iter();
        let mut paths: Vec<_> = refused
            .map(|item| serde_json::to_string(&item.path.unwrap()).unwrap())
            .collect();
        paths.sort();
        paths
    };
    let reversed: Vec<_> = requests.iter().rev().cloned().collect();
    let found = paths(requests);
    assert_eq!(paths(&reversed), found);
    found
}

/// The name would be shown twice: only the text around the forms is wrong.
#[test]
fn refusal_does_not_depend_on_the_order_of_a_batch() {
    let file = without_german(inside());
    let forms = [
        ("one", "%arg Lied von %2$@"),
        ("other", "%arg Lieder von %2$@"),
    ];

    let refused = refused_paths(&file, &texts(&file, Some(ROOT_BY), &forms));
    assert_eq!(refused, ["[]"]);
}

/// The others move an argument, which works only if all of them are written.
#[test]
fn one_wrong_form_does_not_hold_back_a_move_of_the_others() {
    let two = |parent: &str, songs: [&str; 2]| {
        let mut value = substitution(parent, songs[0], songs[1]);
        let mut lists = substitution("", "%arg list", "%arg lists")["substitutions"]["n"].take();
        lists["argNum"] = json!(2);
        value["substitutions"]["m"] = lists;
        value
    };
    let file = catalog(
        two(
            "%#@n@ in %#@m@",
            ["%arg song by %3$@", "%arg songs by %3$@"],
        ),
        two(
            "%#@n@ in %#@m@",
            ["%arg Lied von %3$@", "%arg Lieder von %3$@"],
        ),
    );
    let forms = [("one", "%arg Lied"), ("other", "%arg Lieder")];
    let mut requests = texts(&file, Some("%#@n@ von %3$@ in %#@m@"), &forms);
    assert_eq!(refused_paths(&file, &requests), NONE);

    let mut wrong = requests[2].clone();
    wrong.value = "%arg Listen %4$@".into();
    let path = json!([{"substitution": "m"}, {"plural": "other"}]);
    wrong.path = serde_json::from_value(path.clone()).unwrap();
    requests.push(wrong);
    let expected = serde_json::to_string(&path).unwrap();
    assert_eq!(refused_paths(&file, &requests), [expected]);
}

/// Neither the text nor the forms fit into the key without the other.
#[test]
fn plain_translation_becomes_a_substitution_in_one_batch() {
    let file = catalog(outside(), unit("%1$lld Lieder von %2$@"));
    let forms = [("one", "%arg Lied"), ("other", "%arg Lieder")];

    let requests = texts(&file, Some(ROOT_BY), &forms);
    assert_eq!(refused(&file, &requests), NONE);
    let mut written = file.clone();
    let result = merger::merge_translations(&mut written, &requests);
    assert_eq!((result.accepted, result.rejected.len()), (3, 0));
    let german = &written.strings["k"].localizations.as_ref().unwrap()["de"];
    assert_eq!(german.string_unit.as_ref().unwrap().value, ROOT_BY);
    assert!(german.substitutions.as_ref().unwrap().contains_key("n"));

    assert_eq!(
        validator::validate_translations(&file, &requests[1..]).len(),
        2
    );
}

/// `%#@n@` stands in one text per device.
#[test]
fn argument_moves_to_the_texts_of_all_devices() {
    let by_device = |iphone: &str, mac: &str, one: &str, other: &str| {
        let mut value = substitution("", one, other);
        value.as_object_mut().unwrap().remove("stringUnit");
        let fallback = unit("%1$lld x %2$@");
        value["variations"] =
            json!({"device": {"iphone": unit(iphone), "mac": unit(mac), "other": fallback}});
        value
    };
    let source = by_device(
        "%#@n@ A",
        "%#@n@ B",
        "%arg song by %2$@",
        "%arg songs by %2$@",
    );
    let requests = |iphone: &str, mac: &str| {
        let file = without_german(source.clone());
        let mut requests = texts(
            &file,
            Some(iphone),
            &[("one", "%arg Lied"), ("other", "%arg Lieder")],
        );
        requests.push(requests[0].clone());
        requests[0].path = serde_json::from_value(json!([{"device": "iphone"}])).unwrap();
        let last = requests.last_mut().unwrap();
        last.path = serde_json::from_value(json!([{"device": "mac"}])).unwrap();
        last.value = mac.into();
        refused(&file, &requests)
    };

    assert_eq!(requests("%#@n@ von %2$@ A", "%#@n@ von %2$@ B"), NONE);
    assert_ne!(requests("%#@n@ von %2$@ A", "%#@n@ B"), NONE);
}

#[test]
fn argument_moves_from_one_substitution_to_another() {
    let two = |songs: [&str; 2], lists: [&str; 2]| {
        let mut value = substitution("%#@n@ in %#@m@", songs[0], songs[1]);
        let mut second = substitution("", lists[0], lists[1])["substitutions"]["n"].take();
        second["argNum"] = json!(3);
        value["substitutions"]["m"] = second;
        value
    };
    let file = catalog(
        unit("%1$lld songs in %3$lld lists by %2$@"),
        two(
            ["%arg Lied", "%arg Lieder"],
            ["%arg Liste von %2$@", "%arg Listen von %2$@"],
        ),
    );
    let mut requests = texts(
        &file,
        None,
        &[
            ("one", "%arg Lied von %2$@"),
            ("other", "%arg Lieder von %2$@"),
            ("one", "%arg Liste"),
            ("other", "%arg Listen"),
        ],
    );
    for (index, category) in [(2, "one"), (3, "other")] {
        let path = json!([{"substitution": "m"}, {"plural": category}]);
        requests[index].path = serde_json::from_value(path).unwrap();
    }

    assert_eq!(refused(&file, &requests), NONE);
    assert_eq!(
        validator::validate_translations(&file, &requests[2..]).len(),
        2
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

/// The forms are fine: only the text cannot replace the plural of the catalog.
#[test]
fn import_reports_the_text_that_does_not_fit_and_errors_of_other_keys() {
    let german = plural("%1$lld Lied von %2$@", "%1$lld Lieder von %2$@");
    let add = |mut file: XcStringsFile, german: &str| {
        let other = catalog(unit("Hi %@"), unit(german)).strings["k"].clone();
        file.strings.insert("greeting".into(), other);
        file
    };
    let file = add(catalog(inside(), german), "Hallo %@");
    let moved = substitution(ROOT_BY, "%arg Lied", "%arg Lieder");
    let exported = add(catalog(inside(), moved), "Hallo %@");

    let export = xliff::export_supported(&exported, "de", "L.xcstrings", false).unwrap();
    let xml = export.xml.replace("Hallo %@", "Hallo");
    let document = xliff::parse_document(&xml).unwrap();
    let plan = xliff::plan_import(&file, &document, None).unwrap();

    let found: Vec<_> = plan
        .report
        .rejected
        .iter()
        .map(|item| (item.unit_id.as_str(), item.code.as_str()))
        .collect();
    assert!(
        found.contains(&("greeting", "format_mismatch")),
        "{found:?}"
    );
    assert!(found.contains(&("k", "shape_conflict")), "{found:?}");
    assert!(
        !found
            .iter()
            .any(|(id, code)| id.starts_with('k') && *code == "format_mismatch")
    );
}
