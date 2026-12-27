use serde_json::{Value, json};
use std::fs;
use tempfile::TempDir;
use xcstrings_mcp::{
    XcStringsError, XcStringsFile,
    jobs::{Action, Row, dispatch},
    service::locale::add_locale,
};

fn unit(state: &str, value: &str) -> Value {
    json!({"stringUnit":{"state":state,"value":value}})
}

fn plural(state: &str, one: &str, other: &str) -> Value {
    json!({"variations":{"plural":{"one":unit(state,one),"other":unit(state,other)}}})
}

fn substitution(state: &str, parent: &str, one: &str, other: &str) -> Value {
    let mut node = unit(state, parent);
    let mut count = plural(state, one, other);
    count["argNum"] = json!(1);
    count["formatSpecifier"] = json!("lld");
    node["substitutions"] = json!({"count":count});
    node
}

fn source() -> Value {
    substitution("translated", "Send %#@count@", "%arg file", "%arg files")
}

fn catalog(localizations: Value) -> Value {
    json!({"sourceLanguage":"en","version":"1.0","strings":{"send":{"localizations":localizations}}})
}

fn write(file: &Value) -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("UI.xcstrings"), file.to_string()).unwrap();
    dir
}

fn read(dir: &TempDir) -> Value {
    serde_json::from_slice(&fs::read(dir.path().join("UI.xcstrings")).unwrap()).unwrap()
}

async fn job(dir: &TempDir, action: Action) -> Result<Value, XcStringsError> {
    dispatch(
        &dir.path().join("UI.xcstrings"),
        &dir.path().join("terms.json"),
        action,
        false,
    )
    .await
}

async fn claim(dir: &TempDir) -> Value {
    job(
        dir,
        Action::Claim {
            locales: vec!["de".into()],
            limit: 1,
            lease_seconds: 600,
        },
    )
    .await
    .unwrap()
}

fn apply(batch: &Value, texts: &[&str]) -> Action {
    Action::Apply {
        batch_id: batch["batch_id"].as_str().unwrap().into(),
        translations: texts
            .iter()
            .enumerate()
            .map(|(index, text)| Row {
                id: index + 1,
                values: [("de".into(), text.to_string())].into(),
            })
            .collect(),
        dry_run: false,
    }
}

async fn check_substitution(dir: &TempDir) {
    let batch = claim(dir).await;
    assert_eq!(batch["progress"]["remaining"], 3, "{batch}");
    assert_eq!(batch["progress"]["reserved"], 3);
    assert_eq!(batch["progress"]["pending_review"], 0);
    let items = &batch["items"];
    assert_eq!(items[0]["text"], "Send %#@count@");
    assert_eq!(
        items[0]["substitutions"],
        json!([{"name":"count","arg_num":1,"format_specifier":"lld"}])
    );
    assert_eq!(items[0].get("target_substitutions"), None);
    assert_eq!(
        items[1]["path"],
        json!([{"substitution":"count"},{"plural":"one"}])
    );
    assert_eq!(
        items[2]["path"],
        json!([{"substitution":"count"},{"plural":"other"}])
    );
    let reply = job(
        dir,
        apply(&batch, &["Sende %#@count@", "%arg Datei", "%arg Dateien"]),
    )
    .await
    .unwrap();
    assert_eq!(reply["rejected"], json!([]));
    assert_eq!(reply["accepted"], 3);
    assert_eq!(
        read(dir),
        catalog(json!({
            "en":source(),"de":substitution("needs_review","Sende %#@count@","%arg Datei","%arg Dateien")
        }))
    );
}

#[tokio::test]
async fn empty_target_gets_both_the_parent_and_its_fragments() {
    let dir = write(&catalog(json!({"en":source(),"de":unit("new","")})));
    check_substitution(&dir).await;
}

#[tokio::test]
async fn add_locale_scaffold_includes_the_copied_parent() {
    let mut file: XcStringsFile = serde_json::from_value(catalog(json!({"en":source()}))).unwrap();
    assert_eq!(add_locale(&mut file, "de").unwrap(), 1);
    let dir = write(&serde_json::to_value(file).unwrap());
    check_substitution(&dir).await;
}

#[tokio::test]
async fn empty_target_preserves_both_plural_forms_through_apply_and_status() {
    let en = plural("translated", "%lld file", "%lld files");
    let dir = write(&catalog(json!({"en":en,"de":unit("new","")})));
    let batch = claim(&dir).await;
    assert_eq!(
        batch["items"],
        json!([
            {"id":1,"key":"send","text":"%lld file","targets":["de"],"path":[{"plural":"one"}],"format_specifiers":["%lld"]},
            {"id":2,"key":"send","text":"%lld files","targets":["de"],"path":[{"plural":"other"}],"format_specifiers":["%lld"]}
        ])
    );
    let reply = job(&dir, apply(&batch, &["%lld Datei", "%lld Dateien"]))
        .await
        .unwrap();
    assert_eq!(reply["rejected"], json!([]));
    assert_eq!(reply["accepted"], 2);
    assert_eq!(
        read(&dir),
        catalog(json!({"en":en,"de":plural("needs_review","%lld Datei","%lld Dateien")}))
    );
    let status = job(
        &dir,
        Action::Status {
            locales: vec!["de".into()],
        },
    )
    .await
    .unwrap();
    assert_eq!(
        status["progress"],
        json!({"total":2,"completed":2,"pending_review":2,"remaining":0,
        "reserved":0,"failed":0,"stale_keys":0,"blocked":0})
    );
}

#[tokio::test]
async fn changed_target_after_claim_rejects_the_whole_projected_shape() {
    let dir = write(&catalog(json!({"en":source(),"de":unit("new","")})));
    let batch = claim(&dir).await;
    let edited = catalog(json!({"en":source(),"de":unit("new","Entwurf")}));
    fs::write(dir.path().join("UI.xcstrings"), edited.to_string()).unwrap();
    let err = job(
        &dir,
        apply(&batch, &["Sende %#@count@", "%arg Datei", "%arg Dateien"]),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err,XcStringsError::InvalidFormat(msg) if msg == "source, context or target changed; release and claim a new batch")
    );
    assert_eq!(read(&dir), edited);
}

#[tokio::test]
async fn nonempty_parent_draft_stays_intact_when_filling_both_fragments() {
    let de = substitution("new", "Verschicke %#@count@", "", "");
    let dir = write(&catalog(json!({"en":source(),"de":de})));
    let batch = claim(&dir).await;
    assert_eq!(batch["progress"]["pending_review"], 1);
    assert_eq!(batch["progress"]["remaining"], 2);
    let reply = job(&dir, apply(&batch, &["%arg Datei", "%arg Dateien"]))
        .await
        .unwrap();
    assert_eq!(reply["accepted"], 2);
    let mut expected = substitution(
        "needs_review",
        "Verschicke %#@count@",
        "%arg Datei",
        "%arg Dateien",
    );
    expected["stringUnit"] = de["stringUnit"].clone();
    assert_eq!(read(&dir), catalog(json!({"en":source(),"de":expected})));
}

#[tokio::test]
async fn edited_fragment_prevents_reassigning_a_source_identical_parent() {
    let de = substitution("new", "Send %#@count@", "%arg Dokument", "");
    let dir = write(&catalog(json!({"en":source(),"de":de})));
    let batch = claim(&dir).await;
    assert_eq!(batch["progress"]["pending_review"], 2);
    assert_eq!(batch["progress"]["remaining"], 1);
    assert_eq!(
        batch["items"][0]["path"],
        json!([{"substitution":"count"},{"plural":"other"}])
    );
    let reply = job(&dir, apply(&batch, &["%arg Dokumente"])).await.unwrap();
    assert_eq!(reply["accepted"], 1);
    let mut expected = de;
    expected["substitutions"]["count"]["variations"]["plural"]["other"] =
        unit("needs_review", "%arg Dokumente");
    assert_eq!(read(&dir), catalog(json!({"en":source(),"de":expected})));
}

#[tokio::test]
async fn metadata_on_blank_target_blocks_reshaping_without_flattening() {
    let mut de = unit("new", "");
    de["stringUnit"]["annotation"] = json!("preserve");
    let file = catalog(json!({"en":source(),"de":de}));
    let dir = write(&file);
    let batch = claim(&dir).await;
    assert_eq!(batch["items"], json!([]));
    assert_eq!(batch["progress"]["blocked"], 3);
    assert_eq!(
        batch["diagnostics"],
        json!([{
            "code":"blocked","key":"send","locale":"de","path":[],"count":3,
            "detail":"empty stringUnit has metadata; configure its target shape in Xcode"
        }])
    );
    assert_eq!(read(&dir), file);
}

#[tokio::test]
async fn nested_substitution_scaffold_assigns_copied_references_and_blank_fragments() {
    let mut en = substitution(
        "translated",
        "Send %#@count@",
        "%arg file in %#@d@",
        "%arg files in %#@d@",
    );
    let mut dirs = plural("translated", "%arg dir", "%arg dirs");
    dirs["argNum"] = json!(2);
    dirs["formatSpecifier"] = json!("lld");
    en["substitutions"]["d"] = dirs;
    let mut file: XcStringsFile = serde_json::from_value(catalog(json!({"en":en}))).unwrap();
    assert_eq!(add_locale(&mut file, "de").unwrap(), 1);
    let dir = write(&serde_json::to_value(file).unwrap());
    let batch = claim(&dir).await;
    assert_eq!(batch["progress"]["remaining"], 5);
    assert_eq!(batch["progress"]["pending_review"], 0);
    let texts = batch["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["text"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        texts,
        [
            "Send %#@count@",
            "%arg file in %#@d@",
            "%arg files in %#@d@",
            "%arg dir",
            "%arg dirs"
        ]
    );
    let reply = job(
        &dir,
        apply(
            &batch,
            &[
                "Sende %#@count@",
                "%arg Datei in %#@d@",
                "%arg Dateien in %#@d@",
                "%arg Ordner",
                "%arg Ordnern",
            ],
        ),
    )
    .await
    .unwrap();
    assert_eq!(reply["rejected"], json!([]));
    assert_eq!(reply["accepted"], 5);
    assert_eq!(
        read(&dir)["strings"]["send"]["localizations"]["de"]["substitutions"]["count"]["variations"]
            ["plural"]["one"]["stringUnit"],
        json!({"state":"needs_review","value":"%arg Datei in %#@d@"})
    );
}

#[tokio::test]
async fn device_reference_to_root_substitution_is_assigned_with_both_fragments() {
    let mut count = plural("translated", "%arg item", "%arg items");
    count["argNum"] = json!(1);
    count["formatSpecifier"] = json!("lld");
    let source = json!({
        "substitutions":{"N":count},
        "variations":{"device":{
            "iphone":unit("translated","%#@N@ phone"),
            "other":unit("translated","%lld other")
        }}
    });
    let mut file: XcStringsFile = serde_json::from_value(catalog(json!({"en":source}))).unwrap();
    assert_eq!(add_locale(&mut file, "de").unwrap(), 1);
    let dir = write(&serde_json::to_value(file).unwrap());
    let batch = claim(&dir).await;
    assert_eq!(batch["progress"]["remaining"], 4);
    assert_eq!(batch["progress"]["pending_review"], 0);
    assert_eq!(batch["items"][0]["text"], "%#@N@ phone");
    let reply = job(
        &dir,
        apply(
            &batch,
            &[
                "%#@N@ Telefon",
                "%lld weitere",
                "%arg Objekt",
                "%arg Objekte",
            ],
        ),
    )
    .await
    .unwrap();
    assert_eq!(reply["rejected"], json!([]));
    assert_eq!(reply["accepted"], 4);
    assert_eq!(
        read(&dir)["strings"]["send"]["localizations"]["de"]["variations"]["device"]["iphone"],
        unit("needs_review", "%#@N@ Telefon")
    );
}

#[tokio::test]
async fn single_category_locale_keeps_existing_simple_slot_for_a_plain_plural() {
    let source = plural("translated", "%lld file", "%lld files");
    let dir = write(&catalog(json!({"en":source,"ja":unit("new","")})));
    let batch = job(
        &dir,
        Action::Claim {
            locales: vec!["ja".into()],
            limit: 1,
            lease_seconds: 600,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        batch["items"],
        json!([{"id":1,"key":"send","text":"%lld files","targets":["ja"],"format_specifiers":["%lld"]}])
    );
    let reply = job(
        &dir,
        Action::Apply {
            batch_id: batch["batch_id"].as_str().unwrap().into(),
            dry_run: false,
            translations: vec![Row {
                id: 1,
                values: [("ja".into(), "%lld件".into())].into(),
            }],
        },
    )
    .await
    .unwrap();
    assert_eq!(reply["accepted"], 1);
    assert_eq!(
        read(&dir)["strings"]["send"]["localizations"]["ja"],
        unit("needs_review", "%lld件")
    );
}
