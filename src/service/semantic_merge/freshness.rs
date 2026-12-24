//! Keep a merge from certifying a translation against text it was not made for.
use std::collections::{BTreeSet, HashMap};

use serde_json::Value;

use crate::model::translation::TranslationDestination;
use crate::model::xcstrings::paths::{CatalogLeaf, LeafPath, LeafStep, collect_leaves};
use crate::model::xcstrings::{DeviceCategory, Localization, TranslationState, Variations};
use crate::service::assessment::ready;

/// The argument a substitution fragment formats; part of what it says.
type Argument = Option<(Option<u32>, Option<String>)>;
type SourceTexts = BTreeSet<(String, Argument)>;

#[derive(PartialEq)]
struct Content {
    state: TranslationState,
    value: String,
    argument: Argument,
}

/// One input's view of a key: its source text and its translation per path.
struct Side {
    source: Option<Localization>,
    targets: HashMap<LeafPath, Content>,
}

/// Set ready translations to `needs_review` when no input made them for the
/// merged source text. A side made a translation for its own source only if it
/// changed the text or the state; otherwise the translation still belongs to
/// the base source, even when that side replaced the source.
pub(super) fn invalidate_outdated(
    base: &Value,
    current: &Value,
    incoming: &Value,
    merged: &mut Value,
) -> Vec<TranslationDestination> {
    let mut invalidated = Vec::new();
    let Some(language) = super::source_language(merged).map(str::to_owned) else {
        return invalidated;
    };
    let Some(strings) = merged.get_mut("strings").and_then(Value::as_object_mut) else {
        return invalidated;
    };
    for (key, entry) in strings {
        if entry.get("shouldTranslate").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let inputs = [base, current, incoming]
            .map(|catalog| catalog.get("strings").and_then(|strings| strings.get(key)));
        let merged_source = localization(entry, &language);
        if inputs
            .iter()
            .flatten()
            .all(|input| localization(input, &language) == merged_source)
        {
            continue;
        }
        // The entry is changed below, so its source is kept as a copy.
        let merged_source = merged_source.cloned();
        let source = merged_source.as_ref().and_then(typed);
        let Some(locales) = entry
            .get_mut("localizations")
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        for (locale, node) in locales
            .iter_mut()
            .filter(|(locale, _)| **locale != language)
        {
            let Some(target) = typed(node) else {
                continue;
            };
            if string_set_outdated(node, &inputs, merged_source.as_ref(), &language, locale)
                && let Some(state) = node.pointer_mut("/stringSet/state")
            {
                *state = Value::String("needs_review".into());
                invalidated.push(TranslationDestination {
                    key: key.clone(),
                    locale: locale.clone(),
                    path: Vec::new(),
                });
            }
            let sides = inputs.map(|input| input.map(|entry| side(entry, &language, locale)));
            for leaf in collect_leaves(&target).leaves {
                if ready(&leaf.unit.state)
                    && !made_for(source.as_ref(), key, &target, &leaf, &sides)
                    && let Some(state) = state_mut(node, &leaf.path)
                {
                    *state = Value::String("needs_review".into());
                    invalidated.push(TranslationDestination {
                        key: key.clone(),
                        locale: locale.clone(),
                        path: leaf.path,
                    });
                }
            }
        }
    }
    invalidated
}

/// A String Set is unknown data to the model, so it has no leaves. The rule for it
/// is the one of `made_for`, applied to the set as a whole.
fn string_set_outdated(
    merged: &Value,
    inputs: &[Option<&Value>; 3],
    source: Option<&Value>,
    language: &str,
    locale: &str,
) -> bool {
    let Some(set) = merged.get("stringSet") else {
        return false;
    };
    let state = set
        .get("state")
        .and_then(|state| serde_json::from_value(state.clone()).ok());
    if !state.is_some_and(|state| ready(&state)) {
        return false;
    }
    // Only the phrases of a source matter, not its state.
    let phrases = |source: Option<&Value>| {
        let source = source?;
        Some(
            source
                .pointer("/stringSet/values")
                .unwrap_or(source)
                .clone(),
        )
    };
    let expected = phrases(source);
    let holds = |entry: &&Value| {
        localization(entry, locale).and_then(|node| node.get("stringSet")) == Some(set)
    };
    let same_source = |entry: &Value| phrases(localization(entry, language)) == expected;
    let [base, current, incoming] = *inputs;
    !match base.filter(holds) {
        Some(base) => same_source(base),
        None => [current, incoming]
            .into_iter()
            .flatten()
            .filter(holds)
            .any(same_source),
    }
}

fn localization<'a>(entry: &'a Value, locale: &str) -> Option<&'a Value> {
    entry.get("localizations")?.get(locale)
}

/// Inputs other than the result are not schema-checked; an unreadable node
/// simply cannot vouch for a translation.
fn typed(node: &Value) -> Option<Localization> {
    serde_json::from_value(node.clone()).ok()
}

fn side(entry: &Value, language: &str, locale: &str) -> Side {
    let target = localization(entry, locale).and_then(typed);
    Side {
        source: localization(entry, language).and_then(typed),
        targets: target
            .iter()
            .flat_map(|target| collect_leaves(target).leaves)
            .map(|leaf| (leaf.path.clone(), content(&leaf)))
            .collect(),
    }
}

fn content(leaf: &CatalogLeaf<'_>) -> Content {
    Content {
        state: leaf.unit.state.clone(),
        value: leaf.unit.value.clone(),
        argument: argument(leaf),
    }
}

fn argument(leaf: &CatalogLeaf<'_>) -> Argument {
    leaf.substitutions.last().map(|context| {
        let substitution = context.substitution;
        (substitution.arg_num, substitution.format_specifier.clone())
    })
}

fn made_for(
    source: Option<&Localization>,
    key: &str,
    target: &Localization,
    leaf: &CatalogLeaf<'_>,
    [base, current, incoming]: &[Option<Side>; 3],
) -> bool {
    let merged = content(leaf);
    let holds = |side: &&Side| side.targets.get(&leaf.path) == Some(&merged);
    let texts = |source: Option<&Localization>| source_texts(source, key, target, &leaf.path);
    let expected = texts(source);
    let same_source = |side: &Side| texts(side.source.as_ref()) == expected;
    match base.as_ref().filter(holds) {
        Some(base) => same_source(base),
        None => [current, incoming]
            .into_iter()
            .flatten()
            .filter(holds)
            .any(same_source),
    }
}

/// Every source text the target leaf is shown for: its matching branch (or
/// `other`), plus the source branches and fragments the target does not have.
fn source_texts(
    source: Option<&Localization>,
    key: &str,
    target: &Localization,
    path: &[LeafStep],
) -> SourceTexts {
    let mut texts = SourceTexts::new();
    if let Some(source) = source {
        match path.split_first() {
            Some((LeafStep::Substitution(name), rest)) => {
                let find = |root: &Localization| root.substitutions.as_ref()?.get(name).cloned();
                if let Some(fragment) = find(source) {
                    let argument = Some((fragment.arg_num, fragment.format_specifier.clone()));
                    let node = |variations| Localization {
                        variations,
                        ..Default::default()
                    };
                    let target = find(target).and_then(|fragment| fragment.variations);
                    let mut fragments = SourceTexts::new();
                    let fragment = node(fragment.variations);
                    collect_texts(
                        &fragment,
                        Some(&node(target)),
                        rest,
                        target_free,
                        &mut fragments,
                    );
                    texts.extend(
                        fragments
                            .into_iter()
                            .map(|(text, _)| (text, argument.clone())),
                    );
                } else {
                    collect_texts(source, None, &[], |_| false, &mut texts);
                }
            }
            _ => {
                let translated = |name: &str| {
                    target
                        .substitutions
                        .as_ref()
                        .is_some_and(|fragments| fragments.contains_key(name))
                };
                collect_texts(source, Some(target), path, translated, &mut texts);
            }
        }
    }
    if texts.is_empty() {
        texts.insert((key.to_owned(), None));
    }
    texts
}

fn target_free(_: &str) -> bool {
    false
}

fn collect_texts(
    source: &Localization,
    target: Option<&Localization>,
    path: &[LeafStep],
    translated: impl Fn(&str) -> bool + Copy,
    texts: &mut SourceTexts,
) {
    let Some((step, rest)) = path.split_first() else {
        for leaf in collect_leaves(source).leaves {
            // A fragment with its own translation is not covered by the sentence.
            if !leaf
                .substitutions
                .iter()
                .any(|context| translated(context.name))
            {
                texts.insert((leaf.unit.value.clone(), argument(&leaf)));
            }
        }
        return;
    };
    let target_branches = branches(target, step);
    let child = find(&target_branches, step);
    let source_branches = branches(Some(source), step);
    if source_branches.is_empty() {
        // The source does not vary here, so its text applies to every branch.
        return collect_texts(source, child, rest, translated, texts);
    }
    let fallback = other(step);
    let matching = find(&source_branches, step).or_else(|| find(&source_branches, &fallback));
    let stands_in = *step == fallback;
    for (branch, node) in &source_branches {
        let selected = match matching {
            Some(matching) => std::ptr::eq(matching, *node),
            None => true,
        };
        if selected || (stands_in && find(&target_branches, branch).is_none()) {
            collect_texts(node, child, rest, translated, texts);
        }
    }
}

fn other(step: &LeafStep) -> LeafStep {
    match step {
        LeafStep::Device(_) => LeafStep::Device(DeviceCategory::Other),
        _ => LeafStep::Plural("other".into()),
    }
}

/// Branches of `node` on the same variation axis as `step`.
fn branches<'a>(
    node: Option<&'a Localization>,
    step: &LeafStep,
) -> Vec<(LeafStep, &'a Localization)> {
    let Some(Variations { plural, device, .. }) = node.and_then(|node| node.variations.as_ref())
    else {
        return Vec::new();
    };
    match step {
        LeafStep::Device(_) => device
            .iter()
            .flatten()
            .map(|(category, node)| (LeafStep::Device(category.clone()), node))
            .collect(),
        LeafStep::Plural(_) => plural
            .iter()
            .flatten()
            .map(|(category, node)| (LeafStep::Plural(category.clone()), node))
            .collect(),
        LeafStep::Substitution(_) => Vec::new(),
    }
}

fn find<'a>(
    branches: &[(LeafStep, &'a Localization)],
    step: &LeafStep,
) -> Option<&'a Localization> {
    branches
        .iter()
        .find_map(|(branch, node)| (branch == step).then_some(*node))
}

fn state_mut<'a>(node: &'a mut Value, path: &[LeafStep]) -> Option<&'a mut Value> {
    let mut node = node;
    for step in path {
        node = match step {
            LeafStep::Substitution(name) => node.get_mut("substitutions")?.get_mut(name)?,
            LeafStep::Plural(category) => node
                .get_mut("variations")?
                .get_mut("plural")?
                .get_mut(category)?,
            LeafStep::Device(category) => {
                let wire = serde_json::to_value(category).ok()?;
                node.get_mut("variations")?
                    .get_mut("device")?
                    .get_mut(wire.as_str()?)?
            }
        };
    }
    node.get_mut("stringUnit")?.get_mut("state")
}
