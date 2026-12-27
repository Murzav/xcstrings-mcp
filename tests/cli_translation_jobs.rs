use std::fs;

use assert_cmd::{Command, cargo::cargo_bin_cmd};
use predicates::str::contains;
use serde_json::{Value, json};
use tempfile::TempDir;

const CATALOG: &str = "Localizable.xcstrings";
const SOURCE: &str = r#"{"sourceLanguage":"en","strings":{"Open":{}},"version":"1.0"}"#;
const EXPORT: &[&str] = &["export", "--locales", "de,fr", "--output", "job.jsonl"];
const APPLY: &[&str] = &["apply", "--input", "job.jsonl"];

fn directory() -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join(CATALOG), SOURCE).unwrap();
    dir
}

fn cli(dir: &TempDir) -> Command {
    let mut cli = cargo_bin_cmd!("xcstrings-mcp");
    cli.current_dir(dir.path())
        .args(["--no-shared-worker", "translation"]);
    cli
}

fn success(command: &mut Command) -> Value {
    serde_json::from_slice(&command.assert().success().get_output().stdout).unwrap()
}

fn export(dir: &TempDir) -> Value {
    let report = success(cli(dir).args(EXPORT));
    let row: Value =
        serde_json::from_slice(&fs::read(dir.path().join("job.jsonl")).unwrap()).unwrap();
    assert_eq!(row["batch_id"], report["batch_id"]);
    assert_eq!(report["exported"], 1);
    assert_eq!(report["output"], "job.jsonl");
    assert_eq!(report.get("items"), None);
    assert_eq!(row["id"], 1);
    assert_eq!(row["key"], "Open");
    assert_eq!(row["text"], "Open");
    assert_eq!(row["targets"], json!(["de", "fr"]));
    assert_eq!(row["values"], json!({}));
    row
}

fn original(dir: &TempDir) {
    assert_eq!(
        fs::read_to_string(dir.path().join(CATALOG)).unwrap(),
        SOURCE
    );
}

#[test]
fn export_preview_and_apply_in_separate_processes() {
    let dir = directory();
    let mut row = export(&dir);
    row["values"] = json!({"de":"Öffnen", "fr":"Ouvrir"});
    fs::write(dir.path().join("job.jsonl"), row.to_string()).unwrap();

    let preview = success(cli(&dir).args(APPLY).arg("--dry-run"));
    assert_eq!(preview["dry_run"], true);
    assert_eq!(preview["accepted"], 2);
    assert_eq!(preview["rejected"], json!([]));
    original(&dir);

    let result = success(cli(&dir).args(APPLY).arg(CATALOG));
    assert_eq!(result["dry_run"], false);
    assert_eq!(result["accepted"], 2);
    assert_eq!(result["rejected"], json!([]));
    let actual: Value =
        serde_json::from_slice(&fs::read(dir.path().join(CATALOG)).unwrap()).unwrap();
    assert_eq!(
        actual["strings"]["Open"]["localizations"],
        json!({
            "de":{"stringUnit":{"state":"needs_review","value":"Öffnen"}},
            "fr":{"stringUnit":{"state":"needs_review","value":"Ouvrir"}}
        })
    );
}

fn status(dir: &TempDir) -> Value {
    success(cli(dir).args(["status", "--locales", "de,fr", "--json"]))
}

#[test]
fn status_resume_and_release_use_the_original_reservation() {
    let dir = directory();
    let row = export(&dir);
    let id = row["batch_id"].as_str().unwrap();
    let reserved = status(&dir);
    assert_eq!(reserved["progress"]["reserved"], 2);
    assert_eq!(reserved["active_batches"][0]["batch_id"], id);
    let resumed = success(cli(&dir).args(["export", "--batch-id", id, "-o", "-", "--json"]));
    assert_eq!(resumed, row);
    assert_eq!(status(&dir)["progress"], reserved["progress"]);

    success(cli(&dir).args(["release", "--batch-id", id]));
    let released = status(&dir);
    assert_eq!(released["active_batches"], json!([]));
    assert_eq!(released["progress"]["reserved"], 0);
    assert_eq!(released["progress"]["remaining"], 2);
    cli(&dir)
        .args(["export", "--batch-id", id])
        .assert()
        .code(1)
        .stdout("");
    original(&dir);
}

#[test]
fn no_work_exports_no_rows() {
    let dir = directory();
    export(&dir);
    cli(&dir)
        .args(["export", "--locales", "fr"])
        .assert()
        .success()
        .stdout("");
    let empty = success(cli(&dir).args(["export", "--locales", "de", "-o", "empty.jsonl"]));
    assert_eq!(empty["batch_id"], Value::Null);
    assert_eq!(empty["exported"], 0);
    assert_eq!(
        fs::read(dir.path().join("empty.jsonl")).unwrap(),
        Vec::<u8>::new()
    );
    assert_eq!(status(&dir)["progress"]["reserved"], 2);
    original(&dir);
}

#[test]
fn bounded_export_selects_first_key_for_both_locales_and_allows_next_batch() {
    let dir = directory();
    let file = dir.path().join(CATALOG);
    fs::write(
        &file,
        r#"{"sourceLanguage":"en","strings":{"First\nline":{},"Second":{}},"version":"1.0"}"#,
    )
    .unwrap();
    let row = success(cli(&dir).args(["export", "--locales", "de,fr", "--limit", "1", CATALOG]));
    assert_eq!(row["key"], "First\nline");
    assert_eq!(row["targets"], json!(["de", "fr"]));
    let next = success(cli(&dir).args(["export", "--locales", "de,fr", "--limit", "10000"]));
    assert_eq!(next["key"], "Second");
    assert_ne!(row["batch_id"], next["batch_id"]);
    assert_eq!(status(&dir)["progress"]["reserved"], 4);
}

fn refused_input(dir: &TempDir, input: &str, message: &str) {
    fs::write(dir.path().join("job.jsonl"), input).unwrap();
    cli(dir)
        .args(APPLY)
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains(message.to_owned()));
    original(dir);
}

#[test]
fn malformed_or_ambiguous_edits_do_not_consume_a_batch() {
    let dir = directory();
    let mut row = export(&dir);
    row["values"] = json!({"de":"Öffnen", "fr":"Ouvrir"});
    let input = row.to_string();
    refused_input(&dir, "", "empty JSONL batch");
    refused_input(&dir, "[]", "expected object");
    refused_input(&dir, "{}", "missing or invalid batch_id");
    refused_input(
        &dir,
        &input.replace("\"id\":1", "\"id\":-1"),
        "missing or invalid row id",
    );
    refused_input(
        &dir,
        &input.replace("\"id\":1", "\"id\":2"),
        "missing reserved row 1",
    );
    refused_input(&dir, &format!("{input}\n{{"), "JSONL line 2");
    refused_input(&dir, &format!("{input}\n{input}"), "duplicate row");
    refused_input(
        &dir,
        &input.replace("\"de\":", "\"de\":\"ambiguous\",\"de\":"),
        "duplicate JSON member 'de'",
    );
    refused_input(
        &dir,
        &input.replace("\"values\":", "\"values\":{},\"values\":"),
        "duplicate JSON member 'values'",
    );
    refused_input(
        &dir,
        &input.replace("\"text\":", "\"added\":0,\"text\":"),
        "unknown or changed fields",
    );
    refused_input(
        &dir,
        &input.replace("Open", "Close"),
        "unknown or changed fields",
    );
    refused_input(&dir, &input.replace("\"Öffnen\"", "null"), "JSONL line 1");
    refused_input(
        &dir,
        &input.replace("\"values\"", "\"renamed\""),
        "missing values",
    );
    row["values"] = json!({"de":"Öffnen"});
    refused_input(&dir, &row.to_string(), "missing fr for item 1");
    row["values"] = json!({"de":"Öffnen","fr":"Ouvrir","es":"Abrir"});
    refused_input(&dir, &row.to_string(), "unexpected locale for item 1");
    row["values"] = json!({"de":"Öffnen","fr":" "});
    refused_input(&dir, &row.to_string(), "empty fr for item 1");
    row["batch_id"] = "foreign".into();
    refused_input(&dir, &format!("{input}\n{row}"), "mixed batch IDs");
    assert_eq!(status(&dir)["progress"]["reserved"], 2);
}

#[test]
fn partial_file_fails_but_all_rows_in_reverse_order_apply() {
    let dir = directory();
    let catalog = dir.path().join(CATALOG);
    let source = r#"{"sourceLanguage":"en","strings":{"One":{},"Two":{}},"version":"1.0"}"#;
    fs::write(&catalog, source).unwrap();
    let report = success(cli(&dir).args(["export", "--locales", "de", "-o", "job.jsonl"]));
    assert_eq!(report["exported"], 2);
    let file = dir.path().join("job.jsonl");
    let raw = fs::read_to_string(&file).unwrap();
    let mut lines = raw.lines();
    let mut first: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    let mut second: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    first["values"] = json!({"de":"Eins"});
    second["values"] = json!({"de":"Zwei"});
    fs::write(&file, first.to_string()).unwrap();
    cli(&dir)
        .args(APPLY)
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("exactly one complete batch"));
    assert_eq!(fs::read_to_string(&catalog).unwrap(), source);

    fs::write(&file, format!("\u{feff}{second}\r\n{first}\r\n")).unwrap();
    success(cli(&dir).args(APPLY));
    let after: Value = serde_json::from_slice(&fs::read(catalog).unwrap()).unwrap();
    assert_eq!(
        after["strings"]["One"]["localizations"]["de"]["stringUnit"]["value"],
        "Eins"
    );
    assert_eq!(
        after["strings"]["Two"]["localizations"]["de"]["stringUnit"]["value"],
        "Zwei"
    );
}

#[test]
fn exported_job_cannot_apply_to_a_different_catalog_with_the_same_keys() {
    let dir = directory();
    let mut row = export(&dir);
    row["values"] = json!({"de":"Öffnen","fr":"Ouvrir"});
    fs::write(dir.path().join("job.jsonl"), row.to_string()).unwrap();
    let other = dir.path().join("Other.xcstrings");
    fs::write(&other, SOURCE).unwrap();
    cli(&dir)
        .args(APPLY)
        .arg(&other)
        .assert()
        .code(1)
        .stdout("");
    assert_eq!(fs::read_to_string(other).unwrap(), SOURCE);
    original(&dir);
}

#[test]
fn export_refuses_catalog_sidecar_existing_file_and_dangling_symlink_before_claiming() {
    let dir = directory();
    let sidecar = "Localizable.xcstrings.xcstrings-mcp.json";
    let existing = dir.path().join("existing.jsonl");
    fs::write(&existing, "untouched").unwrap();
    std::os::unix::fs::symlink(sidecar, dir.path().join("alias.jsonl")).unwrap();

    let refuse = |path: &str, error: &str| {
        cli(&dir)
            .args(["export", "--locales", "fr", "-o", path])
            .assert()
            .code(1)
            .stdout("")
            .stderr(contains(error.to_owned()));
    };
    refuse(CATALOG, "new .jsonl file");
    refuse(sidecar, "new .jsonl file");
    refuse("existing.jsonl", "already exists");
    refuse("alias.jsonl", "already exists");
    cli(&dir)
        .args(EXPORT)
        .args(["--glossary-path", "job.jsonl"])
        .assert()
        .code(1)
        .stderr(contains("glossary"));
    assert_eq!(fs::read_to_string(existing).unwrap(), "untouched");
    assert!(!dir.path().join(sidecar).exists());
    assert_eq!(status(&dir)["progress"]["reserved"], 0);
    original(&dir);
}

#[test]
fn failed_write_releases_only_new_claims() {
    let dir = directory();
    fs::create_dir(dir.path().join("job.jsonl.xcstrings-mcp.lock")).unwrap();
    cli(&dir)
        .args(EXPORT)
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("stable lock"));
    assert_eq!(status(&dir)["progress"]["reserved"], 0);
    let row = success(cli(&dir).args(["export", "--locales", "de,fr"]));
    let id = row["batch_id"].as_str().unwrap();
    cli(&dir)
        .args(["export", "--batch-id", id, "-o", "job.jsonl"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("stable lock"));
    assert_eq!(status(&dir)["progress"]["reserved"], 2);
    assert_eq!(success(cli(&dir).args(["export", "--batch-id", id])), row);
    assert!(!dir.path().join("job.jsonl").exists());
    original(&dir);
}

#[test]
fn invalid_options_report_errors_without_any_claim() {
    let dir = directory();
    cli(&dir)
        .arg("export")
        .assert()
        .code(2)
        .stderr(contains("--locales"));
    cli(&dir)
        .args(EXPORT)
        .args(["--batch-id", "another"])
        .assert()
        .code(2)
        .stderr(contains("cannot be used with"));
    cli(&dir)
        .args(EXPORT)
        .args(["--limit", "0"])
        .assert()
        .code(1)
        .stdout("");
    cli(&dir)
        .args(EXPORT)
        .args(["--limit", "10001"])
        .assert()
        .code(1)
        .stdout("");
    cli(&dir)
        .args(EXPORT)
        .args(["--lease-seconds", "0"])
        .assert()
        .code(1)
        .stdout("");
    cli(&dir)
        .args(EXPORT)
        .args(["--lease-seconds", "86401"])
        .assert()
        .code(1)
        .stdout("");
    assert_eq!(status(&dir)["progress"]["reserved"], 0);
    assert!(!dir.path().join("job.jsonl").exists());
    original(&dir);
}

#[test]
fn format_error_returns_validation_exit_and_leaves_every_locale_retryable() {
    let dir = directory();
    let catalog = dir.path().join(CATALOG);
    let source =
        r#"{"sourceLanguage":"en","strings":{"Open %@":{"comment":"File name"}},"version":"1.0"}"#;
    fs::write(&catalog, source).unwrap();
    let mut row = success(cli(&dir).args(["export", "--locales", "de,fr"]));
    assert_eq!(row["format_specifiers"], json!(["%@"]));
    assert_eq!(row["comment"], "File name");
    row["values"] = json!({"de":"%@ öffnen","fr":"Ouvrir"});
    let file = dir.path().join("job.jsonl");
    fs::write(&file, row.to_string()).unwrap();

    let result = cli(&dir).args(APPLY).assert().code(2);
    let report: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(report["accepted"], 0);
    assert_eq!(report["rejected"].as_array().unwrap().len(), 1);
    assert_eq!(report["rejected"][0]["id"], 1);
    assert_eq!(report["rejected"][0]["locale"], "fr");
    assert_eq!(fs::read_to_string(&catalog).unwrap(), source);
    let active = status(&dir);
    assert_eq!(active["progress"]["reserved"], 2);
    assert_eq!(active["progress"]["failed"], 1);

    row["values"]["fr"] = json!("Ouvrir %@");
    fs::write(file, row.to_string()).unwrap();
    success(cli(&dir).args(APPLY));
    let after = status(&dir);
    assert_eq!(after["progress"]["failed"], 0);
    assert_eq!(after["progress"]["reserved"], 0);
    assert_eq!(after["progress"]["pending_review"], 2);
}

#[test]
fn explicit_catalog_required_when_discovery_is_ambiguous() {
    let dir = directory();
    fs::write(dir.path().join("Other.xcstrings"), SOURCE).unwrap();
    cli(&dir)
        .args(EXPORT)
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("found 2 .xcstrings files"));
    assert!(!dir.path().join("job.jsonl").exists());
    let report = success(cli(&dir).args(EXPORT).arg(CATALOG));
    assert_eq!(report["exported"], 1);
    original(&dir);
}

#[test]
fn edits_between_preview_and_apply_require_a_new_batch() {
    let dir = directory();
    let mut row = export(&dir);
    row["values"] = json!({"de":"Öffnen","fr":"Ouvrir"});
    fs::write(dir.path().join("job.jsonl"), row.to_string()).unwrap();
    let preview = success(cli(&dir).args(APPLY).arg("--dry-run"));
    assert_eq!(preview["accepted"], 2);

    let file = dir.path().join(CATALOG);
    let modified = SOURCE.replace("\"Open\":{}", "\"Open\":{\"comment\":\"An open door\"}");
    fs::write(&file, &modified).unwrap();
    cli(&dir)
        .args(APPLY)
        .assert()
        .code(1)
        .stdout("")
        .stderr(contains("source, context or target changed"));
    assert_eq!(fs::read_to_string(file).unwrap(), modified);
    assert_eq!(status(&dir)["progress"]["reserved"], 2);
}
