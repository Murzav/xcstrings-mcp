//! Compact MCP replies must leave reservations and native submission checks intact.
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn session(dir: &TempDir, run: impl FnOnce(&mut dyn FnMut(&str, Value) -> Value)) {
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
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"compact","version":"1"}
    }});
    let initialized = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    writeln!(stdin, "{init}\n{initialized}").unwrap();
    assert_eq!(read()["id"], 0);
    run(&mut |name, mut arguments| {
        arguments["file_path"] = json!("UI.xcstrings");
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{ "name":name, "arguments":arguments }});
        writeln!(stdin, "{request}").unwrap();
        let reply = read();
        let text = reply["result"]["content"][0]["text"].as_str().unwrap();
        if reply["result"]["isError"] == true {
            return json!({"error":text});
        }
        serde_json::from_str(text).unwrap()
    });
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn compact_claim_and_resume_preserve_guidance_and_restore_full_examples() {
    let dir = TempDir::new().unwrap();
    let catalog = json!({"sourceLanguage":"en","version":"1.0","strings":{
        "Open %@":{"comment":"button","localizations":{"fr":{"stringUnit":{"state":"translated","value":"Ouvrir %@"}}}},
        "menu.save":{"localizations":{"en":{"stringUnit":{"state":"translated","value":"Save"}}}}
    }});
    let path = dir.path().join("UI.xcstrings");
    fs::write(&path, catalog.to_string()).unwrap();
    let terms = json!({"schema_version":2,"terms":[
        {"id":"save","source_locale":"en","target_locale":"de","source":"Save","preferred":["Speichern"]}
    ]});
    fs::write(dir.path().join("glossary.json"), terms.to_string()).unwrap();
    session(&dir, |call| {
        let compact = call(
            "get_translation_batch",
            json!({"locales":["de"],"compact":true}),
        );
        assert_eq!(compact["targets"], json!(["de"]), "{compact}");
        assert_eq!(
            compact["items"],
            json!([
                {"id":1,"key":"Open %@","comment":"button","format_specifiers":["%@"]},
                {"id":2,"key":"menu.save","text":"Save","glossary":{"de":[{"id":"save","source":"Save","preferred":["Speichern"]}]}}
            ])
        );
        let id = &compact["batch_id"];
        let full = call("resume_translation_batch", json!({"batch_id":id}));
        assert_eq!(full.get("targets"), None);
        assert_eq!(
            full["items"][0],
            json!({
                "id":1,"key":"Open %@","text":"Open %@","targets":["de"],"comment":"button",
                "format_specifiers":["%@"],"examples":[{"locale":"fr","value":"Ouvrir %@"}]
            })
        );
        let again = call(
            "resume_translation_batch",
            json!({"batch_id":id,"compact":true}),
        );
        assert_eq!(again["targets"], compact["targets"]);
        assert_eq!(again["items"], compact["items"]);

        let mut submit =
            json!({"batch_id":id,"locale":"de","values_by_id":{"2":"Speichern","1":"Öffnen"}});
        let invalid = call("submit_translation_batch", submit.clone());
        assert_eq!(invalid["accepted"], 0);
        assert_eq!(invalid["rejected"][0]["id"], 1);
        submit["values_by_id"]["1"] = json!("Öffne %@");
        submit["dry_run"] = json!(true);
        let preview = call("submit_translation_batch", submit.clone());
        assert_eq!(preview["accepted"], 2);
        assert_eq!(preview["dry_run"], true);
        assert_eq!(fs::read_to_string(&path).unwrap(), catalog.to_string());

        submit["dry_run"] = json!(false);
        let applied = call("submit_translation_batch", submit);
        assert_eq!(applied["accepted"], 2);
        assert_eq!(applied["rejected"], json!([]));
        let written: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut expected = catalog;
        expected["strings"]["Open %@"]["localizations"]["de"] =
            json!({"stringUnit":{"state":"needs_review","value":"Öffne %@"}});
        expected["strings"]["menu.save"]["localizations"]["de"] =
            json!({"stringUnit":{"state":"needs_review","value":"Speichern"}});
        assert_eq!(written, expected);
    });
}

#[test]
fn mixed_targets_stay_on_items_and_reject_single_locale_submission() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("UI.xcstrings");
    let catalog = json!({"sourceLanguage":"en","version":"1.0","strings":{
        "Open":{"localizations":{"fr":{"stringUnit":{"state":"translated","value":"Ouvrir"}}}},
        "Close":{}
    }});
    fs::write(&path, catalog.to_string()).unwrap();

    session(&dir, |call| {
        let compact = call(
            "get_translation_batch",
            json!({"locales":["de","fr"],"compact":true}),
        );
        assert_eq!(compact.get("targets"), None);
        assert_eq!(
            compact["items"],
            json!([
                {"id":1,"key":"Open","targets":["de"]},
                {"id":2,"key":"Close","targets":["de","fr"]}
            ])
        );
        let invalid = call(
            "submit_translation_batch",
            json!({
                "batch_id":compact["batch_id"],"locale":"de","values_by_id":{"1":"Öffnen","2":"Schließen"}
            }),
        );
        assert_eq!(
            invalid,
            json!({"error":"invalid format: missing fr for item 2"})
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), catalog.to_string());
    });
}

#[test]
fn shared_target_is_inferred_from_remaining_forms_and_preserves_plural_paths() {
    let dir = TempDir::new().unwrap();
    let unit = |value| json!({"stringUnit":{"state":"translated","value":value}});
    let catalog = json!({"sourceLanguage":"en","version":"1.0","strings":{
        "files":{"localizations":{
            "en":{"variations":{"plural":{"one":unit("File"),"other":unit("Files")}}},
            "es":{"variations":{"plural":{"one":unit("Archivo"),"many":unit("Archivos"),"other":unit("Archivos")}}}
        }}
    }});
    fs::write(dir.path().join("UI.xcstrings"), catalog.to_string()).unwrap();
    session(&dir, |call| {
        let request = json!({"locales":["de","es"],"compact":true});
        let claim = call("get_translation_batch", request.clone());
        assert_eq!(claim["targets"], json!(["de"]), "{claim}");
        assert_eq!(
            claim["items"],
            json!([
                {"id":1,"key":"files","text":"File","path":[{"plural":"one"}]},
                {"id":2,"key":"files","text":"Files","path":[{"plural":"other"}]}
            ])
        );
        let empty = call("get_translation_batch", request);
        assert_eq!(empty["items"], json!([]));
        assert_eq!(empty["batch_id"], Value::Null);
        assert_eq!(empty.get("targets"), None);
    });
}

#[test]
fn report_defaults_are_read_only_and_reservations_invalidate_the_page() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("UI.xcstrings");
    let strings = (1..=21)
        .map(|id| (format!("Key {id}"), json!({})))
        .collect::<serde_json::Map<_, _>>();
    let catalog = json!({"sourceLanguage":"en","version":"1.0","strings":strings}).to_string();
    fs::write(&path, &catalog).unwrap();
    session(&dir, |call| {
        let first = call("check_translations", json!({"locales":["de"]}));
        assert_eq!(first["total_problems"], 21);
        assert_eq!(first["next_offset"], 20);
        assert_eq!(first["problems"].as_array().unwrap().len(), 20);
        let claim = call("get_translation_batch", json!({"locales":["de"],"limit":1}));
        let stale = call(
            "check_translations",
            json!({"locales":["de"],"offset":20,"expected_report_version":first["report_version"]}),
        );
        assert!(
            stale["error"]
                .as_str()
                .unwrap()
                .contains("report_version_mismatch")
        );
        let status = call("get_translation_status", json!({"locales":["de"]}));
        assert_eq!(status["progress"]["reserved"], 1);
        let released = call(
            "release_translation_batch",
            json!({"batch_id":claim["batch_id"]}),
        );
        assert_eq!(released["released"], true);
        assert_eq!(call("check_translations", json!({"locales":["de"]})), first);
    });
    assert_eq!(fs::read_to_string(path).unwrap(), catalog);
}
