//! Numbers in fields this crate does not know must survive a rewrite (#53).
use xcstrings_mcp::service::semantic_merge::{MergeOptions, prepare_merge};
use xcstrings_mcp::service::{formatter, parser};

const NUMBERS: &str = r#"{
  "sourceLanguage" : "en",
  "strings" : {
    "k" : {
      "future" : [
        12345678901234567890123,
        -12345678901234567890123,
        18446744073709551616,
        170141183460469231731687303715884105728,
        18446744073709551615,
        -9223372036854775808,
        0.1234567890123456789,
        1.10,
        1.0,
        7
      ],
      "localizations" : {
        "en" : {
          "stringUnit" : {
            "revision" : 98765432109876543210987,
            "state" : "translated",
            "value" : "A"
          }
        }
      }
    }
  },
  "version" : "1.0"
}
"#;

#[test]
fn rewriting_a_catalog_keeps_every_digit_of_unknown_numbers() {
    let file = parser::parse(NUMBERS).unwrap();

    assert_eq!(
        formatter::format_xcstrings(&file).unwrap().trim_end(),
        NUMBERS.trim_end()
    );
}

#[test]
fn merging_keeps_every_digit_of_unknown_numbers() {
    let base = r#"{"sourceLanguage":"en","strings":{},"version":"1.0"}"#;

    let prepared = prepare_merge(
        base.as_bytes(),
        base.as_bytes(),
        NUMBERS.as_bytes(),
        &MergeOptions::default(),
    )
    .unwrap();

    assert_eq!(prepared.content, NUMBERS);
}

#[test]
fn differences_beyond_double_precision_still_conflict() {
    let catalog = |number: &str| {
        format!(r#"{{"sourceLanguage":"en","strings":{{}},"version":"1.0","future":{number}}}"#)
    };

    let prepared = prepare_merge(
        catalog("12345678901234567890121").as_bytes(),
        catalog("12345678901234567890122").as_bytes(),
        catalog("12345678901234567890123").as_bytes(),
        &MergeOptions::default(),
    )
    .unwrap();

    assert_eq!(prepared.report.conflicts.len(), 1);
    assert_eq!(prepared.report.conflicts[0].pointer, "/future");
}
