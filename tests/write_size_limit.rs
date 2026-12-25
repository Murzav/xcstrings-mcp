//! No write path may leave a file that the same store refuses to read.
use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;
use xcstrings_mcp::io::FilePrecondition;
use xcstrings_mcp::io::fs::FsFileStore;
use xcstrings_mcp::service::locale;
use xcstrings_mcp::workflow_operation::edit::{Change, edit_catalog};
use xcstrings_mcp::{FileStore, XcStringsError};

const OLD: &str = "old";
const NEW: &str = "1234567890";

fn file(content: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let path = fs::canonicalize(dir.path())
        .unwrap()
        .join("Localizable.xcstrings");
    fs::write(&path, content).unwrap();
    (dir, path)
}

/// Whether each kind of write replaced the file under a limit of `limit` bytes.
fn written_under(limit: u64) -> [bool; 3] {
    let store = FsFileStore::with_max_file_size(limit);
    let expected = Some(OLD.as_bytes());
    let attempt = |write: &dyn Fn(&PathBuf) -> Result<(), XcStringsError>| {
        let (_dir, path) = file(OLD);
        let result = write(&path);
        let content = fs::read_to_string(&path).unwrap();
        match result {
            Ok(()) => {
                assert_eq!(content, NEW);
                true
            }
            Err(error) => {
                assert!(
                    matches!(error, XcStringsError::WriteTooLarge { size_bytes: 10, max_bytes, .. } if max_bytes == limit),
                    "{error}"
                );
                assert_eq!(content, OLD);
                false
            }
        }
    };
    [
        attempt(&|path| store.write(path, NEW)),
        attempt(&|path| store.write_if_matches(path, expected, NEW)),
        attempt(&|path| {
            let sibling = path.with_file_name("Sibling.xcstrings");
            let input = FilePrecondition {
                path: &sibling,
                expected: None,
            };
            store.write_if_inputs_match(path, expected, &[input], NEW)
        }),
    ]
}

#[test]
fn every_write_accepts_the_read_limit_and_refuses_one_byte_more() {
    assert_eq!(written_under(11), [true; 3]);
    assert_eq!(written_under(10), [true; 3]);
    assert_eq!(written_under(9), [false; 3]);
}

#[test]
fn catalog_edit_that_outgrows_the_limit_changes_nothing() {
    let catalog = r#"{"sourceLanguage":"en","strings":{"save":{}},"version":"1.0"}"#;
    let (_dir, path) = file(catalog);
    let store = FsFileStore::with_max_file_size(catalog.len() as u64);

    let result = edit_catalog(&store, &path, |catalog| {
        let value = locale::add_locale(catalog, "de")?;
        Ok(Change { value, write: true })
    });

    assert!(matches!(
        result.err(),
        Some(XcStringsError::WriteTooLarge { .. })
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), catalog);
}
