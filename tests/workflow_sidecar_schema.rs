//! The sidecar is committed by users: version 1 must stay readable, and version 2
//! must hold the same evidence without a source copy per translation.
mod workflow_support;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use workflow_support::*;
use xcstrings_mcp::model::{translation::TranslationDestination, workflow::*, xcstrings::paths::*};
use xcstrings_mcp::service::workflow;

fn snapshot(key: &str, text: &str) -> SourceSnapshot {
    let mut file = catalog();
    set_source(&mut file, text);
    workflow::source_snapshot(&file, &WorkflowDocument::default(), key).unwrap()
}

fn version(digit: char) -> String {
    format!("target-content-v1:sha256:{}", digit.to_string().repeat(64))
}

fn pending(locale: &str, path: LeafPath, digit: char) -> PendingReview {
    PendingReview {
        destination: TranslationDestination {
            key: "delete".into(),
            locale: locale.into(),
            path,
        },
        old_source: None,
        new_source: snapshot("delete", "Delete"),
        target_content_version: version(digit),
        extra: Default::default(),
    }
}

/// Baseline of `delete` plus one record for every way a record can differ.
fn document() -> WorkflowDocument {
    let mut document = WorkflowDocument {
        source_baseline: Some(SourceBaseline {
            sources: [("delete".to_owned(), snapshot("delete", "Delete"))].into(),
            extra: [("futureBaseline".to_owned(), json!([1, 2]))].into(),
        }),
        extra: [("futureRoot".to_owned(), json!({"state": "keep"}))].into(),
        ..Default::default()
    };
    let mut changed = pending("fr", vec![], 'b');
    changed.old_source = Some(snapshot("delete", "Remove"));
    let mut superseded = pending("it", vec![], 'c');
    superseded.new_source = snapshot("delete", "Erase");
    superseded.extra = [("futureRecord".to_owned(), json!(7))].into();
    let mut without_baseline = pending("de", vec![], 'e');
    without_baseline.destination.key = "save".into();
    without_baseline.new_source = snapshot("save", "Delete");
    document.pending_review = vec![
        pending("de", vec![], 'a'),
        changed,
        superseded,
        pending("uk", vec![LeafStep::Plural("few".into())], 'd'),
        without_baseline,
    ];
    document
}

fn packed(document: &WorkflowDocument) -> Value {
    serde_json::from_str(&workflow::format_document(document).unwrap()).unwrap()
}

fn error(json: &Value) -> String {
    workflow::parse_document(&json.to_string())
        .unwrap_err()
        .to_string()
}

#[test]
fn pending_reviews_are_stored_once_per_key_and_source() {
    assert_eq!(
        packed(&document()),
        json!({
            "version": 2,
            "source_baseline": {
                "sources": {"delete": snapshot("delete", "Delete")},
                "futureBaseline": [1, 2]
            },
            "contexts": {},
            "pending_review_groups": {
                "delete": [
                    {"old_source": null, "targets": [
                        {"locale": "de", "target_content_version": version('a')},
                        {"locale": "uk", "path": [{"plural": "few"}],
                         "target_content_version": version('d')}
                    ]},
                    {"old_source": snapshot("delete", "Remove"), "targets": [
                        {"locale": "fr", "target_content_version": version('b')}
                    ]},
                    {"old_source": null, "new_source": snapshot("delete", "Erase"), "targets": [
                        {"locale": "it", "target_content_version": version('c'),
                         "extra": {"futureRecord": 7}}
                    ]}
                ],
                "save": [
                    {"old_source": null, "new_source": snapshot("save", "Delete"), "targets": [
                        {"locale": "de", "target_content_version": version('e')}
                    ]}
                ]
            },
            "futureRoot": {"state": "keep"}
        })
    );
}

#[test]
fn version_2_reads_back_as_the_same_document() {
    let text = workflow::format_document(&document()).unwrap();
    let restored = workflow::parse_document(&text).unwrap();

    assert_eq!(restored, document());
    assert_eq!(workflow::format_document(&restored).unwrap(), text);
}

#[test]
fn version_1_file_with_pending_reviews_reads_as_the_same_document() {
    // The model serializes as version 1, the exact layout that 3.x wrote.
    let old = serde_json::to_value(document()).unwrap();
    assert_eq!(old["version"], 1);
    assert_eq!(
        old["pending_review"][0],
        json!({
            "destination": {"key": "delete", "locale": "de", "path": []},
            "old_source": null,
            "new_source": snapshot("delete", "Delete"),
            "target_content_version": version('a')
        })
    );

    let restored = workflow::parse_document(&old.to_string()).unwrap();

    assert_eq!(restored, document());
}

#[test]
fn document_without_pending_reviews_stays_in_version_1_for_older_servers() {
    let mut document = document();
    document.pending_review.clear();

    assert_eq!(
        packed(&document),
        json!({
            "version": 1,
            "source_baseline": {
                "sources": {"delete": snapshot("delete", "Delete")},
                "futureBaseline": [1, 2]
            },
            "contexts": {},
            "pending_review": [],
            "futureRoot": {"state": "keep"}
        })
    );
}

#[test]
fn another_language_adds_no_source_copy() {
    let mut document = document();
    document.pending_review.truncate(1);
    let count = |document: &WorkflowDocument| {
        workflow::format_document(document)
            .unwrap()
            .matches("Destructive button")
            .count()
    };
    assert_eq!(count(&document), 1);

    document.pending_review.push(pending("fr", vec![], 'b'));

    assert_eq!(count(&document), 1);
}

#[test]
fn ambiguous_or_incomplete_version_2_files_are_refused() {
    let valid = packed(&document());

    let mut orphan = valid.clone();
    orphan["pending_review_groups"]["save"][0]
        .as_object_mut()
        .unwrap()
        .remove("new_source");
    assert_eq!(
        error(&orphan),
        "invalid format: invalid_pending_review: key \"save\" has neither a new source nor a baseline"
    );

    let mut both = valid.clone();
    both["pending_review"] = json!([]);
    assert_eq!(
        error(&both),
        "invalid format: invalid_pending_review: \"pending_review\" does not belong to this workflow version"
    );

    let mut unknown = valid.clone();
    unknown["pending_review_groups"]["save"][0]["future"] = json!(1);
    assert!(error(&unknown).contains("unknown field `future`"));

    let mut duplicate = valid.clone();
    duplicate["pending_review_groups"]["delete"][1]["targets"][0]["locale"] = json!("de");
    assert_eq!(
        error(&duplicate),
        "invalid format: duplicate_pending_review: duplicate destination"
    );

    let mut foreign = valid;
    foreign["pending_review_groups"]["delete"][1]["old_source"]["key"] = json!("save");
    assert_eq!(
        error(&foreign),
        "invalid format: invalid_source_snapshot: malformed snapshot for key \"delete\""
    );
}

#[test]
fn version_1_file_with_version_2_groups_is_refused() {
    assert_eq!(
        error(&json!({"version": 1, "pending_review_groups": {}})),
        "invalid format: invalid_pending_review: \"pending_review_groups\" does not belong to this workflow version"
    );
}

/// Version 1 keeps unknown members next to these names, version 2 has others.
const RESERVED: [&str; 8] = [
    "key",
    "locale",
    "path",
    "targets",
    "extra",
    "future",
    "state",
    "pending_review",
];

#[test]
fn unknown_version_1_members_named_like_version_2_ones_survive() {
    let mut old = serde_json::to_value(document()).unwrap();
    for (index, name) in RESERVED.iter().enumerate() {
        old["pending_review"][0][*name] = json!({"unknown": index});
    }
    let model = workflow::parse_document(&old.to_string()).unwrap();
    assert_eq!(model.pending_review[0].extra.len(), RESERVED.len());

    let text = workflow::format_document(&model).unwrap();

    assert_eq!(workflow::parse_document(&text).unwrap(), model);
}

#[test]
fn version_1_names_inside_a_version_2_target_are_refused() {
    let names = [
        "destination",
        "old_source",
        "new_source",
        "target_content_version",
    ];
    for name in names {
        let mut raw = packed(&document());
        raw["pending_review_groups"]["delete"][0]["targets"][0]["extra"] = json!({name: 1});
        assert_eq!(
            error(&raw),
            format!(
                "invalid format: invalid_pending_review: unknown data may not use the name {name:?}"
            )
        );
    }
}

#[test]
fn unknown_member_next_to_the_target_fields_is_refused_not_dropped() {
    let mut raw = packed(&document());
    raw["pending_review_groups"]["delete"][0]["targets"][0]["future"] = json!(1);
    assert!(error(&raw).contains("unknown field `future`"));
}

mod properties {
    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeMap;

    fn unknown() -> impl Strategy<Value = BTreeMap<String, Value>> {
        let value = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            any::<i64>().prop_map(Value::from),
            ".{0,6}".prop_map(Value::from),
            proptest::collection::vec(any::<u8>(), 0..3).prop_map(|items| json!({"a": items})),
        ];
        let name = prop_oneof![
            proptest::sample::select(RESERVED.to_vec()).prop_map(str::to_owned),
            "x[a-z]{1,4}",
        ];
        proptest::collection::btree_map(name, value, 0..4)
    }

    fn source(key: &'static str) -> impl Strategy<Value = SourceSnapshot> {
        proptest::sample::select(vec!["Delete", "Erase", "Remove"])
            .prop_map(move |text| snapshot(key, text))
    }

    fn records(key: &'static str) -> impl Strategy<Value = Vec<PendingReview>> {
        let path = prop_oneof![
            Just(vec![]),
            Just(vec![LeafStep::Plural("few".into())]),
            Just(vec![
                LeafStep::Substitution("n".into()),
                LeafStep::Plural("other".into())
            ]),
        ];
        let record = (
            proptest::option::of(source(key)),
            source(key),
            proptest::sample::select(vec!['a', 'b', '0']),
            unknown(),
        );
        proptest::collection::hash_map(("[a-c]{2}", path), record, 0..6).prop_map(move |records| {
            records
                .into_iter()
                .map(
                    |((locale, path), (old_source, new_source, digit, extra))| PendingReview {
                        old_source,
                        new_source,
                        target_content_version: version(digit),
                        extra,
                        destination: TranslationDestination {
                            key: key.into(),
                            locale,
                            path,
                        },
                    },
                )
                .collect()
        })
    }

    fn sorted(mut document: WorkflowDocument) -> WorkflowDocument {
        document.pending_review.sort_by_key(|record| {
            let at = &record.destination;
            (
                at.key.clone(),
                at.locale.clone(),
                json!(at.path).to_string(),
            )
        });
        document
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]
        #[test]
        fn version_1_and_2_hold_the_same_document(
            delete in records("delete"),
            save in records("save"),
            baseline in proptest::option::of(source("delete")),
            extra in unknown(),
        ) {
            let mut document = WorkflowDocument {
                source_baseline: baseline.map(|source| SourceBaseline {
                    sources: [("delete".to_owned(), source)].into(),
                    ..Default::default()
                }),
                pending_review: [delete, save].concat(),
                extra,
                ..Default::default()
            };
            document.extra.remove("pending_review");

            let old = serde_json::to_string(&document).unwrap();
            let model = workflow::parse_document(&old).unwrap();
            let text = workflow::format_document(&model).unwrap();
            let restored = workflow::parse_document(&text).unwrap();

            prop_assert_eq!(&model, &document);
            prop_assert_eq!(&restored, &sorted(document));
            // Groups follow the record order, so the text is stable once that is sorted.
            let stable = workflow::format_document(&restored).unwrap();
            let again = workflow::parse_document(&stable).unwrap();
            prop_assert_eq!(workflow::format_document(&again).unwrap(), stable);
        }
    }
}
