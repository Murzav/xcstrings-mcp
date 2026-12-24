//! Fixtures shared by the migration tests.

// Every test binary compiles this module and uses its own part of it.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::{Value, json};
use tempfile::TempDir;

pub struct Project {
    dir: TempDir,
}

impl Project {
    pub fn new(files: &[(&str, &str)]) -> Self {
        let dir = TempDir::new().unwrap();
        for (path, content) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        Self { dir }
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    pub fn migrate(&self, output: &str, extra: &[&str]) -> assert_cmd::assert::Assert {
        cargo_bin_cmd!("xcstrings-mcp")
            .args(["--json", "migrate", "--source-language", "en", "--output"])
            .arg(self.path(output))
            .args(extra)
            .current_dir(self.dir.path())
            .assert()
    }

    pub fn report(&self, output: &str, extra: &[&str]) -> Value {
        let assert = self.migrate(output, extra).success();
        serde_json::from_slice(&assert.get_output().stdout).unwrap()
    }

    /// `import_strings` over stdio; relative paths resolve inside the project.
    pub fn import_strings(&self, mut arguments: Value) -> Value {
        arguments["source_language"] = json!("en");
        arguments["output_path"] = json!(self.path("Out.xcstrings"));
        let frames = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-06-18","capabilities":{},
                "clientInfo":{"name":"migrate-test","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
                "name":"import_strings","arguments":arguments}}),
        ]
        .map(|frame| format!("{frame}\n"))
        .concat();
        let assert = cargo_bin_cmd!("xcstrings-mcp")
            .arg("--glossary-path")
            .arg(self.path("glossary.json"))
            .current_dir(self.dir.path())
            .write_stdin(frames)
            .assert()
            .success();
        let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
        let reply: Value = serde_json::from_str(stdout.lines().nth(1).unwrap()).unwrap();
        reply["result"].clone()
    }

    pub fn catalog(&self, output: &str) -> Value {
        read_catalog(&self.path(output))
    }
}

pub fn write_utf16(path: &Path, content: &str) {
    let bytes: Vec<u8> = std::iter::once(0xFEFF)
        .chain(content.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    fs::write(path, bytes).unwrap();
}

pub fn read_catalog(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

pub fn keys(catalog: &Value) -> Vec<&str> {
    catalog["strings"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

pub fn two_tables() -> Project {
    Project::new(&[
        ("en.lproj/Localizable.strings", r#""app_title" = "My App";"#),
        (
            "en.lproj/InfoPlist.strings",
            r#""CFBundleDisplayName" = "My App";"#,
        ),
        (
            "de.lproj/Localizable.strings",
            r#""app_title" = "Meine App";"#,
        ),
    ])
}

pub fn songs_stringsdict(format_key: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>playlist</key><dict>
<key>NSStringLocalizedFormatKey</key><string>{format_key}</string>
<key>songs</key><dict>
<key>NSStringFormatSpecTypeKey</key><string>NSStringPluralRuleType</string>
<key>NSStringFormatValueTypeKey</key><string>d</string>
<key>one</key><string>%d song</string><key>other</key><string>%d songs</string>
</dict></dict></dict></plist>"#
    )
}
