//! Every key must get its own value, whatever the type of its neighbours.

use super::*;

const RULE: &str = "<key>NSStringFormatSpecTypeKey</key><string>NSStringPluralRuleType</string>\
    <key>NSStringFormatValueTypeKey</key><string>d</string>";

fn plist(root: &str) -> String {
    format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{root}</dict></plist>")
}

fn entry(key: &str, variable: &str) -> String {
    format!(
        "<key>{key}</key><dict><key>NSStringLocalizedFormatKey</key><string>%#@n@</string>\
         <key>n</key><dict>{variable}</dict></dict>"
    )
}

fn forms(parsed: &ParsedStringsdict, key: &str) -> Vec<(String, String)> {
    let entry = parsed.entries.iter().find(|entry| entry.key == key);
    entry.unwrap().variables["n"]
        .forms
        .clone()
        .into_iter()
        .collect()
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(form, text)| ((*form).to_owned(), (*text).to_owned()))
        .collect()
}

#[test]
fn empty_form_stays_empty_and_does_not_shift_the_next_ones() {
    for empty in ["<string/>", "<string />", "<string></string>"] {
        let content = plist(&entry(
            "files",
            &format!(
                "{RULE}<key>zero</key>{empty}<key>one</key><string>%d file</string>\
                 <key>other</key><string>%d files</string>"
            ),
        ));

        let parsed = parse_stringsdict(&content).unwrap();

        assert_eq!(
            forms(&parsed, "files"),
            owned(&[("one", "%d file"), ("other", "%d files"), ("zero", "")]),
            "{empty}"
        );
    }
}

#[test]
fn entry_without_a_plural_dict_is_reported_and_leaves_the_next_entry_alone() {
    for value in [
        "<dict/>",
        "<string>plain</string>",
        "<true/>",
        "<array><dict/></array>",
    ] {
        let next = entry(
            "next",
            &format!("{RULE}<key>other</key><string>%d next</string>"),
        );
        let content = plist(&format!("<key>odd</key>{value}{next}"));

        let parsed = parse_stringsdict(&content).unwrap();

        assert_eq!(parsed.skipped_keys, ["odd"], "{value}");
        assert_eq!(parsed.entries.len(), 1, "{value}");
        assert_eq!(forms(&parsed, "next"), owned(&[("other", "%d next")]));
    }
}

#[test]
fn nested_device_rule_is_skipped_without_breaking_the_file() {
    let device = "<key>NSStringDeviceSpecificRuleType</key><dict>\
        <key>iphone</key><dict><key>NSStringLocalizedFormatKey</key><string>Tap</string></dict>\
        <key>mac</key><string>Click</string></dict>";
    let next = entry(
        "next",
        &format!("{RULE}<key>other</key><string>%d next</string>"),
    );
    let content = plist(&format!("<key>hint</key><dict>{device}</dict>{next}"));

    let parsed = parse_stringsdict(&content).unwrap();

    assert_eq!(parsed.skipped_keys, ["hint"]);
    assert_eq!(forms(&parsed, "next"), owned(&[("other", "%d next")]));
}

#[test]
fn value_of_an_unknown_key_is_skipped_whatever_its_type() {
    let content = plist(&entry(
        "files",
        &format!("{RULE}<key>note</key><integer>3</integer><key>other</key><string>%d</string>"),
    ));

    let parsed = parse_stringsdict(&content).unwrap();

    assert_eq!(forms(&parsed, "files"), owned(&[("other", "%d")]));
}

#[test]
fn malformed_values_are_errors_that_name_the_problem() {
    let cases = [
        (
            plist(&entry(
                "files",
                &format!(
                    "{RULE}<key>one</key><integer>1</integer><key>other</key><string>%d</string>"
                ),
            )),
            "plural form 'one' is not a string",
        ),
        (
            plist("<key>a</key><key>b</key><dict/>"),
            "key without a value",
        ),
        (plist("<key>a</key>"), "key without a value"),
        (
            "<plist><dict><key>a</key>".to_owned(),
            "unexpected EOF waiting for <dict>",
        ),
    ];
    for (content, message) in cases {
        assert_eq!(
            parse_stringsdict(&content).unwrap_err().to_string(),
            format!(".stringsdict parse error: {message}")
        );
    }
}

#[test]
fn self_closing_root_is_an_empty_table() {
    let parsed = parse_stringsdict("<plist version=\"1.0\"><dict/></plist>").unwrap();
    assert!(parsed.entries.is_empty());
    assert!(parsed.skipped_keys.is_empty());
}
