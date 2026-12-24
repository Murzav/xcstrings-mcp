use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{CatalogSnapshot, InputRevisions};
use crate::model::workflow::{SourceSyncReport, SyncMode};
use crate::service::{formatter, workflow};
use crate::{FileStore, XcStringsError};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SyncRequest {
    #[serde(default)]
    pub mode: SyncMode,
    #[serde(default = "default_dry_run")]
    pub dry_run: bool,
    #[serde(default)]
    pub expected: Option<InputRevisions>,
}

pub(crate) fn default_dry_run() -> bool {
    true
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SyncResult {
    pub report: SourceSyncReport,
    pub input_revisions: InputRevisions,
    pub dry_run: bool,
    pub catalog_written: bool,
    pub checkpoint_written: bool,
    pub retry_required: bool,
    pub phase_error: Option<String>,
}

pub fn synchronize(
    store: &dyn FileStore,
    path: &Path,
    request: &SyncRequest,
) -> Result<SyncResult, XcStringsError> {
    let snapshot = CatalogSnapshot::load(store, path)?;
    if let Some(expected) = &request.expected {
        snapshot.check_revisions(expected)?;
    } else if !request.dry_run {
        return Err(XcStringsError::InvalidFormat(
            "sync apply requires expected: call with dry_run=true, then pass the returned input_revisions as expected".into(),
        ));
    }
    let plan = workflow::plan_source_sync(
        snapshot.identity_text()?,
        &snapshot.catalog,
        &snapshot.workflow,
        request.mode,
    )?;
    let mut result = SyncResult {
        input_revisions: snapshot.revisions(),
        dry_run: request.dry_run,
        catalog_written: false,
        checkpoint_written: false,
        retry_required: false,
        phase_error: None,
        report: plan.report.clone(),
    };
    if !plan.report.checkpoint_needed {
        return Ok(result);
    }
    // Validate the proposed checkpoint before any mutation. The same checks are
    // applied after phase one using the actual candidate bytes guarded below.
    let candidate = plan.invalidation.as_ref().unwrap_or(&snapshot.catalog);
    let document = match workflow::plan_checkpoint(candidate, &snapshot.workflow, &plan) {
        Ok(document) => document,
        // The report of a preview already carries the diagnostics that block it.
        Err(_) if request.dry_run => return Ok(result),
        Err(error) => return Err(error),
    };
    // A file over the read limit would lock the user out of the catalog, so both
    // sizes are checked while neither file has been touched. A preview runs the
    // same check, so that it never promises an apply that must fail.
    let catalog_content = plan
        .invalidation
        .as_ref()
        .map(formatter::format_xcstrings)
        .transpose()?;
    if let Some(content) = &catalog_content {
        store.check_writable_size(&snapshot.identity, content)?;
    }
    let workflow_content = workflow::format_document(&document)?;
    store.check_writable_size(&snapshot.workflow_path, &workflow_content)?;
    if request.dry_run {
        return Ok(result);
    }
    if catalog_content.is_some() {
        store.check_replaceable(&snapshot.identity)?;
    }
    store.check_replaceable(&snapshot.workflow_path)?;
    let written_bytes = match catalog_content {
        Some(content) => {
            let bytes = snapshot.commit_catalog(store, content)?;
            result.catalog_written = true;
            Some(bytes)
        }
        None => None,
    };
    let actual_bytes = written_bytes.as_deref().unwrap_or(&snapshot.catalog_bytes);
    match snapshot.commit_workflow(store, &workflow_content, actual_bytes) {
        Ok(()) => result.checkpoint_written = true,
        Err(error) => {
            result.retry_required = true;
            result.phase_error = Some(error.to_string());
        }
    }
    Ok(result)
}
