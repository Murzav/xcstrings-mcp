//! Compare the format arguments of imported texts with the source.
use super::{
    apple_import::Work,
    apple_source,
    apple_substitutions::{self, Metadata},
};
use crate::{
    model::{
        specifier::extract_specifiers,
        translation::ValidationIssue,
        xcstrings::{XcStringsFile, paths::LeafStep},
    },
    service::submission::{
        batch::{localizations, newly_broken},
        formats::{LeafCheck, current_parents, other_form, parent_forms, plural_forms},
    },
};
use std::collections::BTreeMap;

/// `after` is the catalog with the whole file applied: a text and the forms of the
/// substitution it names share their arguments, so the file's own ones count.
pub(super) fn validate_format(
    (file, after): (&XcStringsFile, &XcStringsFile),
    work: &Work<'_>,
    metadata: &Metadata,
    warnings: &mut Vec<ValidationIssue>,
) -> Result<(), String> {
    let target = work.unit.target.as_deref().ok_or("missing target")?;
    if target.is_empty() {
        return Ok(());
    }
    let (key, locale) = (&work.destination.key, &work.destination.locale);
    let (source, existing) = localizations(file, key, locale);
    let (_, imported) = localizations(after, key, locale);
    let path = &work.destination.path;
    let substitution = path
        .iter()
        .position(|step| matches!(step, LeafStep::Substitution(_)));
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
        // Only the target has this substitution. The parent texts tell what it may
        // show; without a source, its current text does.
        let target = if source.is_some() { imported } else { existing };
        text.or_else(|| target.and_then(leaf)).unwrap_or("%arg")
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
        let root = || imported?.substitutions.as_ref()?.get(name);
        let own = || metadata.get(&key(parent));
        // Only the metadata knows substitutions below a device or plural form.
        let found = if parent.is_empty() {
            root().or_else(own)
        } else {
            own().or_else(root)
        };
        found.or_else(|| source?.substitutions.as_ref()?.get(name))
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
        target_roots: current_parents(imported, path),
        current: source
            .filter(|root| apple_source::source_leaf(root, path).is_none())
            .and_then(|_| apple_source::source_leaf(existing?, path))
            .map(|(_, unit)| unit.value.as_str()),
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

/// Texts that the file does not contain, but that its other texts make wrong.
pub(super) fn broken_texts<'w, 'a>(
    (file, after): (&XcStringsFile, &XcStringsFile),
    works: &'w [Work<'a>],
) -> Vec<(&'w Work<'a>, String)> {
    let mut keys: BTreeMap<_, Vec<&Work<'_>>> = BTreeMap::new();
    for work in works {
        let key = (&work.destination.key, &work.destination.locale);
        keys.entry(key).or_default().push(work);
    }
    let broken = keys.into_iter().filter_map(|((key, locale), works)| {
        let (source, current) = localizations(file, key, locale);
        let (_, imported) = localizations(after, key, locale);
        let written = works.iter().map(|work| &work.destination.path).collect();
        let (_, message) = newly_broken(source, current, imported?, key, &written)?;
        let message = format!("this file would make another text of the key wrong: {message}");
        Some((*works.first()?, message))
    });
    broken.collect()
}
