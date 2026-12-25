//! Check the requests for one key and language together: a text around a
//! substitution and the forms of it share their arguments.

use std::collections::{BTreeMap, HashSet};

use super::{PlannedRequest, mutation, reject, sources::compare_with_source};
use crate::model::translation::{CompletedTranslation, RejectedTranslation};
use crate::model::xcstrings::{
    Localization, XcStringsFile,
    paths::{LeafPath, LeafStep, collect_leaves},
};
use crate::service::validator::{TranslationValidationReport, append_comparison};

/// What the requests would do to the key.
struct Outcome {
    /// Per request, in the given order, what its own texts look like.
    reports: Vec<TranslationValidationReport>,
    /// Error of a text that is not part of the requests, and was fine before.
    broken: Option<String>,
}

impl Outcome {
    fn acceptable(&self) -> bool {
        self.broken.is_none() && self.reports.iter().all(|one| one.rejected.is_empty())
    }
}

/// Judge plans that passed the shape check. Reports come with the plan's index.
pub(crate) fn check(
    file: &XcStringsFile,
    requests: &[CompletedTranslation],
    plans: Vec<PlannedRequest>,
) -> Vec<(usize, TranslationValidationReport)> {
    let mut groups: BTreeMap<(&str, &str), Vec<&PlannedRequest>> = BTreeMap::new();
    for plan in &plans {
        let request = &requests[plan.index];
        let group = groups.entry((&request.key, &request.locale));
        group.or_default().push(plan);
    }
    let mut result = Vec::with_capacity(plans.len());
    for group in groups.into_values() {
        result.extend(check_key(file, requests, group));
    }
    result.sort_by_key(|(index, _)| *index);
    result
}

/// Accept all, or else as many as work without the others.
fn check_key(
    file: &XcStringsFile,
    requests: &[CompletedTranslation],
    mut open: Vec<&PlannedRequest>,
) -> Vec<(usize, TranslationValidationReport)> {
    let indexed = |plans: &[&PlannedRequest], reports: Vec<TranslationValidationReport>| {
        let indexes: Vec<_> = plans.iter().map(|plan| plan.index).collect();
        indexes.into_iter().zip(reports).collect::<Vec<_>>()
    };
    let together = outcome(file, requests, &open);
    if together.acceptable() {
        return indexed(&open, together.reports);
    }
    let mut accepted: Vec<&PlannedRequest> = Vec::new();
    let mut refused;
    loop {
        refused = Vec::new();
        let before = accepted.len();
        for plan in std::mem::take(&mut open) {
            accepted.push(plan);
            let mut attempt = outcome(file, requests, &accepted);
            if attempt.acceptable() {
                continue;
            }
            accepted.pop();
            open.push(plan);
            let mut report = attempt.reports.pop().unwrap_or_default();
            if report.rejected.is_empty() {
                let spoiled = attempt.reports.iter().flat_map(|one| &one.rejected).next();
                let reason = attempt
                    .broken
                    .or_else(|| spoiled.map(|one| one.reason.clone()))
                    .unwrap_or_default();
                report
                    .rejected
                    .push(spoils_another(&requests[plan.index], &reason));
            }
            refused.push((plan.index, report));
        }
        if open.is_empty() || accepted.len() == before {
            break;
        }
    }
    let mut result = indexed(&accepted, outcome(file, requests, &accepted).reports);
    result.extend(refused);
    result
}

fn spoils_another(request: &CompletedTranslation, reason: &str) -> RejectedTranslation {
    let reason = format!(
        "this would make another text of this key wrong; submit both in one call: {reason}"
    );
    reject(request, "invalid_translation", reason)
}

fn outcome(
    file: &XcStringsFile,
    requests: &[CompletedTranslation],
    plans: &[&PlannedRequest],
) -> Outcome {
    let mut reports: Vec<_> = plans
        .iter()
        .map(|_| TranslationValidationReport::default())
        .collect();
    let (Some(first), Some(last)) = (plans.first(), plans.last()) else {
        return Outcome {
            reports,
            broken: None,
        };
    };
    let request = &requests[first.index];
    let leaves: Vec<_> = plans.iter().flat_map(|plan| plan.leaves.clone()).collect();
    let entry = match mutation::prepare_entry(file, &leaves) {
        Ok(Some((_, entry))) => entry,
        Ok(None) => {
            return Outcome {
                reports,
                broken: None,
            };
        }
        Err(reason) => {
            // Each request fits the key on its own, so the last one does not fit
            // the others.
            let refused = reject(&requests[last.index], "invalid_path", reason);
            if let Some(report) = reports.last_mut() {
                report.rejected.push(refused);
            }
            return Outcome {
                reports,
                broken: None,
            };
        }
    };
    let (source, current) = localizations(file, &request.key, &request.locale);
    let after = entry
        .localizations
        .as_ref()
        .and_then(|texts| texts.get(&request.locale));
    for (plan, report) in plans.iter().zip(&mut reports) {
        for (destination, value) in &plan.leaves {
            // An explicit blank is an intentional Apple translation, not an absent target.
            if value.is_empty() {
                continue;
            }
            let path = &destination.path;
            let comparison = compare_with_source(source, current, after, &request.key, path, value);
            append_comparison(report, &requests[plan.index], path, comparison);
        }
    }
    let written = leaves.iter().map(|(destination, _)| &destination.path);
    let broken = after
        .and_then(|after| newly_broken(source, current, after, &request.key, &written.collect()));
    Outcome {
        reports,
        broken: broken.map(|(_, reason)| reason),
    }
}

pub(crate) fn localizations<'a>(
    file: &'a XcStringsFile,
    key: &str,
    locale: &str,
) -> (Option<&'a Localization>, Option<&'a Localization>) {
    let texts = file
        .strings
        .get(key)
        .and_then(|entry| entry.localizations.as_ref());
    (
        texts.and_then(|texts| texts.get(&file.source_language)),
        texts.and_then(|texts| texts.get(locale)),
    )
}

/// The first text outside `written` that has format errors in `after`, but had
/// none in `current`.
pub(crate) fn newly_broken(
    source: Option<&Localization>,
    current: Option<&Localization>,
    after: &Localization,
    key: &str,
    written: &HashSet<&LeafPath>,
) -> Option<(LeafPath, String)> {
    let error = |target: &Localization, path: &[LeafStep], value: &str| {
        let comparison = compare_with_source(source, Some(target), Some(target), key, path, value);
        comparison.errors.into_iter().next()
    };
    collect_leaves(after).leaves.into_iter().find_map(|leaf| {
        let value = leaf.unit.value.as_str();
        if value.is_empty() || written.contains(&leaf.path) {
            return None;
        }
        let issue = error(after, &leaf.path, value)?;
        let wrong_before =
            current.is_some_and(|current| error(current, &leaf.path, value).is_some());
        let place = serde_json::to_string(&leaf.path).unwrap_or_default();
        (!wrong_before).then(|| (leaf.path, format!("{} (path: {place})", issue.message)))
    })
}
