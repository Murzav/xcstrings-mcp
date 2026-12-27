use crate::{
    error::XcStringsError,
    model::translation::CompletedTranslation,
    service::{
        submission,
        validator::{self, TranslationValidationReport},
        workflow,
    },
    workflow_operation::CatalogSnapshot,
};

/// Check caller-captured source inputs before any technical target validation.
pub(super) fn guarded(
    snapshot: &CatalogSnapshot,
    requests: &[CompletedTranslation],
) -> Result<TranslationValidationReport, XcStringsError> {
    let identity = snapshot.identity_text()?;
    workflow::validate_inputs(identity, &snapshot.workflow)?;
    let mut report = TranslationValidationReport::default();
    let mut current = Vec::new();
    let mut original_indices = Vec::new();
    for (index, request) in requests.iter().enumerate() {
        if snapshot.catalog.strings.contains_key(&request.key)
            && request.expected_source_version
                != workflow::source_version(
                    identity,
                    &request.key,
                    &workflow::source_snapshot(
                        &snapshot.catalog,
                        &snapshot.workflow,
                        &request.key,
                    )?,
                )
        {
            report.rejected_indices.push(index);
            report.rejected.push(submission::reject(request,"source_version_mismatch","source or authored context changed; fetch a current source_version before submitting"));
        } else {
            original_indices.push(index);
            current.push(request.clone());
        }
    }
    let validation = validator::validate_translations_detailed(&snapshot.catalog, &current);
    report.warnings = validation.warnings;
    report.format_errors = validation.format_errors;
    for (index, rejection) in validation
        .rejected_indices
        .into_iter()
        .zip(validation.rejected)
    {
        report.rejected_indices.push(original_indices[index]);
        report.rejected.push(rejection);
    }
    Ok(report)
}

/// A source version alone does not guard concurrent edits to the target.
/// Treat a whole locale of one key as a unit (including all plural forms).
pub(super) fn check_queued_inputs(
    current: &CatalogSnapshot,
    identity: &std::path::Path,
    before: &[u8],
    requests: &[CompletedTranslation],
) -> Result<(), XcStringsError> {
    let conflict = || XcStringsError::ConditionalWriteConflict {
        path: identity.to_owned(),
        expected_exists: true,
        actual_exists: true,
    };
    if current.identity != identity {
        return Err(conflict());
    }
    if current.catalog_bytes == before {
        return Ok(());
    }
    let previous = crate::service::parser::parse(crate::workflow_operation::utf8_text(before)?)?;
    for request in requests {
        let target = |file: &crate::XcStringsFile| {
            serde_json::to_vec(
                &file
                    .strings
                    .get(&request.key)
                    .and_then(|entry| entry.localizations.as_ref())
                    .and_then(|locales| locales.get(&request.locale)),
            )
        };
        if target(&previous)? != target(&current.catalog)? {
            return Err(conflict());
        }
    }
    Ok(())
}
