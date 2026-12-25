//! A command whose write is refused must not report success first.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use assert_cmd::Command;
use tempfile::TempDir;

const CATALOG: &str = r#"{"sourceLanguage":"en","strings":{"open":{"localizations":{"de":{"stringUnit":{"state":"translated","value":"Öffnen"}}}}},"version":"1.0"}"#;

#[test]
fn refused_write_exits_1_without_a_success_report() {
    let dir = TempDir::new().unwrap();
    let catalog = dir.path().join("Localizable.xcstrings");
    fs::write(&catalog, CATALOG).unwrap();
    fs::set_permissions(&catalog, fs::Permissions::from_mode(0o444)).unwrap();
    let lproj = dir.path().join("en.lproj");
    fs::create_dir(&lproj).unwrap();
    let legacy = lproj.join("Localizable.strings");
    fs::write(&legacy, "\"legacy\" = \"Legacy\";").unwrap();
    let (catalog_arg, legacy_arg) = (catalog.to_str().unwrap(), legacy.to_str().unwrap());

    for args in [
        vec!["add-locale", "fr", catalog_arg, "--json"],
        vec!["remove-locale", "de", catalog_arg, "--json"],
        vec![
            "migrate",
            "--files",
            legacy_arg,
            "--source-language",
            "en",
            "--output",
            catalog_arg,
            "--json",
        ],
    ] {
        let command = args[0];
        let output = Command::new(assert_cmd::cargo::cargo_bin!("xcstrings-mcp"))
            .args(&args)
            .output()
            .unwrap();

        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{command}: {stderr}");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "", "{command}");
        assert!(
            stderr.starts_with("error: file is read-only and was not changed: "),
            "{command}: {stderr}"
        );
        assert_eq!(fs::read_to_string(&catalog).unwrap(), CATALOG, "{command}");
    }
}
