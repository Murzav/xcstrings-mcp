#![cfg(unix)]
use std::{fs, os::unix::fs::symlink, time::Duration};

use assert_cmd::Command;

#[test]
fn migrate_finishes_when_the_tree_links_back_to_its_parents() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("App");
    for name in ["One", "Two", "Three"] {
        fs::create_dir_all(root.join(name)).unwrap();
        symlink(&root, root.join(name).join("up")).unwrap();
    }
    fs::create_dir(root.join("Two/en.lproj")).unwrap();
    fs::write(
        root.join("Two/en.lproj/Localizable.strings"),
        "\"title\" = \"Start\";\n",
    )
    .unwrap();
    let output = tmp.path().join("Localizable.xcstrings");

    Command::cargo_bin("xcstrings-mcp")
        .unwrap()
        .args(["migrate", "--source-language", "en", "--directory"])
        .arg(&root)
        .arg("--output")
        .arg(&output)
        .timeout(Duration::from_secs(20))
        .assert()
        .success();

    let catalog: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&output).unwrap()).unwrap();
    assert_eq!(
        catalog["strings"],
        serde_json::json!({"title": {
            "extractionState": "migrated",
            "localizations": {"en": {"stringUnit": {"state": "translated", "value": "Start"}}}
        }})
    );
}
