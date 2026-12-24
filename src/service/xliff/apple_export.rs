use super::{
    apple_id, apple_locale::catalog_locale, apple_source::export_source_text, apple_substitutions,
};
use crate::{
    error::XcStringsError,
    model::{
        plural::plural_categories,
        xcstrings::{
            Localization, StringEntry, TranslationState, XcStringsFile,
            paths::{LeafPath, LeafStep, collect_leaves, find_leaf},
        },
        xliff::{XliffExport, XliffSkippedKey},
    },
    service::assessment::{ready, validate_substitution_references},
};
use quick_xml::{
    Writer,
    events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event},
};
use std::{collections::HashSet, io::Cursor};

/// Export supported Apple catalog leaves, rejecting any lossy or ambiguous mapping.
pub fn export_xliff(
    file: &XcStringsFile,
    locale: &str,
    original: &str,
    untranslated_only: bool,
) -> Result<(String, usize), XcStringsError> {
    export_xliff_with_keys(file, locale, original, untranslated_only)
        .map(|(xml, count, _)| (xml, count))
}

/// Export and capture exactly the catalog keys represented in the emitted XML.
/// Like `export_xliff`, this fails when any key cannot be exported.
pub fn export_xliff_with_keys(
    file: &XcStringsFile,
    locale: &str,
    original: &str,
    untranslated_only: bool,
) -> Result<(String, usize, Vec<String>), XcStringsError> {
    let mut export = export_supported(file, locale, original, untranslated_only)?;
    if export.skipped.is_empty() {
        Ok((export.xml, export.unit_count, export.keys))
    } else {
        Err(XcStringsError::XliffFormat(
            export.skipped.swap_remove(0).message,
        ))
    }
}

/// Export every key that has a lossless mapping and report each one that does
/// not, so that one broken entry does not withhold the rest from translators.
pub fn export_supported(
    file: &XcStringsFile,
    locale: &str,
    original: &str,
    untranslated_only: bool,
) -> Result<XliffExport, XcStringsError> {
    if locale.trim().is_empty() {
        return Err(XcStringsError::XliffFormat("target locale is empty".into()));
    }
    // Import finds a locale under another spelling. Without the same lookup here,
    // the file would show an existing translation as missing.
    let locale = catalog_locale(file, locale)?;
    let locale = locale.as_str();
    for value in [locale, original, file.source_language.as_str()] {
        valid_xml(value).map_err(XcStringsError::XliffFormat)?;
    }
    let mut writer = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 2);
    write(
        &mut writer,
        Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)),
    )?;
    let mut root = BytesStart::new("xliff");
    root.push_attribute(("version", "1.2"));
    root.push_attribute(("xmlns", "urn:oasis:names:tc:xliff:document:1.2"));
    write(&mut writer, Event::Start(root))?;
    let mut section = BytesStart::new("file");
    section.push_attribute(("original", original));
    section.push_attribute(("source-language", file.source_language.as_str()));
    section.push_attribute(("target-language", locale));
    section.push_attribute(("datatype", "plaintext"));
    write(&mut writer, Event::Start(section))?;
    write(&mut writer, Event::Start(BytesStart::new("body")))?;
    let mut entries: Vec<_> = file.strings.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut export = XliffExport::default();
    for (key, entry) in entries {
        if !entry.should_translate {
            continue;
        }
        let localization = |locale: &str| entry.localizations.as_ref().and_then(|l| l.get(locale));
        let source = localization(&file.source_language);
        let target = localization(locale);
        if target.or(source).is_some_and(has_plural_forms) {
            // An unknown language is a mistake in the request, not in this key.
            plural_categories(locale)?;
        }
        let units = match key_units(file, key, entry, source, target, locale, untranslated_only) {
            Ok(units) => units,
            Err(message) => {
                export.skipped.push(XliffSkippedKey {
                    key: key.clone(),
                    message,
                });
                continue;
            }
        };
        if !units.is_empty() {
            export.keys.push(key.clone());
        }
        export.unit_count += units.len();
        for unit in &units {
            write_unit(&mut writer, unit, entry)?;
        }
    }
    for name in ["body", "file", "xliff"] {
        write(&mut writer, Event::End(BytesEnd::new(name)))?;
    }
    export.xml = String::from_utf8(writer.into_inner().into_inner())
        .map_err(|e| XcStringsError::XliffFormat(e.to_string()))?;
    Ok(export)
}

struct ExportUnit {
    id: String,
    source: String,
    target: Option<ExportTarget>,
}

struct ExportTarget {
    text: String,
    state: &'static str,
    qualifier: Option<&'static str>,
}

/// All units of one key in ID order, or the reason why none can be written.
fn key_units(
    file: &XcStringsFile,
    key: &str,
    entry: &StringEntry,
    source: Option<&Localization>,
    target: Option<&Localization>,
    locale: &str,
    untranslated_only: bool,
) -> Result<Vec<ExportUnit>, String> {
    let paths = match target.or(source) {
        Some(shape) => export_paths(shape, locale)?,
        None => vec![Vec::new()],
    };
    let mut units = Vec::with_capacity(paths.len());
    for path in paths {
        if path.is_empty() {
            apple_id::validate_export_literal(key)?;
        }
        let id = apple_id::encode(key, &path)?;
        // Check the entire catalog, including literal keys and not-yet-created target branches.
        let (resolved_key, resolved_path) =
            apple_id::resolve(file, &id).map_err(|(_, message)| message)?;
        if resolved_key != key || resolved_path != path {
            return Err(format!("duplicate Apple XLIFF destination '{id}'"));
        }
        let unit = target.and_then(|l| find_leaf(l, &path));
        if untranslated_only && unit.is_some_and(|unit| ready(&unit.state)) {
            continue;
        }
        let source_text = export_source_text(source, target, key, &path)?;
        let target_text = match (target, unit) {
            (Some(root), Some(unit)) => {
                let (state, qualifier) = export_state(&unit.state)?;
                Some(ExportTarget {
                    text: apple_substitutions::export_text(&unit.value, root, &path)?,
                    state,
                    qualifier,
                })
            }
            _ => None,
        };
        valid_xml(&id)?;
        valid_xml(&source_text)?;
        if let Some(target) = &target_text {
            valid_xml(&target.text)?;
        }
        units.push(ExportUnit {
            id,
            source: source_text,
            target: target_text,
        });
    }
    if !units.is_empty()
        && let Some(comment) = &entry.comment
    {
        valid_xml(comment)?;
    }
    units.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(units)
}

fn write_unit(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    unit: &ExportUnit,
    entry: &StringEntry,
) -> Result<(), XcStringsError> {
    let mut element = BytesStart::new("trans-unit");
    element.push_attribute(("id", unit.id.as_str()));
    element.push_attribute(("xml:space", "preserve"));
    write(writer, Event::Start(element))?;
    text_element(writer, BytesStart::new("source"), &unit.source)?;
    if let Some(target) = &unit.target {
        let mut element = BytesStart::new("target");
        element.push_attribute(("state", target.state));
        if let Some(qualifier) = target.qualifier {
            element.push_attribute(("state-qualifier", qualifier));
        }
        text_element(writer, element, &target.text)?;
    }
    if let Some(comment) = &entry.comment {
        let mut note = BytesStart::new("note");
        if entry
            .extra
            .get("isCommentAutoGenerated")
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            note.push_attribute(("from", "auto-generated"));
        }
        text_element(writer, note, comment)?;
    }
    write(writer, Event::End(BytesEnd::new("trans-unit")))
}

fn has_plural_forms(root: &Localization) -> bool {
    collect_leaves(root)
        .leaves
        .iter()
        .any(|leaf| matches!(leaf.path.last(), Some(LeafStep::Plural(_))))
}

fn export_paths(localization: &Localization, locale: &str) -> Result<Vec<LeafPath>, String> {
    validate_substitution_references(localization)?;
    let traversal = collect_leaves(localization);
    if !traversal.diagnostics.is_empty() {
        return Err(format!(
            "unsupported catalog shape: {:?}",
            traversal.diagnostics
        ));
    }
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for leaf in traversal.leaves {
        apple_id::validate_path(&leaf.path)?;
        if seen.insert(leaf.path.clone()) {
            paths.push(leaf.path.clone());
        }
        if matches!(leaf.path.last(), Some(LeafStep::Plural(_))) {
            for category in plural_categories(locale).map_err(|error| error.to_string())? {
                let mut path = leaf.path.clone();
                path.pop();
                path.push(LeafStep::Plural(category.as_str().into()));
                if seen.insert(path.clone()) {
                    paths.push(path);
                }
            }
        }
    }
    if paths.is_empty() {
        return Err("catalog localization has no exportable leaves".into());
    }
    Ok(paths)
}

fn export_state(state: &TranslationState) -> Result<(&'static str, Option<&'static str>), String> {
    match state {
        TranslationState::Translated => Ok(("translated", None)),
        TranslationState::New => Ok(("new", None)),
        TranslationState::NeedsReview => Ok(("needs-review-l10n", None)),
        TranslationState::MachineTranslated => Ok(("translated", Some("leveraged-mt"))),
        _ => Err(format!(
            "catalog state {state:?} has no lossless Apple XLIFF mapping"
        )),
    }
}
fn text_element(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    element: BytesStart<'_>,
    value: &str,
) -> Result<(), XcStringsError> {
    let end = element.to_end().into_owned();
    write(writer, Event::Start(element))?;
    write(writer, Event::Text(BytesText::new(value)))?;
    write(writer, Event::End(end))
}
fn write(writer: &mut Writer<Cursor<Vec<u8>>>, event: Event<'_>) -> Result<(), XcStringsError> {
    writer
        .write_event(event)
        .map_err(|e| XcStringsError::XliffFormat(e.to_string()))
}

fn valid_xml(value: &str) -> Result<(), String> {
    if value.chars().any(|c| {
        (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')
    }) {
        return Err("catalog text contains a character forbidden by XML 1.0".into());
    }
    Ok(())
}
