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
    let mut snapshot = CatalogSnapshot::load(store, &request.catalog)?;
    if snapshot.identity != request.catalog {
        return Err(invalid("catalog identity changed"));
    }
    let guidance = GuidanceSnapshot::load(store, &request.glossary);
    let glossary = crate::service::semantic_merge::fingerprint(&serde_json::to_vec(&(
        guidance.identity.as_ref().unwrap_or(&request.glossary),
        &guidance.revision,
        guidance.status,
    ))?);
    match request.action {
        Action::Release { .. } => Err(invalid("unexpected release")),
        Action::Status { locales } => {
            let plan = plan::plan(&snapshot, &guidance, &locales, &reservations(&leases), 0)?;
            output(&plan, &leases, &locales, &glossary, &guidance)
        }
        Action::Check {
            locales,
            limit,
            offset,
            expected_report_version,
            include_advisories,
        } => super::check::run(
            &snapshot,
            &guidance,
            &glossary,
            &leases,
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
        } => claim(
            &lock,
            &mut leases,
            &snapshot,
            &guidance,
            &glossary,
            Claim {
                locales,
                limit,
                lease_seconds,
            },
        ),
        Action::Resume { batch_id } => resume(&snapshot, &guidance, &glossary, &leases, &batch_id),
        Action::Apply {
            batch_id,
            translations,
            dry_run,
        } => {
            let lease = get(&leases, &batch_id)?;
            apply::verify(&snapshot, lease, &glossary)?;
            let result = apply::submit(&mut snapshot, &guidance, lease, translations, dry_run)?;
            if !dry_run {
                return commit(
                    store,
                    &lock,
                    &mut leases,
                    &snapshot,
                    &guidance,
                    &batch_id,
                    result,
                );
            }
            Ok(result.reply)
        }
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

fn claim(
    lock: &job_state::Locked,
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
    if !(1..=10000).contains(&limit) || !(1..=86400).contains(&lease_seconds) {
        return Err(invalid(
            "limit must be 1..=10000 keys and lease_seconds 1..=86400",
        ));
    }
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
        save(lock, leases)?;
    } else if lock.bytes.is_some() && leases.is_empty() {
        save(lock, leases)?;
    }
    Ok(result)
}

fn commit(
    store: &dyn FileStore,
    lock: &job_state::Locked,
    leases: &mut Leases,
    snapshot: &CatalogSnapshot,
    guidance: &GuidanceSnapshot,
    batch_id: &str,
    mut result: apply::Submission,
) -> Result<Value, XcStringsError> {
    if result.accepted > 0 {
        job_state::write_catalog(store, snapshot, guidance)?;
        leases.remove(batch_id);
        // The catalog commit is authoritative, even if lease cleanup fails.
        if let Err(e) = save(lock, leases) {
            result.reply["lease_warning"] = json!(e.to_string());
        }
    } else if let Some(l) = leases.get_mut(batch_id) {
        l.failures = result.failures;
        save(lock, leases)?;
    }

    Ok(result.reply)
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
}
