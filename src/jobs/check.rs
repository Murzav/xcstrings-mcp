//! Final draft verification. One snapshot for all requested locales, no queue export.
mod page;

use super::{
    Progress, invalid,
    plan::{self, State},
    registry::{self, Leases},
};
use crate::{
    XcStringsError,
    guidance_operation::{GuidanceReport, GuidanceSnapshot},
    model::{
        translation::{TranslationDestination, TranslationLeaf},
        workflow::SourceFreshness,
        xcstrings::{ExtractionState, StringEntry, XcStringsFile, paths::LeafStep},
    },
    service::{
        file_validator,
        workflow::{self, WorkflowView},
    },
    workflow_operation::CatalogSnapshot,
};
use page::Page;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

pub(super) struct Query {
    pub locales: Vec<String>,
    pub limit: usize,
    pub offset: usize,
    pub expected_report_version: Option<String>,
    pub include_advisories: bool,
}

#[derive(Default, Serialize)]
struct Counts {
    #[serde(flatten)]
    progress: Progress,
    failed: usize,
    empty_targets: usize,
    missing_plural_forms: usize,
    errors: usize,
    warnings: usize,
    terminology: usize,
}

impl Counts {
    fn add(&mut self, other: &Self) {
        let p = &mut self.progress;
        let q = &other.progress;
        p.total += q.total;
        p.completed += q.completed;
        p.remaining += q.remaining;
        p.pending_review += q.pending_review;
        p.reserved += q.reserved;
        p.blocked += q.blocked;
        p.stale_keys = q.stale_keys;
        self.failed += other.failed;
        self.empty_targets += other.empty_targets;
        self.missing_plural_forms += other.missing_plural_forms;
        self.errors += other.errors;
        self.warnings += other.warnings;
        self.terminology += other.terminology;
    }
}

struct Scan<'a> {
    snapshot: &'a CatalogSnapshot,
    guidance: &'a GuidanceSnapshot,
    reserved: HashSet<TranslationDestination>,
    terminology: GuidanceReport,
    page: Page,
}

pub(super) fn run(
    snapshot: &CatalogSnapshot,
    guidance: &GuidanceSnapshot,
    glossary: &str,
    leases: &Leases,
    query: Query,
) -> Result<Value, XcStringsError> {
    let reserved = registry::reservations(leases);
    plan::validate_locales(&snapshot.catalog, &query.locales, &reserved)?;
    // Assignments are immutable for each unique ID. Pruning expired leases
    // and recording failed attempts both invalidate a paginated report.
    let active: Vec<_> = leases.iter().map(|(id, l)| (id, &l.failures)).collect();
    let page = Page::new(
        &query,
        (&snapshot.identity, snapshot.revisions(), glossary, active),
    )?;
    let mut scan = Scan {
        snapshot,
        guidance,
        reserved,
        terminology: guidance.report(),
        page,
    };
    let view = snapshot.view()?;
    let mut summary = Counts::default();
    let mut by_locale = BTreeMap::new();
    let mut source_changed_keys = 0;
    let mut untracked_keys = 0;
    for (key, status) in &view.keys {
        match status.freshness {
            SourceFreshness::SourceChanged => {
                source_changed_keys += 1;
                scan.page
                    .problem(|| json!({"key":key,"code":"source_changed"}));
            }
            SourceFreshness::Untracked => untracked_keys += 1,
            SourceFreshness::Current => {}
        }
    }
    let pending_changes = scan.pending_changes(&view, &query.locales)?;
    let active_batches = leases
        .values()
        .filter(|l| {
            l.items
                .iter()
                .any(|i| i.targets.iter().any(|t| query.locales.contains(t)))
        })
        .count();
    for locale in &query.locales {
        let mut counts = scan.locale(&view.effective_catalog, locale)?;
        for d in leases
            .values()
            .flat_map(|l| &l.failures)
            .filter(|d| d.locale == *locale)
        {
            counts.failed += 1;
            scan.page
                .problem(|| json!({"code":"failed","locale":locale,"key":d.key,"path":d.path}));
        }
        summary.add(&counts);
        by_locale.insert(locale, counts);
    }
    let page = scan.page;
    let mut totals = serde_json::to_value(summary)?;
    totals["source_changed_keys"] = json!(source_changed_keys);
    totals["untracked_keys"] = json!(untracked_keys);
    totals["pending_source_changes"] = json!(pending_changes);
    totals["active_batches"] = json!(active_batches);
    Ok(json!({
        "summary":totals,"by_locale":by_locale,"tracking":view.tracking,
        "glossary_status":scan.terminology.status,"glossary_error":scan.terminology.unavailable,
        "problems":page.rows,"total_problems":page.total,"offset":query.offset,
        "next_offset":page.next_offset(),"report_version":page.version,
    }))
}

impl Scan<'_> {
    fn pending_changes(
        &mut self,
        view: &WorkflowView<'_>,
        locales: &[String],
    ) -> Result<usize, XcStringsError> {
        let mut count = 0;
        for record in &self.snapshot.workflow.pending_review {
            let d = &record.destination;
            let Some(status) = view.keys.get(&d.key) else {
                continue;
            };
            if !locales.contains(&d.locale) || status.freshness == SourceFreshness::SourceChanged {
                continue;
            }
            // The checkpoint may already be current while an older draft still
            // refers to the previous source. Ignore replaced or approved text.
            if record
                .old_source
                .as_ref()
                .is_some_and(|old| old != &status.current)
                && workflow::pending_applies(&self.snapshot.catalog, record)?
            {
                count += 1;
                self.page.problem(|| json!({
                    "code": "pending_source_changed", "key": d.key, "locale": d.locale, "path": d.path
                }));
            }
        }
        Ok(count)
    }

    fn locale(&mut self, file: &XcStringsFile, locale: &str) -> Result<Counts, XcStringsError> {
        let mut counts = Counts::default();
        for (key, entry) in &file.strings {
            let source = plan::localization(entry, &file.source_language);
            if !plan::eligible(key, entry, source) {
                continue;
            }
            if entry.extraction_state == Some(ExtractionState::Stale) {
                counts.progress.stale_keys += 1;
            }
            self.target(file, key, entry, locale, &mut counts)?;
        }
        let p = &mut counts.progress;
        p.total = p.completed + p.remaining + p.blocked;
        Ok(counts)
    }

    fn target(
        &mut self,
        file: &XcStringsFile,
        key: &str,
        entry: &StringEntry,
        locale: &str,
        counts: &mut Counts,
    ) -> Result<(), XcStringsError> {
        let source = plan::localization(entry, &file.source_language);
        let target = plan::localization(entry, locale);
        let invalid = source.and_then(plan::source_issue);
        let report =
            plan::assess_target(key, entry, &file.source_language, source, locale, target)?;
        if let Some((path, detail)) =
            plan::blocker(&report, invalid.as_ref(), source, target, locale)
        {
            let count = report.leaves.len().max(1);
            counts.progress.blocked += count;
            self.page.problem(|| {
                let mut row = json!({
                    "code": "blocked", "key": key, "locale": locale,
                    "path": path, "detail": detail, "count": count
                });
                if invalid.is_some() {
                    row["source_locale"] = json!(file.source_language);
                }
                row
            });
            return Ok(());
        }
        // Planning may project away an empty root which a future write would
        // remove. Inspect the on-disk conflict even if all forms are filled.
        if let Some(node) = target.filter(|t| t.string_unit.is_some() && t.variations.is_some())
            && let Some(diagnostic) = crate::model::xcstrings::paths::collect_leaves(node)
                .diagnostics
                .first()
        {
            counts.errors += 1;
            self.page.problem(|| {
                json!({
                    "code": diagnostic.code, "key": key, "locale": locale,
                    "path": diagnostic.path, "detail": diagnostic.detail
                })
            });
        }
        let simple = source.is_some_and(|s| plan::simple_other(s, locale));
        for path in file_validator::missing_paths(source, target, locale, &report.leaves, simple) {
            counts.errors += 1;
            if plural(&path) {
                counts.missing_plural_forms += 1;
            }
            self.page.problem(
                || json!({"code":"missing_source_path","key":key,"locale":locale,"path":path}),
            );
        }
        for leaf in &report.leaves {
            self.leaf(file, key, locale, leaf, counts);
        }
        Ok(())
    }

    fn leaf(
        &mut self,
        file: &XcStringsFile,
        key: &str,
        locale: &str,
        leaf: &TranslationLeaf,
        counts: &mut Counts,
    ) {
        let state = plan::state(key, locale, leaf, &self.reserved);
        state.count(&mut counts.progress);
        let row = |code: &str| {
            json!({
                "code": code, "key": key, "locale": locale, "path": leaf.path,
                "source": leaf.source_text, "value": leaf.value
            })
        };
        match state {
            State::Blocked => {
                self.page.problem(|| {
                    let mut problem = row("blocked");
                    problem["detail"] = json!(plan::STATE_BLOCKER);
                    problem
                });
                return;
            }
            State::Missing | State::Reserved => {
                let form = plural(&leaf.path);
                counts.missing_plural_forms += usize::from(form);
                self.page.problem(|| {
                    let mut problem = row(if form {
                        "missing_plural_form"
                    } else {
                        "missing"
                    });
                    problem["reserved"] = json!(state == State::Reserved);
                    problem
                });
                return;
            }
            State::Ready | State::Draft => {}
        }
        if !leaf.source_text.trim().is_empty()
            && leaf.value.as_deref().is_none_or(|v| v.trim().is_empty())
        {
            counts.empty_targets += 1;
            self.page.problem(|| row("empty_target"));
            return;
        }
        let (errors, warnings) = file_validator::validate_leaf(file, key, locale, leaf);
        counts.errors += errors.len();
        counts.warnings += warnings.len();
        for error in errors {
            self.page.problem(|| {
                let mut p = row(&error.issue_type);
                p["detail"] = json!(error.message);
                p
            });
        }
        for warning in warnings {
            self.page.advisory(|| {
                let mut p = row(&warning.issue_type);
                p["detail"] = json!(warning.message);
                p["advisory"] = json!(true);
                p
            });
        }
        self.guidance.check_leaf(
            file,
            &self.snapshot.workflow.contexts,
            key,
            locale,
            leaf,
            &mut self.terminology,
        );
        counts.terminology += self.terminology.issues.len();
        for issue in self.terminology.issues.drain(..) {
            self.page.advisory(|| {
                let mut p = json!(issue);
                p["source"] = json!(leaf.source_text);
                p["value"] = json!(leaf.value);
                p["advisory"] = json!(true);
                p
            });
        }
    }
}

fn plural(path: &[LeafStep]) -> bool {
    path.iter().any(|step| matches!(step, LeafStep::Plural(_)))
}
