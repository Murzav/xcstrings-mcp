//! Small catalogs with a source and a German text for format validation tests.
#![allow(dead_code)] // Every test binary uses its own part.

use serde_json::{Value, json};
use xcstrings_mcp::model::xcstrings::XcStringsFile;
use xcstrings_mcp::service::{file_validator, parser};

pub fn unit(value: &str) -> Value {
    json!({"stringUnit": {"state": "translated", "value": value}})
}

pub fn plural(one: &str, other: &str) -> Value {
    json!({"variations": {"plural": {"one": unit(one), "other": unit(other)}}})
}

/// `%#@n@` whose number is argument 1.
pub fn substitution(parent: &str, one: &str, other: &str) -> Value {
    let mut forms = plural(one, other);
    forms["argNum"] = json!(1);
    forms["formatSpecifier"] = json!("lld");
    let mut value = unit(parent);
    value["substitutions"] = json!({"n": forms});
    value
}

pub fn catalog(source: Value, target: Value) -> XcStringsFile {
    parser::parse(
        &json!({
            "sourceLanguage": "en",
            "strings": {"k": {"localizations": {"en": source, "de": target}}},
            "version": "1.0"
        })
        .to_string(),
    )
    .unwrap()
}

pub fn errors(file: &XcStringsFile) -> Vec<(String, String)> {
    file_validator::validate_file(file, Some("de"))[0]
        .errors
        .iter()
        .map(|issue| (issue.issue_type.clone(), issue.message.clone()))
        .collect()
}

pub fn codes(source: Value, target: Value) -> Vec<String> {
    let found = errors(&catalog(source, target));
    found.into_iter().map(|(code, _)| code).collect()
}

/// Codes of the errors that concern the forms of `lieder`.
pub fn form_codes(source: Value, target: Value) -> Vec<String> {
    errors(&catalog(source, target))
        .into_iter()
        .filter(|(_, message)| message.contains(r#""substitution":"lieder""#))
        .map(|(code, _)| code)
        .collect()
}

pub const NONE: [&str; 0] = [];

/// `lieder` exists only in the translation, whose number is argument 1.
pub fn renamed_substitution(parent: &str, one: &str, other: &str) -> Value {
    let mut value = substitution(parent, one, other);
    let forms = value["substitutions"]["n"].take();
    value["substitutions"] = json!({"lieder": forms});
    value
}

pub const SONGS: &str = "%1$lld songs by %2$@";
