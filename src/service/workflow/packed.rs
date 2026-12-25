//! Sidecar schema version 2: pending reviews grouped by key and source.
//!
//! Version 1 repeats the old and new source snapshot in every translation, so
//! the file grows with keys × languages × source size. Version 2 stores them once
//! per group, and leaves out a new source that equals the key's baseline.
//!
//! Only documents with pending reviews need it. Others stay in version 1, which
//! servers before 4.0 can read. Those servers refuse version 2 by its number.
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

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
    old_source: Option<SourceSnapshot>,
    /// Absent when it equals the baseline of the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new_source: Option<SourceSnapshot>,
    targets: Vec<PackedTarget<'a>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackedTarget<'a> {
    locale: Cow<'a, str>,
    /// Absent for the root text, which is by far the most common target.
    #[serde(default, skip_serializing_if = "path_is_root")]
    path: Cow<'a, LeafPath>,
    target_content_version: Cow<'a, str>,
    /// Unknown data of the record. Nested, because a version 1 record may use
    /// names such as `locale` that have a meaning here.
    #[serde(default, skip_serializing_if = "no_extra")]
    extra: Cow<'a, BTreeMap<String, Value>>,
}

fn path_is_root(path: &LeafPath) -> bool {
    path.is_empty()
}

fn no_extra(extra: &BTreeMap<String, Value>) -> bool {
    extra.is_empty()
}

/// Numbers equal snapshots alike. Contents are hashed once per allocation.
#[derive(Default)]
struct SourceIds<'a> {
    by_address: HashMap<*const Value, usize>,
    by_content: HashMap<&'a Value, usize>,
}

impl<'a> SourceIds<'a> {
    fn id(&mut self, source: &'a SourceSnapshot) -> usize {
        let next = self.by_content.len();
        *self
            .by_address
            .entry(Arc::as_ptr(&source.0))
            .or_insert_with(|| *self.by_content.entry(&source.0).or_insert(next))
    }
}

pub(super) fn pack(document: &WorkflowDocument) -> Result<String, XcStringsError> {
    let packed = packed(document);
    let text = serde_json::to_string_pretty(&packed)?;
    check_repeated_keys(&packed, text.len())?;
    Ok(text)
}

/// The packed form for hashing: it names every fact once, whatever the number of
/// translations that share a source.
pub(super) fn value(document: &WorkflowDocument) -> serde_json::Result<Value> {
    serde_json::to_value(packed(document))
}

fn packed(document: &WorkflowDocument) -> PackedDocument<'_> {
    let mut groups: BTreeMap<Cow<'_, str>, Vec<PackedGroup<'_>>> = BTreeMap::new();
    let mut ids = SourceIds::default();
    let mut positions = HashMap::new();
    for record in &document.pending_review {
        let key = record.destination.key.as_str();
        let old_id = record.old_source.as_ref().map(|source| ids.id(source));
        let new_id = ids.id(&record.new_source);
        let is_baseline = baseline(document, key).is_some_and(|source| ids.id(source) == new_id);
        let of_key = groups.entry(Cow::Borrowed(key)).or_default();
        let position = *positions.entry((key, old_id, new_id)).or_insert_with(|| {
            of_key.push(PackedGroup {
                old_source: record.old_source.clone(),
                new_source: (!is_baseline).then(|| record.new_source.clone()),
                targets: Vec::new(),
            });
            of_key.len() - 1
        });
        of_key[position].targets.push(PackedTarget {
            locale: Cow::Borrowed(&record.destination.locale),
            path: Cow::Borrowed(&record.destination.path),
            target_content_version: Cow::Borrowed(&record.target_content_version),
            extra: Cow::Borrowed(&record.extra),
        });
    }
    PackedDocument {
        version: VERSION,
        source_baseline: Cow::Borrowed(&document.source_baseline),
        contexts: Cow::Borrowed(&document.contexts),
        pending_review_groups: groups,
        extra: Cow::Borrowed(&document.extra),
    }
}

pub(super) fn unpack(json: Value, text_len: usize) -> Result<WorkflowDocument, XcStringsError> {
    let packed: PackedDocument<'static> = serde_json::from_value(json)?;
    check_repeated_keys(&packed, text_len)?;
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
                .as_ref()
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
                    old_source: group.old_source.clone(),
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

/// Destinations own their key, so a huge key with many targets still expands.
/// Real keys are far below both bounds: a target alone takes about 150 bytes.
fn check_repeated_keys(packed: &PackedDocument<'_>, text_len: usize) -> Result<(), XcStringsError> {
    let mut total = 0_usize;
    for (key, groups) in &packed.pending_review_groups {
        for group in groups {
            total = total.saturating_add(key.len().saturating_mul(group.targets.len()));
        }
    }
    let limit = repeated_key_limit(text_len);
    if total > limit {
        return Err(super::invalid(
            "invalid_pending_review",
            format!("keys would expand to {total} bytes, over the limit of {limit}"),
        ));
    }
    Ok(())
}

/// Relative to the file, so that raising the size limit raises this one too.
fn repeated_key_limit(text_len: usize) -> usize {
    text_len.saturating_mul(8).max(256 * 1024 * 1024)
}

fn baseline<'a>(document: &'a WorkflowDocument, key: &str) -> Option<&'a SourceSnapshot> {
    document.source_baseline.as_ref()?.sources.get(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MIB: usize = 1024 * 1024;

    fn with_key(length: usize, targets: usize) -> PackedDocument<'static> {
        let targets: Vec<_> = (0..targets)
            .map(|index| json!({"locale": format!("l{index}"), "target_content_version": ""}))
            .collect();
        serde_json::from_value(json!({"version": 2, "pending_review_groups": {
            "k".repeat(length): [{"old_source": null, "targets": targets}]
        }}))
        .unwrap()
    }

    #[test]
    fn huge_key_is_refused_before_it_is_copied_to_every_target() {
        let error = check_repeated_keys(&with_key(MIB, 257), MIB).unwrap_err();
        assert_eq!(
            error.to_string(),
            "invalid format: invalid_pending_review: keys would expand to 269484032 bytes, over the limit of 268435456"
        );
        assert!(check_repeated_keys(&with_key(MIB, 256), MIB).is_ok());
    }

    #[test]
    fn key_limit_grows_with_the_file() {
        assert!(check_repeated_keys(&with_key(MIB, 257), 33 * MIB).is_ok());
        assert_eq!(repeated_key_limit(32 * MIB), 256 * MIB);
        assert_eq!(repeated_key_limit(usize::MAX), usize::MAX);
    }
}
