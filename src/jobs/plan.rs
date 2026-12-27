//! Plan only missing translation destinations. A page ends between keys so a
//! substitution parent and all of its fragments can be submitted together.
mod details;
#[cfg(test)]
mod tests;

use super::{Item, Plan, Progress};
use crate::{
    XcStringsError,
    guidance_operation::GuidanceSnapshot,
    model::{
        plural::plural_categories,
        translation::{TranslationDestination, TranslationLeaf},
        xcstrings::{
            ExtractionState, Localization, StringEntry, TranslationState, XcStringsFile,
            paths::{LeafStep, collect_leaves, validate_supported_path},
        },
    },
    service::assessment::{self, TranslationAssessment},
    workflow_operation::CatalogSnapshot,
};
use serde_json::json;
use std::collections::{HashMap, HashSet};

pub(super) fn plan(
    snapshot: &CatalogSnapshot,
    guidance: &GuidanceSnapshot,
    locales: &[String],
    reserved: &HashSet<TranslationDestination>,
    limit: usize,
) -> Result<Plan, XcStringsError> {
    validate_locales(&snapshot.catalog, locales, reserved)?;
    // Without a baseline there is no freshness overlay. Avoid building a
    // workflow snapshot and version for every key on this frequent read path.
    let view = snapshot
        .workflow
        .source_baseline
        .as_ref()
        .map(|_| snapshot.view())
        .transpose()?;
    let file = view
        .as_ref()
        .map_or(&snapshot.catalog, |view| &view.effective_catalog);
    let mut result = Plan {
        items: Vec::new(),
        progress: Progress::default(),
        diagnostics: Vec::new(),
    };
    let mut selected = 0;
    for (key, entry) in &file.strings {
        let source = localization(entry, &file.source_language);
        if !eligible(key, entry, source) {
            continue;
        }
        if entry.extraction_state == Some(ExtractionState::Stale) {
            result.progress.stale_keys += 1;
        }
        let invalid = source.and_then(source_issue);
        let start = result.items.len();
        for locale in locales {
            let target = localization(entry, locale);
            let report = assess_target(key, entry, &file.source_language, source, locale, target)?;
            if let Some((path, detail)) = blocker(&report, invalid.as_ref(), source, target, locale)
            {
                block(
                    &mut result,
                    key,
                    locale,
                    path,
                    detail,
                    report.leaves.len().max(1),
                );
                continue;
            }
            for leaf in report.leaves {
                if !assignable(&mut result, key, locale, &leaf, reserved) {
                    continue;
                }
                if selected == limit {
                    continue;
                }
                if let Some(item) = result.items[start..]
                    .iter_mut()
                    .find(|i| i.path == leaf.path)
                {
                    item.targets.push(locale.into());
                } else {
                    result.items.push(Item {
                        id: result.items.len() + 1,
                        key: key.into(),
                        text: leaf.source_text,
                        path: leaf.path,
                        targets: vec![locale.into()],
                        details: Default::default(),
                    });
                }
            }
        }
        if start < result.items.len() {
            selected += 1;
            for item in &mut result.items[start..] {
                details::populate(item, file, &snapshot.workflow.contexts, guidance);
            }
        }
    }
    let progress = &mut result.progress;
    progress.total = progress.completed + progress.remaining + progress.blocked;
    Ok(result)
}

pub(super) fn validate_locales(
    file: &XcStringsFile,
    locales: &[String],
    reserved: &HashSet<TranslationDestination>,
) -> Result<(), XcStringsError> {
    if locales.is_empty() {
        return Err(XcStringsError::InvalidFormat(
            "provide at least one target locale".into(),
        ));
    }
    let canonical = |locale: &str| locale.replace('_', "-").to_ascii_lowercase();
    let mut requested = HashMap::with_capacity(locales.len());
    let source = canonical(&file.source_language);
    for locale in locales {
        plural_categories(locale)?;
        let name = canonical(locale);
        if name == source {
            return Err(XcStringsError::InvalidFormat(format!(
                "cannot target source locale '{locale}'"
            )));
        }
        if requested.insert(name, locale).is_some() {
            return Err(XcStringsError::InvalidFormat(format!(
                "duplicate target locale '{locale}'"
            )));
        }
    }
    let spellings: HashSet<_> = file
        .strings
        .values()
        .filter_map(|entry| entry.localizations.as_ref())
        .flat_map(|locs| locs.keys())
        .chain(reserved.iter().map(|destination| &destination.locale))
        .collect();
    for stored in spellings {
        if let Some(&locale) = requested.get(&canonical(stored))
            && locale != stored
        {
            return Err(XcStringsError::InvalidFormat(format!(
                "locale '{locale}' conflicts with existing spelling '{stored}'"
            )));
        }
    }
    Ok(())
}

fn string_set_issue(node: Option<&Localization>) -> Option<&'static str> {
    node.filter(|n| n.extra.contains_key("stringSet"))
        .map(|_| "String Sets are unsupported; translate this key in Xcode")
}

fn target_issue(
    source: Option<&Localization>,
    target: Option<&Localization>,
    locale: &str,
) -> Option<&'static str> {
    let node = target?;
    if let Some(issue) = string_set_issue(target) {
        return Some(issue);
    }
    if needs_structure(source, node, locale)
        && (!node.extra.is_empty() || !node.string_unit.as_ref()?.extra.is_empty())
    {
        return Some("empty stringUnit has metadata; configure its target shape in Xcode");
    }
    None
}

pub(super) fn source_issue(node: &Localization) -> Option<(Vec<LeafStep>, String)> {
    if let Some(issue) = string_set_issue(Some(node)) {
        return Some((vec![], issue.into()));
    }
    let traversal = collect_leaves(node);
    traversal
        .diagnostics
        .into_iter()
        .next()
        .map(|d| (d.path, d.detail))
        .or_else(|| {
            traversal.leaves.iter().find_map(|l| {
                validate_supported_path(&l.path)
                    .err()
                    .map(|message| (l.path.clone(), message))
            })
        })
        .or_else(|| {
            assessment::validate_substitution_references(node)
                .err()
                .map(|message| (vec![], message))
        })
}

fn needs_structure(source: Option<&Localization>, target: &Localization, locale: &str) -> bool {
    if target.variations.is_some()
        || target.substitutions.is_some()
        || !target
            .string_unit
            .as_ref()
            .is_some_and(|unit| unit.state == TranslationState::New && unit.value.is_empty())
    {
        return false;
    }
    let Some(source) = source else {
        return false;
    };
    if source.substitutions.is_some() {
        return true;
    }
    source.variations.is_some() && !simple_other(source, locale)
}

// An existing simple slot can express a plain plural with only "other".
pub(super) fn simple_other(source: &Localization, locale: &str) -> bool {
    let Some(axis) = &source.variations else {
        return false;
    };
    source.substitutions.is_none()
        && axis.device.is_none()
        && axis.plural.as_ref().is_some_and(|forms| {
            forms.contains_key("other")
                && forms.values().all(|node| {
                    node.string_unit.is_some()
                        && node.variations.is_none()
                        && node.substitutions.is_none()
                })
        })
        && plural_categories(locale).is_ok_and(|forms| {
            matches!(
                forms.as_slice(),
                [crate::model::plural::PluralCategory::Other]
            )
        })
}

// add_locale must copy a parent containing references to keep the catalog valid.
// Compare the entire scaffold. Nested references may also have copied text.
fn seeded_parent(
    source: Option<&Localization>,
    target: &Localization,
    locale: &str,
) -> Result<bool, XcStringsError> {
    if target.substitutions.is_none() {
        return Ok(false);
    }
    let Ok(seed) = assessment::initialize_locale(source, locale) else {
        return Ok(false);
    };
    Ok(serde_json::to_value(seed)? == serde_json::to_value(target)?)
}

pub(super) fn assess_target(
    key: &str,
    entry: &StringEntry,
    source: &str,
    source_node: Option<&Localization>,
    locale: &str,
    target: Option<&Localization>,
) -> Result<TranslationAssessment, XcStringsError> {
    let Some(target) = target else {
        return Ok(assessment::assess(key, entry, source, locale));
    };
    // A native variation write drops a blank, metadata-free root beside variations.
    let drop_root = target.variations.is_some()
        && target.substitutions.is_none()
        && target.string_unit.as_ref().is_some_and(|unit| {
            unit.state == TranslationState::New && unit.value.is_empty() && unit.extra.is_empty()
        });
    if !drop_root
        && !needs_structure(source_node, target, locale)
        && !seeded_parent(source_node, target, locale)?
    {
        return Ok(assessment::assess(key, entry, source, locale));
    }
    // Project only for planning. Guards and submission use the original catalog.
    let mut projected = StringEntry::default();
    let locs = projected.localizations.get_or_insert_default();
    if let Some(node) = source_node {
        locs.insert(source.into(), node.clone());
    }
    if drop_root {
        let mut variations = target.clone();
        variations.string_unit = None;
        locs.insert(locale.into(), variations);
    }
    Ok(assessment::assess(key, &projected, source, locale))
}

pub(super) fn localization<'a>(entry: &'a StringEntry, locale: &str) -> Option<&'a Localization> {
    entry.localizations.as_ref()?.get(locale)
}

pub(super) fn eligible(key: &str, entry: &StringEntry, source: Option<&Localization>) -> bool {
    entry.should_translate
        && (!key.trim().is_empty()
            || source.is_some_and(|node| {
                collect_leaves(node)
                    .leaves
                    .iter()
                    .any(|l| !l.unit.value.trim().is_empty())
            }))
}

pub(super) fn blocker<'a>(
    report: &'a TranslationAssessment,
    invalid: Option<&'a (Vec<LeafStep>, String)>,
    source: Option<&Localization>,
    target: Option<&Localization>,
    locale: &str,
) -> Option<(&'a [LeafStep], &'a str)> {
    if let Some((path, detail)) = invalid {
        return Some((path, detail));
    }
    if let Some(reason) = target_issue(source, target, locale) {
        return Some((&[], reason));
    }
    report
        .diagnostics
        .first()
        .map(|d| (d.path.as_slice(), d.detail.as_str()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Missing,
    Reserved,
    Draft,
    Ready,
    Blocked,
}

pub(super) const STATE_BLOCKER: &str =
    "review stale or unknown translation state in Xcode before assigning";

pub(super) fn state(
    key: &str,
    locale: &str,
    leaf: &TranslationLeaf,
    reserved: &HashSet<TranslationDestination>,
) -> State {
    match leaf.state.as_ref() {
        None | Some(TranslationState::New) if leaf.value.as_deref().is_none_or(str::is_empty) => {
            if !reserved.is_empty()
                && reserved.contains(&TranslationDestination {
                    key: key.into(),
                    locale: locale.into(),
                    path: leaf.path.clone(),
                })
            {
                State::Reserved
            } else {
                State::Missing
            }
        }
        Some(TranslationState::NeedsReview | TranslationState::New) => State::Draft,
        _ if leaf.complete => State::Ready,
        _ => State::Blocked,
    }
}

impl State {
    pub(super) fn count(self, progress: &mut Progress) {
        match self {
            Self::Missing | Self::Reserved => {
                progress.remaining += 1;
                progress.reserved += usize::from(self == Self::Reserved);
            }
            Self::Ready | Self::Draft => {
                progress.completed += 1;
                progress.pending_review += usize::from(self == Self::Draft);
            }
            Self::Blocked => progress.blocked += 1,
        }
    }
}

fn assignable(
    result: &mut Plan,
    key: &str,
    locale: &str,
    leaf: &TranslationLeaf,
    reserved: &HashSet<TranslationDestination>,
) -> bool {
    let state = state(key, locale, leaf, reserved);
    if state == State::Blocked {
        block(result, key, locale, &leaf.path, STATE_BLOCKER, 1);
    } else {
        state.count(&mut result.progress);
    }
    state == State::Missing
}

fn block(
    result: &mut Plan,
    key: &str,
    locale: &str,
    path: &[LeafStep],
    detail: &str,
    count: usize,
) {
    result.progress.blocked += count;
    if result.diagnostics.len() < 20 {
        result.diagnostics.push(json!({
            "code":"blocked", "key":key, "locale":locale,
            "path":path,"detail":detail,"count":count
        }));
    }
}
