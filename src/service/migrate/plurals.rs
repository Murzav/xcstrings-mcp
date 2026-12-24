//! Converts the plurals of one run, keeping all locales of a key comparable.
//! Translations are paired with their source by structure and substitution name.

use std::collections::{HashMap, HashSet};

use crate::error::XcStringsError;
use crate::model::xcstrings::Localization;
use crate::service::stringsdict_parser::StringsdictEntry;

use super::stringsdict::{
    ConvertedEntry, ExpansionBudget, SubstitutionNames, convert_entry, fits_plain_variations,
};

pub(super) struct PluralConverter<'a> {
    /// Keys that some locale cannot express as plain plural variations.
    substituted: HashSet<&'a str>,
    source_names: HashMap<&'a str, SubstitutionNames>,
    budget: ExpansionBudget,
}

impl<'a> PluralConverter<'a> {
    /// `entries` are the plurals of all locales.
    pub(super) fn new(entries: impl Iterator<Item = &'a StringsdictEntry>) -> Self {
        Self {
            substituted: entries
                .filter(|entry| !fits_plain_variations(entry))
                .map(|entry| entry.key.as_str())
                .collect(),
            source_names: HashMap::new(),
            budget: ExpansionBudget::new(),
        }
    }

    /// Convert a source entry. Must precede the translations of its key.
    pub(super) fn convert_source(
        &mut self,
        entry: &'a StringsdictEntry,
        locale: &str,
        warnings: &mut Vec<String>,
    ) -> Result<Localization, XcStringsError> {
        let plain_variations = !self.substituted.contains(entry.key.as_str());
        let converted = convert_entry(entry, plain_variations, None, &mut self.budget)?;
        warn_about_variables(entry, locale, &converted, warnings);
        self.source_names.insert(&entry.key, converted.names);
        Ok(converted.localization)
    }

    pub(super) fn convert_translation(
        &mut self,
        entry: &StringsdictEntry,
        locale: &str,
        warnings: &mut Vec<String>,
    ) -> Result<Localization, XcStringsError> {
        let source_names = self.source_names.get(entry.key.as_str());
        let plain_variations = !self.substituted.contains(entry.key.as_str());
        let converted = convert_entry(entry, plain_variations, source_names, &mut self.budget)?;
        warn_about_variables(entry, locale, &converted, warnings);
        Ok(converted.localization)
    }
}

fn warn_about_variables(
    entry: &StringsdictEntry,
    locale: &str,
    converted: &ConvertedEntry,
    warnings: &mut Vec<String>,
) {
    for variable in &converted.undefined_variables {
        warnings.push(format!(
            "key '{}' in locale '{locale}' refers to '{variable}', which is not a plural rule",
            entry.key
        ));
    }
    for variable in &converted.unused_variables {
        warnings.push(format!(
            "key '{}' in locale '{locale}' never uses plural variable '{variable}', left out",
            entry.key
        ));
    }
}
