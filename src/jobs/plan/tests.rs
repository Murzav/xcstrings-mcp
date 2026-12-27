use super::*;
use crate::{
    guidance_operation::GuidanceStatus, model::workflow::SourceBaseline,
    service::workflow::source_snapshot,
};
use serde_json::Value;

fn snapshot(strings: Value) -> CatalogSnapshot {
    CatalogSnapshot {
        display_path: "UI.xcstrings".into(),
        identity: "/UI.xcstrings".into(),
        catalog_bytes: vec![],
        catalog: serde_json::from_value(json!({
            "version":"1.0", "sourceLanguage":"en", "strings":strings
        }))
        .unwrap(),
        workflow_path: "/UI.xcstrings.xcstrings-mcp.json".into(),
        workflow_bytes: None,
        workflow: Default::default(),
    }
}

fn guidance() -> GuidanceSnapshot {
    GuidanceSnapshot {
        document: None,
        status: GuidanceStatus::Absent,
        revision: None,
        unavailable: None,
        needs_migration: false,
        identity: None,
        raw_bytes: None,
    }
}

fn work(snapshot: &CatalogSnapshot, targets: &[&str], limit: usize) -> Plan {
    let locales: Vec<_> = targets.iter().map(|locale| locale.to_string()).collect();
    plan(snapshot, &guidance(), &locales, &HashSet::new(), limit).unwrap()
}

#[test]
fn targets_are_grouped_without_overwriting_existing_text_or_reservations() {
    let snapshot = snapshot(json!({
        "": {}, " ": {}, "skip": {"shouldTranslate":false},
        "a": {"localizations":{
          "en":{"stringUnit":{"state":"translated","value":"First"}},
          "de":{"stringUnit":{"state":"new","value":""}},
          "es":{"stringUnit":{"state":"new","value":"Primero"}},
          "pl":{"stringUnit":{"state":"needs_review","value":""}}
        }},
        "b":{"extractionState":"stale","localizations":{
          "es":{"stringUnit":{"state":"translated","value":"Segundo"}},
          "ja":{"stringUnit":{"state":"machine_translated","value":"次"}}
        }},
        "c":{}
    }));
    let locales = ["de".into(), "ja".into(), "pl".into(), "es".into()];
    let reserved = HashSet::from([TranslationDestination {
        key: "b".into(),
        locale: "pl".into(),
        path: vec![],
    }]);
    let result = plan(&snapshot, &guidance(), &locales, &reserved, 2).unwrap();
    assert_eq!(result.items.len(), 2);
    assert_eq!(
        (result.items[0].id, result.items[0].text.as_str()),
        (1, "First")
    );
    assert_eq!(result.items[0].targets, ["de", "ja"]);
    assert_eq!(
        (result.items[1].id, result.items[1].text.as_str()),
        (2, "b")
    );
    assert_eq!(result.items[1].targets, ["de"]);
    assert_eq!(result.items[1].details["stale"], true);
    let status = plan(&snapshot, &guidance(), &locales, &reserved, 0).unwrap();
    assert_eq!(status.items.len(), 0);
    let expected = json!({"total":12,"completed":4,"remaining":8,
        "pending_review":2,"reserved":1,"blocked":0,"stale_keys":1});
    assert_eq!(json!(result.progress), expected);
    assert_eq!(json!(status.progress), expected);
}

#[test]
fn one_key_limit_keeps_all_paths_and_locales_including_synthesized_many() {
    let snapshot = snapshot(json!({
        "%lld readings": {"localizations":{
            "de":{"stringUnit":{"state":"new","value":""},"variations":{"plural":{
                "one":{"stringUnit":{"state":"new","value":""}},
                "other":{"stringUnit":{"state":"translated","value":"%lld Messungen"}}
            }}},
            "fr":{"variations":{"plural":{
                "one":{"stringUnit":{"state":"new","value":""}},
                "other":{"stringUnit":{"state":"new","value":""}}
            }}}
        }},
        "next":{}
    }));
    let result = work(&snapshot, &["de", "fr"], 1);
    assert_eq!(result.diagnostics, Vec::<Value>::new());
    assert_eq!(result.progress.total, 7);
    assert_eq!(result.progress.remaining, 6);
    let items: Vec<_> = result
        .items
        .iter()
        .map(|i| json!([i.id, i.path, i.targets]))
        .collect();
    assert_eq!(
        json!(items),
        json!([
            [1,[{"plural":"one"}],["de","fr"]],
            [2,[{"plural":"other"}],["fr"]],
            [3,[{"plural":"many"}],["fr"]]
        ])
    );
    assert_eq!(
        result.items[0].details["format_specifiers"],
        json!(["%lld"])
    );
}

#[test]
fn changed_source_preserves_previous_translation_and_becomes_review() {
    let mut snapshot = snapshot(json!({"k":{"localizations":{
        "fr":{"stringUnit":{"state":"translated","value":"Précédent"}}
    }}}));
    let old = source_snapshot(&snapshot.catalog, &snapshot.workflow, "k").unwrap();
    let mut baseline = SourceBaseline::default();
    baseline.sources.insert("k".into(), old);
    snapshot.workflow.source_baseline = Some(baseline);
    snapshot.catalog.strings["k"].comment = Some("Different meaning".into());
    let result = work(&snapshot, &["fr", "ja"], 1);
    assert_eq!(result.progress.pending_review, 1);
    assert_eq!(result.items[0].targets, ["ja"]);
    assert!(!result.items[0].details.contains_key("examples"));
}

#[test]
fn invalid_locales_and_aliases_do_not_create_duplicate_work() {
    let snapshot = snapshot(json!({"a":{"localizations":{"pt-BR":{
        "stringUnit":{"state":"new","value":""}
    }}}}));
    for targets in [
        vec![],
        vec![""],
        vec!["en"],
        vec!["EN"],
        vec!["bad!!"],
        vec!["fr", "fr"],
        vec!["pt_br"],
        vec!["de-AT", "de_at"],
    ] {
        let locales: Vec<_> = targets.iter().map(|s| s.to_string()).collect();
        let err = plan(&snapshot, &guidance(), &locales, &HashSet::new(), 1);
        assert!(
            matches!(err, Err(XcStringsError::InvalidFormat(_))),
            "{targets:?}"
        );
    }
}

#[test]
fn active_claim_for_new_locale_also_guards_aliases() {
    let source = snapshot(json!({"k":{}}));
    let reserved = HashSet::from([TranslationDestination {
        key: "k".into(),
        locale: "pt-BR".into(),
        path: vec![],
    }]);
    let response = plan(&source, &guidance(), &["pt_br".into()], &reserved, 3);
    assert!(
        matches!(response, Err(XcStringsError::InvalidFormat(message))
        if message=="locale 'pt_br' conflicts with existing spelling 'pt-BR'")
    );
}

#[test]
fn only_safe_localizations_are_assigned_and_every_blocker_is_counted() {
    let snapshot = snapshot(json!({
        "bad":{"localizations":{"de":{
            "stringUnit":{"state":"new","value":"","annotation":"preserve"},
            "variations":{"plural":{"one":{"stringUnit":{"state":"new","value":""}},
                                    "other":{"stringUnit":{"state":"new","value":""}}}}
        }}},
        "set":{"localizations":{"en":{"stringSet":{}}}},
        "unsupported":{"localizations":{"de":{"stringUnit":{"state":"future","value":""}}}},
        "stale":{"localizations":{"de":{"stringUnit":{"state":"stale","value":"Alt"}}}},
        "ok":{}
    }));
    let result = work(&snapshot, &["de"], 1);
    assert_eq!(
        json!(result.progress),
        json!({"total":7,"completed":0,"remaining":1,
        "pending_review":0,"reserved":0,"blocked":6,"stale_keys":0})
    );
    assert_eq!(result.items[0].key, "ok");
    assert_eq!(result.diagnostics.len(), 4);
    assert_eq!(
        result.diagnostics[0],
        json!({
            "code":"blocked","key":"bad","locale":"de","path":[],
            "detail":"stringUnit and variations cannot coexist safely","count":3
        })
    );
    assert_eq!(
        result.diagnostics[1]["detail"],
        "String Sets are unsupported; translate this key in Xcode"
    );
}

#[test]
fn exact_device_context_selects_glossary_and_bounded_ready_examples() {
    let mut snapshot = snapshot(json!({
        "files":{"comment":"toolbar","localizations":{"en":{"variations":{"device":{
            "iphone":{"stringUnit":{"state":"translated","value":"Save file"}},
            "other":{"stringUnit":{"state":"translated","value":"Save"}}
        }}}}},
        "cancel":{"localizations":{"fr":{"stringUnit":{"state":"translated","value":"Annuler"}}}},
        "draft":{"localizations":{"fr":{"stringUnit":{"state":"needs_review","value":"Brouillon"}}}},
        "large":{"localizations":{"fr":{"stringUnit":{"state":"translated","value":"é".repeat(97)}}}},
        "open":{"localizations":{"fr":{"stringUnit":{"state":"translated","value":"Ouvrir"}}}},
        "close":{"localizations":{"fr":{"stringUnit":{"state":"translated","value":"Fermer"}}}},
        "copy":{"localizations":{"fr":{"stringUnit":{"state":"translated","value":"Copier"}}}}
    }));
    snapshot.workflow.contexts = serde_json::from_value(json!({
        "files":{"context":{"screen":"editor","role":"menu",
            "neighbors":["cancel","draft","large","open","close","copy"]},
            "leaves":[{"path":[{"device":"iphone"}],"context":{"role":"button"}}]}
    }))
    .unwrap();
    let mut hints = guidance();
    hints.document = Some(
        serde_json::from_value(json!({
            "schema_version":2,"terms":[
                {"id":"save","source":"Save","source_locale":"en","target_locale":"fr",
                 "scope":{"roles":["button"]},"preferred":["Enregistrer"],
                 "forbidden":["Sauver"],"note":"File action"},
                {"id":"other","source":"Print","source_locale":"en","target_locale":"fr",
                 "preferred":["Imprimer"]}
            ]
        }))
        .unwrap(),
    );
    let result = plan(
        &snapshot,
        &hints,
        &["fr".into(), "de".into()],
        &HashSet::new(),
        1,
    )
    .unwrap();
    assert_eq!(result.items.len(), 2);
    let phone = &result.items[0];
    assert_eq!(json!(phone.path), json!([{"device":"iphone"}]));
    assert_eq!(phone.text, "Save file");
    assert_eq!(phone.details["context"]["screen"], "editor");
    assert_eq!(phone.details["context"]["role"], "button");
    assert_eq!(phone.details["comment"], "toolbar");
    assert_eq!(
        phone.details["glossary"],
        json!({
            "fr":[{"id":"save","source":"Save","preferred":["Enregistrer"],
                "forbidden":["Sauver"],"note":"File action"}]
        })
    );
    assert_eq!(
        phone.details["examples"],
        json!([
            {"key":"cancel","locale":"fr","value":"Annuler"},
            {"key":"open","locale":"fr","value":"Ouvrir"},
            {"key":"close","locale":"fr","value":"Fermer"}
        ])
    );
    assert_eq!(result.items[1].details["context"]["role"], "menu");
    assert!(!result.items[1].details.contains_key("glossary"));
}

#[test]
fn substitution_parent_and_typed_plural_metadata_share_a_batch() {
    let snapshot = snapshot(json!({"k":{"localizations":{"en":{
        "stringUnit":{"state":"translated","value":"Send %#@count@"},
        "substitutions":{"count":{"argNum":1,"formatSpecifier":"lld","variations":{"plural":{
            "one":{"stringUnit":{"state":"translated","value":"%arg file"}},
            "other":{"stringUnit":{"state":"translated","value":"%arg files"}}
        }}}}
    }}}}));
    let result = work(&snapshot, &["de", "ja"], 1);
    assert_eq!(result.progress.remaining, 5);
    assert_eq!(result.items.len(), 3);
    let parent = &result.items[0];
    assert_eq!(parent.text, "Send %#@count@");
    assert_eq!(parent.targets, ["de", "ja"]);
    assert_eq!(parent.details["format_specifiers"], json!(["%#@count@"]));
    assert_eq!(
        parent.details["substitutions"],
        json!([{"name":"count","arg_num":1,"format_specifier":"lld"}])
    );
    assert_eq!(result.items[1].targets, ["de"]);
    let other = &result.items[2];
    assert_eq!(other.targets, ["de", "ja"]);
    assert_eq!(other.text, "%arg files");
    assert_eq!(other.details["format_specifiers"], json!(["%arg"]));
    assert_eq!(other.details["parent"], parent.text);
    assert_eq!(
        json!(other.path),
        json!([{"substitution":"count"},{"plural":"other"}])
    );
}

#[test]
fn ready_related_examples_exclude_other_sections_and_drafts() {
    let source = snapshot(json!({
        "home.amount":{"localizations":{
            "en":{"stringUnit":{"state":"translated","value":"%1$lld of %2$lld (100%%)"}},
            "pl":{"stringUnit":{"state":"translated","value":"%1$lld z %2$lld (100%%)"}},
            "ja":{"stringUnit":{"state":"needs_review","value":"draft"}}
        }},
        "home.title":{"localizations":{"de":{"stringUnit":{"state":"translated","value":"Startseite"}}}},
        "other.title":{"localizations":{"de":{"stringUnit":{"state":"translated","value":"Andere"}}}}
    }));
    let result = work(&source, &["de"], 1);
    let details = &result.items[0].details;
    assert_eq!(
        details["format_specifiers"],
        json!(["%1$lld", "%2$lld", "%%"])
    );
    assert_eq!(
        details["examples"],
        json!([
            {"key":"home.title","locale":"de","value":"Startseite"},
            {"locale":"pl","value":"%1$lld z %2$lld (100%%)"}
        ])
    );
}

#[test]
fn hints_distinguish_exceptions_and_rules_with_unresolved_scope() {
    let source = snapshot(json!({"Open Widget":{}}));
    let mut hints = guidance();
    hints.document = Some(
        serde_json::from_value(json!({
            "schema_version":2, "terms":[
                {"id":"brand","source_locale":"en","target_locale":"de","source":"Widget",
                 "do_not_translate":true, "forbidden":["Element"],
                 "exceptions":[{"scope":{"keys":["Open Widget"]},"reason":"Approved synonym",
                    "accepted_variants":["Element"],"ignore_checks":["forbidden"]}]},
                {"id":"verb","source_locale":"en","target_locale":"de","source":"Open",
                 "scope":{"screens":["editor"]},"preferred":["Öffnen"]}
            ]
        }))
        .unwrap(),
    );
    let result = plan(&source, &hints, &["de".into()], &HashSet::new(), 1).unwrap();
    assert_eq!(
        result.items[0].details["glossary"]["de"],
        json!([
            {"id":"brand","source":"Widget","do_not_translate":true,"matched_source":["Widget"],
             "forbidden":["Element"],"accepted_variants":["Element"],"ignored_checks":["forbidden"]},
            {"id":"verb","source":"Open","preferred":["Öffnen"],"applicability":"unevaluated",
             "explanation":"Context selector or word segmentation cannot be evaluated deterministically"}
        ])
    );
}

#[test]
fn diagnostics_are_bounded_without_hiding_blocked_count() {
    let entries: serde_json::Map<_, _> = (1..=21)
        .map(|id| {
            (
                id.to_string(),
                json!({"localizations":{"fr":{"stringSet":{}}}}),
            )
        })
        .collect();
    let result = work(&snapshot(Value::Object(entries)), &["fr"], 0);
    assert_eq!(result.progress.total, 21);
    assert_eq!(result.progress.blocked, 21);
    assert_eq!(result.diagnostics.len(), 20);
    assert_eq!(result.diagnostics[19]["key"], "20");
}
