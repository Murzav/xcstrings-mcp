//! Whatever this version exports, it must import again without a change.

use serde_json::{Value, json};
use xcstrings_mcp::{
    XcStringsFile,
    model::xliff::{XliffExport, XliffSkippedKey},
    service::{parser, xliff},
};

fn unit(value: &str) -> Value {
    json!({"stringUnit": {"state": "translated", "value": value}})
}

fn substitution(position: u32, forms: Value) -> Value {
    json!({
        "argNum": position,
        "formatSpecifier": "lld",
        "variations": {"plural": forms}
    })
}

fn devices(forms: Value) -> Value {
    json!({"variations": {"device": forms}})
}

fn plural(forms: Value) -> Value {
    json!({"variations": {"plural": forms}})
}

fn catalog(strings: &Value) -> XcStringsFile {
    parser::parse(
        &json!({"sourceLanguage": "en", "strings": strings, "version": "1.0"}).to_string(),
    )
    .unwrap()
}

fn export(strings: &Value) -> XliffExport {
    xliff::export_supported(&catalog(strings), "de", "L", false).unwrap()
}

/// Source texts of the exported units by unit ID.
fn sources(xml: &str) -> Vec<(String, String)> {
    xliff::parse_document(xml).unwrap().files[0]
        .units
        .iter()
        .map(|unit| (unit.id.clone(), unit.source.clone().unwrap()))
        .collect()
}

/// Export `de`, import it into the same catalog and into one without `de`.
fn assert_round_trip(source: Value, target: Value) -> XliffExport {
    let full = json!({"k": {"localizations": {"de": target, "en": source}}});
    let bare = json!({"k": {"localizations": {"en": source}}});
    let exported = export(&full);
    assert_eq!(exported.skipped, []);
    let document = xliff::parse_document(&exported.xml).unwrap();

    for strings in [&full, &bare] {
        let plan = xliff::plan_import(&catalog(strings), &document, None).unwrap();
        assert_eq!(plan.report.rejected, []);
        let actual = serde_json::to_value(plan.candidate.unwrap()).unwrap();
        assert_eq!(actual["strings"], full);
    }
    exported
}

#[test]
fn unnumbered_argument_beside_a_substitution() {
    let forms = |one: &str, other: &str| json!({"n": substitution(2, json!({"one": unit(one), "other": unit(other)}))});

    assert_round_trip(
        json!({
            "stringUnit": {"state": "translated", "value": "%@ has %#@n@"},
            "substitutions": forms("%arg song", "%arg songs")
        }),
        json!({
            "stringUnit": {"state": "translated", "value": "%@ hat %#@n@"},
            "substitutions": forms("%arg Lied", "%arg Lieder")
        }),
    );
}

#[test]
fn argument_that_only_a_plural_form_uses() {
    let forms = |one: &str, other: &str| json!({"n": substitution(2, json!({"one": unit(one), "other": unit(other)}))});

    assert_round_trip(
        json!({
            "stringUnit": {"state": "translated", "value": "Has %#@n@"},
            "substitutions": forms("%arg song by %1$@", "%arg songs by %1$@")
        }),
        json!({
            "stringUnit": {"state": "translated", "value": "Hat %#@n@"},
            "substitutions": forms("%arg Lied von %1$@", "%arg Lieder von %1$@")
        }),
    );
}

#[test]
fn arg_token_directly_before_a_letter() {
    let exported = assert_round_trip(
        json!({
            "stringUnit": {"state": "translated", "value": "%#@n@"},
            "substitutions": {"n": substitution(1, json!({"one": unit("%argкм"), "other": unit("%argkm")}))}
        }),
        json!({
            "stringUnit": {"state": "translated", "value": "%#@n@"},
            "substitutions": {"n": substitution(1, json!({"one": unit("%arg_x"), "other": unit("%argм")}))}
        }),
    );

    assert_eq!(
        sources(&exported.xml)[1..],
        [
            ("k|==|substitutions.n.plural.one".into(), "%1$lldкм".into()),
            (
                "k|==|substitutions.n.plural.other".into(),
                "%1$lldkm".into()
            ),
        ]
    );
}

#[test]
fn device_the_source_lacks_uses_the_source_text_xcode_uses() {
    let exported = assert_round_trip(
        devices(json!({"iphone": unit("Tap"), "mac": unit("Click"), "other": unit("Press")})),
        devices(json!({
            "applewatch": unit("Drücken"),
            "applevision": unit("Ansehen"),
            "ipad": unit("Tippen"),
            "mac": unit("Klicken")
        })),
    );

    let expected = [
        ("k|==|device.applevision", "Press"),
        ("k|==|device.applewatch", "Press"),
        ("k|==|device.ipad", "Tap"),
        ("k|==|device.mac", "Click"),
    ];
    assert_eq!(
        sources(&exported.xml),
        expected.map(|(id, text)| (id.to_owned(), text.to_owned()))
    );
}

#[test]
fn device_source_fallback_without_other_follows_xcode() {
    let source_of = |source: Value, target: Value| {
        let strings = json!({"k": {"localizations": {"de": target, "en": source}}});
        sources(&export(&strings).xml)
            .into_iter()
            .map(|(_, text)| text)
            .collect::<Vec<_>>()
    };
    let nested = devices(json!({
        "iphone": plural(json!({"one": unit("i one"), "other": unit("i %lld")})),
        "mac": unit("m")
    }));

    // iPad is the relative of both Mac and Vision Pro.
    assert_eq!(
        source_of(
            devices(json!({"ipad": unit("P"), "other": unit("O")})),
            devices(json!({"applevision": unit("v"), "mac": unit("m")}))
        ),
        ["P", "P"]
    );
    // Without `other` the first category in Xcode's order stands in.
    assert_eq!(
        source_of(
            devices(json!({"appletv": unit("T"), "mac": unit("M")})),
            devices(json!({"applewatch": unit("w")}))
        ),
        ["T"]
    );
    assert_eq!(source_of(nested.clone(), unit("x")), ["i %lld"]);
    assert_eq!(
        source_of(
            nested,
            devices(json!({"ipad": plural(json!({"one": unit("a"), "other": unit("%lld b")}))}))
        ),
        ["i one", "i %lld"]
    );
    // A plural target takes the plural branch even when `other` is simple.
    assert_eq!(
        source_of(
            devices(json!({
                "iphone": plural(json!({"one": unit("i one"), "other": unit("i %lld")})),
                "other": unit("o %lld")
            })),
            plural(json!({"one": unit("a"), "other": unit("%lld b")}))
        ),
        ["i one", "i %lld"]
    );
}

#[test]
fn nested_substitutions() {
    let nested = |files: [&str; 2], dirs: [&str; 2], parent: &str| {
        json!({
            "stringUnit": {"state": "translated", "value": parent},
            "substitutions": {
                "d": substitution(2, json!({"one": unit(dirs[0]), "other": unit(dirs[1])})),
                "f": substitution(1, json!({"one": unit(files[0]), "other": unit(files[1])}))
            }
        })
    };
    let source = nested(
        ["%arg file in %#@d@", "%arg files in %#@d@"],
        ["%arg dir", "%arg dirs"],
        "%#@f@",
    );
    let target = nested(
        ["%arg Datei in %#@d@", "%arg Dateien in %#@d@"],
        ["%arg Ordner", "%arg Ordnern"],
        "Es: %#@f@",
    );

    let exported = assert_round_trip(source, target);
    assert_eq!(
        sources(&exported.xml)[4],
        (
            "k|==|substitutions.f.plural.other".into(),
            "%1$lld files in %2$#@d@".into()
        )
    );
}

#[test]
fn substitution_only_the_translation_has() {
    assert_round_trip(
        unit("%lld files"),
        json!({
            "stringUnit": {"state": "translated", "value": "Es: %#@n@"},
            "substitutions": {"n": substitution(1, json!({"one": unit("%arg Datei"), "other": unit("%arg Dateien")}))}
        }),
    );
}

#[test]
fn healthy_keys_are_exported_when_others_cannot_be() {
    let without_position = json!({"localizations": {"en": {
        "stringUnit": {"state": "translated", "value": "%#@n@"},
        "substitutions": {"n": {
            "formatSpecifier": "lld",
            "variations": {"plural": {"other": unit("%arg files")}}
        }}
    }}});
    let strings = json!({
        "a": {"localizations": {"de": unit("A!"), "en": unit("A")}},
        "bell": {"localizations": {"en": unit("\u{7}")}},
        "note": {"comment": "\u{1}", "localizations": {"en": unit("N")}},
        "position": without_position,
        "state": {"localizations": {"de": {"stringUnit": {"state": "future", "value": "x"}}}},
        "z": {"localizations": {"en": unit("Z")}}
    });

    let exported = export(&strings);

    assert_eq!(exported.keys, ["a", "z"]);
    assert_eq!(exported.unit_count, 2);
    assert_eq!(
        sources(&exported.xml),
        [("a", "A"), ("z", "Z")].map(|(id, text)| (id.to_owned(), text.to_owned()))
    );
    let xml_character = "catalog text contains a character forbidden by XML 1.0";
    let reason = |key: &str, message: &str| XliffSkippedKey {
        key: key.into(),
        message: message.into(),
    };
    assert_eq!(exported.skipped.len(), 4);
    assert_eq!(exported.skipped[0], reason("bell", xml_character));
    assert_eq!(exported.skipped[1], reason("note", xml_character));
    assert_eq!(exported.skipped[2].key, "position");
    assert_eq!(
        exported.skipped[3],
        reason(
            "state",
            "catalog state Unknown(\"future\") has no lossless Apple XLIFF mapping"
        )
    );
    // The strict variant still refuses the whole catalog.
    assert!(xliff::export_xliff(&catalog(&strings), "de", "L", false).is_err());
}

#[test]
fn unusable_target_locale_fails_the_whole_export() {
    let strings = json!({"k": {"localizations": {"en": plural(json!({"other": unit("%lld")}))}}});

    for locale in [" ", "not a locale", "de\u{1}"] {
        assert!(
            xliff::export_supported(&catalog(&strings), locale, "L", false).is_err(),
            "{locale:?}"
        );
    }
}
