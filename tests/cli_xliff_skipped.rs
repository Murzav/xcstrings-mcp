//! The command line names what an export or an import left out.

#[path = "support/workflow_fixture.rs"]
mod workflow_fixture;

use assert_cmd::Command;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Output};
use tempfile::TempDir;

const CATALOG: &str = r#"{"sourceLanguage":"en","strings":{"bad":{"localizations":{"en":{"stringUnit":{"state":"translated","value":"\u0007"}}}},"brand":{"shouldTranslate":false},"good":{}},"version":"1.0"}"#;
const REASON: &str = "catalog text contains a character forbidden by XML 1.0";

fn run(args: &[&str]) -> Output {
    Command::cargo_bin("xcstrings-mcp")
        .unwrap()
        .args(args)
        .output()
        .unwrap()
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[test]
fn export_lists_skipped_keys_and_signals_them() {
    let temp = TempDir::new().unwrap();
    let catalog = temp.path().join("L.xcstrings");
    let xliff = temp.path().join("de.xliff");
    fs::write(&catalog, CATALOG).unwrap();
    let args = [
        "export",
        text(&catalog),
        "--locale",
        "de",
        "--output",
        text(&xliff),
    ];

    let output = run(&args);

    assert_eq!(output.status.code(), Some(2));
    let expected = format!("  skipped key \"bad\": {REASON}\n");
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains(&expected)
    );
    let written = fs::read_to_string(&xliff).unwrap();
    assert_eq!(written.matches("<trans-unit ").count(), 1);
    assert!(written.contains(r#"<trans-unit id="good""#));

    fs::remove_file(&xliff).unwrap();
    let output = run(&[&["--json"], &args[..]].concat());

    assert_eq!(output.status.code(), Some(2));
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["exported_count"], 1);
    assert_eq!(
        result["skipped"],
        json!([{"key": "bad", "message": REASON}])
    );
}

#[test]
fn import_lists_units_of_untranslatable_keys() {
    let temp = TempDir::new().unwrap();
    let catalog = temp.path().join("L.xcstrings");
    let xliff = temp.path().join("de.xliff");
    fs::write(&catalog, CATALOG).unwrap();
    fs::write(
        &xliff,
        r#"<xliff version="1.2"><file original="L.xcstrings" source-language="en" target-language="de"><body><trans-unit id="brand"><source>brand</source><target>Marke</target></trans-unit><trans-unit id="good"><source>good</source><target>gut</target></trans-unit></body></file></xliff>"#,
    )
    .unwrap();

    let output = run(&[
        "import",
        text(&catalog),
        "--xliff",
        text(&xliff),
        "--source-versions",
        &workflow_fixture::import_versions(&catalog, &xliff),
    ]);

    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8(output.stderr).unwrap().contains(
        "  skipped unit \"brand\" [not_translatable]: catalog key has shouldTranslate=false\n"
    ));
    let written: Value = serde_json::from_slice(&fs::read(&catalog).unwrap()).unwrap();
    assert_eq!(
        written["strings"]["brand"],
        json!({"shouldTranslate": false})
    );
    assert_eq!(
        written["strings"]["good"]["localizations"]["de"]["stringUnit"]["value"],
        "gut"
    );
}
