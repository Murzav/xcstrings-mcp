//! An XLIFF file and its source-version map belong together: a fresh map beside
//! an old XLIFF would let outdated translations pass as current.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use tempfile::TempDir;
use xcstrings_mcp::XcStringsError;
use xcstrings_mcp::io::fs::FsFileStore;
use xcstrings_mcp::workflow_operation::CatalogSnapshot;
use xcstrings_mcp::xliff_operation::{
    ExportWriteReport, ImportOptions, execute_import, prepare_export, save_export_bundle,
};

const CATALOG: &str = r#"{"sourceLanguage":"en","strings":{"save":{"localizations":{"en":{"stringUnit":{"state":"translated","value":"Save"}}}}},"version":"1.0"}"#;
const OLD_XML: &str = "old xml";
const OLD_MAP: &str = "old map";

struct Bundle {
    _dir: TempDir,
    catalog: PathBuf,
    xml: PathBuf,
    map: PathBuf,
}

impl Bundle {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let bundle = Self {
            catalog: root.join("Localizable.xcstrings"),
            xml: root.join("de.xliff"),
            map: root.join("de.xliff.source-versions.json"),
            _dir: dir,
        };
        fs::write(&bundle.catalog, CATALOG).unwrap();
        bundle.reset();
        bundle
    }

    fn reset(&self) {
        fs::write(&self.xml, OLD_XML).unwrap();
        fs::write(&self.map, OLD_MAP).unwrap();
    }

    /// Export with a store that reads and writes at most `limit` bytes per file.
    fn export(&self, limit: u64) -> Result<ExportWriteReport, XcStringsError> {
        let snapshot = CatalogSnapshot::load(&FsFileStore::new(), &self.catalog)?;
        let prepared = prepare_export(&snapshot, "de", "Localizable.xcstrings", true)?;
        let store = FsFileStore::with_max_file_size(limit);
        save_export_bundle(&store, &snapshot, &prepared, &self.xml, None)
    }

    fn contents(&self) -> [String; 2] {
        [&self.xml, &self.map].map(|path| fs::read_to_string(path).unwrap())
    }
}

#[test]
fn oversized_xliff_leaves_both_files_unchanged() {
    // One bundle throughout: source versions depend on the catalog path.
    let bundle = Bundle::new();
    bundle.export(u64::MAX).unwrap();
    let [xml, map] = bundle.contents();
    assert!(map.len() < xml.len());
    let xml_size = xml.len() as u64;
    bundle.reset();

    let error = bundle.export(xml_size - 1).unwrap_err();

    assert!(
        matches!(&error, XcStringsError::WriteTooLarge { path, size_bytes, .. }
            if *path == bundle.xml && *size_bytes == xml_size),
        "{error}"
    );
    assert_eq!(bundle.contents(), [OLD_XML, OLD_MAP]);

    bundle.export(xml_size).unwrap();
    assert_eq!(bundle.contents(), [xml, map]);
}

#[test]
fn xliff_that_cannot_be_replaced_leaves_the_map_unchanged() {
    let bundle = Bundle::new();
    make_read_only(&bundle.xml);

    let error = bundle.export(u64::MAX).unwrap_err();

    assert!(
        error.to_string().starts_with("file is read-only"),
        "{error}"
    );
    assert_eq!(bundle.contents(), [OLD_XML, OLD_MAP]);
}

#[test]
fn xliff_that_cannot_be_replaced_does_not_gain_a_first_map() {
    let bundle = Bundle::new();
    fs::remove_file(&bundle.map).unwrap();
    make_read_only(&bundle.xml);

    bundle.export(u64::MAX).unwrap_err();

    assert_eq!(fs::read_to_string(&bundle.xml).unwrap(), OLD_XML);
    assert!(!bundle.map.exists());
}

/// The one mixed state left: a new XLIFF beside the previous map.
#[test]
fn map_that_cannot_be_replaced_makes_import_refuse_the_bundle() {
    let bundle = Bundle::new();
    bundle.export(u64::MAX).unwrap();
    let [_, previous_map] = bundle.contents();
    let changed = CATALOG.replace("\"Save\"", "\"Save as\"");
    assert_ne!(changed, CATALOG);
    fs::write(&bundle.catalog, &changed).unwrap();
    make_read_only(&bundle.map);

    let report = bundle.export(u64::MAX).unwrap();

    assert_eq!(
        (report.xml_written, report.source_versions_written),
        (true, false)
    );
    let reason = report.phase_error.unwrap();
    assert!(
        reason.starts_with(
            "XLIFF written, but its source-version map was not; export again before importing: \
             file is read-only"
        ),
        "{reason}"
    );
    let [xml, map] = bundle.contents();
    assert!(xml.contains("<source>Save as</source>"), "{xml}");
    assert_eq!(map, previous_map);

    let translated = xml.replace("</source>", "</source><target>Sichern unter</target>");
    let versions = serde_json::from_str(&map).unwrap();
    let options = ImportOptions {
        original: None,
        dry_run: false,
        expected_source_versions: &versions,
    };
    let glossary = bundle.catalog.with_file_name("glossary.json");
    let store = FsFileStore::new();
    let outcome = execute_import(&store, &bundle.catalog, &translated, options, &glossary).unwrap();

    let codes: Vec<_> = outcome
        .result
        .report
        .rejected
        .iter()
        .map(|r| &r.code)
        .collect();
    assert_eq!(codes, ["source_version_mismatch"]);
    assert_eq!(fs::read_to_string(&bundle.catalog).unwrap(), changed);
}

#[test]
fn cli_reports_a_map_that_was_not_written_as_a_failure() {
    let bundle = Bundle::new();
    make_read_only(&bundle.map);

    let output = Command::new(assert_cmd::cargo::cargo_bin!("xcstrings-mcp"))
        .args(["export", "--locale", "de", "--output"])
        .args([&bundle.xml, &bundle.catalog])
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.starts_with("XLIFF written, but its source-version map was not;"),
        "{stderr}"
    );
    assert!(!stderr.contains("Captured source versions"), "{stderr}");
}

fn make_read_only(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o444)).unwrap();
}
