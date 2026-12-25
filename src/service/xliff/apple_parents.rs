//! Complete the parts of a new translation that an XLIFF file may leave out.
//!
//! A parent string and the substitutions it names compile only together, but a
//! file can contain one without the other. What is missing comes from the source
//! language as `new`, like Xcode's import does it, and never as empty text: an
//! empty form is shown to people as blank text.
use super::apple_import::Work;
use crate::model::xcstrings::{
    Localization, Substitution, TranslationState, Variations, XcStringsFile,
    paths::{LeafStep, collect_leaves, find_leaf_mut},
    references::substitution_references,
};
use std::collections::BTreeSet;

pub(super) fn connect_substitutions(file: &mut XcStringsFile, works: &[Work<'_>]) {
    let touched: BTreeSet<_> = works
        .iter()
        .map(|work| (&work.destination.key, &work.destination.locale))
        .collect();
    for (key, locale) in touched {
        let Some(locales) = file
            .strings
            .get_mut(key)
            .and_then(|entry| entry.localizations.as_mut())
        else {
            continue;
        };
        // The source stays in the catalog, so what the target needs is copied.
        let source = locales.get(&file.source_language).cloned();
        if let (Some(source), Some(target)) = (source, locales.get_mut(locale)) {
            add_parents(target, &source);
            add_substitutions(target, &source);
        }
    }
}

/// Draft the parent strings of a target that has only substitution forms.
fn add_parents(target: &mut Localization, source: &Localization) {
    let used = referenced(target);
    let connected = target
        .substitutions
        .as_ref()
        .is_none_or(|subs| subs.keys().all(|name| used.contains(name)));
    if connected || target.string_unit.is_some() {
        return;
    }
    if target.variations.is_none()
        && let Some(unit) = &source.string_unit
    {
        let mut unit = unit.clone();
        unit.state = TranslationState::New;
        target.string_unit = Some(unit);
        return;
    }
    let Some(devices) = source.variations.as_ref().and_then(|v| v.device.as_ref()) else {
        return;
    };
    let variations = target.variations.get_or_insert_with(Variations::default);
    if variations.plural.is_some() {
        return;
    }
    let present = variations.device.get_or_insert_with(Default::default);
    for (device, node) in devices {
        let references = node
            .string_unit
            .as_ref()
            .is_some_and(|unit| !names(&unit.value).is_empty());
        if references && !present.contains_key(device) {
            present.insert(device.clone(), draft(node));
        }
    }
}

/// Add every substitution the target names but does not define. The `other`
/// form is enough to compile; coverage reports the remaining ones as missing.
fn add_substitutions(target: &mut Localization, source: &Localization) {
    let Some(definitions) = &source.substitutions else {
        return;
    };
    let mut pending = referenced(target);
    while let Some(name) = pending.pop() {
        if target
            .substitutions
            .as_ref()
            .is_some_and(|subs| subs.contains_key(&name))
        {
            continue;
        }
        let Some(definition) = definitions.get(&name) else {
            continue;
        };
        let definition = draft_other(definition);
        let forms = Localization {
            variations: definition.variations.clone(),
            ..Localization::default()
        };
        pending.extend(referenced(&forms));
        target
            .substitutions
            .get_or_insert_with(Default::default)
            .insert(name, definition);
    }
}

fn draft_other(definition: &Substitution) -> Substitution {
    let mut result = definition.clone();
    if let Some(plural) = result
        .variations
        .as_mut()
        .and_then(|variations| variations.plural.as_mut())
    {
        if plural.contains_key("other") {
            plural.retain(|category, _| category == "other");
        }
        for node in plural.values_mut() {
            *node = draft(node);
        }
    }
    result
}

/// The source text, marked as not translated yet.
fn draft(node: &Localization) -> Localization {
    let mut result = node.clone();
    let paths: Vec<Vec<LeafStep>> = collect_leaves(node)
        .leaves
        .into_iter()
        .map(|leaf| leaf.path)
        .collect();
    for path in &paths {
        if let Some(unit) = find_leaf_mut(&mut result, path) {
            unit.state = TranslationState::New;
        }
    }
    result
}

fn referenced(root: &Localization) -> Vec<String> {
    collect_leaves(root)
        .leaves
        .iter()
        .flat_map(|leaf| names(&leaf.unit.value))
        .collect()
}

fn names(text: &str) -> Vec<String> {
    substitution_references(text)
        .unwrap_or_default()
        .into_iter()
        .map(|reference| reference.name)
        .collect()
}
