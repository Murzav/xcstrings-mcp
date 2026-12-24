//! Substitution names of translations follow their source (#37).

use super::*;

/// (name, argNum) of a translation's substitutions, and its value.
fn translate(
    source: &StringsdictEntry,
    translation: &StringsdictEntry,
) -> (String, Vec<(String, u32)>) {
    let names = convert_one(source).unwrap().names;
    let budget = &mut ExpansionBudget::new();
    let localization = convert_entry(translation, false, Some(&names), budget)
        .unwrap()
        .localization;
    let substitutions = localization
        .substitutions
        .unwrap()
        .into_iter()
        .map(|(name, substitution)| (name, substitution.arg_num.unwrap()))
        .collect();
    (localization.string_unit.unwrap().value, substitutions)
}

fn named(names: &[(&str, u32)]) -> Vec<(String, u32)> {
    names
        .iter()
        .map(|&(name, at)| (name.to_owned(), at))
        .collect()
}

#[test]
fn translation_takes_the_source_name_of_the_same_argument() {
    let source = entry("%@: %#@songs@", &[("songs", "d", "%d songs")]);
    let translation = entry("%2$#@lieder@ in %1$@", &[("lieder", "d", "%d Lieder")]);

    assert_eq!(
        translate(&source, &translation),
        ("%2$#@songs@ in %1$@".to_owned(), named(&[("songs", 2)]))
    );
}

#[test]
fn translation_using_fewer_arguments_keeps_the_source_name_of_its_argument() {
    let source = entry("%#@n@ %#@n@", &[("n", "d", "%d")]);
    let translation = entry("%2$#@n@", &[("n", "d", "%d")]);

    assert_eq!(
        translate(&source, &translation),
        ("%2$#@n_2@".to_owned(), named(&[("n_2", 2)]))
    );
}

#[test]
fn source_name_of_another_argument_is_not_reused() {
    let source = entry("%#@n@ %@", &[("n", "d", "%d")]);
    let translation = entry("%2$#@n@!", &[("n", "d", "%d")]);

    assert_eq!(
        translate(&source, &translation),
        ("%2$#@n_2@!".to_owned(), named(&[("n_2", 2)]))
    );
}

#[test]
fn several_plurals_of_one_argument_are_paired_only_by_variable() {
    let two = [("a", "d", "%d a"), ("b", "d", "%d b")];
    let source = entry("%1$#@a@ %1$#@b@", &two);
    let translation = entry("%1$#@b@ %1$#@x@", &[("b", "d", "%d b"), ("x", "d", "%d x")]);

    assert_eq!(
        translate(&source, &translation),
        ("%1$#@b@ %1$#@x@".to_owned(), named(&[("b", 1), ("x", 1)]))
    );
}

#[test]
fn source_name_the_translation_leaves_undefined_is_not_taken() {
    let source = entry("%#@songs@!", &[("songs", "d", "%d")]);
    let translation = entry("%#@lieder@ %#@songs@", &[("lieder", "d", "%d")]);

    assert_eq!(
        translate(&source, &translation),
        ("%#@lieder@ %#@songs@".to_owned(), named(&[("lieder", 1)]))
    );
}

#[test]
fn longer_source_name_is_charged_at_every_reference() {
    let names = convert_one(&entry("%#@songs@!", &[("songs", "d", "%d")]))
        .unwrap()
        .names;
    let translation = entry("%1$#@n@%1$#@n@", &[("n", "d", "%d")]);
    let mut budget = ExpansionBudget(MAX_EXPANSION);

    convert_entry(&translation, false, Some(&names), &mut budget).unwrap();

    // Name 5, specifier 1, form 2, value 14, two references of 5; six texts.
    assert_eq!(MAX_EXPANSION - budget.0, 5 + 1 + 2 + 14 + 2 * 5 + 6 * 128);
}
