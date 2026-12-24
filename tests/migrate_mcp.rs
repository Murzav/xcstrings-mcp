//! `import_strings` over stdio follows the same rules as the `migrate` command
//! (#36, #37, #38).

use serde_json::{Value, json};

mod migrate_support;
use migrate_support::*;

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

#[test]
fn import_strings_refuses_several_tables_until_one_is_chosen() {
    let project = two_tables();

    let refused = project.import_strings(json!({"directory": "."}));
    assert!(text(&refused).contains("directory holds 2 tables (InfoPlist, Localizable)"));
    assert!(!project.path("Out.xcstrings").exists());

    project.import_strings(json!({"directory": ".", "table": "InfoPlist"}));
    assert_eq!(
        keys(&project.catalog("Out.xcstrings")),
        ["CFBundleDisplayName"]
    );
}

#[test]
fn import_strings_warns_when_listed_files_span_tables() {
    let project = two_tables();

    let result = project.import_strings(json!({"file_paths": [
        "en.lproj/Localizable.strings", "en.lproj/InfoPlist.strings"]}));

    let report: Value = serde_json::from_str(text(&result)).unwrap();
    assert_eq!(
        report["warnings"],
        json!(["files from 2 tables combined into one catalog: InfoPlist, Localizable"])
    );
    assert_eq!(report["total_keys"], 2);
}

#[test]
fn import_strings_reads_utf16_stringsdict() {
    let project = Project::new(&[("en.lproj/Localizable.stringsdict", "")]);
    write_utf16(
        &project.path("en.lproj/Localizable.stringsdict"),
        &songs_stringsdict("%#@songs@ in %@"),
    );

    project.import_strings(json!({"directory": "."}));

    assert_eq!(
        project.catalog("Out.xcstrings")["strings"]["playlist"]["localizations"]["en"]["stringUnit"]
            ["value"],
        "%#@songs@ in %2$@"
    );
}
