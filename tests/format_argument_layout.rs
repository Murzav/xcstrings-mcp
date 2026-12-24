//! Arguments that a plural omits or that move into a substitution form (#56, #57).
//! Behaviour checked against Foundation and `xcstringstool compile` (Xcode 27.3).

#[path = "support/workflow_fixture.rs"]
mod workflow_fixture;

use serde_json::{Value, json};
use xcstrings_mcp::{
    model::{translation::CompletedTranslation, xcstrings::XcStringsFile},
    service::{file_validator, parser, validator, xliff},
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

/// Codes of the errors that concern the forms of `lieder`.
fn form_codes(source: Value, target: Value) -> Vec<String> {
    errors(&catalog(source, target))
        .into_iter()
        .filter(|(_, message)| message.contains(r#""substitution":"lieder""#))
        .map(|(code, _)| code)
        .collect()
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

/// The source shows its arguments through a substitution of another name, or
/// through plural forms. Either way it tells which arguments exist.
#[test]
fn form_of_a_renamed_substitution_takes_only_arguments_of_the_source() {
    let renamed = |parent: &str, other: &str| renamed_substitution(parent, "Ein Lied", other);
    let sources = [
        substitution("%#@n@ by %2$@", "%arg song", "%arg songs"),
        substitution("%#@n@", "%arg song by %2$@", "%arg songs by %2$@"),
        // The form without a position crashes, but still shows two arguments.
        substitution("%#@n@ by %2$@", "%@ has %arg song", "%arg songs"),
        plural("One song by %2$@", "%1$lld songs by %2$@"),
    ];
    for source in sources {
        for (other, expected) in [
            ("%arg Lieder", None),
            ("%arg Lieder %2$@", None),
            ("%arg Lieder %3$@", Some("format_specifier_count_mismatch")),
            ("%arg Lieder %2$lld", Some("format_specifier_type_mismatch")),
        ] {
            assert_eq!(
                form_codes(source.clone(), renamed("%#@lieder@ von %2$@", other)),
                Vec::from_iter(expected),
                "{source} | {other}"
            );
        }
    }
}

/// `lieder` exists only in the translation, whose number is argument 1.
fn renamed_substitution(parent: &str, one: &str, other: &str) -> Value {
    let mut value = substitution(parent, one, other);
    let forms = value["substitutions"]["n"].take();
    value["substitutions"] = json!({"lieder": forms});
    value
}

/// A crashing source form does not tell the positions of its arguments, but it
/// does tell their types. What the parent text says beats what a form says.
#[test]
fn contradictory_source_forms_do_not_add_arguments() {
    let target = |other: &str| renamed_substitution("%#@lieder@", "%arg Lied", other);
    let unclear = substitution("%#@n@", "%arg song", "%@ has %arg songs");
    let contradictory = substitution("%#@n@ by %2$@", "%2$lld song", "%arg songs");

    for (source, code) in [
        (unclear, "format_specifier_count_mismatch"),
        (contradictory, "format_specifier_type_mismatch"),
    ] {
        let found = |other| form_codes(source.clone(), target(other));
        assert_eq!(found("%arg Lieder %2$@"), NONE, "{source}");
        assert_eq!(found("%arg Lieder %2$lld"), [code], "{source}");
    }
}

#[test]
fn import_rejects_a_form_of_a_renamed_substitution_with_an_unknown_argument() {
    let source = substitution("%#@n@ by %2$@", "%arg song", "%arg songs");
    let target = renamed_substitution("%#@lieder@ von %2$@", "%arg Lied", "%arg Lieder");
    let file = catalog(source, target);
    let xml = xliff::export_supported(&file, "de", "L.xcstrings", false)
        .unwrap()
        .xml;
    let unknown = xml.replace("Lieder</target>", "Lieder %3$@</target>");
    assert_ne!(unknown, xml);

    let plan = |xml: &str| {
        let document = xliff::parse_document(xml).unwrap();
        xliff::plan_import(&file, &document, None).unwrap().report
    };

    assert_eq!(plan(&xml).rejected.len(), 0);
    let rejected: Vec<_> = plan(&unknown)
        .rejected
        .into_iter()
        .map(|item| item.message)
        .collect();
    assert!(
        rejected
            .iter()
            .any(|message| message.contains("the source has no argument 3")),
        "{rejected:?}"
    );
}

/// The catalog may already hold the wrong text, so the comparison with the
/// current translation alone would let it through again.
#[test]
fn submission_rejects_a_form_of_a_renamed_substitution_with_an_unknown_argument() {
    let submit = |value: &str| {
        let source = substitution("%#@n@ by %2$@", "%arg song", "%arg songs");
        let target = renamed_substitution("%#@lieder@ von %2$@", "%arg Lied", value);
        let file = catalog(source, target);
        let requests = workflow_fixture::capture(
            &file,
            json!([{"key": "k", "locale": "de", "value": value,
                    "path": [{"substitution": "lieder"}, {"plural": "other"}]}]),
        );
        let requests: Vec<CompletedTranslation> = serde_json::from_value(requests).unwrap();
        let rejected = validator::validate_translations(&file, &requests);
        rejected
            .into_iter()
            .map(|item| item.reason)
            .collect::<Vec<_>>()
    };

    assert_eq!(submit("%arg Lieder %2$@"), NONE);
    let reasons = submit("%arg Lieder %3$@");
    assert_eq!(reasons.len(), 1);
    assert!(
        reasons[0].contains("the source has no argument 3"),
        "{reasons:?}"
    );
}

/// Without a common substitution there are no forms to compare one by one.
#[test]
fn every_form_of_a_renamed_substitution_shows_what_the_source_always_shows() {
    let target = renamed_substitution;
    let source = || substitution("%#@n@", "%arg song by %2$@", "%arg songs by %2$@");
    let full = "%arg Lieder von %2$@";

    for complete in [
        target("%#@lieder@", "Ein Lied von %2$@", full),
        target("%#@lieder@ von %2$@", "Ein Lied", "%arg Lieder"),
    ] {
        assert_eq!(codes(source(), complete.clone()), NONE, "{complete}");
    }
    assert_eq!(
        codes(source(), target("%#@lieder@", "Ein Lied", full)),
        ["format_specifier_count_mismatch"]
    );
}

/// `n` always shows the name, although one form of `m` does not.
#[test]
fn argument_that_one_of_two_source_substitutions_always_shows_must_stay() {
    let forms = |one: &str, other: &str| substitution("", one, other)["substitutions"]["n"].take();
    let two = |first: &str, second: &str, one: &str| {
        let mut value = unit(&format!("%#@{first}@, %#@{second}@"));
        value["substitutions"] = json!({
            first: forms("one", "%arg of %2$@"),
            second: forms(one, "%arg by %2$@"),
        });
        value
    };
    let source = || two("m", "n", "one by %2$@");

    assert_eq!(codes(source(), two("p", "q", "eins von %2$@")), NONE);
    assert_eq!(
        codes(source(), two("p", "q", "eins")),
        ["format_specifier_count_mismatch"]
    );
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
