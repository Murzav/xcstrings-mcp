use super::{Action, Item, Plan, Request, apply, invalid, plan};
use crate::{
    FileStore, XcStringsError, guidance_operation::GuidanceSnapshot, io::job_state,
    model::translation::TranslationDestination, workflow_operation::CatalogSnapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lease {
    pub expires_at: u64,
    pub items: Vec<Item>,
    pub guards: Vec<apply::Guard>,
    pub locales: Vec<String>,
    pub glossary: String,
    pub failures: Vec<TranslationDestination>,
}
pub(super) type Leases = BTreeMap<String, Lease>;

fn summary(leases: &Leases, locales: &[String], glossary: Option<&str>) -> Value {
    let mut batches = Vec::new();
    for (id, lease) in leases {
        if !locales.is_empty()
            && !lease
                .items
                .iter()
                .any(|item| item.targets.iter().any(|target| locales.contains(target)))
        {
            continue;
        }
        batches.push(json!({
            "batch_id":id, "expires_at":lease.expires_at, "locales":lease.locales,
            "items":lease.items.len(), "failed":lease.failures.len(),
            "same_glossary":glossary.map(|current|current==lease.glossary),
        }));
    }
    Value::Array(batches)
}

fn prune(leases: &mut Leases, now: u64) {
    leases.retain(|_, lease| lease.expires_at > now);
}

fn output(
    plan: &Plan,
    leases: &Leases,
    locales: &[String],
    glossary: &str,
    guidance: &GuidanceSnapshot,
) -> Result<Value, XcStringsError> {
    let mut progress = serde_json::to_value(&plan.progress)?;
    progress["failed"] = json!(
        leases
            .values()
            .flat_map(|l| &l.failures)
            .filter(|d| locales.contains(&d.locale))
            .count()
    );
    Ok(json!({
        "progress":progress, "diagnostics":plan.diagnostics,
        "active_batches":summary(leases,locales,Some(glossary)),
        "glossary_status":guidance.status,"glossary_error":guidance.unavailable,
    }))
}

pub(super) fn reservations(leases: &Leases) -> HashSet<TranslationDestination> {
    leases
        .values()
        .flat_map(|l| &l.items)
        .flat_map(|i| {
            i.targets.iter().map(|locale| TranslationDestination {
                key: i.key.clone(),
                locale: locale.clone(),
                path: i.path.clone(),
            })
        })
        .collect()
}

fn get<'a>(leases: &'a Leases, id: &str) -> Result<&'a Lease, XcStringsError> {
    leases.get(id).ok_or_else(||invalid("unknown, expired or already committed batch; check translation status and claim remaining work"))
}

fn save(lock: &job_state::Locked, leases: &Leases) -> Result<(), XcStringsError> {
    lock.save(&serde_json::to_string(leases)?)
}

pub(super) fn run(store: &dyn FileStore, request: Request) -> Result<Value, XcStringsError> {
    let lock = job_state::Locked::load(&request.catalog)?;
    let mut leases: Leases = match &lock.bytes {
        Some(bytes) => serde_json::from_slice(bytes)?,
        None => Leases::new(),
    };
    prune(&mut leases, job_state::now()?);
    // Always permit recovery after the catalog changed, even if it no longer parses.
    if matches!(&request.action,Action::Status{locales} if locales.is_empty()) {
        return Ok(json!({"active_batches":summary(&leases,&[],None)}));
    }
    if let Action::Release { batch_id } = &request.action {
        get(&leases, batch_id)?;
        leases.remove(batch_id);
        save(&lock, &leases)?;
        return Ok(json!({"released":true,"batch_id":batch_id}));
    }
    let snapshot = CatalogSnapshot::load(store, &request.catalog)?;
    if snapshot.identity != request.catalog {
        return Err(invalid("catalog identity changed"));
    }
    let guidance = GuidanceSnapshot::load(store, &request.glossary);
    let glossary = crate::service::semantic_merge::fingerprint(&serde_json::to_vec(&(
        guidance.identity.as_ref().unwrap_or(&request.glossary),
        &guidance.revision,
        guidance.status,
    ))?);
    Job {
        store,
        lock,
        leases,
        snapshot,
        guidance,
        glossary,
    }
    .dispatch(request.action)
}

// Keep the registry lock and the verified input snapshots together throughout
// the operation. Neither validation nor reservation needs another disk read.
struct Job<'a> {
    store: &'a dyn FileStore,
    lock: job_state::Locked,
    leases: Leases,
    snapshot: CatalogSnapshot,
    guidance: GuidanceSnapshot,
    glossary: String,
}

impl Job<'_> {
    fn dispatch(mut self, action: Action) -> Result<Value, XcStringsError> {
        match action {
            Action::Release { .. } => Err(invalid("unexpected release")),
            Action::Status { locales } => {
                let plan = plan::plan(
                    &self.snapshot,
                    &self.guidance,
                    &locales,
                    &reservations(&self.leases),
                    0,
                )?;
                output(
                    &plan,
                    &self.leases,
                    &locales,
                    &self.glossary,
                    &self.guidance,
                )
            }
            Action::Check {
                locales,
                limit,
                offset,
                expected_report_version,
                include_advisories,
            } => super::check::run(
                &self.snapshot,
                &self.guidance,
                &self.glossary,
                &self.leases,
                super::check::Query {
                    locales,
                    limit,
                    offset,
                    expected_report_version,
                    include_advisories,
                },
            ),
            Action::Claim {
                locales,
                limit,
                lease_seconds,
            } => {
                let claim = Claim {
                    locales,
                    limit,
                    lease_seconds,
                };
                claim.validate()?;
                let reply = reserve(
                    &mut self.leases,
                    &self.snapshot,
                    &self.guidance,
                    &self.glossary,
                    claim,
                )?;
                if !reply["batch_id"].is_null()
                    || (self.lock.bytes.is_some() && self.leases.is_empty())
                {
                    save(&self.lock, &self.leases)?;
                }
                Ok(reply)
            }
            Action::Advance {
                batch_id,
                translations,
                next_batch,
            } => self.submit(&batch_id, translations, false, Some(next_batch)),
            Action::Resume { batch_id } => resume(
                &self.snapshot,
                &self.guidance,
                &self.glossary,
                &self.leases,
                &batch_id,
            ),
            Action::Apply {
                batch_id,
                translations,
                dry_run,
            } => self.submit(&batch_id, translations, dry_run, None),
        }
    }

    fn submit(
        mut self,
        batch_id: &str,
        translations: Vec<super::Row>,
        dry_run: bool,
        next_batch: Option<super::NextBatch>,
    ) -> Result<Value, XcStringsError> {
        let lease = get(&self.leases, batch_id)?;
        let claim = next_batch.as_ref().map(|options| Claim {
            // Inherit the full scope, even when current rows have mixed targets.
            locales: lease.locales.clone(),
            limit: options.limit.unwrap_or(40),
            lease_seconds: options.lease_seconds.unwrap_or(1800),
        });
        if let Some(claim) = &claim {
            claim.validate()?;
        }
        apply::verify(&self.snapshot, lease, &self.glossary)?;
        // Preview stages only in memory. Persist that exact snapshot, without reapplying rows.
        let mut staged = apply::submit(
            &mut self.snapshot,
            &self.guidance,
            lease,
            translations,
            dry_run || claim.is_some(),
        )?;
        if dry_run {
            return Ok(staged.reply);
        }
        if let Some(options) = next_batch {
            staged.reply["committed"] = json!(false);
            if staged.accepted > 0 && staged.has_advisories && !options.defer_advisories {
                staged.reply["review_required"] = json!(true);
                return Ok(staged.reply);
            }
        }
        self.commit(batch_id, staged, claim)
    }

    fn commit(
        mut self,
        batch_id: &str,
        mut staged: apply::Submission,
        claim: Option<Claim>,
    ) -> Result<Value, XcStringsError> {
        if staged.accepted == 0 {
            if let Some(lease) = self.leases.get_mut(batch_id) {
                lease.failures = staged.failures;
                save(&self.lock, &self.leases)?;
            }
            return Ok(staged.reply);
        }
        job_state::write_catalog(self.store, &self.snapshot, &self.guidance)?;
        self.leases.remove(batch_id);
        if let Some(claim) = claim {
            let next = reserve(
                &mut self.leases,
                &self.snapshot,
                &self.guidance,
                &self.glossary,
                claim,
            );
            return Ok(finish_advance(
                staged.reply,
                next,
                save(&self.lock, &self.leases),
            ));
        }
        if let Err(e) = save(&self.lock, &self.leases) {
            staged.reply["lease_warning"] = json!(e.to_string());
        }
        Ok(staged.reply)
    }
}

fn resume(
    snapshot: &CatalogSnapshot,
    guidance: &GuidanceSnapshot,
    glossary: &str,
    leases: &Leases,
    batch_id: &str,
) -> Result<Value, XcStringsError> {
    let lease = get(leases, batch_id)?;
    apply::verify(snapshot, lease, glossary)?;
    let plan = plan::plan(snapshot, guidance, &lease.locales, &reservations(leases), 0)?;
    let mut result = output(&plan, leases, &lease.locales, glossary, guidance)?;
    result["items"] = serde_json::to_value(&lease.items)?;
    result["batch_id"] = json!(batch_id);
    result["expires_at"] = json!(lease.expires_at);
    Ok(result)
}

struct Claim {
    locales: Vec<String>,
    limit: usize,
    lease_seconds: u64,
}

impl Claim {
    fn validate(&self) -> Result<(), XcStringsError> {
        if !(1..=10000).contains(&self.limit) || !(1..=86400).contains(&self.lease_seconds) {
            return Err(invalid(
                "limit must be 1..=10000 keys and lease_seconds 1..=86400",
            ));
        }
        Ok(())
    }
}

// Catalog writes are authoritative. Never advertise an unsaved reservation or
// turn a post-write failure into an apparent failure of the original submission.
fn finish_advance(
    mut receipt: Value,
    next: Result<Value, XcStringsError>,
    saved: Result<(), XcStringsError>,
) -> Value {
    receipt["committed"] = json!(true);
    receipt["dry_run"] = json!(false);
    if let Err(error) = &saved {
        receipt["lease_warning"] = json!(error.to_string());
    }
    match next {
        Err(error) => receipt["next_error"] = json!(error.to_string()),
        Ok(batch) if saved.is_ok() => receipt["next_batch"] = batch,
        Ok(_) => {}
    }
    receipt
}

fn reserve(
    leases: &mut Leases,
    snapshot: &CatalogSnapshot,
    guidance: &GuidanceSnapshot,
    glossary: &str,
    Claim {
        locales,
        limit,
        lease_seconds,
    }: Claim,
) -> Result<Value, XcStringsError> {
    let mut plan = plan::plan(snapshot, guidance, &locales, &reservations(leases), limit)?;
    let mut result = output(&plan, leases, &locales, glossary, guidance)?;
    result["batch_id"] = Value::Null;
    result["items"] = json!([]);
    if !plan.items.is_empty() {
        let id = job_state::id()?;
        let guards = apply::capture(snapshot, &plan.items)?;
        let expires_at = job_state::now()? + lease_seconds;
        let count: usize = plan.items.iter().map(|i| i.targets.len()).sum();
        result["batch_id"] = json!(id);
        result["items"] = serde_json::to_value(&plan.items)?;
        result["expires_at"] = json!(expires_at);
        result["progress"]["reserved"] = json!(plan.progress.reserved + count);
        leases.insert(
            id,
            Lease {
                items: std::mem::take(&mut plan.items),
                expires_at,
                guards,
                locales: locales.clone(),
                glossary: glossary.to_owned(),
                failures: vec![],
            },
        );
        result["active_batches"] = summary(leases, &locales, Some(glossary));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reservations_expire_at_the_deadline() {
        let lease = |expires_at| Lease {
            expires_at,
            items: vec![],
            guards: vec![],
            locales: vec![],
            glossary: String::new(),
            failures: vec![],
        };
        let mut leases = Leases::from([
            ("before".to_string(), lease(19)),
            ("on".to_string(), lease(20)),
            ("after".to_string(), lease(21)),
        ]);
        prune(&mut leases, 20);
        assert_eq!(leases.into_keys().collect::<Vec<_>>(), ["after"]);
    }
    #[test]
    fn post_commit_claim_failure_preserves_the_receipt() {
        let reply = finish_advance(
            json!({"accepted":3,"dry_run":true}),
            Err(invalid("claim failed")),
            Ok(()),
        );
        assert_eq!(
            reply,
            json!({
                "accepted":3, "committed":true, "dry_run":false,
                "next_error":"invalid format: claim failed"
            })
        );
    }

    #[test]
    fn post_commit_save_failure_never_advertises_a_phantom_lease() {
        let reply = finish_advance(
            json!({"accepted":1,"dry_run":true}),
            Ok(json!({"batch_id":"not-persisted","items":[{"key":"B"}]})),
            Err(invalid("lease store full")),
        );
        assert_eq!(
            reply,
            json!({
                "accepted":1, "committed":true, "dry_run":false,
                "lease_warning":"invalid format: lease store full"
            })
        );
    }
}
