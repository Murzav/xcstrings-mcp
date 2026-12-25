use crate::{
    error::XcStringsError,
    io::FileStore,
    model::xliff::XliffSkippedKey,
    service::{workflow, xliff},
    workflow_operation::CatalogSnapshot,
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct PreparedExport {
    pub xml: String,
    pub exported_count: usize,
    pub source_versions: BTreeMap<String, String>,
    /// Keys missing from `xml` because they have no lossless XLIFF form.
    pub skipped: Vec<XliffSkippedKey>,
}
pub fn prepare_export(
    snapshot: &CatalogSnapshot,
    locale: &str,
    original: &str,
    untranslated_only: bool,
) -> Result<PreparedExport, XcStringsError> {
    let view = workflow::inspect(
        snapshot.identity_text()?,
        &snapshot.catalog,
        &snapshot.workflow,
    )?;
    let export =
        xliff::export_supported(&view.effective_catalog, locale, original, untranslated_only)?;
    let source_versions = export
        .keys
        .into_iter()
        .map(|key| {
            let version = view.keys[&key].source_version.clone();
            (key, version)
        })
        .collect();
    Ok(PreparedExport {
        xml: export.xml,
        exported_count: export.unit_count,
        source_versions,
        skipped: export.skipped,
    })
}
#[derive(Debug, Serialize)]
pub struct ExportWriteReport {
    pub output_path: String,
    pub source_versions_path: String,
    pub xml_written: bool,
    pub source_versions_written: bool,
    pub phase_error: Option<String>,
}
/// A map without versions. Import refuses every key that it does not list.
const NO_VERSIONS: &str = "{}\n";

/// Write the XLIFF and its version map so that an interruption at any point leaves
/// a pair that import refuses. A map must never sit beside an XLIFF it was not
/// made for: it would certify outdated translations, if not now then after the
/// catalog returns to an earlier state. So a previous map is emptied first.
pub fn save_export_bundle(
    store: &dyn FileStore,
    snapshot: &CatalogSnapshot,
    prepared: &PreparedExport,
    output: &Path,
    versions_output: Option<&Path>,
) -> Result<ExportWriteReport, XcStringsError> {
    let xml_path = super::resolve_export_destination(store, &snapshot.identity, output)?;
    let default_path = default_versions_path(output);
    let requested = versions_output.unwrap_or(&default_path);
    let versions_path = store.file_identity(requested)?;
    if requested.extension().and_then(|value| value.to_str()) != Some("json")
        || versions_path.extension().and_then(|value| value.to_str()) != Some("json")
        || versions_path == xml_path
        || versions_path == snapshot.identity
        || versions_path == snapshot.workflow_path
    {
        return Err(XcStringsError::InvalidPath{path:requested.into(),reason:"source-version output must be a distinct .json file and cannot overwrite the catalog or workflow sidecar".into()});
    }
    let xml_expected = existing_bytes(store, &xml_path)?;
    let versions_expected = existing_bytes(store, &versions_path)?;
    let map = format!(
        "{}\n",
        serde_json::to_string_pretty(&prepared.source_versions)?
    );
    store.check_writable_size(&xml_path, &prepared.xml)?;
    store.check_writable_size(&versions_path, &map)?;
    empty_other_versions(store, output, &xml_path, &versions_path)?;
    let emptied = replace_xliff(
        store,
        (&xml_path, xml_expected.as_deref()),
        &prepared.xml,
        (&versions_path, versions_expected.as_deref()),
    )?;
    let mut report = ExportWriteReport {
        output_path: output.display().to_string(),
        source_versions_path: requested.display().to_string(),
        xml_written: true,
        source_versions_written: false,
        phase_error: None,
    };
    match store.write_if_matches(&versions_path, emptied, &map) {
        Ok(()) => report.source_versions_written = true,
        Err(error) => {
            report.phase_error = Some(format!(
                "XLIFF written, but its source-version map was not; export again before importing: {error}"
            ));
        }
    }
    Ok(report)
}

/// Write only the XLIFF, for a caller that returns the versions itself. A map that
/// an earlier export left beside it belongs to the replaced file, so it is emptied.
pub fn save_export_xliff(
    store: &dyn FileStore,
    snapshot: &CatalogSnapshot,
    prepared: &PreparedExport,
    output: &Path,
) -> Result<(), XcStringsError> {
    let xml_path = super::resolve_export_destination(store, &snapshot.identity, output)?;
    let versions_path = default_versions_path(output);
    let xml_expected = existing_bytes(store, &xml_path)?;
    let versions_expected = existing_bytes(store, &versions_path)?;
    store.check_writable_size(&xml_path, &prepared.xml)?;
    empty_other_versions(
        store,
        output,
        &xml_path,
        &store.file_identity(&versions_path)?,
    )?;
    replace_xliff(
        store,
        (&xml_path, xml_expected.as_deref()),
        &prepared.xml,
        (&versions_path, versions_expected.as_deref()),
    )
    .map(drop)
}

/// Empty the maps of earlier exports that stay beside the replaced XLIFF: the new
/// map may have a path of its own, and `output` may be a link to the XLIFF.
fn empty_other_versions(
    store: &dyn FileStore,
    output: &Path,
    xml_path: &Path,
    versions_path: &Path,
) -> Result<(), XcStringsError> {
    for beside in [output, xml_path] {
        let other = store.file_identity(&default_versions_path(beside))?;
        if other != versions_path
            && let Some(bytes) = existing_bytes(store, &other)?
        {
            store.write_if_matches(&other, Some(&bytes), NO_VERSIONS)?;
        }
    }
    Ok(())
}

/// A file and the bytes it must still have.
type Expected<'a> = (&'a Path, Option<&'a [u8]>);

/// Empty the previous map, if there is one, then write the XLIFF. Returns what the
/// map contains now.
fn replace_xliff(
    store: &dyn FileStore,
    (xml_path, xml_expected): Expected<'_>,
    xml: &str,
    (versions_path, versions_expected): Expected<'_>,
) -> Result<Option<&'static [u8]>, XcStringsError> {
    if versions_expected.is_some() {
        store.write_if_matches(versions_path, versions_expected, NO_VERSIONS)?;
    }
    let emptied = versions_expected.map(|_| NO_VERSIONS.as_bytes());
    let Err(error) = store.write_if_matches(xml_path, xml_expected, xml) else {
        return Ok(emptied);
    };
    // Beside an unchanged XLIFF the previous map is valid again. Otherwise the
    // empty map stays and makes import refuse the pair.
    let unchanged = existing_bytes(store, xml_path).is_ok_and(|now| now.as_deref() == xml_expected);
    let previous = versions_expected.filter(|_| unchanged);
    if let Some(previous) = previous.and_then(|bytes| std::str::from_utf8(bytes).ok())
        && let Err(cause) = store.write_if_matches(versions_path, emptied, previous)
    {
        tracing::warn!("version map stays empty, export again: {cause}");
    }
    Err(error)
}
fn existing_bytes(store: &dyn FileStore, path: &Path) -> Result<Option<Vec<u8>>, XcStringsError> {
    if store.exists(path) {
        store.read_bytes(path).map(Some)
    } else {
        Ok(None)
    }
}
fn default_versions_path(output: &Path) -> PathBuf {
    let mut name = output.as_os_str().to_os_string();
    name.push(".source-versions.json");
    PathBuf::from(name)
}
