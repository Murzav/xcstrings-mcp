//! A merge must not certify a translation for text it was not made for (#47).
#[path = "support/merge_support.rs"]
mod merge_support;
use merge_support::*;
use serde_json::{Value, json};
use xcstrings_mcp::model::translation::TranslationDestination;
use xcstrings_mcp::service::semantic_merge::{ConflictChoice, PreparedMerge};

fn demoted(prepared: &PreparedMerge) -> Vec<Value> {
    prepared
        .report
        .invalidated_destinations
        .iter()
        .map(|destination: &TranslationDestination| {
            assert_eq!(destination.key, "k");
            json!([destination.locale, destination.path])
        })
        .collect()
}

struct Freshness {
    name: &'static str,
    base: Value,
    current: Value,
    incoming: Value,
    demoted: Vec<Value>,
}

/// The rule must not depend on which side is called current.
fn assert_freshness(cases: Vec<Freshness>) {
    for case in cases {
        let [base, current, incoming] = [case.base, case.current, case.incoming].map(entry);
        for (order, prepared) in [
            ("forward", merge(&base, &current, &incoming)),
            ("swapped", merge(&base, &incoming, &current)),
        ] {
            assert_eq!(prepared.report.conflict_total, 0, "{} {order}", case.name);
            assert_eq!(demoted(&prepared), case.demoted, "{} {order}", case.name);
        }
    }
}

#[test]
fn translation_of_a_replaced_source_becomes_a_draft_and_keeps_its_text() {
    let base = entry(json!({"en": unit("Delete file"), "de": unit("Datei löschen")}));
    let current = entry(json!({"en": unit("Keep file"), "de": unit("Datei löschen")}));
    let incoming = json!({"comment": "Menu", "localizations": base["localizations"]});

    let prepared = merge(&base, &current, &incoming);

    assert_eq!(
        merged_entry(&prepared),
        json!({
            "localizations": {
                "en": unit("Keep file"),
                "de": {"stringUnit": {"state": "needs_review", "value": "Datei löschen"}},
            },
            "comment": "Menu",
        })
    );
    assert_eq!(demoted(&prepared), [json!(["de", []])]);
}

#[test]
fn readiness_follows_the_source_each_translation_was_made_for() {
    let a = unit("Old");
    let b = unit("New");
    let de = unit("Alt");
    let de_new = unit("Neu");
    let draft = json!({"stringUnit": {"state": "needs_review", "value": "Alt"}});
    assert_freshness(vec![
        Freshness {
            name: "translation added for the old source",
            base: json!({"en": a}),
            current: json!({"en": b}),
            incoming: json!({"en": a, "de": de}),
            demoted: vec![json!(["de", []])],
        },
        Freshness {
            name: "translation edited for the old source",
            base: json!({"en": a, "de": de}),
            current: json!({"en": b, "de": de}),
            incoming: json!({"en": a, "de": unit("Älter")}),
            demoted: vec![json!(["de", []])],
        },
        Freshness {
            name: "draft approved against the old source",
            base: json!({"en": a, "de": draft}),
            current: json!({"en": b, "de": draft}),
            incoming: json!({"en": a, "de": de}),
            demoted: vec![json!(["de", []])],
        },
        Freshness {
            name: "draft approved against the new source",
            base: json!({"en": a, "de": draft}),
            current: json!({"en": b, "de": de}),
            incoming: json!({"en": a, "de": draft}),
            demoted: vec![],
        },
        Freshness {
            name: "one side updated source and translation together",
            base: json!({"en": a, "de": de}),
            current: json!({"en": b, "de": de_new}),
            incoming: json!({"en": a, "de": de}),
            demoted: vec![],
        },
        Freshness {
            name: "same source change, one side updated the translation",
            base: json!({"en": a, "de": de}),
            current: json!({"en": b, "de": de}),
            incoming: json!({"en": b, "de": de_new}),
            demoted: vec![],
        },
        Freshness {
            name: "same source change, nobody updated the translation",
            base: json!({"en": a, "de": de}),
            current: json!({"en": b, "de": de}),
            incoming: json!({"en": b, "de": de, "fr": unit("Nouveau")}),
            demoted: vec![json!(["de", []])],
        },
        Freshness {
            name: "only the source state changed",
            base: json!({"en": {"stringUnit": {"state": "new", "value": "Old"}}, "de": de}),
            current: json!({"en": a, "de": de}),
            incoming: json!({"en": {"stringUnit": {"state": "new", "value": "Old"}}, "de": de}),
            demoted: vec![],
        },
        Freshness {
            name: "explicit source repeats the key",
            base: json!({"de": de}),
            current: json!({"en": unit("k"), "de": de}),
            incoming: json!({"de": de}),
            demoted: vec![],
        },
        Freshness {
            name: "explicit source replaces the key text",
            base: json!({"de": de}),
            current: json!({"en": b, "de": de}),
            incoming: json!({"de": de}),
            demoted: vec![json!(["de", []])],
        },
        Freshness {
            name: "removed source falls back to the key text",
            base: json!({"en": a, "de": de}),
            current: json!({"de": de}),
            incoming: json!({"en": a, "de": de}),
            demoted: vec![json!(["de", []])],
        },
    ]);
}

#[test]
fn readiness_is_decided_per_plural_and_device_branch() {
    let device = |branches: Value| json!({"variations": {"device": branches}});
    assert_freshness(vec![
        Freshness {
            name: "only the changed plural form",
            base: json!({"en": plural("1 file", "%lld files"), "de": plural("1 Datei", "%lld Dateien")}),
            current: json!({"en": plural("One file", "%lld files"), "de": plural("1 Datei", "%lld Dateien")}),
            incoming: json!({"en": plural("1 file", "%lld files"), "de": plural("1 Datei", "%lld Dateien")}),
            demoted: vec![json!(["de", [{"plural": "one"}]])],
        },
        Freshness {
            name: "one form updated together with its source",
            base: json!({"en": plural("1 file", "%lld files"), "de": plural("1 Datei", "%lld Dateien")}),
            current: json!({"en": plural("One file", "%lld files"), "de": plural("Eine Datei", "%lld Dateien")}),
            incoming: json!({"en": plural("1 file", "%lld files"), "de": plural("1 Datei", "%lld Dateien")}),
            demoted: vec![],
        },
        Freshness {
            name: "sides changed different forms of the source",
            base: json!({"en": plural("1 file", "%lld files"), "de": plural("1 Datei", "%lld Dateien")}),
            current: json!({"en": plural("One file", "%lld files"), "de": plural("Eine Datei", "%lld Dateien")}),
            incoming: json!({"en": plural("1 file", "%lld items"), "de": plural("1 Datei", "%lld Dateien")}),
            demoted: vec![json!(["de", [{"plural": "other"}]])],
        },
        Freshness {
            name: "few is translated from other",
            base: json!({
                "en": plural("1 file", "%lld files"),
                "uk": {"variations": {"plural": {"one": unit("%lld файл"), "few": unit("%lld файли")}}},
            }),
            current: json!({
                "en": plural("1 file", "%lld documents"),
                "uk": {"variations": {"plural": {"one": unit("%lld файл"), "few": unit("%lld файли")}}},
            }),
            incoming: json!({
                "en": plural("1 file", "%lld files"),
                "uk": {"variations": {"plural": {"one": unit("%lld файл"), "few": unit("%lld файли")}}},
            }),
            demoted: vec![json!(["uk", [{"plural": "few"}]])],
        },
        Freshness {
            name: "other also stands in for the devices a translation lacks",
            base: json!({
                "en": device(json!({"iphone": unit("Tap"), "mac": unit("Click"), "other": unit("Select")})),
                "de": device(json!({"iphone": unit("Tippen"), "other": unit("Wählen")})),
            }),
            current: json!({
                "en": device(json!({"iphone": unit("Tap"), "mac": unit("Press"), "other": unit("Select")})),
                "de": device(json!({"iphone": unit("Tippen"), "other": unit("Wählen")})),
            }),
            incoming: json!({
                "en": device(json!({"iphone": unit("Tap"), "mac": unit("Click"), "other": unit("Select")})),
                "de": device(json!({"iphone": unit("Tippen"), "other": unit("Wählen")})),
            }),
            demoted: vec![json!(["de", [{"device": "other"}]])],
        },
        Freshness {
            name: "plain translation stands in for every device without other",
            base: json!({"en": device(json!({"iphone": unit("Tap"), "mac": unit("Click")})), "de": unit("Los")}),
            current: json!({"en": device(json!({"iphone": unit("Tap"), "mac": unit("Press")})), "de": unit("Los")}),
            incoming: json!({"en": device(json!({"iphone": unit("Tap"), "mac": unit("Click")})), "de": unit("Los")}),
            demoted: vec![json!(["de", []])],
        },
        Freshness {
            name: "varied translation of a plain source",
            base: json!({"en": unit("Go"), "de": device(json!({"iphone": unit("Tippen"), "other": unit("Klicken")}))}),
            current: json!({"en": unit("Stop"), "de": device(json!({"iphone": unit("Tippen"), "other": unit("Klicken")}))}),
            incoming: json!({"en": unit("Go"), "de": device(json!({"iphone": unit("Tippen"), "other": unit("Klicken")}))}),
            demoted: vec![
                json!(["de", [{"device": "iphone"}]]),
                json!(["de", [{"device": "other"}]]),
            ],
        },
    ]);
}

#[test]
fn readiness_is_decided_per_substitution_fragment() {
    let en = counted("%#@n@ left", 1, "%arg file", "%arg files");
    let de = counted("%#@n@ übrig", 1, "%arg Datei", "%arg Dateien");
    assert_freshness(vec![
        Freshness {
            name: "changed fragment",
            base: json!({"en": en, "de": de}),
            current: json!({"en": counted("%#@n@ left", 1, "%arg file", "%arg items"), "de": de}),
            incoming: json!({"en": en, "de": de}),
            demoted: vec![json!(["de", [{"substitution": "n"}, {"plural": "other"}]])],
        },
        Freshness {
            name: "changed sentence around the fragment",
            base: json!({"en": en, "de": de}),
            current: json!({"en": counted("%#@n@ gone", 1, "%arg file", "%arg files"), "de": de}),
            incoming: json!({"en": en, "de": de}),
            demoted: vec![json!(["de", []])],
        },
        Freshness {
            name: "argument moved in source and translation together",
            base: json!({"en": en, "de": de}),
            current: json!({
                "en": counted("%#@n@ left", 2, "%arg file", "%arg files"),
                "de": counted("%#@n@ übrig", 2, "%arg Datei", "%arg Dateien"),
            }),
            incoming: json!({"en": en, "de": de}),
            demoted: vec![],
        },
        Freshness {
            name: "new text combined with an argument moved by the other side",
            base: json!({"en": en, "de": de}),
            current: json!({
                "en": counted("%#@n@ left", 2, "%arg file", "%arg files"),
                "de": counted("%#@n@ übrig", 2, "%arg Datei", "%arg Dateien"),
            }),
            incoming: json!({"en": en, "de": counted("%#@n@ übrig", 1, "%arg Datei", "%arg Akten")}),
            demoted: vec![json!(["de", [{"substitution": "n"}, {"plural": "other"}]])],
        },
        Freshness {
            name: "plain translation covers source fragments",
            base: json!({"en": en, "de": unit("%lld übrig")}),
            current: json!({"en": counted("%#@n@ left", 1, "%arg file", "%arg items"), "de": unit("%lld übrig")}),
            incoming: json!({"en": en, "de": unit("%lld übrig")}),
            demoted: vec![json!(["de", []])],
        },
    ]);
}

#[test]
fn untranslatable_keys_and_unchanged_sources_are_left_alone() {
    let base = entry(json!({"en": unit("Old"), "de": unit("Alt")}));
    let commented = json!({"comment": "New note", "localizations": base["localizations"]});
    let incoming = json!({"extractionState": "manual", "localizations": base["localizations"]});
    assert_eq!(demoted(&merge(&base, &commented, &incoming)).len(), 0);

    let fixed = |en: &str| json!({"shouldTranslate": false, "localizations": {"en": unit(en), "de": unit("Alt")}});
    let prepared = merge(&fixed("Old"), &fixed("New"), &fixed("Old"));
    assert_eq!(merged_entry(&prepared), fixed("New"));
    assert_eq!(demoted(&prepared).len(), 0);
}

#[test]
fn resolved_source_conflict_demotes_translations_of_the_losing_text() {
    let base = entry(json!({"en": unit("Old"), "de": unit("Alt")}));
    let current = entry(json!({"en": unit("Mine"), "de": unit("Alt")}));
    let incoming = entry(json!({"en": unit("Theirs"), "de": unit("Deren")}));
    let inputs = [&base, &current, &incoming];

    let kept = resolve_all(inputs, ConflictChoice::Incoming);
    let replaced = resolve_all(inputs, ConflictChoice::Current);

    assert_eq!(merged_entry(&kept), incoming);
    assert_eq!(demoted(&kept).len(), 0);
    assert_eq!(demoted(&replaced), [json!(["de", []])]);
}

fn string_set(state: &str, phrase: &str) -> Value {
    json!({"stringSet": {"state": state, "values": [phrase]}})
}

#[test]
fn string_set_of_a_replaced_source_becomes_a_draft() {
    let old = || string_set("translated", "Start");
    let new = || string_set("translated", "Begin");
    let german = || string_set("translated", "Los");
    let cases = [
        // Incoming changes the source and leaves the German phrases as they were.
        (
            json!({"en": new(), "de": german()}),
            vec![json!(["de", []])],
        ),
        // It changes both, so the new phrases belong to the new source.
        (
            json!({"en": new(), "de": string_set("translated", "Beginne")}),
            vec![],
        ),
        // Only the translation changes.
        (
            json!({"en": old(), "de": string_set("translated", "Starte")}),
            vec![],
        ),
        // A draft needs no reset.
        (
            json!({"en": new(), "de": string_set("needs_review", "Los")}),
            vec![],
        ),
    ];
    for (changed, expected) in cases {
        let base = entry(json!({"en": old(), "de": german()}));
        let changed = entry(changed);
        for prepared in [merge(&base, &changed, &base), merge(&base, &base, &changed)] {
            assert_eq!(demoted(&prepared), expected, "{changed}");
        }
    }
}

#[test]
fn demoted_string_set_keeps_its_phrases() {
    let base = entry(json!({
        "en": string_set("translated", "Start"),
        "de": string_set("translated", "Los"),
    }));
    let current = entry(json!({
        "en": string_set("translated", "Begin"),
        "de": string_set("translated", "Los"),
    }));

    let prepared = merge(&base, &current, &base);

    assert_eq!(
        merged_entry(&prepared)["localizations"]["de"],
        string_set("needs_review", "Los")
    );
}
