//! Single-key catalogs for merge tests.
#![allow(dead_code, reason = "each test binary uses its own subset")]
use serde_json::{Value, json};
use xcstrings_mcp::service::semantic_merge::{
    ConflictChoice, ConflictResolution, MergeOptions, PreparedMerge, prepare_merge,
};

pub fn unit(value: &str) -> Value {
    json!({"stringUnit": {"state": "translated", "value": value}})
}

pub fn plural(one: &str, other: &str) -> Value {
    json!({"variations": {"plural": {"one": unit(one), "other": unit(other)}}})
}

pub fn entry(localizations: Value) -> Value {
    json!({"localizations": localizations})
}

pub fn catalog(entry: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"sourceLanguage": "en", "strings": {"k": entry}, "version": "1.0"}))
        .unwrap()
}

pub fn merge_with(inputs: [&Value; 3], resolutions: Vec<ConflictResolution>) -> PreparedMerge {
    let [base, current, incoming] = inputs.map(|input| catalog(input.clone()));
    let options = MergeOptions {
        resolutions,
        ..Default::default()
    };
    prepare_merge(&base, &current, &incoming, &options).unwrap()
}

pub fn merge(base: &Value, current: &Value, incoming: &Value) -> PreparedMerge {
    merge_with([base, current, incoming], Vec::new())
}

pub fn merged_entry(prepared: &PreparedMerge) -> Value {
    let value: Value = serde_json::from_str(&prepared.content).unwrap();
    value["strings"]["k"].clone()
}

pub fn counted(text: &str, arg_num: u32, one: &str, other: &str) -> Value {
    json!({
        "stringUnit": {"state": "translated", "value": text},
        "substitutions": {"n": {
            "argNum": arg_num,
            "formatSpecifier": "lld",
            "variations": plural(one, other)["variations"],
        }},
    })
}

/// Give every conflict of the merge the same answer.
pub fn resolve_all(inputs: [&Value; 3], choice: ConflictChoice) -> PreparedMerge {
    let resolutions = merge_with(inputs, Vec::new())
        .report
        .conflicts
        .into_iter()
        .map(|conflict| ConflictResolution {
            conflict_id: conflict.id,
            choice,
        })
        .collect();
    let prepared = merge_with(inputs, resolutions);
    assert_eq!(prepared.report.unresolved_conflict_total, 0);
    prepared
}
