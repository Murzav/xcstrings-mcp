use super::{Item, Row, invalid, plan, registry::Lease};
use crate::{
    XcStringsError,
    guidance_operation::GuidanceSnapshot,
    model::translation::{CompletedTranslation, TranslationDestination},
    service::{semantic_merge::fingerprint, workflow},
    tools::translate::{SubmitTranslationsParams, prepare},
    workflow_operation::CatalogSnapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Guard {
    source: String,
    targets: String,
}

pub(super) fn capture(
    snapshot: &CatalogSnapshot,
    items: &[Item],
) -> Result<Vec<Guard>, XcStringsError> {
    let identity = snapshot.identity_text()?;
    items
        .iter()
        .map(|item| {
            let entry = snapshot
                .catalog
                .strings
                .get(&item.key)
                .ok_or_else(|| invalid("key removed; release and claim a new batch"))?;
            let source =
                workflow::source_snapshot(&snapshot.catalog, &snapshot.workflow, &item.key)?;
            // Scope the guard to the selected locales so another language can commit independently.
            let targets: Vec<_> = item
                .targets
                .iter()
                .map(|locale| entry.localizations.as_ref().and_then(|map| map.get(locale)))
                .collect();
            Ok(Guard {
                source: workflow::source_version(identity, &item.key, &source),
                targets: fingerprint(&serde_json::to_vec(&(
                    &entry.extraction_state,
                    entry.should_translate,
                    targets,
                ))?),
            })
        })
        .collect()
}

pub(super) fn verify(
    snapshot: &CatalogSnapshot,
    lease: &Lease,
    glossary: &str,
) -> Result<(), XcStringsError> {
    if lease.glossary != glossary {
        return Err(invalid(
            "glossary changed; check the glossary path or release and claim a new batch",
        ));
    }
    plan::validate_locales(&snapshot.catalog, &lease.locales, &HashSet::new())?;
    if capture(snapshot, &lease.items)? != lease.guards {
        return Err(invalid(
            "source, context or target changed; release and claim a new batch",
        ));
    }
    Ok(())
}

pub(super) struct Submission {
    pub reply: Value,
    pub accepted: usize,
    pub has_advisories: bool,
    pub failures: Vec<TranslationDestination>,
}

pub(super) fn submit(
    snapshot: &mut CatalogSnapshot,
    guidance: &GuidanceSnapshot,
    lease: &Lease,
    rows: Vec<Row>,
    dry_run: bool,
) -> Result<Submission, XcStringsError> {
    let mut by_id = HashMap::with_capacity(rows.len());
    for row in rows {
        if by_id.insert(row.id, row.values).is_some() {
            return Err(invalid(format!("duplicate item id {}", row.id)));
        }
    }
    let mut translations = Vec::new();
    let mut ids = HashMap::new();
    for (item, guard) in lease.items.iter().zip(&lease.guards) {
        let mut values = by_id
            .remove(&item.id)
            .ok_or_else(|| invalid(format!("missing item id {}", item.id)))?;
        for locale in &item.targets {
            let value = values
                .remove(locale)
                .ok_or_else(|| invalid(format!("missing {locale} for item {}", item.id)))?;
            if value.trim().is_empty() && !item.text.trim().is_empty() {
                return Err(invalid(format!("empty {locale} for item {}", item.id)));
            }
            ids.insert(
                TranslationDestination {
                    key: item.key.clone(),
                    locale: locale.clone(),
                    path: item.path.clone(),
                },
                item.id,
            );
            translations.push(CompletedTranslation {
                key: item.key.clone(),
                locale: locale.clone(),
                path: Some(item.path.clone()),
                value,
                expected_source_version: guard.source.clone(),
                ..Default::default()
            });
        }
        if !values.is_empty() {
            return Err(invalid(format!("unexpected locale for item {}", item.id)));
        }
    }
    if !by_id.is_empty() {
        return Err(invalid("unexpected item id"));
    }
    let params = SubmitTranslationsParams {
        file_path: None,
        dry_run,
        continue_on_error: false,
        translations,
    };
    let staged = prepare(snapshot, &params)?;
    let result = staged.result;
    let guidance = guidance.check_destinations(
        &snapshot.catalog,
        &snapshot.workflow.contexts,
        &result.accepted_destinations,
    );
    let has_advisories = !staged.warnings.is_empty()
        || !guidance.issues.is_empty()
        || guidance.unavailable.is_some();
    let mut failures = Vec::new();
    let mut errors = Vec::new();
    for rejection in result.rejected {
        if rejection.code.as_deref() == Some("batch_rejected") {
            continue;
        }
        let mut error = serde_json::to_value(&rejection)?;
        if let Some(locale) = rejection.locale {
            let destination = TranslationDestination {
                key: rejection.key,
                locale,
                path: rejection.path.unwrap_or_default(),
            };
            if let Some(id) = ids.get(&destination) {
                error["id"] = json!(id);
            }
            failures.push(destination);
        }
        errors.push(error);
    }
    let mut reply =
        json!({"accepted":result.accepted,"rejected":errors,"dry_run":dry_run,"guidance":guidance});
    if !staged.warnings.is_empty() {
        reply["warnings"] = serde_json::to_value(staged.warnings)?;
    }
    Ok(Submission {
        reply,
        accepted: result.accepted,
        has_advisories,
        failures,
    })
}
