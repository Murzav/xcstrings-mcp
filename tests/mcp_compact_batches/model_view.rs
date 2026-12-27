use super::{catalog_with, session};
use serde_json::{Value, json};
use std::fs;

fn assert_view(batch: &Value, count: usize, text: &str, details: Value) {
    assert_eq!(batch.get("items"), None, "{batch}");
    assert_eq!(batch["item_count"], count, "{batch}");
    assert_eq!(batch["model_text"], text);
    assert_eq!(batch["details"], details);
}

#[test]
fn ten_entries_per_line_keep_escaped_text_and_decimal_ids_across_lines() {
    let dir = catalog_with(json!({
        "A":{}, "B":{}, "C":{}, "D":{}, "E":{}, "F":{}, "G":{}, "H":{}, "I":{},
        "Рядок\n\"два\"\\🦀":{}, "Final":{"comment":"Last button"}
    }));
    session(&dir, |call| {
        let page = call(
            "get_translation_batch",
            json!({"locales":["de"],"limit":10,"model_view":true}),
        );
        let first = r#"[1,"A","B","C","D","E","F","G","H","I","Рядок\n\"два\"\\🦀"]"#;
        assert_view(&page, 10, first, json!({}));
        let release = call(
            "release_translation_batch",
            json!({"batch_id":page["batch_id"]}),
        );
        assert_eq!(release["released"], true);

        let batch = call(
            "get_translation_batch",
            json!({"locales":["de"],"model_view":true,"compact":true}),
        );
        assert_view(
            &batch,
            11,
            &format!("{first}\n[11,\"Final\"]"),
            json!({"11":{"comment":"Last button"}}),
        );
        assert_eq!(batch["targets"], json!(["de"]));
    });
}

#[test]
fn model_view_keeps_typed_paths_and_context_without_losing_full_resume_examples() {
    let unit = |value| json!({"stringUnit":{"state":"translated","value":value}});
    let dir = catalog_with(json!({
        "Save":{},
        "menu.open":{"comment":"Button","extractionState":"stale","localizations":{
            "en":unit("Open %@"),"fr":unit("Ouvrir %@")
        }},
        "File":{"localizations":{"en":{"variations":{"plural":{
            "one":unit("File"),"other":unit("Files")
        }}}}}
    }));
    let sidecar = json!({"version":1,"contexts":{"menu.open":{"context":{"screen":"Editor"}}}});
    fs::write(
        dir.path().join("UI.xcstrings.xcstrings-mcp.json"),
        sidecar.to_string(),
    )
    .unwrap();

    session(&dir, |call| {
        let claim = call(
            "get_translation_batch",
            json!({"locales":["de"],"model_view":true}),
        );
        assert_view(
            &claim,
            4,
            r#"[1,"Save",["Open %@","menu.open"],["File","File",[{"plural":"one"}]],["Files","File",[{"plural":"other"}]]]"#,
            json!({"2":{"comment":"Button","stale":true,"format_specifiers":["%@"],"context":{"screen":"Editor"}}}),
        );
        assert_eq!(claim["targets"], json!(["de"]));
        let id = &claim["batch_id"];
        let full = call("resume_translation_batch", json!({"batch_id":id}));
        assert_eq!(full.get("model_text"), None);
        assert_eq!(full.get("details"), None);
        assert_eq!(full.get("item_count"), None);
        assert_eq!(full.get("targets"), None);
        assert_eq!(
            full["items"],
            json!([
                {"id":1,"key":"Save","text":"Save","targets":["de"]},
                {"id":2,"key":"menu.open","text":"Open %@","targets":["de"],"comment":"Button",
                 "stale":true,"format_specifiers":["%@"],"context":{"screen":"Editor"},
                 "examples":[{"locale":"fr","value":"Ouvrir %@"}]},
                {"id":3,"key":"File","text":"File","path":[{"plural":"one"}],"targets":["de"]},
                {"id":4,"key":"File","text":"Files","path":[{"plural":"other"}],"targets":["de"]}
            ])
        );
        let resumed = call(
            "resume_translation_batch",
            json!({"batch_id":id,"model_view":true,"compact":true}),
        );
        assert_eq!(resumed, claim);
    });
}

#[test]
fn mixed_targets_stay_in_details_and_invalid_format_prevents_any_advance() {
    let dir = catalog_with(json!({
        "Open":{"localizations":{"fr":{"stringUnit":{"state":"translated","value":"Ouvrir"}}}},
        "Close %@":{}
    }));
    let path = dir.path().join("UI.xcstrings");
    let before = fs::read(&path).unwrap();
    session(&dir, |call| {
        let claim = call(
            "get_translation_batch",
            json!({"locales":["de","fr"],"model_view":true}),
        );
        assert_view(
            &claim,
            2,
            r#"[1,"Open","Close %@"]"#,
            json!({"1":{"targets":["de"]},"2":{"targets":["de","fr"],"format_specifiers":["%@"]}}),
        );
        assert_eq!(claim.get("targets"), None);
        let invalid = call(
            "submit_translation_batch",
            json!({"batch_id":claim["batch_id"],"translations":[
                {"id":1,"values":{"de":"Öffnen"}},
                {"id":2,"values":{"de":"%@ schließen","fr":"Fermer"}}
            ],"next_batch":{"model_view":true,"defer_advisories":true}}),
        );
        assert_eq!(invalid["committed"], false, "{invalid}");
        assert_eq!(invalid["accepted"], 0);
        assert_eq!(invalid["rejected"].as_array().unwrap().len(), 1);
        assert_eq!(invalid["rejected"][0]["id"], 2);
        assert_eq!(invalid["rejected"][0]["locale"], "fr");
        assert_eq!(invalid["rejected"][0]["code"], "invalid_translation");
        assert_eq!(invalid["guidance"]["issues"], json!([]));
        assert_eq!(invalid["guidance"].get("issue_counts"), None);
        assert_eq!(invalid.get("next_batch"), None);
        assert_eq!(fs::read(&path).unwrap(), before);
        let status = call("get_translation_status", json!({"locales":["de","fr"]}));
        assert_eq!(status["progress"]["reserved"], 3);
        assert_eq!(status["active_batches"][0]["batch_id"], claim["batch_id"]);
    });
}

#[test]
fn only_deferred_commits_group_advisories_by_code_and_keep_warnings() {
    let dir = catalog_with(json!({"Save":{},"Open":{},"100% Local Storage":{},"Close":{}}));
    let terms = json!({"schema_version":2,"terms":[
        {"id":"save","source_locale":"en","target_locale":"de","source":"Save",
         "preferred":["Speichern"],"forbidden":["Sichern"]},
        {"id":"open","source_locale":"en","target_locale":"de","source":"Open","preferred":["Öffnen"]}
    ]});
    fs::write(dir.path().join("glossary.json"), terms.to_string()).unwrap();
    let path = dir.path().join("UI.xcstrings");
    let before = fs::read(&path).unwrap();
    session(&dir, |call| {
        let claim = call(
            "get_translation_batch",
            json!({"locales":["de"],"limit":3,"model_view":true}),
        );
        assert_eq!(
            claim["details"]["1"]["glossary"],
            json!({"de":[{"id":"save","source":"Save","preferred":["Speichern"],"forbidden":["Sichern"]}]})
        );
        let mut submit = json!({
            "batch_id":claim["batch_id"],"locale":"de",
            "values_by_id":{"1":"Sichern","2":"Anzeigen","3":"100% lokaler Speicher"},
            "next_batch":{"model_view":true,"compact":true}
        });
        let preview = call("submit_translation_batch", submit.clone());
        assert_eq!(preview["review_required"], true, "{preview}");
        assert_eq!(preview["committed"], false);
        assert_eq!(preview.get("next_batch"), None);
        assert_eq!(preview["guidance"].get("issue_counts"), None);
        let issues = preview["guidance"]["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 3);
        assert_eq!(issues[0]["code"], "glossary_preferred_missing");
        assert_eq!(issues[0]["expected"], json!(["Speichern"]));
        assert_eq!(issues[1]["observed"], json!(["Sichern"]));
        assert_eq!(
            preview["warnings"][0]["issue_type"],
            "ambiguous_format_sequence_mismatch"
        );
        assert_eq!(fs::read(&path).unwrap(), before);

        submit["next_batch"]["defer_advisories"] = json!(true);
        let applied = call("submit_translation_batch", submit);
        assert_eq!(applied["committed"], true, "{applied}");
        assert_eq!(applied["accepted"], 3);
        assert_eq!(applied["warnings"], preview["warnings"]);
        assert_eq!(applied["guidance"].get("issues"), None);
        assert_eq!(
            applied["guidance"]["issue_counts"],
            json!({"glossary_preferred_missing":2,"glossary_forbidden_used":1})
        );
        let next = &applied["next_batch"];
        assert_view(next, 1, r#"[1,"Close"]"#, json!({}));
        assert_eq!(next["targets"], json!(["de"]));
        let resumed = call(
            "resume_translation_batch",
            json!({"batch_id":next["batch_id"],"model_view":true}),
        );
        assert_eq!(&resumed, next);

        let last = call(
            "submit_translation_batch",
            json!({"batch_id":next["batch_id"],"locale":"de","values_by_id":{"1":"Schließen"},
                   "next_batch":{"model_view":true}}),
        );
        assert_eq!(last["committed"], true, "{last}");
        assert_eq!(last["guidance"]["issues"], json!([]));
        assert_eq!(last["guidance"].get("issue_counts"), None);
        let terminal = &last["next_batch"];
        assert_view(terminal, 0, "", json!({}));
        assert_eq!(terminal.get("batch_id"), Some(&Value::Null));
        assert_eq!(terminal.get("targets"), None);
        assert_eq!(terminal["progress"]["remaining"], 0);
    });
}
