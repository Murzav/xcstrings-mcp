//! A catalog write replaces the file, so its access rights must be carried over
//! and a file the user made read-only must stay untouched.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xcstrings_mcp::io::{FileStore, fs::FsFileStore};
use xcstrings_mcp::{XcStringsError, io::FilePrecondition};

fn file_with_mode(path: &Path, content: &str, mode: u32) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn assert_mode_survives_every_write(original: u32) {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("Localizable.xcstrings");
    let store = FsFileStore::new();
    file_with_mode(&target, "first", original);

    store.write(&target, "second").unwrap();
    assert_eq!(mode(&target), original, "write");
    store
        .write_if_matches(&target, Some(b"second"), "third")
        .unwrap();
    assert_eq!(mode(&target), original, "write_if_matches");
    store
        .write_if_inputs_match(&target, Some(b"third"), &[], "fourth")
        .unwrap();
    assert_eq!(mode(&target), original, "write_if_inputs_match");
    assert_eq!(fs::read(&target).unwrap(), b"fourth");
}

/// The usual umask strips group write from a new file, so 0664 needs an explicit chmod.
#[test]
fn group_writable_catalog_stays_group_writable() {
    assert_mode_survives_every_write(0o664);
}

#[test]
fn private_catalog_stays_private() {
    assert_mode_survives_every_write(0o600);
}

fn assert_read_only(result: Result<(), XcStringsError>, target: &Path) {
    let expected = fs::canonicalize(target).unwrap();
    assert!(
        matches!(&result, Err(XcStringsError::ReadOnlyFile { path }) if *path == expected),
        "{result:?}"
    );
}

#[test]
fn read_only_catalog_is_refused_and_left_as_it_was() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("Localizable.xcstrings");
    let guard = dir.path().join("guard.json");
    let store = FsFileStore::new();
    file_with_mode(&target, "original", 0o444);

    assert_read_only(store.write(&target, "new"), &target);
    assert_read_only(
        store.write_if_matches(&target, Some(b"original"), "new"),
        &target,
    );
    let absent = [FilePrecondition {
        path: &guard,
        expected: None,
    }];
    assert_read_only(
        store.write_if_inputs_match(&target, Some(b"original"), &absent, "new"),
        &target,
    );

    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert_eq!(mode(&target), 0o444);
    assert!(
        !dir.path()
            .join(".Localizable.xcstrings.xcstrings-mcp.tmp")
            .exists()
    );
}

#[test]
fn read_only_error_names_the_file_and_the_way_out() {
    let error = XcStringsError::ReadOnlyFile {
        path: "/app/Localizable.xcstrings".into(),
    };

    assert_eq!(
        error.to_string(),
        "file is read-only and was not changed: /app/Localizable.xcstrings; make it writable and retry"
    );
}

/// Only the written file must be writable; a guard is compared, never replaced.
#[test]
fn read_only_guard_does_not_block_the_write() {
    let dir = TempDir::new().unwrap();
    let target = dir.path().join("Localizable.xcstrings");
    let guard = dir.path().join("guard.json");
    fs::write(&target, "original").unwrap();
    file_with_mode(&guard, "guard", 0o444);
    let inputs = [FilePrecondition {
        path: &guard,
        expected: Some(b"guard"),
    }];

    FsFileStore::new()
        .write_if_inputs_match(&target, Some(b"original"), &inputs, "new")
        .unwrap();

    assert_eq!(fs::read(&target).unwrap(), b"new");
}
