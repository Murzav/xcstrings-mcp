//! A mistyped locale must not pass validation as "no issues found".

use std::path::Path;
use std::process::Output;

use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;
use xcstrings_mcp::XcStringsError;
use xcstrings_mcp::guidance_operation::GuidanceSnapshot;
use xcstrings_mcp::io::fs::FsFileStore;
use xcstrings_mcp::workflow_operation::{CatalogSnapshot, read::validate_catalog};

/// The source language "en" is in no entry: the key is the source text.
const CATALOG: &str = r#"{"sourceLanguage":"en","strings":{"Open":{"localizations":{"de":{"stringUnit":{"state":"translated","value":"Öffnen"}}}}},"version":"1.0"}"#;

fn validate(dir: &Path, locale: &str, extra: &[&str]) -> Output {
    let catalog = dir.join("Localizable.xcstrings");
    std::fs::write(&catalog, CATALOG).unwrap();
    Command::new(assert_cmd::cargo::cargo_bin!("xcstrings-mcp"))
        .arg("--glossary-path")
        .arg(dir.join("glossary.json"))
        .args(["validate", catalog.to_str().unwrap(), "--locale", locale])
        .args(extra)
        .output()
        .unwrap()
}

#[test]
fn cli_fails_for_a_locale_the_catalog_does_not_contain() {
    let dir = TempDir::new().unwrap();

    for extra in [&[][..], &["--json"]] {
        let output = validate(dir.path(), "zz", extra);

        assert_eq!(output.status.code(), Some(1));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "error: locale not found: zz\n"
        );
    }
}

#[test]
fn cli_accepts_present_locales_and_the_implicit_source_language() {
    let dir = TempDir::new().unwrap();

    for locale in ["de", "en"] {
        let output = validate(dir.path(), locale, &[]);

        assert_eq!(output.status.code(), Some(0), "{locale}");
        assert!(
            String::from_utf8(output.stdout)
                .unwrap()
                .ends_with("No validation issues found.\n"),
            "{locale}"
        );
    }
}

/// `validate_translations` and the CLI share this operation.
#[test]
fn shared_operation_reports_the_unknown_locale() {
    let dir = TempDir::new().unwrap();
    let catalog = dir.path().join("Localizable.xcstrings");
    std::fs::write(&catalog, CATALOG).unwrap();
    let store = FsFileStore::new();
    let snapshot = CatalogSnapshot::load(&store, &catalog).unwrap();
    let guidance = GuidanceSnapshot::load(&store, &dir.path().join("glossary.json"));

    let error = validate_catalog(&snapshot, &guidance, Some("zz"))
        .err()
        .unwrap();

    assert!(matches!(error, XcStringsError::LocaleNotFound(locale) if locale == "zz"));
}

#[test]
fn mcp_tool_refuses_the_unknown_locale() {
    let dir = TempDir::new().unwrap();
    let catalog = dir.path().join("Localizable.xcstrings");
    std::fs::write(&catalog, CATALOG).unwrap();
    let call = |id: u8, locale: &str| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
            "name": "validate_translations",
            "arguments": {"file_path": catalog, "locale": locale}
        }})
    };
    let messages = [
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "locale-test", "version": "1"}
        }}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        call(1, "zz"),
        call(2, "de"),
    ];
    let input: String = messages.iter().map(|line| format!("{line}\n")).collect();

    let output = Command::new(assert_cmd::cargo::cargo_bin!("xcstrings-mcp"))
        .arg("--glossary-path")
        .arg(dir.path().join("glossary.json"))
        .write_stdin(input)
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let responses: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let result = |id: u8| &responses.iter().find(|line| line["id"] == id).unwrap()["result"];
    assert_eq!(result(1)["isError"], true);
    assert_eq!(result(1)["content"][0]["text"], "locale not found: zz");
    assert_ne!(result(2)["isError"], true);
}
