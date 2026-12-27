use schemars::JsonSchema;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::error::XcStringsError;
use crate::guidance_operation::GuidanceSnapshot;
use crate::io::FileStore;
use crate::model::translation::{CompletedTranslation, DetailedSubmitResult, SubmitResult};
use crate::service::merger;
use crate::tools::parse::CachedFile;
use crate::tools::submit_response;
use crate::tools::{FileCache, mcp_log};
use crate::workflow_operation::CatalogSnapshot;
use std::path::{Path, PathBuf};
mod validation;

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SubmitTranslationsParams {
    /// Path to .xcstrings file (optional if already parsed)
    #[serde(default)]
    pub file_path: Option<String>,
    /// Translations to submit. Each entry needs key, locale, and either value (simple strings) or plural_forms (plural keys). Definite format argument components must match; ambiguous percent-in-prose differences are accepted with warnings[].
    pub translations: Vec<CompletedTranslation>,
    /// If true, validate without writing to disk
    #[serde(default)]
    pub dry_run: bool,
    /// If true (default), write accepted translations even when some are rejected.
    /// If false, reject ALL translations when any single one fails validation.
    #[serde(default = "default_true")]
    pub continue_on_error: bool,
}

/// Submit translations: validate, merge, and write back.
pub(crate) async fn handle_submit_translations(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    write_lock: &Mutex<()>,
    glossary_path: &Path,
    params: SubmitTranslationsParams,
) -> Result<serde_json::Value, XcStringsError> {
    let path = match &params.file_path {
        Some(path) => PathBuf::from(path),
        None => cache
            .lock()
            .await
            .active_path()
            .cloned()
            .ok_or(XcStringsError::NoActiveFile)?,
    };
    if path.extension().and_then(|extension| extension.to_str()) != Some("xcstrings") {
        return Err(XcStringsError::NotXcStrings { path });
    }
    let _write_guard = write_lock.lock().await;
    let queued = if params.dry_run {
        None
    } else {
        store.submission_queue(&path)?
    };
    let (ticket, prior) = if let Some(queue) = queued {
        let identity = queue.identity().to_owned();
        let before = store.read_bytes(&identity)?;
        (Some(queue.enter().await?), Some((identity, before)))
    } else {
        (None, None)
    };
    let mut snapshot = CatalogSnapshot::load(store, &path)?;
    if let Some((identity, before)) = prior {
        validation::check_queued_inputs(&snapshot, &identity, &before, &params.translations)?;
    }
    let identity = snapshot.identity.clone();
    let guidance = GuidanceSnapshot::load(store, glossary_path);
    let prepared = prepare(&mut snapshot, &params)?;
    let counts = (prepared.result.accepted, prepared.result.rejected.len());
    let commit = !params.dry_run && counts.0 > 0;
    let reply = response(
        &guidance,
        &snapshot.catalog,
        &snapshot.workflow.contexts,
        prepared.result,
        prepared.warnings,
    )?;
    if commit {
        let bytes = snapshot.write_catalog(store, &snapshot.catalog)?;
        match store.modified_time(&identity) {
            Ok(modified) => cache.lock().await.insert(
                identity,
                CachedFile {
                    path,
                    content: super::parse::CachedContent::from_bytes(bytes, &snapshot.catalog),
                    modified,
                },
            ),
            Err(error) => {
                // The data write committed; discard stale cache state without reporting a false failure.
                cache.lock().await.files.remove(&identity);
                mcp_log(&format!(
                    "Translations saved; cache invalidated because metadata could not be read: {error}"
                ));
            }
        }
    }
    drop(ticket);
    mcp_log(&format!("{} accepted, {} rejected", counts.0, counts.1));
    Ok(reply)
}

/// Validate and stage a submission on a private snapshot. Only the caller commits it.
pub(crate) fn prepare(
    snapshot: &mut CatalogSnapshot,
    params: &SubmitTranslationsParams,
) -> Result<DetailedSubmitResult, XcStringsError> {
    let validation = validation::guarded(snapshot, &params.translations)?;
    // The original catalog and sidecar bytes remain untouched for the commit guards.
    if !params.continue_on_error && !validation.rejected.is_empty() {
        let mut errors = vec![None; params.translations.len()];
        for (index, reason) in validation
            .rejected_indices
            .into_iter()
            .zip(validation.rejected)
        {
            errors[index].get_or_insert(reason);
        }
        let rejected = errors
            .into_iter()
            .zip(&params.translations)
            .map(|(error, request)| {
                error.unwrap_or_else(|| {
                    crate::service::submission::reject(
                        request,
                        "batch_rejected",
                        "batch rejected due to other failures",
                    )
                })
            })
            .collect();
        return Ok(DetailedSubmitResult {
            result: SubmitResult {
                rejected,
                dry_run: params.dry_run,
                ..Default::default()
            },
            warnings: validation.warnings,
        });
    }
    let mut result = if validation.rejected_indices.is_empty() {
        merger::merge_translations(&mut snapshot.catalog, &params.translations)
    } else {
        let rejected: std::collections::HashSet<_> =
            validation.rejected_indices.into_iter().collect();
        let accepted: Vec<_> = params
            .translations
            .iter()
            .enumerate()
            .filter(|(index, _)| !rejected.contains(index))
            .map(|(_, request)| request.clone())
            .collect();
        merger::merge_translations(&mut snapshot.catalog, &accepted)
    };
    result.rejected.extend(validation.rejected);
    result.dry_run = params.dry_run;
    if !params.continue_on_error && !result.rejected.is_empty() {
        let rejected = params
            .translations
            .iter()
            .map(|request| {
                result.rejected.iter().find(|rejected| {
                rejected.key == request.key
                    && rejected.locale.as_deref() == Some(request.locale.as_str())
                    && rejected.path == request.path
            }).cloned().unwrap_or_else(|| crate::service::submission::reject(
                request,
                "batch_rejected",
                "batch rejected because combined translations violate catalog constraints",
            ))
            })
            .collect();
        return Ok(DetailedSubmitResult {
            result: SubmitResult {
                rejected,
                dry_run: params.dry_run,
                ..Default::default()
            },
            warnings: validation.warnings,
        });
    }
    Ok(DetailedSubmitResult {
        result,
        warnings: validation.warnings,
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cas_tests;

#[cfg(test)]
mod source_guard_tests;

#[cfg(test)]
mod string_set_tests;

fn response(
    guidance: &GuidanceSnapshot,
    file: &crate::model::xcstrings::XcStringsFile,
    contexts: &crate::model::context::CatalogContexts,
    result: SubmitResult,
    warnings: Vec<crate::model::translation::ValidationIssue>,
) -> Result<serde_json::Value, XcStringsError> {
    let qa = guidance.check_destinations(file, contexts, &result.accepted_destinations);
    let mut value = submit_response::to_value(result, warnings)?;
    value["guidance"] = serde_json::to_value(qa)?;
    Ok(value)
}

#[cfg(test)]
fn captured_params(
    store: &dyn FileStore,
    mut params: SubmitTranslationsParams,
) -> SubmitTranslationsParams {
    if params.translations.is_empty() {
        return params;
    }
    let snapshot = CatalogSnapshot::load(
        store,
        Path::new(
            params
                .file_path
                .as_deref()
                .unwrap_or("/test/file.xcstrings"),
        ),
    )
    .unwrap();
    let view = crate::service::workflow::inspect(
        snapshot.identity_text().unwrap(),
        &snapshot.catalog,
        &snapshot.workflow,
    )
    .unwrap();
    for request in &mut params.translations {
        if let Some(status) = view.keys.get(&request.key) {
            request.expected_source_version = status.source_version.clone();
        }
    }
    params
}

#[cfg(test)]
pub(super) async fn submit_with_captured_versions(
    store: &dyn FileStore,
    cache: &Mutex<FileCache>,
    lock: &Mutex<()>,
    params: SubmitTranslationsParams,
) -> Result<serde_json::Value, XcStringsError> {
    handle_submit_translations(
        store,
        cache,
        lock,
        Path::new("/test/glossary.json"),
        captured_params(store, params),
    )
    .await
}
