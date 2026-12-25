//! Expected values were read back from Foundation (`PropertyListSerialization`),
//! except where a test name says that this parser is deliberately different.

use super::*;

fn pairs(content: &str) -> Vec<(String, String)> {
    parse_strings(content)
        .unwrap()
        .into_iter()
        .map(|entry| (entry.key, entry.value))
        .collect()
}

fn error(content: &str) -> String {
    parse_strings(content).unwrap_err().to_string()
}

fn assert_values(cases: &[(&str, &str)]) {
    for (escaped, expected) in cases {
        assert_eq!(
            pairs(&format!("\"k\" = \"{escaped}\";")),
            [("k".to_owned(), (*expected).to_owned())],
            "{escaped}"
        );
    }
}

#[test]
fn line_comment_ends_at_every_line_terminator_foundation_knows() {
    for terminator in ["\n", "\r", "\r\n", "\u{2028}", "\u{2029}"] {
        let entries = parse_strings(&format!(
            "// first{terminator}\"a\" = \"1\";{terminator}// second{terminator}\"b\" = \"2\";{terminator}"
        ))
        .unwrap();
        let seen: Vec<_> = entries
            .iter()
            .map(|e| (e.key.as_str(), e.value.as_str(), e.comment.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [("a", "1", Some("first")), ("b", "2", Some("second"))],
            "{terminator:?}"
        );
    }
}

#[test]
fn error_line_counts_each_line_ending_style_once() {
    for terminator in ["\n", "\r", "\r\n"] {
        let content = format!("\"a\" = \"1\";{terminator}\"b\" = \"2\";{terminator}\"c\" \"3\";");
        assert_eq!(
            error(&content),
            ".strings parse error at line 3: expected '=' after key, found '\"'",
            "{terminator:?}"
        );
    }
}

#[test]
fn control_and_unknown_escapes_drop_the_backslash() {
    assert_values(&[
        (r"\a\b\f\v", "\u{7}\u{8}\u{c}\u{b}"),
        (r"\n\t\r", "\n\t\r"),
        (r"\'\/\?\%\p\e", "'/?%pe"),
        (r"\x41", "x41"),
        (r"\u00e9", "u00e9"),
        ("a\\\nb", "a\nb"),
    ]);
}

#[test]
fn octal_escapes_take_up_to_three_digits_in_nextstep_encoding() {
    assert_values(&[
        (r"a\101b", "aAb"),
        (r"\7x", "\u{7}x"),
        (r"\18", "\u{1}8"),
        (r"\1234", "S4"),
        (r"a\0b", "a\0b"),
        (r"\177", "\u{7f}"),
        (r"\200", "\u{a0}"),
        (r"\341", "Æ"),
        (r"\375", "ÿ"),
        (r"\400", "\0"),
    ]);
    assert_eq!(NEXTSTEP_HIGH.chars().count(), 126);
    for undefined in ["376", "377"] {
        assert_eq!(
            error(&format!("\"k\" = \"\\{undefined}\";")),
            format!(".strings parse error at line 1: undefined octal escape: \\{undefined}")
        );
    }
}

#[test]
fn unicode_escapes_take_one_to_four_hex_digits() {
    assert_values(&[
        (r"\Ue9", "é"),
        (r"\U0e9z", "éz"),
        (r"\U00e9", "é"),
        (r"\U1F600", "\u{1f60}0"),
        (r"\Ud83d\Ude00", "\u{1f600}"),
    ]);
    assert_eq!(
        error(r#""k" = "\Uzz";"#),
        ".strings parse error at line 1: \\U escape needs a hex digit"
    );
}

#[test]
fn lone_surrogates_are_rejected_because_utf8_cannot_hold_them() {
    for escape in [r"\Ud83dx", r"\Ud83d\U0041"] {
        assert_eq!(
            error(&format!("\"k\" = \"{escape}\";")),
            ".strings parse error at line 1: high surrogate U+D83D without low surrogate"
        );
    }
    assert_eq!(
        error(r#""k" = "\Ude00";"#),
        ".strings parse error at line 1: invalid unicode: U+DE00"
    );
}

#[test]
fn unquoted_and_single_quoted_strings_keep_their_whole_text() {
    let cases = [
        ("k = v;", "k", "v"),
        ("k = 12;", "k", "12"),
        ("k = a/b.c:d$e-f;", "k", "a/b.c:d$e-f"),
        ("a/b = \"v\";", "a/b", "v"),
        ("a//b = \"v\";", "a//b", "v"),
        ("a:b = \"v\";", "a:b", "v"),
        ("$a = \"v\";", "$a", "v"),
        (".a = \"v\";", ".a", "v"),
        ("-a = \"v\";", "-a", "v"),
        ("'k' = 'a\"b';", "k", "a\"b"),
    ];
    for (content, key, value) in cases {
        assert_eq!(
            pairs(content),
            [(key.to_owned(), value.to_owned())],
            "{content}"
        );
    }
}

#[test]
fn key_without_a_value_is_its_own_value() {
    assert_eq!(
        pairs("\"Cancel\"; OK ;\n\"b\" = \"c\";"),
        [("Cancel", "Cancel"), ("OK", "OK"), ("b", "c")]
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
    );
}

#[test]
fn comments_are_allowed_between_all_tokens_of_an_entry() {
    let entries = parse_strings(
        "/* before */ \"a\" /* x */ = // y\n \"1\" /* z */ ;\n\"b\" = /* inner */ \"2\";\n\"c\" = \"3\";",
    )
    .unwrap();
    let seen: Vec<_> = entries
        .iter()
        .map(|e| (e.key.as_str(), e.value.as_str(), e.comment.as_deref()))
        .collect();
    assert_eq!(
        seen,
        [
            ("a", "1", Some("before")),
            ("b", "2", Some("inner")),
            ("c", "3", None)
        ]
    );
}

#[test]
fn entries_after_a_stray_separator_are_kept_unlike_foundation() {
    let expected = [("a", "1"), ("b", "2")].map(|(k, v)| (k.to_owned(), v.to_owned()));
    for content in [
        "\"a\"=\"1\";;\"b\"=\"2\";",
        "\"a\"=\"1\"; , \"b\"=\"2\";",
        "\u{feff}{\"a\"=\"1\";\"b\"=\"2\";}",
    ] {
        assert_eq!(pairs(content), expected, "{content}");
    }
}

#[test]
fn malformed_entries_name_the_problem() {
    let cases = [
        ("@a = \"v\";", "unexpected character '@'"),
        ("a@b = \"v\";", "expected '=' after key, found '@'"),
        ("\"a\" = ;", "expected a string after '='"),
        ("\"a\" = { x = \"1\"; };", "expected a string after '='"),
        ("\"a\" = \"1\" \"b\" = \"2\";", "missing ';' after value"),
        ("\"a\"", "unexpected end of input"),
        ("\"a\" = \"1", "unexpected end of input"),
        ("\"a\" = \"1\\", "unexpected end of input"),
        ("\"a\" = \"1\"; /* open", "unexpected end of input"),
    ];
    for (content, message) in cases {
        assert_eq!(
            error(content),
            format!(".strings parse error at line 1: {message}"),
            "{content}"
        );
    }
}
