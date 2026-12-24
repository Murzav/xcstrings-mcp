//! Carry what the sidecar knows about a key to the key's new name.
use super::{sync::applicable, versions};
use crate::{
    error::XcStringsError,
    model::{
        context::AuthoredContext,
        workflow::{SourceSnapshot, WorkflowDocument},
        xcstrings::XcStringsFile,
    },
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Whether the key itself is the source text, as Xcode treats a key without one.
pub fn key_is_source_text(file: &XcStringsFile, key: &str) -> bool {
    file.strings.get(key).is_some_and(|entry| {
        entry
            .localizations
            .as_ref()
            .and_then(|locales| locales.get(&file.source_language))
            .is_none_or(|source| source.string_unit.is_none() && source.variations.is_none())
    })
}

/// Move every record of `old` to `new`, or `None` if the document stays the same.
///
/// `before` and `after` are the catalog around the rename. Records already held
/// by `new` belong to a key that no longer exists and are replaced. They stay if
/// `old` has none, which is also the state an interrupted rename leaves behind.
pub fn rename_records(
    before: &XcStringsFile,
    after: &XcStringsFile,
    document: &WorkflowDocument,
    old: &str,
    new: &str,
) -> Result<Option<WorkflowDocument>, XcStringsError> {
    super::document::validate(document)?;
    let renamer = Renamer { old, new };
    let mut rewritten = RewrittenSources::new();
    // Clone the document because unrelated and unknown records must survive.
    let mut result = document.clone();
    let recorded = document.contexts.contains_key(old)
        || document
            .source_baseline
            .as_ref()
            .is_some_and(|baseline| baseline.sources.contains_key(old))
        || document
            .pending_review
            .iter()
            .any(|record| record.destination.key == old);
    if recorded {
        result
            .pending_review
            .retain(|record| record.destination.key != new);
        result.contexts.remove(new);
        if let Some(context) = result.contexts.remove(old) {
            result.contexts.insert(new.into(), context);
        }
        if let Some(baseline) = &mut result.source_baseline {
            baseline.sources.remove(new);
            if let Some(snapshot) = baseline.sources.remove(old) {
                baseline.sources.insert(new.into(), snapshot);
            }
        }
    }
    for (key, context) in &mut result.contexts {
        renamer.context(key, context);
    }
    if let Some(baseline) = &mut result.source_baseline {
        for (key, snapshot) in &mut baseline.sources {
            renamer.snapshot(key, snapshot, &mut rewritten)?;
        }
    }
    for record in &mut result.pending_review {
        if record.destination.key == old {
            // The fingerprint covers the key. Keep an outdated one outdated.
            let applies = applicable(before, record)?;
            record.destination.key = new.into();
            if applies && let Some(version) = versions::content_version(after, &record.destination)?
            {
                record.target_content_version = version;
            }
        }
        let key = &record.destination.key;
        if let Some(source) = &mut record.old_source {
            renamer.snapshot(key, source, &mut rewritten)?;
        }
        renamer.snapshot(key, &mut record.new_source, &mut rewritten)?;
    }
    Ok((result != *document).then_some(result))
}

/// Owner key → address of the original source → its rewritten copy.
type RewrittenSources = HashMap<String, HashMap<*const Value, Arc<Value>>>;

struct Renamer<'a> {
    old: &'a str,
    new: &'a str,
}

impl Renamer<'_> {
    /// Rewrite references to the old name in the context that `owner` holds.
    fn context(&self, owner: &str, context: &mut AuthoredContext) {
        let leaves = context.leaves.iter_mut().map(|leaf| &mut leaf.context);
        for fields in std::iter::once(&mut context.context).chain(leaves) {
            let Some(neighbors) = &mut fields.neighbors else {
                continue;
            };
            if owner != self.new && !neighbors.iter().any(|name| name == self.old) {
                continue;
            }
            for name in neighbors.iter_mut().filter(|name| *name == self.old) {
                *name = self.new.into();
            }
            // A stale reference to the new name must not become a duplicate or
            // a reference of the key to itself; both invalidate the context.
            let mut seen = HashSet::new();
            neighbors.retain(|name| name != owner && seen.insert(name.clone()));
        }
    }

    /// Records share their sources, so each distinct one is rewritten once and
    /// the result is shared in turn. `document` keeps the originals alive, which
    /// makes their addresses unique.
    fn snapshot(
        &self,
        owner: &str,
        snapshot: &mut SourceSnapshot,
        rewritten: &mut RewrittenSources,
    ) -> Result<(), XcStringsError> {
        let of_owner = rewritten.entry(owner.to_owned()).or_default();
        let original = Arc::as_ptr(&snapshot.0);
        if let Some(done) = of_owner.get(&original) {
            snapshot.0 = Arc::clone(done);
            return Ok(());
        }
        let mut value = Value::clone(&snapshot.0);
        if value["key"] == self.old {
            value["key"] = json!(self.new);
            self.spell_out_source(&mut value["source"]);
        }
        if !value["context"].is_null() {
            let mut context: AuthoredContext = serde_json::from_value(value["context"].take())?;
            self.context(owner, &mut context);
            value["context"] = serde_json::to_value(context)?;
        }
        snapshot.0 = Arc::new(versions::canonical(&value));
        of_owner.insert(original, Arc::clone(&snapshot.0));
        Ok(())
    }

    /// Without a source text the old key was the text. Record that text, or the
    /// new key would pass as the text that the translations were made from.
    fn spell_out_source(&self, source: &mut Value) {
        if source.is_null() {
            *source = json!({});
        }
        if source.get("stringUnit").is_none() && source.get("variations").is_none() {
            source["stringUnit"] = json!({"value": self.old});
        }
    }
}
