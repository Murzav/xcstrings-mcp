//! Find the source texts that a translation is compared with.

use super::formats::{LeafCheck, current_parents, other_form, parent_forms, plural_forms};
use crate::model::specifier::{FormatComparison, extract_specifiers};
use crate::model::xcstrings::{Localization, Substitution, paths::LeafStep};
use crate::service::assessment;

/// A translation without a single source counterpart is acceptable when it takes
/// the same arguments as at least one of the source texts it stands in for.
/// `current` is the translation as it is, and `after` as it will be.
pub(crate) fn compare_with_source<'a>(
    source: Option<&'a Localization>,
    current: Option<&'a Localization>,
    after: Option<&'a Localization>,
    key: &'a str,
    path: &'a [LeafStep],
    value: &'a str,
) -> FormatComparison {
    let other = other_form(path).map(|path| source_texts(source, current, after, key, &path)[0]);
    let forms: Vec<_> = plural_forms(path)
        .iter()
        .map(|path| source_texts(source, current, after, key, path)[0])
        .collect();
    // A symbolic key without a source text says nothing about its arguments.
    let roots: Vec<_> = parent_forms(path)
        .iter()
        .filter(|_| source.is_some() || !extract_specifiers(key).is_empty())
        .map(|path| source_texts(source, None, None, key, path)[0])
        .collect();
    let target_roots = current_parents(after, path);
    let own = source
        .filter(|node| assessment::source_candidates(node, path).is_empty())
        .and_then(|_| assessment::source_unit(current?, path));
    let mut rejected = None;
    for text in source_texts(source, current, after, key, path) {
        let comparison = LeafCheck {
            path,
            source: text,
            source_other: other,
            source_forms: forms.clone(),
            source_roots: roots.clone(),
            target_roots: target_roots.clone(),
            current: own.map(|unit| unit.value.as_str()),
            target: value,
            source_metadata: |name: &str| {
                substitution(source, name).or_else(|| substitution(after, name))
            },
            target_metadata: |name: &str| {
                substitution(after, name).or_else(|| substitution(source, name))
            },
        }
        .compare();
        if comparison.errors.is_empty() {
            return comparison;
        }
        rejected.get_or_insert(comparison);
    }
    rejected.unwrap_or_default()
}

/// Every text a leaf may be compared with, never empty.
fn source_texts<'a>(
    source: Option<&'a Localization>,
    current: Option<&'a Localization>,
    after: Option<&'a Localization>,
    key: &'a str,
    path: &[LeafStep],
) -> Vec<&'a str> {
    let mut texts: Vec<_> = source
        .map(|node| assessment::source_candidates(node, path))
        .unwrap_or_default()
        .into_iter()
        .map(|unit| unit.value.as_str())
        .collect();
    if texts.is_empty() {
        let fragment = path
            .iter()
            .any(|step| matches!(step, LeafStep::Substitution(_)));
        // A key that takes arguments is itself the source text; a symbolic key has
        // only the current target. What a form that only the translation has may
        // show follows from the parent texts, not from what it said before.
        let target = match (fragment, source) {
            (true, Some(_)) => after,
            (true, None) => current,
            (false, _) => current.filter(|_| extract_specifiers(key).is_empty()),
        };
        let unit = target.and_then(|node| assessment::source_unit(node, path));
        texts.push(unit.map_or(key, |unit| unit.value.as_str()));
    }
    texts
}

fn substitution<'a>(root: Option<&'a Localization>, name: &str) -> Option<&'a Substitution> {
    root?.substitutions.as_ref()?.get(name)
}
