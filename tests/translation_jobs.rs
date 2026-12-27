use serde_json::{Value, json};
use std::fs;
use tempfile::TempDir;
use xcstrings_mcp::{
    XcStringsError,
    jobs::{Action, Row, dispatch},
};

struct Jobs(TempDir);

impl Jobs {
    fn new() -> Self {
        let jobs = Self(TempDir::new().unwrap());
        jobs.write(json!({"Open %@":{"comment":"button"}}));
        jobs
    }
    fn path(&self) -> std::path::PathBuf {
        self.0.path().join("Test.xcstrings")
    }
    fn write(&self, strings: Value) {
        fs::write(
            self.path(),
            json!({"sourceLanguage":"en","version":"1.0","strings":strings}).to_string(),
        )
        .unwrap();
    }
    fn read(&self) -> Value {
        serde_json::from_slice(&fs::read(self.path()).unwrap()).unwrap()
    }
    async fn run(&self, action: Action) -> Result<Value, XcStringsError> {
        dispatch(
            &self.path(),
            &self.0.path().join("glossary.json"),
            action,
            false,
        )
        .await
    }
    async fn claim(&self, locale: &str) -> String {
        let result = self
            .run(Action::Claim {
                locales: vec![locale.into()],
                limit: 1,
                lease_seconds: 1800,
            })
            .await
            .unwrap();
        result["batch_id"].as_str().unwrap().into()
    }
}
fn apply(id: &str, entries: Value, dry_run: bool) -> Action {
    Action::Apply {
        batch_id: id.into(),
        translations: serde_json::from_value::<Vec<Row>>(entries).unwrap(),
        dry_run,
    }
}
fn de(id: &str) -> Action {
    apply(id, json!([{"id":1,"values":{"de":"Öffne %@"}}]), false)
}

#[tokio::test]
async fn stale_target_fails_after_successful_preview_and_another_locale_can_commit() {
    let jobs = Jobs::new();
    let de_id = jobs.claim("de").await;
    let fr_id = jobs.claim("fr").await;
    let preview = jobs
        .run(apply(
            &de_id,
            json!([{"id":1,"values":{"de":"Öffne %@"}}]),
            true,
        ))
        .await
        .unwrap();
    assert_eq!(preview["accepted"], 1);
    jobs.write(json!({"Open %@":{"comment":"button","localizations":{"de":{"stringUnit":{"state":"new","value":"Extern %@"}}}}}));
    let before = jobs.read();
    assert!(
        matches!(jobs.run(de(&de_id)).await,Err(XcStringsError::InvalidFormat(reason)) if reason.contains("target changed"))
    );
    assert_eq!(jobs.read(), before);
    let response = jobs
        .run(apply(
            &fr_id,
            json!([{"id":1,"values":{"fr":"Ouvrir %@"}}]),
            false,
        ))
        .await
        .unwrap();
    assert_eq!(response["accepted"], 1);
    assert_eq!(
        jobs.read()["strings"]["Open %@"]["localizations"],
        json!({
            "de":{"stringUnit":{"state":"new","value":"Extern %@"}},
            "fr":{"stringUnit":{"state":"needs_review","value":"Ouvrir %@"}}
        })
    );
    assert!(
        matches!(jobs.run(Action::Resume{batch_id:fr_id}).await,Err(XcStringsError::InvalidFormat(reason)) if reason.contains("already committed"))
    );
}

#[tokio::test]
async fn changed_glossary_or_comment_invalidates_the_original_batch() {
    let jobs = Jobs::new();
    let id = jobs.claim("de").await;
    let policy = jobs.0.path().join("glossary.json");
    fs::write(&policy, "{}").unwrap();
    assert!(
        matches!(jobs.run(de(&id)).await,Err(XcStringsError::InvalidFormat(reason)) if reason.contains("glossary changed"))
    );
    fs::remove_file(policy).unwrap();
    jobs.write(json!({"Open %@":{"comment":"menu"}}));
    assert!(
        matches!(jobs.run(de(&id)).await,Err(XcStringsError::InvalidFormat(reason)) if reason.contains("context"))
    );
    assert_eq!(
        jobs.read()["strings"],
        json!({"Open %@":{"comment":"menu"}})
    );
}

#[tokio::test]
async fn listing_all_leases_remains_available_after_a_locale_alias_conflict() {
    let jobs = Jobs::new();
    let id = jobs.claim("pt-BR").await;
    jobs.write(json!({"Open %@":{"comment":"button"},"Else":{"localizations":{"pt_br":{"stringUnit":{"state":"new","value":""}}}}}));
    let listing = jobs.run(Action::Status { locales: vec![] }).await.unwrap();
    assert_eq!(listing["active_batches"][0]["batch_id"], id);
    assert_eq!(listing["active_batches"][0]["locales"], json!(["pt-BR"]));
    let released = jobs
        .run(Action::Release {
            batch_id: id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(released, json!({"released":true,"batch_id":id}));
    assert_eq!(
        jobs.run(Action::Status { locales: vec![] }).await.unwrap()["active_batches"],
        json!([])
    );
}

#[tokio::test]
async fn duplicate_and_invalid_rows_never_spend_the_reservation() {
    let jobs = Jobs::new();
    let id = jobs.claim("de").await;
    let original = jobs.read();
    let duplicate = json!([{"id":1,"values":{"de":"Eins %@"}},{"id":1,"values":{"de":"Zwei %@"}}]);
    assert!(
        matches!(jobs.run(apply(&id,duplicate,false)).await,Err(XcStringsError::InvalidFormat(reason)) if reason=="duplicate item id 1")
    );
    let invalid = jobs
        .run(apply(
            &id,
            json!([{"id":1,"values":{"de":"Öffnen"}}]),
            false,
        ))
        .await
        .unwrap();
    assert_eq!(invalid["accepted"], 0);
    assert_eq!(invalid["rejected"][0]["id"], 1);
    let state = jobs
        .run(Action::Status {
            locales: vec!["de".into()],
        })
        .await
        .unwrap();
    assert_eq!(
        state["progress"],
        json!({"total":1,"completed":0,"pending_review":0,"reserved":1,"blocked":0,"failed":1,"remaining":1,"stale_keys":0})
    );
    assert_eq!(jobs.read(), original);
    assert_eq!(jobs.run(de(&id)).await.unwrap()["accepted"], 1);
    assert!(
        matches!(jobs.run(de(&id)).await,Err(XcStringsError::InvalidFormat(reason)) if reason.contains("already committed"))
    );
    assert_eq!(
        jobs.read()["strings"]["Open %@"]["localizations"]["de"]["stringUnit"],
        json!({"state":"needs_review","value":"Öffne %@"})
    );
}
