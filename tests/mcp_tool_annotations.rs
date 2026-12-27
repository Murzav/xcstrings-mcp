//! Every advertised tool tells clients whether it reads, adds or overwrites.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

/// The `initialize` and `tools/list` results of one session.
fn session() -> [Value; 2] {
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
    for frame in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"annotations-test","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    ] {
        writeln!(stdin, "{frame}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let results: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["result"].clone())
        .collect();
    results.try_into().unwrap()
}

fn listed_tools() -> Vec<Value> {
    let [_, list] = session();
    list["tools"].as_array().unwrap().clone()
}

/// The SDK's own default would name the server `rmcp` in every client.
#[test]
fn server_introduces_itself_by_its_own_name_and_version() {
    let [initialize, _] = session();

    assert_eq!(
        initialize["serverInfo"],
        json!({"name": "xcstrings-mcp", "version": env!("CARGO_PKG_VERSION")})
    );
}

/// Sorted names of the tools whose `annotations` equal `expected`.
fn names_with(tools: &[Value], expected: Value) -> Vec<&str> {
    let mut names: Vec<&str> = tools
        .iter()
        .filter(|tool| tool["annotations"] == expected)
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn every_tool_is_classified_by_what_it_does_to_files() {
    let tools = listed_tools();

    let reads = names_with(
        &tools,
        json!({"readOnlyHint": true, "openWorldHint": false}),
    );
    let adds = names_with(
        &tools,
        json!({"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false}),
    );
    let changes = names_with(
        &tools,
        json!({"readOnlyHint": false, "destructiveHint": true, "openWorldHint": false}),
    );

    assert_eq!(
        reads,
        [
            "check_translations",
            "discover_files",
            "get_context",
            "get_coverage",
            "get_diff",
            "get_glossary",
            "get_key",
            "get_plurals",
            "get_review_queue",
            "get_stale",
            "get_translation_status",
            "get_untranslated",
            "list_files",
            "list_locales",
            "parse_xcstrings",
            "resume_translation_batch",
            "search_keys",
            "validate_translations",
        ]
    );
    assert_eq!(
        adds,
        [
            "add_keys",
            "add_locale",
            "create_xcstrings",
            "get_translation_batch",
            "import_strings"
        ]
    );
    assert_eq!(
        changes,
        [
            "approve_translations",
            "delete_keys",
            "delete_translations",
            "export_xliff",
            "import_xliff",
            "merge_xcstrings",
            "release_translation_batch",
            "remove_locale",
            "rename_key",
            "submit_translation_batch",
            "submit_translations",
            "sync_source_changes",
            "update_comments",
            "update_context",
            "update_glossary",
        ]
    );
    assert_eq!(reads.len() + adds.len() + changes.len(), tools.len());
}

#[test]
fn every_tool_has_a_distinct_title() {
    let tools = listed_tools();

    let mut titles: Vec<&str> = tools
        .iter()
        .map(|tool| tool["title"].as_str().unwrap_or(""))
        .collect();
    titles.sort_unstable();
    titles.dedup();

    assert_eq!(titles.len(), tools.len());
    assert_ne!(titles[0], "");
}
