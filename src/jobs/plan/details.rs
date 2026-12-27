//! Build guidance only for items that will be handed to the translator.
use super::{GuidanceSnapshot, Item};
use crate::{
    model::{
        context::{CatalogContexts, ResolvedContext},
        glossary::{RelevantTerm, TermApplicability},
        specifier::{analyze_format, substitution_placeholder_ranges},
        xcstrings::{
            ExtractionState, Localization, XcStringsFile,
            paths::{LeafStep, find_leaf},
            references::substitution_references,
        },
    },
    service::{assessment, context, glossary},
};
use serde_json::{Map, Value, json};

pub(super) fn populate(
    item: &mut Item,
    file: &XcStringsFile,
    contexts: &CatalogContexts,
    guidance: &GuidanceSnapshot,
) {
    let entry = &file.strings[&item.key];
    if let Some(comment) = &entry.comment {
        item.details.insert("comment".into(), json!(comment));
    }
    if entry.extraction_state == Some(ExtractionState::Stale) {
        item.details.insert("stale".into(), true.into());
    }
    let specifiers = placeholders(&item.text);
    if !specifiers.is_empty() {
        item.details
            .insert("format_specifiers".into(), json!(specifiers));
    }
    if let Some(locs) = &entry.localizations {
        let source = locs.get(&file.source_language);
        let metadata = substitutions(source);
        if !metadata.is_empty() {
            item.details.insert("substitutions".into(), json!(metadata));
        }
        let mut overrides = Map::new();
        for locale in &item.targets {
            if let Some(target) = locs
                .get(locale)
                .filter(|node| !super::needs_structure(source, node, locale))
            {
                let local = substitutions(Some(target));
                if local != metadata {
                    overrides.insert(locale.into(), Value::Array(local));
                }
            }
        }
        if !overrides.is_empty() {
            item.details
                .insert("target_substitutions".into(), Value::Object(overrides));
        }
        if matches!(item.path.first(), Some(LeafStep::Substitution(_)))
            && let Some(parent) = source.and_then(|node| node.string_unit.as_ref())
        {
            item.details.insert("parent".into(), json!(parent.value));
        }
    }

    let authored =
        context::resolve_context(contexts, &item.key, &item.path).unwrap_or_else(|issues| {
            item.details
                .insert("context_diagnostics".into(), json!(issues));
            ResolvedContext::default()
        });
    if authored != ResolvedContext::default() {
        item.details
            .insert("context".into(), json!(authored.fields));
    }
    if let Some(doc) = guidance.document.as_ref().filter(|d| !d.terms.is_empty()) {
        let mut hints = Map::new();
        for locale in &item.targets {
            let selection = glossary::relevant_terms(
                doc,
                &glossary::TerminologyInput {
                    key: &item.key,
                    source_locale: &file.source_language,
                    target_locale: locale,
                    path: &item.path,
                    source_text: &item.text,
                    target_text: None,
                    context: &authored,
                },
            );
            if !selection.terms.is_empty() {
                let terms: Vec<_> = selection.terms.iter().map(rule).collect();
                hints.insert(locale.into(), Value::Array(terms));
            }
        }
        if !hints.is_empty() {
            item.details.insert("glossary".into(), Value::Object(hints));
        }
    }
    let examples = examples(item, file, contexts, &authored);
    if !examples.is_empty() {
        item.details
            .insert("examples".into(), Value::Array(examples));
    }
}

// A named substitution can otherwise look like a short printf argument.
// Keep the complete token and the same order as in the source.
fn placeholders(text: &str) -> Vec<&str> {
    let analysis = analyze_format(text);
    let mut ranges = substitution_placeholder_ranges(text);
    if let Ok(references) = substitution_references(text) {
        ranges.extend(
            references
                .into_iter()
                .map(|reference| reference.start..reference.end),
        );
    }
    ranges.extend(analysis.arguments.into_iter().map(|arg| arg.start..arg.end));
    ranges.extend(
        analysis
            .literals
            .into_iter()
            .filter(|span| span.raw == "%%")
            .map(|span| span.start..span.end),
    );
    ranges.sort_by_key(|range| (range.start, std::cmp::Reverse(range.end)));
    ranges.dedup_by_key(|range| range.start);
    ranges.into_iter().map(|range| &text[range]).collect()
}

fn substitutions(node: Option<&Localization>) -> Vec<Value> {
    node.and_then(|n| n.substitutions.as_ref())
        .into_iter()
        .flatten()
        .map(|(name, sub)| {
            json!({
                "name":name, "arg_num":sub.arg_num, "format_specifier":sub.format_specifier
            })
        })
        .collect()
}

fn rule(relevant: &RelevantTerm) -> Value {
    let term = &relevant.term;
    let mut result = json!({"id":term.id,"source":term.source});
    if !term.preferred.is_empty() {
        result["preferred"] = json!(term.preferred);
    }
    if !term.forbidden.is_empty() {
        result["forbidden"] = json!(term.forbidden);
    }
    if term.do_not_translate {
        result["do_not_translate"] = true.into();
        result["matched_source"] = json!(relevant.matched_source);
    }
    if !relevant.accepted_variants.is_empty() && relevant.accepted_variants != term.preferred {
        result["accepted_variants"] = json!(relevant.accepted_variants);
    }
    if !relevant.ignored_checks.is_empty() {
        result["ignored_checks"] = json!(relevant.ignored_checks);
    }
    if relevant.applicability == TermApplicability::Unevaluated {
        result["applicability"] = json!(relevant.applicability);
        result["explanation"] = json!(relevant.explanation);
    }
    if let Some(note) = &term.note {
        result["note"] = json!(note);
    }
    result
}

// Prefer authored relationships and already translated siblings in a requested
// language. Fall back to the same exact leaf in other languages. Never truncate
// examples through a format token or send an unbounded paragraph as context.
fn examples(
    item: &Item,
    file: &XcStringsFile,
    contexts: &CatalogContexts,
    authored: &ResolvedContext,
) -> Vec<Value> {
    const MAX_EXAMPLES: usize = 3;
    const MAX_BYTES: usize = 192;
    let explicit = authored.fields.neighbors.iter().flatten();
    let same_screen = authored.fields.screen.iter().flat_map(|screen| {
        contexts
            .iter()
            .filter_map(move |(key, a)| (a.context.screen.as_ref() == Some(screen)).then_some(key))
    });
    // Bound the heuristic search to nearby keys to avoid a whole-catalog scan per item.
    let siblings = item
        .key
        .rsplit_once('.')
        .into_iter()
        .flat_map(|(prefix, _)| {
            let index = file.strings.get_index_of(&item.key).unwrap_or_default();
            file.strings
                .keys()
                .skip(index.saturating_sub(8))
                .take(17)
                .filter(move |key| {
                    key.rsplit_once('.')
                        .is_some_and(|(other, _)| other == prefix)
                })
        });
    let mut result = Vec::new();
    for key in explicit.chain(same_screen).chain(siblings) {
        if key == &item.key || key.len() > MAX_BYTES {
            continue;
        }
        let Some(entry) = file
            .strings
            .get(key)
            .filter(|e| e.should_translate && e.extraction_state != Some(ExtractionState::Stale))
        else {
            continue;
        };
        let Some(locs) = &entry.localizations else {
            continue;
        };
        for locale in &item.targets {
            if let Some(unit) = locs.get(locale).and_then(|n| n.string_unit.as_ref())
                && assessment::ready(&unit.state)
                && !unit.value.is_empty()
                && unit.value.len() <= MAX_BYTES
            {
                let example = json!({"key":key,"locale":locale,"value":unit.value});
                if !result.contains(&example) {
                    result.push(example);
                }
                if result.len() == MAX_EXAMPLES {
                    return result;
                }
            }
        }
    }
    if let Some(locs) = &file.strings[&item.key].localizations {
        for (locale, node) in locs {
            if locale != &file.source_language
                && let Some(unit) = find_leaf(node, &item.path)
                && assessment::ready(&unit.state)
                && !unit.value.is_empty()
                && unit.value.len() <= MAX_BYTES
            {
                result.push(json!({"locale":locale,"value":unit.value}));
                if result.len() == MAX_EXAMPLES {
                    break;
                }
            }
        }
    }
    result
}
