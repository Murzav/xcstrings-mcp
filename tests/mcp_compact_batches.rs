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

fn catalog_with(strings: Value) -> TempDir {
    let dir = TempDir::new().unwrap();
    let catalog = json!({"sourceLanguage":"en","version":"1.0","strings":strings});
    fs::write(dir.path().join("UI.xcstrings"), catalog.to_string()).unwrap();
    dir
}

#[test]
fn compact_advance_skips_active_leases_and_resumes_with_fresh_ids() {
    let dir = catalog_with(json!({"Open":{},"Close":{},"Save":{},"Cancel":{}}));
    session(&dir, |call| {
        let held = call("get_translation_batch", json!({"locales":["de"],"limit":1}));
        let first = call("get_translation_batch", json!({"locales":["de"],"limit":2}));
        let applied = call(
            "submit_translation_batch",
            json!({
                "batch_id":first["batch_id"],"locale":"de","values_by_id":{"1":"Schließen","2":"Speichern"},
                "next_batch":{"compact":true,"limit":1,"lease_seconds":86400}
            }),
        );
        assert_eq!(applied["committed"], true, "{applied}");
        assert_eq!(applied["accepted"], 2);
        assert_eq!(applied["rejected"], json!([]));
        assert_eq!(applied["dry_run"], false);
        assert_eq!(applied["guidance"]["issues"], json!([]));
        let next = &applied["next_batch"];
        assert_ne!(next["batch_id"], first["batch_id"]);
        assert_eq!(next["targets"], json!(["de"]));
        assert_eq!(next["items"], json!([{"id":1,"key":"Cancel"}]));
        assert_eq!(next["progress"]["reserved"], 2);
        assert_eq!(next["progress"]["pending_review"], 2);
        let resumed = call(
            "resume_translation_batch",
            json!({"batch_id":next["batch_id"],"compact":true}),
        );
        assert_eq!(&resumed, next);
        let last = call(
            "submit_translation_batch",
            json!({
                "batch_id":next["batch_id"],"locale":"de","values_by_id":{"1":"Abbrechen"},"next_batch":{}
            }),
        );
        assert_eq!(last["committed"], true, "{last}");
        let end = &last["next_batch"];
        assert_eq!(end.get("batch_id"), Some(&Value::Null));
        assert_eq!(end["items"], json!([]));
        assert_eq!(
            end["progress"],
            json!({
                "total":4,"completed":3,"remaining":1,"pending_review":3,
                "reserved":1,"blocked":0,"stale_keys":0,"failed":0
            })
        );
        assert_eq!(end["active_batches"], held["active_batches"]);
        let done = call(
            "submit_translation_batch",
            json!({
                "batch_id":held["batch_id"],"locale":"de","values_by_id":{"1":"Öffnen"},
                "next_batch":{"compact":true,"limit":10000}
            }),
        );
        assert_eq!(done["committed"], true, "{done}");
        let terminal = &done["next_batch"];
        assert_eq!(terminal.get("batch_id"), Some(&Value::Null));
        assert_eq!(terminal["items"], json!([]));
        assert_eq!(terminal["progress"]["remaining"], 0);
        assert_eq!(terminal["active_batches"], json!([]));
        assert_eq!(
            call("get_translation_status", json!({})),
            json!({"active_batches":[]})
        );

        let written: Value =
            serde_json::from_slice(&fs::read(dir.path().join("UI.xcstrings")).unwrap()).unwrap();
        let draft = |value| json!({"localizations":{"de":{"stringUnit":{"state":"needs_review","value":value}}}});
        assert_eq!(
            written["strings"],
            json!({
                "Open":draft("Öffnen"),"Close":draft("Schließen"),"Save":draft("Speichern"),"Cancel":draft("Abbrechen")
            })
        );
    });
}

#[test]
fn advance_inherits_all_requested_locales_and_defaults_to_forty_full_keys() {
    let mut strings = json!({"Open":{"localizations":{"fr":{"stringUnit":{"state":"translated","value":"Ouvrir"}}}}});
    for id in 1..=41 {
        strings[format!("Key {id}")] = json!({});
    }
    let dir = catalog_with(strings);
    session(&dir, |call| {
        let first = call(
            "get_translation_batch",
            json!({"locales":["de","fr"],"limit":1,"compact":true}),
        );
        assert_eq!(first["targets"], json!(["de"]));
        let response = call(
            "submit_translation_batch",
            json!({
                "batch_id":first["batch_id"],"translations":[{"id":1,"values":{"de":"Öffnen"}}],"next_batch":{}
            }),
        );
        assert_eq!(response["committed"], true, "{response}");
        let next = &response["next_batch"];
        assert_eq!(next["items"].as_array().unwrap().len(), 40);
        assert_eq!(
            next["items"][39],
            json!({"id":40,"key":"Key 40","text":"Key 40","targets":["de","fr"]})
        );
        assert_eq!(next["progress"]["reserved"], 80);
        assert_eq!(next["progress"]["remaining"], 82);
    });
}

#[test]
fn advance_rejects_bad_options_and_changed_inputs_before_writing_or_claiming() {
    let dir = catalog_with(json!({"Save":{},"Close":{}}));
    let path = dir.path().join("UI.xcstrings");
    let before = fs::read(&path).unwrap();
    session(&dir, |call| {
        let first = call("get_translation_batch", json!({"locales":["de"],"limit":1}));
        let status = call("get_translation_status", json!({}));
        let submit = |next: Value, dry: bool| {
            json!({
                "batch_id":first["batch_id"],"locale":"de","values_by_id":{"1":"Speichern"},
                "next_batch":next,"dry_run":dry
            })
        };
        let preview = call("submit_translation_batch", submit(json!({}), true));
        assert!(
            preview["error"].as_str().unwrap().contains("dry_run"),
            "{preview}"
        );
        for invalid in [json!([1, 1800, true, true]), Value::Null] {
            let refusal = call("submit_translation_batch", submit(invalid, false));
            assert!(
                refusal["error"]
                    .as_str()
                    .unwrap()
                    .contains("next_batch must be an object"),
                "{refusal}"
            );
        }
        for invalid in [
            json!({"limit":0}),
            json!({"limit":10001}),
            json!({"lease_seconds":0}),
            json!({"lease_seconds":86401}),
        ] {
            let error = call("submit_translation_batch", submit(invalid, false));
            assert!(
                error["error"]
                    .as_str()
                    .unwrap()
                    .contains("limit must be 1..=10000"),
                "{error}"
            );
        }
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(call("get_translation_status", json!({})), status);

        let mut changed: Value = serde_json::from_slice(&before).unwrap();
        changed["strings"]["Save"]["comment"] = json!("Toolbar");
        fs::write(&path, changed.to_string()).unwrap();
        let stale = call(
            "submit_translation_batch",
            submit(json!({"defer_advisories":true}), false),
        );
        assert_eq!(
            stale,
            json!({"error":"invalid format: source, context or target changed; release and claim a new batch"})
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), changed.to_string());
        assert_eq!(call("get_translation_status", json!({})), status);
    });
}

#[test]
fn deferring_advice_never_bypasses_validation_or_partially_commits_locales() {
    let dir = catalog_with(json!({"Open %@":{},"Close":{}}));
    let path = dir.path().join("UI.xcstrings");
    let before = fs::read(&path).unwrap();
    session(&dir, |call| {
        let first = call(
            "get_translation_batch",
            json!({"locales":["de","fr"],"limit":1}),
        );
        let submit = |fr: &str| {
            json!({
                "batch_id":first["batch_id"],"translations":[{"id":1,"values":{"de":"Öffne %@","fr":fr}}],
                "next_batch":{"defer_advisories":true}
            })
        };
        let invalid = call("submit_translation_batch", submit("Ouvrir"));
        assert_eq!(invalid["committed"], false, "{invalid}");
        assert_eq!(invalid["accepted"], 0);
        assert_eq!(invalid["rejected"].as_array().unwrap().len(), 1);
        assert_eq!(invalid["rejected"][0]["id"], 1);
        assert_eq!(invalid["rejected"][0]["locale"], "fr");
        assert_eq!(invalid["rejected"][0]["code"], "invalid_translation");
        assert_eq!(invalid.get("next_batch"), None);
        assert_eq!(fs::read(&path).unwrap(), before);
        let status = call("get_translation_status", json!({"locales":["de","fr"]}));
        assert_eq!(status["progress"]["reserved"], 2);
        assert_eq!(status["progress"]["failed"], 1);
        assert_eq!(status["active_batches"][0]["batch_id"], first["batch_id"]);
        let retry = call("submit_translation_batch", submit("Ouvrir %@"));
        assert_eq!(retry["committed"], true, "{retry}");
        assert_eq!(retry["accepted"], 2);
        assert_eq!(retry["next_batch"]["progress"]["failed"], 0);
        assert_eq!(
            retry["next_batch"]["items"],
            json!([{"id":1,"key":"Close","text":"Close","targets":["de","fr"]}])
        );
    });
}

#[test]
fn advance_pauses_for_each_advisory_and_preserves_it_on_explicit_retry() {
    let dir = catalog_with(json!({"100% Local Storage":{},"Save":{},"Close":{}}));
    let terms = json!({"schema_version":2,"terms":[
        {"id":"save","source_locale":"en","target_locale":"de","source":"Save","preferred":["Speichern"]}
    ]});
    fs::write(dir.path().join("glossary.json"), terms.to_string()).unwrap();
    let path = dir.path().join("UI.xcstrings");
    session(&dir, |call| {
        let first = call("get_translation_batch", json!({"locales":["de"],"limit":1}));
        let mut check = |batch: &Value, value: &str| {
            let before = fs::read(&path).unwrap();
            let status = call("get_translation_status", json!({}));
            let mut submit = json!({"batch_id":batch["batch_id"],"locale":"de","values_by_id":{"1":value},"next_batch":{"limit":1}});
            let preview = call("submit_translation_batch", submit.clone());
            assert_eq!(preview["committed"], false, "{preview}");
            assert_eq!(preview["review_required"], true);
            assert_eq!(preview["dry_run"], true);
            assert_eq!(preview["accepted"], 1);
            assert_eq!(preview.get("next_batch"), None);
            assert_eq!(fs::read(&path).unwrap(), before);
            assert_eq!(call("get_translation_status", json!({})), status);
            submit["next_batch"]["defer_advisories"] = json!(true);
            let retry = call("submit_translation_batch", submit);
            assert_eq!(retry["committed"], true, "{retry}");
            assert_eq!(retry["dry_run"], false);
            assert_eq!(retry.get("warnings"), preview.get("warnings"));
            assert_eq!(retry["guidance"], preview["guidance"]);
            retry
        };
        let warning = check(&first, "100% lokaler Speicher");
        assert_eq!(
            warning["warnings"][0]["issue_type"],
            "ambiguous_format_sequence_mismatch"
        );
        assert_eq!(warning["guidance"]["issues"], json!([]));
        let glossary = check(&warning["next_batch"], "Sichern");
        assert_eq!(glossary.get("warnings"), None);
        assert_eq!(
            glossary["guidance"]["issues"][0]["code"],
            "glossary_preferred_missing"
        );
        assert_eq!(
            glossary["next_batch"]["items"],
            json!([{"id":1,"key":"Close","text":"Close","targets":["de"]}])
        );
    });
}

#[path = "mcp_compact_batches/model_view.rs"]
mod model_view;
