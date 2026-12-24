//! Expected values were confirmed against Foundation and `xcstringstool`
//! (Xcode 27.3) by formatting each entry before and after conversion (#37).

use std::collections::BTreeMap;

use indexmap::IndexMap;
use serde_json::{Value, json};

use super::*;

const KEY: &str = "entry";

/// `variables`: name, value type, `other` form.
fn entry(format_key: &str, variables: &[(&str, &str, &str)]) -> StringsdictEntry {
    let variables: IndexMap<String, PluralVariable> = variables
        .iter()
        .map(|(name, specifier, other)| {
            let forms = BTreeMap::from([("other".to_owned(), (*other).to_owned())]);
            (
                (*name).to_owned(),
                PluralVariable {
                    format_specifier: (*specifier).to_owned(),
                    forms,
                },
            )
        })
        .collect();
    StringsdictEntry {
        key: KEY.to_owned(),
        format_key: format_key.to_owned(),
        variables,
    }
}

fn convert_one(entry: &StringsdictEntry) -> Result<ConvertedEntry, XcStringsError> {
    convert_entry(entry, true, None, &mut ExpansionBudget::new())
}

/// Root value, then (name, argNum, `other` form) per substitution.
fn convert(
    format_key: &str,
    variables: &[(&str, &str, &str)],
) -> (String, Vec<(String, Value, String)>) {
    let converted = convert_one(&entry(format_key, variables)).unwrap();
    assert_eq!(converted.undefined_variables, Vec::<String>::new());
    assert_eq!(converted.unused_variables, Vec::<String>::new());
    summary(&converted.localization)
}

fn summary(localization: &Localization) -> (String, Vec<(String, Value, String)>) {
    let json = serde_json::to_value(localization).unwrap();
    let substitutions = json["substitutions"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, substitution)| {
            (
                name.clone(),
                substitution["argNum"].clone(),
                text(&substitution["variations"]["plural"]["other"]),
            )
        })
        .collect();
    (text(&json), substitutions)
}

fn text(node: &Value) -> String {
    node["stringUnit"]["value"].as_str().unwrap().to_owned()
}

fn sub(name: &str, position: u32, other: &str) -> (String, Value, String) {
    (name.to_owned(), json!(position), other.to_owned())
}

const SONGS: (&str, &str, &str) = ("songs", "d", "%d songs");

#[test]
fn only_a_bare_reference_to_the_defined_variable_is_a_simple_plural() {
    let verdicts = [
        "%#@songs@",
        "%1$#@songs@",
        "%#@songs@ ",
        "%#@other@",
        "%#@songs",
        "%#@@",
        "%#@",
        "",
    ]
    .map(|format_key| simple_plural(&entry(format_key, &[SONGS])).is_some());

    assert_eq!(
        verdicts,
        [true, false, false, false, false, false, false, false]
    );
}

/// `xcstringstool` infers the counter of plain variations from the forms, so
/// they must show it: the declared specifier, as the first argument.
#[test]
fn plural_whose_forms_do_not_show_the_counter_becomes_a_substitution() {
    let cases = [
        ("%d songs", None),
        ("%@ has none", Some("%1$@ has none")),
        ("many, %2$d left", Some("many, %2$d left")),
        ("%02d songs", Some("%1$02d songs")),
        ("%i songs", Some("%1$i songs")),
        ("%d songs, %.1f MB", Some("%arg songs, %2$.1f MB")),
        ("Many songs", Some("Many songs")),
    ];

    let converted = cases.map(|(form, _)| {
        let localization = convert_one(&entry("%#@n@", &[("n", "d", form)]))
            .unwrap()
            .localization;
        localization
            .substitutions
            .is_some()
            .then(|| summary(&localization))
    });

    assert_eq!(
        converted,
        cases.map(|(_, form)| form.map(|form| ("%#@n@".to_owned(), vec![sub("n", 1, form)])))
    );
}

#[test]
fn substitution_keeps_the_declared_value_type() {
    let converted = convert_one(&entry("%#@n@!", &[("n", "lld", "%lld")])).unwrap();

    assert_eq!(
        serde_json::to_value(&converted.localization).unwrap()["substitutions"]["n"]["formatSpecifier"],
        "lld"
    );
}

#[test]
fn simple_plural_keeps_its_forms_as_plain_variations() {
    let converted = convert_one(&entry("%#@songs@", &[("songs", "d", "%d by %@")])).unwrap();

    assert_eq!(
        serde_json::to_value(&converted.localization).unwrap(),
        json!({"variations": {"plural": {"other": {
            "stringUnit": {"state": "translated", "value": "%d by %@"}
        }}}})
    );
}

#[test]
fn specifiers_get_the_argument_their_place_in_the_format_key_implies() {
    let cases = [
        ("%#@songs@ in %@", "%#@songs@ in %2$@", 1),
        ("%@ has %#@songs@", "%1$@ has %#@songs@", 2),
        ("%#@songs@ 100%% of %@", "%#@songs@ 100%% of %2$@", 1),
        (
            "%#@songs@ at %.1f or %05d",
            "%#@songs@ at %2$.1f or %3$05d",
            1,
        ),
        ("%#@songs@ pad %*d", "%#@songs@ pad %3$*2$d", 1),
        ("%#@songs@ over %dkm", "%#@songs@ over %2$dkm", 1),
        ("%#@songs@ of %li", "%#@songs@ of %2$li", 1),
    ];

    let converted = cases.map(|(format_key, _, _)| convert(format_key, &[SONGS]));

    assert_eq!(
        converted,
        cases.map(|(_, value, position)| {
            (value.to_owned(), vec![sub("songs", position, "%arg songs")])
        })
    );
}

#[test]
fn explicit_positions_are_kept_and_do_not_advance_the_numbering() {
    let cases = [
        ("%2$@ holds %1$#@songs@", 1),
        ("%2$#@songs@ by %1$@", 2),
        ("%#@songs@ in %2$@", 1),
    ];

    let converted = cases.map(|(format_key, _)| convert(format_key, &[SONGS]));

    assert_eq!(
        converted,
        cases.map(|(format_key, position)| {
            (
                format_key.to_owned(),
                vec![sub("songs", position, "%arg songs")],
            )
        })
    );
}

#[test]
fn arguments_follow_the_format_key_not_the_declaration_order() {
    let converted = convert(
        "%#@b@ and %#@a@",
        &[("a", "d", "%d apples"), ("b", "lld", "%lld beans")],
    );

    assert_eq!(
        converted,
        (
            "%#@b@ and %#@a@".to_owned(),
            vec![sub("a", 2, "%arg apples"), sub("b", 1, "%arg beans")]
        )
    );
}

#[test]
fn nested_variables_number_from_their_parent_without_moving_the_outer_numbering() {
    let converted = convert(
        "H%d %#@s@ T%d",
        &[("s", "d", "S%d[%#@a@]"), ("a", "d", "A%d")],
    );

    assert_eq!(
        converted,
        (
            "H%1$d %#@s@ T%3$d".to_owned(),
            vec![sub("s", 2, "S%arg[%#@a@]"), sub("a", 3, "A%arg")]
        )
    );
}

#[test]
fn only_the_variables_own_argument_and_specifier_become_arg() {
    let forms = [
        ("%d by %@", "%arg by %3$@"),
        ("%1$d of %2$d", "%1$d of %arg"),
        ("%03d", "%2$03d"),
        ("%lld", "%2$lld"),
        ("none, 100%%", "none, 100%%"),
        // `%argkm` would read as one longer word, `%arg個` does not.
        ("%dkm", "%2$dkm"),
        ("%d個", "%arg個"),
        ("%d.", "%arg."),
        // Marks and joiners attach to the `g` and break the token.
        ("%d\u{FE0F}\u{20E3}", "%2$d\u{FE0F}\u{20E3}"),
        ("%d\u{0301}", "%2$d\u{0301}"),
        ("%d\u{200D}", "%2$d\u{200D}"),
    ];

    let converted = forms.map(|(form, _)| convert("%@ %#@s@", &[("s", "d", form)]).1);

    assert_eq!(converted, forms.map(|(_, value)| vec![sub("s", 2, value)]));
}

#[test]
fn variable_used_for_two_arguments_becomes_two_substitutions() {
    let converted = convert("%#@n@ / %#@n@ / %1$#@n@", &[("n", "d", "%d items")]);

    assert_eq!(
        converted,
        (
            "%#@n@ / %#@n_2@ / %1$#@n@".to_owned(),
            vec![sub("n", 1, "%arg items"), sub("n_2", 2, "%arg items")]
        )
    );
}

#[test]
fn substitution_names_follow_arguments_not_word_order() {
    let n = &[("n", "d", "%d")];

    let english = convert("%1$#@n@ / %2$#@n@", n);
    let german = convert("%2$#@n@ / %1$#@n@", n);

    assert_eq!(english.0, "%1$#@n@ / %2$#@n_2@");
    assert_eq!(german.0, "%2$#@n_2@ / %1$#@n@");
    assert_eq!(english.1, german.1);
}

#[test]
fn generated_names_avoid_defined_and_undefined_variables() {
    let defined = convert(
        "%#@n@ %#@n@ %#@n_2@",
        &[("n", "d", "%d"), ("n_2", "d", "%d")],
    );
    let undefined = convert_one(&entry("%#@n@ %#@n@ %#@n_2@", &[("n", "d", "%d")])).unwrap();

    assert_eq!(defined.0, "%#@n@ %#@n_2_@ %#@n_2@");
    assert_eq!(summary(&undefined.localization).0, "%#@n@ %#@n_2_@ %#@n_2@");
}

/// A dropped variable is not in the catalog, so it cannot collide with a name;
/// reserving it would give this locale other names than its siblings.
#[test]
fn unused_variable_does_not_change_generated_names() {
    let converted = convert_one(&entry(
        "%#@n@ / %#@n@",
        &[("n", "d", "%d"), ("n_2", "d", "%d")],
    ))
    .unwrap();

    assert_eq!(converted.unused_variables, ["n_2"]);
    assert_eq!(summary(&converted.localization).0, "%#@n@ / %#@n_2@");
}

#[test]
fn unused_variable_is_left_out_and_reported() {
    let converted =
        convert_one(&entry("%#@songs@!", &[("spare", "d", "%d spare"), SONGS])).unwrap();

    assert_eq!(converted.unused_variables, ["spare"]);
    assert_eq!(
        summary(&converted.localization).1,
        [sub("songs", 1, "%arg songs")]
    );
}

#[test]
fn entry_whose_only_reference_is_undefined_has_no_substitutions() {
    let converted = convert_one(&entry("%#@missing@", &[SONGS])).unwrap();

    assert_eq!(converted.undefined_variables, ["missing"]);
    assert_eq!(converted.unused_variables, ["songs"]);
    assert_eq!(
        serde_json::to_value(&converted.localization).unwrap(),
        json!({"stringUnit": {"state": "translated", "value": "%#@missing@"}})
    );
}

#[test]
fn undefined_variable_takes_its_argument_and_is_reported_once() {
    let converted = convert_one(&entry("%#@width@ %#@songs@ %1$#@width@", &[SONGS])).unwrap();

    assert_eq!(converted.undefined_variables, ["width"]);
    assert_eq!(
        summary(&converted.localization),
        (
            "%#@width@ %#@songs@ %1$#@width@".to_owned(),
            vec![sub("songs", 2, "%arg songs")]
        )
    );
}

#[test]
fn cyclic_variables_are_an_error_naming_the_entry() {
    let cyclic = entry("%#@a@!", &[("a", "d", "%d %#@b@"), ("b", "d", "%d %#@a@")]);

    let error = convert_one(&cyclic).err().unwrap();

    assert!(matches!(error, XcStringsError::StringsdictParse(_)));
    assert!(
        error
            .to_string()
            .contains("entry 'entry' needs more than 256 plural substitutions; do its variables reference each other?"),
        "{error}"
    );
}

#[test]
fn substitution_limit_is_256_per_entry() {
    let references = |count: usize| "%#@n@ ".repeat(count);

    let at_limit = convert(&references(256), &[("n", "d", "%d")]).1.len();
    let over_limit = convert_one(&entry(&references(257), &[("n", "d", "%d")])).is_err();

    assert_eq!((at_limit, over_limit), (256, true));
}

/// Two placements, each copying a name (5 bytes), a specifier (3) and a form (7);
/// a value of 19 bytes that writes `songs` and `songs_2`; nine texts in all:
/// 2 * (5 + 3 + 7) + 19 + 5 + 7 + 9 * 128 = 1213.
const TWO_PLACEMENTS_SIZE: usize = 1213;

fn two_placements() -> StringsdictEntry {
    entry("%#@songs@ %#@songs@", &[("songs", "lld", "%lld ab")])
}

#[test]
fn expansion_budget_counts_every_copied_text() {
    let left_after = |available: usize| {
        let mut budget = ExpansionBudget(available);
        let converted = convert_entry(&two_placements(), true, None, &mut budget).is_ok();
        (converted, budget.0)
    };

    assert_eq!(left_after(TWO_PLACEMENTS_SIZE + 1), (true, 1));
    assert_eq!(left_after(TWO_PLACEMENTS_SIZE), (true, 0));
    // Only `songs_2` in the value, 7 + 128 bytes, does not fit.
    assert_eq!(left_after(TWO_PLACEMENTS_SIZE - 1), (false, 134));
}

#[test]
fn expansion_budget_is_shared_by_the_entries_of_a_run() {
    let twice = two_placements();
    let mut budget = ExpansionBudget(TWO_PLACEMENTS_SIZE);

    let first = convert_entry(&twice, true, None, &mut budget).is_ok();
    let error = convert_entry(&twice, true, None, &mut budget)
        .err()
        .unwrap();

    assert!(first);
    assert!(matches!(error, XcStringsError::StringsdictParse(_)));
    assert!(
        error.to_string().contains(
            "plural substitutions expand to more than 64 MB at entry 'entry'; migrate fewer files at once"
        ),
        "{error}"
    );
}

#[path = "stringsdict_naming_tests.rs"]
mod naming;
