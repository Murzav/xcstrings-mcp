//! An argument a tool does not know must be refused: ignoring `dry_run` on a
//! tool without that option writes the file the caller wanted to preview.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

/// Responses to `requests`, in order, from one fresh server.
fn session(requests: &[(&str, Value)]) -> Vec<Value> {
    let dir = TempDir::new().unwrap();
    let mut child = Command::new(assert_cmd::cargo::cargo_bin!("xcstrings-mcp"))
        .arg("--glossary-path")
        .arg(dir.path().join("glossary.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let initialize = json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"arguments-test","version":"1"}});
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":initialize})
    )
    .unwrap();
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    for (index, (method, params)) in requests.iter().enumerate() {
        let frame = json!({"jsonrpc":"2.0","id":index + 1,"method":method,"params":params});
        writeln!(stdin, "{frame}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let mut responses: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    responses.sort_by_key(|response| response["id"].as_u64());
    responses.split_off(1)
}

fn tools() -> Vec<Value> {
    session(&[("tools/list", json!({}))])[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .clone()
}

fn call(tool: &str, arguments: Value) -> (&'static str, Value) {
    ("tools/call", json!({"name": tool, "arguments": arguments}))
}

/// Text of a tool result that reports an error.
fn refusal(response: &Value) -> &str {
    assert_eq!(response["result"]["isError"], true, "{response}");
    response["result"]["content"][0]["text"].as_str().unwrap()
}

/// Object schemas, by their path, that accept properties they do not declare.
fn open_objects(schema: &Value, path: &str, found: &mut Vec<String>) {
    match schema {
        Value::Object(object) => {
            if object.contains_key("properties")
                && object.get("additionalProperties") != Some(&json!(false))
            {
                found.push(path.to_owned());
            }
            for (name, value) in object {
                open_objects(value, &format!("{path}/{name}"), found);
            }
        }
        Value::Array(values) => {
            for (index, value) in values.iter().enumerate() {
                open_objects(value, &format!("{path}/{index}"), found);
            }
        }
        _ => {}
    }
}

#[test]
fn every_tool_refuses_an_argument_it_does_not_declare() {
    let tools = tools();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let requests: Vec<_> = names
        .iter()
        .map(|name| call(name, json!({"no_such_argument": true})))
        .collect();

    let responses = session(&requests);

    assert_eq!(names.len(), 38);
    assert_eq!(responses.len(), names.len());
    for (name, response) in names.iter().zip(&responses) {
        let message = refusal(response);
        assert!(
            message.contains("unknown field `no_such_argument`"),
            "{name}: {message}"
        );
    }
}

/// Glossary terms and authored context keep fields they do not know by design;
/// everything else a client sends is closed, nested objects included.
#[test]
fn input_schemas_announce_that_unknown_arguments_are_refused() {
    let mut open = Vec::new();
    for tool in tools() {
        assert_eq!(
            tool["inputSchema"]["additionalProperties"], false,
            "{}",
            tool["name"]
        );
        open_objects(
            &tool["inputSchema"],
            tool["name"].as_str().unwrap(),
            &mut open,
        );
    }
    open.sort();

    assert_eq!(
        open,
        [
            "update_context/$defs/AuthoredContext",
            "update_context/$defs/ContextFields",
            "update_context/$defs/LeafContextOverride",
            "update_context/$defs/ScreenshotReference",
            "update_context/$defs/VariableMeaning",
            "update_glossary/$defs/GlossaryTerm",
            "update_glossary/$defs/TermException",
            "update_glossary/$defs/TermScope",
        ]
    );
}

#[test]
fn unsupported_dry_run_does_not_write() {
    const CATALOG: &str = r#"{"sourceLanguage":"en","strings":{"open":{}},"version":"1.0"}"#;
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("Localizable.xcstrings");
    std::fs::write(&path, CATALOG).unwrap();

    let responses = session(&[call(
        "add_locale",
        json!({"file_path": path, "locale": "fr", "dry_run": true}),
    )]);

    assert_eq!(
        refusal(&responses[0]),
        "failed to deserialize parameters: unknown field `dry_run`, expected `file_path` or `locale`"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), CATALOG);
}

#[test]
fn unknown_field_inside_a_translation_is_refused() {
    let responses = session(&[call(
        "submit_translations",
        json!({"translations": [{
            "key": "open",
            "expected_source_version": "",
            "locale": "de",
            "value": "",
            "plural_form": {"other": "Dateien"},
        }]}),
    )]);

    let message = refusal(&responses[0]);
    assert!(message.contains("unknown field `plural_form`"), "{message}");
}

#[test]
fn unknown_field_beside_a_context_edit_is_refused() {
    let responses = session(&[call(
        "update_context",
        json!({"edits": [{"action": "set", "key": "open", "context": {}, "screen": "Editor"}]}),
    )]);

    let message = refusal(&responses[0]);
    assert!(message.contains("unknown field `screen`"), "{message}");
}

#[test]
fn check_translations_requires_targets_and_advertises_bounded_problem_pages() {
    let tools = tools();
    let tool = tools
        .iter()
        .find(|tool| tool["name"] == "check_translations")
        .unwrap();
    let schema = &tool["inputSchema"];
    let fields = &schema["properties"];

    assert_eq!(schema["required"], json!(["locales"]));
    assert_eq!(fields["locales"]["minItems"], 1);
    assert_eq!(fields["locales"]["items"]["type"], "string");
    assert_eq!(fields["limit"]["minimum"], 1);
    assert_eq!(fields["limit"]["maximum"], 100);
    assert_eq!(fields["limit"]["default"], 20);
    assert_eq!(fields["offset"]["default"], 0);
    assert_eq!(fields["include_advisories"]["default"], false);
    let validator = jsonschema::options().build(schema).unwrap();
    assert!(validator.is_valid(&json!({
        "file_path": "Localizable.xcstrings", "locales": ["de", "fr"],
        "limit": 100, "offset": 20, "expected_report_version": "v1", "include_advisories": true
    })));
}

#[test]
fn compact_batches_are_optional_and_submission_forms_are_exclusive() {
    let tools = tools();
    let schema = |name| &tools.iter().find(|t| t["name"] == name).unwrap()["inputSchema"];
    assert_eq!(
        schema("get_translation_batch")["properties"]["compact"]["default"],
        false
    );
    assert_eq!(
        schema("resume_translation_batch")["properties"]["compact"]["default"],
        false
    );
    assert_eq!(
        schema("get_translation_batch")["properties"]["model_view"]["default"],
        false
    );
    assert_eq!(
        schema("resume_translation_batch")["properties"]["model_view"]["default"],
        false
    );
    assert_eq!(
        schema("submit_translation_batch")["$defs"]["NextBatch"]["properties"]["model_view"]["type"],
        "boolean"
    );
    let validator = jsonschema::options()
        .build(schema("submit_translation_batch"))
        .unwrap();
    assert!(
        validator
            .is_valid(&json!({"batch_id":"b","translations":[{"id":1,"values":{"de":"Öffnen"}}]}))
    );
    assert!(
        validator.is_valid(&json!({"batch_id":"b","locale":"de","values_by_id":{"1":"Öffnen"}}))
    );
    for (fields, _) in invalid_submission_forms() {
        assert!(!validator.is_valid(&fields), "{fields}");
    }
}

fn invalid_submission_forms() -> Vec<(Value, &'static str)> {
    let form = "provide either translations or both locale and values_by_id";
    let id = "values_by_id requires positive decimal item IDs without leading zeros";
    let null = "failed to deserialize parameters: invalid type: null, expected a map";
    vec![
        (json!({"batch_id":"b"}), form),
        (json!({"batch_id":"b","values_by_id":{"1":"Öffnen"}}), form),
        (json!({"batch_id":"b","locale":"de"}), form),
        (
            json!({"batch_id":"b","translations":[],"locale":"de"}),
            form,
        ),
        (
            json!({"batch_id":"b","translations":[],"values_by_id":{"1":"Öffnen"}}),
            form,
        ),
        (
            json!({"batch_id":"b","translations":[],"locale":"de","values_by_id":{"1":"Öffnen"}}),
            form,
        ),
        (
            json!({"batch_id":"b","locale":"de","values_by_id":{"01":"Öffnen"}}),
            id,
        ),
        (
            json!({"batch_id":"b","locale":"de","values_by_id":{"0":"Öffnen"}}),
            id,
        ),
        (
            json!({"batch_id":"b","locale":"de","values_by_id":{"+1":"Öffnen"}}),
            id,
        ),
        (
            json!({"batch_id":"b","locale":"de","values_by_id":{"-1":"Öffnen"}}),
            id,
        ),
        (
            json!({"batch_id":"b","locale":"de","values_by_id":{"":"Öffnen"}}),
            id,
        ),
        (
            json!({"batch_id":"b","locale":"de","values_by_id":null}),
            null,
        ),
    ]
}

#[test]
fn malformed_submissions_are_refused_before_dispatch() {
    let (calls, expected): (Vec<_>, Vec<_>) = invalid_submission_forms()
        .into_iter()
        .map(|(form, error)| (call("submit_translation_batch", form), error))
        .unzip();
    let results = session(&calls);
    assert_eq!(results.iter().map(refusal).collect::<Vec<_>>(), expected);
}

/// An omitted `dry_run` must keep meaning "preview" for the sync tool.
#[test]
fn omitted_sync_and_queue_arguments_keep_their_defaults() {
    let tools = tools();
    let defaults = |name: &str| {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        tool["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, schema)| (name.clone(), schema["default"].clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };

    assert_eq!(
        json!(defaults("sync_source_changes")),
        json!({"file_path": null, "mode": "review", "dry_run": true, "expected": null})
    );
    assert_eq!(
        json!(defaults("get_review_queue")),
        json!({
            "file_path": null,
            "locale": null,
            "reasons": [],
            "batch_size": 50,
            "offset": 0,
            "expected_queue_version": null,
        })
    );
}
