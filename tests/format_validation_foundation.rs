//! Format rules checked against Foundation and `xcstringstool compile` (Xcode 27.3).

use serde_json::{Value, json};
use xcstrings_mcp::{
    model::specifier::{analyze_format, compare_formats},
    service::{file_validator, parser},
};

fn unit(value: &str) -> Value {
    json!({"stringUnit": {"state": "translated", "value": value}})
}

fn plural(forms: &[(&str, &str)]) -> Value {
    let forms: serde_json::Map<String, Value> = forms
        .iter()
        .map(|(category, value)| ((*category).to_owned(), unit(value)))
        .collect();
    json!({"variations": {"plural": forms}})
}

fn substitution(position: u32, specifier: &str, forms: &[(&str, &str)]) -> Value {
    let mut value = plural(forms);
    value["argNum"] = json!(position);
    value["formatSpecifier"] = json!(specifier);
    value
}

fn with_substitutions(parent: &str, substitutions: Value) -> Value {
    let mut value = unit(parent);
    value["substitutions"] = substitutions;
    value
}

/// Codes of all errors in the Ukrainian translation, in catalog order.
fn errors(source: Value, target: Value) -> Vec<String> {
    let file = parser::parse(
        &json!({
            "sourceLanguage": "en",
            "strings": {"k": {"localizations": {"en": source, "uk": target}}},
            "version": "1.0"
        })
        .to_string(),
    )
    .unwrap();
    file_validator::validate_file(&file, Some("uk"))[0]
        .errors
        .iter()
        .map(|issue| issue.issue_type.clone())
        .collect()
}

fn codes(source: &str, target: &str) -> Vec<&'static str> {
    compare_formats(source, target)
        .errors
        .iter()
        .map(|issue| issue.code)
        .collect()
}

const NONE: [&str; 0] = [];

#[test]
fn long_modifier_is_valid_for_doubles_and_signed_integers() {
    assert_eq!(codes("%lf km of %li", "%2$li, %1$lf км"), NONE);
    assert_eq!(codes("%1$lf / %1$f", "%1$f / %1$lf"), NONE);
    assert_eq!(codes("%1$li / %1$ld", "%1$ld / %1$li"), NONE);
    assert_eq!(codes("%lf km", "%@ км"), ["format_specifier_type_mismatch"]);
    assert_eq!(codes("%li km", "%i км"), ["format_specifier_type_mismatch"]);
}

#[test]
fn percentages_glued_to_a_word_stay_prose() {
    for text in ["50%left", "100%high", "5%time", "20%less"] {
        let analysis = analyze_format(text);
        assert_eq!(analysis.ambiguous.len(), 1, "{text}");
        assert_eq!(analysis.arguments, [], "{text}");
        assert_eq!(analysis.problems, [], "{text}");
    }
}

#[test]
fn argument_names_are_labels_without_format_meaning() {
    let source = "%1$(count)lld of %2$(name)@";
    assert_eq!(codes(source, "%2$(name)@: %1$(count)lld"), NONE);
    assert_eq!(codes(source, "%2$@: %1$(quantity)lld"), NONE);
    assert_eq!(codes("%(count)lld of %(name)@", "%lld з %@"), NONE);
    assert_eq!(codes(source, "нічого"), ["format_specifier_count_mismatch"]);
    assert_eq!(
        codes(source, "%1$(count)@ %2$(name)@"),
        ["format_specifier_type_mismatch"]
    );
    assert_eq!(
        codes(source, "%2$(count)lld %1$(name)@"),
        [
            "format_specifier_type_mismatch",
            "format_specifier_type_mismatch"
        ]
    );
}

#[test]
fn names_are_read_only_where_the_compiler_removes_them() {
    let raw = |text: &str| -> Vec<String> {
        analyze_format(text)
            .arguments
            .into_iter()
            .map(|argument| argument.raw)
            .collect()
    };
    for text in [
        "%1$(a b)5lld",
        "%(n)-5d",
        "%(n)05.2lf",
        "%(n)+d",
        "%(count)dkm",
    ] {
        assert_eq!(raw(text), [text.trim_end_matches("km")], "{text}");
    }
    for text in [
        "10%(approx)",
        "10%(approx) d",
        "%()lld",
        "%(a(b))lld",
        "%(n)#x",
        "%(n)'d",
        "%(n)*d",
        "%(n).*f",
        "%(n)n",
        "%(count",
        "%%(n)d",
    ] {
        assert_eq!(raw(text), Vec::<String>::new(), "{text}");
    }
}

#[test]
fn plural_form_may_show_the_number_its_source_form_omits() {
    let source = || plural(&[("one", "One file"), ("other", "%lld files")]);
    let target = |one: &str, other: &str| {
        plural(&[
            ("one", one),
            ("few", "%lld файли"),
            ("many", "%lld файлів"),
            ("other", other),
        ])
    };

    assert_eq!(errors(source(), target("%lld файл", "%lld файлу")), NONE);
    assert_eq!(errors(source(), target("%1$lld файл", "%lld файлу")), NONE);
    assert_eq!(errors(source(), target("Один файл", "%lld файлу")), NONE);
    for wrong in ["%d файл", "%@ файл", "%2$lld файл", "%lld файл %lld"] {
        assert_eq!(
            errors(source(), target(wrong, "%lld файлу")),
            ["format_specifier_count_mismatch"],
            "{wrong}"
        );
    }
    assert_eq!(
        errors(source(), target("%lld файл", "файлу")),
        ["format_specifier_count_mismatch"]
    );
}

#[test]
fn number_is_the_only_argument_a_plural_form_may_add() {
    let source = || {
        plural(&[
            ("one", "%1$@ shared one file"),
            ("other", "%1$@ shared %2$lld files in %3$@"),
        ])
    };
    let target = |one: &str| {
        let full = "%1$@: %2$lld, %3$@";
        plural(&[("one", one), ("few", full), ("many", full), ("other", full)])
    };

    assert_eq!(errors(source(), target("%1$@: %2$lld файл")), NONE);
    assert_eq!(errors(source(), target("%1$@: %2$lld файл, %3$@")), NONE);
    assert_eq!(
        errors(source(), target("%1$@: файл у %3$@")),
        ["format_specifier_count_mismatch"]
    );
    assert_eq!(
        errors(source(), target("%2$lld файл")),
        ["format_specifier_count_mismatch"]
    );
}

#[test]
fn plural_form_that_shows_the_number_in_the_source_must_keep_it() {
    assert_eq!(
        errors(
            plural(&[("one", "%lld file"), ("other", "%lld files")]),
            plural(&[
                ("one", "Один файл"),
                ("few", "%lld файли"),
                ("many", "%lld файлів"),
                ("other", "%lld файлу"),
            ]),
        ),
        ["format_specifier_count_mismatch"]
    );
}

#[test]
fn substitution_forms_compare_the_argument_behind_arg() {
    let forms = |one: &'static str| {
        [
            ("one", one),
            ("few", "%arg км"),
            ("many", "%argкм"),
            ("other", "%1$dkm"),
        ]
    };
    let source = |one| {
        with_substitutions(
            "%#@n@",
            json!({"n": substitution(1, "d", &[("one", one), ("other", "%arg km")])}),
        )
    };
    let target = |one| with_substitutions("%#@n@", json!({"n": substitution(1, "d", &forms(one))}));

    assert_eq!(errors(source("%arg km"), target("%1$dkm")), NONE);
    assert_eq!(errors(source("A km"), target("%arg км")), NONE);
    assert_eq!(errors(source("A km"), target("Кілометр")), NONE);
    assert_eq!(
        errors(source("%arg km"), target("Кілометр")),
        ["substitution_placeholder_mismatch"]
    );
    assert_eq!(
        errors(source("A km"), target("%2$d км")),
        ["format_specifier_count_mismatch"]
    );
}

fn nested(file_form: &str, parent: &str) -> Value {
    let all = |text| {
        [
            ("one", text),
            ("few", text),
            ("many", text),
            ("other", text),
        ]
    };
    with_substitutions(
        parent,
        json!({
            "f": substitution(1, "lld", &all(file_form)),
            "d": substitution(2, "lld", &all("%arg dirs")),
        }),
    )
}

#[test]
fn references_inside_substitution_forms_are_checked() {
    let source = || nested("%arg files in %#@d@", "%#@f@");

    assert_eq!(errors(source(), nested("%#@d@: %arg", "%#@f@")), NONE);
    assert_eq!(errors(source(), nested("%2$#@d@: %arg", "%#@f@")), NONE);
    // Foundation prints "5 файлів 777 dirs": the parent text shows the second number.
    assert_eq!(errors(source(), nested("%arg файлів", "%#@f@ %#@d@")), NONE);
    assert_eq!(
        errors(source(), nested("%arg файлів", "%#@f@")),
        [
            // `d` is left without a reference.
            "invalid_shape",
            "format_specifier_count_mismatch",
            "format_specifier_count_mismatch",
            "format_specifier_count_mismatch",
            "format_specifier_count_mismatch"
        ]
    );
}

#[test]
fn references_the_compiler_refuses_are_reported_once() {
    let source = || nested("%arg files in %#@d@", "%#@f@");
    let first = |target| errors(source(), target).into_iter().next();
    let shape = Some("invalid_shape".to_owned());

    assert_eq!(first(nested("%arg in %#@missing@", "%#@f@")), shape);
    assert_eq!(first(nested("%arg in %3$#@d@", "%#@f@")), shape);
    assert_eq!(first(nested("%arg in %#@f@", "%#@f@ %#@d@")), shape);
    assert_eq!(first(nested("%arg", "%#@f@")), shape);
}

#[test]
fn unnumbered_arguments_beside_references_count_on_their_own() {
    let with = |parent: &str, position| {
        let form = "%arg";
        let all = [
            ("one", form),
            ("few", form),
            ("many", form),
            ("other", form),
        ];
        with_substitutions(parent, json!({"n": substitution(position, "lld", &all)}))
    };

    assert_eq!(
        errors(with("%@ has %#@n@", 2), with("%#@n@: %1$@", 2)),
        NONE
    );
    assert_eq!(errors(with("Has %#@n@", 2), with("Має %#@n@", 2)), NONE);
    // `String(format:)` crashes here: `%@` reads argument 1, the number.
    assert_eq!(
        errors(with("%#@n@ by %@", 1), with("%#@n@ від %@", 1)),
        [
            "incompatible_positional_argument",
            "incompatible_positional_argument"
        ]
    );
}
