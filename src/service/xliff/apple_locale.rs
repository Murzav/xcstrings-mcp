//! Match the languages an XLIFF file names to those of the catalog.
use crate::{error::XcStringsError, model::xcstrings::XcStringsFile};
use language_tags::LanguageTag;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceMatch {
    Same,
    /// `en-US` for `en`: usable only while every source text agrees.
    OtherRegion,
    Different,
}

pub(super) fn match_source(catalog: &str, incoming: &str) -> SourceMatch {
    if catalog.eq_ignore_ascii_case(incoming) {
        return SourceMatch::Same;
    }
    let (Ok(left), Ok(right)) = (LanguageTag::parse(catalog), LanguageTag::parse(incoming)) else {
        return SourceMatch::Different;
    };
    let without_region = |tag: &LanguageTag| {
        [
            tag.primary_language(),
            tag.extended_language().unwrap_or_default(),
            tag.script().unwrap_or_default(),
            tag.variant().unwrap_or_default(),
            tag.extension().unwrap_or_default(),
            tag.private_use().unwrap_or_default(),
        ]
        .map(str::to_ascii_lowercase)
    };
    if without_region(&left) == without_region(&right) {
        SourceMatch::OtherRegion
    } else {
        SourceMatch::Different
    }
}

/// Language tags ignore case, catalog keys do not: use the spelling the catalog
/// already has, so `pt-br` updates `pt-BR` and does not add a second locale.
pub(super) fn catalog_locale(
    file: &XcStringsFile,
    incoming: &str,
) -> Result<String, XcStringsError> {
    let spellings: BTreeSet<&str> = file
        .strings
        .values()
        .filter_map(|entry| entry.localizations.as_ref())
        .flat_map(|locales| locales.keys())
        .map(String::as_str)
        .chain([file.source_language.as_str()])
        .filter(|locale| locale.eq_ignore_ascii_case(incoming))
        .collect();
    if spellings.contains(incoming) || spellings.is_empty() {
        return Ok(incoming.into());
    }
    let mut spellings = spellings.into_iter();
    match (spellings.next(), spellings.next()) {
        (Some(only), None) => Ok(only.into()),
        _ => Err(XcStringsError::XliffParse(format!(
            "target-language '{incoming}' matches several catalog locales that differ only by case"
        ))),
    }
}
