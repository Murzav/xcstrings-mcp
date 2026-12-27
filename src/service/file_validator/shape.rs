use crate::model::{
    plural::plural_categories,
    specifier::{FormatArgumentRole, observed_format_arguments},
    translation::TranslationLeaf,
    xcstrings::{
        Localization,
        paths::{LeafPath, LeafStep, collect_leaves, find_leaf},
    },
};
use crate::service::assessment;
use std::collections::{HashMap, HashSet};

/// Check source coverage after validating both shapes. An existing target drives
/// assessment, so branches it lost entirely never appear as missing values.
pub(crate) fn missing_paths(
    source: Option<&Localization>,
    target: Option<&Localization>,
    locale: &str,
    leaves: &[TranslationLeaf],
    simple_other: bool,
) -> Vec<LeafPath> {
    let (Some(source), Some(target)) = (source, target) else {
        // An absent target already projects the full source shape.
        return Vec::new();
    };
    if source.variations.is_none() && source.substitutions.is_none() {
        return Vec::new();
    }
    if simple_other && target.variations.is_none() && target.substitutions.is_none() {
        return Vec::new();
    }
    let Ok(categories) = plural_categories(locale) else {
        // Assessment reports the unknown locale separately.
        return Vec::new();
    };
    let mut covered = HashSet::with_capacity(leaves.len());
    for leaf in leaves {
        // Include synthesized missing forms. Each already has a leaf diagnostic.
        let path = leaf.path.as_slice();
        covered.insert(path);
        if matches!(path, [LeafStep::Device(_), LeafStep::Plural(_)]) {
            // Either axis can be a target-only refinement of the source.
            covered.insert(&path[..1]);
            covered.insert(&path[1..]);
        }
    }
    // Supported paths have at most one plural axis. Expand it once using
    // the same target-locale categories and fallback as a newly planned locale.
    let expected = assessment::required_shape(source, &categories, true);
    let mut missing: Vec<_> = collect_leaves(&expected)
        .leaves
        .into_iter()
        .map(|leaf| leaf.path)
        // A root text can be expressed by target variations instead.
        .filter(|path| !path.is_empty() && !covered.contains(path.as_slice()))
        .collect();
    if !missing.is_empty() && (source.substitutions.is_some() || target.substitutions.is_some()) {
        match_alternate_plurals(&expected, target, leaves, &mut missing);
    }
    missing
}

/// A translation can rename a substitution or move its forms to/from the
/// root. Reserve exact paths first, then use each remaining target form once.
fn match_alternate_plurals(
    expected: &Localization,
    target: &Localization,
    leaves: &[TranslationLeaf],
    missing: &mut Vec<LeafPath>,
) {
    let mut available = HashMap::new();
    for leaf in leaves {
        if find_leaf(expected, &leaf.path).is_none()
            && let Some(form) = plural_identity(target, &leaf.path)
        {
            *available.entry(form).or_insert(0usize) += 1;
        }
    }
    missing.retain(|path| {
        let Some(count) = plural_identity(expected, path).and_then(|id| available.get_mut(&id))
        else {
            return true;
        };
        if *count == 0 {
            return true;
        }
        *count -= 1;
        false
    });
}

fn plural_identity(node: &Localization, path: &[LeafStep]) -> Option<(u32, String, String)> {
    match path {
        [LeafStep::Substitution(name), LeafStep::Plural(category)] => {
            let sub = node.substitutions.as_ref()?.get(name)?;
            Some((
                sub.arg_num?,
                format!("%{}", sub.format_specifier.as_ref()?),
                category.to_owned(),
            ))
        }
        [LeafStep::Plural(category)] => {
            // A plain plural uses the first numeric argument by position in
            // "other". A singular form can omit the number altogether.
            let forms = node.variations.as_ref()?.plural.as_ref()?;
            let (position, format) = match forms.get("other").and_then(|n| n.string_unit.as_ref()) {
                Some(other) if !other.value.trim().is_empty() => number(&other.value)?,
                _ => {
                    // Missing other is already a target diagnostic. Infer the
                    // selector only if the surviving forms agree on it.
                    let mut numbers = forms
                        .values()
                        .filter_map(|n| number(&n.string_unit.as_ref()?.value));
                    let first = numbers.next()?;
                    numbers.all(|next| next == first).then_some(first)?
                }
            };
            Some((position, format, category.to_owned()))
        }
        _ => None,
    }
}

fn number(text: &str) -> Option<(u32, String)> {
    observed_format_arguments(text)
        .ok()?
        .into_iter()
        .filter(|arg| {
            arg.role == FormatArgumentRole::Value
                && !arg.format.ends_with(['@', 's', 'S', 'p', 'n'])
        })
        .min_by_key(|arg| arg.position)
        .map(|arg| (arg.position, arg.format))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::xcstrings::StringEntry;
    use serde_json::{Value, json};

    fn unit(value: &str) -> Value {
        json!({"stringUnit": {"state": "translated", "value": value}})
    }

    fn plural() -> Value {
        json!({"variations": {"plural": {"one": unit("%d file"), "other": unit("%d files")}}})
    }

    fn named(name: &str, position: u32, specifier: &str) -> Value {
        let mut root = unit(&format!("%#@{name}@"));
        root["substitutions"] = json!({(name): {
            "argNum": position, "formatSpecifier": specifier,
            "variations": {"plural": {
                "one": unit("%arg song by %2$@"), "other": unit("%arg songs by %2$@")
            }}
        }});
        root
    }

    fn songs() -> Value {
        json!({"variations": {"plural": {
            "one": unit("%1$lld Lied von %2$@"), "other": unit("%1$lld Lieder von %2$@")
        }}})
    }

    fn missing(source: Value, target: Value, locale: &str, simple_other: bool) -> Value {
        let entry: StringEntry = serde_json::from_value(json!({
            "localizations": {"en": source, (locale): target}
        }))
        .unwrap();
        let report = assessment::assess("files", &entry, "en", locale);
        let nodes = entry.localizations.as_ref().unwrap();
        json!(missing_paths(
            nodes.get("en"),
            nodes.get(locale),
            locale,
            &report.leaves,
            simple_other,
        ))
    }

    #[test]
    fn renamed_substitution_keeps_the_same_count() {
        assert_eq!(
            missing(named("n", 1, "lld"), named("lieder", 1, "lld"), "de", false),
            json!([])
        );
    }

    #[test]
    fn named_substitution_can_become_a_root_plural() {
        assert_eq!(
            missing(named("n", 1, "lld"), songs(), "de", false),
            json!([])
        );
    }

    #[test]
    fn missing_other_is_already_counted_on_the_target_after_a_plural_move() {
        let partial = json!({"variations":{"plural":{"one":unit("%1$lld Lied von %2$@")}}});
        assert_eq!(
            missing(named("n", 1, "lld"), partial, "de", false),
            json!([])
        );
    }

    #[test]
    fn unidentifiable_partial_form_does_not_match_an_unrelated_count() {
        let partial = json!({"variations":{"plural":{
            "one":unit("%1$lld Lied von %2$@"),"few":unit("%3$lld Lieder von %2$@")
        }}});
        assert_eq!(
            missing(named("n", 1, "lld"), partial, "de", false),
            json!([[{"substitution":"n"},{"plural":"one"}],[{"substitution":"n"},{"plural":"other"}]])
        );
    }

    #[test]
    fn root_plural_can_become_a_named_substitution() {
        let mut source = songs();
        source["variations"]["plural"]["one"] = unit("One song by %2$@");
        assert_eq!(
            missing(source, named("lieder", 1, "lld"), "de", false),
            json!([])
        );
    }

    #[test]
    fn renamed_plural_with_a_different_position_or_type_does_not_cover_the_source() {
        let expected = json!([
            [{"substitution": "n"}, {"plural": "one"}],
            [{"substitution": "n"}, {"plural": "other"}]
        ]);
        assert_eq!(
            missing(named("n", 1, "lld"), named("lieder", 3, "lld"), "de", false),
            expected
        );
        assert_eq!(
            missing(named("n", 1, "lld"), named("lieder", 1, "d"), "de", false),
            expected
        );
        assert_eq!(
            missing(named("n", 1, "lld"), plural(), "de", false),
            expected
        );
    }

    #[test]
    fn a_root_plural_covers_only_the_count_that_selects_the_form() {
        let target = json!({"variations": {"plural": {
            "one": unit("%3$lld Listen mit einem Lied von %2$@"),
            "other": unit("%3$lld Listen mit %1$lld Liedern von %2$@")
        }}});
        assert_eq!(
            missing(named("lists", 3, "lld"), target, "de", false),
            json!([
                [{"substitution": "lists"}, {"plural": "one"}],
                [{"substitution": "lists"}, {"plural": "other"}]
            ])
        );
    }

    #[test]
    fn one_renamed_plural_cannot_cover_two_source_substitutions() {
        let mut source = named("n", 1, "lld");
        source["stringUnit"]["value"] = json!("%#@n@ %#@m@");
        source["substitutions"]["m"] = named("m", 1, "lld")["substitutions"]["m"].take();
        assert_eq!(
            missing(source, named("lieder", 1, "lld"), "de", false),
            json!([
                [{"substitution": "m"}, {"plural": "one"}],
                [{"substitution": "m"}, {"plural": "other"}]
            ])
        );
    }

    #[test]
    fn exact_substitution_match_is_not_reused_for_another_source_name() {
        let mut source = named("n", 1, "lld");
        source["stringUnit"]["value"] = json!("%#@m@ %#@n@");
        source["substitutions"]["m"] = named("m", 1, "lld")["substitutions"]["m"].take();
        assert_eq!(
            missing(source, named("m", 1, "lld"), "de", false),
            json!([
                [{"substitution": "n"}, {"plural": "one"}],
                [{"substitution": "n"}, {"plural": "other"}]
            ])
        );
    }

    #[test]
    fn flattened_plural_uses_the_target_categories() {
        assert_eq!(
            missing(plural(), unit("%d файлів"), "uk", false),
            json!([
                [{"plural": "one"}], [{"plural": "other"}],
                [{"plural": "few"}], [{"plural": "many"}]
            ])
        );
    }

    #[test]
    fn existing_plural_with_missing_forms_is_already_covered_by_assessment() {
        let partial = json!({"variations": {"plural": {"other": unit("%d Dateien")}}});
        assert_eq!(missing(plural(), partial, "de", false), json!([]));
    }

    #[test]
    fn projected_blank_slot_does_not_duplicate_missing_forms() {
        let entry: StringEntry = serde_json::from_value(json!({
            "localizations": {"en": plural()}
        }))
        .unwrap();
        let source = &entry.localizations.as_ref().unwrap()["en"];
        let blank = Localization::with_unit(Default::default());
        let projected = assessment::assess("files", &entry, "en", "de");

        assert_eq!(
            missing_paths(Some(source), Some(&blank), "de", &projected.leaves, false),
            Vec::<LeafPath>::new()
        );
    }

    #[test]
    fn absent_localizations_and_unknown_locale_have_no_extra_shape_errors() {
        let source = serde_json::from_value(plural()).unwrap();
        let target = serde_json::from_value(unit("Dateien")).unwrap();
        assert_eq!(
            missing_paths(Some(&source), None, "de", &[], false),
            Vec::<LeafPath>::new()
        );
        assert_eq!(
            missing_paths(None, Some(&target), "de", &[], false),
            Vec::<LeafPath>::new()
        );
        assert_eq!(
            missing_paths(Some(&source), Some(&target), "invalid!", &[], false),
            Vec::<LeafPath>::new()
        );
    }

    #[test]
    fn only_other_can_use_an_existing_simple_destination() {
        assert_eq!(missing(plural(), unit("%d件"), "ja", true), json!([]));
    }

    #[test]
    fn missing_device_and_nested_plural_are_scoped_independently() {
        let source = json!({"variations": {"device": {
            "iphone": plural(), "ipad": unit("Tablet"), "other": unit("Default")
        }}});
        let target = json!({"variations": {"device": {
            "iphone": unit("%d Dateien"), "other": unit("Standard")
        }}});
        assert_eq!(
            missing(source, target, "de", false),
            json!([
                [{"device": "iphone"}, {"plural": "one"}],
                [{"device": "iphone"}, {"plural": "other"}],
                [{"device": "ipad"}]
            ])
        );
    }

    #[test]
    fn single_category_locale_still_needs_named_substitutions() {
        let mut source = unit("Send %#@count@");
        source["substitutions"] = json!({"count": {
            "argNum": 1, "formatSpecifier": "d", "variations": {
                "plural": {"one": unit("%arg file"), "other": unit("%arg files")}
            }
        }});
        assert_eq!(
            missing(source, unit("%d件"), "ja", false),
            json!([[{"substitution": "count"}, {"plural": "other"}]])
        );
    }

    #[test]
    fn target_can_add_an_axis_without_losing_source_coverage() {
        let target = json!({"variations": {"device": {"iphone": plural()}}});
        let device = json!({"variations": {"device": {"iphone": unit("%d files")}}});
        assert_eq!(missing(unit("%d files"), plural(), "de", false), json!([]));
        assert_eq!(missing(plural(), target.clone(), "de", false), json!([]));
        assert_eq!(missing(device, target, "de", false), json!([]));
    }
}
