//! Find the source text Xcode puts beside each exported translation.
use super::{apple_id, apple_substitutions};
use crate::model::xcstrings::{
    DeviceCategory, Localization, OrderedMap, StringUnit,
    paths::{LeafPath, LeafStep, find_leaf},
};

pub(super) fn export_source_text(
    source: Option<&Localization>,
    target: Option<&Localization>,
    key: &str,
    path: &[LeafStep],
) -> Result<String, String> {
    let target_only_substitution = path
        .iter()
        .any(|step| matches!(step, LeafStep::Substitution(_)))
        && source.is_none_or(|root| source_leaf(root, path).is_none());
    if target_only_substitution
        && let Some(target) = target
        && find_leaf(target, path).is_none()
    {
        let mut fallback = path.to_vec();
        fallback.pop();
        fallback.push(LeafStep::Plural("other".into()));
        if find_leaf(target, &fallback).is_some() {
            // Xcode checks this source context against an existing exported target-only case.
            return apple_id::encode(key, &fallback);
        }
        return Err(
            "new target-only substitution category requires an existing other source context"
                .into(),
        );
    }
    source_text(source, key, path)
}

pub(super) fn source_text(
    source: Option<&Localization>,
    key: &str,
    path: &[LeafStep],
) -> Result<String, String> {
    if let Some(source) = source
        && let Some((resolved, unit)) = source_leaf(source, path)
    {
        return apple_substitutions::export_text(&unit.value, source, &resolved);
    }
    if path.iter().any(|p| matches!(p, LeafStep::Substitution(_))) {
        return apple_id::encode(key, path);
    }
    Ok(key.into())
}

/// The source leaf that corresponds to `path`, which may use an axis or a
/// category the source does not have. Observed with Xcode 27.3.
pub(super) fn source_leaf<'a>(
    source: &'a Localization,
    path: &[LeafStep],
) -> Option<(LeafPath, &'a StringUnit)> {
    if matches!(path.first(), Some(LeafStep::Substitution(_))) {
        // Another substitution or the parent string never stands in for a form.
        let mut fallback = path.to_vec();
        fallback.pop();
        fallback.push(LeafStep::Plural("other".into()));
        return [path.to_vec(), fallback]
            .into_iter()
            .find_map(|path| find_leaf(source, &path).map(|unit| (path, unit)));
    }
    let mut resolved = LeafPath::new();
    let unit = resolve(source, path, &mut resolved)?;
    Some((resolved, unit))
}

fn resolve<'a>(
    node: &'a Localization,
    path: &[LeafStep],
    resolved: &mut LeafPath,
) -> Option<&'a StringUnit> {
    let variations = node.variations.as_ref();
    let device = match path.first() {
        Some(LeafStep::Device(device)) => Some(device),
        _ => None,
    };
    let below_device = if device.is_some() { &path[1..] } else { path };
    if let Some(devices) = variations.and_then(|v| v.device.as_ref()) {
        let category = choose_device(devices, device, below_device)?;
        resolved.push(LeafStep::Device(category.clone()));
        return resolve(devices.get(category)?, below_device, resolved);
    }
    if let Some(forms) = variations.and_then(|v| v.plural.as_ref()) {
        let category = match below_device.first() {
            Some(LeafStep::Plural(category)) if forms.contains_key(category) => category,
            _ => "other",
        };
        resolved.push(LeafStep::Plural(category.into()));
        return resolve(forms.get(category)?, &[], resolved);
    }
    node.string_unit.as_ref()
}

fn choose_device<'a>(
    devices: &'a OrderedMap<DeviceCategory, Localization>,
    wanted: Option<&DeviceCategory>,
    rest: &[LeafStep],
) -> Option<&'a DeviceCategory> {
    use DeviceCategory::{AppleTv, AppleVision, AppleWatch, IPad, IPhone, Mac, Other};
    const BY_PRIORITY: [DeviceCategory; 7] =
        [Other, IPhone, IPad, AppleWatch, AppleTv, AppleVision, Mac];
    let present = |category: &DeviceCategory| devices.get_key_value(category).map(|(key, _)| key);
    if let Some(wanted) = wanted {
        let related = match wanted {
            IPad => Some(&IPhone),
            Mac | AppleVision => Some(&IPad),
            _ => None,
        };
        if let Some(found) = present(wanted).or_else(|| related.and_then(present)) {
            return Some(found);
        }
    } else if matches!(rest.first(), Some(LeafStep::Plural(_)))
        && let Some(plural) = BY_PRIORITY.iter().filter_map(present).find(|category| {
            devices
                .get(*category)
                .and_then(|node| node.variations.as_ref())
                .is_some_and(|variations| variations.plural.is_some())
        })
    {
        return Some(plural);
    }
    BY_PRIORITY.iter().find_map(present)
}
