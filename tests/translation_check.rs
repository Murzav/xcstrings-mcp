//! Exercise final reports through the public job API on isolated catalogs.
mod workflow_support;

use serde_json::{Value, json};
use std::fs;
use tempfile::TempDir;
use xcstrings_mcp::{
    XcStringsError,
    jobs::{Action, dispatch},
    model::workflow::SyncMode,
    service::workflow,
    workflow_operation::sidecar_path,
};

struct Catalog(TempDir);

impl Catalog {
    fn new(strings: Value) -> Self {
        let c = Self(TempDir::new().unwrap());
        c.write(strings);
        c
    }
    fn path(&self) -> std::path::PathBuf {
        self.0.path().join("UI.xcstrings")
    }
    fn write(&self, strings: Value) {
        fs::write(
            self.path(),
            json!({"sourceLanguage":"en","version":"1.0","strings":strings}).to_string(),
        )
        .unwrap();
    }
    fn glossary(&self) -> std::path::PathBuf {
        self.0.path().join("glossary.json")
    }
    async fn job(&self, action: Action) -> Result<Value, XcStringsError> {
        dispatch(&self.path(), &self.glossary(), action, false).await
    }
    async fn check(&self, options: Value) -> Result<Value, XcStringsError> {
        let mut args = json!({"operation":"check","locales":["de"],"limit":20,"offset":0,"expected_report_version":null,"include_advisories":false});
        args.as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        self.job(serde_json::from_value(args).unwrap()).await
    }
    async fn invalid(&self, options: Value, expected: &str) {
        let error = self.check(options).await.unwrap_err();
        assert!(
            matches!(error,XcStringsError::InvalidFormat(ref message) if message==expected),
            "{error}"
        );
    }
}

fn unit(state: &str, value: &str) -> Value {
    json!({"stringUnit":{"state":state,"value":value}})
}

#[tokio::test]
async fn compact_summary_omits_valid_text_and_never_approves_or_creates_a_checkpoint() {
    let c = Catalog::new(json!({
        " ":{},"ignore":{"shouldTranslate":false},
        "Open":{"extractionState":"stale","localizations":{"de":unit("needs_review","Öffnen"),"fr":unit("translated","Ouvrir")}},
        "Close":{"localizations":{"de":unit("new","Schließen"),"fr":unit("needs_review","Fermer")}}
    }));
    let before = fs::read(c.path()).unwrap();
    let result = c.check(json!({"locales":["de","fr"]})).await.unwrap();
    assert_eq!(
        result["summary"],
        json!({
            "total":4,"completed":4,"remaining":0,"pending_review":3,"reserved":0,"failed":0,
            "blocked":0,"stale_keys":1,"errors":0,"warnings":0,"terminology":0,
            "missing_plural_forms":0,"empty_targets":0,"source_changed_keys":0,"untracked_keys":4,
            "active_batches":0,"pending_source_changes":0
        })
    );
    assert_eq!(result["by_locale"]["de"]["pending_review"], 2);
    assert_eq!(result["by_locale"]["fr"]["pending_review"], 1);
    assert_eq!(result["tracking"], "uninitialized");
    assert_eq!(result["problems"], json!([]));
    assert_eq!(result["total_problems"], 0);
    assert!(!result.to_string().contains("Öffnen"));
    assert_eq!(fs::read(c.path()).unwrap(), before);
    assert!(!sidecar_path(&c.path()).unwrap().exists());
}

#[tokio::test]
async fn separates_new_placeholders_from_blanks_in_drafts_and_blocked_states() {
    let c = Catalog::new(json!({
        "Hello %@":{"localizations":{"de":unit("new","")}},
        "Close":{"localizations":{"de":unit("needs_review"," ")}},
        "Save":{"localizations":{"de":unit("translated","")}},
        "Retry":{"localizations":{"de":unit("stale","Erneut versuchen")}},
        "Account":{"localizations":{"en":{"stringSet":{}}}}
    }));
    let r = c.check(json!({})).await.unwrap();
    assert_eq!(r["summary"]["remaining"], 1);
    assert_eq!(r["summary"]["empty_targets"], 2);
    assert_eq!(r["summary"]["errors"], 0);
    assert_eq!(r["summary"]["blocked"], 2);
    assert_eq!(r["total_problems"], 5);
    assert_eq!(
        r["problems"][0],
        json!({"code":"missing","key":"Hello %@","locale":"de","path":[],"reserved":false,"source":"Hello %@","value":""})
    );
    assert_eq!(r["problems"][1]["code"], "empty_target");
    assert_eq!(r["problems"][3]["code"], "blocked");
    assert_eq!(
        r["problems"][4]["detail"],
        "String Sets are unsupported; translate this key in Xcode"
    );
}

#[tokio::test]
async fn reports_missing_forms_and_format_errors_at_the_typed_destination() {
    let c = Catalog::new(json!({
        "files":{"localizations":{
            "en":{"variations":{"plural":{"one":unit("translated","%d file"),"other":unit("translated","%d files")}}},
            "de":{"variations":{"plural":{"one":unit("needs_review","%@ Datei")}}}
        }}
    }));
    let r = c.check(json!({})).await.unwrap();
    assert_eq!(r["summary"]["errors"], 1, "{r}");
    assert_eq!(r["summary"]["missing_plural_forms"], 1);
    assert_eq!(r["summary"]["remaining"], 1);
    assert_eq!(r["total_problems"], 2);
    assert_eq!(r["problems"][0]["code"], "format_specifier_type_mismatch");
    assert_eq!(r["problems"][0]["path"], json!([{"plural":"one"}]));
    assert_eq!(r["problems"][1]["code"], "missing_plural_form");
    assert_eq!(r["problems"][1]["path"], json!([{"plural":"other"}]));
}

#[tokio::test]
async fn lost_plural_structure_is_reported_even_when_root_text_is_present() {
    let c = Catalog::new(json!({"count":{"localizations":{
        "en":{"variations":{"plural":{"one":unit("translated","%d file"),"other":unit("translated","%d files")}}},
        "de":unit("needs_review","%d Dateien")
    }}}));
    let r = c.check(json!({})).await.unwrap();
    assert_eq!(r["summary"]["missing_plural_forms"], 2, "{r}");
    assert_eq!(r["problems"][0]["code"], "missing_source_path");
    assert_eq!(r["problems"][1]["path"], json!([{"plural":"other"}]));
}

#[tokio::test]
async fn advisory_rows_are_optional_and_bad_policy_does_not_silently_pass() {
    let c = Catalog::new(json!({"Save":{"localizations":{"de":unit("needs_review","Save")}}}));
    fs::write(c.glossary(),json!({"schema_version":2,"terms":[
        {"id":"save","source_locale":"en","target_locale":"de","source":"Save","preferred":["Speichern"]}
    ]}).to_string()).unwrap();
    let r = c.check(json!({})).await.unwrap();
    assert_eq!(r["summary"]["warnings"], 1);
    assert_eq!(r["summary"]["terminology"], 1);
    assert_eq!(r["problems"], json!([]));
    let detailed = c.check(json!({"include_advisories":true})).await.unwrap();
    assert_eq!(r["summary"], detailed["summary"]);
    assert_eq!(detailed["total_problems"], 2);
    assert_eq!(detailed["problems"][0]["code"], "identical_to_source");
    assert_eq!(
        detailed["problems"][1]["code"],
        "glossary_preferred_missing"
    );
    assert_eq!(detailed["problems"][1]["expected"], json!(["Speichern"]));
    fs::write(c.glossary(), "{").unwrap();
    let bad = c.check(json!({})).await.unwrap();
    assert_eq!(bad["glossary_status"], "unavailable");
    assert_eq!(bad["glossary_error"]["code"], "glossary_parse_unavailable");
}

const STALE: &str = "report_version_mismatch: inputs changed; restart at offset zero";

#[tokio::test]
async fn report_version_pins_page_to_catalog_policy_and_filters() {
    let c = Catalog::new(json!({"One":{},"Two":{},"Three":{}}));
    let r = c.check(json!({"limit":1})).await.unwrap();
    assert_eq!(r["next_offset"], 1);
    assert_eq!(r["total_problems"], 3);
    assert_eq!(r["problems"].as_array().unwrap().len(), 1);
    let next = json!({"limit":100,"offset":1,"expected_report_version":r["report_version"]});
    let page = c.check(next.clone()).await.unwrap();
    assert_eq!(page["summary"], r["summary"]);
    assert_eq!(page["problems"][0]["key"], "Two");
    assert_eq!(page["problems"][1]["key"], "Three");
    assert_eq!(page["next_offset"], Value::Null);
    c.invalid(
        json!({"expected_report_version":r["report_version"],"include_advisories":true}),
        STALE,
    )
    .await;
    c.invalid(
        json!({"expected_report_version":r["report_version"],"locales":["fr"]}),
        STALE,
    )
    .await;
    fs::write(c.glossary(), "{}").unwrap();
    c.invalid(next.clone(), STALE).await;
    fs::remove_file(c.glossary()).unwrap();
    c.write(json!({"Three":{},"One":{},"Two":{}}));
    c.invalid(next, STALE).await;
}

#[tokio::test]
async fn rejects_invalid_bounds_and_duplicate_or_undefined_scope() {
    let c = Catalog::new(json!({}));
    c.invalid(json!({"limit":0}), "limit must be 1..=100").await;
    c.invalid(json!({"limit":101}), "limit must be 1..=100")
        .await;
    c.invalid(
        json!({"offset":1}),
        "offset > 0 requires expected_report_version",
    )
    .await;
    c.invalid(json!({"locales":[]}), "provide at least one target locale")
        .await;
    c.invalid(
        json!({"locales":["de","DE"]}),
        "duplicate target locale 'DE'",
    )
    .await;
    c.invalid(
        json!({"locales":["en"]}),
        "cannot target source locale 'en'",
    )
    .await;
}

#[tokio::test]
async fn active_failed_reservations_cannot_disappear_behind_a_page_limit() {
    let c = Catalog::new(json!({"Open %@":{}}));
    let first = c.check(json!({})).await.unwrap();
    let claim = c
        .job(Action::Claim {
            locales: vec!["de".into()],
            limit: 1,
            lease_seconds: 1800,
        })
        .await
        .unwrap();
    c.invalid(
        json!({"expected_report_version":first["report_version"]}),
        STALE,
    )
    .await;
    let id = claim["batch_id"].as_str().unwrap().to_string();
    let rejected = c
        .job(Action::Apply {
            batch_id: id.clone(),
            translations: serde_json::from_value(json!([{"id":1,"values":{"de":"Öffnen"}}]))
                .unwrap(),
            dry_run: false,
        })
        .await
        .unwrap();
    assert_eq!(rejected["accepted"], 0);
    let r = c.check(json!({"limit":1})).await.unwrap();
    assert_eq!(r["summary"]["active_batches"], 1);
    assert_eq!(r["summary"]["reserved"], 1);
    assert_eq!(r["summary"]["failed"], 1);
    assert_eq!(r["problems"][0]["reserved"], true);
    let next = c
        .check(json!({"expected_report_version":r["report_version"],"offset":1}))
        .await
        .unwrap();
    assert_eq!(next["problems"][0]["code"], "failed");
    assert_eq!(
        c.job(Action::Resume { batch_id: id }).await.unwrap()["items"],
        claim["items"]
    );
}

#[tokio::test]
async fn source_changes_survive_checkpoint_until_draft_text_is_replaced() {
    use workflow_support::*;
    let c = Catalog::new(json!({}));
    let mut file = catalog();
    let initial = tracked(&file);
    set_source(&mut file, "Delete permanently");
    let sidecar = sidecar_path(&c.path()).unwrap();
    fs::write(c.path(), json_file(&file).to_string()).unwrap();
    fs::write(&sidecar, workflow::format_document(&initial).unwrap()).unwrap();
    let changed = c.check(json!({})).await.unwrap();
    assert_eq!(changed["summary"]["source_changed_keys"], 1);
    assert_eq!(
        changed["problems"],
        json!([{"key":"delete","code":"source_changed"}])
    );
    let plan = workflow::plan_source_sync(ID, &file, &initial, SyncMode::Review).unwrap();
    let mut draft = plan.invalidation.as_ref().unwrap().clone();
    let checkpoint = workflow::plan_checkpoint(&draft, &initial, &plan).unwrap();
    fs::write(c.path(), json_file(&draft).to_string()).unwrap();
    fs::write(&sidecar, workflow::format_document(&checkpoint).unwrap()).unwrap();
    let after = c.check(json!({})).await.unwrap();
    assert_eq!(after["summary"]["pending_source_changes"], 1);
    assert_eq!(
        after["problems"],
        json!([{"key":"delete","locale":"de","path":[],"code":"pending_source_changed"}])
    );
    set_target(&mut draft, "de", "Dauerhaft löschen");
    fs::write(c.path(), json_file(&draft).to_string()).unwrap();
    assert_eq!(
        c.check(json!({})).await.unwrap()["summary"]["pending_source_changes"],
        0
    );
}

#[tokio::test]
async fn final_check_exposes_native_mixed_root_even_when_all_forms_are_ready() {
    let c = Catalog::new(json!({"%d files":{"localizations":{"de":{
        "stringUnit":{"state":"new","value":""},
        "variations":{"plural":{"one":unit("translated","%d Datei"),"other":unit("translated","%d Dateien")}}
    }}}}));
    let r = c.check(json!({})).await.unwrap();
    assert_eq!(r["summary"]["completed"], 2);
    assert_eq!(r["summary"]["errors"], 1);
    assert_eq!(
        r["problems"],
        json!([{"code":"invalid_shape","key":"%d files","locale":"de","path":[],"detail":"stringUnit and variations cannot coexist safely"}])
    );
}

#[tokio::test]
async fn unsupported_source_form_reports_its_own_path_and_origin() {
    let c = Catalog::new(json!({"files":{"localizations":{
        "en":{"variations":{"plural":{"bogus":unit("translated","%d files")}}},
        "de":unit("needs_review","%d Dateien")
    }}}));
    let r = c.check(json!({})).await.unwrap();
    assert_eq!(r["summary"]["blocked"], 1);
    assert_eq!(r["problems"][0]["source_locale"], "en");
    assert_eq!(r["problems"][0]["path"], json!([{"plural":"bogus"}]));
}
