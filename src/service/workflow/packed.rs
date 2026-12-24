//! Sidecar schema version 2: pending reviews grouped by key and source.
//!
//! Version 1 repeats the old and new source snapshot in every translation, so
//! the file grows with keys × languages × source size. Version 2 stores them once
//! per group, and leaves out a new source that equals the key's baseline.
//!
//! Only documents with pending reviews need it. Others stay in version 1, which
//! servers before 4.0 can read. Those servers refuse version 2 by its number.
use std::{borrow::Cow, collections::BTreeMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    error::XcStringsError,
    model::{
        context::CatalogContexts,
        translation::TranslationDestination,
        workflow::{PendingReview, SourceBaseline, SourceSnapshot, WorkflowDocument},
        xcstrings::paths::LeafPath,
    },
};

pub(super) const VERSION: u64 = 2;

#[derive(Serialize, Deserialize)]
struct PackedDocument<'a> {
    version: u64,
    #[serde(default)]
    source_baseline: Cow<'a, Option<SourceBaseline>>,
    #[serde(default)]
    contexts: Cow<'a, CatalogContexts>,
    #[serde(default)]
    pending_review_groups: BTreeMap<Cow<'a, str>, Vec<PackedGroup<'a>>>,
    #[serde(flatten)]
    extra: Cow<'a, BTreeMap<String, Value>>,
}

/// Unknown members are refused, because the model has no place to keep them.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackedGroup<'a> {
    old_source: Option<Cow<'a, SourceSnapshot>>,
    /// Absent when it equals the baseline of the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new_source: Option<Cow<'a, SourceSnapshot>>,
    targets: Vec<PackedTarget<'a>>,
}

#[derive(Serialize, Deserialize)]
struct PackedTarget<'a> {
    locale: Cow<'a, str>,
    /// Absent for the root text, which is by far the most common target.
    #[serde(default, skip_serializing_if = "path_is_root")]
    path: Cow<'a, LeafPath>,
    target_content_version: Cow<'a, str>,
    #[serde(flatten)]
    extra: Cow<'a, BTreeMap<String, Value>>,
}

fn path_is_root(path: &LeafPath) -> bool {
    path.is_empty()
}

pub(super) fn pack(document: &WorkflowDocument) -> serde_json::Result<String> {
    let mut groups: BTreeMap<Cow<'_, str>, Vec<PackedGroup<'_>>> = BTreeMap::new();
    for record in &document.pending_review {
        let key = record.destination.key.as_str();
        let old_source = record.old_source.as_ref();
        let new_source =
            Some(&record.new_source).filter(|source| baseline(document, key) != Some(source));
        let of_key = groups.entry(Cow::Borrowed(key)).or_default();
        let index = of_key
            .iter()
            .position(|group| {
                group.old_source.as_deref() == old_source
                    && group.new_source.as_deref() == new_source
            })
            .unwrap_or_else(|| {
                of_key.push(PackedGroup {
                    old_source: old_source.map(Cow::Borrowed),
                    new_source: new_source.map(Cow::Borrowed),
                    targets: Vec::new(),
                });
                of_key.len() - 1
            });
        of_key[index].targets.push(PackedTarget {
            locale: Cow::Borrowed(&record.destination.locale),
            path: Cow::Borrowed(&record.destination.path),
            target_content_version: Cow::Borrowed(&record.target_content_version),
            extra: Cow::Borrowed(&record.extra),
        });
    }
    serde_json::to_string_pretty(&PackedDocument {
        version: VERSION,
        source_baseline: Cow::Borrowed(&document.source_baseline),
        contexts: Cow::Borrowed(&document.contexts),
        pending_review_groups: groups,
        extra: Cow::Borrowed(&document.extra),
    })
}

pub(super) fn unpack(json: Value) -> Result<WorkflowDocument, XcStringsError> {
    let packed: PackedDocument<'static> = serde_json::from_value(json)?;
    let mut document = WorkflowDocument {
        source_baseline: packed.source_baseline.into_owned(),
        contexts: packed.contexts.into_owned(),
        extra: packed.extra.into_owned(),
        ..WorkflowDocument::default()
    };
    let mut pending = Vec::new();
    for (key, groups) in packed.pending_review_groups {
        for group in groups {
            let new_source = group
                .new_source
                .as_deref()
                .or_else(|| baseline(&document, &key))
                .ok_or_else(|| {
                    super::invalid(
                        "invalid_pending_review",
                        format!("key {key:?} has neither a new source nor a baseline"),
                    )
                })?;
            for target in group.targets {
                pending.push(PendingReview {
                    destination: TranslationDestination {
                        key: key.clone().into_owned(),
                        locale: target.locale.into_owned(),
                        path: target.path.into_owned(),
                    },
                    old_source: group.old_source.as_deref().cloned(),
                    new_source: new_source.clone(),
                    target_content_version: target.target_content_version.into_owned(),
                    extra: target.extra.into_owned(),
                });
            }
        }
    }
    pending.sort_by_cached_key(|record| super::read::order(&record.destination));
    document.pending_review = pending;
    Ok(document)
}

fn baseline<'a>(document: &'a WorkflowDocument, key: &str) -> Option<&'a SourceSnapshot> {
    document.source_baseline.as_ref()?.sources.get(key)
}
