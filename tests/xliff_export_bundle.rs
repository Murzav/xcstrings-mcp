//! An XLIFF file and its source-version map belong together: a fresh map beside
//! an old XLIFF would let outdated translations pass as current.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use tempfile::TempDir;
use xcstrings_mcp::XcStringsError;
use xcstrings_mcp::io::fs::FsFileStore;
use xcstrings_mcp::workflow_operation::CatalogSnapshot;
use xcstrings_mcp::xliff_operation::export::{
    ExportWriteReport, prepare_export, save_export_bundle,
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
fn xliff_that_cannot_be_replaced_keeps_its_own_version_map() {
    let bundle = Bundle::new();
    fs::set_permissions(&bundle.xml, fs::Permissions::from_mode(0o444)).unwrap();

    let report = bundle.export(u64::MAX).unwrap();

    assert_eq!(
        (report.xml_written, report.source_versions_written),
        (false, false)
    );
    let reason = report.phase_error.unwrap();
    assert!(
        reason.starts_with("nothing was changed, XML output was not written: file is read-only"),
        "{reason}"
    );
    assert_eq!(bundle.contents(), [OLD_XML, OLD_MAP]);
}
