//! An XLIFF file and its source-version map belong together: a fresh map beside
//! an old XLIFF would let outdated translations pass as current.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use assert_cmd::Command;
use tempfile::TempDir;
use xcstrings_mcp::io::fs::FsFileStore;
use xcstrings_mcp::workflow_operation::CatalogSnapshot;
use xcstrings_mcp::xliff_operation::{
    ExportWriteReport, ImportOptions, execute_import, prepare_export, save_export_bundle,
};
use xcstrings_mcp::{FileStore, XcStringsError};

const CATALOG: &str = r#"{"sourceLanguage":"en","strings":{"save":{"comment":"Save a file","localizations":{"en":{"stringUnit":{"state":"translated","value":"Save"}}}}},"version":"1.0"}"#;
const OLD_XML: &str = "old xml";
const OLD_MAP: &str = "old map";

/// A disk on which every write from the given one on fails, like a stopped process.
struct Interrupted {
    disk: FsFileStore,
    remaining: Mutex<usize>,
}

impl Interrupted {
    fn before_write(number: usize) -> Self {
        Self {
            disk: FsFileStore::new(),
            remaining: Mutex::new(number - 1),
        }
    }
}

impl FileStore for Interrupted {
    fn read(&self, path: &Path) -> Result<String, XcStringsError> {
        self.disk.read(path)
    }
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>, XcStringsError> {
        self.disk.read_bytes(path)
    }
    fn write(&self, path: &Path, content: &str) -> Result<(), XcStringsError> {
        self.disk.write(path, content)
    }
    fn write_if_matches(
        &self,
        path: &Path,
        expected: Option<&[u8]>,
        content: &str,
    ) -> Result<(), XcStringsError> {
        {
            let mut remaining = self.remaining.lock().unwrap();
            *remaining = remaining
                .checked_sub(1)
                .ok_or(XcStringsError::NoActiveFile)?;
        }
        self.disk.write_if_matches(path, expected, content)
    }
    fn modified_time(&self, path: &Path) -> Result<SystemTime, XcStringsError> {
        self.disk.modified_time(path)
    }
    fn exists(&self, path: &Path) -> bool {
        self.disk.exists(path)
    }
    fn create_parent_dirs(&self, path: &Path) -> Result<(), XcStringsError> {
        self.disk.create_parent_dirs(path)
    }
}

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

    fn export_to(&self, store: &dyn FileStore) -> Result<ExportWriteReport, XcStringsError> {
        let snapshot = CatalogSnapshot::load(store, &self.catalog)?;
        let prepared = prepare_export(&snapshot, "de", "Localizable.xcstrings", true)?;
        save_export_bundle(store, &snapshot, &prepared, &self.xml, None)
    }

    /// Import the XLIFF with a translation and the map as they are on disk.
    fn import_codes(&self) -> Vec<String> {
        let [xml, map] = self.contents();
        let translated = xml.replace("</source>", "</source><target>Sichern unter</target>");
        let versions = serde_json::from_str(&map).unwrap();
        let options = ImportOptions {
            original: None,
            dry_run: false,
            expected_source_versions: &versions,
        };
        let glossary = self.catalog.with_file_name("glossary.json");
        let store = FsFileStore::new();
        let outcome =
            execute_import(&store, &self.catalog, &translated, options, &glossary).unwrap();
        let rejected = outcome.result.report.rejected;
        rejected.into_iter().map(|item| item.code).collect()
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

/// Import compares the source text itself, but only the map knows the comment a
/// translation was made for. A previous map would match again after a rollback.
#[test]
fn interrupted_export_cannot_be_imported_even_after_a_catalog_rollback() {
    let bundle = Bundle::new();
    bundle.export(u64::MAX).unwrap();
    let changed = CATALOG.replace("Save a file", "Save money");
    assert_ne!(changed, CATALOG);
    fs::write(&bundle.catalog, &changed).unwrap();

    let report = bundle.export_to(&Interrupted::before_write(3)).unwrap();

    assert_eq!(
        (report.xml_written, report.source_versions_written),
        (true, false)
    );
    assert!(bundle.contents()[0].contains("Save money"));
    for catalog in [changed.as_str(), CATALOG] {
        fs::write(&bundle.catalog, catalog).unwrap();
        assert_eq!(bundle.import_codes(), ["source_version_required"]);
        assert_eq!(fs::read_to_string(&bundle.catalog).unwrap(), catalog);
    }
}

#[test]
fn export_interrupted_before_the_xliff_leaves_no_usable_map() {
    let bundle = Bundle::new();
    bundle.export(u64::MAX).unwrap();
    let [xml, _] = bundle.contents();

    // The XLIFF is refused, and so is putting the previous map back.
    bundle.export_to(&Interrupted::before_write(2)).unwrap_err();

    assert_eq!(bundle.contents()[0], xml);
    assert_eq!(bundle.import_codes(), ["source_version_required"]);
}

#[test]
fn cli_changes_nothing_when_the_map_cannot_be_replaced() {
    let bundle = Bundle::new();
    make_read_only(&bundle.map);

    let output = Command::new(assert_cmd::cargo::cargo_bin!("xcstrings-mcp"))
        .args(["export", "--locale", "de", "--output"])
        .args([&bundle.xml, &bundle.catalog])
        .output()
        .unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.starts_with("error: file is read-only"), "{stderr}");
    assert_eq!(bundle.contents(), [OLD_XML, OLD_MAP]);
}

#[test]
fn cli_reports_a_first_map_that_was_not_written_as_a_failure() {
    let bundle = Bundle::new();
    let locked = bundle.catalog.with_file_name("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let map = locked.join("versions.json");

    let output = Command::new(assert_cmd::cargo::cargo_bin!("xcstrings-mcp"))
        .args(["export", "--locale", "de", "--output"])
        .args([&bundle.xml, &bundle.catalog])
        .arg("--source-versions-output")
        .arg(&map)
        .output()
        .unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.starts_with(
            "XLIFF written, but its source-version map was not; export again before importing: "
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("Captured source versions"), "{stderr}");
    assert!(bundle.contents()[0].contains("<source>Save</source>"));
    assert!(!map.exists());
}

fn make_read_only(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o444)).unwrap();
}
