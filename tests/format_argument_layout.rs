//! Arguments that a plural omits or that move into a substitution form (#56, #57).
//! Behaviour checked against Foundation and `xcstringstool compile` (Xcode 27.3).

use serde_json::{Value, json};
use xcstrings_mcp::{
    model::xcstrings::XcStringsFile,
    service::{file_validator, parser, xliff},
};

fn unit(value: &str) -> Value {
    json!({"stringUnit": {"state": "translated", "value": value}})
}

fn plural(one: &str, other: &str) -> Value {
    json!({"variations": {"plural": {"one": unit(one), "other": unit(other)}}})
}

/// `%#@n@` whose number is argument 1.
fn substitution(parent: &str, one: &str, other: &str) -> Value {
    let mut forms = plural(one, other);
    forms["argNum"] = json!(1);
    forms["formatSpecifier"] = json!("lld");
    let mut value = unit(parent);
    value["substitutions"] = json!({"n": forms});
    value
}

fn catalog(source: Value, target: Value) -> XcStringsFile {
    parser::parse(
        &json!({
            "sourceLanguage": "en",
            "strings": {"k": {"localizations": {"en": source, "de": target}}},
            "version": "1.0"
        })
        .to_string(),
    )
    .unwrap()
}

fn errors(file: &XcStringsFile) -> Vec<(String, String)> {
    file_validator::validate_file(file, Some("de"))[0]
        .errors
        .iter()
        .map(|issue| (issue.issue_type.clone(), issue.message.clone()))
        .collect()
}

fn codes(source: Value, target: Value) -> Vec<String> {
    let found = errors(&catalog(source, target));
    found.into_iter().map(|(code, _)| code).collect()
}

const NONE: [&str; 0] = [];
const CONFLICT: [&str; 1] = ["plural_argument_conflict"];

/// Foundation reads the number as an object for 1 and crashes.
#[test]
fn form_that_reads_the_number_as_another_type_is_an_error() {
    let file = catalog(
        plural("One file for %@", "%lld files for %@"),
        plural("Eine Datei für %@", "%lld Dateien für %@"),
    );

    assert_eq!(
        errors(&file),
        [(
            "plural_argument_conflict".to_owned(),
            "argument 1 is a number, but this form reads it as another type, which crashes the \
             app; name the positions of the other arguments, such as %2$@ \
             (path: [{\"plural\":\"one\"}])"
                .to_owned()
        )]
    );
}

#[test]
fn translation_may_correct_a_source_form_that_crashes() {
    let source = || plural("One file for %@", "%lld files for %@");
    for one in [
        "Eine Datei für %2$@",
        "%1$lld Datei für %2$@",
        "%lld Datei für %@",
    ] {
        assert_eq!(
            codes(source(), plural(one, "%lld Dateien für %@")),
            NONE,
            "{one}"
        );
    }
}

#[test]
fn correcting_a_form_still_requires_its_other_arguments() {
    let source = || plural("One file for %@", "%lld files for %@");
    for one in ["Eine Datei", "Eine Datei für %3$@", "Eine Datei für %2$lld"] {
        assert_eq!(
            codes(source(), plural(one, "%lld Dateien für %@")).len(),
            1,
            "{one}"
        );
    }
}

#[test]
fn numbered_and_numberless_forms_do_not_conflict() {
    for (one, other) in [
        ("One file for %2$@", "%1$lld files for %2$@"),
        ("One file", "%lld files"),
        ("%d file", "%lld files"),
    ] {
        assert_eq!(codes(plural(one, other), plural(one, other)), NONE, "{one}");
    }
}

#[test]
fn substitution_form_that_reads_the_number_as_another_type_is_an_error() {
    let forms = |one: &str| substitution("%#@n@", one, "%arg files for %2$@");

    assert_eq!(
        codes(forms("One file for %@"), forms("Eine Datei für %@")),
        CONFLICT
    );
    assert_eq!(
        codes(forms("One file for %@"), forms("Eine Datei für %2$@")),
        NONE
    );
}

#[test]
fn other_form_that_reads_the_number_as_another_type_is_an_error() {
    let source = || plural("%lld file for %@", "Files for %@");

    assert_eq!(
        codes(source(), plural("%lld Datei für %@", "Dateien für %@")),
        CONFLICT
    );
    assert_eq!(
        codes(source(), plural("%lld Datei für %@", "Dateien für %2$@")),
        NONE
    );
}

/// The call passes a number, whatever the source's `other` form says.
#[test]
fn plain_translation_of_a_conflicting_plural_must_read_the_number_as_a_number() {
    let source = || plural("%lld file", "Files %@");

    assert_eq!(codes(source(), unit("Dateien: %@")), CONFLICT);
    assert_eq!(codes(source(), unit("Dateien: %lld")), NONE);
}

const SONGS: &str = "%1$lld songs by %2$@";

#[test]
fn argument_may_move_into_a_substitution_form() {
    let target = substitution("%#@n@", "%arg Lied von %2$@", "%arg Lieder von %2$@");

    assert_eq!(codes(unit(SONGS), target), NONE);
}

/// Languages without plural forms need no substitution.
#[test]
fn argument_may_move_out_of_the_source_forms_into_a_plain_translation() {
    let source = || substitution("%#@n@", "%arg song by %2$@", "%arg songs by %2$@");

    assert_eq!(codes(source(), unit("%2$@: %1$lld")), NONE);
    assert_eq!(
        codes(source(), unit("%lld")),
        ["format_specifier_count_mismatch"]
    );
}

#[test]
fn argument_that_no_form_shows_is_still_missing() {
    const COUNT: &str = "format_specifier_count_mismatch";
    const TYPE: &str = "format_specifier_type_mismatch";
    // The error of the parent text, then those of the forms.
    for (one, other, expected) in [
        ("%arg Lied", "%arg Lieder", vec![COUNT]),
        ("%arg Lied", "%arg Lieder von %2$@", vec![COUNT]),
        (
            "%arg Lied %2$lld",
            "%arg Lieder %2$lld",
            vec![COUNT, TYPE, TYPE],
        ),
        (
            "%arg Lied %3$@",
            "%arg Lieder %3$@",
            vec![COUNT, COUNT, COUNT],
        ),
    ] {
        let target = substitution("%#@n@", one, other);
        assert_eq!(codes(unit(SONGS), target), expected, "{one} | {other}");
    }
}

/// The source has no such substitution to compare its forms with.
#[test]
fn form_of_a_new_substitution_must_not_read_its_number_as_another_type() {
    for (one, other, expected) in [
        ("Ein Lied %@", "%arg Lieder", 1),
        ("%arg Lied", "Lieder %@", 1),
        ("Ein Lied %@", "Lieder %@", 2),
        ("Ein Lied", "%arg Lieder", 0),
    ] {
        let codes = codes(unit(SONGS), substitution("%#@n@ von %2$@", one, other));
        assert_eq!(codes, vec![CONFLICT[0]; expected], "{one} | {other}");
    }
}

#[test]
fn form_of_a_new_substitution_takes_only_arguments_of_the_source() {
    for (other, expected) in [
        ("%arg Lieder %2$@", None),
        ("%arg Lieder %3$@", Some("format_specifier_count_mismatch")),
        ("%arg Lieder %2$lld", Some("format_specifier_type_mismatch")),
    ] {
        for source in [SONGS, "%lld songs by %2$@"] {
            let target = substitution("%#@n@ von %2$@", "Ein Lied", other);
            assert_eq!(
                codes(unit(source), target),
                Vec::from_iter(expected),
                "{source} | {other}"
            );
        }
    }
}

#[test]
fn export_with_a_moved_argument_can_be_imported_unchanged() {
    let target = substitution("%#@n@", "%arg Lied von %2$@", "%arg Lieder von %2$@");
    let file = catalog(unit(SONGS), target);

    let export = xliff::export_supported(&file, "de", "L.xcstrings", false).unwrap();
    assert_eq!((export.unit_count, export.skipped.len()), (3, 0));
    let document = xliff::parse_document(&export.xml).unwrap();
    let plan = xliff::plan_import(&file, &document, None).unwrap();

    let reasons: Vec<_> = plan
        .report
        .rejected
        .iter()
        .map(|item| &item.message)
        .collect();
    assert_eq!(reasons, [""; 0]);
    assert_eq!(plan.report.accepted, 3);
}

#[test]
fn import_rejects_a_form_that_loses_the_moved_argument() {
    let target = substitution("%#@n@", "%arg Lied von %2$@", "%arg Lieder von %2$@");
    let file = catalog(unit(SONGS), target);
    let xml = xliff::export_supported(&file, "de", "L.xcstrings", false)
        .unwrap()
        .xml;
    let lost = xml.replace("Lieder von %2$@", "Lieder");
    assert_ne!(lost, xml);

    let document = xliff::parse_document(&lost).unwrap();
    let plan = xliff::plan_import(&file, &document, None).unwrap();

    assert!(plan.candidate.is_none());
    assert!(!plan.report.rejected.is_empty());
}
