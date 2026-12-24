//! Approval compares format arguments even when no single source leaf matches.
use serde_json::{Value, json};
use xcstrings_mcp::model::workflow::{
    ApprovalRequest, ReviewItem, ReviewQuery, SyncMode, WorkflowCode, WorkflowDocument,
};
use xcstrings_mcp::service::{parser, workflow};

const IDENTITY: &str = "/catalog.xcstrings";

fn unit(state: &str, value: &str) -> Value {
    json!({"stringUnit": {"state": state, "value": value}})
}

fn devices(branches: &[(&str, &str)]) -> Value {
    let branches: serde_json::Map<_, _> = branches
        .iter()
        .map(|(device, text)| (device.to_string(), unit("translated", text)))
        .collect();
    json!({"variations": {"device": branches}})
}

/// Queue the only draft of the catalog and try to approve it as shown.
fn approve(key: &str, localizations: Value) -> (ReviewItem, Vec<(WorkflowCode, String)>) {
    let catalog = json!({
        "sourceLanguage": "en",
        "strings": {key: {"localizations": localizations}},
        "version": "1.0",
    });
    let file = parser::parse(&catalog.to_string()).unwrap();
    let empty = WorkflowDocument::default();
    let sync =
        workflow::plan_source_sync(IDENTITY, &file, &empty, SyncMode::AdoptExisting).unwrap();
    let document = workflow::plan_checkpoint(&file, &empty, &sync).unwrap();
    let query: ReviewQuery = serde_json::from_value(json!({})).unwrap();
    let mut page = workflow::review_queue(IDENTITY, &file, &document, &query).unwrap();
    assert_eq!(page.items.len(), 1);
    let item = page.items.remove(0);
    let request: ApprovalRequest = serde_json::from_value(json!({
        "key": item.destination.key,
        "locale": item.destination.locale,
        "path": item.destination.path,
        "expected_source_version": item.source_version,
        "expected_target_version": item.target_version,
    }))
    .unwrap();
    let plan = workflow::plan_approval(IDENTITY, &file, &document, &[request]).unwrap();
    let rejected = plan
        .report
        .rejected
        .into_iter()
        .map(|rejection| (rejection.code, rejection.message))
        .collect();
    (item, rejected)
}

const MISSING_ARGUMENT: &str =
    "format specifier count mismatch: source has 1 format arguments, translation has 0";

#[test]
fn draft_without_the_argument_of_every_device_source_is_rejected() {
    let (item, rejected) = approve(
        "tap_key",
        json!({
            "en": devices(&[("iphone", "Tap %@"), ("mac", "Click %@")]),
            "de": unit("needs_review", "Tippen"),
        }),
    );

    assert_eq!(item.source_text, "Tap %@");
    assert_eq!(
        rejected,
        [(WorkflowCode::FormatMismatch, MISSING_ARGUMENT.to_string())]
    );
}

#[test]
fn draft_for_a_device_the_source_lacks_is_checked_against_the_others() {
    let (item, rejected) = approve(
        "tap_key",
        json!({
            "en": devices(&[("iphone", "Tap %@"), ("mac", "Click %@")]),
            "de": {"variations": {"device": {"ipad": unit("needs_review", "Tippen")}}},
        }),
    );

    assert_eq!(item.source_text, "Tap %@");
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].0, WorkflowCode::FormatMismatch);
}

#[test]
fn draft_matching_the_arguments_of_one_device_source_is_approvable() {
    for value in ["Tippen %@", "Klicken"] {
        let (_, rejected) = approve(
            "tap_key",
            json!({
                "en": devices(&[("iphone", "Tap %@"), ("mac", "Click")]),
                "de": unit("needs_review", value),
            }),
        );

        assert_eq!(rejected, [], "{value}");
    }
}

#[test]
fn draft_is_compared_with_a_key_that_is_the_source_text() {
    let (item, rejected) = approve("Hello %@", json!({"de": unit("needs_review", "Hallo")}));

    assert_eq!(item.source_text, "Hello %@");
    assert_eq!(
        rejected,
        [(WorkflowCode::FormatMismatch, MISSING_ARGUMENT.to_string())]
    );
}

#[test]
fn symbolic_key_without_source_text_does_not_forbid_arguments() {
    let (_, rejected) = approve(
        "greeting_title",
        json!({"de": unit("needs_review", "Hallo %@")}),
    );

    assert_eq!(rejected, []);
}
