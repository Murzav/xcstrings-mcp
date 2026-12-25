//! Check the requests for one key and language together: a text around a
//! substitution and the forms of it share their arguments.

use std::collections::{BTreeMap, HashSet};

use super::{PlannedRequest, mutation, reject, sources::compare_with_source};
use crate::model::translation::CompletedTranslation;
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
    /// Why the texts do not fit into the key at all.
    misfit: Option<String>,
}

impl Outcome {
    fn acceptable(&self) -> bool {
        self.weight() == 0
    }

    /// How far the texts are from being acceptable.
    fn weight(&self) -> usize {
        if self.misfit.is_some() {
            return usize::MAX;
        }
        let own: usize = self.reports.iter().map(|one| one.rejected.len()).sum();
        own + usize::from(self.broken.is_some())
    }

    /// The report of the last request, which made an acceptable set unacceptable.
    fn refusal(mut self, request: &CompletedTranslation) -> TranslationValidationReport {
        let mut report = self.reports.pop().unwrap_or_default();
        if let Some(reason) = self.misfit {
            let code = if reason.contains("substitution metadata") {
                "missing_substitution_metadata"
            } else {
                "invalid_path"
            };
            report.rejected = vec![reject(request, code, reason)];
        } else if report.rejected.is_empty() {
            let others = self.reports.into_iter().flat_map(|one| one.rejected);
            let reason = self
                .broken
                .or_else(|| others.map(|one| one.reason).next())
                .unwrap_or_default();
            let reason = format!(
                "this would make another text of this key wrong; change both in the same call: \
                 {reason}"
            );
            report
                .rejected
                .push(reject(request, "invalid_translation", reason));
        }
        report
    }
}

/// Judge each key as it will be. Reports come with the plan's index.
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

/// Accept all, or else as many as work without the others. The answer does not
/// depend on the order of the requests.
fn check_key(
    file: &XcStringsFile,
    requests: &[CompletedTranslation],
    mut accepted: Vec<&PlannedRequest>,
) -> Vec<(usize, TranslationValidationReport)> {
    accepted.sort_by_cached_key(|plan| {
        let first = plan
            .leaves
            .first()
            .map(|(destination, _)| &destination.path);
        (
            serde_json::to_string(&first).unwrap_or_default(),
            plan.index,
        )
    });
    let judge = |plans: &[&PlannedRequest]| outcome(file, requests, plans);
    let mut state = judge(&accepted);
    let mut open = Vec::new();
    while !state.acceptable() {
        let suspects = suspects(&state);
        let (remaining, removed, next) = without_worst(&accepted, &suspects, &judge);
        accepted = remaining;
        open.extend(removed);
        state = next;
    }
    // What was wrong only together with others may fit now.
    let mut refused = Vec::new();
    let mut progress = !open.is_empty();
    while progress {
        progress = false;
        refused.clear();
        for plan in std::mem::take(&mut open) {
            accepted.push(plan);
            let attempt = judge(&accepted);
            if attempt.acceptable() {
                state = attempt;
                progress = true;
            } else {
                accepted.pop();
                refused.push((plan.index, attempt.refusal(&requests[plan.index])));
                open.push(plan);
            }
        }
        progress &= !open.is_empty();
    }
    let indexes = accepted.iter().map(|plan| plan.index);
    let mut result: Vec<_> = indexes.zip(state.reports).collect();
    result.extend(refused);
    result
}

/// Positions of the requests with errors of their own, or of all.
fn suspects(state: &Outcome) -> Vec<usize> {
    let reports = state.reports.iter().enumerate();
    let wrong: Vec<_> = reports
        .filter(|(_, report)| !report.rejected.is_empty())
        .map(|(position, _)| position)
        .collect();
    if wrong.is_empty() {
        (0..state.reports.len()).collect()
    } else {
        wrong
    }
}

/// Take out the one suspect that helps most, or all of them if only that helps.
fn without_worst<'p>(
    plans: &[&'p PlannedRequest],
    suspects: &[usize],
    judge: &impl Fn(&[&PlannedRequest]) -> Outcome,
) -> (Vec<&'p PlannedRequest>, Vec<&'p PlannedRequest>, Outcome) {
    let split = |out: &[usize]| {
        let (removed, remaining): (Vec<_>, Vec<_>) = plans
            .iter()
            .enumerate()
            .partition(|(position, _)| out.contains(position));
        let plans = |part: Vec<(usize, &&'p PlannedRequest)>| -> Vec<&'p PlannedRequest> {
            part.into_iter().map(|(_, plan)| *plan).collect()
        };
        (plans(remaining), plans(removed))
    };
    let attempt = |out: &[usize]| {
        let (remaining, removed) = split(out);
        let state = judge(&remaining);
        (remaining, removed, state)
    };
    let mut best = attempt(suspects);
    // Taking out all of them is the last resort, unless nothing else is acceptable.
    let fallback = !best.2.acceptable();
    for suspect in suspects {
        let one = attempt(&[*suspect]);
        if one.2.acceptable() {
            return one;
        }
        if fallback && (best.1.len() > 1 || one.2.weight() < best.2.weight()) {
            best = one;
        }
    }
    best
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
    let failed = |reports, misfit| Outcome {
        reports,
        broken: None,
        misfit,
    };
    let Some(first) = plans.first() else {
        return failed(reports, None);
    };
    let request = &requests[first.index];
    let leaves: Vec<_> = plans.iter().flat_map(|plan| plan.leaves.clone()).collect();
    let entry = match mutation::prepare_entry(file, &leaves) {
        Ok(Some((_, entry))) => entry,
        Ok(None) => return failed(reports, None),
        Err(reason) => return failed(reports, Some(reason)),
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
        misfit: None,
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
