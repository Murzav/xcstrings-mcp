use std::collections::{BTreeMap, BTreeSet};

use crate::model::xcstrings::{
    Localization,
    paths::{LeafStep, collect_leaves},
    references::substitution_references,
};

/// Named substitutions belong to the localization root, including references in
/// device leaves and in the forms of other substitutions. Preserve all metadata
/// and reject edits that disconnect it or that the compiler refuses.
pub(crate) fn validate_substitution_references(root: &Localization) -> Result<(), String> {
    // Names each substitution uses; the parent string is `None`.
    let mut references: BTreeMap<Option<String>, BTreeSet<String>> = BTreeMap::new();
    for leaf in collect_leaves(root).leaves {
        let owner = leaf.path.iter().find_map(|step| match step {
            LeafStep::Substitution(name) => Some(name.clone()),
            _ => None,
        });
        for reference in substitution_references(&leaf.unit.value)? {
            let sub = root
                .substitutions
                .as_ref()
                .and_then(|subs| subs.get(&reference.name))
                .ok_or_else(|| format!("undefined root substitution '{}'", reference.name))?;
            let position = sub
                .arg_num
                .filter(|position| *position > 0)
                .ok_or_else(|| {
                    format!("substitution '{}' requires a valid argNum", reference.name)
                })?;
            if reference.position.is_some_and(|actual| actual != position) {
                return Err(format!(
                    "substitution '{}' reference position disagrees with argNum",
                    reference.name
                ));
            }
            references
                .entry(owner.clone())
                .or_default()
                .insert(reference.name);
        }
    }
    let Some(substitutions) = &root.substitutions else {
        return Ok(());
    };
    reject_cycles(&references)?;
    let mut used = BTreeSet::new();
    let mut pending = vec![None];
    while let Some(owner) = pending.pop() {
        for name in references.get(&owner).into_iter().flatten() {
            if used.insert(name) {
                pending.push(Some(name.clone()));
            }
        }
    }
    if let Some(name) = substitutions.keys().find(|name| !used.contains(*name)) {
        return Err(format!(
            "substitution '{name}' has no reference in a parent stringUnit"
        ));
    }
    Ok(())
}

/// Remove substitutions nobody uses until none are left; a rest is a cycle.
fn reject_cycles(references: &BTreeMap<Option<String>, BTreeSet<String>>) -> Result<(), String> {
    let mut users: BTreeMap<&str, usize> = BTreeMap::new();
    for (owner, names) in references {
        let Some(owner) = owner else { continue };
        users.entry(owner).or_default();
        for name in names {
            *users.entry(name).or_default() += 1;
        }
    }
    let mut unused: Vec<&str> = users
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(name, _)| *name)
        .collect();
    while let Some(owner) = unused.pop() {
        users.remove(owner);
        for name in references.get(&Some(owner.into())).into_iter().flatten() {
            if let Some(count) = users.get_mut(name.as_str()) {
                *count -= 1;
                if *count == 0 {
                    unused.push(name);
                }
            }
        }
    }
    users.keys().next().map_or(Ok(()), |name| {
        Err(format!(
            "substitution '{name}' is part of a reference cycle, which never ends"
        ))
    })
}
