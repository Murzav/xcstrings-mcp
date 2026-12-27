use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Barrier;
use std::time::{Duration, Instant};

use tempfile::tempdir;
use xcstrings_mcp::service::semantic_merge::fingerprint;

const BIN: &str = env!("CARGO_BIN_EXE_xcstrings-mcp");

fn fixture(directory: &Path) -> PathBuf {
    let path = directory.join("Shared catalog.xcstrings");
    fs::write(&path, include_bytes!("fixtures/simple.xcstrings")).unwrap();
    path.canonicalize().unwrap()
}

fn socket(catalog: &Path) -> PathBuf {
    // SAFETY: geteuid has no arguments or preconditions.
    let uid = unsafe { libc::geteuid() };
    let digest = fingerprint(catalog.as_os_str().as_encoded_bytes());
    PathBuf::from(format!("/tmp/xcjobs-{uid}/{digest}.sock"))
}

fn status(path: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .current_dir(path.parent().unwrap())
        .env_remove("XCSTRINGS_MAX_FILE_SIZE_MB")
        .args(["--json", "translation", "status", "--locales", "de,fr"])
        .arg(path);
    command
}

fn success(output: Output) -> serde_json::Value {
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn five_simultaneous_clients_share_one_owner_and_keep_their_own_read_limits() {
    let dir = tempdir().unwrap();
    let catalog = fixture(dir.path());
    let alias = dir.path().join("Alias.xcstrings");
    symlink(&catalog, &alias).unwrap();
    let endpoint = socket(&catalog);
    let local = success(status(&catalog).arg("--no-shared-worker").output().unwrap());
    assert!(!endpoint.exists());

    let barrier = Barrier::new(5);
    std::thread::scope(|scope| {
        let clients = [&catalog, &alias, &catalog, &alias, &catalog].map(|path| {
            scope.spawn(|| {
                barrier.wait();
                let result = success(status(path).output().unwrap());
                (result, fs::metadata(&endpoint).unwrap().ino())
            })
        });
        let owner = clients.map(|client| client.join().unwrap());
        let meta = fs::metadata(&endpoint).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        assert_eq!(owner, std::array::from_fn(|_| (local.clone(), meta.ino())));
    });

    let limited = status(&catalog)
        .env("XCSTRINGS_MAX_FILE_SIZE_MB", "0")
        .output()
        .unwrap();
    assert!(!limited.status.success(), "{limited:?}");
    assert!(
        String::from_utf8_lossy(&limited.stderr).contains("file too large"),
        "{limited:?}"
    );
    assert_eq!(success(status(&alias).output().unwrap()), local);
}

#[test]
fn next_client_replaces_socket_left_by_killed_worker() {
    let dir = tempdir().unwrap();
    let catalog = fixture(dir.path());
    let endpoint = socket(&catalog);
    let mut worker = Command::new(BIN)
        .arg("__translation-worker")
        .arg(&catalog)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !endpoint.exists() {
        assert_eq!(worker.try_wait().unwrap(), None);
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    let before = success(status(&catalog).output().unwrap());
    worker.kill().unwrap();
    assert!(!worker.wait().unwrap().success());
    assert!(endpoint.exists());

    assert_eq!(success(status(&catalog).output().unwrap()), before);
}

#[test]
fn glossary_follows_each_clients_working_directory() {
    let dir = tempdir().unwrap();
    let catalog = fixture(dir.path());
    let other = tempdir().unwrap();
    fs::write(other.path().join("glossary.json"), "invalid json").unwrap();
    let first = success(status(&catalog).output().unwrap());
    assert_eq!(first["glossary_status"], "absent");

    let second = success(status(&catalog).current_dir(other.path()).output().unwrap());

    assert_eq!(second["glossary_status"], "unavailable");
    assert_eq!(
        second["glossary_error"]["code"],
        "glossary_parse_unavailable"
    );
    assert_eq!(success(status(&catalog).output().unwrap()), first);
}

#[test]
fn refuses_a_socket_symlink_without_replacing_it_or_touching_its_target() {
    let dir = tempdir().unwrap();
    let catalog = fixture(dir.path());
    let endpoint = socket(&catalog);
    success(status(&catalog).arg("--no-shared-worker").output().unwrap());
    let sentinel = dir.path().join("sentinel");
    fs::write(&sentinel, "preserve").unwrap();
    symlink(&sentinel, &endpoint).unwrap();

    let result = status(&catalog).output().unwrap();

    assert_eq!(fs::read_link(&endpoint).unwrap(), sentinel);
    fs::remove_file(&endpoint).unwrap();
    assert_eq!(fs::read(&sentinel).unwrap(), b"preserve");
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("unsafe worker socket path"));
}

#[test]
fn detached_worker_does_not_keep_the_callers_extra_pipe_open() {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;

    let dir = tempdir().unwrap();
    let catalog = fixture(dir.path());
    let (mut reader, writer) = UnixStream::pair().unwrap();
    reader
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let fd = writer.as_raw_fd();
    let mut client = status(&catalog);
    // SAFETY: fcntl is async-signal-safe and writer remains open until spawn.
    unsafe {
        client.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    success(client.output().unwrap());
    drop(writer);

    assert_eq!(reader.read(&mut [0]).unwrap(), 0);
    assert!(socket(&catalog).exists());
}

#[test]
fn shared_and_direct_processes_reserve_disjoint_work_for_the_same_locales() {
    let dir = tempdir().unwrap();
    let catalog = dir.path().join("Batch.xcstrings");
    fs::write(&catalog,r#"{"sourceLanguage":"en","strings":{"Open":{},"Quit":{},"Save":{},"New":{}},"version":"1.0"}"#).unwrap();
    let barrier = Barrier::new(4);
    let mut keys = std::thread::scope(|scope| {
        let workers = [true, false, true, false].map(|direct| {
            let barrier = &barrier;
            let path = &catalog;
            scope.spawn(move || {
                let mut cmd = Command::new(BIN);
                cmd.current_dir(path.parent().unwrap())
                    .env_remove("XCSTRINGS_MAX_FILE_SIZE_MB");
                if direct {
                    cmd.arg("--no-shared-worker");
                }
                barrier.wait();
                let row = success(
                    cmd.args([
                        "translation",
                        "export",
                        "--locales",
                        "de,fr",
                        "--limit",
                        "1",
                    ])
                    .arg(path)
                    .output()
                    .unwrap(),
                );
                assert_eq!(row["targets"], serde_json::json!(["de", "fr"]));
                row["key"].as_str().unwrap().to_string()
            })
        });
        workers.map(|worker| worker.join().unwrap())
    });
    keys.sort();
    assert_eq!(keys, ["New", "Open", "Quit", "Save"]);
    let state = success(status(&catalog).output().unwrap());
    assert_eq!(state["progress"]["reserved"], 8);
    assert_eq!(state["active_batches"].as_array().unwrap().len(), 4);
    for batch in state["active_batches"].as_array().unwrap() {
        let released = success(
            Command::new(BIN)
                .args([
                    "translation",
                    "release",
                    "--batch-id",
                    batch["batch_id"].as_str().unwrap(),
                ])
                .arg(&catalog)
                .output()
                .unwrap(),
        );
        assert_eq!(released["released"], true);
    }
    assert_eq!(
        success(status(&catalog).output().unwrap())["progress"]["reserved"],
        0
    );
}
