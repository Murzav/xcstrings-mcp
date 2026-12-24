//! Merges must not mix, drop or misattribute data without saying so (#47).
#[path = "support/merge_support.rs"]
mod merge_support;
use merge_support::*;
use serde_json::{Value, json};
use xcstrings_mcp::service::semantic_merge::{ConflictChoice, MergeOptions, prepare_merge};

#[test]
fn every_resolution_of_a_shape_conflict_yields_one_input_shape() {
    let device = json!({"variations": {"device": {"iphone": unit("Tap"), "other": unit("Click")}}});
    let cases = [
        (
            "unit replaced by plurals",
            [
                unit("%lld files"),
                plural("%lld file", "%lld files"),
                unit("%lld documents"),
            ],
            "/strings/k/localizations/en",
        ),
        (
            "both sides dropped the plurals",
            [
                plural("%lld file", "%lld files"),
                unit("%lld a"),
                unit("%lld b"),
            ],
            "/strings/k/localizations/en",
        ),
        (
            "plurals replaced by devices",
            [plural("Go", "Go all"), device, plural("Went", "Go all")],
            "/strings/k/localizations/en/variations",
        ),
    ];
    for (name, shapes, pointer) in cases {
        let [base, current, incoming] = shapes.map(|shape| entry(json!({"en": shape})));
        let inputs = [&base, &current, &incoming];
        let conflicts = merge_with(inputs, Vec::new()).report.conflicts;
        assert_eq!(conflicts.len(), 1, "{name}");
        assert_eq!(conflicts[0].pointer, pointer, "{name}");
        assert_eq!(conflicts[0].kind, "atomic_divergence", "{name}");
        for (choice, expected) in [
            (ConflictChoice::Base, &base),
            (ConflictChoice::Current, &current),
            (ConflictChoice::Incoming, &incoming),
        ] {
            assert_eq!(
                &merged_entry(&resolve_all(inputs, choice)),
                expected,
                "{name}"
            );
        }
    }
}

#[test]
fn clean_merge_never_adds_a_second_shape() {
    let base = entry(json!({"en": {"future": 1}}));
    let mut current = plural("one", "other");
    current["future"] = json!(1);
    let mut incoming = unit("text");
    incoming["future"] = json!(1);

    let prepared = merge(
        &base,
        &entry(json!({"en": current})),
        &entry(json!({"en": incoming})),
    );

    assert_eq!(prepared.report.conflicts.len(), 1);
    assert_eq!(
        prepared.report.conflicts[0].pointer,
        "/strings/k/localizations/en"
    );
}

#[test]
fn unrelated_future_field_still_merges_with_a_shape_change() {
    let mut incoming = unit("%lld files");
    incoming["future"] = json!([1]);
    let mut expected = plural("%lld file", "%lld files");
    expected["future"] = json!([1]);

    let prepared = merge(
        &entry(json!({"en": unit("%lld files")})),
        &entry(json!({"en": plural("%lld file", "%lld files")})),
        &entry(json!({"en": incoming})),
    );

    assert_eq!(prepared.report.conflict_total, 0);
    assert_eq!(merged_entry(&prepared), entry(json!({"en": expected})));
}

#[test]
fn source_disconnected_from_its_substitution_is_an_introduced_error() {
    let en = counted("%#@n@ left", 1, "%arg file", "%arg files");
    let edited = counted("%#@n@ left", 1, "%arg file", "%arg items");
    let base = entry(json!({"en": en}));
    let mut current = en.clone();
    current["stringUnit"]["value"] = json!("Nothing left");

    let prepared = merge(
        &base,
        &entry(json!({"en": current})),
        &entry(json!({"en": edited})),
    );

    let issues: Vec<_> = prepared
        .report
        .existing_validation_issues
        .iter()
        .chain(&prepared.report.introduced_validation_issues)
        .map(|issue| {
            (
                issue.severity.as_str(),
                issue.locale.as_str(),
                issue.issue_type.as_str(),
            )
        })
        .collect();
    assert_eq!(issues, [("error", "en", "invalid_shape")]);

    let clean = merge(&base, &base, &entry(json!({"en": current})));
    assert_eq!(clean.report.introduced_validation_issues.len(), 1);
    assert_eq!(
        clean.report.introduced_validation_issues[0].message,
        "substitution 'n' has no reference in a parent stringUnit"
    );
}

#[test]
fn duplicate_members_are_rejected_in_every_input() {
    let clean = catalog(entry(json!({"en": unit("A")})));
    let duplicate =
        br#"{"sourceLanguage":"en","strings":{"k":{"comment":"lost"},"k":{}},"version":"1.0"}"#;
    for (inputs, label) in [
        ([&duplicate[..], &clean, &clean], "base"),
        ([&clean, &duplicate[..], &clean], "current"),
        ([&clean, &clean, &duplicate[..]], "incoming"),
    ] {
        let [base, current, incoming] = inputs;
        let error = prepare_merge(base, current, incoming, &MergeOptions::default()).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("JSON parse error: {label}: duplicate JSON member 'k' at line 1 column 60")
        );
    }
}

#[test]
fn contradictory_source_from_an_input_is_reported_but_a_future_device_is_not() {
    let source_errors = |node: Value| -> Vec<String> {
        let base = entry(json!({"en": unit("Go")}));
        merge(&base, &base, &entry(json!({"en": node})))
            .report
            .introduced_validation_issues
            .into_iter()
            .map(|issue| issue.message)
            .collect()
    };
    let mut mixed = plural("Go", "Go all");
    mixed["stringUnit"] = unit("Go")["stringUnit"].clone();

    assert_eq!(
        source_errors(mixed),
        ["stringUnit and variations cannot coexist safely"]
    );
    assert_eq!(
        source_errors(
            json!({"variations": {"device": {"glasses": unit("Look"), "other": unit("Go")}}})
        ),
        Vec::<String>::new()
    );
}

#[test]
fn swapped_substitution_arguments_block_the_merge() {
    let files_and_dirs = |text: &str, files: u32, dirs: u32| {
        let mut node = counted(text, files, "%arg f", "%arg ff");
        node["substitutions"]["m"] = json!({
            "argNum": dirs,
            "formatSpecifier": "lld",
            "variations": plural("%arg d", "%arg dd")["variations"],
        });
        node
    };
    let en = files_and_dirs("%#@n@ in %#@m@", 1, 2);
    let issues = |de: Value| -> Vec<(String, String)> {
        merge(
            &entry(json!({"en": en})),
            &entry(json!({"en": en})),
            &entry(json!({"en": en, "de": de})),
        )
        .report
        .introduced_validation_issues
        .into_iter()
        .filter(|issue| issue.severity == "error")
        .map(|issue| (issue.issue_type, issue.message))
        .collect()
    };

    assert_eq!(issues(files_and_dirs("%#@m@: %#@n@", 1, 2)), []);
    assert_eq!(
        issues(files_and_dirs("%#@n@ in %#@m@", 2, 1)),
        [(
            "substitution_argument_mismatch".to_string(),
            "substitution 'n' uses argument 2, but the source uses argument 1".to_string()
        )]
    );
}
