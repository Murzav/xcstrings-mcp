//! Turns the selected legacy files into per-locale entries.

use std::path::Path;

use indexmap::IndexMap as OrderedMap;

use super::ParsedLocaleData;
use crate::error::XcStringsError;
use crate::service::strings_parser::{
    DiscoveredStringsFile, StringsFileType, decode_strings_content, parse_strings,
};
use crate::service::stringsdict_parser::parse_stringsdict;

#[derive(Debug)]
pub struct ParsedSources {
    pub locales: OrderedMap<String, ParsedLocaleData>,
    pub warnings: Vec<String>,
}

/// Decode and parse `files`, grouped by locale; `read` supplies their bytes.
pub fn parse_sources(
    files: &[DiscoveredStringsFile],
    mut read: impl FnMut(&Path) -> Result<Vec<u8>, XcStringsError>,
) -> Result<ParsedSources, XcStringsError> {
    let mut locales: OrderedMap<String, ParsedLocaleData> = OrderedMap::new();
    let mut warnings = Vec::new();
    for file in files {
        let raw = read(&file.path)?;
        let entry = locales
            .entry(file.locale.clone())
            .or_insert_with(|| ParsedLocaleData {
                strings: Vec::new(),
                stringsdict: Vec::new(),
            });
        match file.file_type {
            StringsFileType::Strings => {
                entry
                    .strings
                    .extend(parse_strings(&decode_strings_content(&raw)?)?);
            }
            StringsFileType::Stringsdict => {
                let content = decode_strings_content(&raw).map_err(|error| match error {
                    XcStringsError::StringsParse { message, .. } => {
                        XcStringsError::StringsdictParse(message)
                    }
                    other => other,
                })?;
                let parsed = parse_stringsdict(&content)?;
                if !parsed.skipped_keys.is_empty() {
                    warnings.push(format!(
                        "{} keys skipped (unsupported rule types): {}",
                        parsed.skipped_keys.len(),
                        parsed.skipped_keys.join(", ")
                    ));
                }
                entry.stringsdict.extend(parsed.entries);
            }
        }
    }
    Ok(ParsedSources { locales, warnings })
}
