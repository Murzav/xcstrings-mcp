//! CLI `migrate --extraction-state` and MCP `import_strings.extraction_state` (#33).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use serde_json::{Value, json};
use tempfile::TempDir;

const EXIT_USAGE: i32 = 2;

const FOLLOWERS_STRINGSDICT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>followers_count</key>
	<dict>
		<key>NSStringLocalizedFormatKey</key>
		<string>%#@followers@</string>
		<key>followers</key>
		<dict>
			<key>NSStringFormatSpecTypeKey</key>
			<string>NSStringPluralRuleType</string>
			<key>NSStringFormatValueTypeKey</key>
			<string>lld</string>
			<key>one</key>
			<string>%lld follower</string>
			<key>other</key>
			<string>%lld followers</string>
		</dict>
	</dict>
</dict>
</plist>
"#;

/// Legacy inputs in `--files` order: en `.strings`, en `.stringsdict`, de `.strings`
/// (the de file holds `profile.delete`, a key missing from the source locale).
struct LegacyProject {
    _dir: TempDir,
    en_strings: PathBuf,
    en_stringsdict: PathBuf,
    de_strings: PathBuf,
    output: PathBuf,
}

fn legacy_project() -> LegacyProject {
    let dir = TempDir::new().unwrap();
    let en = dir.path().join("en.lproj");
    let de = dir.path().join("de.lproj");
    fs::create_dir_all(&en).unwrap();
    fs::create_dir_all(&de).unwrap();
    let en_strings = en.join("Localizable.strings");
    let en_stringsdict = en.join("Localizable.stringsdict");
    let de_strings = de.join("Localizable.strings");
    fs::write(
        &en_strings,
        "\"profile.edit\" = \"Edit Profile\";\n\"profile.logout\" = \"Log Out\";\n",
    )
    .unwrap();
    fs::write(&en_stringsdict, FOLLOWERS_STRINGSDICT).unwrap();
    fs::write(
        &de_strings,
        "\"profile.edit\" = \"Profil bearbeiten\";\n\"profile.delete\" = \"Konto löschen\";\n",
    )
    .unwrap();
    let output = dir.path().join("Localizable.xcstrings");
    LegacyProject {
        _dir: dir,
        en_strings,
        en_stringsdict,
        de_strings,
        output,
    }
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn migrate_args<'a>(project: &'a LegacyProject, extra: &[&'a str]) -> Vec<&'a str> {
    [
        "migrate",
        "--source-language",
        "en",
        "-o",
        path(&project.output),
        "--files",
        path(&project.en_strings),
        path(&project.en_stringsdict),
        path(&project.de_strings),
    ]
    .into_iter()
    .chain(extra.iter().copied())
    .collect()
}

fn written_states(output: &Path) -> Vec<(String, Value)> {
    let catalog: Value = serde_json::from_str(&fs::read_to_string(output).unwrap()).unwrap();
    catalog["strings"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, entry)| (key.clone(), entry["extractionState"].clone()))
        .collect()
}

fn states(expected: [(&str, &str); 4]) -> Vec<(String, Value)> {
    expected
        .into_iter()
        .map(|(key, state)| (key.to_owned(), json!(state)))
        .collect()
}

// ── CLI ──

#[test]
fn cli_migrate_defaults_every_created_key_to_migrated() {
    let project = legacy_project();

    cargo_bin_cmd!("xcstrings-mcp")
        .args(migrate_args(&project, &[]))
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "Extraction state for new keys: migrated",
        ));

    assert_eq!(
        written_states(&project.output),
        states([
            ("profile.edit", "migrated"),
            ("profile.logout", "migrated"),
            ("followers_count", "migrated"),
            ("profile.delete", "migrated"),
        ])
    );
}

#[test]
fn cli_migrate_manual_marks_every_created_key_manual() {
    let project = legacy_project();

    cargo_bin_cmd!("xcstrings-mcp")
        .args(migrate_args(&project, &["--extraction-state", "manual"]))
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "Extraction state for new keys: manual",
        ));

    assert_eq!(
        written_states(&project.output),
        states([
            ("profile.edit", "manual"),
            ("profile.logout", "manual"),
            ("followers_count", "manual"),
            ("profile.delete", "manual"),
        ])
    );
}

#[test]
fn cli_migrate_rejects_unknown_extraction_state_without_writing() {
    let project = legacy_project();

    cargo_bin_cmd!("xcstrings-mcp")
        .args(migrate_args(&project, &["--extraction-state", "bogus"]))
        .assert()
        .code(EXIT_USAGE)
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains(
            "invalid value 'bogus' for '--extraction-state <EXTRACTION_STATE>'",
        ))
        .stderr(predicate::str::contains(
            "[possible values: migrated, manual]",
        ));

    assert!(!project.output.exists());
}

#[test]
fn cli_migrate_manual_merge_marks_only_new_keys_manual() {
    let project = legacy_project();
    cargo_bin_cmd!("xcstrings-mcp")
        .args([
            "migrate",
            "--source-language",
            "en",
            "-o",
            path(&project.output),
            "--files",
            path(&project.en_strings),
        ])
        .assert()
        .success();

    cargo_bin_cmd!("xcstrings-mcp")
        .args(migrate_args(&project, &["--extraction-state", "manual"]))
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "2 keys already exist in output, skipped",
        ));

    assert_eq!(
        written_states(&project.output),
        states([
            ("profile.edit", "migrated"),
            ("profile.logout", "migrated"),
            ("followers_count", "manual"),
            ("profile.delete", "manual"),
        ])
    );
}

#[test]
fn cli_migrate_json_reports_applied_extraction_state() {
    let project = legacy_project();
    let mut args = vec!["--json"];
    args.extend(migrate_args(
        &project,
        &["--extraction-state", "manual", "--dry-run"],
    ));

    let assert = cargo_bin_cmd!("xcstrings-mcp")
        .args(args)
        .assert()
        .success();

    let report: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    assert_eq!(
        report,
        json!({
            "output_path": path(&project.output),
            "source_language": "en",
            "total_keys": 4,
            "locales_imported": [
                {"locale": "en", "keys_count": 3},
                {"locale": "de", "keys_count": 2}
            ],
            "plural_keys": 1,
            "warnings": ["key 'profile.delete' found in locale 'de' but not in source — adding"],
            "dry_run": true,
            "extraction_state": "manual"
        })
    );
    assert!(!project.output.exists());
}

#[test]
fn cli_migrate_json_reports_default_extraction_state() {
    let project = legacy_project();
    let mut args = vec!["--json"];
    args.extend(migrate_args(&project, &["--dry-run"]));

    let assert = cargo_bin_cmd!("xcstrings-mcp")
        .args(args)
        .assert()
        .success();

    let report: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    assert_eq!(report["extraction_state"], "migrated");
}

#[test]
fn cli_migrate_help_documents_extraction_state() {
    cargo_bin_cmd!("xcstrings-mcp")
        .args(["migrate", "--help"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "--extraction-state <EXTRACTION_STATE>",
        ))
        // Both phrases appear only in the flag's own doc comment, not in the
        // "Possible values" list, so dropping that comment turns this red.
        .stdout(predicate::str::contains(
            "extractionState for keys created by this run",
        ))
        .stdout(predicate::str::contains(
            "Keys already in the output keep their state",
        ))
        .stdout(predicate::str::contains("[default: migrated]"));
}

// ── MCP ──

fn run_mcp(frames: &[Value]) -> Vec<Value> {
    let dir = TempDir::new().unwrap();
    let mut child = Command::new(assert_cmd::cargo::cargo_bin!("xcstrings-mcp"))
        .arg("--glossary-path")
        .arg(dir.path().join("glossary.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        for frame in frames {
            writeln!(stdin, "{}", serde_json::to_string(frame).unwrap()).unwrap();
        }
    }
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn session(request: Value) -> Vec<Value> {
    run_mcp(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28","capabilities":{},"clientInfo":{"name":"issue-33-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        request,
    ])
}

#[test]
fn mcp_import_strings_schema_offers_optional_extraction_state_choice() {
    let responses = session(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}));
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    let schema = &tools
        .iter()
        .find(|tool| tool["name"] == "import_strings")
        .unwrap()["inputSchema"];
    let validator = jsonschema::options().build(schema).unwrap();
    let call = |state: &str| json!({"directory":"/app","source_language":"en","output_path":"/app/L.xcstrings","extraction_state":state});

    let verdicts = ["migrated", "manual", "stale", "Manual", "bogus", ""]
        .map(|state| validator.is_valid(&call(state)));

    assert_eq!(tools.len(), 32);
    assert_eq!(
        schema["required"],
        json!(["source_language", "output_path"])
    );
    assert_eq!(
        schema["properties"]["extraction_state"]["default"],
        "migrated"
    );
    // This text is what MCP clients see; pin it whole so the merge-semantics
    // sentence cannot be dropped or inverted unnoticed.
    assert_eq!(
        schema["properties"]["extraction_state"]["description"],
        "extractionState for keys created by this import. \"manual\" is required\n\
         for Xcode string symbol generation. Keys already in output_path keep\n\
         their state."
    );
    assert_eq!(verdicts, [true, true, false, false, false, false]);
    assert!(validator.is_valid(
        &json!({"directory":"/app","source_language":"en","output_path":"/app/L.xcstrings"})
    ));
}

#[test]
fn mcp_import_strings_manual_writes_manual_and_echoes_it() {
    let project = legacy_project();

    let responses = session(json!({
        "jsonrpc":"2.0",
        "id":3,
        "method":"tools/call",
        "params":{
            "name":"import_strings",
            "arguments":{
                "file_paths":[
                    path(&project.en_strings),
                    path(&project.en_stringsdict),
                    path(&project.de_strings)
                ],
                "source_language":"en",
                "output_path":path(&project.output),
                "extraction_state":"manual"
            }
        }
    }));

    let result = &responses[1]["result"];
    let report: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["isError"], false);
    assert_eq!(report["extraction_state"], "manual");
    assert_eq!(
        written_states(&project.output),
        states([
            ("profile.edit", "manual"),
            ("profile.logout", "manual"),
            ("followers_count", "manual"),
            ("profile.delete", "manual"),
        ])
    );
}
