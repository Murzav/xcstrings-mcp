use super::{
    apple_id,
    apple_locale::{self, SourceMatch},
    apple_mutation, apple_parents, apple_source,
    apple_substitutions::{self, Metadata},
};
use crate::{
    error::XcStringsError,
    model::{
        specifier::extract_specifiers,
        translation::ValidationIssue,
        xcstrings::{TranslationState, XcStringsFile, paths::LeafStep},
        xliff::*,
    },
    service::submission::formats::{
        LeafCheck, current_parent, other_form, parent_forms, plural_forms,
    },
};
use std::collections::{HashMap, HashSet};

pub(super) struct Work<'a> {
    pub destination: XliffDestination,
    pub unit: &'a XliffUnit,
    pub state: TranslationState,
}

/// Validate the entire selected file scope and return an atomic catalog candidate.
/// Missing targets are no-ops; explicit empty values and draft states are retained.
pub fn plan_import(
    file: &XcStringsFile,
    document: &XliffDocument,
    original: Option<&str>,
) -> Result<XliffImportPlan, XcStringsError> {
    let scopes: HashSet<_> = document
        .files
        .iter()
        .map(|f| f.original.as_deref().unwrap_or(""))
        .collect();
    let selected = match original {
        Some(value) if scopes.contains(value) => value,
        Some(value) => {
            return Err(XcStringsError::XliffParse(format!(
                "file original '{value}' was not found"
            )));
        }
        None if scopes.len() == 1 => scopes
            .iter()
            .next()
            .copied()
            .ok_or_else(|| XcStringsError::XliffParse("document has no file scope".into()))?,
        None => {
            return Err(XcStringsError::XliffParse(
                "multiple file originals require explicit original selection".into(),
            ));
        }
    };
    let mut report = XliffImportReport {
        skipped_scopes: scopes
            .iter()
            .filter(|s| **s != selected)
            .map(|s| (*s).to_string())
            .collect(),
        ..Default::default()
    };
    report.skipped_scopes.sort();
    let mut works = Vec::new();
    let mut seen = HashSet::new();
    for section in document
        .files
        .iter()
        .filter(|f| f.original.as_deref().unwrap_or("") == selected)
    {
        let source_match = section
            .source_language
            .as_deref()
            .map_or(SourceMatch::Same, |incoming| {
                apple_locale::match_source(&file.source_language, incoming)
            });
        if source_match == SourceMatch::Different {
            return Err(XcStringsError::XliffParse(
                "selected source-language does not match catalog sourceLanguage".into(),
            ));
        }
        let locale = apple_locale::catalog_locale(file, &section.target_language)?;
        if locale == file.source_language {
            return Err(XcStringsError::XliffParse(
                "XLIFF import cannot overwrite the source locale".into(),
            ));
        }
        if !report.locale.is_empty() && report.locale != locale {
            return Err(XcStringsError::XliffParse(
                "selected file sections use different target languages".into(),
            ));
        }
        report.locale.clone_from(&locale);
        for unit in &section.units {
            let (key, path) = match apple_id::resolve(file, &unit.id) {
                Ok(v) => v,
                Err((code, message)) => {
                    reject(&mut report, code, &unit.id, message, None);
                    continue;
                }
            };
            let destination = XliffDestination {
                original: selected.into(),
                key: key.clone(),
                locale: locale.clone(),
                path,
                unit_id: unit.id.clone(),
            };
            if !file.strings[&key].should_translate {
                report.skipped.push(XliffDiagnostic {
                    code: "not_translatable".into(),
                    unit_id: unit.id.clone(),
                    message: "catalog key has shouldTranslate=false".into(),
                    destination: Some(destination),
                });
                continue;
            }
            if source_match == SourceMatch::OtherRegion && unit.source.is_none() {
                reject(
                    &mut report,
                    "source_language_mismatch",
                    &unit.id,
                    "source-language names another region, so every unit needs a source text to compare".into(),
                    Some(destination),
                );
                continue;
            }
            if unit.source.is_none()
                && (!matches!(destination.path.last(), Some(LeafStep::Plural(_)))
                    || file.strings[&key]
                        .localizations
                        .as_ref()
                        .and_then(|locales| locales.get(&destination.locale))
                        .and_then(|root| {
                            crate::model::xcstrings::paths::find_leaf(root, &destination.path)
                        })
                        .is_none())
            {
                reject(
                    &mut report,
                    "missing_source_context",
                    &unit.id,
                    "source-less Apple plural unit requires an existing catalog plural leaf".into(),
                    Some(destination),
                );
                continue;
            }
            if !seen.insert((key.clone(), destination.path.clone())) {
                reject(
                    &mut report,
                    "duplicate_destination",
                    &unit.id,
                    "multiple units address the same catalog leaf".into(),
                    Some(destination),
                );
                continue;
            }
            // A source from another region is trusted only as a whole.
            if unit.target.is_none() && source_match == SourceMatch::Same {
                report.missing_targets += 1;
                continue;
            }
            if let Err(message) = validate_source(file, &destination, unit) {
                reject(
                    &mut report,
                    "source_text_mismatch",
                    &unit.id,
                    message,
                    Some(destination),
                );
                continue;
            }
            if unit.target.is_none() {
                report.missing_targets += 1;
                continue;
            }
            let state = match state(unit) {
                Ok(state) => state,
                Err(message) => {
                    reject(
                        &mut report,
                        "unsupported_state",
                        &unit.id,
                        message,
                        Some(destination),
                    );
                    continue;
                }
            };
            works.push(Work {
                destination,
                unit,
                state,
            });
        }
    }
    let mut previous: HashMap<&str, Vec<&Work<'_>>> = HashMap::with_capacity(works.len());
    for work in &works {
        let same_key = previous.entry(&work.destination.key).or_default();
        let overlaps = same_key.iter().any(|earlier| overlapping(earlier, work));
        same_key.push(work);
        if overlaps {
            reject(
                &mut report,
                "overlapping_destinations",
                &work.unit.id,
                "simple and varied units address incompatible target shapes".into(),
                Some(work.destination.clone()),
            );
        }
    }
    let metadata = match apple_substitutions::gather(file, &works) {
        Ok(value) => value,
        Err(message) => {
            reject(&mut report, "substitution_metadata", "", message, None);
            return Ok(XliffImportPlan {
                candidate: None,
                report,
            });
        }
    };
    for work in &works {
        if let Err(message) = validate_format(file, work, &metadata, &mut report.warnings) {
            reject(
                &mut report,
                "format_mismatch",
                &work.unit.id,
                message,
                Some(work.destination.clone()),
            );
        }
    }
    if !report.rejected.is_empty() {
        return Ok(XliffImportPlan {
            candidate: None,
            report,
        });
    }
    // A separately owned candidate ensures any late shape error cannot partially mutate input.
    let mut candidate = file.clone();
    for work in &works {
        let value = match apple_substitutions::import_text(work, &metadata) {
            Ok(value) => value,
            Err(message) => {
                reject(
                    &mut report,
                    "substitution_metadata",
                    &work.unit.id,
                    message,
                    Some(work.destination.clone()),
                );
                continue;
            }
        };
        if let Err(message) = apple_mutation::apply(&mut candidate, work, value, &metadata) {
            reject(
                &mut report,
                "shape_conflict",
                &work.unit.id,
                message,
                Some(work.destination.clone()),
            );
        }
    }
    if !report.rejected.is_empty() {
        return Ok(XliffImportPlan {
            candidate: None,
            report,
        });
    }
    apple_parents::connect_substitutions(&mut candidate, &works);
    for work in &works {
        if let Err(message) = apple_mutation::validate_candidate(&candidate, work) {
            reject(
                &mut report,
                "shape_conflict",
                &work.unit.id,
                message,
                Some(work.destination.clone()),
            );
        }
    }
    if !report.rejected.is_empty() {
        return Ok(XliffImportPlan {
            candidate: None,
            report,
        });
    }
    report.accepted = works.len();
    report.accepted_destinations = works.into_iter().map(|work| work.destination).collect();
    Ok(XliffImportPlan {
        candidate: Some(candidate),
        report,
    })
}
fn reject(
    report: &mut XliffImportReport,
    code: &str,
    id: &str,
    message: String,
    destination: Option<XliffDestination>,
) {
    report.rejected.push(XliffDiagnostic {
        code: code.into(),
        unit_id: id.into(),
        message,
        destination,
    });
}
/// Whether two units of one key cannot both be written.
fn overlapping(left: &Work<'_>, right: &Work<'_>) -> bool {
    let a = &left.destination.path;
    let b = &right.destination.path;
    if a.len() == b.len() {
        return false;
    }
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    long.starts_with(short) && !matches!(long.get(short.len()), Some(LeafStep::Substitution(_)))
}
pub(super) fn state(unit: &XliffUnit) -> Result<TranslationState, String> {
    let state = match unit.state.as_deref() {
        None | Some("translated" | "final" | "signed-off") => TranslationState::Translated,
        Some("new" | "needs-translation" | "needs-l10n" | "needs-adaptation") => {
            TranslationState::New
        }
        Some("needs-review-l10n" | "needs-review-translation" | "needs-review-adaptation") => {
            TranslationState::NeedsReview
        }
        Some(other) => return Err(format!("unsupported XLIFF target state '{other}'")),
    };
    match unit.state_qualifier.as_deref() {
        Some("leveraged-mt") if state == TranslationState::Translated => {
            Ok(TranslationState::MachineTranslated)
        }
        // A rejected text is not finished, whatever its state says.
        Some(
            "rejected-grammar" | "rejected-inaccurate" | "rejected-length" | "rejected-spelling",
        ) if state == TranslationState::Translated => Ok(TranslationState::NeedsReview),
        // The rest only says where the text came from, as `x-` extensions do.
        None
        | Some(
            "exact-match"
            | "fuzzy-match"
            | "id-match"
            | "leveraged-glossary"
            | "leveraged-inherited"
            | "leveraged-mt"
            | "leveraged-repository"
            | "leveraged-tm"
            | "mt-suggestion"
            | "rejected-grammar"
            | "rejected-inaccurate"
            | "rejected-length"
            | "rejected-spelling"
            | "tm-suggestion",
        ) => Ok(state),
        Some(extension) if extension.starts_with("x-") => Ok(state),
        Some(other) => Err(format!("unsupported target state-qualifier '{other}'")),
    }
}
fn validate_format(
    file: &XcStringsFile,
    work: &Work<'_>,
    metadata: &Metadata,
    warnings: &mut Vec<ValidationIssue>,
) -> Result<(), String> {
    let target = work.unit.target.as_deref().ok_or("missing target")?;
    if target.is_empty() {
        return Ok(());
    }
    let entry = &file.strings[&work.destination.key];
    let source = entry
        .localizations
        .as_ref()
        .and_then(|l| l.get(&file.source_language));
    let path = &work.destination.path;
    let substitution = path
        .iter()
        .position(|step| matches!(step, LeafStep::Substitution(_)));
    let existing = entry
        .localizations
        .as_ref()
        .and_then(|l| l.get(&work.destination.locale));
    let reference_text = |path: &[LeafStep]| {
        let leaf =
            |root| apple_source::source_leaf(root, path).map(|(_, unit)| unit.value.as_str());
        let text = source.and_then(leaf);
        if !path
            .iter()
            .any(|step| matches!(step, LeafStep::Substitution(_)))
        {
            return text.unwrap_or(work.destination.key.as_str());
        }
        // Only the target has this substitution, so its current text is the one
        // to keep the arguments of.
        text.or_else(|| existing.and_then(leaf)).unwrap_or("%arg")
    };
    let parent = &path[..substitution.unwrap_or(0)];
    let target_metadata = |name: &str| {
        let key = |parent: &[LeafStep]| {
            (
                work.destination.key.clone(),
                parent.to_vec(),
                name.to_owned(),
            )
        };
        metadata
            .get(&key(parent))
            .or_else(|| existing?.substitutions.as_ref()?.get(name))
            .or_else(|| source?.substitutions.as_ref()?.get(name))
    };
    if let Some(LeafStep::Substitution(name)) = substitution.map(|index| &path[index])
        && let Some(original) = source.and_then(|root| root.substitutions.as_ref()?.get(name))
        && let Some(translated) = target_metadata(name)
        && original.format_specifier != translated.format_specifier
    {
        return Err(format!(
            "substitution '{name}' formats its argument differently in the source and the target"
        ));
    }
    let target = apple_substitutions::import_text(work, metadata)?;
    let comparison = LeafCheck {
        path,
        source: reference_text(path),
        source_other: other_form(path).map(|path| reference_text(&path)),
        source_forms: plural_forms(path)
            .iter()
            .map(|path| reference_text(path))
            .collect(),
        source_roots: parent_forms(path)
            .iter()
            .filter(|_| source.is_some() || !extract_specifiers(&work.destination.key).is_empty())
            .map(|path| reference_text(path))
            .collect(),
        target_root: current_parent(existing, path),
        target: &target,
        // Each side has its own argument definitions; target metadata must not
        // shadow the source's.
        source_metadata: |name: &str| {
            source
                .and_then(|root| root.substitutions.as_ref()?.get(name))
                .or_else(|| target_metadata(name))
        },
        target_metadata,
    }
    .compare();
    for warning in comparison.warnings {
        warnings.push(ValidationIssue {
            key: work.destination.key.clone(),
            issue_type: warning.code.into(),
            message: warning.message,
        });
    }
    if comparison.errors.is_empty() {
        Ok(())
    } else {
        Err(comparison
            .errors
            .into_iter()
            .map(|e| e.message)
            .collect::<Vec<_>>()
            .join("; "))
    }
}
fn validate_source(
    file: &XcStringsFile,
    destination: &XliffDestination,
    unit: &XliffUnit,
) -> Result<(), String> {
    let Some(incoming) = unit.source.as_deref() else {
        return Ok(());
    };
    let source = file.strings[&destination.key]
        .localizations
        .as_ref()
        .and_then(|locales| locales.get(&file.source_language));
    let resolved = source.and_then(|root| apple_source::source_leaf(root, &destination.path));
    if resolved.is_none()
        && destination
            .path
            .iter()
            .any(|step| matches!(step, LeafStep::Substitution(_)))
    {
        // Apple uses an ID as source for target-only substitution cases. The
        // workflow operation separately requires the captured source version.
        return Ok(());
    }
    let expected = apple_source::source_text(source, &destination.key, &destination.path)?;
    let actual = match (source, resolved) {
        (Some(root), Some((path, _))) => apple_substitutions::export_text(incoming, root, &path)?,
        _ => incoming.to_owned(),
    };
    if actual == expected {
        Ok(())
    } else {
        Err("XLIFF source text does not match current catalog source; export again before translating".into())
    }
}
