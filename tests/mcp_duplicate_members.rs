//! Exercise the wire format: constructing arguments with json! would already
//! collapse the duplicates we need to catch.
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const SOURCE: &str = r#"{"sourceLanguage":"en","strings":{"Open":{}},"version":"1.0"}"#;

fn test_submission(fields: &str) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Localizable.xcstrings");
    fs::write(&file, SOURCE).unwrap();
    let mut child = Command::new(assert_cmd::cargo::cargo_bin!("xcstrings-mcp"))
        .current_dir(dir.path())
        .arg("--no-shared-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut read = || -> Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
    let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"duplicates","version":"1"}
    }});
    let initialized = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let claim = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"get_translation_batch","arguments":{"file_path":file,"locales":["de"]}
    }});
    writeln!(stdin, "{init}\n{initialized}\n{claim}").unwrap();
    assert_eq!(read()["id"], 0);
    let response = read();
    let batch: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(batch["items"][0]["targets"], json!(["de"]));
    let frame = |id: &str, fields: &str| {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
            "name":"submit_translation_batch","arguments":{
                "file_path":file,"batch_id":batch["batch_id"],"FIELDS":null
            }
        }})
        .to_string()
        .replace(r#""FIELDS":null"#, fields)
    };

    let invalid = frame("bad", fields);
    let ping = json!({"jsonrpc":"2.0","id":3,"method":"ping"});
    writeln!(stdin, "not json\n\n\u{feff}{invalid}\r\n{ping}").unwrap();
    let mut replies = [read(), read()];
    replies.sort_by_key(|r| r["id"].is_number());
    assert_eq!(
        replies[0],
        json!({"jsonrpc":"2.0","id":"bad","error":{
            "code":-32600,"message":"Duplicate JSON member in tool call"
        }})
    );
    assert_eq!(replies[1], json!({"jsonrpc":"2.0","id":3,"result":{}}));
    assert_eq!(fs::read_to_string(&file).unwrap(), SOURCE);

    // Reuse the same reservation and connection after rejection.
    let valid = frame(
        "retry",
        r#""translations":[{"id":1,"values":{"d\u0065":"Öffnen"}}]"#,
    );
    writeln!(stdin, "{valid}").unwrap();
    let response = read();
    assert_eq!(response["id"], "retry");
    let result: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["accepted"], 1);
    let catalog: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(
        catalog["strings"]["Open"]["localizations"],
        json!({
            "de":{"stringUnit":{"state":"needs_review","value":"Öffnen"}}
        })
    );
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn rejects_duplicate_locale_before_saving() {
    test_submission(r#""translations":[{"id":1,"values":{"de":"1st","de":"2nd"}}]"#);
}

#[test]
fn rejects_escaped_duplicate_locale_across_read_buffers() {
    let first = "a".repeat(32 * 1024);
    test_submission(&format!(
        r#""translations":[{{"id":1,"values":{{"de":"{first}","d\u0065":"2nd"}}}}]"#
    ));
}

#[test]
fn rejects_duplicate_row_field_before_saving() {
    test_submission(r#""translations":[{"id":2,"\u0069d":1,"values":{"de":"Öffnen"}}]"#);
}

#[test]
fn rejects_escaped_duplicate_compact_id_before_saving() {
    test_submission(r#""locale":"de","values_by_id":{"1":"Erste","\u0031":"Zweite"}"#);
}
