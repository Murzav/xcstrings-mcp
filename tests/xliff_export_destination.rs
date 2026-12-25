use std::fs;

use assert_cmd::Command;
use tempfile::TempDir;
use xcstrings_mcp::{
    XcStringsError, io::fs::FsFileStore, xliff_operation::resolve_export_destination,
};

const INPUT: &str = include_str!("fixtures/simple.xcstrings");

#[test]
fn cli_export_refuses_to_overwrite_its_source_catalog() {
    let directory = TempDir::new().unwrap();
    let source = directory.path().join("Localizable.xcstrings");
    fs::write(&source, INPUT).unwrap();

    let output = Command::cargo_bin("xcstrings-mcp")
        .unwrap()
        .args([
            "export",
            source.to_str().unwrap(),
            "--locale",
            "de",
            "--all",
            "--output",
            source.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("output file must have .xliff or .xlf extension")
    );
    assert_eq!(fs::read(&source).unwrap(), INPUT.as_bytes());
}

#[cfg(unix)]
#[test]
fn output_xml_alias_to_the_source_is_rejected_without_writing() {
    let directory = TempDir::new().unwrap();
    let source = directory.path().join("Localizable.xcstrings");
    let alias = directory.path().join("export.xliff");
    fs::write(&source, INPUT).unwrap();
    std::os::unix::fs::symlink(&source, &alias).unwrap();

    let error = resolve_export_destination(&FsFileStore::new(), &source, &alias).unwrap_err();

    assert!(
        matches!(error, XcStringsError::InvalidPath { reason, .. } if reason == "XLIFF output must not overwrite the source catalog")
    );
    assert_eq!(fs::read(&source).unwrap(), INPUT.as_bytes());
    assert_eq!(fs::read_link(&alias).unwrap(), source);
}

#[cfg(unix)]
#[test]
fn output_xml_alias_cannot_destroy_another_catalog_either() {
    let directory = TempDir::new().unwrap();
    let source = directory.path().join("Localizable.xcstrings");
    let other = directory.path().join("Other.xcstrings");
    let alias = directory.path().join("export.xliff");
    fs::write(&source, INPUT).unwrap();
    fs::write(&other, "another catalog's bytes").unwrap();
    std::os::unix::fs::symlink(&other, &alias).unwrap();

    let error = resolve_export_destination(&FsFileStore::new(), &source, &alias).unwrap_err();

    assert!(
        matches!(error, XcStringsError::InvalidPath { reason, .. } if reason == "output file must have .xliff or .xlf extension")
    );
    assert_eq!(fs::read(&source).unwrap(), INPUT.as_bytes());
    assert_eq!(fs::read(&other).unwrap(), b"another catalog's bytes");
}

#[test]
fn regular_xml_destination_resolves_without_creating_it() {
    let directory = TempDir::new().unwrap();
    let source = directory.path().join("Localizable.xcstrings");
    let output = directory.path().join("export.xlf");
    fs::write(&source, INPUT).unwrap();

    let resolved = resolve_export_destination(&FsFileStore::new(), &source, &output).unwrap();

    assert_eq!(
        resolved,
        fs::canonicalize(directory.path())
            .unwrap()
            .join("export.xlf")
    );
    assert!(!output.exists());
    assert_eq!(fs::read(&source).unwrap(), INPUT.as_bytes());
}

/// Export `Localizable.xcstrings` of `directory` for German.
fn export(directory: &TempDir, output: &str, options: &[&str]) {
    Command::cargo_bin("xcstrings-mcp")
        .unwrap()
        .current_dir(directory.path())
        .args(["export", "Localizable.xcstrings", "--locale", "de", "--all"])
        .args(["--output", output])
        .args(options)
        .assert()
        .success();
}

const NO_VERSIONS: &str = "{}\n";

/// A map of the replaced file would certify the new one.
#[cfg(unix)]
#[test]
fn export_through_a_link_empties_the_map_beside_the_real_file() {
    let directory = TempDir::new().unwrap();
    let path = |name: &str| directory.path().join(name);
    fs::write(path("Localizable.xcstrings"), INPUT).unwrap();
    export(&directory, "real.xliff", &[]);
    let versions = fs::read_to_string(path("real.xliff.source-versions.json")).unwrap();
    assert_ne!(versions, NO_VERSIONS);
    std::os::unix::fs::symlink("real.xliff", path("link.xliff")).unwrap();

    export(&directory, "link.xliff", &[]);

    let read = |name| fs::read_to_string(path(name)).unwrap();
    assert_eq!(read("real.xliff.source-versions.json"), NO_VERSIONS);
    assert_eq!(read("link.xliff.source-versions.json"), versions);
}

#[test]
fn export_with_a_map_elsewhere_empties_the_map_beside_the_file() {
    let directory = TempDir::new().unwrap();
    let path = |name: &str| directory.path().join(name);
    fs::write(path("Localizable.xcstrings"), INPUT).unwrap();
    export(&directory, "de.xliff", &[]);
    let versions = fs::read_to_string(path("de.xliff.source-versions.json")).unwrap();

    export(
        &directory,
        "de.xliff",
        &["--source-versions-output", "map.json"],
    );

    let read = |name| fs::read_to_string(path(name)).unwrap();
    assert_eq!(read("de.xliff.source-versions.json"), NO_VERSIONS);
    assert_eq!(read("map.json"), versions);
}

/// The XLIFF is unchanged, so its map must stay valid.
#[cfg(unix)]
#[test]
fn failed_export_keeps_the_map_beside_the_unchanged_file() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let directory = TempDir::new().unwrap();
    let path = |name: &str| directory.path().join(name);
    fs::write(path("Localizable.xcstrings"), INPUT).unwrap();
    fs::create_dir(path("closed")).unwrap();
    fs::write(path("closed/de.xliff"), "earlier").unwrap();
    symlink("closed/de.xliff", path("de.xliff")).unwrap();
    fs::write(path("de.xliff.source-versions.json"), "{\"k\": \"v\"}\n").unwrap();
    fs::set_permissions(path("closed"), fs::Permissions::from_mode(0o555)).unwrap();

    let output = Command::cargo_bin("xcstrings-mcp")
        .unwrap()
        .current_dir(directory.path())
        .args(["export", "Localizable.xcstrings", "--locale", "de", "--all"])
        .args([
            "--output",
            "de.xliff",
            "--source-versions-output",
            "map.json",
        ])
        .output()
        .unwrap();
    fs::set_permissions(path("closed"), fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(output.status.code(), Some(1));
    let read = |name| fs::read_to_string(path(name)).unwrap();
    assert_eq!(read("closed/de.xliff"), "earlier");
    assert_eq!(read("de.xliff.source-versions.json"), "{\"k\": \"v\"}\n");
}
