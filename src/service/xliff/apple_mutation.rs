use super::{apple_import::Work, apple_substitutions::Metadata};
use crate::model::xcstrings::{
    Localization, Substitution, Variations, XcStringsFile, paths::LeafStep,
};

pub(super) fn apply(
    file: &mut XcStringsFile,
    work: &Work<'_>,
    value: String,
    metadata: &Metadata,
) -> Result<(), String> {
    let entry = file
        .strings
        .get_mut(&work.destination.key)
        .ok_or("catalog key disappeared")?;
    let loc = entry
        .localizations
        .get_or_insert_with(Default::default)
        .entry(work.destination.locale.clone())
        .or_default();
    let node = ensure_node(
        loc,
        &work.destination.path,
        &work.destination.key,
        &mut Vec::new(),
        metadata,
    )?;
    if node.variations.is_some() {
        return Err("simple target write would flatten an existing variation tree".into());
    }
    node.set_translation(work.state.clone(), value);
    Ok(())
}
fn ensure_node<'a>(
    node: &'a mut Localization,
    path: &[LeafStep],
    key: &str,
    parent: &mut Vec<LeafStep>,
    metadata: &Metadata,
) -> Result<&'a mut Localization, String> {
    let Some((step, rest)) = path.split_first() else {
        return Ok(node);
    };
    if let LeafStep::Substitution(name) = step {
        let template = metadata
            .get(&(key.into(), parent.clone(), name.clone()))
            .ok_or("missing substitution metadata")?;
        let sub = node
            .substitutions
            .get_or_insert_with(Default::default)
            .entry(name.clone())
            .or_insert_with(|| {
                // Preserve metadata, but initialize only the target leaves actually submitted.
                let mut sub = template.clone();
                sub.variations = None;
                sub.layout.forget("variations");
                sub
            });
        check_metadata(sub, template)?;
        parent.push(step.clone());
        let result = ensure_variation(
            sub.variations.get_or_insert_with(Variations::default),
            rest,
            key,
            parent,
            metadata,
        );
        parent.pop();
        return result;
    }
    if let Some(unit) = &node.string_unit {
        if !unit.extra.is_empty()
            || !unit.value.is_empty()
            || unit.state != crate::model::xcstrings::TranslationState::New
        {
            return Err("variation write would replace an existing simple translation".into());
        }
        node.string_unit = None;
        node.layout.forget("stringUnit");
    }
    ensure_variation(
        node.variations.get_or_insert_with(Variations::default),
        path,
        key,
        parent,
        metadata,
    )
}
fn check_metadata(actual: &Substitution, expected: &Substitution) -> Result<(), String> {
    if actual.arg_num != expected.arg_num || actual.format_specifier != expected.format_specifier {
        return Err("substitution metadata conflicts with the existing target".into());
    }
    Ok(())
}
fn ensure_variation<'a>(
    variations: &'a mut Variations,
    path: &[LeafStep],
    key: &str,
    parent: &mut Vec<LeafStep>,
    metadata: &Metadata,
) -> Result<&'a mut Localization, String> {
    if !variations.extra.is_empty() {
        return Err("cannot modify an unsupported variation axis".into());
    }
    let Some((step, rest)) = path.split_first() else {
        return Err("incomplete variation path".into());
    };
    let node = match step {
        LeafStep::Device(device) => {
            if variations.plural.is_some() {
                return Err("device path conflicts with a plural axis".into());
            }
            variations
                .device
                .get_or_insert_with(Default::default)
                .entry(device.clone())
                .or_default()
        }
        LeafStep::Plural(category) => {
            if variations.device.is_some() {
                return Err("plural path conflicts with a device axis".into());
            }
            variations
                .plural
                .get_or_insert_with(Default::default)
                .entry(category.clone())
                .or_default()
        }
        LeafStep::Substitution(_) => {
            return Err("substitution cannot directly follow another substitution".into());
        }
    };
    parent.push(step.clone());
    let result = ensure_node(node, rest, key, parent, metadata);
    parent.pop();
    result
}

/// Every touched substitution must remain connected to a representable parent macro.
pub(super) fn validate_candidate(file: &XcStringsFile, work: &Work<'_>) -> Result<(), String> {
    let root = file
        .strings
        .get(&work.destination.key)
        .and_then(|e| e.localizations.as_ref())
        .and_then(|l| l.get(&work.destination.locale))
        .ok_or("missing target localization")?;
    crate::service::assessment::validate_substitution_references(root)
}
