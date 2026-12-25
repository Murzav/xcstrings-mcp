//! Translations that correct what the source or an earlier translation got wrong
//! (#56, #57). Behaviour checked against Foundation and `xcstringstool compile`.
#[path = "support/format_catalog.rs"]
mod format_catalog;
#[path = "support/workflow_fixture.rs"]
mod workflow_fixture;

use format_catalog::*;
use serde_json::json;
use xcstrings_mcp::{
    model::translation::CompletedTranslation,
    service::{file_validator, validator},
};

/// A plain `%` before a word is read as an argument: `% d` in "% de".
#[test]
fn percent_sign_that_would_read_an_argument_is_an_error() {
    let cases = [
        ("%lld%% off %@", "%lld % de %@", vec!["unescaped_percent"]),
        ("%lld%% off %@", "%lld % pour %@", vec!["unescaped_percent"]),
        ("%dkm to %@", "%skm %@", vec!["unescaped_percent"]),
        ("%lld%% off %@", "%lld%% de %@", vec![]),
        ("%dkm to %@", "%dkm %@", vec![]),
        // Foundation reads `% P` and `%. G` as arguments too, and drops the sign
        // of `% R`: it prints "7  Rabatt".
        (
            "%lld%% off %@",
            "%lld % Personen %@",
            vec!["unescaped_percent"],
        ),
        ("%lld%% off %@", "%lld %. G %@", vec!["unescaped_percent"]),
        (
            "%lld%% off %@",
            "%lld % Rabatt %@",
            vec!["unescaped_percent"],
        ),
        ("%lld%%", "%lld %", vec!["unescaped_percent"]),
        // The source has the same defect.
        ("%lld%", "%lld %", vec![]),
        ("%lld%", "%lld % Personen", vec!["unescaped_percent"]),
        // Without arguments the text may not be a format string at all.
        ("100% free", "100 % de rabais", vec![]),
    ];
    for (source, target, expected) in cases {
        assert_eq!(codes(unit(source), unit(target)), expected, "{target}");
    }
}

/// Such a form has no source form that could show the sequence to be meant.
#[test]
fn percent_sign_in_a_form_that_only_the_translation_has_is_an_error() {
    let target = |other: &str| renamed_substitution("%#@lieder@ von %2$@", "%arg Lied", other);

    for source in [
        unit(SONGS),
        substitution("%#@n@ by %2$@", "%arg song", "%arg songs"),
    ] {
        assert_eq!(
            codes(source.clone(), target("%arg % der Lieder")),
            ["unescaped_percent"]
        );
        assert_eq!(codes(source, target("%arg%% der Lieder")), NONE);
    }
    let same = substitution("%#@n@ by %2$@", "%arg song", "%arg % der songs");
    assert_eq!(codes(same, target("%arg % der Lieder")), NONE);
}

/// "One of %lld" shows the first number, although the second is meant.
#[test]
fn plural_form_may_name_the_argument_that_the_source_form_gets_wrong() {
    let source = || plural("One of %lld", "%lld of %lld");
    let target = |one: &str| plural(one, "%lld von %lld");

    assert_eq!(codes(source(), target("Eins von %2$lld")), NONE);
    assert_eq!(codes(source(), target("Eins von %1$lld")), NONE);
    for (one, code) in [
        ("Eins von %3$lld", "format_specifier_count_mismatch"),
        ("Eins von %2$@", "format_specifier_count_mismatch"),
        ("Eins", "format_specifier_count_mismatch"),
    ] {
        assert_eq!(codes(source(), target(one)), [code], "{one}");
    }
    // An object is not what a count could be confused with.
    let object = plural("%@: one", "%@: %lld files in %@");
    assert_eq!(
        codes(object, plural("Eine in %3$@", "%@: %lld Dateien in %@")),
        ["format_specifier_count_mismatch"]
    );
    let numbered = plural("One of %1$lld", "%1$lld of %2$lld");
    assert_eq!(
        codes(numbered, target("Eins von %2$lld")),
        ["format_specifier_count_mismatch"]
    );
}

/// The source text has no argument of its own whose position could be wrong.
#[test]
fn plural_form_must_show_what_the_source_shows_inside_its_substitution() {
    let source = || substitution("%#@n@", "%arg song by %2$@", "%arg songs by %2$@");
    let full = "%1$lld Lieder von %2$@";

    assert_eq!(
        codes(source(), plural("%1$lld Lied", full)),
        ["format_specifier_count_mismatch"]
    );
    assert_eq!(codes(source(), plural("%1$lld Lied von %2$@", full)), NONE);
}

#[test]
fn argument_may_move_from_the_forms_to_the_parent_text() {
    let source = || substitution("%#@n@", "%arg song by %2$@", "%arg songs by %2$@");

    let moved = substitution("%#@n@ von %2$@", "%arg Lied", "%arg Lieder");
    assert_eq!(codes(source(), moved), NONE);
    let lost = substitution("%#@n@", "%arg Lied", "%arg Lieder");
    assert_eq!(
        codes(source(), lost),
        ["format_specifier_count_mismatch"; 2]
    );
}

/// The check for moved arguments looked at their positions and types only.
#[test]
fn arguments_that_stay_in_a_form_keep_their_format_and_number() {
    let source = || substitution("%#@n@", "%arg song, %2$.1f MB", "%arg songs, %2$.1f MB");
    let target = |other: &str| substitution("%#@n@", "%arg Lied, %2$.1f MB", other);

    assert_eq!(codes(source(), target("%arg Lieder, %2$.1f MB")), NONE);
    for (other, code) in [
        ("%arg Lieder, %2$f MB", "format_specifier_type_mismatch"),
        ("%arg Lieder, %2$05.1f MB", "format_specifier_type_mismatch"),
        (
            "%arg Lieder, %2$.1f/%2$.1f MB",
            "format_specifier_count_mismatch",
        ),
    ] {
        assert_eq!(codes(source(), target(other)), [code], "{other}");
    }
}

/// `other` is what most numbers use; nothing else shows the number.
#[test]
fn other_form_that_only_the_translation_has_must_show_the_number() {
    let missing = "format_specifier_count_mismatch";
    let many = plural("%lld", "%lld x %@");
    let twice = unit("%1$lld songs, all %1$lld by %2$@");
    for (source, parent, one, other, expected) in [
        (
            unit(SONGS),
            "%#@n@ von %2$@",
            "%arg Lied",
            "Lieder",
            vec![missing],
        ),
        (
            unit(SONGS),
            "%#@n@ von %2$@",
            "Ein Lied",
            "%arg Lieder",
            vec![],
        ),
        (twice, "%1$lld %#@n@ von %2$@", "Lied", "Lieder", vec![]),
        (many, "%#@n@", "%2$@", "%2$@", vec![missing]),
    ] {
        let target = substitution(parent, one, other);
        assert_eq!(codes(source, target), expected, "{parent} | {other}");
    }
    // The source leaves the number out as well.
    let vague = substitution("%#@n@ by %2$@", "%arg song", "Many songs");
    let german = renamed_substitution("%#@lieder@ von %2$@", "%arg Lied", "Viele Lieder");
    assert_eq!(codes(vague, german), NONE);
}

/// "%lld" in `one` shows the first number again, so only `other` has the second.
#[test]
fn argument_that_only_some_source_forms_show_must_not_disappear() {
    let source = || substitution("%#@n@", "%arg of %lld", "%arg of %2$lld");

    assert_eq!(
        codes(source(), unit("%lld")),
        ["format_specifier_count_mismatch"]
    );
    assert_eq!(codes(source(), unit("%1$lld von %2$lld")), NONE);

    // Argument 3 stands in the source text, so all forms need it.
    let source = substitution("%#@n@ in %3$lld", "%arg of %2$lld", "%arg of %lld");
    let target = substitution("%#@n@ in %2$lld", "%arg von %3$lld", "%arg von %lld");
    assert_eq!(codes(source, target), ["format_specifier_count_mismatch"]);
}

/// A form that only the translation has was compared with its current text, so
/// nobody could correct a wrong one.
#[test]
fn submission_corrects_a_form_that_the_source_does_not_have() {
    let submit = |parent: &str, current: &str, value: &str| {
        let target = substitution(parent, "Ein Lied", current);
        let file = catalog(unit(SONGS), target);
        let requests = workflow_fixture::capture(
            &file,
            json!([{"key": "k", "locale": "de", "value": value,
                    "path": [{"substitution": "n"}, {"plural": "other"}]}]),
        );
        let requests: Vec<CompletedTranslation> = serde_json::from_value(requests).unwrap();
        validator::validate_translations(&file, &requests).len()
    };
    const FULL: &str = "%#@n@ von %2$@";

    assert_eq!(submit(FULL, "%1$@ Lieder", "%arg Lieder"), 0);
    assert_eq!(submit(FULL, "%arg Lieder %3$@", "%arg Lieder"), 0);
    assert_eq!(submit("%#@n@", "%arg Lieder", "%arg Lieder von %2$@"), 0);
    // The name would be shown nowhere.
    assert_eq!(submit("%#@n@", "%arg Lieder von %2$@", "%arg Lieder"), 1);
    assert_eq!(submit(FULL, "%arg Lieder", "%arg Lieder %3$@"), 1);
    assert_eq!(submit(FULL, "%arg Lieder", "%arg Lieder %2$lld"), 1);
}

/// "Fallback value cannot be further varied".
#[test]
fn substitution_in_the_device_fallback_is_an_error() {
    let target = |fallback: &str, phone: &str| {
        let mut value = substitution("", "%arg Lied", "%arg Lieder");
        value.as_object_mut().unwrap().remove("stringUnit");
        value["variations"] = json!({"device": {"iphone": unit(phone), "other": unit(fallback)}});
        value
    };

    assert_eq!(
        codes(unit("%lld songs"), target("%#@n@", "%lld Lieder")),
        ["substitution_reference_mismatch"]
    );
    assert_eq!(
        codes(unit("%lld songs"), target("%lld Lieder", "%#@n@")),
        NONE
    );
}

#[test]
fn form_that_counts_its_arguments_from_the_first_gets_a_warning() {
    let warnings = |one: &str| {
        let source = plural("One of %lld", "%lld of %lld");
        let file = catalog(source, plural(one, "%lld von %lld"));
        let report = &file_validator::validate_file(&file, Some("de"))[0];
        let codes: Vec<_> = report
            .warnings
            .iter()
            .map(|issue| issue.issue_type.clone())
            .collect();
        codes
    };

    assert_eq!(warnings("Eins von %lld"), ["ambiguous_plural_argument"]);
    assert_eq!(warnings("Eins von %2$lld"), NONE);
}
