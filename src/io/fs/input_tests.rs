use super::*;
use std::ffi::CString;
use std::os::unix::fs::FileTypeExt;
use std::sync::mpsc;
use std::time::Duration;
use tempfile::tempdir;

fn rejects_fifo(
    name: &str,
    operation: impl FnOnce(&Path) -> Result<(), XcStringsError> + Send + 'static,
) {
    let dir = tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join(name);
    let name = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: name is a live NUL-terminated path in a private test directory.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let (send, receive) = mpsc::channel();
    let input = path.clone();
    std::thread::spawn(move || send.send(operation(&input)).unwrap());
    let result = receive
        .recv_timeout(Duration::from_secs(2))
        .expect("blocked on FIFO");
    assert!(
        matches!(result, Err(XcStringsError::InvalidPath {path: ref invalid, ..}) if invalid == &path),
        "{result:?}"
    );
    assert!(fs::symlink_metadata(path).unwrap().file_type().is_fifo());
}

#[test]
fn rejects_fifo_glossary_without_a_writer() {
    rejects_fifo("glossary.json", |p| FsFileStore::new().read(p).map(drop));
}

#[test]
fn rejects_fifo_workflow_without_a_writer() {
    rejects_fifo("workflow.json", |p| {
        FsFileStore::new().read_bytes(p).map(drop)
    });
}

#[test]
fn rejects_fifo_in_place_of_expected_catalog() {
    rejects_fifo("App.xcstrings", |p| {
        FsFileStore::new().write_if_matches(p, Some(b"old"), "new")
    });
}

#[test]
fn refuses_to_replace_fifo_without_a_reader() {
    rejects_fifo("App.xcstrings", |p| FsFileStore::new().write(p, "new"));
}

#[test]
fn raw_limit_counts_bom_and_text_requires_valid_utf8() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("App.xcstrings");
    let store = FsFileStore::with_max_file_size(4);
    fs::write(&path, b"\xef\xbb\xbfX").unwrap();
    assert_eq!(store.read(&path).unwrap(), "X");
    assert_eq!(store.read_bytes(&path).unwrap(), b"\xef\xbb\xbfX");
    fs::write(&path, b"\xef\xbb\xbfXY").unwrap();
    assert!(matches!(
        store.read(&path),
        Err(XcStringsError::FileTooLarge { .. })
    ));
    fs::write(&path, b"\xff").unwrap();
    assert!(
        matches!(store.read(&path), Err(XcStringsError::Io(e)) if e.kind() == std::io::ErrorKind::InvalidData)
    );
    assert_eq!(store.read_bytes(&path).unwrap(), b"\xff");
}
